/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

// Fake Chromium CDM v10 shared library used by TestCdmHost to verify CdmLibrary, CdmInstance, sessions, messages,
// key statuses, Decrypt (XOR with the key's first byte), FileIO storage, timers and error rejection.

#include <CdmServer/CdmApi.h>
#include <cstring>
#include <map>
#include <string>
#include <vector>
#if defined(AK_OS_WINDOWS)
#    include <AK/Windows.h>
#else
#    include <unistd.h>
#endif

namespace {

static bool g_initialized = false;

static bool read_prefix_and_close(cdm::PlatformFile handle, char* out, size_t max_len, size_t& out_read)
{
    out_read = 0;
    if (handle == cdm::kInvalidPlatformFile)
        return false;
#if defined(AK_OS_WINDOWS)
    DWORD read_bytes = 0;
    bool ok = ReadFile(static_cast<HANDLE>(handle), out, static_cast<DWORD>(max_len), &read_bytes, nullptr) != 0;
    CloseHandle(static_cast<HANDLE>(handle));
    out_read = static_cast<size_t>(read_bytes);
    return ok;
#else
    ssize_t n = ::read(handle, out, max_len);
    ::close(handle);
    if (n < 0)
        return false;
    out_read = static_cast<size_t>(n);
    return true;
#endif
}

class FakeFileClient final : public cdm::FileIOClient {
public:
    FakeFileClient(cdm::Host_10* host, u32 promise_id, std::string session_id, std::string payload, bool write_mode)
        : m_host(host)
        , m_promise_id(promise_id)
        , m_session_id(std::move(session_id))
        , m_payload(std::move(payload))
        , m_write_mode(write_mode)
    {
    }

    void start(cdm::FileIO* io)
    {
        m_io = io;
        m_io->Open("session.dat", 11);
    }

    void OnOpenComplete(Status status) override
    {
        if (status != Status::kSuccess) {
            m_host->OnRejectPromise(m_promise_id, cdm::kExceptionInvalidStateError, 1, "open failed", 11);
            finish();
            return;
        }
        if (m_write_mode)
            m_io->Write(reinterpret_cast<u8 const*>(m_payload.data()), static_cast<u32>(m_payload.size()));
        else
            m_io->Read();
    }

    void OnReadComplete(Status status, u8 const* data, u32 data_size) override
    {
        if (status != Status::kSuccess || data_size == 0) {
            m_host->OnResolveNewSessionPromise(m_promise_id, nullptr, 0);
        } else {
            m_host->OnResolveNewSessionPromise(m_promise_id, m_session_id.data(), static_cast<u32>(m_session_id.size()));
            m_host->OnSessionMessage(m_session_id.data(), static_cast<u32>(m_session_id.size()), cdm::kLicenseRenewal, reinterpret_cast<char const*>(data), data_size);
        }
        finish();
    }

    void OnWriteComplete(Status status) override
    {
        if (status == Status::kSuccess)
            m_host->OnResolvePromise(m_promise_id);
        else
            m_host->OnRejectPromise(m_promise_id, cdm::kExceptionInvalidStateError, 2, "write failed", 12);
        finish();
    }

private:
    void finish()
    {
        if (m_io) {
            m_io->Close();
            m_io = nullptr;
        }
        delete this;
    }

    cdm::Host_10* m_host;
    cdm::FileIO* m_io { nullptr };
    u32 m_promise_id;
    std::string m_session_id;
    std::string m_payload;
    bool m_write_mode;
};

class FakeCdm final : public cdm::ContentDecryptionModule_10 {
public:
    explicit FakeCdm(cdm::Host_10* host)
        : m_host(host)
    {
    }

    void Initialize(bool allow_distinctive_identifier, bool allow_persistent_state, bool) override
    {
        (void)allow_distinctive_identifier;
        m_allow_persistent_state = allow_persistent_state;
        m_host->QueryOutputProtectionStatus();
        m_host->RequestStorageId(0);
        m_host->OnInitialized(true);
    }

    void GetStatusForPolicy(u32 promise_id, cdm::Policy const&) override
    {
        m_host->OnResolveKeyStatusPromise(promise_id, cdm::kUsable);
    }

    void SetServerCertificate(u32 promise_id, u8 const* data, u32 size) override
    {
        if (!data || size == 0) {
            m_host->OnRejectPromise(promise_id, cdm::kExceptionTypeError, 0, "empty cert", 10);
            return;
        }
        m_server_cert.assign(data, data + size);
        m_host->OnResolvePromise(promise_id);
    }

    void CreateSessionAndGenerateRequest(u32 promise_id, cdm::SessionType session_type, cdm::InitDataType, u8 const* init_data, u32 init_data_size) override
    {
        if (!init_data || init_data_size == 0) {
            m_host->OnRejectPromise(promise_id, cdm::kExceptionTypeError, 0, "empty init data", 15);
            return;
        }
        if (session_type == cdm::kPersistentLicense && !m_allow_persistent_state) {
            m_host->OnRejectPromise(promise_id, cdm::kExceptionNotSupportedError, 0, "persistent state disabled", 25);
            return;
        }
        std::string sid = "fake-session-" + std::to_string(++m_session_counter);
        m_sessions[sid] = session_type;
        m_host->OnResolveNewSessionPromise(promise_id, sid.data(), static_cast<u32>(sid.size()));

        std::string req = "REQ:";
        req.append(reinterpret_cast<char const*>(init_data), init_data_size);
        m_host->OnSessionMessage(sid.data(), static_cast<u32>(sid.size()), cdm::kLicenseRequest, req.data(), static_cast<u32>(req.size()));
    }

    void LoadSession(u32 promise_id, cdm::SessionType, char const* session_id, u32 session_id_size) override
    {
        if (!m_allow_persistent_state) {
            m_host->OnRejectPromise(promise_id, cdm::kExceptionNotSupportedError, 0, "no persistent state", 19);
            return;
        }
        auto* client = new FakeFileClient(m_host, promise_id, std::string(session_id, session_id_size), {}, false);
        auto* io = m_host->CreateFileIO(client);
        if (!io) {
            delete client;
            m_host->OnRejectPromise(promise_id, cdm::kExceptionInvalidStateError, 0, "no file io", 10);
            return;
        }
        client->start(io);
    }

    void UpdateSession(u32 promise_id, char const* session_id, u32 session_id_size, u8 const* response, u32 response_size) override
    {
        std::string sid(session_id, session_id_size);
        if (m_sessions.find(sid) == m_sessions.end()) {
            m_host->OnRejectPromise(promise_id, cdm::kExceptionInvalidStateError, 0, "unknown session", 15);
            return;
        }
        // License format for tests: 16-byte key_id followed by 1-byte XOR key.
        if (response_size < 17) {
            m_host->OnRejectPromise(promise_id, cdm::kExceptionTypeError, 0, "short license", 13);
            return;
        }
        std::vector<u8> kid(response, response + 16);
        u8 xor_byte = response[16];
        m_keys[kid] = xor_byte;

        cdm::KeyInformation info {};
        info.key_id = kid.data();
        info.key_id_size = static_cast<u32>(kid.size());
        info.status = cdm::kUsable;
        info.system_code = 0;

        m_host->OnExpirationChange(sid.data(), static_cast<u32>(sid.size()), 1893456000.0);
        m_host->OnSessionKeysChange(sid.data(), static_cast<u32>(sid.size()), true, &info, 1);

        if (m_sessions[sid] == cdm::kPersistentLicense && m_allow_persistent_state) {
            auto* client = new FakeFileClient(m_host, promise_id, sid, "SAVED", true);
            auto* io = m_host->CreateFileIO(client);
            if (io) {
                client->start(io);
                return;
            }
            delete client;
        }

        // Schedule a quick timer to exercise Host::SetTimer -> TimerExpired.
        m_host->SetTimer(5, reinterpret_cast<void*>(0x1234));
        m_host->OnResolvePromise(promise_id);
    }

    void CloseSession(u32 promise_id, char const* session_id, u32 session_id_size) override
    {
        std::string sid(session_id, session_id_size);
        m_sessions.erase(sid);
        m_host->OnResolvePromise(promise_id);
        m_host->OnSessionClosed(sid.data(), static_cast<u32>(sid.size()));
    }

    void RemoveSession(u32 promise_id, char const* session_id, u32 session_id_size) override
    {
        std::string sid(session_id, session_id_size);
        m_keys.clear();
        m_host->OnResolvePromise(promise_id);
        m_host->OnSessionClosed(sid.data(), static_cast<u32>(sid.size()));
    }

    void TimerExpired(void* context) override
    {
        if (context == reinterpret_cast<void*>(0x1234)) {
            char const* msg = "TIMER_FIRED";
            m_host->OnSessionMessage("fake-session-1", 14, cdm::kLicenseRenewal, msg, 11);
        }
    }

    cdm::Status Decrypt(cdm::InputBuffer_2 const& input, cdm::DecryptedBlock* output) override
    {
        std::vector<u8> kid(input.key_id, input.key_id + input.key_id_size);
        auto it = m_keys.find(kid);
        if (it == m_keys.end())
            return cdm::kNoKey;

        auto* buffer = m_host->Allocate(input.data_size);
        if (!buffer)
            return cdm::kDecryptError;

        u8 xor_byte = it->second;
        if (input.num_subsamples == 0) {
            for (u32 i = 0; i < input.data_size; ++i)
                buffer->Data()[i] = input.data[i] ^ xor_byte;
        } else {
            u32 pos = 0;
            for (u32 s = 0; s < input.num_subsamples; ++s) {
                for (u32 i = 0; i < input.subsamples[s].clear_bytes && pos < input.data_size; ++i, ++pos)
                    buffer->Data()[pos] = input.data[pos];
                for (u32 i = 0; i < input.subsamples[s].cipher_bytes && pos < input.data_size; ++i, ++pos)
                    buffer->Data()[pos] = input.data[pos] ^ xor_byte;
            }
        }
        buffer->SetSize(input.data_size);
        output->SetDecryptedBuffer(buffer);
        output->SetTimestamp(input.timestamp);
        return cdm::kSuccess;
    }

    cdm::Status InitializeAudioDecoder(cdm::AudioDecoderConfig_2 const&) override { return cdm::kInitializationError; }
    cdm::Status InitializeVideoDecoder(cdm::VideoDecoderConfig_2 const&) override { return cdm::kInitializationError; }
    void DeinitializeDecoder(cdm::StreamType) override { }
    void ResetDecoder(cdm::StreamType) override { }
    cdm::Status DecryptAndDecodeFrame(cdm::InputBuffer_2 const&, cdm::VideoFrame*) override { return cdm::kDecodeError; }
    cdm::Status DecryptAndDecodeSamples(cdm::InputBuffer_2 const&, cdm::AudioFrames*) override { return cdm::kDecodeError; }
    void OnPlatformChallengeResponse(cdm::PlatformChallengeResponse const&) override { }
    void OnQueryOutputProtectionStatus(cdm::QueryResult, u32, u32) override { }
    void OnStorageId(u32, u8 const*, u32) override { }
    void Destroy() override { delete this; }

private:
    cdm::Host_10* m_host;
    bool m_allow_persistent_state { false };
    u32 m_session_counter { 0 };
    std::vector<u8> m_server_cert;
    std::map<std::string, cdm::SessionType> m_sessions;
    std::map<std::vector<u8>, u8> m_keys;
};

}

extern "C" {

void InitializeCdmModule_4();
void DeinitializeCdmModule();
char const* GetCdmVersion();
void* CreateCdmInstance(int cdm_interface_version, char const* key_system, u32 key_system_size, cdm::GetCdmHostFunc get_cdm_host_func, void* user_data);
bool VerifyCdmHost_0(cdm::HostFile const* host_files, u32 num_files);

__attribute__((visibility("default"))) bool VerifyCdmHost_0(cdm::HostFile const* host_files, u32 num_files)
{
    bool ran_before_init = !g_initialized;
    bool all_binaries_readable = host_files != nullptr && num_files >= 2;
    bool saw_valid_sig = false;

    for (u32 i = 0; i < num_files; ++i) {
        auto const& entry = host_files[i];
        char bin_buf[8] {};
        size_t bin_read = 0;
        if (!entry.file_path || !read_prefix_and_close(entry.file, bin_buf, sizeof(bin_buf), bin_read) || bin_read < 4)
            all_binaries_readable = false;

        if (entry.sig_file != cdm::kInvalidPlatformFile) {
            char sig_buf[16] {};
            size_t sig_read = 0;
            if (read_prefix_and_close(entry.sig_file, sig_buf, sizeof(sig_buf), sig_read)
                && sig_read >= 8
                && std::memcmp(sig_buf, "FAKE-SIG", 8) == 0) {
                saw_valid_sig = true;
            }
        }
    }

    return ran_before_init && all_binaries_readable && saw_valid_sig;
}

__attribute__((visibility("default"))) void InitializeCdmModule_4()
{
    g_initialized = true;
}

__attribute__((visibility("default"))) void DeinitializeCdmModule()
{
    g_initialized = false;
}

__attribute__((visibility("default"))) char const* GetCdmVersion()
{
    return "0.0.1-fake";
}

__attribute__((visibility("default"))) void* CreateCdmInstance(int cdm_interface_version, char const* key_system, u32 key_system_size, cdm::GetCdmHostFunc get_cdm_host_func, void* user_data)
{
    if (!g_initialized)
        return nullptr;
    if (cdm_interface_version != cdm::ContentDecryptionModule_10::kVersion)
        return nullptr;
    if (std::string(key_system, key_system_size) != "com.widevine.alpha")
        return nullptr;
    auto* host = static_cast<cdm::Host_10*>(get_cdm_host_func(cdm::Host_10::kVersion, user_data));
    if (!host)
        return nullptr;
    return new FakeCdm(host);
}

}
