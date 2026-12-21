/*
 * Copyright (c) 2026-present, the Ladybird developers.
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/Atomic.h>
#include <AK/ByteString.h>
#include <AK/ConditionVariable.h>
#include <AK/Format.h>
#include <AK/Function.h>
#include <AK/HashTable.h>
#include <AK/Math.h>
#include <AK/Mutex.h>
#include <AK/NeverDestroyed.h>
#include <AK/ScopeGuard.h>
#include <AK/Time.h>
#include <AK/Vector.h>
#include <CameraServer/CameraBackend.h>
#include <LibCore/EventLoop.h>
#include <LibThreading/Thread.h>
#include <LibThreading/ThreadPool.h>

#include <AK/Windows.h>
#include <cfgmgr32.h>
#include <mfapi.h>
#include <mferror.h>
#include <mfidl.h>
#include <mfreadwrite.h>
#include <wrl/client.h>

namespace CameraServer {

using Microsoft::WRL::ComPtr;

namespace {

constexpr auto MF_DEVICE_ID_PREFIX = "mf:"sv;

// KSCATEGORY_VIDEO_CAMERA ({e5323777-f976-4f5b-9b55-b94699c46e44})
constexpr GUID k_devinterface_video_camera = {
    0xe5323777, 0xf976, 0x4f5b, { 0x9b, 0x55, 0xb9, 0x46, 0x99, 0xc4, 0x6e, 0x44 }
};

// KSCATEGORY_CAPTURE ({65e8773d-8f56-11d0-a3b9-00a0c9223196})
constexpr GUID k_devinterface_capture = {
    0x65e8773d, 0x8f56, 0x11d0, { 0xa3, 0xb9, 0x00, 0xa0, 0xc9, 0x22, 0x31, 0x96 }
};

// IAgileObject ({94ea2b94-e9cc-49e0-c0ff-ee64ca8f5b90})
constexpr GUID k_iid_agile_object = {
    0x94ea2b94, 0xe9cc, 0x49e0, { 0xc0, 0xff, 0xee, 0x64, 0xca, 0x8f, 0x5b, 0x90 }
};

struct ComThreadScope {
    ~ComThreadScope()
    {
        if (initialized)
            CoUninitialize();
    }
    bool initialized { false };
};

static thread_local ComThreadScope s_com_scope {};

static ErrorOr<void> ensure_com_initialized()
{
    if (s_com_scope.initialized)
        return {};
    HRESULT hr = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    if (SUCCEEDED(hr)) {
        s_com_scope.initialized = true;
        return {};
    }
    if (hr == RPC_E_CHANGED_MODE)
        return {};
    return Error::from_windows_error(hr);
}

static ByteString wide_to_utf8(wchar_t const* wide)
{
    if (!wide || *wide == L'\0')
        return {};
    int needed = WideCharToMultiByte(CP_UTF8, 0, wide, -1, nullptr, 0, nullptr, nullptr);
    if (needed <= 1)
        return {};
    Vector<char> buffer;
    buffer.resize(static_cast<size_t>(needed));
    int written = WideCharToMultiByte(CP_UTF8, 0, wide, -1, buffer.data(), needed, nullptr, nullptr);
    if (written <= 1)
        return {};
    return ByteString { buffer.data(), static_cast<size_t>(written - 1) };
}

static ByteString mf_allocated_string(IMFActivate& activate, REFGUID key)
{
    LPWSTR raw = nullptr;
    UINT32 length = 0;
    if (FAILED(activate.GetAllocatedString(key, &raw, &length)) || !raw)
        return {};
    ScopeGuard free_raw { [&] { CoTaskMemFree(raw); } };
    return wide_to_utf8(raw);
}

static StringView pixel_format_name(PixelFormat format)
{
    switch (format) {
    case PixelFormat::I420:
        return "I420"sv;
    case PixelFormat::NV12:
        return "NV12"sv;
    case PixelFormat::YUY2:
        return "YUY2"sv;
    case PixelFormat::BGRA:
        return "BGRA"sv;
    case PixelFormat::RGBA:
        return "RGBA"sv;
    case PixelFormat::MJPEG:
        return "MJPEG"sv;
    }
    return "unknown"sv;
}

static void enumerate_mf_cameras_for_category(Optional<GUID> const& category, Vector<Camera::DeviceInfo>& devices, HashTable<ByteString>& seen_links)
{
    ComPtr<IMFAttributes> attributes;
    UINT32 attr_count = category.has_value() ? 2 : 1;
    HRESULT hr = MFCreateAttributes(&attributes, attr_count);
    if (FAILED(hr) || !attributes) {
        warnln("CameraServer (MF): MFCreateAttributes failed: {}", Error::from_windows_error(hr));
        return;
    }
    hr = attributes->SetGUID(MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID);
    if (FAILED(hr)) {
        warnln("CameraServer (MF): SetGUID(SOURCE_TYPE) failed: {}", Error::from_windows_error(hr));
        return;
    }
    if (category.has_value()) {
        hr = attributes->SetGUID(MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_CATEGORY, *category);
        if (FAILED(hr)) {
            warnln("CameraServer (MF): SetGUID(VIDCAP_CATEGORY) failed: {}", Error::from_windows_error(hr));
            return;
        }
    }

    IMFActivate** raw_devices = nullptr;
    UINT32 count = 0;
    hr = MFEnumDeviceSources(attributes.Get(), &raw_devices, &count);
    if (FAILED(hr)) {
        warnln("CameraServer (MF): MFEnumDeviceSources failed: {}", Error::from_windows_error(hr));
        return;
    }
    if (!raw_devices || count == 0)
        return;

    ScopeGuard free_list { [&] {
        for (UINT32 i = 0; i < count; ++i) {
            if (raw_devices[i])
                raw_devices[i]->Release();
        }
        CoTaskMemFree(raw_devices);
    } };

    for (UINT32 i = 0; i < count; ++i) {
        if (!raw_devices[i])
            continue;
        auto symbolic_link = mf_allocated_string(*raw_devices[i], MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK);
        if (symbolic_link.is_empty())
            continue;
        auto dedup_key = symbolic_link.to_lowercase();
        if (seen_links.contains(dedup_key))
            continue;
        seen_links.set(move(dedup_key));

        auto label = mf_allocated_string(*raw_devices[i], MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME);
        if (label.is_empty())
            label = ByteString::formatted("Camera {}", devices.size() + 1);
        devices.append(Camera::DeviceInfo {
            .dom_device_id = ByteString::formatted("{}{}", MF_DEVICE_ID_PREFIX, symbolic_link),
            .label = move(label),
            .group_id = {},
            .is_default = devices.is_empty(),
        });
    }
}

static Vector<Camera::DeviceInfo> enumerate_mf_cameras()
{
    Vector<Camera::DeviceInfo> devices;
    if (auto com_err = ensure_com_initialized(); com_err.is_error()) {
        warnln("CameraServer (MF): CoInitializeEx failed during enumeration: {}", com_err.error());
        return devices;
    }

    HashTable<ByteString> seen_links;
    // Default VIDCAP query enumerates KSCATEGORY_VIDEO_CAMERA; follow up with KSCATEGORY_CAPTURE so USB capture cards
    // and legacy/virtual camera bridges that register only under KSCATEGORY_CAPTURE are also discovered.
    enumerate_mf_cameras_for_category({}, devices, seen_links);
    enumerate_mf_cameras_for_category(k_devinterface_capture, devices, seen_links);
    return devices;
}

static Optional<PixelFormat> pixel_format_for_subtype(GUID const& subtype, bool allow_mjpeg)
{
    if (IsEqualGUID(subtype, MFVideoFormat_NV12))
        return PixelFormat::NV12;
    if (IsEqualGUID(subtype, MFVideoFormat_YUY2))
        return PixelFormat::YUY2;
    if (IsEqualGUID(subtype, MFVideoFormat_I420))
        return PixelFormat::I420;
    if (IsEqualGUID(subtype, MFVideoFormat_RGB32) || IsEqualGUID(subtype, MFVideoFormat_ARGB32))
        return PixelFormat::BGRA;
    if (allow_mjpeg && IsEqualGUID(subtype, MFVideoFormat_MJPG))
        return PixelFormat::MJPEG;
    return {};
}

static size_t default_stride_for(PixelFormat format, u32 width)
{
    switch (format) {
    case PixelFormat::I420:
    case PixelFormat::NV12:
        return width;
    case PixelFormat::YUY2:
        return static_cast<size_t>(width) * 2;
    case PixelFormat::BGRA:
    case PixelFormat::RGBA:
        return static_cast<size_t>(width) * 4;
    case PixelFormat::MJPEG:
        return 0;
    }
    return width;
}

static size_t expected_buffer_bytes(PixelFormat format, size_t stride, u32 height)
{
    switch (format) {
    case PixelFormat::I420:
    case PixelFormat::NV12:
        return stride * height + stride * ((height + 1) / 2);
    case PixelFormat::YUY2:
    case PixelFormat::BGRA:
    case PixelFormat::RGBA:
        return stride * height;
    case PixelFormat::MJPEG:
        return 0;
    }
    return stride * height;
}

static ErrorOr<ComPtr<IMFMediaSource>> activate_camera_source_in_category(Optional<GUID> const& category, StringView wanted_link, bool allow_first_fallback)
{
    ComPtr<IMFAttributes> attributes;
    HRESULT hr = MFCreateAttributes(&attributes, category.has_value() ? 2 : 1);
    if (FAILED(hr) || !attributes)
        return Error::from_windows_error(hr);
    hr = attributes->SetGUID(MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID);
    if (FAILED(hr))
        return Error::from_windows_error(hr);
    if (category.has_value()) {
        hr = attributes->SetGUID(MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_CATEGORY, *category);
        if (FAILED(hr))
            return Error::from_windows_error(hr);
    }

    IMFActivate** raw_devices = nullptr;
    UINT32 count = 0;
    hr = MFEnumDeviceSources(attributes.Get(), &raw_devices, &count);
    if (FAILED(hr))
        return Error::from_windows_error(hr);
    if (!raw_devices || count == 0)
        return Error::from_string_literal("No Media Foundation camera devices available");

    ScopeGuard free_list { [&] {
        for (UINT32 i = 0; i < count; ++i) {
            if (raw_devices[i])
                raw_devices[i]->Release();
        }
        CoTaskMemFree(raw_devices);
    } };

    IMFActivate* chosen = nullptr;
    if (!wanted_link.is_empty()) {
        for (UINT32 i = 0; i < count; ++i) {
            if (!raw_devices[i])
                continue;
            auto link = mf_allocated_string(*raw_devices[i], MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK);
            if (link.equals_ignoring_ascii_case(wanted_link)) {
                chosen = raw_devices[i];
                break;
            }
        }
    }
    if (!chosen && allow_first_fallback)
        chosen = raw_devices[0];
    if (!chosen)
        return Error::from_string_literal("Requested camera not found in category");

    ComPtr<IMFMediaSource> media_source;
    hr = chosen->ActivateObject(IID_PPV_ARGS(&media_source));
    if (FAILED(hr) || !media_source)
        return Error::from_windows_error(hr);
    return media_source;
}

static ErrorOr<ComPtr<IMFMediaSource>> activate_camera_source(ByteString const& requested_device_id)
{
    StringView wanted_link;
    if (requested_device_id.starts_with(MF_DEVICE_ID_PREFIX))
        wanted_link = requested_device_id.substring_view(MF_DEVICE_ID_PREFIX.length());

    if (!wanted_link.is_empty()) {
        if (auto exact = activate_camera_source_in_category({}, wanted_link, false); !exact.is_error())
            return exact.release_value();
        if (auto exact = activate_camera_source_in_category(k_devinterface_capture, wanted_link, false); !exact.is_error())
            return exact.release_value();
    }

    if (auto primary = activate_camera_source_in_category({}, {}, true); !primary.is_error())
        return primary.release_value();
    return activate_camera_source_in_category(k_devinterface_capture, {}, true);
}

struct ChosenFormat {
    PixelFormat pixel_format { PixelFormat::NV12 };
    u32 width { DEFAULT_WIDTH };
    u32 height { DEFAULT_HEIGHT };
    u32 frame_rate { DEFAULT_FRAME_RATE };
    i32 signed_stride { 0 };
};

static ErrorOr<ChosenFormat> read_current_format(IMFSourceReader& reader, bool allow_mjpeg)
{
    ComPtr<IMFMediaType> current_type;
    HRESULT hr = reader.GetCurrentMediaType(static_cast<DWORD>(MF_SOURCE_READER_FIRST_VIDEO_STREAM), &current_type);
    if (FAILED(hr) || !current_type)
        return Error::from_windows_error(hr);

    GUID current_subtype {};
    (void)current_type->GetGUID(MF_MT_SUBTYPE, &current_subtype);
    auto format = pixel_format_for_subtype(current_subtype, allow_mjpeg);
    if (!format.has_value())
        return Error::from_string_literal("Unsupported Media Foundation camera pixel format");

    UINT32 w = 0;
    UINT32 h = 0;
    hr = MFGetAttributeSize(current_type.Get(), MF_MT_FRAME_SIZE, &w, &h);
    if (FAILED(hr) || w == 0 || h == 0)
        return Error::from_string_literal("Camera reported invalid frame dimensions");

    UINT32 fps_num = DEFAULT_FRAME_RATE;
    UINT32 fps_den = 1;
    (void)MFGetAttributeRatio(current_type.Get(), MF_MT_FRAME_RATE, &fps_num, &fps_den);
    u32 fps = (fps_num > 0 && fps_den > 0) ? max(1u, fps_num / fps_den) : DEFAULT_FRAME_RATE;

    LONG raw_stride = 0;
    if (*format != PixelFormat::MJPEG) {
        UINT32 stride_attr = 0;
        if (SUCCEEDED(current_type->GetUINT32(MF_MT_DEFAULT_STRIDE, &stride_attr))) {
            raw_stride = static_cast<LONG>(stride_attr);
        } else if (FAILED(MFGetStrideForBitmapInfoHeader(current_subtype.Data1, w, &raw_stride)) || raw_stride == 0) {
            raw_stride = static_cast<LONG>(default_stride_for(*format, w));
        }
    }

    return ChosenFormat {
        .pixel_format = *format,
        .width = w,
        .height = h,
        .frame_rate = fps,
        .signed_stride = static_cast<i32>(raw_stride),
    };
}

static ErrorOr<ChosenFormat> configure_source_reader(IMFSourceReader& reader, Camera::StreamRequest const& request, bool enable_video_processing)
{
    (void)reader.SetStreamSelection(static_cast<DWORD>(MF_SOURCE_READER_ALL_STREAMS), FALSE);
    (void)reader.SetStreamSelection(static_cast<DWORD>(MF_SOURCE_READER_FIRST_VIDEO_STREAM), TRUE);

    u32 target_w = request.width != 0 ? request.width : DEFAULT_WIDTH;
    u32 target_h = request.height != 0 ? request.height : DEFAULT_HEIGHT;
    u32 target_fps = request.frame_rate != 0 ? request.frame_rate : DEFAULT_FRAME_RATE;

    // Pick the best native media type closest to the requested dimensions & frame rate.
    ComPtr<IMFMediaType> best_native;
    u64 best_score = NumericLimits<u64>::max();

    for (DWORD idx = 0;; ++idx) {
        ComPtr<IMFMediaType> media_type;
        HRESULT hr = reader.GetNativeMediaType(static_cast<DWORD>(MF_SOURCE_READER_FIRST_VIDEO_STREAM), idx, &media_type);
        if (hr == MF_E_NO_MORE_TYPES)
            break;
        if (FAILED(hr) || !media_type)
            continue;

        UINT32 w = 0;
        UINT32 h = 0;
        if (FAILED(MFGetAttributeSize(media_type.Get(), MF_MT_FRAME_SIZE, &w, &h)) || w == 0 || h == 0)
            continue;
        if (w > Camera::MAXIMUM_PICTURE_DIMENSION || h > Camera::MAXIMUM_PICTURE_DIMENSION)
            continue;

        UINT32 fps_num = 30;
        UINT32 fps_den = 1;
        (void)MFGetAttributeRatio(media_type.Get(), MF_MT_FRAME_RATE, &fps_num, &fps_den);
        u32 fps = fps_den > 0 ? max(1u, fps_num / fps_den) : 30;

        GUID subtype {};
        (void)media_type->GetGUID(MF_MT_SUBTYPE, &subtype);
        bool direct_uncompressed = pixel_format_for_subtype(subtype, false).has_value();
        bool mjpeg = IsEqualGUID(subtype, MFVideoFormat_MJPG);

        i64 dw = static_cast<i64>(w) - static_cast<i64>(target_w);
        i64 dh = static_cast<i64>(h) - static_cast<i64>(target_h);
        i64 df = static_cast<i64>(fps) - static_cast<i64>(target_fps);
        u64 format_penalty = direct_uncompressed ? 0 : (mjpeg ? 5000 : 20000);
        u64 score = static_cast<u64>(dw * dw + dh * dh) + static_cast<u64>(df * df) * 50 + format_penalty;
        if (score < best_score) {
            best_score = score;
            best_native = move(media_type);
        }
    }

    if (best_native) {
        GUID subtype {};
        (void)best_native->GetGUID(MF_MT_SUBTYPE, &subtype);
        if (pixel_format_for_subtype(subtype, true).has_value()) {
            // Select the native media type directly (including NV12, YUY2, I420, RGB32, and MJPG).
            (void)reader.SetCurrentMediaType(static_cast<DWORD>(MF_SOURCE_READER_FIRST_VIDEO_STREAM), nullptr, best_native.Get());
        } else if (enable_video_processing) {
            // Ask Media Foundation's video processor to convert compressed/exotic subtypes into NV12/YUY2/RGB32.
            UINT32 w = 0;
            UINT32 h = 0;
            (void)MFGetAttributeSize(best_native.Get(), MF_MT_FRAME_SIZE, &w, &h);
            GUID const preferred_subtypes[] = { MFVideoFormat_NV12, MFVideoFormat_YUY2, MFVideoFormat_RGB32 };
            for (auto const& wanted : preferred_subtypes) {
                ComPtr<IMFMediaType> output_type;
                if (FAILED(MFCreateMediaType(&output_type)) || !output_type)
                    continue;
                (void)output_type->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video);
                (void)output_type->SetGUID(MF_MT_SUBTYPE, wanted);
                if (w > 0 && h > 0)
                    (void)MFSetAttributeSize(output_type.Get(), MF_MT_FRAME_SIZE, w, h);
                if (SUCCEEDED(reader.SetCurrentMediaType(static_cast<DWORD>(MF_SOURCE_READER_FIRST_VIDEO_STREAM), nullptr, output_type.Get())))
                    break;
            }
        }
    }

    // Verify the active output type is one of our supported pixel formats; if not, ask for NV12/YUY2/RGB32.
    if (auto current = read_current_format(reader, true); !current.is_error())
        return current;

    GUID const fallback_subtypes[] = { MFVideoFormat_NV12, MFVideoFormat_YUY2, MFVideoFormat_RGB32 };
    for (auto const& wanted : fallback_subtypes) {
        ComPtr<IMFMediaType> output_type;
        if (FAILED(MFCreateMediaType(&output_type)) || !output_type)
            continue;
        (void)output_type->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video);
        (void)output_type->SetGUID(MF_MT_SUBTYPE, wanted);
        if (SUCCEEDED(reader.SetCurrentMediaType(static_cast<DWORD>(MF_SOURCE_READER_FIRST_VIDEO_STREAM), nullptr, output_type.Get()))) {
            if (auto current = read_current_format(reader, true); !current.is_error())
                return current;
        }
    }
    return Error::from_string_literal("Camera does not support NV12, YUY2, I420, RGB32, or MJPEG output");
}

// Serializes camera open and close operations on a single MTA worker thread so:
// 1. Destroying a stream never blocks CameraServer's main IPC event loop (no deadlock on refresh/reopen).
// 2. Reopening the same camera right after closing always waits for the previous reader/source to finish releasing.
class CameraLifecycleWorker {
public:
    static CameraLifecycleWorker& the()
    {
        static NeverDestroyed<CameraLifecycleWorker> instance;
        return *instance;
    }

    CameraLifecycleWorker()
    {
        auto thread = Threading::Thread::try_create("CameraMFWorker"sv, [this]() {
            (void)ensure_com_initialized();
            run();
            return 0;
        });
        if (!thread.is_error()) {
            m_thread = thread.release_value();
            m_thread->start();
            m_thread->detach();
        }
    }

    void post(Function<void()> task)
    {
        MutexLocker locker(m_mutex);
        m_tasks.append(move(task));
        m_condition.signal();
    }

private:
    void run()
    {
        for (;;) {
            Function<void()> task;
            {
                MutexLocker locker(m_mutex);
                while (m_tasks.is_empty())
                    m_condition.wait();
                task = m_tasks.take_first();
            }
            if (task)
                task();
        }
    }

    Mutex m_mutex;
    ConditionVariable m_condition { m_mutex };
    Vector<Function<void()>> m_tasks;
    RefPtr<Threading::Thread> m_thread;
};

class AsyncCameraSession final : public IMFSourceReaderCallback {
public:
    AsyncCameraSession(ByteString device_id, Camera::StreamRequest request, NonnullRefPtr<CameraStreamListener> listener)
        : m_device_id(move(device_id))
        , m_request(request)
        , m_listener(move(listener))
    {
        m_flush_event = CreateEventW(nullptr, TRUE, FALSE, nullptr);
    }

    ~AsyncCameraSession()
    {
        if (m_flush_event)
            CloseHandle(m_flush_event);
    }

    // IUnknown
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void** ppv) override
    {
        if (!ppv)
            return E_POINTER;
        if (riid == __uuidof(IUnknown)
            || riid == __uuidof(IMFSourceReaderCallback)
            || IsEqualGUID(riid, k_iid_agile_object)) {
            *ppv = static_cast<IMFSourceReaderCallback*>(this);
            AddRef();
            return S_OK;
        }
        *ppv = nullptr;
        return E_NOINTERFACE;
    }

    ULONG STDMETHODCALLTYPE AddRef() override
    {
        return m_ref_count.fetch_add(1, MemoryOrder::memory_order_relaxed) + 1;
    }

    ULONG STDMETHODCALLTYPE Release() override
    {
        ULONG remaining = m_ref_count.fetch_sub(1, MemoryOrder::memory_order_acq_rel) - 1;
        if (remaining == 0)
            delete this;
        return remaining;
    }

    void open_on_worker()
    {
        if (m_stop_requested.load(MemoryOrder::memory_order_acquire))
            return;

        if (auto com_err = ensure_com_initialized(); com_err.is_error()) {
            warnln("CameraServer (MF): CoInitializeEx failed on open: {}", com_err.error());
            m_listener->ended(Camera::CaptureFailure::DeviceUnavailable);
            return;
        }

        auto source_or_error = activate_camera_source(m_device_id);
        if (source_or_error.is_error()) {
            warnln("CameraServer (MF): activate_camera_source failed: {}", source_or_error.error());
            m_listener->ended(Camera::CaptureFailure::DeviceUnavailable);
            return;
        }
        auto media_source = source_or_error.release_value();

        if (m_stop_requested.load(MemoryOrder::memory_order_acquire)) {
            (void)media_source->Shutdown();
            return;
        }

        ComPtr<IMFSourceReader> reader;
        ChosenFormat format {};
        auto create_async_reader = [&](bool enable_video_processing) -> ErrorOr<void> {
            reader.Reset();
            ComPtr<IMFAttributes> reader_attrs;
            HRESULT hr = MFCreateAttributes(&reader_attrs, enable_video_processing ? 2 : 1);
            if (FAILED(hr) || !reader_attrs)
                return Error::from_windows_error(hr);
            hr = reader_attrs->SetUnknown(MF_SOURCE_READER_ASYNC_CALLBACK, static_cast<IMFSourceReaderCallback*>(this));
            if (FAILED(hr))
                return Error::from_windows_error(hr);
            if (enable_video_processing)
                (void)reader_attrs->SetUINT32(MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, TRUE);

            hr = MFCreateSourceReaderFromMediaSource(media_source.Get(), reader_attrs.Get(), &reader);
            if (FAILED(hr) || !reader)
                return Error::from_windows_error(hr);

            format = TRY(configure_source_reader(*reader.Get(), m_request, enable_video_processing));
            return {};
        };

        // Prefer native/direct formats without forcing Video Processor MFT (avoids Windows FrameServer VP MFT stalls),
        // then retry WITH Video Processor MFT if the camera only exposes exotic formats that need conversion.
        auto open_result = create_async_reader(false);
        if (open_result.is_error()) {
            warnln("CameraServer (MF): direct reader setup failed ({}), retrying with video processing", open_result.error());
            open_result = create_async_reader(true);
        }
        if (open_result.is_error()) {
            warnln("CameraServer (MF): failed to configure source reader: {}", open_result.error());
            (void)media_source->Shutdown();
            m_listener->ended(Camera::CaptureFailure::DeviceUnavailable);
            return;
        }

        {
            MutexLocker locker(m_mutex);
            if (m_stop_requested.load(MemoryOrder::memory_order_acquire)) {
                locker.unlock();
                reader.Reset();
                (void)media_source->Shutdown();
                return;
            }
            m_media_source = move(media_source);
            m_reader = move(reader);
            m_format = format;
        }

        warnln("CameraServer (MF): opened camera {} ({}x{} @ {}fps, format={}, stride={})",
            m_device_id, format.width, format.height, format.frame_rate,
            pixel_format_name(format.pixel_format), format.signed_stride);

        request_next_sample();
    }

    void request_stop()
    {
        m_stop_requested.store(true, MemoryOrder::memory_order_release);
    }

    void close_on_worker()
    {
        m_stop_requested.store(true, MemoryOrder::memory_order_release);

        ComPtr<IMFSourceReader> reader;
        ComPtr<IMFMediaSource> media_source;
        {
            MutexLocker locker(m_mutex);
            reader = m_reader;
        }

        if (reader) {
            if (m_flush_event)
                ResetEvent(m_flush_event);
            HRESULT flush_hr = reader->Flush(static_cast<DWORD>(MF_SOURCE_READER_FIRST_VIDEO_STREAM));
            if (SUCCEEDED(flush_hr) && m_flush_event)
                WaitForSingleObject(m_flush_event, 500);
        }

        {
            MutexLocker locker(m_mutex);
            reader = move(m_reader);
            media_source = move(m_media_source);
        }

        // Release reader first, then shut down the underlying media source so FrameServer releases the webcam LED cleanly.
        reader.Reset();
        if (media_source) {
            (void)media_source->Shutdown();
            media_source.Reset();
        }
        warnln("CameraServer (MF): closed camera {}", m_device_id);
    }

    // IMFSourceReaderCallback
    HRESULT STDMETHODCALLTYPE OnReadSample(
        HRESULT hr_status,
        DWORD,
        DWORD stream_flags,
        LONGLONG,
        IMFSample* sample) override
    {
        if (m_stop_requested.load(MemoryOrder::memory_order_acquire))
            return S_OK;

        if (FAILED(hr_status)) {
            warnln("CameraServer (MF): OnReadSample failed: {}", Error::from_windows_error(hr_status));
            m_listener->ended(hr_status == E_ACCESSDENIED ? Camera::CaptureFailure::Refused : Camera::CaptureFailure::DeviceUnavailable);
            return S_OK;
        }

        if (stream_flags & MF_SOURCE_READERF_ENDOFSTREAM) {
            warnln("CameraServer (MF): end of stream");
            m_listener->ended(Camera::CaptureFailure::DeviceUnavailable);
            return S_OK;
        }

        if (stream_flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED) {
            ComPtr<IMFSourceReader> reader;
            {
                MutexLocker locker(m_mutex);
                reader = m_reader;
            }
            if (reader) {
                if (auto updated = read_current_format(*reader.Get(), true); !updated.is_error()) {
                    MutexLocker locker(m_mutex);
                    m_format = updated.value();
                    warnln("CameraServer (MF): media type changed to {}x{} @ {}fps (format={}, stride={})",
                        m_format.width, m_format.height, m_format.frame_rate,
                        pixel_format_name(m_format.pixel_format), m_format.signed_stride);
                }
            }
        }

        if (sample) {
            ChosenFormat format {};
            bool should_announce_format = false;
            {
                MutexLocker locker(m_mutex);
                format = m_format;
                if (!m_format_announced) {
                    m_format_announced = true;
                    should_announce_format = true;
                }
            }
            if (should_announce_format)
                m_listener->format_decided(format.width, format.height, format.frame_rate);

            process_sample(format, *sample);
        }

        if (!m_stop_requested.load(MemoryOrder::memory_order_acquire))
            request_next_sample();
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE OnFlush(DWORD) override
    {
        if (m_flush_event)
            SetEvent(m_flush_event);
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE OnEvent(DWORD, IMFMediaEvent*) override
    {
        return S_OK;
    }

private:
    void request_next_sample()
    {
        ComPtr<IMFSourceReader> reader;
        {
            MutexLocker locker(m_mutex);
            if (m_stop_requested.load(MemoryOrder::memory_order_acquire))
                return;
            reader = m_reader;
        }
        if (!reader)
            return;

        HRESULT hr = reader->ReadSample(
            static_cast<DWORD>(MF_SOURCE_READER_FIRST_VIDEO_STREAM),
            0,
            nullptr,
            nullptr,
            nullptr,
            nullptr);
        if (FAILED(hr) && !m_stop_requested.load(MemoryOrder::memory_order_acquire)) {
            warnln("CameraServer (MF): async ReadSample request failed: {}", Error::from_windows_error(hr));
            m_listener->ended(hr == E_ACCESSDENIED ? Camera::CaptureFailure::Refused : Camera::CaptureFailure::DeviceUnavailable);
        }
    }

    void process_sample(ChosenFormat const& format, IMFSample& sample)
    {
        ComPtr<IMFMediaBuffer> buffer;
        if (FAILED(sample.ConvertToContiguousBuffer(&buffer)) || !buffer)
            return;

        auto captured_at = MonotonicTime::now();

        if (format.pixel_format == PixelFormat::MJPEG) {
            BYTE* raw_data = nullptr;
            DWORD max_len = 0;
            DWORD current_len = 0;
            if (SUCCEEDED(buffer->Lock(&raw_data, &max_len, &current_len)) && raw_data && current_len > 0) {
                ScopeGuard unlock { [&] { (void)buffer->Unlock(); } };
                deliver_frame_and_log(RawFrame {
                    .format = PixelFormat::MJPEG,
                    .width = format.width,
                    .height = format.height,
                    .data = ReadonlyBytes { raw_data, static_cast<size_t>(current_len) },
                    .bytes_per_row = 0,
                    .captured_at = captured_at,
                });
            }
            return;
        }

        // Prefer IMF2DBuffer::ContiguousCopyTo for 2D video surfaces (NV12/YUY2/RGB32) so Media Foundation strips any
        // hardware row/height padding and produces a tightly-packed contiguous plane layout.
        ComPtr<IMF2DBuffer> buffer_2d;
        if (SUCCEEDED(buffer.As(&buffer_2d)) && buffer_2d) {
            DWORD contig_len = 0;
            if (SUCCEEDED(buffer_2d->GetContiguousLength(&contig_len)) && contig_len > 0) {
                m_scratch_buffer.resize(static_cast<size_t>(contig_len));
                if (SUCCEEDED(buffer_2d->ContiguousCopyTo(m_scratch_buffer.data(), contig_len))) {
                    LONG contiguous_stride = format.signed_stride < 0
                        ? -static_cast<LONG>(default_stride_for(format.pixel_format, format.width))
                        : static_cast<LONG>(default_stride_for(format.pixel_format, format.width));
                    deliver_locked_frame(format, m_scratch_buffer.data(), contiguous_stride, contig_len, false, captured_at);
                    return;
                }
            }

            BYTE* scanline0 = nullptr;
            LONG pitch = 0;
            if (SUCCEEDED(buffer_2d->Lock2D(&scanline0, &pitch)) && scanline0) {
                ScopeGuard unlock_2d { [&] { (void)buffer_2d->Unlock2D(); } };
                DWORD total_len = 0;
                (void)buffer->GetCurrentLength(&total_len);
                deliver_locked_frame(format, scanline0, pitch, total_len, true, captured_at);
            }
            return;
        }

        BYTE* raw_data = nullptr;
        DWORD max_len = 0;
        DWORD current_len = 0;
        if (SUCCEEDED(buffer->Lock(&raw_data, &max_len, &current_len)) && raw_data) {
            ScopeGuard unlock { [&] { (void)buffer->Unlock(); } };
            deliver_locked_frame(format, raw_data, format.signed_stride, current_len, false, captured_at);
        }
    }

    void deliver_locked_frame(
        ChosenFormat const& format,
        BYTE const* data,
        LONG pitch,
        DWORD current_len,
        bool is_2d_buffer,
        MonotonicTime captured_at)
    {
        if (pitch < 0 && format.pixel_format == PixelFormat::BGRA) {
            size_t abs_stride = static_cast<size_t>(-pitch);
            size_t row_bytes = static_cast<size_t>(format.width) * 4;
            if (abs_stride < row_bytes || format.height == 0)
                return;
            if (!is_2d_buffer && current_len < abs_stride * format.height)
                return;
            BYTE const* top_row = is_2d_buffer
                ? data
                : data + static_cast<size_t>(format.height - 1) * abs_stride;
            size_t out_bytes = row_bytes * format.height;
            m_flipped_buffer.resize(out_bytes);
            for (u32 row = 0; row < format.height; ++row) {
                BYTE const* src_row = top_row + static_cast<ptrdiff_t>(row) * pitch;
                __builtin_memcpy(m_flipped_buffer.data() + static_cast<size_t>(row) * row_bytes, src_row, row_bytes);
            }
            deliver_frame_and_log(RawFrame {
                .format = PixelFormat::BGRA,
                .width = format.width,
                .height = format.height,
                .data = m_flipped_buffer.span(),
                .bytes_per_row = row_bytes,
                .captured_at = captured_at,
            });
            return;
        }

        size_t stride = pitch > 0 ? static_cast<size_t>(pitch) : default_stride_for(format.pixel_format, format.width);
        size_t min_bytes = expected_buffer_bytes(format.pixel_format, stride, format.height);
        size_t span_len = current_len >= min_bytes ? static_cast<size_t>(current_len) : min_bytes;
        deliver_frame_and_log(RawFrame {
            .format = format.pixel_format,
            .width = format.width,
            .height = format.height,
            .data = ReadonlyBytes { data, span_len },
            .bytes_per_row = stride,
            .captured_at = captured_at,
        });
    }

    void deliver_frame_and_log(RawFrame const& frame)
    {
        if (!m_logged_first_frame.exchange(true, MemoryOrder::memory_order_acq_rel)) {
            warnln("CameraServer (MF): delivering first frame {}x{} (format={}, stride={}, {} bytes)",
                frame.width, frame.height, pixel_format_name(frame.format), frame.bytes_per_row, frame.data.size());
        }
        m_listener->frame_arrived(frame);
    }

    Atomic<ULONG> m_ref_count { 1 };
    ByteString m_device_id;
    Camera::StreamRequest m_request;
    NonnullRefPtr<CameraStreamListener> m_listener;
    Atomic<bool> m_stop_requested { false };
    Atomic<bool> m_logged_first_frame { false };
    HANDLE m_flush_event { nullptr };
    Mutex m_mutex;
    ComPtr<IMFMediaSource> m_media_source;
    ComPtr<IMFSourceReader> m_reader;
    ChosenFormat m_format {};
    bool m_format_announced { false };
    // Only accessed on the serialized MF callback thread (one outstanding ReadSample at a time).
    Vector<u8> m_scratch_buffer;
    Vector<u8> m_flipped_buffer;
};

class MediaFoundationCameraStream final : public CameraStream {
public:
    static ErrorOr<NonnullOwnPtr<MediaFoundationCameraStream>> create(
        ByteString device_id,
        Camera::StreamRequest request,
        NonnullRefPtr<CameraStreamListener> listener)
    {
        return make<MediaFoundationCameraStream>(move(device_id), request, move(listener));
    }

    MediaFoundationCameraStream(ByteString device_id, Camera::StreamRequest request, NonnullRefPtr<CameraStreamListener> listener)
    {
        m_session.Attach(new AsyncCameraSession(move(device_id), request, move(listener)));
        ComPtr<AsyncCameraSession> session = m_session;
        CameraLifecycleWorker::the().post([session = move(session)]() mutable {
            session->open_on_worker();
        });
    }

    virtual ~MediaFoundationCameraStream() override
    {
        if (m_session) {
            m_session->request_stop();
            ComPtr<AsyncCameraSession> session = move(m_session);
            CameraLifecycleWorker::the().post([session = move(session)]() mutable {
                session->close_on_worker();
            });
        }
    }

private:
    ComPtr<AsyncCameraSession> m_session;
};

struct CameraDeviceWatch {
    Core::EventLoop* event_loop { nullptr };
    Function<void(Vector<Camera::DeviceInfo>)> on_device_list;
    Atomic<bool> refresh_scheduled { false };
    HCMNOTIFICATION notify_video { nullptr };
    HCMNOTIFICATION notify_capture { nullptr };
};

static NeverDestroyed<CameraDeviceWatch> s_camera_watch;

static void schedule_camera_refresh()
{
    if (!s_camera_watch->event_loop)
        return;
    if (s_camera_watch->refresh_scheduled.exchange(true, MemoryOrder::memory_order_acq_rel))
        return;
    Threading::ThreadPool::the().submit([] {
        s_camera_watch->refresh_scheduled.store(false, MemoryOrder::memory_order_release);
        auto devices = enumerate_mf_cameras();
        s_camera_watch->event_loop->deferred_invoke([devices = move(devices)]() mutable {
            if (s_camera_watch->on_device_list)
                s_camera_watch->on_device_list(move(devices));
        });
    });
}

static DWORD CALLBACK on_camera_device_interface_change(HCMNOTIFICATION, PVOID, CM_NOTIFY_ACTION action, PCM_NOTIFY_EVENT_DATA, DWORD)
{
    if (action == CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL || action == CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL)
        schedule_camera_refresh();
    return ERROR_SUCCESS;
}

class MediaFoundationCameraBackend final : public CameraBackend {
public:
    MediaFoundationCameraBackend()
    {
        if (auto com_err = ensure_com_initialized(); com_err.is_error())
            warnln("CameraServer (MF): CoInitializeEx failed: {}", com_err.error());
        HRESULT hr = MFStartup(MF_VERSION, MFSTARTUP_FULL);
        if (SUCCEEDED(hr))
            m_mf_started = true;
        else
            warnln("CameraServer (MF): MFStartup failed: {}", Error::from_windows_error(hr));
    }

    virtual ~MediaFoundationCameraBackend() override
    {
        if (s_camera_watch->notify_video) {
            CM_Unregister_Notification(s_camera_watch->notify_video);
            s_camera_watch->notify_video = nullptr;
        }
        if (s_camera_watch->notify_capture) {
            CM_Unregister_Notification(s_camera_watch->notify_capture);
            s_camera_watch->notify_capture = nullptr;
        }
        if (m_mf_started)
            (void)MFShutdown();
    }

    virtual void watch_devices(Function<void(Vector<Camera::DeviceInfo>)> on_device_list) override
    {
        if (!Core::EventLoop::is_running()) {
            on_device_list(enumerate_mf_cameras());
            return;
        }

        s_camera_watch->event_loop = &Core::EventLoop::current();
        s_camera_watch->on_device_list = move(on_device_list);

        if (!s_camera_watch->notify_video) {
            CM_NOTIFY_FILTER filter {};
            filter.cbSize = sizeof(filter);
            filter.FilterType = CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE;
            filter.u.DeviceInterface.ClassGuid = k_devinterface_video_camera;
            (void)CM_Register_Notification(&filter, nullptr, on_camera_device_interface_change, &s_camera_watch->notify_video);
        }
        if (!s_camera_watch->notify_capture) {
            CM_NOTIFY_FILTER filter {};
            filter.cbSize = sizeof(filter);
            filter.FilterType = CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE;
            filter.u.DeviceInterface.ClassGuid = k_devinterface_capture;
            (void)CM_Register_Notification(&filter, nullptr, on_camera_device_interface_change, &s_camera_watch->notify_capture);
        }

        schedule_camera_refresh();
    }

    virtual ErrorOr<NonnullOwnPtr<CameraStream>> open(ByteString const& device_id, Camera::StreamRequest request, NonnullRefPtr<CameraStreamListener> listener) override
    {
        if (!m_mf_started)
            return Error::from_string_literal("Media Foundation is not initialized");
        return MediaFoundationCameraStream::create(device_id, request, move(listener));
    }

private:
    bool m_mf_started { false };
};

}

NonnullOwnPtr<CameraBackend> create_platform_camera_backend()
{
    return make<MediaFoundationCameraBackend>();
}

}
