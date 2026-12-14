/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <LibMedia/CENC.h>
#include <openssl/evp.h>

namespace Media {

static constexpr size_t AES_BLOCK_SIZE = 16;

namespace {

struct CipherContext {
    EVP_CIPHER_CTX* context { EVP_CIPHER_CTX_new() };
    ~CipherContext() { EVP_CIPHER_CTX_free(context); }
};

}

static ErrorOr<void> run_cipher(EVP_CIPHER_CTX* context, Bytes bytes)
{
    if (bytes.is_empty())
        return {};
    int written = 0;
    // NB: OpenSSL decrypts in place.
    if (EVP_DecryptUpdate(context, bytes.data(), &written, bytes.data(), static_cast<int>(bytes.size())) != 1 || static_cast<size_t>(written) != bytes.size())
        return Error::from_string_literal("Decrypting the sample failed");
    return {};
}

// The ranges of the sample that are protected: the subsamples' protected bytes, or the whole sample.
template<typename Callback>
static ErrorOr<void> for_each_protected_range(Bytes sample, SampleEncryption const& encryption, Callback callback)
{
    if (encryption.subsamples.is_empty())
        return callback(sample);
    size_t position = 0;
    for (auto const& subsample : encryption.subsamples) {
        position += subsample.clear_bytes;
        if (position > sample.size() || subsample.protected_bytes > sample.size() - position)
            return Error::from_string_literal("The sample's subsamples extend past its end");
        TRY(callback(sample.slice(position, subsample.protected_bytes)));
        position += subsample.protected_bytes;
    }
    return {};
}

ErrorOr<void> decrypt_sample(Bytes sample, ReadonlyBytes key, SampleEncryption const& encryption)
{
    if (key.size() != 16)
        return Error::from_string_literal("A content key is 16 bytes");
    if (encryption.iv.size() != 8 && encryption.iv.size() != 16)
        return Error::from_string_literal("A sample IV is 8 or 16 bytes");
    Array<u8, 16> iv {};
    for (size_t i = 0; i < encryption.iv.size(); ++i)
        iv[i] = encryption.iv[i];

    CipherContext cipher;
    if (!cipher.context)
        return Error::from_string_literal("Out of memory");

    if (encryption.scheme == SampleEncryption::Scheme::Cenc) {
        // ISO/IEC 23001-7, 10.1: AES-CTR, with one keystream running through every protected range of the sample.
        if (EVP_DecryptInit_ex(cipher.context, EVP_aes_128_ctr(), nullptr, key.data(), iv.data()) != 1)
            return Error::from_string_literal("Starting AES-CTR failed");
        return for_each_protected_range(sample, encryption, [&](Bytes range) { return run_cipher(cipher.context, range); });
    }

    // ISO/IEC 23001-7, 10.4: AES-CBC, starting again with the IV in every protected range, of whose 16-byte blocks the
    // pattern encrypts crypt_byte_block of every crypt_byte_block + skip_byte_block. A partial block at the end is
    // in the clear.
    return for_each_protected_range(sample, encryption, [&](Bytes range) -> ErrorOr<void> {
        if (EVP_DecryptInit_ex(cipher.context, EVP_aes_128_cbc(), nullptr, key.data(), iv.data()) != 1)
            return Error::from_string_literal("Starting AES-CBC failed");
        EVP_CIPHER_CTX_set_padding(cipher.context, 0);
        auto blocks = range.size() / AES_BLOCK_SIZE;
        if (encryption.crypt_byte_block == 0 && encryption.skip_byte_block == 0)
            return run_cipher(cipher.context, range.slice(0, blocks * AES_BLOCK_SIZE));
        size_t pattern = encryption.crypt_byte_block + encryption.skip_byte_block;
        for (size_t block = 0; block < blocks; block += pattern) {
            auto encrypted_blocks = min<size_t>(encryption.crypt_byte_block, blocks - block);
            TRY(run_cipher(cipher.context, range.slice(block * AES_BLOCK_SIZE, encrypted_blocks * AES_BLOCK_SIZE)));
        }
        return {};
    });
}

void ContentDecryptionKeys::set_key(ReadonlyBytes key_id, ReadonlyBytes key)
{
    MutexLocker locker(m_mutex);
    m_keys.set(MUST(ByteBuffer::copy(key_id)), MUST(ByteBuffer::copy(key)));
    ++m_key_generation;
    m_condition.broadcast();
}

void ContentDecryptionKeys::remove_key(ReadonlyBytes key_id)
{
    MutexLocker locker(m_mutex);
    m_keys.remove(MUST(ByteBuffer::copy(key_id)));
}

void ContentDecryptionKeys::set_external_decryptor(RefPtr<ContentDecryptor> decryptor)
{
    MutexLocker locker(m_mutex);
    m_external_decryptor = move(decryptor);
    ++m_key_generation;
    m_condition.broadcast();
}

RefPtr<ContentDecryptor> ContentDecryptionKeys::external_decryptor() const
{
    MutexLocker locker(m_mutex);
    return m_external_decryptor;
}

void ContentDecryptionKeys::notify_keys_changed()
{
    MutexLocker locker(m_mutex);
    ++m_key_generation;
    m_condition.broadcast();
}

u64 ContentDecryptionKeys::key_generation() const
{
    MutexLocker locker(m_mutex);
    return m_key_generation;
}

bool ContentDecryptionKeys::wait_for_change(u64 seen_generation, AK::Duration timeout)
{
    auto deadline = MonotonicTime::now() + timeout;
    MutexLocker locker(m_mutex);
    while (true) {
        if (m_key_generation != seen_generation)
            return true;
        auto now = MonotonicTime::now();
        if (m_detached || now >= deadline)
            return false;
        m_condition.wait_for(deadline - now);
    }
}

Optional<ByteBuffer> ContentDecryptionKeys::key_for(ReadonlyBytes key_id) const
{
    MutexLocker locker(m_mutex);
    auto key = m_keys.get(MUST(ByteBuffer::copy(key_id)));
    if (!key.has_value())
        return {};
    return MUST(ByteBuffer::copy(key->bytes()));
}

Optional<ByteBuffer> ContentDecryptionKeys::wait_for_key(ReadonlyBytes key_id, AK::Duration timeout)
{
    auto wanted = MUST(ByteBuffer::copy(key_id));
    auto deadline = MonotonicTime::now() + timeout;
    MutexLocker locker(m_mutex);
    while (true) {
        if (auto key = m_keys.get(wanted); key.has_value())
            return MUST(ByteBuffer::copy(key->bytes()));
        auto now = MonotonicTime::now();
        if (m_detached || now >= deadline)
            return {};
        m_condition.wait_for(deadline - now);
    }
}

void ContentDecryptionKeys::wake_waiters()
{
    MutexLocker locker(m_mutex);
    m_condition.broadcast();
}

void ContentDecryptionKeys::detach()
{
    MutexLocker locker(m_mutex);
    m_detached = true;
    m_condition.broadcast();
}

bool ContentDecryptionKeys::is_detached() const
{
    MutexLocker locker(m_mutex);
    return m_detached;
}

}
