/*
 * Copyright (c) 2026-present, the Ladybird developers.
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/Atomic.h>
#include <AK/ByteString.h>
#include <AK/Format.h>
#include <AK/Mutex.h>
#include <AK/NeverDestroyed.h>
#include <AK/ScopeGuard.h>
#include <AK/Vector.h>
#include <AudioServer/PlatformAudio.h>
#include <LibAudio/AudioDevices.h>
#include <LibCore/EventLoop.h>
#include <LibThreading/ThreadPool.h>

#include <AK/Windows.h>
#include <audioclient.h>
#include <mmdeviceapi.h>
#include <propsys.h>
#include <wrl/client.h>

namespace Audio {

using Microsoft::WRL::ComPtr;

namespace {

// Explicit PROPERTYKEY definitions avoid requiring INITGUID / external propkey symbols across linkers.
constexpr PROPERTYKEY k_pkey_device_friendly_name = {
    { 0xa45c254e, 0xdf1c, 0x4efd, { 0x80, 0x20, 0x67, 0xd1, 0x46, 0xa8, 0x50, 0xe0 } },
    14
};

constexpr PROPERTYKEY k_pkey_device_container_id = {
    { 0x8c7ed206, 0x3f8a, 0x4827, { 0xb3, 0xab, 0xae, 0x9e, 0x1f, 0xae, 0xfc, 0x6c } },
    2
};

constexpr PROPERTYKEY k_pkey_audio_engine_device_format = {
    { 0xf19f064d, 0x082c, 0x4e27, { 0xbc, 0x73, 0x68, 0x82, 0xa1, 0xbb, 0x8e, 0x4c } },
    0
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

static ByteString guid_to_string(GUID const& guid)
{
    return ByteString::formatted(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        guid.Data1, guid.Data2, guid.Data3,
        guid.Data4[0], guid.Data4[1],
        guid.Data4[2], guid.Data4[3], guid.Data4[4], guid.Data4[5], guid.Data4[6], guid.Data4[7]);
}

static ByteString default_endpoint_id(IMMDeviceEnumerator& enumerator, EDataFlow flow)
{
    ComPtr<IMMDevice> device;
    if (FAILED(enumerator.GetDefaultAudioEndpoint(flow, eConsole, &device)) || !device)
        return {};
    LPWSTR raw_id = nullptr;
    if (FAILED(device->GetId(&raw_id)) || !raw_id)
        return {};
    ScopeGuard free_id { [&] { CoTaskMemFree(raw_id); } };
    return wide_to_utf8(raw_id);
}

static void read_device_format(IMMDevice& device, IPropertyStore* properties, u32& sample_rate_hz, u32& channel_count)
{
    if (properties) {
        PROPVARIANT value;
        PropVariantInit(&value);
        ScopeGuard clear_prop { [&] { PropVariantClear(&value); } };
        if (SUCCEEDED(properties->GetValue(k_pkey_audio_engine_device_format, &value))
            && value.vt == VT_BLOB
            && value.blob.pBlobData != nullptr
            && value.blob.cbSize >= sizeof(WAVEFORMATEX)) {
            auto const* format = reinterpret_cast<WAVEFORMATEX const*>(value.blob.pBlobData);
            sample_rate_hz = format->nSamplesPerSec;
            channel_count = format->nChannels;
            if (sample_rate_hz > 0 && channel_count > 0)
                return;
        }
    }

    ComPtr<IAudioClient> audio_client;
    if (SUCCEEDED(device.Activate(__uuidof(IAudioClient), CLSCTX_ALL, nullptr, &audio_client)) && audio_client) {
        WAVEFORMATEX* mix_format = nullptr;
        if (SUCCEEDED(audio_client->GetMixFormat(&mix_format)) && mix_format) {
            ScopeGuard free_mix { [&] { CoTaskMemFree(mix_format); } };
            sample_rate_hz = mix_format->nSamplesPerSec;
            channel_count = mix_format->nChannels;
        }
    }
}

static void enumerate_flow(IMMDeviceEnumerator& enumerator, EDataFlow flow, StringView id_prefix, Vector<AudioDeviceInfo>& out)
{
    auto default_id = default_endpoint_id(enumerator, flow);

    ComPtr<IMMDeviceCollection> collection;
    if (FAILED(enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE, &collection)) || !collection)
        return;

    UINT count = 0;
    if (FAILED(collection->GetCount(&count)))
        return;

    for (UINT i = 0; i < count; ++i) {
        ComPtr<IMMDevice> device;
        if (FAILED(collection->Item(i, &device)) || !device)
            continue;

        LPWSTR raw_id = nullptr;
        if (FAILED(device->GetId(&raw_id)) || !raw_id)
            continue;
        ScopeGuard free_id { [&] { CoTaskMemFree(raw_id); } };
        auto endpoint_id = wide_to_utf8(raw_id);
        if (endpoint_id.is_empty())
            continue;

        ByteString label;
        ByteString group_id;
        ComPtr<IPropertyStore> properties;
        if (SUCCEEDED(device->OpenPropertyStore(STGM_READ, &properties)) && properties) {
            {
                PROPVARIANT prop;
                PropVariantInit(&prop);
                ScopeGuard clear_prop { [&] { PropVariantClear(&prop); } };
                if (SUCCEEDED(properties->GetValue(k_pkey_device_friendly_name, &prop)) && prop.vt == VT_LPWSTR && prop.pwszVal)
                    label = wide_to_utf8(prop.pwszVal);
            }
            {
                PROPVARIANT prop;
                PropVariantInit(&prop);
                ScopeGuard clear_prop { [&] { PropVariantClear(&prop); } };
                if (SUCCEEDED(properties->GetValue(k_pkey_device_container_id, &prop))) {
                    if (prop.vt == VT_LPWSTR && prop.pwszVal)
                        group_id = wide_to_utf8(prop.pwszVal);
                    else if (prop.vt == VT_CLSID && prop.puuid)
                        group_id = guid_to_string(*prop.puuid);
                }
            }
        }
        if (label.is_empty())
            label = endpoint_id;

        u32 sample_rate_hz = 0;
        u32 channel_count = 0;
        read_device_format(*device.Get(), properties.Get(), sample_rate_hz, channel_count);

        out.append({
            .dom_device_id = ByteString::formatted("{}{}", id_prefix, endpoint_id),
            .label = move(label),
            .group_id = move(group_id),
            .sample_rate_hz = sample_rate_hz,
            .channel_count = channel_count,
            .is_default = endpoint_id == default_id,
        });
    }
}

static ErrorOr<AudioDeviceEnumeration> enumerate_wasapi_audio_devices()
{
    TRY(ensure_com_initialized());

    ComPtr<IMMDeviceEnumerator> enumerator;
    HRESULT hr = CoCreateInstance(__uuidof(MMDeviceEnumerator), nullptr, CLSCTX_ALL, IID_PPV_ARGS(&enumerator));
    if (FAILED(hr) || !enumerator)
        return Error::from_windows_error(hr);

    AudioDeviceEnumeration enumeration;
    enumerate_flow(*enumerator.Get(), eCapture, "wasapi:input:"sv, enumeration.inputs);
    enumerate_flow(*enumerator.Get(), eRender, "wasapi:output:"sv, enumeration.outputs);
    return enumeration;
}

class WasapiNotificationClient final : public IMMNotificationClient {
public:
    explicit WasapiNotificationClient(Function<void()> on_change)
        : m_on_change(move(on_change))
    {
    }

    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void** ppv_object) override
    {
        if (!ppv_object)
            return E_POINTER;
        if (riid == __uuidof(IUnknown) || riid == __uuidof(IMMNotificationClient)) {
            *ppv_object = static_cast<IMMNotificationClient*>(this);
            AddRef();
            return S_OK;
        }
        *ppv_object = nullptr;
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

    HRESULT STDMETHODCALLTYPE OnDeviceStateChanged(LPCWSTR, DWORD) override
    {
        m_on_change();
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE OnDeviceAdded(LPCWSTR) override
    {
        m_on_change();
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE OnDeviceRemoved(LPCWSTR) override
    {
        m_on_change();
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE OnDefaultDeviceChanged(EDataFlow, ERole role, LPCWSTR) override
    {
        if (role == eConsole || role == eCommunications)
            m_on_change();
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE OnPropertyValueChanged(LPCWSTR, PROPERTYKEY const key) override
    {
        if (IsEqualPropertyKey(key, k_pkey_device_friendly_name) || IsEqualPropertyKey(key, k_pkey_audio_engine_device_format))
            m_on_change();
        return S_OK;
    }

private:
    Atomic<ULONG> m_ref_count { 1 };
    Function<void()> m_on_change;
};

struct AudioDeviceWatch {
    Core::EventLoop* event_loop { nullptr };
    AudioDeviceListCallback on_device_list;
    Atomic<bool> refresh_scheduled { false };
    Mutex com_mutex;
    ComPtr<IMMDeviceEnumerator> enumerator;
    ComPtr<WasapiNotificationClient> notification_client;
};

// The watch lasts for the rest of the process.
static NeverDestroyed<AudioDeviceWatch> s_audio_device_watch;

static void report_devices_from_pool()
{
    if (s_audio_device_watch->refresh_scheduled.exchange(true, MemoryOrder::memory_order_acq_rel))
        return;

    Threading::ThreadPool::the().submit([] {
        s_audio_device_watch->refresh_scheduled.store(false, MemoryOrder::memory_order_release);
        auto enumeration = enumerate_wasapi_audio_devices();
        s_audio_device_watch->event_loop->deferred_invoke([enumeration = move(enumeration)]() mutable {
            s_audio_device_watch->on_device_list(move(enumeration));
        });
    });
}

static void subscribe_and_report_devices()
{
    if (auto com_result = ensure_com_initialized(); !com_result.is_error()) {
        MutexLocker locker(s_audio_device_watch->com_mutex);
        ComPtr<IMMDeviceEnumerator> enumerator;
        if (SUCCEEDED(CoCreateInstance(__uuidof(MMDeviceEnumerator), nullptr, CLSCTX_ALL, IID_PPV_ARGS(&enumerator))) && enumerator) {
            ComPtr<WasapiNotificationClient> client;
            client.Attach(new WasapiNotificationClient([] { report_devices_from_pool(); }));
            if (SUCCEEDED(enumerator->RegisterEndpointNotificationCallback(client.Get()))) {
                s_audio_device_watch->enumerator = move(enumerator);
                s_audio_device_watch->notification_client = move(client);
            } else {
                warnln("Unable to watch WASAPI audio devices for changes");
            }
        }
    }
    report_devices_from_pool();
}

}

void watch_platform_audio_devices(AudioDeviceListCallback on_device_list)
{
    if (!Core::EventLoop::is_running()) {
        on_device_list(enumerate_wasapi_audio_devices());
        return;
    }

    VERIFY(s_audio_device_watch->event_loop == nullptr);
    s_audio_device_watch->event_loop = &Core::EventLoop::current();
    s_audio_device_watch->on_device_list = move(on_device_list);

    Threading::ThreadPool::the().submit([] { subscribe_and_report_devices(); });
}

}
