/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/AtomicRefCounted.h>
#include <AK/ByteBuffer.h>
#include <AK/ConditionVariable.h>
#include <AK/Error.h>
#include <AK/Function.h>
#include <AK/HashMap.h>
#include <AK/Mutex.h>
#include <AK/RefPtr.h>
#include <AK/String.h>
#include <AK/Time.h>
#include <LibMedia/Export.h>
#include <LibMediaCodecs/SampleEncryption.h>

namespace Media {

// Zendia: Decrypts a sample protected with Common Encryption, in place, with the 16-byte key of its key id.
MEDIA_API ErrorOr<void> decrypt_sample(Bytes sample, ReadonlyBytes key, SampleEncryption const&);

// Zendia: External content decryptor (such as the sandboxed Widevine CDM process) plugged into ContentDecryptionKeys.
class MEDIA_API ContentDecryptor : public AtomicRefCounted<ContentDecryptor> {
public:
    enum class Status : u8 {
        Success = 0,
        NoKey = 1,
        Error = 2,
    };

    struct Result {
        Status status { Status::Error };
        ByteBuffer data;
    };

    virtual ~ContentDecryptor() = default;
    virtual Result decrypt(SampleEncryption const&, ReadonlyBytes encrypted_data, i64 timestamp_us) = 0;
};

// Zendia: The content keys a media element's MediaKeys hold (Encrypted Media Extensions), by key id, for the threads
// that decode its media. A key that isn't there yet can be waited for.
class MEDIA_API ContentDecryptionKeys final : public AtomicRefCounted<ContentDecryptionKeys> {
public:
    static NonnullRefPtr<ContentDecryptionKeys> create() { return adopt_ref(*new ContentDecryptionKeys); }

    void set_key(ReadonlyBytes key_id, ReadonlyBytes key);
    void remove_key(ReadonlyBytes key_id);
    Optional<ByteBuffer> key_for(ReadonlyBytes key_id) const;

    // External CDM decryptor (Widevine).
    void set_external_decryptor(RefPtr<ContentDecryptor>);
    RefPtr<ContentDecryptor> external_decryptor() const;
    void notify_keys_changed();
    u64 key_generation() const;
    bool wait_for_change(u64 seen_generation, AK::Duration timeout);

    // Waits until the key is there, the keys are detached from the element, or the timeout passes.
    Optional<ByteBuffer> wait_for_key(ReadonlyBytes key_id, AK::Duration timeout);
    // The element let go of its MediaKeys: waiters stop waiting.
    void detach();
    bool is_detached() const;

    // Wakes the threads that wait for a key, so they can see that they no longer should.
    void wake_waiters();

    // The decoding threads report the tracks' initialization data (encrypted) and samples that wait for a key
    // (waitingforkey). The handlers, which the element sets once, before any media plays, run on those threads.
    Function<void(String init_data_type, ByteBuffer)> on_initialization_data;
    Function<void()> on_waiting_for_key;
    void report_initialization_data(String init_data_type, ByteBuffer data)
    {
        if (on_initialization_data)
            on_initialization_data(move(init_data_type), move(data));
    }
    void report_waiting_for_key()
    {
        if (on_waiting_for_key)
            on_waiting_for_key();
    }

private:
    ContentDecryptionKeys()
        : m_condition(m_mutex)
    {
    }

    mutable Mutex m_mutex;
    ConditionVariable m_condition;
    HashMap<ByteBuffer, ByteBuffer> m_keys;
    RefPtr<ContentDecryptor> m_external_decryptor;
    u64 m_key_generation { 0 };
    bool m_detached { false };
};

}
