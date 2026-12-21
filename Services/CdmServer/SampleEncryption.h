/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/Array.h>
#include <AK/AtomicRefCounted.h>
#include <AK/Types.h>
#include <AK/Vector.h>

namespace Media {

// Zendia: How a sample of a track protected with Common Encryption (ISO/IEC 23001-7) is encrypted: the key's id, the
// sample's IV (or the track's constant IV), and which bytes are in the clear. A sample without subsamples is
// encrypted whole.
struct SampleEncryption {
    enum class Scheme : u8 {
        Cenc, // AES-128 CTR.
        Cbcs, // AES-128 CBC with a pattern of encrypted and skipped blocks.
    };

    struct Subsample {
        u32 clear_bytes { 0 };
        u32 protected_bytes { 0 };
    };

    Scheme scheme { Scheme::Cenc };
    Array<u8, 16> key_id {};
    Vector<u8, 16> iv;
    Vector<Subsample> subsamples;
    // cbcs: of every crypt_byte_block + skip_byte_block blocks, the first crypt_byte_block are encrypted. Both zero
    // encrypts every whole block.
    u8 crypt_byte_block { 0 };
    u8 skip_byte_block { 0 };
};

// What a coded frame holds of its encryption, shared by its copies.
class SharedSampleEncryption final : public AtomicRefCounted<SharedSampleEncryption> {
public:
    explicit SharedSampleEncryption(SampleEncryption encryption)
        : value(move(encryption))
    {
    }
    SampleEncryption const value;
};

}
