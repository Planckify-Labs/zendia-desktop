/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <LibCore/System.h>
#include <LibWebCommon/IndexedDB/Backend.h>
#include <LibWebCommon/RustFFI.h>

namespace Web::IndexedDB {

static void limit_to_memory(FFI::IndexedDbBackend* backend)
{
    // NB: A memory size too small to be right means it couldn't be read, and a fixed limit stands in.
    static constexpr u64 smallest_plausible_memory = 256 * MiB;
    static constexpr u64 fallback_limit = 1 * GiB;
    auto memory = Core::System::physical_memory_bytes();
    FFI::rust_indexed_db_backend_set_session_limit(backend, memory >= smallest_plausible_memory ? memory / 4 : fallback_limit);
}

Backend::Backend()
    : m_backend(FFI::rust_indexed_db_backend_create())
{
    limit_to_memory(m_backend);
}

static FFI::IndexedDbPersistenceCallbacks callbacks_for(BackendPersistence& persistence)
{
    return {
        .context = &persistence,
        .load = [](void* context, u8 const* storage_key, size_t storage_key_length, u64 largest_value, void* sink, auto on_database, auto on_record) {
            BackendPersistence::OnDatabase const hand_over_database = [&](ReadonlyBytes name, ReadonlyBytes metadata) {
                on_database(sink, name.data(), name.size(), metadata.data(), metadata.size());
            };
            BackendPersistence::OnRecord const hand_over_record = [&](ReadonlyBytes database, u64 store, ReadonlyBytes key, ReadonlyBytes value, u64 value_size, ReadonlyBytes index_keys) {
                on_record(sink, database.data(), database.size(), store, key.data(), key.size(), value.data(), value.size(), value_size, index_keys.data(), index_keys.size());
            };
            return static_cast<BackendPersistence*>(context)->load(StringView { storage_key, storage_key_length }, largest_value, hand_over_database, hand_over_record); },
        .read_value = [](void* context, u8 const* storage_key, size_t storage_key_length, u8 const* database, size_t database_length, u64 store, u8 const* key, size_t key_length, void* sink, auto on_value) {
            auto value = static_cast<BackendPersistence*>(context)->read_value(StringView { storage_key, storage_key_length }, { database, database_length }, store, { key, key_length });
            if (value.has_value())
                on_value(sink, value->data(), value->size());
            return value.has_value(); },
        .begin_write = [](void* context, u8 const* storage_key, size_t storage_key_length, u8 const* database, size_t database_length) { static_cast<BackendPersistence*>(context)->begin_write(StringView { storage_key, storage_key_length }, { database, database_length }); },
        .put_metadata = [](void* context, u8 const* metadata, size_t length) { static_cast<BackendPersistence*>(context)->put_metadata({ metadata, length }); },
        .put_record = [](void* context, u64 store, u8 const* key, size_t key_length, u8 const* value, size_t value_length, u8 const* index_keys, size_t index_keys_length) { static_cast<BackendPersistence*>(context)->put_record(store, { key, key_length }, { value, value_length }, { index_keys, index_keys_length }); },
        .put_index_keys = [](void* context, u64 store, u8 const* key, size_t key_length, u8 const* index_keys, size_t index_keys_length) { static_cast<BackendPersistence*>(context)->put_index_keys(store, { key, key_length }, { index_keys, index_keys_length }); },
        .delete_record = [](void* context, u64 store, u8 const* key, size_t key_length) { static_cast<BackendPersistence*>(context)->delete_record(store, { key, key_length }); },
        .delete_store = [](void* context, u64 store) { static_cast<BackendPersistence*>(context)->delete_store(store); },
        .delete_database = [](void* context) { static_cast<BackendPersistence*>(context)->delete_database(); },
        .end_write = [](void* context, bool durable) { return static_cast<BackendPersistence*>(context)->end_write(durable); },
    };
}

Backend::Backend(BackendPersistence& persistence)
    : m_backend(FFI::rust_indexed_db_backend_create_persistent(callbacks_for(persistence)))
{
    limit_to_memory(m_backend);
}

StorageKeyRows StorageKeyRows::read(BackendPersistence& persistence, StringView storage_key)
{
    StorageKeyRows rows;
    rows.m_rows = FFI::rust_indexed_db_read_storage_key(callbacks_for(persistence), reinterpret_cast<u8 const*>(storage_key.characters_without_null_termination()), storage_key.length());
    return rows;
}

StorageKeyRows::~StorageKeyRows()
{
    if (m_rows)
        FFI::rust_indexed_db_storage_key_rows_destroy(m_rows);
}

Backend::~Backend()
{
    FFI::rust_indexed_db_backend_destroy(m_backend);
}

void Backend::connect_client(u64 client_id, StringView storage_key)
{
    FFI::rust_indexed_db_backend_connect_client(m_backend, client_id, reinterpret_cast<u8 const*>(storage_key.characters_without_null_termination()), storage_key.length());
}

void Backend::disconnect_client(u64 client_id)
{
    FFI::rust_indexed_db_backend_disconnect_client(m_backend, client_id);
}

bool Backend::handle_request(u64 client_id, ReadonlyBytes request)
{
    return FFI::rust_indexed_db_backend_handle(m_backend, client_id, request.data(), request.size());
}

Backend::RequestNeeds Backend::request_needs(u64 client_id, ReadonlyBytes request) const
{
    switch (FFI::rust_indexed_db_backend_request_needs(m_backend, client_id, request.data(), request.size())) {
    case FFI::IndexedDbRequestNeeds::Nothing:
        return RequestNeeds::Nothing;
    case FFI::IndexedDbRequestNeeds::Rows:
        return RequestNeeds::Rows;
    case FFI::IndexedDbRequestNeeds::NotARequest:
        return RequestNeeds::NotARequest;
    }
    VERIFY_NOT_REACHED();
}

u64 Backend::epoch(StringView storage_key) const
{
    return FFI::rust_indexed_db_backend_epoch(m_backend, reinterpret_cast<u8 const*>(storage_key.characters_without_null_termination()), storage_key.length());
}

bool Backend::adopt_rows(StringView storage_key, u64 epoch, StorageKeyRows rows)
{
    return FFI::rust_indexed_db_backend_adopt_rows(m_backend, reinterpret_cast<u8 const*>(storage_key.characters_without_null_termination()), storage_key.length(), epoch, exchange(rows.m_rows, nullptr));
}

Optional<ByteBuffer> Backend::inspect(u64 client_id, ReadonlyBytes inspection)
{
    Optional<ByteBuffer> result;
    auto decoded = FFI::rust_indexed_db_backend_inspect(m_backend, client_id, inspection.data(), inspection.size(), &result, [](void* context, u8 const* bytes, size_t length) {
        auto& result = *static_cast<Optional<ByteBuffer>*>(context);
        result = MUST(ByteBuffer::copy(bytes, length));
    });
    if (!decoded)
        return {};
    return result;
}

void Backend::take_events(Function<void(u64 client_id, ReadonlyBytes events)> const& callback)
{
    FFI::rust_indexed_db_backend_take_events(m_backend, const_cast<void*>(static_cast<void const*>(&callback)), [](void* context, u64 client_id, u8 const* bytes, size_t length) {
        auto const& callback = *static_cast<Function<void(u64, ReadonlyBytes)> const*>(context);
        callback(client_id, { bytes, length });
    });
}

Vector<String> Backend::storage_keys_written_since(UnixDateTime since) const
{
    Vector<String> storage_keys;
    auto since_milliseconds = static_cast<u64>(max<i64>(since.milliseconds_since_epoch(), 0));
    FFI::rust_indexed_db_backend_storage_keys_written_since(m_backend, since_milliseconds, &storage_keys, [](void* context, u8 const* bytes, size_t length) {
        static_cast<Vector<String>*>(context)->append(MUST(String::from_utf8(StringView { bytes, length })));
    });
    return storage_keys;
}

u64 Backend::usage(StringView storage_key)
{
    return FFI::rust_indexed_db_backend_usage(m_backend, reinterpret_cast<u8 const*>(storage_key.characters_without_null_termination()), storage_key.length());
}

Optional<u64> Backend::known_usage(StringView storage_key) const
{
    auto usage = FFI::rust_indexed_db_backend_known_usage(m_backend, reinterpret_cast<u8 const*>(storage_key.characters_without_null_termination()), storage_key.length());
    if (usage < 0)
        return {};
    return static_cast<u64>(usage);
}

bool Backend::clear_storage_key(StringView storage_key)
{
    return FFI::rust_indexed_db_backend_clear_storage_key(m_backend, reinterpret_cast<u8 const*>(storage_key.characters_without_null_termination()), storage_key.length());
}

bool Backend::release_idle_memory(AK::Duration unload_after, AK::Duration park_after)
{
    return FFI::rust_indexed_db_backend_release_idle_memory(m_backend, unload_after.to_milliseconds(), park_after.to_milliseconds());
}

bool Backend::free_released_memory(AK::Duration time)
{
    return FFI::rust_indexed_db_backend_free_released_memory(m_backend, time.to_milliseconds());
}

Optional<AK::Duration> Backend::time_until_next_release(AK::Duration unload_after, AK::Duration park_after) const
{
    auto milliseconds = FFI::rust_indexed_db_backend_milliseconds_until_next_release(m_backend, unload_after.to_milliseconds(), park_after.to_milliseconds());
    if (milliseconds < 0)
        return {};
    return AK::Duration::from_milliseconds(milliseconds);
}

}
