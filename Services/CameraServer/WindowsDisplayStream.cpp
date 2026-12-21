/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/Atomic.h>
#include <AK/ByteString.h>
#include <AK/Format.h>
#include <AK/Math.h>
#include <AK/ScopeGuard.h>
#include <AK/StringUtils.h>
#include <AK/Time.h>
#include <AK/Vector.h>
#include <CameraServer/WindowsDisplayStream.h>
#include <LibThreading/Thread.h>

#include <AK/Windows.h>
#include <d3d11.h>
#include <dxgi1_2.h>
#include <roapi.h>
#include <windows.graphics.capture.h>
#include <windows.graphics.capture.interop.h>
#include <windows.graphics.directx.direct3d11.h>
#include <windows.graphics.directx.direct3d11.interop.h>
#include <winstring.h>
#include <wrl/client.h>

namespace CameraServer {

using Microsoft::WRL::ComPtr;
namespace WGC = ABI::Windows::Graphics::Capture;
namespace WGD = ABI::Windows::Graphics::DirectX;
namespace WGD11 = ABI::Windows::Graphics::DirectX::Direct3D11;

namespace {

struct ResolvedTarget {
    bool is_window { false };
    HWND hwnd { nullptr };
    HMONITOR hmonitor { nullptr };
};

static Optional<u64> parse_hex_or_dec_u64(StringView raw)
{
    if (raw.starts_with("0x"sv) || raw.starts_with("0X"sv)) {
        auto digits = raw.substring_view(2);
        if (digits.is_empty() || digits.length() > 16)
            return {};
        u64 value = 0;
        for (char c : digits) {
            u64 nibble = 0;
            if (c >= '0' && c <= '9')
                nibble = static_cast<u64>(c - '0');
            else if (c >= 'a' && c <= 'f')
                nibble = static_cast<u64>(c - 'a' + 10);
            else if (c >= 'A' && c <= 'F')
                nibble = static_cast<u64>(c - 'A' + 10);
            else
                return {};
            value = (value << 4) | nibble;
        }
        return value;
    }
    return raw.to_number<u64>();
}

struct MonitorIndexLookup {
    u32 target_index { 0 };
    u32 current_index { 0 };
    HMONITOR found { nullptr };
};

static BOOL CALLBACK enum_monitor_by_index(HMONITOR monitor, HDC, LPRECT, LPARAM lparam)
{
    auto* lookup = reinterpret_cast<MonitorIndexLookup*>(lparam);
    if (lookup->current_index == lookup->target_index) {
        lookup->found = monitor;
        return FALSE;
    }
    lookup->current_index++;
    return TRUE;
}

static ErrorOr<ResolvedTarget> resolve_target(ByteString const& target_id)
{
    auto view = target_id.view();
    if (view.starts_with("window:"sv)) {
        auto parsed = parse_hex_or_dec_u64(view.substring_view(7));
        if (!parsed.has_value() || *parsed == 0)
            return Error::from_string_literal("Invalid window handle for screen sharing");
        auto hwnd = reinterpret_cast<HWND>(static_cast<uintptr_t>(*parsed));
        if (!IsWindow(hwnd))
            return Error::from_string_literal("Selected window is no longer open");
        return ResolvedTarget { .is_window = true, .hwnd = hwnd, .hmonitor = nullptr };
    }

    if (view.starts_with("monitor:"sv)) {
        auto parsed = parse_hex_or_dec_u64(view.substring_view(8));
        if (parsed.has_value() && *parsed != 0) {
            auto hmon = reinterpret_cast<HMONITOR>(static_cast<uintptr_t>(*parsed));
            MONITORINFO info {};
            info.cbSize = sizeof(info);
            if (GetMonitorInfoW(hmon, &info))
                return ResolvedTarget { .is_window = false, .hwnd = nullptr, .hmonitor = hmon };
        }
    }

    u32 index = 0;
    if (view.starts_with("monitor-index:"sv)) {
        if (auto parsed = view.substring_view(14).to_number<u32>(); parsed.has_value())
            index = *parsed;
    }

    MonitorIndexLookup lookup { .target_index = index };
    EnumDisplayMonitors(nullptr, nullptr, enum_monitor_by_index, reinterpret_cast<LPARAM>(&lookup));
    if (!lookup.found) {
        POINT origin { 0, 0 };
        lookup.found = MonitorFromPoint(origin, MONITOR_DEFAULTTOPRIMARY);
    }
    if (!lookup.found)
        return Error::from_string_literal("No display monitor available for screen sharing");
    return ResolvedTarget { .is_window = false, .hwnd = nullptr, .hmonitor = lookup.found };
}

static bool get_target_rect(ResolvedTarget const& target, RECT& rect)
{
    if (target.is_window) {
        if (!IsWindow(target.hwnd))
            return false;
        return GetWindowRect(target.hwnd, &rect) != FALSE;
    }
    MONITORINFO info {};
    info.cbSize = sizeof(info);
    if (!GetMonitorInfoW(target.hmonitor, &info))
        return false;
    rect = info.rcMonitor;
    return true;
}

// IAgileObject ({94ea2b94-e9cc-49e0-c0ff-ee64ca8f5b90}): required for free-threaded WinRT event delegates on MTA threads.
constexpr GUID k_iid_agile_object = {
    0x94ea2b94, 0xe9cc, 0x49e0, { 0xc0, 0xff, 0xee, 0x64, 0xca, 0x8f, 0x5b, 0x90 }
};

class FrameArrivedHandler final : public ABI::Windows::Foundation::ITypedEventHandler<WGC::Direct3D11CaptureFramePool*, IInspectable*> {
public:
    explicit FrameArrivedHandler(HANDLE event_handle)
        : m_event(event_handle)
    {
    }

    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void** ppv) override
    {
        if (!ppv)
            return E_POINTER;
        if (riid == __uuidof(IUnknown)
            || IsEqualGUID(riid, k_iid_agile_object)
            || riid == __uuidof(ABI::Windows::Foundation::ITypedEventHandler<WGC::Direct3D11CaptureFramePool*, IInspectable*>)) {
            *ppv = static_cast<ABI::Windows::Foundation::ITypedEventHandler<WGC::Direct3D11CaptureFramePool*, IInspectable*>*>(this);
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

    HRESULT STDMETHODCALLTYPE Invoke(WGC::IDirect3D11CaptureFramePool*, IInspectable*) override
    {
        if (m_event)
            SetEvent(m_event);
        return S_OK;
    }

private:
    Atomic<ULONG> m_ref_count { 1 };
    HANDLE m_event { nullptr };
};

class ItemClosedHandler final : public ABI::Windows::Foundation::ITypedEventHandler<WGC::GraphicsCaptureItem*, IInspectable*> {
public:
    ItemClosedHandler(Atomic<bool>& closed_flag, HANDLE wake_event)
        : m_closed(closed_flag)
        , m_event(wake_event)
    {
    }

    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void** ppv) override
    {
        if (!ppv)
            return E_POINTER;
        if (riid == __uuidof(IUnknown)
            || IsEqualGUID(riid, k_iid_agile_object)
            || riid == __uuidof(ABI::Windows::Foundation::ITypedEventHandler<WGC::GraphicsCaptureItem*, IInspectable*>)) {
            *ppv = static_cast<ABI::Windows::Foundation::ITypedEventHandler<WGC::GraphicsCaptureItem*, IInspectable*>*>(this);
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

    HRESULT STDMETHODCALLTYPE Invoke(WGC::IGraphicsCaptureItem*, IInspectable*) override
    {
        m_closed.store(true, MemoryOrder::memory_order_release);
        if (m_event)
            SetEvent(m_event);
        return S_OK;
    }

private:
    Atomic<ULONG> m_ref_count { 1 };
    Atomic<bool>& m_closed;
    HANDLE m_event { nullptr };
};

class WindowsDisplayStream final : public CameraStream {
public:
    static ErrorOr<NonnullOwnPtr<WindowsDisplayStream>> create(
        ByteString target_id,
        Camera::StreamRequest request,
        NonnullRefPtr<CameraStreamListener> listener)
    {
        auto target = TRY(resolve_target(target_id));
        auto stream = make<WindowsDisplayStream>(target, request, move(listener));
        TRY(stream->start());
        return stream;
    }

    WindowsDisplayStream(ResolvedTarget target, Camera::StreamRequest request, NonnullRefPtr<CameraStreamListener> listener)
        : m_target(target)
        , m_request(request)
        , m_listener(move(listener))
    {
        m_stop_event = CreateEventW(nullptr, TRUE, FALSE, nullptr);
    }

    virtual ~WindowsDisplayStream() override
    {
        m_stop_requested.store(true, MemoryOrder::memory_order_release);
        if (m_stop_event)
            SetEvent(m_stop_event);
        if (m_thread)
            (void)m_thread->join();
        if (m_stop_event)
            CloseHandle(m_stop_event);
    }

private:
    ErrorOr<void> start()
    {
        auto thread = TRY(Threading::Thread::try_create("ScreenCaptureWin"sv, [this]() {
            run_capture();
            return 0;
        }));
        m_thread = move(thread);
        m_thread->start();
        return {};
    }

    void run_capture()
    {
        // Enable Per-Monitor-V2 DPI awareness on this capture thread so GetMonitorInfoW / GetWindowRect / BitBlt
        // operate in physical pixels rather than virtualized 96-DPI coordinates.
        if (HMODULE user32 = GetModuleHandleW(L"user32.dll")) {
            using FnSetThreadDpiAwarenessContext = DPI_AWARENESS_CONTEXT(WINAPI*)(DPI_AWARENESS_CONTEXT);
            if (auto fn = reinterpret_cast<FnSetThreadDpiAwarenessContext>(
                    reinterpret_cast<void*>(GetProcAddress(user32, "SetThreadDpiAwarenessContext")))) {
                (void)fn(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            }
        }

        u32 fps = m_request.frame_rate != 0 ? clamp(m_request.frame_rate, 5u, 60u) : DEFAULT_FRAME_RATE;
        if (try_run_wgc(fps))
            return;
        if (!m_stop_requested.load(MemoryOrder::memory_order_acquire)) {
            warnln("CameraServer (WGC): falling back to GDI screen capture");
            run_gdi_fallback(fps);
        }
    }

    // Primary backend: Windows.Graphics.Capture (hardware-accelerated monitor & window capture).
    bool try_run_wgc(u32 fps)
    {
        HRESULT ro_hr = RoInitialize(RO_INIT_MULTITHREADED);
        bool ro_initialized = SUCCEEDED(ro_hr);
        ScopeGuard uninit_ro { [&] {
            if (ro_initialized)
                RoUninitialize();
        } };
        if (FAILED(ro_hr) && ro_hr != RPC_E_CHANGED_MODE) {
            warnln("CameraServer (WGC): RoInitialize failed: {}", Error::from_windows_error(ro_hr));
            return false;
        }

        // Dynamically resolve CreateDirect3D11DeviceFromDXGIDevice from d3d11.dll.
        using FnCreateDirect3D11DeviceFromDXGIDevice = HRESULT(WINAPI*)(IDXGIDevice*, IInspectable**);
        HMODULE d3d11_mod = LoadLibraryW(L"d3d11.dll");
        if (!d3d11_mod) {
            warnln("CameraServer (WGC): failed to load d3d11.dll");
            return false;
        }
        ScopeGuard free_d3d11 { [&] { FreeLibrary(d3d11_mod); } };
        auto fn_create_winrt_d3d = reinterpret_cast<FnCreateDirect3D11DeviceFromDXGIDevice>(
            reinterpret_cast<void*>(GetProcAddress(d3d11_mod, "CreateDirect3D11DeviceFromDXGIDevice")));
        if (!fn_create_winrt_d3d) {
            warnln("CameraServer (WGC): CreateDirect3D11DeviceFromDXGIDevice unavailable");
            return false;
        }

        // Create D3D11 device (hardware first, then WARP).
        ComPtr<ID3D11Device> d3d_device;
        ComPtr<ID3D11DeviceContext> d3d_context;
        D3D_FEATURE_LEVEL levels[] = { D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0 };
        HRESULT hr = D3D11CreateDevice(
            nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            levels, 2, D3D11_SDK_VERSION, &d3d_device, nullptr, &d3d_context);
        if (FAILED(hr) || !d3d_device) {
            hr = D3D11CreateDevice(
                nullptr, D3D_DRIVER_TYPE_WARP, nullptr, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                levels, 2, D3D11_SDK_VERSION, &d3d_device, nullptr, &d3d_context);
        }
        if (FAILED(hr) || !d3d_device || !d3d_context) {
            warnln("CameraServer (WGC): D3D11CreateDevice failed: {}", Error::from_windows_error(hr));
            return false;
        }

        ComPtr<IDXGIDevice> dxgi_device;
        if (FAILED(d3d_device.As(&dxgi_device)) || !dxgi_device)
            return false;

        ComPtr<IInspectable> winrt_device_insp;
        hr = fn_create_winrt_d3d(dxgi_device.Get(), &winrt_device_insp);
        if (FAILED(hr) || !winrt_device_insp) {
            warnln("CameraServer (WGC): CreateDirect3D11DeviceFromDXGIDevice failed: {}", Error::from_windows_error(hr));
            return false;
        }
        ComPtr<WGD11::IDirect3DDevice> winrt_device;
        if (FAILED(winrt_device_insp.As(&winrt_device)) || !winrt_device)
            return false;

        // Create GraphicsCaptureItem for the selected monitor or window.
        HSTRING item_class = nullptr;
        if (FAILED(WindowsCreateString(RuntimeClass_Windows_Graphics_Capture_GraphicsCaptureItem,
                static_cast<UINT32>(wcslen(RuntimeClass_Windows_Graphics_Capture_GraphicsCaptureItem)), &item_class)))
            return false;
        ScopeGuard free_item_class { [&] { WindowsDeleteString(item_class); } };

        ComPtr<IGraphicsCaptureItemInterop> item_interop;
        hr = RoGetActivationFactory(item_class, IID_PPV_ARGS(&item_interop));
        if (FAILED(hr) || !item_interop) {
            warnln("CameraServer (WGC): RoGetActivationFactory(GraphicsCaptureItem) failed: {}", Error::from_windows_error(hr));
            return false;
        }

        ComPtr<WGC::IGraphicsCaptureItem> capture_item;
        if (m_target.is_window)
            hr = item_interop->CreateForWindow(m_target.hwnd, IID_PPV_ARGS(&capture_item));
        else
            hr = item_interop->CreateForMonitor(m_target.hmonitor, IID_PPV_ARGS(&capture_item));
        if (FAILED(hr) || !capture_item) {
            warnln("CameraServer (WGC): CreateFor{} failed: {}", m_target.is_window ? "Window"sv : "Monitor"sv, Error::from_windows_error(hr));
            return false;
        }

        ABI::Windows::Graphics::SizeInt32 item_size {};
        if (FAILED(capture_item->get_Size(&item_size)) || item_size.Width <= 0 || item_size.Height <= 0) {
            warnln("CameraServer (WGC): invalid item size {}x{}", item_size.Width, item_size.Height);
            return false;
        }

        // Create free-threaded frame pool (works on MTA worker threads without a DispatcherQueue).
        HSTRING pool_class = nullptr;
        if (FAILED(WindowsCreateString(RuntimeClass_Windows_Graphics_Capture_Direct3D11CaptureFramePool,
                static_cast<UINT32>(wcslen(RuntimeClass_Windows_Graphics_Capture_Direct3D11CaptureFramePool)), &pool_class)))
            return false;
        ScopeGuard free_pool_class { [&] { WindowsDeleteString(pool_class); } };

        ComPtr<WGC::IDirect3D11CaptureFramePoolStatics2> pool_statics;
        hr = RoGetActivationFactory(pool_class, IID_PPV_ARGS(&pool_statics));
        if (FAILED(hr) || !pool_statics) {
            warnln("CameraServer (WGC): RoGetActivationFactory(FramePool) failed: {}", Error::from_windows_error(hr));
            return false;
        }

        ComPtr<WGC::IDirect3D11CaptureFramePool> frame_pool;
        hr = pool_statics->CreateFreeThreaded(
            winrt_device.Get(),
            WGD::DirectXPixelFormat_B8G8R8A8UIntNormalized,
            2,
            item_size,
            &frame_pool);
        if (FAILED(hr) || !frame_pool) {
            warnln("CameraServer (WGC): CreateFreeThreaded failed: {}", Error::from_windows_error(hr));
            return false;
        }

        HANDLE frame_event = CreateEventW(nullptr, FALSE, FALSE, nullptr);
        if (!frame_event)
            return false;
        ScopeGuard close_frame_event { [&] { CloseHandle(frame_event); } };

        Atomic<bool> item_closed { false };
        ComPtr<FrameArrivedHandler> arrived_handler;
        arrived_handler.Attach(new FrameArrivedHandler(frame_event));
        ComPtr<ItemClosedHandler> closed_handler;
        closed_handler.Attach(new ItemClosedHandler(item_closed, frame_event));

        EventRegistrationToken arrived_token {};
        EventRegistrationToken closed_token {};
        hr = frame_pool->add_FrameArrived(arrived_handler.Get(), &arrived_token);
        if (FAILED(hr)) {
            warnln("CameraServer (WGC): add_FrameArrived failed: {}", Error::from_windows_error(hr));
            return false;
        }
        (void)capture_item->add_Closed(closed_handler.Get(), &closed_token);

        ComPtr<WGC::IGraphicsCaptureSession> session;
        hr = frame_pool->CreateCaptureSession(capture_item.Get(), &session);
        if (FAILED(hr) || !session) {
            warnln("CameraServer (WGC): CreateCaptureSession failed: {}", Error::from_windows_error(hr));
            return false;
        }

        ScopeGuard cleanup_wgc { [&] {
            (void)frame_pool->remove_FrameArrived(arrived_token);
            (void)capture_item->remove_Closed(closed_token);
            ComPtr<ABI::Windows::Foundation::IClosable> closable;
            if (SUCCEEDED(session.As(&closable)) && closable)
                (void)closable->Close();
            if (SUCCEEDED(frame_pool.As(&closable)) && closable)
                (void)closable->Close();
        } };

        hr = session->StartCapture();
        if (FAILED(hr)) {
            warnln("CameraServer (WGC): StartCapture failed: {}", Error::from_windows_error(hr));
            return false;
        }

        u32 width = min<u32>(static_cast<u32>(item_size.Width), Camera::MAXIMUM_PICTURE_DIMENSION);
        u32 height = min<u32>(static_cast<u32>(item_size.Height), Camera::MAXIMUM_PICTURE_DIMENSION);
        bool format_announced = false;
        auto first_frame_deadline = MonotonicTime::now() + AK::Duration::from_milliseconds(1500);

        ComPtr<ID3D11Texture2D> staging;
        u32 staging_w = 0;
        u32 staging_h = 0;

        auto ensure_staging = [&](u32 w, u32 h) -> bool {
            if (staging && staging_w == w && staging_h == h)
                return true;
            staging.Reset();
            D3D11_TEXTURE2D_DESC desc {};
            desc.Width = w;
            desc.Height = h;
            desc.MipLevels = 1;
            desc.ArraySize = 1;
            desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
            desc.SampleDesc.Count = 1;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
            if (FAILED(d3d_device->CreateTexture2D(&desc, nullptr, &staging)) || !staging)
                return false;
            staging_w = w;
            staging_h = h;
            return true;
        };

        auto min_frame_interval = AK::Duration::from_milliseconds(max(1u, 1000u / fps));
        auto last_sent = MonotonicTime::now() - min_frame_interval;
        HANDLE wait_handles[2] = { m_stop_event, frame_event };

        while (!m_stop_requested.load(MemoryOrder::memory_order_acquire) && !item_closed.load(MemoryOrder::memory_order_acquire)) {
            DWORD wait_result = WaitForMultipleObjects(2, wait_handles, FALSE, 100);
            if (wait_result == WAIT_OBJECT_0)
                break;

            ComPtr<WGC::IDirect3D11CaptureFrame> frame;
            while (SUCCEEDED(frame_pool->TryGetNextFrame(&frame)) && frame) {
                ScopeGuard close_frame { [&] {
                    ComPtr<ABI::Windows::Foundation::IClosable> closable;
                    if (SUCCEEDED(frame.As(&closable)) && closable)
                        (void)closable->Close();
                    frame.Reset();
                } };

                if (m_stop_requested.load(MemoryOrder::memory_order_acquire))
                    return true;

                ABI::Windows::Graphics::SizeInt32 content_size {};
                if (FAILED(frame->get_ContentSize(&content_size)) || content_size.Width <= 0 || content_size.Height <= 0)
                    continue;

                if (content_size.Width != item_size.Width || content_size.Height != item_size.Height) {
                    item_size = content_size;
                    (void)frame_pool->Recreate(
                        winrt_device.Get(),
                        WGD::DirectXPixelFormat_B8G8R8A8UIntNormalized,
                        2,
                        item_size);
                }

                auto now = MonotonicTime::now();
                if (format_announced && now - last_sent < min_frame_interval)
                    continue;

                ComPtr<WGD11::IDirect3DSurface> surface;
                if (FAILED(frame->get_Surface(&surface)) || !surface)
                    continue;

                ComPtr<Windows::Graphics::DirectX::Direct3D11::IDirect3DDxgiInterfaceAccess> dxgi_access;
                if (FAILED(surface.As(&dxgi_access)) || !dxgi_access)
                    continue;

                ComPtr<ID3D11Texture2D> texture;
                if (FAILED(dxgi_access->GetInterface(IID_PPV_ARGS(&texture))) || !texture)
                    continue;

                D3D11_TEXTURE2D_DESC tex_desc {};
                texture->GetDesc(&tex_desc);
                u32 copy_w = min(width, tex_desc.Width);
                u32 copy_h = min(height, tex_desc.Height);
                if (copy_w == 0 || copy_h == 0)
                    continue;

                if (!ensure_staging(width, height))
                    continue;

                D3D11_BOX src_box { 0, 0, 0, copy_w, copy_h, 1 };
                d3d_context->CopySubresourceRegion(staging.Get(), 0, 0, 0, 0, texture.Get(), 0, &src_box);

                D3D11_MAPPED_SUBRESOURCE mapped {};
                if (SUCCEEDED(d3d_context->Map(staging.Get(), 0, D3D11_MAP_READ, 0, &mapped)) && mapped.pData) {
                    ScopeGuard unmap { [&] { d3d_context->Unmap(staging.Get(), 0); } };
                    if (!format_announced) {
                        format_announced = true;
                        warnln("CameraServer (WGC): streaming {}x{} @ {}fps", width, height, fps);
                        m_listener->format_decided(width, height, fps);
                    }
                    size_t bytes = static_cast<size_t>(mapped.RowPitch) * height;
                    m_listener->frame_arrived(RawFrame {
                        .format = PixelFormat::BGRA,
                        .width = width,
                        .height = height,
                        .data = ReadonlyBytes { mapped.pData, bytes },
                        .bytes_per_row = mapped.RowPitch,
                        .captured_at = now,
                    });
                    last_sent = now;
                }
            }

            if (!format_announced && MonotonicTime::now() >= first_frame_deadline) {
                warnln("CameraServer (WGC): no frame arrived within 1500ms; falling back to GDI");
                return false;
            }
        }

        if (!format_announced)
            return false;

        if (!m_stop_requested.load(MemoryOrder::memory_order_acquire))
            m_listener->ended(Camera::CaptureFailure::DeviceUnavailable);
        return true;
    }

    // Fallback backend: GDI BitBlt / PrintWindow (works on any Windows session, including RDP/headless).
    void run_gdi_fallback(u32 fps)
    {
        RECT rect {};
        if (!get_target_rect(m_target, rect)) {
            m_listener->ended(Camera::CaptureFailure::DeviceUnavailable);
            return;
        }
        u32 width = min<u32>(static_cast<u32>(max<LONG>(1, rect.right - rect.left)), Camera::MAXIMUM_PICTURE_DIMENSION);
        u32 height = min<u32>(static_cast<u32>(max<LONG>(1, rect.bottom - rect.top)), Camera::MAXIMUM_PICTURE_DIMENSION);
        warnln("CameraServer (GDI): streaming {}x{} @ {}fps", width, height, fps);

        HDC screen_dc = GetDC(nullptr);
        if (!screen_dc) {
            m_listener->ended(Camera::CaptureFailure::DeviceUnavailable);
            return;
        }
        ScopeGuard release_screen_dc { [&] { ReleaseDC(nullptr, screen_dc); } };

        HDC mem_dc = CreateCompatibleDC(screen_dc);
        if (!mem_dc) {
            m_listener->ended(Camera::CaptureFailure::DeviceUnavailable);
            return;
        }
        ScopeGuard delete_mem_dc { [&] { DeleteDC(mem_dc); } };

        BITMAPINFO bmi {};
        bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
        bmi.bmiHeader.biWidth = static_cast<LONG>(width);
        bmi.bmiHeader.biHeight = -static_cast<LONG>(height); // Top-down BGRA
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;

        void* dib_bits = nullptr;
        HBITMAP dib = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &dib_bits, nullptr, 0);
        if (!dib || !dib_bits) {
            m_listener->ended(Camera::CaptureFailure::DeviceUnavailable);
            return;
        }
        ScopeGuard delete_dib { [&] { DeleteObject(dib); } };
        HGDIOBJ old_obj = SelectObject(mem_dc, dib);
        ScopeGuard restore_obj { [&] { SelectObject(mem_dc, old_obj); } };

        m_listener->format_decided(width, height, fps);

        DWORD interval_ms = max(16u, 1000u / fps);
        size_t stride = static_cast<size_t>(width) * 4;
        size_t total_bytes = stride * height;

        while (!m_stop_requested.load(MemoryOrder::memory_order_acquire)) {
            RECT cur_rect {};
            if (!get_target_rect(m_target, cur_rect)) {
                m_listener->ended(Camera::CaptureFailure::DeviceUnavailable);
                return;
            }

            BOOL ok = FALSE;
            if (m_target.is_window) {
                // PW_RENDERFULLCONTENT (0x00000002) captures DWM-composed windows cleanly.
                ok = PrintWindow(m_target.hwnd, mem_dc, 0x00000002);
                if (!ok)
                    ok = BitBlt(mem_dc, 0, 0, static_cast<int>(width), static_cast<int>(height), screen_dc, cur_rect.left, cur_rect.top, SRCCOPY | CAPTUREBLT);
            } else {
                ok = BitBlt(mem_dc, 0, 0, static_cast<int>(width), static_cast<int>(height), screen_dc, cur_rect.left, cur_rect.top, SRCCOPY | CAPTUREBLT);
            }

            if (ok) {
                // Draw cursor on top of the captured surface.
                CURSORINFO ci {};
                ci.cbSize = sizeof(ci);
                if (GetCursorInfo(&ci) && (ci.flags & CURSOR_SHOWING) && ci.hCursor) {
                    ICONINFO ii {};
                    int hot_x = 0;
                    int hot_y = 0;
                    if (GetIconInfo(ci.hCursor, &ii)) {
                        hot_x = static_cast<int>(ii.xHotspot);
                        hot_y = static_cast<int>(ii.yHotspot);
                        if (ii.hbmMask)
                            DeleteObject(ii.hbmMask);
                        if (ii.hbmColor)
                            DeleteObject(ii.hbmColor);
                    }
                    int cx = ci.ptScreenPos.x - cur_rect.left - hot_x;
                    int cy = ci.ptScreenPos.y - cur_rect.top - hot_y;
                    if (cx >= -64 && cy >= -64 && cx < static_cast<int>(width) && cy < static_cast<int>(height))
                        DrawIconEx(mem_dc, cx, cy, ci.hCursor, 0, 0, 0, nullptr, DI_NORMAL);
                }

                m_listener->frame_arrived(RawFrame {
                    .format = PixelFormat::BGRA,
                    .width = width,
                    .height = height,
                    .data = ReadonlyBytes { dib_bits, total_bytes },
                    .bytes_per_row = stride,
                    .captured_at = MonotonicTime::now(),
                });
            }

            if (WaitForSingleObject(m_stop_event, interval_ms) == WAIT_OBJECT_0)
                break;
        }
    }

    ResolvedTarget m_target;
    Camera::StreamRequest m_request;
    NonnullRefPtr<CameraStreamListener> m_listener;
    HANDLE m_stop_event { nullptr };
    Atomic<bool> m_stop_requested { false };
    RefPtr<Threading::Thread> m_thread;
};

}

ErrorOr<NonnullOwnPtr<CameraStream>> open_windows_display_stream(ByteString const& target_id, Camera::StreamRequest request, NonnullRefPtr<CameraStreamListener> listener)
{
    return WindowsDisplayStream::create(target_id, request, move(listener));
}

}
