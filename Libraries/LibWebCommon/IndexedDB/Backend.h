/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/ByteBuffer.h>
#include <AK/Function.h>
#include <AK/Noncopyable.h>
#include <AK/Optional.h>
#include <AK/Span.h>
#include <AK/StdLibExtras.h>
#include <AK/String.h>
#include <AK/StringView.h>
#include <AK/Time.h>
#include <AK/Vector.h>
#include <AK/kmalloc.h>
#include <LibWebCommon/Export.h>

namespace Web::FFI {

struct IndexedDbBackend;
struct IndexedDbStorageKeyRows;

}

namespace Web::IndexedDB {

// Persistence receives opaque metadata and record rows; writes between begin_write() and end_write() are atomic.
class WEBCOMMON_API BackendPersistence {
public:
    virtual ~BackendPersistence() = default;

    using OnDatabase = Function<void(ReadonlyBytes name, ReadonlyBytes metadata)>;
    using OnRecord = Function<void(ReadonlyBytes database, u64 store, ReadonlyBytes key, ReadonlyBytes value, u64 value_size, ReadonlyBytes index_keys)>;
    // Returns whether every row could be read; what was handed over is void if not. A value larger than largest_value
    // is not read, only its size, and the backend asks for it by read_value() once it's needed.
    virtual bool load(StringView storage_key, u64 largest_value, OnDatabase const&, OnRecord const&) = 0;
    virtual Optional<ByteBuffer> read_value(StringView storage_key, ReadonlyBytes database, u64 store, ReadonlyBytes key) = 0;

    virtual void begin_write(StringView storage_key, ReadonlyBytes database) = 0;
    virtual void put_metadata(ReadonlyBytes metadata) = 0;
    virtual void put_record(u64 store, ReadonlyBytes key, ReadonlyBytes value, ReadonlyBytes index_keys) = 0;
    // Replaces the index keys of a record, whose value stays.
    virtual void put_index_keys(u64 store, ReadonlyBytes key, ReadonlyBytes index_keys) = 0;
    virtual void delete_record(u64 store, ReadonlyBytes key) = 0;
    virtual void delete_store(u64 store) = 0;
    virtual void delete_database() = 0;
    // Returns whether the changes were made.
    // A durable write returns only once its changes have reached the disk.
    virtual bool end_write(bool durable) = 0;
};

// The rows of a storage key's databases, as Backend::adopt_rows() takes them. Reading them takes seconds for a site that
// keeps hundreds of thousands of records, so any thread can do it.
class WEBCOMMON_API StorageKeyRows {
    AK_MAKE_NONCOPYABLE(StorageKeyRows);

public:
    // Holds nothing, as it does if the rows couldn't be read.
    StorageKeyRows() = default;
    StorageKeyRows(StorageKeyRows&& other)
        : m_rows(exchange(other.m_rows, nullptr))
    {
    }
    StorageKeyRows& operator=(StorageKeyRows&& other)
    {
        swap(m_rows, other.m_rows);
        return *this;
    }
    ~StorageKeyRows();

    static StorageKeyRows read(BackendPersistence&, StringView storage_key);

private:
    friend class Backend;

    FFI::IndexedDbStorageKeyRows* m_rows { nullptr };
};

class WEBCOMMON_API Backend {
    AK_MAKE_NONCOPYABLE(Backend);
    AK_MAKE_NONMOVABLE(Backend);

public:
    AK_ALLOC_WITH_KMALLOC;

    Backend();

    // A backend that keeps its databases between runs in the persistence, which must outlive it.
    explicit Backend(BackendPersistence&);

    ~Backend();

    void connect_client(u64 client_id, StringView storage_key);
    void disconnect_client(u64 client_id);

    // Returns false for bytes that don't decode as a request.
    bool handle_request(u64 client_id, ReadonlyBytes request);

    enum class RequestNeeds : u8 {
        Nothing,
        // The rows of the client's storage key. The backend reads them itself, right away, if it's given the request
        // without them.
        Rows,
        // The bytes don't decode as a request.
        NotARequest,
    };
    RequestNeeds request_needs(u64 client_id, ReadonlyBytes request) const;

    // A number that changes whenever the rows of the storage key do.
    u64 epoch(StringView storage_key) const;

    // Takes over rows that were read since the storage key was at the epoch. Returns false if they changed since, so
    // that they have to be read again.
    bool adopt_rows(StringView storage_key, u64 epoch, StorageKeyRows);

    // Answers what the developer tools ask of a client's databases, encoded; none for bytes that don't decode as a
    // question.
    Optional<ByteBuffer> inspect(u64 client_id, ReadonlyBytes inspection);

    // Hands over each client's events since the last call, as one encoded list per client.
    void take_events(Function<void(u64 client_id, ReadonlyBytes events)> const&);

    Vector<String> storage_keys_written_since(UnixDateTime) const;

    u64 usage(StringView storage_key);
    // The same if it's known without reading rows.
    Optional<u64> known_usage(StringView storage_key) const;

    // Aborts transactions and closes connections. Returns false, keeping affected databases, if row deletion fails.
    bool clear_storage_key(StringView storage_key);

    // Releases the databases of each storage key that has no open connections and wasn't used for the first duration, and
    // the records of each that has some and wasn't used for the second. Returns whether it released anything.
    // NB: What it released is freed by free_released_memory().
    bool release_idle_memory(AK::Duration unload_after, AK::Duration park_after);
    // Frees for about this long, and returns whether there is more.
    bool free_released_memory(AK::Duration);
    // How long until that may release something it can't yet.
    Optional<AK::Duration> time_until_next_release(AK::Duration unload_after, AK::Duration park_after) const;

private:
    FFI::IndexedDbBackend* m_backend { nullptr };
};

}
