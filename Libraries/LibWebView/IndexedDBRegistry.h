/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/ByteBuffer.h>
#include <AK/HashMap.h>
#include <AK/LexicalPath.h>
#include <AK/NonnullOwnPtr.h>
#include <AK/Optional.h>
#include <AK/String.h>
#include <AK/Time.h>
#include <AK/Vector.h>
#include <AK/kmalloc.h>
#include <LibCore/Timer.h>
#include <LibWebCommon/IndexedDB/Backend.h>
#include <LibWebView/BackgroundDatabaseRead.h>
#include <LibWebView/Export.h>
#include <LibWebView/Forward.h>

namespace WebView {

class WEBVIEW_API IndexedDBClientOwner {
public:
    virtual ~IndexedDBClientOwner() = default;

    virtual void indexed_db_events(u64 client_id, ByteBuffer events) = 0;
};

// Hub binds clients to storage keys derived from their environments; agents can't choose a storage key.
class WEBVIEW_API IndexedDBRegistry {
public:
    AK_ALLOC_WITH_KMALLOC;

    static IndexedDBRegistry& the();

    Optional<u64> connect(BrowsingSession&, String const& storage_key, IndexedDBClientOwner&);

    // Returns false for a request that doesn't decode, which marks the process that sent it as misbehaving.
    bool handle_request(IndexedDBClientOwner&, u64 client_id, ReadonlyBytes request);

    // Answers what the developer tools ask of a client's databases. Returns none for a question that is for another
    // process's client, or doesn't decode.
    Optional<ByteBuffer> inspect(IndexedDBClientOwner&, u64 client_id, ReadonlyBytes inspection);

    void disconnect(IndexedDBClientOwner&, u64 client_id);
    void remove_owner(IndexedDBClientOwner&);
    void remove_session(u64 session_id);

    void clear_site_data_since(BrowsingSession&, UnixDateTime);
    void clear_site_data_of(BrowsingSession&, String const& storage_key);

    u64 usage(BrowsingSession&, String const& storage_key);

private:
    IndexedDBRegistry() = default;

    void clear_storage_keys(BrowsingSession&, ReadonlySpan<String> storage_keys);

    struct Client {
        u64 session_id { 0 };
        String storage_key;
        IndexedDBClientOwner* owner { nullptr };
    };

    // What a client sent while the rows of its storage key are read, or that it went away then, which has no request.
    struct WaitingRequest {
        u64 client_id { 0 };
        Optional<ByteBuffer> request;
    };

    // The rows of a storage key on their way to its session's backend. Everything that the clients of the storage key
    // send waits for them in order, while the main thread goes on with all else.
    struct RowsBeingRead {
        AK_ALLOC_WITH_KMALLOC;

        u64 session_id { 0 };
        String storage_key;
        OwnPtr<BackgroundDatabaseRead> read;
        Vector<WaitingRequest> waiting;
    };

    RowsBeingRead* rows_being_read(u64 session_id, StringView storage_key);
    bool read_rows_in_background(RowsBeingRead&);
    void did_read_rows(u64 session_id, String const& storage_key, u64 epoch, Web::IndexedDB::StorageKeyRows);
    void handle_waiting_requests(Web::IndexedDB::Backend&, Vector<WaitingRequest>);

    Web::IndexedDB::Backend& backend_for_session(BrowsingSession&);
    Web::IndexedDB::Backend& backend_of_client(Client const&);
    void deliver_events(Web::IndexedDB::Backend&);
    void schedule_idle_memory_release();
    void release_idle_memory();
    void free_some_released_memory();

    HashMap<u64, NonnullOwnPtr<Web::IndexedDB::Backend>> m_backends;
    // The files that the stores of the backends are in, for those that are on the disk.
    HashMap<u64, LexicalPath> m_database_paths;
    HashMap<u64, Client> m_clients;
    Vector<NonnullOwnPtr<RowsBeingRead>> m_rows_being_read;
    RefPtr<Core::Timer> m_idle_release_timer;
    RefPtr<Core::Timer> m_free_timer;
    u64 m_next_client_id { 0 };
};

}
