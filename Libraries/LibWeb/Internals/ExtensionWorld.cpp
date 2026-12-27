/*
 * Copyright (c) 2026, cgx-webext contributors
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/HashMap.h>
#include <AK/NeverDestroyed.h>
#include <LibGC/Heap.h>
#include <LibGC/Weak.h>
#include <LibJS/Runtime/Object.h>
#include <LibJS/Runtime/Realm.h>
#include <LibWeb/Bindings/HostDefined.h>
#include <LibWeb/Bindings/MainThreadVM.h>
#include <LibWeb/Bindings/WrapperWorld.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/HTML/Scripting/Environments.h>
#include <LibWeb/HTML/Scripting/TemporaryExecutionContext.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/HTML/WindowProxy.h>
#include <LibWeb/Internals/ExtensionWorld.h>

// Defined in LibWeb's Rust bindings, Bindings/Rust/src/html/zendia_worlds.rs.
extern "C" void* web_zendia_realm_of_world(GC::Cell* execution_context);
extern "C" bool web_zendia_evaluate_in_world(GC::Cell* execution_context, u8 const* latin1, char16_t const* utf16, size_t length, u64* result);
extern "C" u64 web_zendia_wrap_in_realm(JS::Realm* realm, Web::Bindings::Wrappable* wrappable);
extern "C" Web::Bindings::Wrappable* web_zendia_wrappable_of(u64 value);
extern "C" void* web_zendia_realm_of_settings_object(Web::HTML::EnvironmentSettingsObject* settings_object);
extern "C" bool web_zendia_evaluate_in_settings_object_realm(Web::HTML::EnvironmentSettingsObject* settings_object, u8 const* latin1, char16_t const* utf16, size_t length, u64* result);
extern "C" void web_zendia_invoke_callback_with_string(Web::WebIDL::CallbackType& callback, u8 const* latin1, char16_t const* utf16, size_t length);
extern "C" bool web_zendia_is_extension_realm(JS::Realm const* realm);
extern "C" JS::Object* web_zendia_global_this_value(JS::Realm const* realm);
extern "C" u64 web_zendia_make_string(u8 const* latin1, char16_t const* utf16, size_t length);
extern "C" bool web_zendia_value_is_function(u64 value);
extern "C" bool web_zendia_call(u64 function, u64 this_value, u64 const* args, size_t arg_count, u64* result);
extern "C" bool web_zendia_delete_property(JS::Object* object, u8 const* latin1, char16_t const* utf16, size_t length);
extern "C" bool web_zendia_promise_inspect(u64 value, u8* state_out, u64* result_out);
extern "C" void web_zendia_promise_perform_then(u64 promise_value, u64 on_fulfilled, u64 on_rejected);
extern "C" void web_zendia_install_firefox_helpers(JS::Realm* world_realm, JS::Object* page_window_proxy);

namespace Web::Internals {

GC_DEFINE_ALLOCATOR(ExtensionWorld);

// The world of each world realm, for the places that have a realm only.
static HashMap<JS::Realm const*, GC::Weak<ExtensionWorld>>& worlds_by_realm()
{
    static NeverDestroyed<HashMap<JS::Realm const*, GC::Weak<ExtensionWorld>>> s_worlds;
    return *s_worlds;
}

static JS::Object& page_window_proxy(HTML::Window& window)
{
    // NB: A facade object is the runtime's cell itself (LibJS/EmbeddingABIConversions.h).
    return reinterpret_cast<JS::Object&>(*window.window()->object());
}

extern "C" WEB_API void* web_zendia_window_proxy_if_window(void* wrappable);
extern "C" WEB_API void* web_zendia_window_proxy_if_window(void* wrappable)
{
    if (!wrappable)
        return nullptr;
    auto* as_window = as_if<HTML::Window>(static_cast<Bindings::Wrappable*>(wrappable));
    if (!as_window)
        return nullptr;
    return &page_window_proxy(*as_window);
}

GC::Ref<ExtensionWorld> ExtensionWorld::create(HTML::Window& window, String extension_id)
{
    VERIFY(window.associated_document().browsing_context());
    auto wrapper_world = GC::Heap::the().allocate<Bindings::WrapperWorld>(Bindings::WrapperWorld::Type::Extension);
    // The realm of a world other than the main one has another wrapper of the document's Window as its global object,
    // a WindowProxy of its own, and the window's settings object (Bindings::realm_execution_context_of_wrapper_world_for_window).
    auto execution_context = Bindings::realm_execution_context_of_wrapper_world_for_window(window, *wrapper_world);
    auto world = GC::Heap::the().allocate<ExtensionWorld>(window, move(extension_id), *wrapper_world, execution_context);
    worlds_by_realm().remove_all_matching([](auto const&, auto const& known_world) { return !known_world; });
    worlds_by_realm().set(&world->realm(), *world);
    return world;
}

ExtensionWorld::ExtensionWorld(HTML::Window& window, String extension_id, Bindings::WrapperWorld& wrapper_world, GC::Ref<GC::Cell> execution_context)
    : m_extension_id(move(extension_id))
    , m_window(window)
    , m_wrapper_world(wrapper_world)
    , m_execution_context(execution_context)
{
}

ExtensionWorld::~ExtensionWorld() = default;

void ExtensionWorld::visit_edges(Cell::Visitor& visitor)
{
    Base::visit_edges(visitor);
    visitor.visit(m_window);
    visitor.visit(m_wrapper_world);
    visitor.visit(m_execution_context);
}

bool ExtensionWorld::is_extension_realm(JS::Realm const& realm)
{
    return web_zendia_is_extension_realm(&realm);
}

// AD-HOC (cgx-webext): For LibWeb's Rust, which has a realm's host-defined data: whether it is that of the realm of a
//                      world of an extension or of the embedder.
extern "C" WEB_API bool web_internals_is_extension_host_defined(Bindings::HostDefined const* host_defined);
extern "C" WEB_API bool web_internals_is_extension_host_defined(Bindings::HostDefined const* host_defined)
{
    return host_defined && host_defined->wrapper_world->type() == Bindings::WrapperWorld::Type::Extension;
}

GC::Ptr<ExtensionWorld> ExtensionWorld::from_realm(JS::Realm const& realm)
{
    if (!is_extension_realm(realm))
        return {};
    auto world = worlds_by_realm().get(&realm);
    if (!world.has_value())
        return {};
    return world->ptr();
}

JS::Realm& ExtensionWorld::realm() const
{
    return *static_cast<JS::Realm*>(web_zendia_realm_of_world(m_execution_context.ptr()));
}

HTML::EnvironmentSettingsObject& ExtensionWorld::settings() const
{
    return m_window->relevant_settings_object();
}

JS::Object& ExtensionWorld::window_proxy_object() const
{
    return *web_zendia_global_this_value(&realm());
}

struct RawUtf16Slice {
    u8 const* latin1 { nullptr };
    char16_t const* utf16 { nullptr };
    size_t length { 0 };
};

static RawUtf16Slice raw_slice_of(Utf16View source)
{
    if (source.has_latin1_storage()) {
        auto span = source.latin1_span();
        return { reinterpret_cast<u8 const*>(span.data()), nullptr, span.size() };
    }
    auto span = source.utf16_span();
    return { nullptr, span.data(), span.size() };
}

JS::ThrowCompletionOr<JS::Value> ExtensionWorld::evaluate(Utf16View source) const
{
    auto slice = raw_slice_of(source);
    u64 result = 0;
    bool ok = false;
    {
        // NB: As for running any script: the microtasks it queues run once it is done, before the result is read.
        HTML::TemporaryExecutionContext execution_context { settings(), HTML::TemporaryExecutionContext::CallbacksEnabled::Yes };
        ok = web_zendia_evaluate_in_world(m_execution_context.ptr(), slice.latin1, slice.utf16, slice.length, &result);
    }
    auto value = bit_cast<JS::Value>(result);
    if (!ok)
        return JS::throw_completion(value);
    return value;
}

JS::Realm& ExtensionWorld::main_realm_of(HTML::EnvironmentSettingsObject& settings)
{
    return *static_cast<JS::Realm*>(web_zendia_realm_of_settings_object(&settings));
}

JS::ThrowCompletionOr<JS::Value> ExtensionWorld::evaluate_in_main_world(HTML::EnvironmentSettingsObject& settings, Utf16View source)
{
    auto slice = raw_slice_of(source);
    u64 result = 0;
    bool ok = false;
    {
        HTML::TemporaryExecutionContext execution_context { settings, HTML::TemporaryExecutionContext::CallbacksEnabled::Yes };
        ok = web_zendia_evaluate_in_settings_object_realm(&settings, slice.latin1, slice.utf16, slice.length, &result);
    }
    auto value = bit_cast<JS::Value>(result);
    if (!ok)
        return JS::throw_completion(value);
    return value;
}

JS::Value ExtensionWorld::wrap_in_realm(JS::Realm& realm, Bindings::Wrappable& wrappable)
{
    return bit_cast<JS::Value>(web_zendia_wrap_in_realm(&realm, &wrappable));
}

void ExtensionWorld::invoke_with_string(WebIDL::CallbackType& callback, Utf16View message)
{
    auto slice = raw_slice_of(message);
    web_zendia_invoke_callback_with_string(callback, slice.latin1, slice.utf16, slice.length);
}

JS::Value ExtensionWorld::make_string(Utf16View string)
{
    auto slice = raw_slice_of(string);
    return bit_cast<JS::Value>(web_zendia_make_string(slice.latin1, slice.utf16, slice.length));
}

bool ExtensionWorld::is_function(JS::Value value)
{
    return web_zendia_value_is_function(value.encoded());
}

JS::ThrowCompletionOr<JS::Value> ExtensionWorld::call(JS::Value function, JS::Value this_value, ReadonlySpan<JS::Value> arguments)
{
    Vector<u64, 4> encoded_args;
    encoded_args.ensure_capacity(arguments.size());
    for (auto const& arg : arguments)
        encoded_args.unchecked_append(arg.encoded());
    u64 result = 0;
    bool ok = web_zendia_call(function.encoded(), this_value.encoded(), encoded_args.data(), encoded_args.size(), &result);
    auto value = bit_cast<JS::Value>(result);
    if (!ok)
        return JS::throw_completion(value);
    return value;
}

void ExtensionWorld::delete_property(JS::Object& object, Utf16View key)
{
    auto slice = raw_slice_of(key);
    (void)web_zendia_delete_property(&object, slice.latin1, slice.utf16, slice.length);
}

Optional<ExtensionWorld::PromiseState> ExtensionWorld::inspect_promise(JS::Value value, JS::Value& result_out)
{
    u8 state = 0;
    u64 raw_result = 0;
    if (!web_zendia_promise_inspect(value.encoded(), &state, &raw_result))
        return {};
    result_out = bit_cast<JS::Value>(raw_result);
    return static_cast<PromiseState>(state);
}

void ExtensionWorld::perform_promise_then(JS::Value promise, JS::Value on_fulfilled, JS::Value on_rejected)
{
    web_zendia_promise_perform_then(promise.encoded(), on_fulfilled.encoded(), on_rejected.encoded());
}

JS::Value ExtensionWorld::wrap(Bindings::Wrappable& wrappable) const
{
    return bit_cast<JS::Value>(web_zendia_wrap_in_realm(&realm(), &wrappable));
}

GC::Ptr<Bindings::Wrappable> ExtensionWorld::wrappable_of(JS::Value value)
{
    return web_zendia_wrappable_of(value.encoded());
}

void ExtensionWorld::detach()
{
    m_detached = true;
    worlds_by_realm().remove(&realm());
}

bool ExtensionWorld::is_detached() const
{
    return m_detached;
}

void ExtensionWorld::install_firefox_helpers()
{
    web_zendia_install_firefox_helpers(&realm(), &page_window_proxy(*m_window));
}

}
