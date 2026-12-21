/*
 * Copyright (c) 2022, Andrew Kaster <akaster@serenityos.org>
 * Copyright (c) 2022, Linus Groh <linusg@serenityos.org>
 * Copyright (c) 2024, Jamie Mansfield <jmansfield@cadixdev.org>
 * Copyright (c) 2025, Jelle Raaijmakers <jelle@ladybird.org>
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/ByteBuffer.h>
#include <LibCore/System.h>
#include <LibFetch/Loader/LoaderConfig.h>
#include <LibGC/Function.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/Fetch/Fetching/ClientContextSnapshots.h>
#include <LibWeb/HTML/Keyboard.h>
#include <LibWeb/HTML/Scripting/Environments.h>
#include <LibWeb/HTML/WakeLock.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/Loader/ResourceLoader.h>
#include <LibWeb/Page/Page.h>
#include <LibWebCommon/Loader/UserAgent.h>

namespace Web::HTML {

struct ZendiaBlobSlice {
    u8 const* data;
    size_t length;
};

extern "C" {

// Called by Bindings/Rust/src/html/navigator_mixins.rs.
void web_html_environment_default_user_agent_value(EnvironmentSettingsObject*, void* context, void (*on_value)(void*, ReadonlyBytes));
void web_html_default_platform(void* context, void (*on_value)(void*, ReadonlyBytes));
void web_html_preferred_languages(void* context, void (*on_language)(void*, ReadonlyBytes));
bool web_html_global_privacy_control_enabled();
u32 web_html_hardware_concurrency();
u64 web_html_physical_memory_bytes();

// Called by Bindings/Rust/src/html/navigator.rs (Zendia).
void* web_html_window_keyboard(Window*);
void* web_html_window_wake_lock(Window*);
void web_html_zendia_ask_embedder_with_blobs(
    Window* window,
    char const* kind_data,
    size_t kind_len,
    char const* details_data,
    size_t details_len,
    ZendiaBlobSlice const* blobs,
    size_t blob_count,
    void* callback_context,
    void (*callback)(void* context, u8 const* answer_data, size_t answer_len));
}

void web_html_environment_default_user_agent_value(EnvironmentSettingsObject* settings, void* context, void (*on_value)(void*, ReadonlyBytes))
{
    auto user_agent = Fetch::Fetching::environment_default_user_agent_value(current_loader_config()->config, *settings);
    on_value(context, user_agent.bytes());
}

void web_html_default_platform(void* context, void (*on_value)(void*, ReadonlyBytes))
{
    on_value(context, default_platform.bytes());
}

void web_html_preferred_languages(void* context, void (*on_language)(void*, ReadonlyBytes))
{
    auto loader_config = current_loader_config();
    for (auto const& preferred_language : loader_config->config.preferred_languages)
        on_language(context, preferred_language.bytes());
}

bool web_html_global_privacy_control_enabled()
{
    return current_loader_config()->config.enable_global_privacy_control;
}

u32 web_html_hardware_concurrency()
{
    return Core::System::hardware_concurrency();
}

u64 web_html_physical_memory_bytes()
{
    return Core::System::physical_memory_bytes();
}

void* web_html_window_keyboard(Window* window)
{
    return window->keyboard().ptr();
}

void* web_html_window_wake_lock(Window* window)
{
    return window->wake_lock().ptr();
}

void web_html_zendia_ask_embedder_with_blobs(
    Window* window,
    char const* kind_data,
    size_t kind_len,
    char const* details_data,
    size_t details_len,
    ZendiaBlobSlice const* blobs,
    size_t blob_count,
    void* callback_context,
    void (*callback)(void* context, u8 const* answer_data, size_t answer_len))
{
    auto& document = window->associated_document();
    if (!document.id_if_assigned().has_value()) {
        if (callback) {
            static constexpr auto empty = "{}"sv;
            callback(callback_context, reinterpret_cast<u8 const*>(empty.characters_without_null_termination()), empty.length());
        }
        return;
    }
    auto kind = MUST(String::from_utf8(StringView { kind_data, kind_len }));
    auto details = MUST(String::from_utf8(StringView { details_data, details_len }));
    Vector<ByteBuffer> copied_blobs;
    copied_blobs.ensure_capacity(blob_count);
    for (size_t i = 0; i < blob_count; ++i)
        copied_blobs.unchecked_append(MUST(ByteBuffer::copy(ReadonlyBytes { blobs[i].data, blobs[i].length })));
    struct EmbedderAnswerCallback {
        void* context { nullptr };
        void (*callback)(void*, u8 const*, size_t) { nullptr };
        EmbedderAnswerCallback(void* context, void (*callback)(void*, u8 const*, size_t))
            : context(context)
            , callback(callback)
        {
        }
        EmbedderAnswerCallback(EmbedderAnswerCallback&& other)
            : context(exchange(other.context, nullptr))
            , callback(exchange(other.callback, nullptr))
        {
        }
        EmbedderAnswerCallback(EmbedderAnswerCallback const&) = delete;
        ~EmbedderAnswerCallback()
        {
            // Release Rust-owned context without touching the JS heap if the page closed before answering.
            if (callback) {
                auto fn = exchange(callback, nullptr);
                auto* ctx = exchange(context, nullptr);
                fn(ctx, nullptr, 0);
            }
        }
        void visit_edges(GC::Cell::Visitor&) const { }
        void invoke(String const& answer_json)
        {
            if (callback) {
                auto fn = exchange(callback, nullptr);
                auto* ctx = exchange(context, nullptr);
                fn(ctx, answer_json.bytes().data(), answer_json.bytes().size());
            }
        }
    };
    window->page().zendia_ask_embedder(
        document.id(),
        move(kind),
        move(details),
        move(copied_blobs),
        GC::create_function(window->heap(), GC::captures(EmbedderAnswerCallback { callback_context, callback }), [](EmbedderAnswerCallback& owner, String const& answer_json) {
            owner.invoke(answer_json);
        }));
}

}
