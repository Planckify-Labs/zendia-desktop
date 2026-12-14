/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <LibMediaClient/CdmClient.h>

namespace MediaClient {

CdmClient::CdmClient(NonnullOwnPtr<IPC::Transport> transport)
    : IPC::ConnectionToServer<CdmClientEndpoint, CdmServerEndpoint>(*this, move(transport))
{
}

CdmClient::~CdmClient() = default;

void CdmClient::die()
{
    if (on_died)
        on_died();
}

void CdmClient::instance_initialized(u64 instance_id, bool success)
{
    if (on_instance_initialized)
        on_instance_initialized(instance_id, success);
}

void CdmClient::promise_resolved(u64 instance_id, u32 promise_id)
{
    if (on_promise_resolved)
        on_promise_resolved(instance_id, promise_id);
}

void CdmClient::promise_resolved_new_session(u64 instance_id, u32 promise_id, String session_id)
{
    if (on_promise_resolved_new_session)
        on_promise_resolved_new_session(instance_id, promise_id, move(session_id));
}

void CdmClient::promise_rejected(u64 instance_id, u32 promise_id, u8 exception, u32 system_code, String error_message)
{
    if (on_promise_rejected)
        on_promise_rejected(instance_id, promise_id, exception, system_code, move(error_message));
}

void CdmClient::session_message(u64 instance_id, String session_id, u8 message_type, ByteBuffer message)
{
    if (on_session_message)
        on_session_message(instance_id, move(session_id), message_type, move(message));
}

void CdmClient::session_keys_change(u64 instance_id, String session_id, bool has_additional_usable_key, Vector<ByteBuffer> key_ids, Vector<u8> statuses, Vector<u32> system_codes)
{
    if (on_session_keys_change)
        on_session_keys_change(instance_id, move(session_id), has_additional_usable_key, move(key_ids), move(statuses), move(system_codes));
}

void CdmClient::expiration_change(u64 instance_id, String session_id, double new_expiry_time)
{
    if (on_expiration_change)
        on_expiration_change(instance_id, move(session_id), new_expiry_time);
}

void CdmClient::session_closed(u64 instance_id, String session_id)
{
    if (on_session_closed)
        on_session_closed(instance_id, move(session_id));
}

void CdmClient::decrypted(u64 request_id, u8 status, ByteBuffer decrypted_data)
{
    if (on_decrypted)
        on_decrypted(request_id, status, move(decrypted_data));
}

}
