/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/AnyOf.h>
#include <AK/AtomicRefCounted.h>
#include <AK/kmalloc.h>
#include <LibWebView/BrowsingSession.h>
#include <LibWebView/IndexedDBRegistry.h>
#include <LibWebView/IndexedDBStore.h>

namespace WebView {

static constexpr auto indexed_db_idle_release_delay = AK::Duration::from_milliseconds(2500);
static constexpr auto indexed_db_open_park_delay = AK::Duration::from_milliseconds(15000);
static constexpr auto indexed_db_free_interval = AK::Duration::from_milliseconds(8);
static constexpr auto indexed_db_free_time = AK::Duration::from_milliseconds(3);
static constexpr auto indexed_db_longest_release_delay = AK::Duration::from_seconds(3600);

IndexedDBRegistry& IndexedDBRegistry::the()
{
    static auto* registry = new IndexedDBRegistry;
    return *registry;
}

Web::IndexedDB::Backend& IndexedDBRegistry::backend_for_session(BrowsingSession& session)
{
    return *m_backends.ensure(session.id(), [&] {
        if (session.indexed_db_store && session.indexed_db_store->database_path().has_value())
            m_database_paths.set(session.id(), *session.indexed_db_store->database_path());
        if (session.indexed_db_store)
            return make<Web::IndexedDB::Backend>(*session.indexed_db_store);
        return make<Web::IndexedDB::Backend>();
    });
}

// NB: A client's session made its backend when the client connected, and both go away together.
Web::IndexedDB::Backend& IndexedDBRegistry::backend_of_client(Client const& client)
{
    return *m_backends.get(client.session_id).value();
}

Optional<u64> IndexedDBRegistry::connect(BrowsingSession& session, String const& storage_key, IndexedDBClientOwner& owner)
{
    auto client_id = ++m_next_client_id;
    m_clients.set(client_id, { session.id(), storage_key, &owner });
    backend_for_session(session).connect_client(client_id, storage_key);
    schedule_idle_memory_release();
    return client_id;
}

bool IndexedDBRegistry::handle_request(IndexedDBClientOwner& owner, u64 client_id, ReadonlyBytes request)
{
    auto client = m_clients.get(client_id);
    // NB: A request can trail a client that its process just disconnected; only another process's client is a lie.
    if (!client.has_value())
        return true;
    if (client->owner != &owner)
        return false;
    auto& backend = backend_of_client(*client);

    // NB: Reading the databases of a site can take many seconds, during which the main thread would answer neither the
    //     UI nor any page. So its requests wait for that instead, in the order they came.
    auto* rows = rows_being_read(client->session_id, client->storage_key);
    if (rows || m_database_paths.contains(client->session_id)) {
        auto needs = backend.request_needs(client_id, request);
        if (needs == Web::IndexedDB::Backend::RequestNeeds::NotARequest)
            return false;
        if (!rows && needs == Web::IndexedDB::Backend::RequestNeeds::Rows) {
            auto new_rows = make<RowsBeingRead>();
            new_rows->session_id = client->session_id;
            new_rows->storage_key = client->storage_key;
            if (read_rows_in_background(*new_rows)) {
                rows = new_rows.ptr();
                m_rows_being_read.append(move(new_rows));
            }
        }
        if (rows) {
            rows->waiting.append({ client_id, MUST(ByteBuffer::copy(request)) });
            return true;
        }
    }

    if (!backend.handle_request(client_id, request))
        return false;
    deliver_events(backend);
    schedule_idle_memory_release();
    return true;
}

IndexedDBRegistry::RowsBeingRead* IndexedDBRegistry::rows_being_read(u64 session_id, StringView storage_key)
{
    for (auto& rows : m_rows_being_read) {
        if (rows->session_id == session_id && rows->storage_key == storage_key)
            return rows.ptr();
    }
    return nullptr;
}

// Returns false if no thread can be had for it, and the backend has to read the rows itself.
bool IndexedDBRegistry::read_rows_in_background(RowsBeingRead& rows)
{
    struct Result : public AtomicRefCounted<Result> {
        Web::IndexedDB::StorageKeyRows rows;
    };
    auto result = adopt_ref(*new Result);
    auto epoch = m_backends.get(rows.session_id).value()->epoch(rows.storage_key);
    auto read = BackgroundDatabaseRead::start(
        *m_database_paths.get(rows.session_id),
        [result, storage_key = rows.storage_key.to_byte_string()](Database::Database& database) {
            auto store = IndexedDBStore::create(database);
            if (store.is_error()) {
                warnln("Unable to read IndexedDB databases in the background: {}", store.error());
                return;
            }
            result->rows = Web::IndexedDB::StorageKeyRows::read(*store.value(), storage_key);
        },
        [this, result, epoch, session_id = rows.session_id, storage_key = rows.storage_key] {
            did_read_rows(session_id, storage_key, epoch, move(result->rows));
        });
    if (read.is_error()) {
        warnln("Unable to read IndexedDB databases in the background: {}", read.error());
        return false;
    }
    rows.read = read.release_value();
    return true;
}

void IndexedDBRegistry::did_read_rows(u64 session_id, String const& storage_key, u64 epoch, Web::IndexedDB::StorageKeyRows read_rows)
{
    // NB: A session that ended took what was being read for it along.
    auto* rows = rows_being_read(session_id, storage_key);
    VERIFY(rows);
    auto& backend = *m_backends.get(session_id).value();
    if (!backend.adopt_rows(storage_key, epoch, move(read_rows)) && read_rows_in_background(*rows))
        return;

    auto waiting = move(rows->waiting);
    m_rows_being_read.remove_first_matching([&](auto const& entry) { return entry.ptr() == rows; });
    handle_waiting_requests(backend, move(waiting));
    schedule_idle_memory_release();
}

void IndexedDBRegistry::handle_waiting_requests(Web::IndexedDB::Backend& backend, Vector<WaitingRequest> waiting)
{
    for (auto const& entry : waiting) {
        if (entry.request.has_value())
            (void)backend.handle_request(entry.client_id, *entry.request);
        else
            backend.disconnect_client(entry.client_id);
    }
    deliver_events(backend);
}

Optional<ByteBuffer> IndexedDBRegistry::inspect(IndexedDBClientOwner& owner, u64 client_id, ReadonlyBytes inspection)
{
    auto client = m_clients.get(client_id);
    if (!client.has_value())
        return ByteBuffer {};
    if (client->owner != &owner)
        return {};
    auto& backend = backend_of_client(*client);
    auto result = backend.inspect(client_id, inspection);
    deliver_events(backend);
    schedule_idle_memory_release();
    return result;
}

void IndexedDBRegistry::disconnect(IndexedDBClientOwner& owner, u64 client_id)
{
    auto client = m_clients.get(client_id);
    if (!client.has_value() || client->owner != &owner)
        return;
    // NB: The client is a reference into the table, so its backend is found before the entry goes.
    auto& backend = backend_of_client(*client);
    // NB: What the client sent before still counts, such as a transaction that it committed as its page closed.
    if (auto* rows = rows_being_read(client->session_id, client->storage_key); rows && any_of(rows->waiting, [&](auto const& entry) { return entry.client_id == client_id; })) {
        m_clients.remove(client_id);
        rows->waiting.append({ client_id, {} });
        return;
    }
    m_clients.remove(client_id);
    backend.disconnect_client(client_id);
    deliver_events(backend);
    schedule_idle_memory_release();
}

void IndexedDBRegistry::schedule_idle_memory_release()
{
    if (!m_idle_release_timer) {
        m_idle_release_timer = Core::Timer::create_single_shot(indexed_db_idle_release_delay, [this] {
            release_idle_memory();
        });
    }
    // NB: A timer that runs already isn't started again: One site that is always busy would keep the databases of all
    //     others in memory. The backend knows when each was used.
    if (!m_idle_release_timer->is_active() || m_idle_release_timer->interval() > indexed_db_idle_release_delay)
        m_idle_release_timer->restart(indexed_db_idle_release_delay);
}

void IndexedDBRegistry::release_idle_memory()
{
    bool released_any = false;
    Optional<AK::Duration> next_release;
    for (auto& [_, backend] : m_backends) {
        released_any |= backend->release_idle_memory(indexed_db_idle_release_delay, indexed_db_open_park_delay);
        if (auto time = backend->time_until_next_release(indexed_db_idle_release_delay, indexed_db_open_park_delay); time.has_value())
            next_release = min(next_release.value_or(*time), *time);
    }
    if (next_release.has_value())
        m_idle_release_timer->restart(clamp(*next_release, indexed_db_idle_release_delay, indexed_db_longest_release_delay));
    if (!released_any)
        return;

    ak_release_idle_thread_memory();
    // NB: The thread that read the rows ended. This makes its memory this thread's, so that what is freed next is really
    //     free, and isn't left to be gone through at once.
    ak_kmalloc_collect();
    if (!m_free_timer) {
        m_free_timer = Core::Timer::create_single_shot(indexed_db_free_interval, [this] {
            free_some_released_memory();
        });
    }
    m_free_timer->start();
}

// Frees the memory of a large site a little at a time, with pauses for the UI and the pages, which wait for this thread.
void IndexedDBRegistry::free_some_released_memory()
{
    bool has_more = false;
    for (auto& [_, backend] : m_backends)
        has_more |= backend->free_released_memory(indexed_db_free_time);
    ak_kmalloc_collect();
    if (has_more)
        m_free_timer->restart();
}

void IndexedDBRegistry::remove_owner(IndexedDBClientOwner& owner)
{
    Vector<u64> client_ids;
    for (auto const& [client_id, client] : m_clients) {
        if (client.owner == &owner)
            client_ids.append(client_id);
    }
    for (auto client_id : client_ids)
        disconnect(owner, client_id);
}

void IndexedDBRegistry::remove_session(u64 session_id)
{
    m_rows_being_read.remove_all_matching([&](auto const& rows) { return rows->session_id == session_id; });
    m_clients.remove_all_matching([&](auto, auto const& client) { return client.session_id == session_id; });
    m_database_paths.remove(session_id);
    m_backends.remove(session_id);
}

u64 IndexedDBRegistry::usage(BrowsingSession& session, String const& storage_key)
{
    auto& backend = backend_for_session(session);
    if (auto usage = backend.known_usage(storage_key); usage.has_value())
        return *usage;
    // NB: Pages ask for this synchronously and are promised a rough estimate, so it is not worth reading all rows.
    return session.indexed_db_store ? session.indexed_db_store->estimate_size_of(storage_key) : backend.usage(storage_key);
}

void IndexedDBRegistry::clear_site_data_since(BrowsingSession& session, UnixDateTime since)
{
    Vector<String> storage_keys;
    if (session.indexed_db_store)
        storage_keys = session.indexed_db_store->storage_keys_written_since(since);

    if (auto backend = m_backends.get(session.id()); backend.has_value()) {
        for (auto& storage_key : (*backend)->storage_keys_written_since(since)) {
            if (!storage_keys.contains_slow(storage_key))
                storage_keys.append(move(storage_key));
        }
    }
    clear_storage_keys(session, storage_keys);
}

void IndexedDBRegistry::clear_site_data_of(BrowsingSession& session, String const& storage_key)
{
    clear_storage_keys(session, ReadonlySpan<String> { &storage_key, 1 });
}

void IndexedDBRegistry::clear_storage_keys(BrowsingSession& session, ReadonlySpan<String> storage_keys)
{
    // NB: A session that no agent used IndexedDB in yet has no backend, and only rows from earlier runs.
    Vector<String> kept;
    if (auto backend = m_backends.get(session.id()); backend.has_value()) {
        for (auto const& storage_key : storage_keys) {
            if (!(*backend)->clear_storage_key(storage_key)) {
                warnln("Unable to delete the IndexedDB databases of {} from the profile; they stay", storage_key);
                kept.append(storage_key);
            }
        }
        deliver_events(**backend);
    }

    // Delete unloaded keys too, preserving failed deletions so persisted rows still match the backend.
    if (session.indexed_db_store) {
        for (auto const& storage_key : storage_keys) {
            if (!kept.contains_slow(storage_key))
                session.indexed_db_store->delete_storage_key(storage_key);
        }
    }
}

void IndexedDBRegistry::deliver_events(Web::IndexedDB::Backend& backend)
{
    backend.take_events([&](u64 client_id, ReadonlyBytes bytes) {
        auto client = m_clients.get(client_id);
        if (!client.has_value())
            return;
        // NB: The backend handed these events over for good, so they can't be dropped: The client's requests would
        //     wait for them forever.
        client->owner->indexed_db_events(client_id, MUST(ByteBuffer::copy(bytes)));
    });
}

}
