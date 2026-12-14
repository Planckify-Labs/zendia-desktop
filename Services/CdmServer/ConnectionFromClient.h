/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/ByteString.h>
#include <AK/HashMap.h>
#include <AK/NonnullOwnPtr.h>
#include <CdmServer/CdmClientEndpoint.h>
#include <CdmServer/CdmHost.h>
#include <CdmServer/CdmServerEndpoint.h>
#include <LibIPC/ConnectionFromClient.h>

namespace CdmServer {

class ServerState final {
    AK_MAKE_NONCOPYABLE(ServerState);

public:
    ServerState(NonnullOwnPtr<CdmLibrary> library, ByteString storage_directory, bool is_private);

    CdmLibrary const& library() const { return *m_library; }
    ByteString const& storage_directory() const { return m_storage_directory; }
    bool is_private() const { return m_is_private; }

    HashMap<u64, NonnullOwnPtr<CdmInstance>>& instances() { return m_instances; }
    CdmInstance* find_instance(u64 instance_id);

private:
    NonnullOwnPtr<CdmLibrary> m_library;
    ByteString m_storage_directory;
    bool m_is_private { false };
    HashMap<u64, NonnullOwnPtr<CdmInstance>> m_instances;
};

class ConnectionFromClient final
    : public IPC::ConnectionFromClient<CdmClientEndpoint, CdmServerEndpoint> {
    C_OBJECT(ConnectionFromClient);

public:
    enum class Role : u8 {
        Controller,
        DecryptClient,
    };

    ConnectionFromClient(NonnullOwnPtr<IPC::Transport>, Role, ServerState&);
    virtual ~ConnectionFromClient() override;

    virtual void die() override;

private:
    virtual Messages::CdmServer::ConnectNewClientResponse connect_new_client() override;
    virtual Messages::CdmServer::CreateInstanceResponse create_instance(u64 instance_id, String key_system, bool allow_distinctive_identifier, bool allow_persistent_state) override;
    virtual void destroy_instance(u64 instance_id) override;
    virtual void set_server_certificate(u64 instance_id, u32 promise_id, ByteBuffer certificate) override;
    virtual void create_session_and_generate_request(u64 instance_id, u32 promise_id, u8 session_type, u8 init_data_type, ByteBuffer init_data) override;
    virtual void load_session(u64 instance_id, u32 promise_id, u8 session_type, String session_id) override;
    virtual void update_session(u64 instance_id, u32 promise_id, String session_id, ByteBuffer response) override;
    virtual void close_session(u64 instance_id, u32 promise_id, String session_id) override;
    virtual void remove_session(u64 instance_id, u32 promise_id, String session_id) override;
    virtual void decrypt(u64 request_id, u64 instance_id, u8 scheme, ByteBuffer key_id, ByteBuffer iv, Vector<u32> clear_bytes, Vector<u32> protected_bytes, u8 crypt_byte_block, u8 skip_byte_block, i64 timestamp_us, ByteBuffer encrypted_data) override;

    bool verify_controller_role();

    Role m_role;
    ServerState& m_state;
};

}
