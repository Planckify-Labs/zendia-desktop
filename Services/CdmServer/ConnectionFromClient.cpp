/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/NeverDestroyed.h>
#include <CdmServer/ConnectionFromClient.h>
#include <LibCore/Process.h>

namespace CdmServer {

static NeverDestroyed<HashMap<int, NonnullRefPtr<ConnectionFromClient>>> s_connections;
static int s_next_client_id { 1 };

ServerState::ServerState(NonnullOwnPtr<CdmLibrary> library, ByteString storage_directory, bool is_private)
    : m_library(move(library))
    , m_storage_directory(move(storage_directory))
    , m_is_private(is_private)
{
}

CdmInstance* ServerState::find_instance(u64 instance_id)
{
    auto it = m_instances.find(instance_id);
    if (it == m_instances.end())
        return nullptr;
    return it->value.ptr();
}

ConnectionFromClient::ConnectionFromClient(NonnullOwnPtr<IPC::Transport> transport, Role role, ServerState& state)
    : IPC::ConnectionFromClient<CdmClientEndpoint, CdmServerEndpoint>(*this, move(transport), s_next_client_id++)
    , m_role(role)
    , m_state(state)
{
    s_connections->set(client_id(), *this);
}

ConnectionFromClient::~ConnectionFromClient() = default;

void ConnectionFromClient::die()
{
    auto connection = s_connections->take(client_id());
    if (m_role == Role::Controller)
        Core::Process::terminate_immediately(0);
}

bool ConnectionFromClient::verify_controller_role()
{
    if (m_role == Role::Controller)
        return true;
    did_misbehave("Only the controller may manage CDM instances");
    return false;
}

Messages::CdmServer::ConnectNewClientResponse ConnectionFromClient::connect_new_client()
{
    if (!verify_controller_role())
        return { OptionalNone {} };

    auto paired = IPC::Transport::create_paired();
    if (paired.is_error()) {
        dbgln("CdmServer: failed to create client transport: {}", paired.error());
        return { OptionalNone {} };
    }
    auto [local, remote] = paired.release_value();
    // Owned by s_connections until the decrypt client disconnects.
    (void)adopt_ref(*new ConnectionFromClient(move(local), Role::DecryptClient, m_state));
    return { move(remote) };
}

Messages::CdmServer::CreateInstanceResponse ConnectionFromClient::create_instance(u64 instance_id, String key_system, bool allow_distinctive_identifier, bool allow_persistent_state)
{
    if (!verify_controller_role())
        return { false, String {} };

    if (m_state.instances().contains(instance_id)) {
        did_misbehave("Duplicate CDM instance ID");
        return { false, String {} };
    }

    auto weak_conn = make_weak_ptr<ConnectionFromClient>();
    CdmCallbacks callbacks {
        .on_initialized = [weak_conn, instance_id](bool success) {
            if (weak_conn)
                weak_conn->async_instance_initialized(instance_id, success);
        },
        .on_resolve_promise = [weak_conn, instance_id](u32 promise_id) {
            if (weak_conn)
                weak_conn->async_promise_resolved(instance_id, promise_id);
        },
        .on_resolve_new_session_promise = [weak_conn, instance_id](u32 promise_id, String session_id) {
            if (weak_conn)
                weak_conn->async_promise_resolved_new_session(instance_id, promise_id, move(session_id));
        },
        .on_reject_promise = [weak_conn, instance_id](u32 promise_id, u8 exception, u32 system_code, String error_message) {
            if (weak_conn)
                weak_conn->async_promise_rejected(instance_id, promise_id, exception, system_code, move(error_message));
        },
        .on_session_message = [weak_conn, instance_id](String session_id, u8 message_type, ByteBuffer message) {
            if (weak_conn)
                weak_conn->async_session_message(instance_id, move(session_id), message_type, message.bytes());
        },
        .on_session_keys_change = [weak_conn, instance_id](String session_id, bool has_additional_usable_key, Vector<KeyInfo> keys) {
            if (!weak_conn)
                return;
            Vector<ByteBuffer> key_ids;
            Vector<u8> statuses;
            Vector<u32> system_codes;
            key_ids.ensure_capacity(keys.size());
            statuses.ensure_capacity(keys.size());
            system_codes.ensure_capacity(keys.size());
            for (auto& k : keys) {
                key_ids.unchecked_append(move(k.key_id));
                statuses.unchecked_append(k.status);
                system_codes.unchecked_append(k.system_code);
            }
            weak_conn->async_session_keys_change(instance_id, move(session_id), has_additional_usable_key, move(key_ids), move(statuses), move(system_codes));
        },
        .on_expiration_change = [weak_conn, instance_id](String session_id, double new_expiry_time) {
            if (weak_conn)
                weak_conn->async_expiration_change(instance_id, move(session_id), new_expiry_time);
        },
        .on_session_closed = [weak_conn, instance_id](String session_id) {
            if (weak_conn)
                weak_conn->async_session_closed(instance_id, move(session_id));
        },
    };

    auto effective_persistent = !m_state.is_private() && allow_persistent_state;
    auto instance = CdmInstance::create(
        m_state.library(),
        key_system.bytes_as_string_view(),
        m_state.storage_directory(),
        m_state.is_private(),
        allow_distinctive_identifier,
        effective_persistent,
        move(callbacks));
    if (instance.is_error()) {
        dbgln("CdmServer: failed to create CDM instance: {}", instance.error());
        return { false, String {} };
    }

    auto version = instance.value()->cdm_version();
    m_state.instances().set(instance_id, instance.release_value());
    return { true, move(version) };
}

void ConnectionFromClient::destroy_instance(u64 instance_id)
{
    if (!verify_controller_role())
        return;
    m_state.instances().remove(instance_id);
}

void ConnectionFromClient::set_server_certificate(u64 instance_id, u32 promise_id, ByteBuffer certificate)
{
    if (!verify_controller_role())
        return;
    if (auto* instance = m_state.find_instance(instance_id))
        instance->set_server_certificate(promise_id, certificate.bytes());
    else
        async_promise_rejected(instance_id, promise_id, static_cast<u8>(cdm::kExceptionInvalidStateError), 0, "CDM instance not found"_string);
}

void ConnectionFromClient::create_session_and_generate_request(u64 instance_id, u32 promise_id, u8 session_type, u8 init_data_type, ByteBuffer init_data)
{
    if (!verify_controller_role())
        return;
    auto* instance = m_state.find_instance(instance_id);
    if (!instance) {
        async_promise_rejected(instance_id, promise_id, static_cast<u8>(cdm::kExceptionInvalidStateError), 0, "CDM instance not found"_string);
        return;
    }
    if (session_type > static_cast<u8>(cdm::kPersistentLicense) || init_data_type > static_cast<u8>(cdm::kWebM)) {
        async_promise_rejected(instance_id, promise_id, static_cast<u8>(cdm::kExceptionTypeError), 0, "Invalid session or init data type"_string);
        return;
    }
    instance->create_session_and_generate_request(promise_id, static_cast<cdm::SessionType>(session_type), static_cast<cdm::InitDataType>(init_data_type), init_data.bytes());
}

void ConnectionFromClient::load_session(u64 instance_id, u32 promise_id, u8 session_type, String session_id)
{
    if (!verify_controller_role())
        return;
    auto* instance = m_state.find_instance(instance_id);
    if (!instance) {
        async_promise_rejected(instance_id, promise_id, static_cast<u8>(cdm::kExceptionInvalidStateError), 0, "CDM instance not found"_string);
        return;
    }
    if (session_type > static_cast<u8>(cdm::kPersistentLicense)) {
        async_promise_rejected(instance_id, promise_id, static_cast<u8>(cdm::kExceptionTypeError), 0, "Invalid session type"_string);
        return;
    }
    instance->load_session(promise_id, static_cast<cdm::SessionType>(session_type), session_id.bytes_as_string_view());
}

void ConnectionFromClient::update_session(u64 instance_id, u32 promise_id, String session_id, ByteBuffer response)
{
    if (!verify_controller_role())
        return;
    if (auto* instance = m_state.find_instance(instance_id))
        instance->update_session(promise_id, session_id.bytes_as_string_view(), response.bytes());
    else
        async_promise_rejected(instance_id, promise_id, static_cast<u8>(cdm::kExceptionInvalidStateError), 0, "CDM instance not found"_string);
}

void ConnectionFromClient::close_session(u64 instance_id, u32 promise_id, String session_id)
{
    if (!verify_controller_role())
        return;
    if (auto* instance = m_state.find_instance(instance_id))
        instance->close_session(promise_id, session_id.bytes_as_string_view());
    else
        async_promise_rejected(instance_id, promise_id, static_cast<u8>(cdm::kExceptionInvalidStateError), 0, "CDM instance not found"_string);
}

void ConnectionFromClient::remove_session(u64 instance_id, u32 promise_id, String session_id)
{
    if (!verify_controller_role())
        return;
    if (auto* instance = m_state.find_instance(instance_id))
        instance->remove_session(promise_id, session_id.bytes_as_string_view());
    else
        async_promise_rejected(instance_id, promise_id, static_cast<u8>(cdm::kExceptionInvalidStateError), 0, "CDM instance not found"_string);
}

void ConnectionFromClient::decrypt(
    u64 request_id,
    u64 instance_id,
    u8 scheme,
    ByteBuffer key_id,
    ByteBuffer iv,
    Vector<u32> clear_bytes,
    Vector<u32> protected_bytes,
    u8 crypt_byte_block,
    u8 skip_byte_block,
    i64 timestamp_us,
    ByteBuffer encrypted_data)
{
    auto* instance = m_state.find_instance(instance_id);
    if (!instance) {
        async_decrypted(request_id, static_cast<u8>(cdm::kNoKey), {});
        return;
    }

    if (scheme > static_cast<u8>(cdm::EncryptionScheme::kCbcs)) {
        async_decrypted(request_id, static_cast<u8>(cdm::kDecryptError), {});
        return;
    }

    auto result = instance->decrypt(
        static_cast<cdm::EncryptionScheme>(scheme),
        key_id.bytes(),
        iv.bytes(),
        clear_bytes.span(),
        protected_bytes.span(),
        crypt_byte_block,
        skip_byte_block,
        timestamp_us,
        encrypted_data.bytes());
    async_decrypted(request_id, result.status, result.decrypted_data.bytes());
}

}
