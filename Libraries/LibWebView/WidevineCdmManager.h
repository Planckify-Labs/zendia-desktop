/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/ByteBuffer.h>
#include <AK/ByteString.h>
#include <AK/Error.h>
#include <AK/HashMap.h>
#include <AK/JsonObject.h>
#include <AK/NonnullRefPtr.h>
#include <AK/Optional.h>
#include <AK/RefPtr.h>
#include <AK/String.h>
#include <AK/WeakPtr.h>
#include <AK/kmalloc.h>
#include <LibIPC/TransportHandle.h>
#include <LibMediaClient/CdmClient.h>
#include <LibWebView/Forward.h>

namespace WebView {

// Zendia: Supervises sandboxed `ladybird-cdm` processes per (origin, is_private), routes EME session calls between
// WebContent and the CDM, hands direct decrypt transports to MediaServer, clears per-site CDM storage, and reports
// crashes and capabilities.
class WEBVIEW_API WidevineCdmManager final {
    AK_MAKE_NONCOPYABLE(WidevineCdmManager);
    AK_MAKE_NONMOVABLE(WidevineCdmManager);

public:
    AK_ALLOC_WITH_KMALLOC;

    WidevineCdmManager() = default;
    ~WidevineCdmManager();

    void set_profile_directory(ByteString directory) { m_profile_directory = move(directory); }
    void set_cdm_config(Optional<ByteString> cdm_path, String version, String capabilities_json);

    void create_instance(
        WebContentPage& page,
        u64 request_id,
        String const& origin_key,
        String const& host,
        bool is_private,
        String const& key_system,
        bool allow_distinctive_identifier,
        bool allow_persistent_state);
    void destroy_instance(WebContentPage const& page, u64 instance_id);
    void destroy_instances_for_page(WebContentPage const& page);

    void set_server_certificate(WebContentPage const& page, u64 instance_id, u32 promise_id, ByteBuffer certificate);
    void create_session(WebContentPage const& page, u64 instance_id, u32 promise_id, u8 session_type, u8 init_data_type, ByteBuffer init_data);
    void load_session(WebContentPage const& page, u64 instance_id, u32 promise_id, u8 session_type, String session_id);
    void update_session(WebContentPage const& page, u64 instance_id, u32 promise_id, String session_id, ByteBuffer response);
    void close_session(WebContentPage const& page, u64 instance_id, u32 promise_id, String session_id);
    void remove_session(WebContentPage const& page, u64 instance_id, u32 promise_id, String session_id);

    ErrorOr<IPC::TransportHandle> connect_decrypt_client(u64 owner_child_id, u64 instance_id);

    struct ClearResult {
        bool had_data { false };
        u64 bytes { 0 };
    };
    ClearResult clear_site_data(StringView base_domain, bool dry_run);
    void clear_all_data();

    JsonObject support_info_json() const;

private:
    struct HostProcess : public RefCounted<HostProcess> {
        String key;
        String host;
        bool is_private { false };
        ByteString storage_directory;
        RefPtr<MediaClient::CdmClient> client;
        bool expected_shutdown { false };
    };

    struct InstanceEntry {
        u64 instance_id { 0 };
        NonnullRefPtr<HostProcess> host_process;
        WebContentPage* page { nullptr };
        u64 owner_child_id { 0 };
    };

    void destroy_instance_by_id(u64 instance_id);

    ByteString cdm_storage_root() const;
    ByteString storage_directory_for_origin(StringView origin_key) const;
    ErrorOr<NonnullRefPtr<HostProcess>> ensure_host_process(String const& origin_key, String const& host, bool is_private);
    void handle_host_died(HostProcess& host_process);
    void shutdown_all_hosts();

    ByteString m_profile_directory;
    Optional<ByteString> m_cdm_path;
    String m_cdm_version;
    String m_capabilities_json;

    u64 m_next_instance_id { 1 };
    HashMap<String, NonnullRefPtr<HostProcess>> m_hosts;
    HashMap<u64, InstanceEntry> m_instances;
};

}
