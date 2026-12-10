/*
 * Copyright (c) 2026, cgx-webext contributors
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/HashMap.h>
#include <LibGC/Heap.h>
#include <LibGC/Weak.h>
#include <LibJS/Runtime/AbstractOperations.h>
#include <LibJS/Runtime/Array.h>
#include <LibJS/Runtime/Error.h>
#include <LibJS/Runtime/GlobalEnvironment.h>
#include <LibJS/Runtime/NativeFunction.h>
#include <LibJS/Runtime/PropertyDescriptor.h>
#include <LibJS/Runtime/Realm.h>
#include <LibJS/Runtime/ValueInlines.h>
#include <LibWeb/Bindings/HostDefined.h>
#include <LibWeb/Bindings/MainThreadVM.h>
#include <LibWeb/Bindings/WrapperWorld.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/HTML/Scripting/Environments.h>
#include <LibWeb/HTML/Scripting/TemporaryExecutionContext.h>
#include <LibWeb/HTML/StructuredSerialize.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/HTML/WindowProxy.h>
#include <LibWeb/Internals/ExtensionWorld.h>

// Defined in LibWeb's Rust bindings, Bindings/Rust/src/html/zendia_worlds.rs.
extern "C" void* web_zendia_realm_of_world(GC::Cell* execution_context);
extern "C" bool web_zendia_evaluate_in_world(GC::Cell* execution_context, char16_t const* source, size_t length, u64* result);
extern "C" u64 web_zendia_wrap_in_realm(JS::Realm* realm, Web::Bindings::Wrappable* wrappable);
extern "C" Web::Bindings::Wrappable* web_zendia_wrappable_of(u64 value);
extern "C" void* web_zendia_realm_of_settings_object(Web::HTML::EnvironmentSettingsObject* settings_object);
extern "C" bool web_zendia_evaluate_in_settings_object_realm(Web::HTML::EnvironmentSettingsObject* settings_object, char16_t const* source, size_t length, u64* result);
extern "C" void web_zendia_invoke_callback_with_string(Web::WebIDL::CallbackType& callback, char16_t const* message, size_t length);

namespace Web::Internals {

GC_DEFINE_ALLOCATOR(ExtensionWorld);

// The world of each world realm, for the places that have a realm only.
static HashMap<JS::Realm const*, GC::Weak<ExtensionWorld>>& worlds_by_realm()
{
    static HashMap<JS::Realm const*, GC::Weak<ExtensionWorld>> s_worlds;
    return s_worlds;
}

GC::Ref<ExtensionWorld> ExtensionWorld::create(HTML::Window& window, String extension_id)
{
    VERIFY(window.associated_document().browsing_context());
    auto wrapper_world = GC::Heap::the().allocate<Bindings::WrapperWorld>(Bindings::WrapperWorld::Type::Extension);
    // The realm of a world other than the main one has another wrapper of the document's Window as its global object,
    // a WindowProxy of its own, and the window's settings object (Bindings::create_a_realm_of_wrapper_world_for_window).
    auto execution_context = Bindings::create_a_realm_of_wrapper_world_for_window(window, *wrapper_world);
    auto world = GC::Heap::the().allocate<ExtensionWorld>(window, move(extension_id), *wrapper_world, execution_context);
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
    auto host_defined = realm.host_defined();
    return host_defined && static_cast<Bindings::HostDefined const&>(*host_defined).wrapper_world->type() == Bindings::WrapperWorld::Type::Extension;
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
    return realm().global_environment().global_this_value();
}

static Vector<char16_t> code_units_of(Utf16View source)
{
    // NB: The view may hold ASCII or Latin-1 storage, so it is widened to code units.
    Vector<char16_t> units;
    units.ensure_capacity(source.length_in_code_units());
    for (size_t i = 0; i < source.length_in_code_units(); ++i)
        units.unchecked_append(source.code_unit_at(i));
    return units;
}

JS::ThrowCompletionOr<JS::Value> ExtensionWorld::evaluate(Utf16View source) const
{
    auto units = code_units_of(source);
    u64 result = 0;
    bool ok = false;
    {
        // NB: As for running any script: the microtasks it queues run once it is done, before the result is read.
        HTML::TemporaryExecutionContext execution_context { settings(), HTML::TemporaryExecutionContext::CallbacksEnabled::Yes };
        ok = web_zendia_evaluate_in_world(m_execution_context.ptr(), units.data(), units.size(), &result);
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
    auto units = code_units_of(source);
    u64 result = 0;
    bool ok = false;
    {
        HTML::TemporaryExecutionContext execution_context { settings, HTML::TemporaryExecutionContext::CallbacksEnabled::Yes };
        ok = web_zendia_evaluate_in_settings_object_realm(&settings, units.data(), units.size(), &result);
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
    auto units = code_units_of(message);
    web_zendia_invoke_callback_with_string(callback, units.data(), units.size());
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

// The helpers below are what Firefox gives content scripts for crossing into the page. Firefox separates the two sides
// with Xray wrappers and compartments; here they are two realms of one process, and a value that crosses is the object
// itself, so the helpers copy (cloneInto), wrap (exportFunction) or unwrap (wrappedJSObject) explicitly.
//
// LIMITATION: nothing stops a content script from reading a page object directly, so there are no Xray guarantees: a page
// object's getters and prototypes are the page's. What the page can reach is exactly what the script gave it.

namespace {

// The page's WindowProxy for a window: the object that the main world's script sees as `window`.
JS::Object& page_window_proxy(HTML::Window& window)
{
    // NB: A facade object is the runtime's cell itself (LibJS/EmbeddingABIConversions.h).
    return reinterpret_cast<JS::Object&>(*window.window()->object());
}

bool is_own_window(ExtensionWorld& world, JS::Object& object)
{
    return &object == &world.realm().global_object() || &object == &world.window_proxy_object();
}

// `targetScope` as the page's side of the border: the content script's own `window` stands for the page's window.
JS::ThrowCompletionOr<GC::Ref<JS::Object>> resolve_target_scope(JS::VM& vm, ExtensionWorld& world, JS::Value target_scope)
{
    if (!target_scope.is_object())
        return vm.throw_completion<JS::TypeError>("Expected an object as the target scope"_utf16);
    auto& object = target_scope.as_object();
    if (is_own_window(world, object))
        return GC::Ref<JS::Object> { page_window_proxy(world.window()) };
    return GC::Ref<JS::Object> { object };
}

JS::Realm& realm_of_scope(JS::Object& object)
{
    return object.shape().realm();
}

JS::ThrowCompletionOr<bool> option_flag(JS::Value options, StringView name)
{
    if (!options.is_object())
        return false;
    return TRY(options.as_object().get(Utf16FlyString::from_utf8(name))).to_boolean();
}

JS::ThrowCompletionOr<GC::Ref<JS::Object>> export_function(JS::VM& vm, JS::Realm& target_realm, JS::FunctionObject& function, Utf16FlyString const& name)
{
    auto length = TRY(function.get(vm.names.length));
    auto exported = JS::NativeFunction::create(
        target_realm,
        GC::create_function<JS::ThrowCompletionOr<JS::Value>(JS::VM&)>(
            target_realm.heap(),
            GC::captures(GC::Ref { function }),
            [](GC::Ref<JS::FunctionObject>& function, JS::VM& vm) -> JS::ThrowCompletionOr<JS::Value> {
                GC::RootVector<JS::Value> arguments;
                for (size_t i = 0; i < vm.argument_count(); ++i)
                    arguments.append(vm.argument(i));
                return JS::call(vm, *function, vm.this_value(), arguments.span());
            }),
        length.is_number() ? static_cast<i32>(length.as_double()) : 0, name,
        // The function belongs to the realm it is exported into: its prototype is that realm's Function.prototype.
        &target_realm);
    return GC::Ref<JS::Object> { exported };
}

JS::ThrowCompletionOr<JS::Value> clone_into(JS::VM& vm, ExtensionWorld& world, JS::Realm& target, JS::Value value, bool clone_functions, HashMap<JS::Object*, JS::Object*>& seen)
{
    if (!value.is_object())
        return value;
    auto& object = value.as_object();
    if (auto it = seen.find(&object); it != seen.end())
        return JS::Value { it->value };

    if (object.is_function()) {
        if (!clone_functions)
            return vm.throw_completion<JS::TypeError>("Permission denied to pass a function; use the cloneFunctions option"_utf16);
        auto exported = TRY(export_function(vm, target, as<JS::FunctionObject>(object), Utf16FlyString::from_utf8(""sv)));
        seen.set(&object, exported.ptr());
        return JS::Value { exported };
    }

    auto& own_realm = world.realm();
    if (TRY(value.is_array(vm))) {
        auto result = MUST(JS::Array::create(target, 0));
        seen.set(&object, result.ptr());
        auto length = TRY(JS::length_of_array_like(vm, object));
        for (size_t i = 0; i < length; ++i) {
            auto element = TRY(object.get(i));
            TRY(result->create_data_property_or_throw(i, TRY(clone_into(vm, world, target, element, clone_functions, seen))));
        }
        return JS::Value { result };
    }

    auto* prototype = object.shape().prototype();
    if (!prototype || prototype == own_realm.intrinsics().object_prototype().ptr()) {
        auto result = JS::Object::create(target, target.intrinsics().object_prototype());
        seen.set(&object, result.ptr());
        auto keys = TRY(object.internal_own_property_keys());
        for (auto const& key : keys) {
            auto property_key = TRY(JS::PropertyKey::from_value(vm, key));
            if (property_key.is_symbol())
                continue;
            auto descriptor = TRY(object.internal_get_own_property(property_key));
            if (!descriptor.has_value() || !descriptor->enumerable.value_or(false))
                continue;
            auto element = TRY(object.get(property_key));
            TRY(result->create_data_property_or_throw(property_key, TRY(clone_into(vm, world, target, element, clone_functions, seen))));
        }
        return JS::Value { result };
    }

    // NB: Other objects (dates, maps, typed arrays) cross as they are: LibWeb's structured clone runs in Rust, which
    //     these helpers do not reach.
    (void)target;
    return value;
}

JS::ThrowCompletionOr<JS::Value> to_page(ExtensionWorld& world, JS::Value value)
{
    if (!value.is_object())
        return value;
    auto& object = value.as_object();
    auto& window = world.window();
    if (is_own_window(world, object))
        return JS::Value { &page_window_proxy(window) };
    if (auto wrappable = ExtensionWorld::wrappable_of(value)) {
        if (auto* as_window = as_if<HTML::Window>(wrappable.ptr()))
            return JS::Value { &page_window_proxy(*as_window) };
        auto& main_realm = page_window_proxy(window).shape().realm();
        return bit_cast<JS::Value>(web_zendia_wrap_in_realm(&main_realm, wrappable.ptr()));
    }
    // Plain objects of this world have no page-side counterpart.
    return value;
}

}

void ExtensionWorld::install_firefox_helpers()
{
    auto& realm = this->realm();
    auto& vm = realm.vm();
    auto& global = realm.global_object();
    auto world = GC::Ref { *this };
    auto const hidden = JS::Attribute::Configurable | JS::Attribute::Writable;

    global.define_native_function(
        realm, "cloneInto"_utf16_fly_string,
        GC::create_function<JS::ThrowCompletionOr<JS::Value>(JS::VM&)>(
            realm.heap(),
            GC::captures(world),
            [](GC::Ref<ExtensionWorld>& world, JS::VM& vm) -> JS::ThrowCompletionOr<JS::Value> {
                auto scope = TRY(resolve_target_scope(vm, *world, vm.argument(1)));
                auto clone_functions = TRY(option_flag(vm.argument(2), "cloneFunctions"sv));
                HashMap<JS::Object*, JS::Object*> seen;
                return clone_into(vm, *world, realm_of_scope(*scope), vm.argument(0), clone_functions, seen);
            }),
        3, hidden);

    global.define_native_function(
        realm, "exportFunction"_utf16_fly_string,
        GC::create_function<JS::ThrowCompletionOr<JS::Value>(JS::VM&)>(
            realm.heap(),
            GC::captures(world),
            [](GC::Ref<ExtensionWorld>& world, JS::VM& vm) -> JS::ThrowCompletionOr<JS::Value> {
                auto function = vm.argument(0);
                if (!function.is_function())
                    return vm.throw_completion<JS::TypeError>("Expected a function to export"_utf16);
                auto scope = TRY(resolve_target_scope(vm, *world, vm.argument(1)));
                auto options = vm.argument(2);
                Utf16FlyString name;
                if (options.is_object()) {
                    auto define_as = TRY(options.as_object().get("defineAs"_utf16_fly_string));
                    if (!define_as.is_undefined())
                        name = Utf16FlyString { TRY(define_as.to_utf16_string(vm)) };
                }
                if (name.is_empty()) {
                    auto function_name = TRY(function.as_object().get(vm.names.name));
                    if (function_name.is_string())
                        name = Utf16FlyString { function_name.as_string().utf16_string() };
                }
                auto exported = TRY(export_function(vm, realm_of_scope(*scope), function.as_function(), name));
                if (!name.is_empty() && options.is_object() && !TRY(options.as_object().get("defineAs"_utf16_fly_string)).is_undefined())
                    TRY(scope->create_data_property_or_throw(name, JS::Value { exported }));
                return JS::Value { exported };
            }),
        3, hidden);

    global.define_native_function(
        realm, "createObjectIn"_utf16_fly_string,
        GC::create_function<JS::ThrowCompletionOr<JS::Value>(JS::VM&)>(
            realm.heap(),
            GC::captures(world),
            [](GC::Ref<ExtensionWorld>& world, JS::VM& vm) -> JS::ThrowCompletionOr<JS::Value> {
                auto scope = TRY(resolve_target_scope(vm, *world, vm.argument(0)));
                auto& target = realm_of_scope(*scope);
                auto result = JS::Object::create(target, target.intrinsics().object_prototype());
                auto options = vm.argument(1);
                if (options.is_object()) {
                    auto define_as = TRY(options.as_object().get("defineAs"_utf16_fly_string));
                    if (!define_as.is_undefined())
                        TRY(scope->create_data_property_or_throw(Utf16FlyString { TRY(define_as.to_utf16_string(vm)) }, JS::Value { result }));
                }
                return JS::Value { result };
            }),
        2, hidden);

    // `x.wrappedJSObject` for the objects that have a counterpart in the page: windows, documents, elements, anything
    // that is an EventTarget.
    auto event_target = global.get("EventTarget"_utf16_fly_string);
    if (event_target.is_error() || !event_target.value().is_object())
        return;
    auto prototype = event_target.release_value().as_object().get(vm.names.prototype);
    if (prototype.is_error() || !prototype.value().is_object())
        return;
    auto getter = JS::NativeFunction::create(
        realm,
        GC::create_function<JS::ThrowCompletionOr<JS::Value>(JS::VM&)>(
            realm.heap(),
            GC::captures(world),
            [](GC::Ref<ExtensionWorld>& world, JS::VM& vm) -> JS::ThrowCompletionOr<JS::Value> { return to_page(*world, vm.this_value()); }),
        0, "wrappedJSObject"_utf16_fly_string);
    prototype.release_value().as_object().define_direct_accessor("wrappedJSObject"_utf16_fly_string, getter, nullptr, JS::Attribute::Configurable);
}

}
