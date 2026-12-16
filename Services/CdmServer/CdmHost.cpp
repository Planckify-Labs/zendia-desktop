/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/CharacterTypes.h>
#include <AK/LexicalPath.h>
#include <AK/Random.h>
#include <AK/Time.h>
#include <CdmServer/CdmHost.h>
#include <LibCore/EventLoop.h>
#include <LibCore/File.h>
#include <LibCore/System.h>
#if defined(AK_OS_WINDOWS)
#    include <AK/Windows.h>
#else
#    include <dlfcn.h>
#    include <fcntl.h>
#    include <unistd.h>
#endif
#include <openssl/evp.h>

namespace CdmServer {

namespace {

static constexpr size_t MAX_CDM_FILE_BYTES = 16 * MiB;

#if defined(AK_OS_WINDOWS)
static ErrorOr<Vector<wchar_t>> utf8_to_wide_nul(StringView input)
{
    if (input.is_empty())
        return Vector<wchar_t> { L'\0' };
    int required = MultiByteToWideChar(CP_UTF8, 0, input.characters_without_null_termination(), static_cast<int>(input.length()), nullptr, 0);
    if (required <= 0)
        return Error::from_windows_error();
    Vector<wchar_t> wide;
    TRY(wide.try_resize(static_cast<size_t>(required) + 1));
    int written = MultiByteToWideChar(CP_UTF8, 0, input.characters_without_null_termination(), static_cast<int>(input.length()), wide.data(), required);
    if (written <= 0)
        return Error::from_windows_error();
    wide[static_cast<size_t>(written)] = L'\0';
    return wide;
}

static Optional<ByteString> current_executable_path_utf8()
{
    Vector<wchar_t> buffer;
    buffer.resize(MAX_PATH);
    for (;;) {
        DWORD written = GetModuleFileNameW(nullptr, buffer.data(), static_cast<DWORD>(buffer.size()));
        if (written == 0)
            return {};
        if (written < buffer.size()) {
            int utf8_len = WideCharToMultiByte(CP_UTF8, 0, buffer.data(), static_cast<int>(written), nullptr, 0, nullptr, nullptr);
            if (utf8_len <= 0)
                return {};
            auto bytes = ByteBuffer::create_uninitialized(static_cast<size_t>(utf8_len));
            if (bytes.is_error())
                return {};
            int converted = WideCharToMultiByte(CP_UTF8, 0, buffer.data(), static_cast<int>(written), reinterpret_cast<char*>(bytes.value().data()), utf8_len, nullptr, nullptr);
            if (converted <= 0)
                return {};
            return ByteString { bytes.value().bytes() };
        }
        if (buffer.size() >= 32768)
            return {};
        buffer.resize(buffer.size() * 2);
    }
}
#else
static Optional<ByteString> current_executable_path_utf8()
{
    auto path = Core::System::current_executable_path();
    if (path.is_error())
        return {};
    return path.release_value();
}
#endif

static cdm::PlatformFile open_readonly_platform_file(ByteString const& path)
{
#if defined(AK_OS_WINDOWS)
    auto wide = utf8_to_wide_nul(path);
    if (wide.is_error())
        return cdm::kInvalidPlatformFile;
    HANDLE handle = CreateFileW(
        wide.value().data(),
        GENERIC_READ,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        nullptr,
        OPEN_EXISTING,
        FILE_ATTRIBUTE_NORMAL,
        nullptr);
    return handle == INVALID_HANDLE_VALUE ? cdm::kInvalidPlatformFile : static_cast<cdm::PlatformFile>(handle);
#else
    int fd = ::open(path.characters(), O_RDONLY | O_CLOEXEC);
    return fd < 0 ? cdm::kInvalidPlatformFile : fd;
#endif
}

static void close_platform_file(cdm::PlatformFile file)
{
    if (file == cdm::kInvalidPlatformFile)
        return;
#if defined(AK_OS_WINDOWS)
    CloseHandle(static_cast<HANDLE>(file));
#else
    ::close(file);
#endif
}

struct OwnedHostFile {
    AK_MAKE_NONCOPYABLE(OwnedHostFile);

public:
    OwnedHostFile() = default;
    OwnedHostFile(OwnedHostFile&& other)
        : path_storage(move(other.path_storage))
        , file(exchange(other.file, cdm::kInvalidPlatformFile))
        , sig_file(exchange(other.sig_file, cdm::kInvalidPlatformFile))
    {
    }
    OwnedHostFile& operator=(OwnedHostFile&& other)
    {
        if (this != &other) {
            close();
            path_storage = move(other.path_storage);
            file = exchange(other.file, cdm::kInvalidPlatformFile);
            sig_file = exchange(other.sig_file, cdm::kInvalidPlatformFile);
        }
        return *this;
    }
    ~OwnedHostFile() { close(); }

    void close()
    {
        close_platform_file(exchange(file, cdm::kInvalidPlatformFile));
        close_platform_file(exchange(sig_file, cdm::kInvalidPlatformFile));
    }

    cdm::HostFile take_host_file()
    {
        return cdm::HostFile {
#if defined(AK_OS_WINDOWS)
            .file_path = path_storage.data(),
#else
            .file_path = path_storage.characters(),
#endif
            .file = exchange(file, cdm::kInvalidPlatformFile),
            .sig_file = exchange(sig_file, cdm::kInvalidPlatformFile),
        };
    }

#if defined(AK_OS_WINDOWS)
    Vector<wchar_t> path_storage;
#else
    ByteString path_storage;
#endif
    cdm::PlatformFile file { cdm::kInvalidPlatformFile };
    cdm::PlatformFile sig_file { cdm::kInvalidPlatformFile };
};

static Optional<OwnedHostFile> open_host_file_pair(ByteString const& binary_path, bool require_sig)
{
    auto sig_path = ByteString::formatted("{}.sig", binary_path);
    auto sig_handle = open_readonly_platform_file(sig_path);
    if (require_sig && sig_handle == cdm::kInvalidPlatformFile)
        return {};

    auto file_handle = open_readonly_platform_file(binary_path);
    if (file_handle == cdm::kInvalidPlatformFile) {
        close_platform_file(sig_handle);
        return {};
    }

    OwnedHostFile entry;
#if defined(AK_OS_WINDOWS)
    auto wide = utf8_to_wide_nul(binary_path);
    if (wide.is_error()) {
        close_platform_file(file_handle);
        close_platform_file(sig_handle);
        return {};
    }
    entry.path_storage = wide.release_value();
#else
    entry.path_storage = binary_path;
#endif
    entry.file = file_handle;
    entry.sig_file = sig_handle;
    return entry;
}

static bool run_verify_cdm_host(cdm::VerifyCdmHostFunc verify_fn, ByteString const& cdm_path)
{
    if (!verify_fn)
        return false;

    Vector<OwnedHostFile> owned_files;
    if (auto cdm_entry = open_host_file_pair(cdm_path, /* require_sig */ false); cdm_entry.has_value())
        owned_files.append(cdm_entry.release_value());

    if (auto exe_path = current_executable_path_utf8(); exe_path.has_value() && *exe_path != cdm_path) {
        if (auto exe_entry = open_host_file_pair(*exe_path, /* require_sig */ false); exe_entry.has_value())
            owned_files.append(exe_entry.release_value());

        auto bin_dir = LexicalPath::dirname(*exe_path);
#if defined(AK_OS_WINDOWS)
        constexpr Array sibling_hosts = { "zendia.exe"sv, "ladybird-hub.exe"sv };
#else
        constexpr Array sibling_hosts = { "zendia"sv, "ladybird-hub"sv };
#endif
        for (auto sibling_name : sibling_hosts) {
            auto sibling_path = LexicalPath::join(bin_dir, sibling_name).string();
            if (sibling_path == *exe_path || sibling_path == cdm_path)
                continue;
            if (auto sibling_entry = open_host_file_pair(sibling_path, /* require_sig */ true); sibling_entry.has_value())
                owned_files.append(sibling_entry.release_value());
        }
    }

    if (owned_files.is_empty())
        return false;

    // Ownership of all valid PlatformFile handles transfers to VerifyCdmHost_0 per content_decryption_module_ext.h.
    Vector<cdm::HostFile> host_files;
    host_files.ensure_capacity(owned_files.size());
    for (auto& owned : owned_files)
        host_files.unchecked_append(owned.take_host_file());

    return verify_fn(host_files.data(), static_cast<u32>(host_files.size()));
}

static bool remove_file_if_exists(ByteString const& path)
{
#if defined(AK_OS_WINDOWS)
    auto wide = utf8_to_wide_nul(path);
    if (wide.is_error())
        return false;
    if (DeleteFileW(wide.value().data()))
        return true;
    auto err = GetLastError();
    return err == ERROR_FILE_NOT_FOUND || err == ERROR_PATH_NOT_FOUND;
#else
    auto unlink_result = Core::System::unlink(path);
    return !unlink_result.is_error() || (unlink_result.error().is_errno() && unlink_result.error().code() == ENOENT);
#endif
}

static bool replace_file(ByteString const& source, ByteString const& destination)
{
#if defined(AK_OS_WINDOWS)
    auto wide_src = utf8_to_wide_nul(source);
    auto wide_dst = utf8_to_wide_nul(destination);
    if (wide_src.is_error() || wide_dst.is_error())
        return false;
    return MoveFileExW(wide_src.value().data(), wide_dst.value().data(), MOVEFILE_REPLACE_EXISTING) != 0;
#else
    return !Core::System::rename(source, destination).is_error();
#endif
}

class HostBuffer final : public cdm::Buffer {
public:
    explicit HostBuffer(u32 capacity)
        : m_data(MUST(ByteBuffer::create_uninitialized(capacity)))
    {
    }

    void Destroy() override { delete this; }
    u32 Capacity() const override { return static_cast<u32>(m_data.size()); }
    u8* Data() override { return m_data.data(); }
    void SetSize(u32 size) override { m_size = min(size, Capacity()); }
    u32 Size() const override { return m_size; }

private:
    ByteBuffer m_data;
    u32 m_size { 0 };
};

class HostDecryptedBlock final : public cdm::DecryptedBlock {
public:
    ~HostDecryptedBlock() override
    {
        if (m_buffer)
            m_buffer->Destroy();
    }

    void SetDecryptedBuffer(cdm::Buffer* buffer) override
    {
        if (m_buffer)
            m_buffer->Destroy();
        m_buffer = buffer;
    }

    cdm::Buffer* DecryptedBuffer() override { return m_buffer; }
    void SetTimestamp(i64 timestamp) override { m_timestamp = timestamp; }
    i64 Timestamp() const override { return m_timestamp; }

private:
    cdm::Buffer* m_buffer { nullptr };
    i64 m_timestamp { 0 };
};

static bool is_valid_cdm_filename(StringView name)
{
    if (name.is_empty() || name.length() > 256)
        return false;
    if (name[0] == '_' || name[0] == '.')
        return false;
    if (name.contains(".."sv))
        return false;
    for (char ch : name) {
        if (!is_ascii_alphanumeric(ch) && ch != '.' && ch != '_' && ch != '-')
            return false;
    }
    return true;
}

class HostFileIO final : public cdm::FileIO {
public:
    HostFileIO(WeakPtr<CdmInstance> owner, cdm::FileIOClient* client)
        : m_owner(move(owner))
        , m_client(client)
        , m_alive(adopt_ref(*new AliveFlag))
    {
    }

    void Open(char const* file_name, u32 file_name_size) override
    {
        auto name_view = StringView { file_name, file_name_size };
        auto status = cdm::FileIOClient::Status::kError;
        if (m_owner && !m_opened && is_valid_cdm_filename(name_view)) {
            auto name = MUST(String::from_utf8(name_view));
            if (m_owner->open_files().contains(name)) {
                status = cdm::FileIOClient::Status::kInUse;
            } else {
                m_owner->open_files().set(name);
                m_file_name = move(name);
                m_opened = true;
                status = cdm::FileIOClient::Status::kSuccess;
            }
        }
        invoke_async([this, status] {
            if (m_client)
                m_client->OnOpenComplete(status);
        });
    }

    void Read() override
    {
        if (!m_owner || !m_opened) {
            invoke_async([this] {
                if (m_client)
                    m_client->OnReadComplete(cdm::FileIOClient::Status::kError, nullptr, 0);
            });
            return;
        }
        if (m_pending_io) {
            invoke_async([this] {
                if (m_client)
                    m_client->OnReadComplete(cdm::FileIOClient::Status::kInUse, nullptr, 0);
            });
            return;
        }
        m_pending_io = true;

        ByteBuffer content;
        auto status = cdm::FileIOClient::Status::kSuccess;
        if (m_owner->is_private() || m_owner->storage_directory().is_empty()) {
            if (auto existing = m_owner->memory_storage().get(m_file_name); existing.has_value())
                content = MUST(ByteBuffer::copy(existing->bytes()));
        } else {
            auto path = LexicalPath::join(m_owner->storage_directory(), m_file_name.bytes_as_string_view()).string();
            auto file = Core::File::open(path, Core::File::OpenMode::Read);
            if (!file.is_error()) {
                auto read_result = file.value()->read_until_eof();
                if (read_result.is_error() || read_result.value().size() > MAX_CDM_FILE_BYTES)
                    status = cdm::FileIOClient::Status::kError;
                else
                    content = read_result.release_value();
            } else if (file.error().is_errno() && file.error().code() == ENOENT) {
                // Missing file reads as empty (0 bytes) per the CDM FileIO contract.
                status = cdm::FileIOClient::Status::kSuccess;
            } else {
                status = cdm::FileIOClient::Status::kError;
            }
        }

        invoke_async([this, status, content = move(content)] {
            m_pending_io = false;
            if (!m_client)
                return;
            if (status == cdm::FileIOClient::Status::kSuccess)
                m_client->OnReadComplete(status, content.is_empty() ? nullptr : content.data(), static_cast<u32>(content.size()));
            else
                m_client->OnReadComplete(status, nullptr, 0);
        });
    }

    void Write(u8 const* data, u32 data_size) override
    {
        if (!m_owner || !m_opened) {
            invoke_async([this] {
                if (m_client)
                    m_client->OnWriteComplete(cdm::FileIOClient::Status::kError);
            });
            return;
        }
        if (m_pending_io) {
            invoke_async([this] {
                if (m_client)
                    m_client->OnWriteComplete(cdm::FileIOClient::Status::kInUse);
            });
            return;
        }
        if (data_size > MAX_CDM_FILE_BYTES) {
            invoke_async([this] {
                if (m_client)
                    m_client->OnWriteComplete(cdm::FileIOClient::Status::kError);
            });
            return;
        }
        m_pending_io = true;

        auto status = cdm::FileIOClient::Status::kSuccess;
        if (m_owner->is_private() || m_owner->storage_directory().is_empty()) {
            if (!data || data_size == 0)
                m_owner->memory_storage().remove(m_file_name);
            else
                m_owner->memory_storage().set(m_file_name, MUST(ByteBuffer::copy(ReadonlyBytes { data, data_size })));
        } else {
            auto path = LexicalPath::join(m_owner->storage_directory(), m_file_name.bytes_as_string_view()).string();
            if (!data || data_size == 0) {
                if (!remove_file_if_exists(path))
                    status = cdm::FileIOClient::Status::kError;
            } else {
                auto tmp_path = ByteString::formatted("{}.tmp", path);
                auto file = Core::File::open(tmp_path, Core::File::OpenMode::Write | Core::File::OpenMode::Truncate);
                if (file.is_error()) {
                    status = cdm::FileIOClient::Status::kError;
                } else if (auto write_res = file.value()->write_until_depleted(ReadonlyBytes { data, data_size }); write_res.is_error()) {
                    status = cdm::FileIOClient::Status::kError;
                    (void)remove_file_if_exists(tmp_path);
                } else {
                    file.value()->close();
                    if (!replace_file(tmp_path, path)) {
                        status = cdm::FileIOClient::Status::kError;
                        (void)remove_file_if_exists(tmp_path);
                    }
                }
            }
        }

        invoke_async([this, status] {
            m_pending_io = false;
            if (m_client)
                m_client->OnWriteComplete(status);
        });
    }

    void Close() override
    {
        m_alive->alive = false;
        m_client = nullptr;
        if (m_owner && m_opened)
            m_owner->open_files().remove(m_file_name);
        delete this;
    }

private:
    struct AliveFlag final : public RefCounted<AliveFlag> {
        bool alive { true };
    };

    void invoke_async(Function<void()> fn)
    {
        if (Core::EventLoop::is_running()) {
            Core::EventLoop::current().deferred_invoke([alive = m_alive, fn = move(fn)] {
                if (alive->alive)
                    fn();
            });
        } else {
            fn();
        }
    }

    WeakPtr<CdmInstance> m_owner;
    cdm::FileIOClient* m_client { nullptr };
    NonnullRefPtr<AliveFlag> m_alive;
    String m_file_name;
    bool m_opened { false };
    bool m_pending_io { false };
};

}

ErrorOr<NonnullOwnPtr<CdmLibrary>> CdmLibrary::load(ByteString const& path, bool initialize_now)
{
#if defined(AK_OS_WINDOWS)
    auto wide_path = TRY(utf8_to_wide_nul(path));
    HMODULE module = LoadLibraryExW(wide_path.data(), nullptr, LOAD_WITH_ALTERED_SEARCH_PATH);
    if (!module)
        module = LoadLibraryW(wide_path.data());
    if (!module)
        return Error::from_windows_error();
    void* handle = reinterpret_cast<void*>(module);
    auto resolve_symbol = [module](char const* name) -> void* {
        return reinterpret_cast<void*>(GetProcAddress(module, name));
    };
    auto close_library = [](void* h) {
        FreeLibrary(reinterpret_cast<HMODULE>(h));
    };
#else
    void* handle = dlopen(path.characters(), RTLD_NOW | RTLD_LOCAL);
    if (!handle)
        return Error::from_string_view(StringView { dlerror(), strlen(dlerror()) });
    auto resolve_symbol = [handle](char const* name) -> void* {
        return dlsym(handle, name);
    };
    auto close_library = [](void* h) {
        dlclose(h);
    };
#endif

    auto init_fn = reinterpret_cast<cdm::InitializeCdmModuleFunc>(resolve_symbol("InitializeCdmModule_4"));
    auto deinit_fn = reinterpret_cast<cdm::DeinitializeCdmModuleFunc>(resolve_symbol("DeinitializeCdmModule"));
    auto create_fn = reinterpret_cast<cdm::CreateCdmInstanceFunc>(resolve_symbol("CreateCdmInstance"));
    auto version_fn = reinterpret_cast<cdm::GetCdmVersionFunc>(resolve_symbol("GetCdmVersion"));
    auto verify_fn = reinterpret_cast<cdm::VerifyCdmHostFunc>(resolve_symbol("VerifyCdmHost_0"));

    if (!init_fn || !create_fn) {
        close_library(handle);
        return Error::from_string_literal("CDM library is missing required entry points");
    }

    // Per Chromium's content_decryption_module_ext.h, VerifyCdmHost_0 must run before InitializeCdmModule_4().
    bool host_verified = run_verify_cdm_host(verify_fn, path);

    String version;
    if (version_fn) {
        if (char const* raw = version_fn(); raw)
            version = MUST(String::from_utf8(StringView { raw, strlen(raw) }));
    }

    auto library = adopt_own(*new CdmLibrary(handle, init_fn, deinit_fn, create_fn, move(version), false, host_verified));
    if (initialize_now)
        library->initialize_module();
    return library;
}

CdmLibrary::CdmLibrary(void* handle, cdm::InitializeCdmModuleFunc init_fn, cdm::DeinitializeCdmModuleFunc deinit_fn, cdm::CreateCdmInstanceFunc create_fn, String version, bool initialized, bool host_verified)
    : m_handle(handle)
    , m_initialize(init_fn)
    , m_deinitialize(deinit_fn)
    , m_create_instance(create_fn)
    , m_version(move(version))
    , m_initialized(initialized)
    , m_host_verified(host_verified)
{
}

void CdmLibrary::initialize_module()
{
    if (m_initialized)
        return;
    if (m_initialize)
        m_initialize();
    m_initialized = true;
}

CdmLibrary::~CdmLibrary()
{
    if (m_initialized && m_deinitialize)
        m_deinitialize();
    if (m_handle) {
#if defined(AK_OS_WINDOWS)
        FreeLibrary(reinterpret_cast<HMODULE>(m_handle));
#else
        dlclose(m_handle);
#endif
    }
}

void* CdmInstance::get_cdm_host_callback(int host_interface_version, void* user_data)
{
    auto* self = static_cast<CdmInstance*>(user_data);
    if (host_interface_version == cdm::Host_11::kVersion)
        return &self->m_host_11;
    if (host_interface_version == cdm::Host_10::kVersion)
        return &self->m_host_10;
    return nullptr;
}

ErrorOr<NonnullOwnPtr<CdmInstance>> CdmInstance::create(
    CdmLibrary const& library,
    StringView key_system,
    ByteString storage_directory,
    bool is_private,
    bool allow_distinctive_identifier,
    bool allow_persistent_state,
    CdmCallbacks callbacks)
{
    auto instance = adopt_own(*new CdmInstance(move(storage_directory), is_private, allow_persistent_state, library.version(), move(callbacks)));

    auto* create_fn = library.create_instance_fn();
    void* raw_cdm = create_fn(cdm::ContentDecryptionModule_11::kVersion, key_system.characters_without_null_termination(), static_cast<u32>(key_system.length()), &CdmInstance::get_cdm_host_callback, instance.ptr());
    if (raw_cdm) {
        instance->m_interface_version = cdm::ContentDecryptionModule_11::kVersion;
        instance->m_cdm_11 = static_cast<cdm::ContentDecryptionModule_11*>(raw_cdm);
        instance->m_cdm_11->Initialize(allow_distinctive_identifier, allow_persistent_state, false);
        return instance;
    }

    raw_cdm = create_fn(cdm::ContentDecryptionModule_10::kVersion, key_system.characters_without_null_termination(), static_cast<u32>(key_system.length()), &CdmInstance::get_cdm_host_callback, instance.ptr());
    if (raw_cdm) {
        instance->m_interface_version = cdm::ContentDecryptionModule_10::kVersion;
        instance->m_cdm_10 = static_cast<cdm::ContentDecryptionModule_10*>(raw_cdm);
        instance->m_cdm_10->Initialize(allow_distinctive_identifier, allow_persistent_state, false);
        return instance;
    }

    return Error::from_string_literal("CDM did not create a supported interface instance (v10/v11)");
}

CdmInstance::CdmInstance(ByteString storage_directory, bool is_private, bool allow_persistent_state, String cdm_version, CdmCallbacks callbacks)
    : m_host_10(*this)
    , m_host_11(*this)
    , m_storage_directory(move(storage_directory))
    , m_is_private(is_private)
    , m_allow_persistent_state(allow_persistent_state)
    , m_cdm_version(move(cdm_version))
    , m_callbacks(move(callbacks))
{
}

CdmInstance::~CdmInstance()
{
    for (auto& [_, timer] : m_timers)
        timer->stop();
    m_timers.clear();

    if (m_cdm_11) {
        m_cdm_11->Destroy();
        m_cdm_11 = nullptr;
    }
    if (m_cdm_10) {
        m_cdm_10->Destroy();
        m_cdm_10 = nullptr;
    }
}

void CdmInstance::set_server_certificate(u32 promise_id, ReadonlyBytes certificate)
{
    if (m_cdm_11)
        m_cdm_11->SetServerCertificate(promise_id, certificate.data(), static_cast<u32>(certificate.size()));
    else if (m_cdm_10)
        m_cdm_10->SetServerCertificate(promise_id, certificate.data(), static_cast<u32>(certificate.size()));
}

void CdmInstance::create_session_and_generate_request(u32 promise_id, cdm::SessionType session_type, cdm::InitDataType init_data_type, ReadonlyBytes init_data)
{
    if (m_cdm_11)
        m_cdm_11->CreateSessionAndGenerateRequest(promise_id, session_type, init_data_type, init_data.data(), static_cast<u32>(init_data.size()));
    else if (m_cdm_10)
        m_cdm_10->CreateSessionAndGenerateRequest(promise_id, session_type, init_data_type, init_data.data(), static_cast<u32>(init_data.size()));
}

void CdmInstance::load_session(u32 promise_id, cdm::SessionType session_type, StringView session_id)
{
    if (m_cdm_11)
        m_cdm_11->LoadSession(promise_id, session_type, session_id.characters_without_null_termination(), static_cast<u32>(session_id.length()));
    else if (m_cdm_10)
        m_cdm_10->LoadSession(promise_id, session_type, session_id.characters_without_null_termination(), static_cast<u32>(session_id.length()));
}

void CdmInstance::update_session(u32 promise_id, StringView session_id, ReadonlyBytes response)
{
    if (m_cdm_11)
        m_cdm_11->UpdateSession(promise_id, session_id.characters_without_null_termination(), static_cast<u32>(session_id.length()), response.data(), static_cast<u32>(response.size()));
    else if (m_cdm_10)
        m_cdm_10->UpdateSession(promise_id, session_id.characters_without_null_termination(), static_cast<u32>(session_id.length()), response.data(), static_cast<u32>(response.size()));
}

void CdmInstance::close_session(u32 promise_id, StringView session_id)
{
    if (m_cdm_11)
        m_cdm_11->CloseSession(promise_id, session_id.characters_without_null_termination(), static_cast<u32>(session_id.length()));
    else if (m_cdm_10)
        m_cdm_10->CloseSession(promise_id, session_id.characters_without_null_termination(), static_cast<u32>(session_id.length()));
}

void CdmInstance::remove_session(u32 promise_id, StringView session_id)
{
    if (m_cdm_11)
        m_cdm_11->RemoveSession(promise_id, session_id.characters_without_null_termination(), static_cast<u32>(session_id.length()));
    else if (m_cdm_10)
        m_cdm_10->RemoveSession(promise_id, session_id.characters_without_null_termination(), static_cast<u32>(session_id.length()));
}

DecryptResult CdmInstance::decrypt(
    cdm::EncryptionScheme scheme,
    ReadonlyBytes key_id,
    ReadonlyBytes iv,
    ReadonlySpan<u32> clear_bytes,
    ReadonlySpan<u32> protected_bytes,
    u8 crypt_byte_block,
    u8 skip_byte_block,
    i64 timestamp_us,
    ReadonlyBytes encrypted_data)
{
    if (!m_cdm_10 && !m_cdm_11)
        return { static_cast<u8>(cdm::kDecryptError), {} };

    // Widevine expects 16-byte IVs; zero-pad 8-byte CENC IVs on the right (counter = 0).
    Array<u8, 16> padded_iv {};
    if (iv.size() > 16)
        return { static_cast<u8>(cdm::kDecryptError), {} };
    for (size_t i = 0; i < iv.size(); ++i)
        padded_iv[i] = iv[i];

    Vector<cdm::SubsampleEntry> subsamples;
    size_t subsample_count = min(clear_bytes.size(), protected_bytes.size());
    subsamples.ensure_capacity(subsample_count);
    for (size_t i = 0; i < subsample_count; ++i)
        subsamples.unchecked_append({ clear_bytes[i], protected_bytes[i] });

    cdm::InputBuffer_2 input {};
    input.data = encrypted_data.data();
    input.data_size = static_cast<u32>(encrypted_data.size());
    input.encryption_scheme = scheme;
    input.key_id = key_id.data();
    input.key_id_size = static_cast<u32>(key_id.size());
    input.iv = iv.is_empty() ? nullptr : padded_iv.data();
    input.iv_size = iv.is_empty() ? 0u : 16u;
    input.subsamples = subsamples.is_empty() ? nullptr : subsamples.data();
    input.num_subsamples = static_cast<u32>(subsamples.size());
    input.pattern = { crypt_byte_block, skip_byte_block };
    input.timestamp = timestamp_us;

    HostDecryptedBlock output;
    cdm::Status status = m_cdm_11 ? m_cdm_11->Decrypt(input, &output) : m_cdm_10->Decrypt(input, &output);
    if (status != cdm::kSuccess)
        return { static_cast<u8>(status), {} };

    auto* buffer = output.DecryptedBuffer();
    if (!buffer)
        return { static_cast<u8>(cdm::kSuccess), {} };

    auto copied = ByteBuffer::copy(ReadonlyBytes { buffer->Data(), buffer->Size() });
    if (copied.is_error())
        return { static_cast<u8>(cdm::kDecryptError), {} };

    return { static_cast<u8>(cdm::kSuccess), copied.release_value() };
}

cdm::Buffer* CdmInstance::host_allocate(u32 capacity)
{
    if (capacity > 64 * MiB)
        return nullptr;
    return new HostBuffer(capacity);
}

void CdmInstance::host_set_timer(i64 delay_ms, void* context)
{
    if (!Core::EventLoop::is_running())
        return;
    auto timer_id = m_next_timer_id++;
    auto clamped_ms = static_cast<int>(clamp<i64>(delay_ms, 0, NumericLimits<int>::max()));
    auto timer = Core::Timer::create_single_shot(AK::Duration::from_milliseconds(clamped_ms), [weak = make_weak_ptr(), timer_id, context] {
        if (!weak)
            return;
        auto* self = weak.ptr();
        self->m_timers.remove(timer_id);
        if (self->m_cdm_11)
            self->m_cdm_11->TimerExpired(context);
        else if (self->m_cdm_10)
            self->m_cdm_10->TimerExpired(context);
    });
    m_timers.set(timer_id, timer);
    timer->start();
}

cdm::Time CdmInstance::host_get_current_wall_time()
{
    auto now = UnixDateTime::now();
    return static_cast<double>(now.milliseconds_since_epoch()) / 1000.0;
}

void CdmInstance::host_on_initialized(bool success)
{
    if (m_callbacks.on_initialized)
        m_callbacks.on_initialized(success);
}

void CdmInstance::host_on_resolve_key_status_promise(u32 promise_id, cdm::KeyStatus)
{
    if (m_callbacks.on_resolve_promise)
        m_callbacks.on_resolve_promise(promise_id);
}

void CdmInstance::host_on_resolve_new_session_promise(u32 promise_id, char const* session_id, u32 session_id_size)
{
    String sid;
    if (session_id && session_id_size > 0)
        sid = MUST(String::from_utf8(StringView { session_id, session_id_size }));
    if (m_callbacks.on_resolve_new_session_promise)
        m_callbacks.on_resolve_new_session_promise(promise_id, move(sid));
}

void CdmInstance::host_on_resolve_promise(u32 promise_id)
{
    if (m_callbacks.on_resolve_promise)
        m_callbacks.on_resolve_promise(promise_id);
}

void CdmInstance::host_on_reject_promise(u32 promise_id, cdm::Exception exception, u32 system_code, char const* error_message, u32 error_message_size)
{
    String message;
    if (error_message && error_message_size > 0)
        message = MUST(String::from_utf8(StringView { error_message, error_message_size }));
    if (m_callbacks.on_reject_promise)
        m_callbacks.on_reject_promise(promise_id, static_cast<u8>(exception), system_code, move(message));
}

void CdmInstance::host_on_session_message(char const* session_id, u32 session_id_size, cdm::MessageType message_type, char const* message, u32 message_size)
{
    String sid;
    if (session_id && session_id_size > 0)
        sid = MUST(String::from_utf8(StringView { session_id, session_id_size }));
    ByteBuffer payload;
    if (message && message_size > 0)
        payload = MUST(ByteBuffer::copy(ReadonlyBytes { reinterpret_cast<u8 const*>(message), message_size }));
    if (m_callbacks.on_session_message)
        m_callbacks.on_session_message(move(sid), static_cast<u8>(message_type), move(payload));
}

void CdmInstance::host_on_session_keys_change(char const* session_id, u32 session_id_size, bool has_additional_usable_key, cdm::KeyInformation const* keys_info, u32 keys_info_count)
{
    String sid;
    if (session_id && session_id_size > 0)
        sid = MUST(String::from_utf8(StringView { session_id, session_id_size }));
    Vector<KeyInfo> keys;
    keys.ensure_capacity(keys_info_count);
    for (u32 i = 0; i < keys_info_count; ++i) {
        auto const& info = keys_info[i];
        ByteBuffer kid;
        if (info.key_id && info.key_id_size > 0)
            kid = MUST(ByteBuffer::copy(ReadonlyBytes { info.key_id, info.key_id_size }));
        keys.unchecked_append({ move(kid), static_cast<u8>(info.status), info.system_code });
    }
    if (m_callbacks.on_session_keys_change)
        m_callbacks.on_session_keys_change(move(sid), has_additional_usable_key, move(keys));
}

void CdmInstance::host_on_expiration_change(char const* session_id, u32 session_id_size, cdm::Time new_expiry_time)
{
    String sid;
    if (session_id && session_id_size > 0)
        sid = MUST(String::from_utf8(StringView { session_id, session_id_size }));
    if (m_callbacks.on_expiration_change)
        m_callbacks.on_expiration_change(move(sid), new_expiry_time);
}

void CdmInstance::host_on_session_closed(char const* session_id, u32 session_id_size)
{
    String sid;
    if (session_id && session_id_size > 0)
        sid = MUST(String::from_utf8(StringView { session_id, session_id_size }));
    if (m_callbacks.on_session_closed)
        m_callbacks.on_session_closed(move(sid));
}

void CdmInstance::host_send_platform_challenge(char const*, u32, char const*, u32)
{
    // Platform verification is unavailable without a Google-signed build.
    auto respond = [weak = make_weak_ptr()] {
        if (!weak)
            return;
        cdm::PlatformChallengeResponse empty {};
        if (weak->m_cdm_11)
            weak->m_cdm_11->OnPlatformChallengeResponse(empty);
        else if (weak->m_cdm_10)
            weak->m_cdm_10->OnPlatformChallengeResponse(empty);
    };
    if (Core::EventLoop::is_running())
        Core::EventLoop::current().deferred_invoke(move(respond));
    else
        respond();
}

void CdmInstance::host_enable_output_protection(u32)
{
}

void CdmInstance::host_query_output_protection_status()
{
    auto respond = [weak = make_weak_ptr()] {
        if (!weak)
            return;
        if (weak->m_cdm_11)
            weak->m_cdm_11->OnQueryOutputProtectionStatus(cdm::kQuerySucceeded, cdm::kLinkTypeNone, cdm::kProtectionNone);
        else if (weak->m_cdm_10)
            weak->m_cdm_10->OnQueryOutputProtectionStatus(cdm::kQuerySucceeded, cdm::kLinkTypeNone, cdm::kProtectionNone);
    };
    if (Core::EventLoop::is_running())
        Core::EventLoop::current().deferred_invoke(move(respond));
    else
        respond();
}

void CdmInstance::host_on_deferred_initialization_done(cdm::StreamType, cdm::Status)
{
}

cdm::FileIO* CdmInstance::host_create_file_io(cdm::FileIOClient* client)
{
    if (!m_allow_persistent_state || !client)
        return nullptr;
    return new HostFileIO(make_weak_ptr(), client);
}

Optional<ByteBuffer> CdmInstance::compute_storage_id()
{
    if (m_is_private || !m_allow_persistent_state || m_storage_directory.is_empty())
        return {};
    auto salt_path = LexicalPath::join(m_storage_directory, ".storage_salt"sv).string();
    ByteBuffer salt;
    if (auto file = Core::File::open(salt_path, Core::File::OpenMode::Read); !file.is_error()) {
        if (auto read = file.value()->read_until_eof(); !read.is_error() && read.value().size() == 32)
            salt = read.release_value();
    }
    if (salt.size() != 32) {
        salt = MUST(ByteBuffer::create_uninitialized(32));
        fill_with_random(salt);
        if (auto file = Core::File::open(salt_path, Core::File::OpenMode::Write | Core::File::OpenMode::Truncate); !file.is_error())
            (void)file.value()->write_until_depleted(salt.bytes());
    }
    Array<u8, 32> digest {};
    unsigned int digest_len = 0;
    ByteBuffer material;
    material.append("zendia-widevine-storage-id-v1"sv.bytes());
    material.append(salt.bytes());
    if (EVP_Digest(material.data(), material.size(), digest.data(), &digest_len, EVP_sha256(), nullptr) != 1 || digest_len != 32)
        return {};
    return MUST(ByteBuffer::copy(digest.span()));
}

void CdmInstance::host_request_storage_id(u32 version)
{
    u32 out_version = version == 0 ? 1u : version;
    Optional<ByteBuffer> id;
    if (version < 0x80000000u && (version == 0 || version == 1))
        id = compute_storage_id();

    auto respond = [weak = make_weak_ptr(), out_version, id = move(id)] {
        if (!weak)
            return;
        u8 const* data = id.has_value() ? id->data() : nullptr;
        u32 size = id.has_value() ? static_cast<u32>(id->size()) : 0u;
        if (weak->m_cdm_11)
            weak->m_cdm_11->OnStorageId(out_version, data, size);
        else if (weak->m_cdm_10)
            weak->m_cdm_10->OnStorageId(out_version, data, size);
    };
    if (Core::EventLoop::is_running())
        Core::EventLoop::current().deferred_invoke(move(respond));
    else
        respond();
}

}
