/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/Hex.h>
#include <AK/JsonArray.h>
#include <AK/JsonValue.h>
#include <AK/LexicalPath.h>
#include <LibCore/DirIterator.h>
#include <LibCore/Directory.h>
#include <LibCore/File.h>
#include <LibCore/System.h>
#include <LibFileSystem/FileSystem.h>
#include <LibWebView/Options.h>
#include <LibWebView/HelperProcess.h>
#include <LibWebView/ViewImplementation.h>
#include <LibWebView/WebContentClient.h>
#include <LibWebView/WebContentPage.h>
#include <LibWebView/WebUI/SupportUI.h>
#include <LibWebView/WidevineCdmManager.h>
#include <openssl/evp.h>

namespace WebView {

namespace {

static ByteString sha256_hex(StringView input)
{
    Array<u8, 32> digest {};
    unsigned int len = 0;
    if (EVP_Digest(input.characters_without_null_termination(), input.length(), digest.data(), &len, EVP_sha256(), nullptr) != 1)
        return "default"sv;
    return encode_hex(digest.span());
}

static bool host_matches_base_domain(StringView host, StringView base_domain)
{
    if (host.is_empty() || base_domain.is_empty())
        return false;
    return host.equals_ignoring_ascii_case(base_domain)
        || (host.length() > base_domain.length() + 1
            && host.ends_with(base_domain, CaseSensitivity::CaseInsensitive)
            && host[host.length() - base_domain.length() - 1] == '.');
}

static u64 directory_size_bytes(ByteString const& path)
{
    u64 total = 0;
    Core::DirIterator it(path, Core::DirIterator::SkipParentAndBaseDir);
    if (it.has_error())
        return 0;
    while (it.has_next()) {
        auto full = it.next_full_path();
        if (FileSystem::is_link(full))
            continue;
        if (FileSystem::is_directory(full))
            total += directory_size_bytes(full);
        else if (auto size = FileSystem::size_from_stat(full); !size.is_error())
            total += size.value();
    }
    return total;
}

}

WidevineCdmManager::~WidevineCdmManager()
{
    shutdown_all_hosts();
}

void WidevineCdmManager::set_cdm_config(Optional<ByteString> cdm_path, String version, String capabilities_json)
{
    bool path_changed = m_cdm_path != cdm_path;
    m_cdm_path = move(cdm_path);
    m_cdm_version = move(version);
    m_capabilities_json = move(capabilities_json);

    if (path_changed)
        shutdown_all_hosts();

    SupportUI::platform_features_changed();
}

ByteString WidevineCdmManager::cdm_storage_root() const
{
    if (m_profile_directory.is_empty())
        return {};
    return LexicalPath::join(m_profile_directory, "cdm"sv, "widevine"sv).string();
}

ByteString WidevineCdmManager::storage_directory_for_origin(StringView origin_key) const
{
    auto root = cdm_storage_root();
    if (root.is_empty())
        return {};
    return LexicalPath::join(root, sha256_hex(origin_key)).string();
}

void WidevineCdmManager::shutdown_all_hosts()
{
    auto hosts = move(m_hosts);
    m_instances.clear();
    for (auto& [_, host_process] : hosts) {
        host_process->expected_shutdown = true;
        if (host_process->client) {
            host_process->client->on_died = nullptr;
            host_process->client->shutdown();
        }
    }
}

ErrorOr<NonnullRefPtr<WidevineCdmManager::HostProcess>> WidevineCdmManager::ensure_host_process(String const& origin_key, String const& host, bool is_private)
{
    if (!m_cdm_path.has_value() || m_cdm_path->is_empty())
        return Error::from_string_literal("Widevine CDM is not installed");

    auto map_key = MUST(String::formatted("{}:{}", is_private ? "priv"sv : "norm"sv, origin_key));
    if (auto existing = m_hosts.get(map_key); existing.has_value()) {
        if (existing.value()->client && existing.value()->client->is_open())
            return NonnullRefPtr { *existing.value() };
        m_hosts.remove(map_key);
    }

    ByteString storage_dir;
    if (!is_private) {
        storage_dir = storage_directory_for_origin(origin_key.bytes_as_string_view());
        if (!storage_dir.is_empty()) {
            TRY(Core::Directory::create(storage_dir, Core::Directory::CreateDirectories::Yes));
            auto origin_file_path = LexicalPath::join(storage_dir, ".origin"sv).string();
            if (auto file = Core::File::open(origin_file_path, Core::File::OpenMode::Write | Core::File::OpenMode::Truncate); !file.is_error())
                (void)file.value()->write_until_depleted(host.bytes());
        }
    }

    auto client = TRY(launch_cdm_server_process(0, is_private ? IsPrivate::Yes : IsPrivate::No, *m_cdm_path, storage_dir));

    auto host_process = adopt_ref(*new HostProcess);
    host_process->key = map_key;
    host_process->host = host;
    host_process->is_private = is_private;
    host_process->storage_directory = move(storage_dir);
    host_process->client = client;

    client->on_promise_resolved = [this](u64 instance_id, u32 promise_id) {
        if (auto entry = m_instances.get(instance_id); entry.has_value() && entry->page)
            entry->page->async_zendia_cdm_promise_resolved(instance_id, promise_id);
    };
    client->on_promise_resolved_new_session = [this](u64 instance_id, u32 promise_id, String session_id) {
        if (auto entry = m_instances.get(instance_id); entry.has_value() && entry->page)
            entry->page->async_zendia_cdm_promise_resolved_new_session(instance_id, promise_id, move(session_id));
    };
    client->on_promise_rejected = [this](u64 instance_id, u32 promise_id, u8 exception, u32 system_code, String error_message) {
        if (auto entry = m_instances.get(instance_id); entry.has_value() && entry->page)
            entry->page->async_zendia_cdm_promise_rejected(instance_id, promise_id, exception, system_code, move(error_message));
    };
    client->on_session_message = [this](u64 instance_id, String session_id, u8 message_type, ByteBuffer message) {
        if (auto entry = m_instances.get(instance_id); entry.has_value() && entry->page)
            entry->page->async_zendia_cdm_session_message(instance_id, move(session_id), message_type, message.bytes());
    };
    client->on_session_keys_change = [this](u64 instance_id, String session_id, bool has_additional_usable_key, Vector<ByteBuffer> key_ids, Vector<u8> statuses, Vector<u32> system_codes) {
        if (auto entry = m_instances.get(instance_id); entry.has_value() && entry->page)
            entry->page->async_zendia_cdm_session_keys_change(instance_id, move(session_id), has_additional_usable_key, move(key_ids), move(statuses), move(system_codes));
    };
    client->on_expiration_change = [this](u64 instance_id, String session_id, double new_expiry_time) {
        if (auto entry = m_instances.get(instance_id); entry.has_value() && entry->page)
            entry->page->async_zendia_cdm_expiration_change(instance_id, move(session_id), new_expiry_time);
    };
    client->on_session_closed = [this](u64 instance_id, String session_id) {
        if (auto entry = m_instances.get(instance_id); entry.has_value() && entry->page)
            entry->page->async_zendia_cdm_session_closed(instance_id, move(session_id));
    };
    client->on_died = [this, host_process]() {
        handle_host_died(*host_process);
    };

    m_hosts.set(map_key, host_process);
    return host_process;
}

void WidevineCdmManager::handle_host_died(HostProcess& host_process)
{
    if (auto existing = m_hosts.get(host_process.key); existing.has_value() && existing.value() == &host_process)
        m_hosts.remove(host_process.key);

    Vector<u64> dead_ids;
    HashTable<ViewImplementation*> notified_views;
    for (auto const& [id, entry] : m_instances) {
        if (entry.host_process.ptr() == &host_process)
            dead_ids.append(id);
    }

    for (auto id : dead_ids) {
        auto entry = m_instances.take(id);
        if (!entry.has_value() || !entry->page)
            continue;
        entry->page->async_zendia_cdm_crashed(id);
        if (!host_process.expected_shutdown) {
            if (auto* view = entry->page->view_if_exists(); view && view->on_zendia_widevine_crashed) {
                if (notified_views.set(view) == HashSetResult::InsertedNewEntry)
                    view->on_zendia_widevine_crashed(m_cdm_version);
            }
        }
    }
}

void WidevineCdmManager::create_instance(
    WebContentPage& page,
    u64 request_id,
    String const& origin_key,
    String const& host,
    bool is_private,
    String const& key_system,
    bool allow_distinctive_identifier,
    bool allow_persistent_state)
{
    auto host_or_error = ensure_host_process(origin_key, host, is_private);
    if (host_or_error.is_error()) {
        dbgln("WidevineCdmManager: could not launch CDM host: {}", host_or_error.error());
        page.async_zendia_cdm_created(request_id, 0, false);
        return;
    }

    auto host_process = host_or_error.release_value();
    auto instance_id = m_next_instance_id++;
    bool effective_persistent = !is_private && allow_persistent_state;

    auto response = host_process->client->send_sync_but_allow_failure<Messages::CdmServer::CreateInstance>(
        instance_id, key_system, allow_distinctive_identifier, effective_persistent);
    if (!response || !response->ok()) {
        page.async_zendia_cdm_created(request_id, 0, false);
        return;
    }

    if (!response->cdm_version().is_empty() && m_cdm_version.is_empty())
        m_cdm_version = response->cdm_version();

    m_instances.set(instance_id, InstanceEntry {
        .instance_id = instance_id,
        .host_process = move(host_process),
        .page = &page,
        .owner_child_id = page.client().child_id(),
    });
    page.async_zendia_cdm_created(request_id, instance_id, true);
}

void WidevineCdmManager::destroy_instance_by_id(u64 instance_id)
{
    auto entry = m_instances.take(instance_id);
    if (!entry.has_value())
        return;
    if (entry->host_process->client && entry->host_process->client->is_open())
        entry->host_process->client->async_destroy_instance(instance_id);
}

void WidevineCdmManager::destroy_instance(WebContentPage const& page, u64 instance_id)
{
    auto entry = m_instances.get(instance_id);
    if (!entry.has_value() || entry->page != &page)
        return;
    destroy_instance_by_id(instance_id);
}

void WidevineCdmManager::destroy_instances_for_page(WebContentPage const& page)
{
    Vector<u64> ids;
    for (auto const& [id, entry] : m_instances) {
        if (entry.page == &page)
            ids.append(id);
    }
    for (auto id : ids)
        destroy_instance_by_id(id);
}

void WidevineCdmManager::set_server_certificate(WebContentPage const& page, u64 instance_id, u32 promise_id, ByteBuffer certificate)
{
    auto entry = m_instances.get(instance_id);
    if (!entry.has_value() || entry->page != &page || !entry->host_process->client || !entry->host_process->client->is_open())
        return;
    entry->host_process->client->async_set_server_certificate(instance_id, promise_id, certificate.bytes());
}

void WidevineCdmManager::create_session(WebContentPage const& page, u64 instance_id, u32 promise_id, u8 session_type, u8 init_data_type, ByteBuffer init_data)
{
    auto entry = m_instances.get(instance_id);
    if (!entry.has_value() || entry->page != &page || !entry->host_process->client || !entry->host_process->client->is_open())
        return;
    entry->host_process->client->async_create_session_and_generate_request(instance_id, promise_id, session_type, init_data_type, init_data.bytes());
}

void WidevineCdmManager::load_session(WebContentPage const& page, u64 instance_id, u32 promise_id, u8 session_type, String session_id)
{
    auto entry = m_instances.get(instance_id);
    if (!entry.has_value() || entry->page != &page || !entry->host_process->client || !entry->host_process->client->is_open())
        return;
    entry->host_process->client->async_load_session(instance_id, promise_id, session_type, move(session_id));
}

void WidevineCdmManager::update_session(WebContentPage const& page, u64 instance_id, u32 promise_id, String session_id, ByteBuffer response)
{
    auto entry = m_instances.get(instance_id);
    if (!entry.has_value() || entry->page != &page || !entry->host_process->client || !entry->host_process->client->is_open())
        return;
    entry->host_process->client->async_update_session(instance_id, promise_id, move(session_id), response.bytes());
}

void WidevineCdmManager::close_session(WebContentPage const& page, u64 instance_id, u32 promise_id, String session_id)
{
    auto entry = m_instances.get(instance_id);
    if (!entry.has_value() || entry->page != &page || !entry->host_process->client || !entry->host_process->client->is_open())
        return;
    entry->host_process->client->async_close_session(instance_id, promise_id, move(session_id));
}

void WidevineCdmManager::remove_session(WebContentPage const& page, u64 instance_id, u32 promise_id, String session_id)
{
    auto entry = m_instances.get(instance_id);
    if (!entry.has_value() || entry->page != &page || !entry->host_process->client || !entry->host_process->client->is_open())
        return;
    entry->host_process->client->async_remove_session(instance_id, promise_id, move(session_id));
}

ErrorOr<IPC::TransportHandle> WidevineCdmManager::connect_decrypt_client(u64 owner_child_id, u64 instance_id)
{
    auto entry = m_instances.get(instance_id);
    if (!entry.has_value() || entry->owner_child_id != owner_child_id || !entry->host_process->client || !entry->host_process->client->is_open())
        return Error::from_string_literal("CDM instance not found, unauthorized, or disconnected");

    auto response = entry->host_process->client->send_sync_but_allow_failure<Messages::CdmServer::ConnectNewClient>();
    if (!response || !response->handle().has_value())
        return Error::from_string_literal("Failed to connect decrypt client to CdmServer");
    return response->take_handle().release_value();
}

WidevineCdmManager::ClearResult WidevineCdmManager::clear_site_data(StringView base_domain, bool dry_run)
{
    ClearResult result;
    if (base_domain.is_empty())
        return result;

    if (!dry_run) {
        Vector<String> host_keys_to_stop;
        for (auto const& [key, hp] : m_hosts) {
            if (host_matches_base_domain(hp->host.bytes_as_string_view(), base_domain))
                host_keys_to_stop.append(key);
        }
        for (auto const& key : host_keys_to_stop) {
            if (auto hp = m_hosts.take(key); hp.has_value()) {
                hp.value()->expected_shutdown = true;
                if (hp.value()->client) {
                    hp.value()->client->on_died = nullptr;
                    hp.value()->client->shutdown();
                }
            }
        }
    }

    auto root = cdm_storage_root();
    if (root.is_empty() || !FileSystem::exists(root))
        return result;

    Core::DirIterator it(root, Core::DirIterator::SkipParentAndBaseDir);
    if (it.has_error())
        return result;
    while (it.has_next()) {
        auto dir_path = it.next_full_path();
        auto origin_file_path = LexicalPath::join(dir_path, ".origin"sv).string();
        auto file = Core::File::open(origin_file_path, Core::File::OpenMode::Read);
        if (file.is_error())
            continue;
        auto contents = file.value()->read_until_eof();
        if (contents.is_error())
            continue;
        auto host = StringView { contents.value().bytes() }.trim_whitespace();
        if (!host_matches_base_domain(host, base_domain))
            continue;
        result.had_data = true;
        if (dry_run)
            result.bytes += directory_size_bytes(dir_path);
        else
            (void)FileSystem::remove(dir_path, FileSystem::RecursionMode::Allowed);
    }
    return result;
}

void WidevineCdmManager::clear_all_data()
{
    shutdown_all_hosts();
    auto root = cdm_storage_root();
    if (!root.is_empty() && FileSystem::exists(root))
        (void)FileSystem::remove(root, FileSystem::RecursionMode::Allowed);
}

JsonObject WidevineCdmManager::support_info_json() const
{
    JsonObject root;
    JsonArray modules;

    JsonObject clear_key;
    clear_key.set("key_system"sv, "org.w3.clearkey"sv);
    clear_key.set("name"sv, "Clear Key Content Decryption Module"sv);
    clear_key.set("version"sv, "Built-in"sv);
    clear_key.set("status"sv, "Available"sv);
    clear_key.set("capabilities"sv, "cenc, cbcs, keyids, webm (temporary)"sv);
    modules.must_append(move(clear_key));

    JsonObject widevine;
    widevine.set("key_system"sv, "com.widevine.alpha"sv);
    widevine.set("name"sv, "Widevine Content Decryption Module provided by Google Inc."sv);
    widevine.set("version"sv, m_cdm_version.is_empty() ? "Not installed"_string : m_cdm_version);
    widevine.set("status"sv, m_cdm_path.has_value() && !m_cdm_path->is_empty() ? "Available"sv : "Not installed or disabled"sv);
    if (!m_capabilities_json.is_empty()) {
        if (auto parsed = JsonValue::from_string(m_capabilities_json); !parsed.is_error())
            widevine.set("capabilities_data"sv, parsed.release_value());
    }
    widevine.set("capabilities"sv, m_capabilities_json.is_empty() ? "None"_string : m_capabilities_json);
    modules.must_append(move(widevine));

    root.set("content_decryption_modules"sv, move(modules));
    return root;
}

}
