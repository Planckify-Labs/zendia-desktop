/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/ByteBuffer.h>
#include <AK/ByteString.h>
#include <AK/Error.h>
#include <AK/Function.h>
#include <AK/HashMap.h>
#include <AK/HashTable.h>
#include <AK/NonnullOwnPtr.h>
#include <AK/NonnullRefPtr.h>
#include <AK/OwnPtr.h>
#include <AK/String.h>
#include <AK/Vector.h>
#include <AK/WeakPtr.h>
#include <AK/Weakable.h>
#include <AK/kmalloc.h>
#include <CdmServer/CdmApi.h>
#include <LibCore/Timer.h>
#include <LibMediaCodecs/SampleEncryption.h>

namespace CdmServer {

struct KeyInfo {
    ByteBuffer key_id;
    u8 status { 0 };
    u32 system_code { 0 };
};

struct CdmCallbacks {
    Function<void(bool success)> on_initialized {};
    Function<void(u32 promise_id)> on_resolve_promise {};
    Function<void(u32 promise_id, String session_id)> on_resolve_new_session_promise {};
    Function<void(u32 promise_id, u8 exception, u32 system_code, String error_message)> on_reject_promise {};
    Function<void(String session_id, u8 message_type, ByteBuffer message)> on_session_message {};
    Function<void(String session_id, bool has_additional_usable_key, Vector<KeyInfo> keys)> on_session_keys_change {};
    Function<void(String session_id, double new_expiry_time)> on_expiration_change {};
    Function<void(String session_id)> on_session_closed {};
};

struct DecryptResult {
    u8 status { static_cast<u8>(cdm::kDecryptError) };
    ByteBuffer decrypted_data;
};

class CdmInstance;

class CdmLibrary {
    AK_MAKE_NONCOPYABLE(CdmLibrary);

public:
    AK_ALLOC_WITH_KMALLOC;
    static ErrorOr<NonnullOwnPtr<CdmLibrary>> load(ByteString const& path, bool initialize_now = true);
    ~CdmLibrary();

    void initialize_module();
    String version() const { return m_version; }
    bool host_verified() const { return m_host_verified; }
    cdm::CreateCdmInstanceFunc create_instance_fn() const { return m_create_instance; }

private:
    CdmLibrary(void* handle, cdm::InitializeCdmModuleFunc init_fn, cdm::DeinitializeCdmModuleFunc deinit_fn, cdm::CreateCdmInstanceFunc create_fn, String version, bool initialized, bool host_verified);

    void* m_handle { nullptr };
    cdm::InitializeCdmModuleFunc m_initialize { nullptr };
    cdm::DeinitializeCdmModuleFunc m_deinitialize { nullptr };
    cdm::CreateCdmInstanceFunc m_create_instance { nullptr };
    String m_version;
    bool m_initialized { false };
    bool m_host_verified { false };
};

class CdmInstance final : public Weakable<CdmInstance> {
    AK_MAKE_NONCOPYABLE(CdmInstance);
    AK_MAKE_NONMOVABLE(CdmInstance);

public:
    AK_ALLOC_WITH_KMALLOC;
    static ErrorOr<NonnullOwnPtr<CdmInstance>> create(
        CdmLibrary const& library,
        StringView key_system,
        ByteString storage_directory,
        bool is_private,
        bool allow_distinctive_identifier,
        bool allow_persistent_state,
        CdmCallbacks callbacks);

    ~CdmInstance();

    int interface_version() const { return m_interface_version; }
    String cdm_version() const { return m_cdm_version; }

    void set_server_certificate(u32 promise_id, ReadonlyBytes certificate);
    void create_session_and_generate_request(u32 promise_id, cdm::SessionType session_type, cdm::InitDataType init_data_type, ReadonlyBytes init_data);
    void load_session(u32 promise_id, cdm::SessionType session_type, StringView session_id);
    void update_session(u32 promise_id, StringView session_id, ReadonlyBytes response);
    void close_session(u32 promise_id, StringView session_id);
    void remove_session(u32 promise_id, StringView session_id);

    DecryptResult decrypt(
        cdm::EncryptionScheme scheme,
        ReadonlyBytes key_id,
        ReadonlyBytes iv,
        ReadonlySpan<u32> clear_bytes,
        ReadonlySpan<u32> protected_bytes,
        u8 crypt_byte_block,
        u8 skip_byte_block,
        i64 timestamp_us,
        ReadonlyBytes encrypted_data);

    // Host callbacks invoked by the CDM through Host10Adapter / Host11Adapter.
    cdm::Buffer* host_allocate(u32 capacity);
    void host_set_timer(i64 delay_ms, void* context);
    cdm::Time host_get_current_wall_time();
    void host_on_initialized(bool success);
    void host_on_resolve_key_status_promise(u32 promise_id, cdm::KeyStatus key_status);
    void host_on_resolve_new_session_promise(u32 promise_id, char const* session_id, u32 session_id_size);
    void host_on_resolve_promise(u32 promise_id);
    void host_on_reject_promise(u32 promise_id, cdm::Exception exception, u32 system_code, char const* error_message, u32 error_message_size);
    void host_on_session_message(char const* session_id, u32 session_id_size, cdm::MessageType message_type, char const* message, u32 message_size);
    void host_on_session_keys_change(char const* session_id, u32 session_id_size, bool has_additional_usable_key, cdm::KeyInformation const* keys_info, u32 keys_info_count);
    void host_on_expiration_change(char const* session_id, u32 session_id_size, cdm::Time new_expiry_time);
    void host_on_session_closed(char const* session_id, u32 session_id_size);
    void host_send_platform_challenge(char const* service_id, u32 service_id_size, char const* challenge, u32 challenge_size);
    void host_enable_output_protection(u32 desired_protection_mask);
    void host_query_output_protection_status();
    void host_on_deferred_initialization_done(cdm::StreamType stream_type, cdm::Status decoder_status);
    cdm::FileIO* host_create_file_io(cdm::FileIOClient* client);
    void host_request_storage_id(u32 version);

    // FileIO storage helpers.
    bool is_private() const { return m_is_private; }
    ByteString const& storage_directory() const { return m_storage_directory; }
    HashTable<String>& open_files() { return m_open_files; }
    HashMap<String, ByteBuffer>& memory_storage() { return m_memory_storage; }

private:
    class Host10Adapter final : public cdm::Host_10 {
    public:
        explicit Host10Adapter(CdmInstance& owner)
            : m_owner(owner)
        {
        }
        cdm::Buffer* Allocate(u32 capacity) override { return m_owner.host_allocate(capacity); }
        void SetTimer(i64 delay_ms, void* context) override { m_owner.host_set_timer(delay_ms, context); }
        cdm::Time GetCurrentWallTime() override { return m_owner.host_get_current_wall_time(); }
        void OnInitialized(bool success) override { m_owner.host_on_initialized(success); }
        void OnResolveKeyStatusPromise(u32 promise_id, cdm::KeyStatus key_status) override { m_owner.host_on_resolve_key_status_promise(promise_id, key_status); }
        void OnResolveNewSessionPromise(u32 promise_id, char const* session_id, u32 session_id_size) override { m_owner.host_on_resolve_new_session_promise(promise_id, session_id, session_id_size); }
        void OnResolvePromise(u32 promise_id) override { m_owner.host_on_resolve_promise(promise_id); }
        void OnRejectPromise(u32 promise_id, cdm::Exception exception, u32 system_code, char const* error_message, u32 error_message_size) override { m_owner.host_on_reject_promise(promise_id, exception, system_code, error_message, error_message_size); }
        void OnSessionMessage(char const* session_id, u32 session_id_size, cdm::MessageType message_type, char const* message, u32 message_size) override { m_owner.host_on_session_message(session_id, session_id_size, message_type, message, message_size); }
        void OnSessionKeysChange(char const* session_id, u32 session_id_size, bool has_additional_usable_key, cdm::KeyInformation const* keys_info, u32 keys_info_count) override { m_owner.host_on_session_keys_change(session_id, session_id_size, has_additional_usable_key, keys_info, keys_info_count); }
        void OnExpirationChange(char const* session_id, u32 session_id_size, cdm::Time new_expiry_time) override { m_owner.host_on_expiration_change(session_id, session_id_size, new_expiry_time); }
        void OnSessionClosed(char const* session_id, u32 session_id_size) override { m_owner.host_on_session_closed(session_id, session_id_size); }
        void SendPlatformChallenge(char const* service_id, u32 service_id_size, char const* challenge, u32 challenge_size) override { m_owner.host_send_platform_challenge(service_id, service_id_size, challenge, challenge_size); }
        void EnableOutputProtection(u32 desired_protection_mask) override { m_owner.host_enable_output_protection(desired_protection_mask); }
        void QueryOutputProtectionStatus() override { m_owner.host_query_output_protection_status(); }
        void OnDeferredInitializationDone(cdm::StreamType stream_type, cdm::Status decoder_status) override { m_owner.host_on_deferred_initialization_done(stream_type, decoder_status); }
        cdm::FileIO* CreateFileIO(cdm::FileIOClient* client) override { return m_owner.host_create_file_io(client); }
        void RequestStorageId(u32 version) override { m_owner.host_request_storage_id(version); }

    private:
        CdmInstance& m_owner;
    };

    class Host11Adapter final : public cdm::Host_11 {
    public:
        explicit Host11Adapter(CdmInstance& owner)
            : m_owner(owner)
        {
        }
        cdm::Buffer* Allocate(u32 capacity) override { return m_owner.host_allocate(capacity); }
        void SetTimer(i64 delay_ms, void* context) override { m_owner.host_set_timer(delay_ms, context); }
        cdm::Time GetCurrentWallTime() override { return m_owner.host_get_current_wall_time(); }
        void OnInitialized(bool success) override { m_owner.host_on_initialized(success); }
        void OnResolveKeyStatusPromise(u32 promise_id, cdm::KeyStatus key_status) override { m_owner.host_on_resolve_key_status_promise(promise_id, key_status); }
        void OnResolveNewSessionPromise(u32 promise_id, char const* session_id, u32 session_id_size) override { m_owner.host_on_resolve_new_session_promise(promise_id, session_id, session_id_size); }
        void OnResolvePromise(u32 promise_id) override { m_owner.host_on_resolve_promise(promise_id); }
        void OnRejectPromise(u32 promise_id, cdm::Exception exception, u32 system_code, char const* error_message, u32 error_message_size) override { m_owner.host_on_reject_promise(promise_id, exception, system_code, error_message, error_message_size); }
        void OnSessionMessage(char const* session_id, u32 session_id_size, cdm::MessageType message_type, char const* message, u32 message_size) override { m_owner.host_on_session_message(session_id, session_id_size, message_type, message, message_size); }
        void OnSessionKeysChange(char const* session_id, u32 session_id_size, bool has_additional_usable_key, cdm::KeyInformation const* keys_info, u32 keys_info_count) override { m_owner.host_on_session_keys_change(session_id, session_id_size, has_additional_usable_key, keys_info, keys_info_count); }
        void OnExpirationChange(char const* session_id, u32 session_id_size, cdm::Time new_expiry_time) override { m_owner.host_on_expiration_change(session_id, session_id_size, new_expiry_time); }
        void OnSessionClosed(char const* session_id, u32 session_id_size) override { m_owner.host_on_session_closed(session_id, session_id_size); }
        void SendPlatformChallenge(char const* service_id, u32 service_id_size, char const* challenge, u32 challenge_size) override { m_owner.host_send_platform_challenge(service_id, service_id_size, challenge, challenge_size); }
        void EnableOutputProtection(u32 desired_protection_mask) override { m_owner.host_enable_output_protection(desired_protection_mask); }
        void QueryOutputProtectionStatus() override { m_owner.host_query_output_protection_status(); }
        void OnDeferredInitializationDone(cdm::StreamType stream_type, cdm::Status decoder_status) override { m_owner.host_on_deferred_initialization_done(stream_type, decoder_status); }
        cdm::FileIO* CreateFileIO(cdm::FileIOClient* client) override { return m_owner.host_create_file_io(client); }
        void RequestStorageId(u32 version) override { m_owner.host_request_storage_id(version); }
        void ReportMetrics(cdm::MetricName, u64) override { }

    private:
        CdmInstance& m_owner;
    };

    CdmInstance(ByteString storage_directory, bool is_private, bool allow_persistent_state, String cdm_version, CdmCallbacks callbacks);

    static void* get_cdm_host_callback(int host_interface_version, void* user_data);
    Optional<ByteBuffer> compute_storage_id();

    Host10Adapter m_host_10;
    Host11Adapter m_host_11;

    int m_interface_version { 0 };
    cdm::ContentDecryptionModule_10* m_cdm_10 { nullptr };
    cdm::ContentDecryptionModule_11* m_cdm_11 { nullptr };

    ByteString m_storage_directory;
    bool m_is_private { false };
    bool m_allow_persistent_state { false };
    String m_cdm_version;
    CdmCallbacks m_callbacks;

    u64 m_next_timer_id { 1 };
    HashMap<u64, NonnullRefPtr<Core::Timer>> m_timers;
    HashTable<String> m_open_files;
    HashMap<String, ByteBuffer> m_memory_storage;
};

}
