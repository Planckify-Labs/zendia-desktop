/*
 * Copyright (c) 2026-present, the Ladybird developers.
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/Atomic.h>
#include <AK/AtomicRefCounted.h>
#include <AK/ByteString.h>
#include <AK/Format.h>
#include <AK/Math.h>
#include <AK/ScopeGuard.h>
#include <AK/Time.h>
#include <AK/Vector.h>
#include <AK/WeakPtr.h>
#include <AK/Weakable.h>
#include <AudioServer/PlatformAudio.h>
#include <LibAudio/ChannelMap.h>
#include <LibAudio/RecordStream.h>
#include <LibAudio/SampleSpecification.h>
#include <LibCore/EventLoop.h>
#include <LibThreading/Thread.h>

#include <AK/Windows.h>
#include <audioclient.h>
#include <avrt.h>
#include <mmdeviceapi.h>
#include <wrl/client.h>

namespace Audio {

using Microsoft::WRL::ComPtr;

namespace {

constexpr GUID k_subtype_pcm = {
    0x00000001, 0x0000, 0x0010, { 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71 }
};

constexpr GUID k_subtype_ieee_float = {
    0x00000003, 0x0000, 0x0010, { 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71 }
};

enum class CaptureSampleEncoding : u8 {
    Float32,
    Pcm8Unsigned,
    Pcm16Signed,
    Pcm24Signed,
    Pcm32Signed,
};

static Vector<wchar_t> utf8_to_wide(StringView utf8)
{
    if (utf8.is_empty())
        return {};
    int needed = MultiByteToWideChar(CP_UTF8, 0, utf8.characters_without_null_termination(), static_cast<int>(utf8.length()), nullptr, 0);
    if (needed <= 0)
        return {};
    Vector<wchar_t> out;
    out.resize(static_cast<size_t>(needed) + 1);
    int written = MultiByteToWideChar(CP_UTF8, 0, utf8.characters_without_null_termination(), static_cast<int>(utf8.length()), out.data(), needed);
    if (written <= 0)
        return {};
    out[static_cast<size_t>(written)] = L'\0';
    return out;
}

static ErrorOr<CaptureSampleEncoding> determine_sample_encoding(WAVEFORMATEX const& format)
{
    bool is_float = false;
    bool is_pcm = false;

    if (format.wFormatTag == WAVE_FORMAT_IEEE_FLOAT) {
        is_float = true;
    } else if (format.wFormatTag == WAVE_FORMAT_PCM) {
        is_pcm = true;
    } else if (format.wFormatTag == WAVE_FORMAT_EXTENSIBLE && format.cbSize >= sizeof(WAVEFORMATEXTENSIBLE) - sizeof(WAVEFORMATEX)) {
        auto const& extensible = *reinterpret_cast<WAVEFORMATEXTENSIBLE const*>(&format);
        if (IsEqualGUID(extensible.SubFormat, k_subtype_ieee_float))
            is_float = true;
        else if (IsEqualGUID(extensible.SubFormat, k_subtype_pcm))
            is_pcm = true;
    }

    if (is_float && format.wBitsPerSample == 32)
        return CaptureSampleEncoding::Float32;
    if (is_pcm) {
        switch (format.wBitsPerSample) {
        case 8:
            return CaptureSampleEncoding::Pcm8Unsigned;
        case 16:
            return CaptureSampleEncoding::Pcm16Signed;
        case 24:
            return CaptureSampleEncoding::Pcm24Signed;
        case 32:
            return CaptureSampleEncoding::Pcm32Signed;
        default:
            break;
        }
    }
    return Error::from_string_literal("Unsupported WASAPI capture sample format");
}

static float read_sample_as_float(u8 const* sample_ptr, CaptureSampleEncoding encoding)
{
    switch (encoding) {
    case CaptureSampleEncoding::Float32: {
        float value = 0.0f;
        __builtin_memcpy(&value, sample_ptr, sizeof(float));
        return value;
    }
    case CaptureSampleEncoding::Pcm8Unsigned:
        return (static_cast<float>(sample_ptr[0]) - 128.0f) / 128.0f;
    case CaptureSampleEncoding::Pcm16Signed: {
        i16 value = 0;
        __builtin_memcpy(&value, sample_ptr, sizeof(i16));
        return static_cast<float>(value) / 32768.0f;
    }
    case CaptureSampleEncoding::Pcm24Signed: {
        i32 value = static_cast<i32>(sample_ptr[0])
            | (static_cast<i32>(sample_ptr[1]) << 8)
            | (static_cast<i32>(static_cast<i8>(sample_ptr[2])) << 16);
        return static_cast<float>(value) / 8388608.0f;
    }
    case CaptureSampleEncoding::Pcm32Signed: {
        i32 value = 0;
        __builtin_memcpy(&value, sample_ptr, sizeof(i32));
        return static_cast<float>(static_cast<double>(value) / 2147483648.0);
    }
    }
    return 0.0f;
}

class RecordStreamWasapi;

struct WasapiCaptureState : public AtomicRefCounted<WasapiCaptureState> {
    WasapiCaptureState(ByteString endpoint_id, RecordStream::RecordCallback callback, Core::EventLoop* owner_loop)
        : endpoint_id(move(endpoint_id))
        , callback(move(callback))
        , owner_loop(owner_loop)
    {
        stop_event = CreateEventW(nullptr, TRUE, FALSE, nullptr);
        capture_event = CreateEventW(nullptr, FALSE, FALSE, nullptr);
    }

    ~WasapiCaptureState()
    {
        if (capture_event)
            CloseHandle(capture_event);
        if (stop_event)
            CloseHandle(stop_event);
    }

    ByteString endpoint_id;
    RecordStream::RecordCallback callback;
    Core::EventLoop* owner_loop { nullptr };
    SampleSpecification output_specification;
    HANDLE stop_event { nullptr };
    HANDLE capture_event { nullptr };
    Atomic<bool> stop_requested { false };
    RefPtr<Threading::Thread> capture_thread;
    WeakPtr<RecordStreamWasapi> weak_stream;
};

class RecordStreamWasapi final : public RecordStream
    , public Weakable<RecordStreamWasapi> {
public:
    using State = WasapiCaptureState;

    explicit RecordStreamWasapi(NonnullRefPtr<State> state)
        : m_state(move(state))
    {
    }

    virtual ~RecordStreamWasapi() override
    {
        m_state->stop_requested.store(true, MemoryOrder::memory_order_release);
        if (m_state->stop_event)
            SetEvent(m_state->stop_event);
        if (m_state->capture_thread)
            (void)m_state->capture_thread->join();
    }

    virtual SampleSpecification const& sample_specification() const override
    {
        return m_state->output_specification;
    }

    static ErrorOr<void> open_and_run_capture(
        NonnullRefPtr<State> state,
        Function<void(ErrorOr<void>)> on_initialized)
    {
        HRESULT hr = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
        bool com_initialized = SUCCEEDED(hr);
        ScopeGuard uninit_com { [&] {
            if (com_initialized)
                CoUninitialize();
        } };
        if (FAILED(hr) && hr != RPC_E_CHANGED_MODE) {
            auto error = Error::from_windows_error(hr);
            on_initialized(Error::copy(error));
            return error;
        }

        if (!state->stop_event || !state->capture_event) {
            auto error = Error::from_string_literal("Failed to create WASAPI capture synchronization events");
            on_initialized(Error::copy(error));
            return error;
        }

        ComPtr<IMMDeviceEnumerator> enumerator;
        hr = CoCreateInstance(__uuidof(MMDeviceEnumerator), nullptr, CLSCTX_ALL, IID_PPV_ARGS(&enumerator));
        if (FAILED(hr) || !enumerator) {
            auto error = Error::from_windows_error(hr);
            on_initialized(Error::copy(error));
            return error;
        }

        ComPtr<IMMDevice> device;
        if (!state->endpoint_id.is_empty()) {
            auto wide_id = utf8_to_wide(state->endpoint_id);
            if (!wide_id.is_empty())
                (void)enumerator->GetDevice(wide_id.data(), &device);
        }
        if (!device) {
            hr = enumerator->GetDefaultAudioEndpoint(eCapture, eConsole, &device);
            if (FAILED(hr) || !device) {
                auto error = Error::from_windows_error(hr);
                on_initialized(Error::copy(error));
                return error;
            }
        }

        ComPtr<IAudioClient> audio_client;
        hr = device->Activate(__uuidof(IAudioClient), CLSCTX_ALL, nullptr, &audio_client);
        if (FAILED(hr) || !audio_client) {
            auto error = Error::from_windows_error(hr);
            on_initialized(Error::copy(error));
            return error;
        }

        WAVEFORMATEX* mix_format = nullptr;
        hr = audio_client->GetMixFormat(&mix_format);
        if (FAILED(hr) || !mix_format) {
            auto error = Error::from_windows_error(hr);
            on_initialized(Error::copy(error));
            return error;
        }
        ScopeGuard free_mix_format { [&] { CoTaskMemFree(mix_format); } };

        auto encoding_or_error = determine_sample_encoding(*mix_format);
        if (encoding_or_error.is_error()) {
            auto error = encoding_or_error.release_error();
            on_initialized(Error::copy(error));
            return error;
        }
        auto encoding = encoding_or_error.value();

        u32 sample_rate = mix_format->nSamplesPerSec;
        u32 device_channels = mix_format->nChannels;
        if (sample_rate == 0 || device_channels == 0) {
            auto error = Error::from_string_literal("WASAPI input device reported invalid audio format");
            on_initialized(Error::copy(error));
            return error;
        }

        u32 output_channels = min(device_channels, 2u);
        auto channel_map = output_channels == 1 ? ChannelMap::mono() : ChannelMap::stereo();
        state->output_specification = SampleSpecification(sample_rate, channel_map);

        // Request a 100 ms shared-mode buffer; WASAPI delivers packets every engine period (~10 ms).
        constexpr REFERENCE_TIME buffer_duration = 100 * 10000;
        hr = audio_client->Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
            buffer_duration,
            0,
            mix_format,
            nullptr);
        if (FAILED(hr)) {
            auto error = Error::from_windows_error(hr);
            on_initialized(Error::copy(error));
            return error;
        }

        hr = audio_client->SetEventHandle(state->capture_event);
        if (FAILED(hr)) {
            auto error = Error::from_windows_error(hr);
            on_initialized(Error::copy(error));
            return error;
        }

        ComPtr<IAudioCaptureClient> capture_client;
        hr = audio_client->GetService(IID_PPV_ARGS(&capture_client));
        if (FAILED(hr) || !capture_client) {
            auto error = Error::from_windows_error(hr);
            on_initialized(Error::copy(error));
            return error;
        }

        hr = audio_client->Start();
        if (FAILED(hr)) {
            auto error = Error::from_windows_error(hr);
            on_initialized(Error::copy(error));
            return error;
        }
        ScopeGuard stop_audio_client { [&] { (void)audio_client->Stop(); } };

        DWORD mmcss_task_index = 0;
        HANDLE mmcss_handle = AvSetMmThreadCharacteristicsW(L"Audio", &mmcss_task_index);
        ScopeGuard revert_mmcss { [&] {
            if (mmcss_handle)
                AvRevertMmThreadCharacteristics(mmcss_handle);
        } };

        size_t bytes_per_sample = mix_format->wBitsPerSample / 8;
        size_t frame_stride = mix_format->nBlockAlign;
        if (frame_stride < device_channels * bytes_per_sample)
            frame_stride = device_channels * bytes_per_sample;

        on_initialized({});

        Vector<float> converted;
        HANDLE wait_handles[2] = { state->stop_event, state->capture_event };
        bool device_lost = false;

        while (!state->stop_requested.load(MemoryOrder::memory_order_acquire)) {
            DWORD wait_result = WaitForMultipleObjects(2, wait_handles, FALSE, 50);
            if (wait_result == WAIT_OBJECT_0)
                break;
            if (wait_result != WAIT_OBJECT_0 + 1 && wait_result != WAIT_TIMEOUT)
                break;

            while (!state->stop_requested.load(MemoryOrder::memory_order_acquire)) {
                UINT32 packet_frames = 0;
                hr = capture_client->GetNextPacketSize(&packet_frames);
                if (hr == AUDCLNT_E_DEVICE_INVALIDATED || hr == AUDCLNT_E_SERVICE_NOT_RUNNING) {
                    device_lost = true;
                    break;
                }
                if (FAILED(hr) || packet_frames == 0)
                    break;

                BYTE* data = nullptr;
                UINT32 num_frames = 0;
                DWORD flags = 0;
                hr = capture_client->GetBuffer(&data, &num_frames, &flags, nullptr, nullptr);
                if (hr == AUDCLNT_E_DEVICE_INVALIDATED || hr == AUDCLNT_E_SERVICE_NOT_RUNNING) {
                    device_lost = true;
                    break;
                }
                if (FAILED(hr))
                    break;

                auto captured_at = MonotonicTime::now() - AK::Duration::from_time_units(num_frames, 1, sample_rate);
                if (num_frames > 0 && state->callback) {
                    size_t total_out_samples = static_cast<size_t>(num_frames) * output_channels;
                    if (flags & AUDCLNT_BUFFERFLAGS_SILENT || data == nullptr) {
                        converted.resize(total_out_samples);
                        __builtin_memset(converted.data(), 0, total_out_samples * sizeof(float));
                        state->callback(ReadonlyBytes { converted.data(), total_out_samples * sizeof(float) }, state->output_specification, captured_at);
                    } else if (encoding == CaptureSampleEncoding::Float32 && device_channels == output_channels && frame_stride == output_channels * sizeof(float)) {
                        state->callback(ReadonlyBytes { data, total_out_samples * sizeof(float) }, state->output_specification, captured_at);
                    } else {
                        converted.resize(total_out_samples);
                        for (UINT32 frame = 0; frame < num_frames; ++frame) {
                            u8 const* frame_ptr = data + static_cast<size_t>(frame) * frame_stride;
                            for (u32 ch = 0; ch < output_channels; ++ch) {
                                converted[static_cast<size_t>(frame) * output_channels + ch] = read_sample_as_float(frame_ptr + ch * bytes_per_sample, encoding);
                            }
                        }
                        state->callback(ReadonlyBytes { converted.data(), total_out_samples * sizeof(float) }, state->output_specification, captured_at);
                    }
                }

                hr = capture_client->ReleaseBuffer(num_frames);
                if (hr == AUDCLNT_E_DEVICE_INVALIDATED || hr == AUDCLNT_E_SERVICE_NOT_RUNNING) {
                    device_lost = true;
                    break;
                }
            }

            if (device_lost)
                break;
        }

        if (device_lost && state->owner_loop && !state->stop_requested.load(MemoryOrder::memory_order_acquire)) {
            state->owner_loop->deferred_invoke([state] {
                if (auto stream = state->weak_stream.strong_ref()) {
                    if (stream->on_capture_lost)
                        stream->on_capture_lost();
                }
            });
        }
        return {};
    }

private:
    NonnullRefPtr<State> m_state;
};

}

NonnullRefPtr<RecordStream::CreatePromise> create_platform_record_stream(SampleSpecification const&, u32, StringView device_id, RecordStream::RecordCallback callback)
{
    auto promise = RecordStream::CreatePromise::construct();

    constexpr auto wasapi_input_prefix = "wasapi:input:"sv;
    ByteString endpoint_id;
    if (device_id.starts_with(wasapi_input_prefix))
        endpoint_id = device_id.substring_view(wasapi_input_prefix.length());

    Core::EventLoop* owner_loop = Core::EventLoop::is_running() ? &Core::EventLoop::current() : nullptr;
    auto state = make_ref_counted<RecordStreamWasapi::State>(move(endpoint_id), move(callback), owner_loop);

    if (!owner_loop) {
        // Synchronous initialization path for tests without a running EventLoop.
        HANDLE init_done = CreateEventW(nullptr, TRUE, FALSE, nullptr);
        if (!init_done) {
            promise->reject(Error::from_windows_error());
            return promise;
        }
        ScopeGuard close_init_done { [&] { CloseHandle(init_done); } };

        Optional<Error> init_error;
        auto thread_or_error = Threading::Thread::try_create("AudioCaptureWASAPI"sv, [state, init_done, &init_error]() mutable {
            (void)RecordStreamWasapi::open_and_run_capture(state, [&](ErrorOr<void> result) {
                if (result.is_error())
                    init_error = result.release_error();
                SetEvent(init_done);
            });
            return 0;
        });
        if (thread_or_error.is_error()) {
            promise->reject(thread_or_error.release_error());
            return promise;
        }
        state->capture_thread = thread_or_error.release_value();
        state->capture_thread->start();
        WaitForSingleObject(init_done, INFINITE);

        if (init_error.has_value()) {
            (void)state->capture_thread->join();
            state->capture_thread = nullptr;
            promise->reject(init_error.release_value());
            return promise;
        }
        auto stream = adopt_ref(*new RecordStreamWasapi(state));
        state->weak_stream = stream->make_weak_ptr<RecordStreamWasapi>();
        promise->resolve(move(stream));
        return promise;
    }

    auto thread_or_error = Threading::Thread::try_create("AudioCaptureWASAPI"sv, [state, owner_loop, promise]() mutable {
        (void)RecordStreamWasapi::open_and_run_capture(state, [state, owner_loop, promise](ErrorOr<void> result) mutable {
            owner_loop->deferred_invoke([state, promise, result = move(result)]() mutable {
                if (result.is_error()) {
                    if (state->capture_thread) {
                        (void)state->capture_thread->join();
                        state->capture_thread = nullptr;
                    }
                    promise->reject(result.release_error());
                    return;
                }
                auto stream = adopt_ref(*new RecordStreamWasapi(state));
                state->weak_stream = stream->make_weak_ptr<RecordStreamWasapi>();
                promise->resolve(move(stream));
            });
        });
        return 0;
    });
    if (thread_or_error.is_error()) {
        promise->reject(thread_or_error.release_error());
        return promise;
    }
    state->capture_thread = thread_or_error.release_value();
    state->capture_thread->start();
    return promise;
}

}
