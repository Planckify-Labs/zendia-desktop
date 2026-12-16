/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

// Binary ABI definitions for the Chromium Content Decryption Module interface (module v4, CDM v10 and v11, Host v10
// and v11). Struct layouts and virtual method tables match Chromium's published CDM ABI.

#include <AK/Platform.h>
#include <AK/Types.h>
#include <type_traits>

#define ZENDIA_CDM_CHECK_TYPE(type, size_32, size_64)                                      \
    static_assert(std::is_standard_layout_v<type>, #type " must be standard layout");      \
    static_assert(std::is_trivial_v<type>, #type " must be trivial");                      \
    static_assert((sizeof(void*) == 4 && sizeof(type) == (size_32))                        \
            || (sizeof(void*) == 8 && sizeof(type) == (size_64)),                          \
        #type " ABI size mismatch")

namespace cdm {

using Time = double;

enum Status : u32 {
    kSuccess = 0,
    kNeedMoreData = 1,
    kNoKey = 2,
    kInitializationError = 3,
    kDecryptError = 4,
    kDecodeError = 5,
    kDeferredInitialization = 6,
};
ZENDIA_CDM_CHECK_TYPE(Status, 4, 4);

enum Exception : u32 {
    kExceptionTypeError = 0,
    kExceptionNotSupportedError = 1,
    kExceptionInvalidStateError = 2,
    kExceptionQuotaExceededError = 3,
};
ZENDIA_CDM_CHECK_TYPE(Exception, 4, 4);

enum class EncryptionScheme : u32 {
    kUnencrypted = 0,
    kCenc = 1,
    kCbcs = 2,
};
ZENDIA_CDM_CHECK_TYPE(EncryptionScheme, 4, 4);

struct Pattern {
    u32 crypt_byte_block;
    u32 skip_byte_block;
};
ZENDIA_CDM_CHECK_TYPE(Pattern, 8, 8);

struct SubsampleEntry {
    u32 clear_bytes;
    u32 cipher_bytes;
};
ZENDIA_CDM_CHECK_TYPE(SubsampleEntry, 8, 8);

struct InputBuffer_2 {
    u8 const* data;
    u32 data_size;

    EncryptionScheme encryption_scheme;

    u8 const* key_id;
    u32 key_id_size;
    u32 : 32;

    u8 const* iv;
    u32 iv_size;
    u32 : 32;

    SubsampleEntry const* subsamples;
    u32 num_subsamples;
    u32 : 32;

    Pattern pattern;
    i64 timestamp;
};
ZENDIA_CDM_CHECK_TYPE(InputBuffer_2, 64, 80);

struct AudioDecoderConfig_2;
struct VideoDecoderConfig_2;
class VideoFrame;
class AudioFrames;

enum StreamType : u32 {
    kStreamTypeAudio = 0,
    kStreamTypeVideo = 1,
};
ZENDIA_CDM_CHECK_TYPE(StreamType, 4, 4);

struct PlatformChallengeResponse {
    u8 const* signed_data;
    u32 signed_data_length;
    u8 const* signed_data_signature;
    u32 signed_data_signature_length;
    u8 const* platform_key_certificate;
    u32 platform_key_certificate_length;
};
ZENDIA_CDM_CHECK_TYPE(PlatformChallengeResponse, 24, 48);

enum KeyStatus : u32 {
    kUsable = 0,
    kInternalError = 1,
    kExpired = 2,
    kOutputRestricted = 3,
    kOutputDownscaled = 4,
    kStatusPending = 5,
    kReleased = 6,
};
ZENDIA_CDM_CHECK_TYPE(KeyStatus, 4, 4);

struct KeyInformation {
    u8 const* key_id;
    u32 key_id_size;
    KeyStatus status;
    u32 system_code;
};
ZENDIA_CDM_CHECK_TYPE(KeyInformation, 16, 24);

enum OutputProtectionMethods : u32 {
    kProtectionNone = 0,
    kProtectionHDCP = 1 << 0,
};
ZENDIA_CDM_CHECK_TYPE(OutputProtectionMethods, 4, 4);

enum OutputLinkTypes : u32 {
    kLinkTypeNone = 0,
    kLinkTypeUnknown = 1 << 0,
    kLinkTypeInternal = 1 << 1,
    kLinkTypeVGA = 1 << 2,
    kLinkTypeHDMI = 1 << 3,
    kLinkTypeDVI = 1 << 4,
    kLinkTypeDisplayPort = 1 << 5,
    kLinkTypeNetwork = 1 << 6,
};
ZENDIA_CDM_CHECK_TYPE(OutputLinkTypes, 4, 4);

enum QueryResult : u32 {
    kQuerySucceeded = 0,
    kQueryFailed = 1,
};
ZENDIA_CDM_CHECK_TYPE(QueryResult, 4, 4);

enum InitDataType : u32 {
    kCenc = 0,
    kKeyIds = 1,
    kWebM = 2,
};
ZENDIA_CDM_CHECK_TYPE(InitDataType, 4, 4);

enum SessionType : u32 {
    kTemporary = 0,
    kPersistentLicense = 1,
};
ZENDIA_CDM_CHECK_TYPE(SessionType, 4, 4);

enum MessageType : u32 {
    kLicenseRequest = 0,
    kLicenseRenewal = 1,
    kLicenseRelease = 2,
    kIndividualizationRequest = 3,
};
ZENDIA_CDM_CHECK_TYPE(MessageType, 4, 4);

enum HdcpVersion : u32 {
    kHdcpVersionNone = 0,
    kHdcpVersion1_0,
    kHdcpVersion1_1,
    kHdcpVersion1_2,
    kHdcpVersion1_3,
    kHdcpVersion1_4,
    kHdcpVersion2_0,
    kHdcpVersion2_1,
    kHdcpVersion2_2,
    kHdcpVersion2_3,
};
ZENDIA_CDM_CHECK_TYPE(HdcpVersion, 4, 4);

struct Policy {
    HdcpVersion min_hdcp_version;
};
ZENDIA_CDM_CHECK_TYPE(Policy, 4, 4);

enum MetricName : u32 {
    kSdkVersion = 0,
    kCertificateSerialNumber,
    kDecoderBypassBlockCount,
    kDecoderCheck1SuccessCount,
    kDecoderCheck1WarningCount,
    kDecoderCheck1ErrorCount,
    kKeySystemDataTime1,
    kKeySystemDataTime2,
    kKeySystemDataTime3,
    kKeySystemDataBool1,
    kSessionInitDataType,
};
ZENDIA_CDM_CHECK_TYPE(MetricName, 4, 4);

class Buffer {
public:
    virtual void Destroy() = 0;
    virtual u32 Capacity() const = 0;
    virtual u8* Data() = 0;
    virtual void SetSize(u32 size) = 0;
    virtual u32 Size() const = 0;

protected:
    Buffer() = default;
    virtual ~Buffer() = default;
};

class DecryptedBlock {
public:
    virtual void SetDecryptedBuffer(Buffer* buffer) = 0;
    virtual Buffer* DecryptedBuffer() = 0;
    virtual void SetTimestamp(i64 timestamp) = 0;
    virtual i64 Timestamp() const = 0;

protected:
    DecryptedBlock() = default;
    virtual ~DecryptedBlock() = default;
};

class FileIOClient {
public:
    enum class Status : u32 {
        kSuccess = 0,
        kInUse = 1,
        kError = 2,
    };

    virtual void OnOpenComplete(Status status) = 0;
    virtual void OnReadComplete(Status status, u8 const* data, u32 data_size) = 0;
    virtual void OnWriteComplete(Status status) = 0;

protected:
    FileIOClient() = default;
    virtual ~FileIOClient() = default;
};

class FileIO {
public:
    virtual void Open(char const* file_name, u32 file_name_size) = 0;
    virtual void Read() = 0;
    virtual void Write(u8 const* data, u32 data_size) = 0;
    virtual void Close() = 0;

protected:
    FileIO() = default;
    virtual ~FileIO() = default;
};

class Host_10 {
public:
    static constexpr int kVersion = 10;

    virtual Buffer* Allocate(u32 capacity) = 0;
    virtual void SetTimer(i64 delay_ms, void* context) = 0;
    virtual Time GetCurrentWallTime() = 0;
    virtual void OnInitialized(bool success) = 0;
    virtual void OnResolveKeyStatusPromise(u32 promise_id, KeyStatus key_status) = 0;
    virtual void OnResolveNewSessionPromise(u32 promise_id, char const* session_id, u32 session_id_size) = 0;
    virtual void OnResolvePromise(u32 promise_id) = 0;
    virtual void OnRejectPromise(u32 promise_id, Exception exception, u32 system_code, char const* error_message, u32 error_message_size) = 0;
    virtual void OnSessionMessage(char const* session_id, u32 session_id_size, MessageType message_type, char const* message, u32 message_size) = 0;
    virtual void OnSessionKeysChange(char const* session_id, u32 session_id_size, bool has_additional_usable_key, KeyInformation const* keys_info, u32 keys_info_count) = 0;
    virtual void OnExpirationChange(char const* session_id, u32 session_id_size, Time new_expiry_time) = 0;
    virtual void OnSessionClosed(char const* session_id, u32 session_id_size) = 0;
    virtual void SendPlatformChallenge(char const* service_id, u32 service_id_size, char const* challenge, u32 challenge_size) = 0;
    virtual void EnableOutputProtection(u32 desired_protection_mask) = 0;
    virtual void QueryOutputProtectionStatus() = 0;
    virtual void OnDeferredInitializationDone(StreamType stream_type, Status decoder_status) = 0;
    virtual FileIO* CreateFileIO(FileIOClient* client) = 0;
    virtual void RequestStorageId(u32 version) = 0;

protected:
    Host_10() = default;
    virtual ~Host_10() = default;
};

class Host_11 {
public:
    static constexpr int kVersion = 11;

    virtual Buffer* Allocate(u32 capacity) = 0;
    virtual void SetTimer(i64 delay_ms, void* context) = 0;
    virtual Time GetCurrentWallTime() = 0;
    virtual void OnInitialized(bool success) = 0;
    virtual void OnResolveKeyStatusPromise(u32 promise_id, KeyStatus key_status) = 0;
    virtual void OnResolveNewSessionPromise(u32 promise_id, char const* session_id, u32 session_id_size) = 0;
    virtual void OnResolvePromise(u32 promise_id) = 0;
    virtual void OnRejectPromise(u32 promise_id, Exception exception, u32 system_code, char const* error_message, u32 error_message_size) = 0;
    virtual void OnSessionMessage(char const* session_id, u32 session_id_size, MessageType message_type, char const* message, u32 message_size) = 0;
    virtual void OnSessionKeysChange(char const* session_id, u32 session_id_size, bool has_additional_usable_key, KeyInformation const* keys_info, u32 keys_info_count) = 0;
    virtual void OnExpirationChange(char const* session_id, u32 session_id_size, Time new_expiry_time) = 0;
    virtual void OnSessionClosed(char const* session_id, u32 session_id_size) = 0;
    virtual void SendPlatformChallenge(char const* service_id, u32 service_id_size, char const* challenge, u32 challenge_size) = 0;
    virtual void EnableOutputProtection(u32 desired_protection_mask) = 0;
    virtual void QueryOutputProtectionStatus() = 0;
    virtual void OnDeferredInitializationDone(StreamType stream_type, Status decoder_status) = 0;
    virtual FileIO* CreateFileIO(FileIOClient* client) = 0;
    virtual void RequestStorageId(u32 version) = 0;
    virtual void ReportMetrics(MetricName metric_name, u64 value) = 0;

protected:
    Host_11() = default;
    virtual ~Host_11() = default;
};

class ContentDecryptionModule_10 {
public:
    static constexpr int kVersion = 10;

    virtual void Initialize(bool allow_distinctive_identifier, bool allow_persistent_state, bool use_hw_secure_codecs) = 0;
    virtual void GetStatusForPolicy(u32 promise_id, Policy const& policy) = 0;
    virtual void SetServerCertificate(u32 promise_id, u8 const* server_certificate_data, u32 server_certificate_data_size) = 0;
    virtual void CreateSessionAndGenerateRequest(u32 promise_id, SessionType session_type, InitDataType init_data_type, u8 const* init_data, u32 init_data_size) = 0;
    virtual void LoadSession(u32 promise_id, SessionType session_type, char const* session_id, u32 session_id_size) = 0;
    virtual void UpdateSession(u32 promise_id, char const* session_id, u32 session_id_size, u8 const* response, u32 response_size) = 0;
    virtual void CloseSession(u32 promise_id, char const* session_id, u32 session_id_size) = 0;
    virtual void RemoveSession(u32 promise_id, char const* session_id, u32 session_id_size) = 0;
    virtual void TimerExpired(void* context) = 0;
    virtual Status Decrypt(InputBuffer_2 const& encrypted_buffer, DecryptedBlock* decrypted_buffer) = 0;
    virtual Status InitializeAudioDecoder(AudioDecoderConfig_2 const& audio_decoder_config) = 0;
    virtual Status InitializeVideoDecoder(VideoDecoderConfig_2 const& video_decoder_config) = 0;
    virtual void DeinitializeDecoder(StreamType decoder_type) = 0;
    virtual void ResetDecoder(StreamType decoder_type) = 0;
    virtual Status DecryptAndDecodeFrame(InputBuffer_2 const& encrypted_buffer, VideoFrame* video_frame) = 0;
    virtual Status DecryptAndDecodeSamples(InputBuffer_2 const& encrypted_buffer, AudioFrames* audio_frames) = 0;
    virtual void OnPlatformChallengeResponse(PlatformChallengeResponse const& response) = 0;
    virtual void OnQueryOutputProtectionStatus(QueryResult result, u32 link_mask, u32 output_protection_mask) = 0;
    virtual void OnStorageId(u32 version, u8 const* storage_id, u32 storage_id_size) = 0;
    virtual void Destroy() = 0;

protected:
    ContentDecryptionModule_10() = default;
    virtual ~ContentDecryptionModule_10() = default;
};

class ContentDecryptionModule_11 {
public:
    static constexpr int kVersion = 11;

    virtual void Initialize(bool allow_distinctive_identifier, bool allow_persistent_state, bool use_hw_secure_codecs) = 0;
    virtual void GetStatusForPolicy(u32 promise_id, Policy const& policy) = 0;
    virtual void SetServerCertificate(u32 promise_id, u8 const* server_certificate_data, u32 server_certificate_data_size) = 0;
    virtual void CreateSessionAndGenerateRequest(u32 promise_id, SessionType session_type, InitDataType init_data_type, u8 const* init_data, u32 init_data_size) = 0;
    virtual void LoadSession(u32 promise_id, SessionType session_type, char const* session_id, u32 session_id_size) = 0;
    virtual void UpdateSession(u32 promise_id, char const* session_id, u32 session_id_size, u8 const* response, u32 response_size) = 0;
    virtual void CloseSession(u32 promise_id, char const* session_id, u32 session_id_size) = 0;
    virtual void RemoveSession(u32 promise_id, char const* session_id, u32 session_id_size) = 0;
    virtual void TimerExpired(void* context) = 0;
    virtual Status Decrypt(InputBuffer_2 const& encrypted_buffer, DecryptedBlock* decrypted_buffer) = 0;
    virtual Status InitializeAudioDecoder(AudioDecoderConfig_2 const& audio_decoder_config) = 0;
    virtual Status InitializeVideoDecoder(VideoDecoderConfig_2 const& video_decoder_config) = 0;
    virtual void DeinitializeDecoder(StreamType decoder_type) = 0;
    virtual void ResetDecoder(StreamType decoder_type) = 0;
    virtual Status DecryptAndDecodeFrame(InputBuffer_2 const& encrypted_buffer, VideoFrame* video_frame) = 0;
    virtual Status DecryptAndDecodeSamples(InputBuffer_2 const& encrypted_buffer, AudioFrames* audio_frames) = 0;
    virtual void OnPlatformChallengeResponse(PlatformChallengeResponse const& response) = 0;
    virtual void OnQueryOutputProtectionStatus(QueryResult result, u32 link_mask, u32 output_protection_mask) = 0;
    virtual void OnStorageId(u32 version, u8 const* storage_id, u32 storage_id_size) = 0;
    virtual void Destroy() = 0;

protected:
    ContentDecryptionModule_11() = default;
    virtual ~ContentDecryptionModule_11() = default;
};

// CDM Host Verification extension (content_decryption_module_ext.h).
#if defined(AK_OS_WINDOWS)
using FilePathCharType = wchar_t;
using PlatformFile = void*;
inline PlatformFile const kInvalidPlatformFile = reinterpret_cast<void*>(static_cast<intptr_t>(-1));
#else
using FilePathCharType = char;
using PlatformFile = int;
constexpr PlatformFile kInvalidPlatformFile = -1;
#endif

struct HostFile {
    FilePathCharType const* file_path;
    PlatformFile file;
    PlatformFile sig_file;
};
#if defined(AK_OS_WINDOWS)
ZENDIA_CDM_CHECK_TYPE(HostFile, 12, 24);
#else
ZENDIA_CDM_CHECK_TYPE(HostFile, 12, 16);
#endif

using GetCdmHostFunc = void* (*)(int host_interface_version, void* user_data);
using InitializeCdmModuleFunc = void (*)();
using DeinitializeCdmModuleFunc = void (*)();
using GetCdmVersionFunc = char const* (*)();
using CreateCdmInstanceFunc = void* (*)(int cdm_interface_version, char const* key_system, u32 key_system_size, GetCdmHostFunc get_cdm_host_func, void* user_data);
using VerifyCdmHostFunc = bool (*)(HostFile const* host_files, u32 num_files);

}

#undef ZENDIA_CDM_CHECK_TYPE
