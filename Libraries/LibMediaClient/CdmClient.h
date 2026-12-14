/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/ByteBuffer.h>
#include <AK/Function.h>
#include <AK/String.h>
#include <AK/Vector.h>
#include <CdmServer/CdmClientEndpoint.h>
#include <CdmServer/CdmServerEndpoint.h>
#include <LibIPC/ConnectionToServer.h>

namespace MediaClient {

class CdmClient final
    : public IPC::ConnectionToServer<CdmClientEndpoint, CdmServerEndpoint>
    , public CdmClientEndpoint {
    C_OBJECT_ABSTRACT(CdmClient);

public:
    explicit CdmClient(NonnullOwnPtr<IPC::Transport>);
    virtual ~CdmClient() override;

    Function<void()> on_died;
    Function<void(u64 instance_id, bool success)> on_instance_initialized;
    Function<void(u64 instance_id, u32 promise_id)> on_promise_resolved;
    Function<void(u64 instance_id, u32 promise_id, String session_id)> on_promise_resolved_new_session;
    Function<void(u64 instance_id, u32 promise_id, u8 exception, u32 system_code, String error_message)> on_promise_rejected;
    Function<void(u64 instance_id, String session_id, u8 message_type, ByteBuffer message)> on_session_message;
    Function<void(u64 instance_id, String session_id, bool has_additional_usable_key, Vector<ByteBuffer> key_ids, Vector<u8> statuses, Vector<u32> system_codes)> on_session_keys_change;
    Function<void(u64 instance_id, String session_id, double new_expiry_time)> on_expiration_change;
    Function<void(u64 instance_id, String session_id)> on_session_closed;
    Function<void(u64 request_id, u8 status, ByteBuffer decrypted_data)> on_decrypted;

private:
    virtual void die() override;
    virtual void instance_initialized(u64 instance_id, bool success) override;
    virtual void promise_resolved(u64 instance_id, u32 promise_id) override;
    virtual void promise_resolved_new_session(u64 instance_id, u32 promise_id, String session_id) override;
    virtual void promise_rejected(u64 instance_id, u32 promise_id, u8 exception, u32 system_code, String error_message) override;
    virtual void session_message(u64 instance_id, String session_id, u8 message_type, ByteBuffer message) override;
    virtual void session_keys_change(u64 instance_id, String session_id, bool has_additional_usable_key, Vector<ByteBuffer> key_ids, Vector<u8> statuses, Vector<u32> system_codes) override;
    virtual void expiration_change(u64 instance_id, String session_id, double new_expiry_time) override;
    virtual void session_closed(u64 instance_id, String session_id) override;
    virtual void decrypted(u64 request_id, u8 status, ByteBuffer decrypted_data) override;
};

}
