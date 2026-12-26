/*
 * Copyright (c) 2026, cgx-webext contributors
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/JsonArray.h>
#include <AK/JsonObject.h>
#include <AK/JsonValue.h>
#include <AK/NeverDestroyed.h>
#include <LibGC/Heap.h>
#include <LibJS/Runtime/Error.h>
#include <LibJS/Runtime/Object.h>
#include <LibJS/Runtime/Realm.h>
#include <LibURL/Origin.h>
#include <LibWeb/Bindings/PlatformObject.h>
#include <LibWeb/Bindings/PrincipalHostDefined.h>
#include <LibWeb/Bindings/Wrappable.h>
#include <LibWeb/Bindings/WrapperWorld.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/HTML/Scripting/ClassicScript.h>
#include <LibWeb/HTML/Scripting/Environments.h>
#include <LibWeb/HTML/Scripting/TemporaryExecutionContext.h>
#include <LibWeb/HTML/BrowsingContext.h>
#include <LibWeb/HTML/EventLoop/EventLoop.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/Internals/ExtensionBridge.h>
#include <LibWeb/Internals/ExtensionWorld.h>
#include <LibWeb/Page/Page.h>
#include <LibWeb/WebIDL/AbstractOperations.h>
#include <LibWeb/WebIDL/DOMException.h>

namespace Web::Internals {

GC_DEFINE_ALLOCATOR(ExtensionBridge);

GC::Ref<ExtensionBridge> ExtensionBridge::create(HTML::Window& window, String extension_id)
{
    return create(window, move(extension_id), Kind::Page, nullptr);
}

GC::Ref<ExtensionBridge> ExtensionBridge::create(HTML::Window& window, String extension_id, Kind kind, GC::Ptr<ExtensionWorld> world)
{
    return GC::Heap::the().allocate<ExtensionBridge>(window, move(extension_id), kind, world);
}

ExtensionBridge::ExtensionBridge(HTML::Window& window, String extension_id, Kind kind, GC::Ptr<ExtensionWorld> world)
    : InternalsBase(window)
    , m_extension_id(move(extension_id))
    , m_kind(kind)
    , m_world(world)
{
}

ExtensionBridge::~ExtensionBridge() = default;

void ExtensionBridge::visit_edges(GC::Cell::Visitor& visitor)
{
    Base::visit_edges(visitor);
    visitor.visit(m_world);
    visitor.visit(m_message_handler);
    visitor.visit(m_stage_runner);
    for (auto& [id, promise] : m_pending_calls)
        visitor.visit(promise);
}

bool ExtensionBridge::is_extension_origin(URL::Origin const& origin)
{
    if (origin.is_opaque())
        return false;
    auto const& scheme = origin.scheme();
    return scheme.has_value() && (*scheme == "chrome-extension"sv || *scheme == "moz-extension"sv);
}

void ExtensionBridge::install_for_extension_page(HTML::Window& window)
{
    static NeverDestroyed<Utf16FlyString> property_name { "__cgxBridge"_utf16_fly_string };
    auto bridge = create(window, String {});
    window.associated_document().set_extension_bridge(String {}, bridge);
    auto& realm = ExtensionWorld::main_realm_of(window.relevant_settings_object());
    realm.global_object().define_direct_property(*property_name, ExtensionWorld::wrap_in_realm(realm, *bridge), JS::Attribute::Configurable | JS::Attribute::Writable);
}

void ExtensionBridge::inject_content_scripts(DOM::Document& document)
{
    // Extension pages have their own bridge; web documents, local files, and about:blank / about:srcdoc frames
    // (when an extension opts in with match_about_blank / match_origin_as_fallback) get content scripts.
    auto const& url = document.url();
    auto const& scheme = url.scheme();
    auto is_about_frame = url == URL::about_blank() || url == URL::about_srcdoc();
    if ((!scheme.is_one_of("http"sv, "https"sv, "file"sv) && !is_about_frame) || is_extension_origin(document.origin()))
        return;
    // The initial about:blank document of a new window may run scripts before it is in that window, which is when
    // LocalTraversableNavigable::create_for_new_web_view() calls this.
    if (!document.is_active())
        return;

    auto programs_json = document.page().client().page_did_request_content_script_programs(document.id());
    if (!programs_json.has_value() || programs_json->is_empty() || *programs_json == "[]"sv)
        return;
    auto programs = JsonValue::from_string(*programs_json);
    if (programs.is_error() || !programs.value().is_array())
        return;

    programs.value().as_array().for_each([&](JsonValue const& entry) {
        if (!entry.is_object())
            return;
        auto extension_id = entry.as_object().get_string("extensionId"sv);
        auto program = entry.as_object().get_string("program"sv);
        if (!extension_id.has_value() || !program.has_value())
            return;
        // Which world a program runs in is the core's decision (the manifest's `world`). The default is the isolated one.
        auto world = entry.as_object().get_string("world"sv).value_or("ISOLATED"_string);
        auto kind = world == "MAIN"sv ? Kind::MainScripts : world == "MAIN_BRIDGE"sv ? Kind::StorePage
                                                                                    : Kind::ContentScripts;
        if (document.extension_bridge(document_key(*extension_id, kind)))
            return;
        (void)start_program(document, *extension_id, *program, kind);
    });
}

String ExtensionBridge::document_key(String const& extension_id, Kind kind)
{
    // An extension's scripts of the page's world are kept apart from its isolated world's. A key with a slash is no
    // extension id, so the browser process cannot address it.
    if (kind == Kind::MainScripts)
        return MUST(String::formatted("main/{}", extension_id));
    return extension_id;
}

GC::Ptr<ExtensionBridge> ExtensionBridge::start_program(DOM::Document& document, String const& extension_id, String const& program, Kind kind)
{
    // What a script knows as `window` is the WindowProxy, which leads to the window of the navigable's active document.
    // While a document is being created it leads nowhere, so a script that ran then would crash the page.
    auto window = document.window();
    if (!window || !document.is_active())
        return {};

    // Content scripts get a world of their own in this document, in which all the extension's scripts run. The programs
    // for the page's world run in the page's own realm.
    GC::Ptr<ExtensionWorld> world;
    if (kind == Kind::ContentScripts)
        world = ExtensionWorld::create(*window, extension_id);

    auto bridge = create(*window, extension_id, kind, world);
    document.set_extension_bridge(document_key(extension_id, kind), bridge);

    auto& settings = document.relevant_settings_object();
    auto& realm = world ? world->realm() : ExtensionWorld::main_realm_of(settings);

    // The program is a function expression; evaluating it yields the function to call. It is not subject to the page's
    // CSP, which governs the page's own scripts. Errors are not reported to the page: they are the extension's.
    auto source = Utf16String::from_utf8(program);
    auto completion = world ? world->evaluate(source) : ExtensionWorld::evaluate_in_main_world(settings, source);
    if (completion.is_error() || !ExtensionWorld::is_function(completion.value())) {
        dbgln("Content scripts of extension {} could not be set up", extension_id);
        return bridge;
    }

    HTML::TemporaryExecutionContext execution_context { settings, HTML::TemporaryExecutionContext::CallbacksEnabled::Yes };
    if (kind == Kind::MainScripts) {
        // No bridge: these scripts are the page's own as far as the page can tell, and the API is not theirs.
        auto result = ExtensionWorld::call(completion.value(), JS::js_undefined());
        if (result.is_error())
            dbgln("Page-world content scripts of extension {} threw while starting", extension_id);
        else if (auto runner = result.release_value(); ExtensionWorld::is_function(runner))
            bridge->m_stage_runner = &runner.as_object();
        return bridge;
    }

    auto bridge_value = ExtensionWorld::wrap_in_realm(realm, *bridge);
    JS::Value args[1] = { bridge_value };
    auto result = ExtensionWorld::call(completion.value(), JS::js_undefined(), args);
    if (result.is_error())
        dbgln("Content scripts of extension {} threw while starting", extension_id);
    return bridge;
}

static bool stage_reached(DOM::Document const& document, StringView run_at)
{
    if (run_at == "document_start"sv)
        return true;
    if (run_at == "document_end"sv)
        return document.readiness() != HTML::DocumentReadyState::Loading;
    return document.readiness() == HTML::DocumentReadyState::Complete;
}

void ExtensionBridge::run_injection(DOM::Document& document, String const& extension_id, String const& setup_program, Injection injection)
{
    auto window = document.window();
    if (!window)
        return;
    HTML::queue_global_task(HTML::Task::Source::PostedMessage, window->relevant_settings_object(), GC::create_function(GC::Heap::the(), GC::captures(GC::Ref { document }, extension_id, setup_program, move(injection.kind), move(injection.code), move(injection.binding), move(injection.run_at), move(injection.world), injection.token), [](DOM::Document& document, String const& extension_id, String const& setup_program, String& kind, String& code, String& binding, String& run_at, String& world, u64 token) {
        run_injection_now(document, extension_id, setup_program, { .kind = move(kind), .code = move(code), .binding = move(binding), .run_at = move(run_at), .world = move(world), .token = token });
    }));
}

void ExtensionBridge::run_injection_now(DOM::Document& document, String const& extension_id, String const& setup_program, Injection injection)
{
    if (is_extension_origin(document.origin()) || extension_id.is_empty())
        return;
    auto bridge = document.extension_bridge(document_key(extension_id, Kind::ContentScripts));
    if (!bridge) {
        bridge = start_program(document, extension_id, setup_program, Kind::ContentScripts);
        if (!bridge)
            return;
    }
    if (!bridge->m_world)
        return;
    if (!stage_reached(document, injection.run_at)) {
        bridge->m_deferred_injections.append(move(injection));
        return;
    }
    bridge->execute(injection);
}

void ExtensionBridge::run_due_injections()
{
    auto& document = window().associated_document();
    Vector<Injection> due;
    m_deferred_injections.remove_all_matching([&](Injection const& injection) {
        if (!stage_reached(document, injection.run_at))
            return false;
        due.append(injection);
        return true;
    });
    for (auto const& injection : due)
        execute(injection);
}

void ExtensionBridge::execute(Injection const& injection)
{
    if (!m_world || m_world->is_detached())
        return;
    auto& document = window().associated_document();
    auto& world = *m_world;
    auto& settings = world.settings();
    auto& realm = world.realm();
    HTML::TemporaryExecutionContext execution_context { settings, HTML::TemporaryExecutionContext::CallbacksEnabled::Yes };

    // The content-script program put its hooks on the bridge's wrapper, which only this closure and the browser can reach.
    auto wrapper = world.wrap(*this);
    JS::Object& hooks = wrapper.as_object();
    auto hook = [&](Utf16FlyString const& name) -> JS::Value {
        auto value = hooks.get(name);
        return value.is_error() ? JS::js_undefined() : value.release_value();
    };
    auto report = hook("__cgxReport"_utf16_fly_string);
    if (!ExtensionWorld::is_function(report)) {
        dbgln("Extension {} has no content-script context in {}; cannot inject", m_extension_id, document.url());
        return;
    }
    auto token = JS::Value(static_cast<double>(injection.token));

    if (injection.kind == "js"sv) {
        // Code for the page's world gets nothing from the extension; code for the extension's world finds its API under
        // the binding, which it deletes first thing.
        bool main_world = injection.world == "MAIN"sv;
        Utf16FlyString binding = Utf16FlyString::from_utf8(injection.binding);
        if (!main_world)
            realm.global_object().define_direct_property(binding, hook("__cgxApi"_utf16_fly_string), JS::Attribute::Configurable | JS::Attribute::Writable);
        auto code = Utf16String::from_utf8(injection.code);
        auto completion = main_world ? ExtensionWorld::evaluate_in_main_world(document.relevant_settings_object(), code) : world.evaluate(code);
        // The code deletes the binding first thing; a script that did not parse never ran, so delete it here too.
        if (!main_world)
            ExtensionWorld::delete_property(realm.global_object(), binding.view());
        JS::Value arguments[3] = { token, JS::js_undefined(), JS::js_undefined() };
        if (completion.is_error())
            arguments[2] = completion.error_value().is_undefined() ? ExtensionWorld::make_string(Utf16String::from_utf8("Script failed"sv)) : completion.error_value();
        else
            arguments[1] = completion.value();
        (void)ExtensionWorld::call(report, JS::js_undefined(), arguments);
        return;
    }

    auto css = hook("__cgxCss"_utf16_fly_string);
    if (!ExtensionWorld::is_function(css))
        return;
    JS::Value css_args[3] = { token, ExtensionWorld::make_string(Utf16String::from_utf8(injection.code)), JS::Value(injection.kind == "removeCss"sv) };
    (void)ExtensionWorld::call(css, JS::js_undefined(), css_args);
}

void ExtensionBridge::run_content_script_stage(DOM::Document& document, StringView stage)
{
    for (auto const& bridge : document.content_script_bridges()) {
        bridge->run_stage(stage);
        bridge->run_due_injections();
    }
}

void ExtensionBridge::run_stage(StringView stage)
{
    if (m_kind != Kind::MainScripts) {
        deliver_now(MUST(String::formatted("{{\"kind\":\"run\",\"stage\":\"{}\"}}", stage)));
        return;
    }
    if (!m_stage_runner)
        return;
    auto& settings = window().associated_document().relevant_settings_object();
    HTML::TemporaryExecutionContext execution_context { settings, HTML::TemporaryExecutionContext::CallbacksEnabled::Yes };
    // An error in the extension's page-world script is the page's business, as it would be for any script of the page.
    JS::Value args[1] = { ExtensionWorld::make_string(Utf16String::from_utf8(stage)) };
    (void)ExtensionWorld::call(JS::Value { m_stage_runner.ptr() }, JS::js_undefined(), args);
}

void ExtensionBridge::document_destroyed(DOM::Document& document)
{
    for (auto const& bridge : document.content_script_bridges()) {
        if (bridge->m_world)
            bridge->m_world->detach();
    }
}

void ExtensionBridge::install_firefox_helpers()
{
    if (m_world)
        m_world->install_firefox_helpers();
}

JS::Realm& ExtensionBridge::bridge_realm() const
{
    return m_world ? m_world->realm() : ExtensionWorld::main_realm_of(window().relevant_settings_object());
}

HTML::CrossProcessId ExtensionBridge::document_id() const
{
    return window().associated_document().id();
}

Utf16String ExtensionBridge::context_init()
{
    auto json = page().client().page_did_request_extension_context_init(document_id(), m_extension_id);
    return Utf16String::from_utf8(json.value_or("null"_string));
}

GC::Ref<WebIDL::Promise> ExtensionBridge::call(Utf16String const& name, Utf16String const& args_json)
{
    // NB: WebIDL promises are made in the main world's realm; a content script awaits it like any thenable.
    auto promise = WebIDL::create_promise_for(window().relevant_settings_object());
    auto request_id = m_next_request_id++;
    m_pending_calls.set(request_id, promise);
    page().client().page_did_call_extension_api(document_id(), m_extension_id, request_id, name.to_utf8(), args_json.to_utf8());
    return promise;
}

Utf16String ExtensionBridge::call_sync(Utf16String const& name, Utf16String const& args_json)
{
    auto result = page().client().page_did_call_extension_api_sync(document_id(), m_extension_id, name.to_utf8(), args_json.to_utf8());
    return Utf16String::from_utf8(result.value_or(String {}));
}

WebIDL::ExceptionOr<void> ExtensionBridge::import_script(Utf16String const& url)
{
    // Only an extension's own page has a worker to stand in for; content scripts and store pages have no importScripts.
    if (m_kind != Kind::Page)
        return WebIDL::NotSupportedError::create("importScripts is only available to an extension's own pages"_utf16);

    // Like a worker's importScripts, which the extension's CSP allows for its own files ('self'): the script must be one of
    // the extension's files, and its text comes from the extension's package in the browser process, never from the page.
    auto& document = window().associated_document();
    auto resolved = document.encoding_parse_url(url);
    if (!resolved.has_value() || !resolved->origin().is_same_origin(document.origin()))
        return WebIDL::NetworkError::create(Utf16String::formatted("importScripts: '{}' is not one of the extension's files", url));

    JsonArray args;
    args.must_append(resolved->serialize_path());
    auto result = page().client().page_did_call_extension_api_sync(document_id(), m_extension_id, "__runtime.readScript"_string, args.serialized());
    auto source = result.has_value() ? JsonValue::from_string(*result) : ErrorOr<JsonValue> { Error::from_string_literal("no answer") };
    if (source.is_error() || !source.value().is_string())
        return WebIDL::NetworkError::create(Utf16String::formatted("importScripts: could not load '{}'", url));

    auto completion = ExtensionWorld::evaluate_in_main_world(document.relevant_settings_object(), Utf16String::from_utf8(source.value().as_string()));
    if (completion.is_error())
        return WebIDL::NetworkError::create(Utf16String::formatted("importScripts: '{}' threw while running", url));
    return {};
}

bool ExtensionBridge::may_fetch_without_cors(URL::URL const& url)
{
    if (m_kind != Kind::Page)
        return false;
    auto origin = url.origin().serialize();
    if (m_origins_fetched_without_cors.contains(origin))
        return true;
    JsonArray args;
    args.must_append(url.serialize());
    auto result = page().client().page_did_call_extension_api_sync(document_id(), m_extension_id, "__permissions.allowsFetch"_string, args.serialized());
    if (!result.has_value() || *result != "true"sv)
        return false;
    m_origins_fetched_without_cors.set(move(origin));
    return true;
}

GC::Ptr<ExtensionBridge> ExtensionBridge::for_extension_page_client(HTML::EnvironmentSettingsObject& settings)
{
    if (!is_extension_origin(settings.origin()))
        return {};
    auto* window = as_if<HTML::Window>(settings.global_object_impl());
    if (!window)
        return {};
    auto bridge = window->associated_document().extension_bridge(String {});
    if (!bridge || bridge->m_kind != Kind::Page)
        return {};
    return bridge;
}

void ExtensionBridge::set_message_handler(WebIDL::CallbackType& handler)
{
    m_message_handler = &handler;
}

void ExtensionBridge::complete_call(u64 request_id, bool ok, String const& json)
{
    HTML::queue_global_task(HTML::Task::Source::PostedMessage, window().relevant_settings_object(), GC::create_function(GC::Heap::the(), GC::captures(GC::Ref { *this }, request_id, ok, json), [](ExtensionBridge& self, u64 request_id, bool ok, String const& json) {
        self.complete_call_now(request_id, ok, json);
    }));
}

void ExtensionBridge::complete_call_now(u64 request_id, bool ok, String const& json)
{
    auto promise = m_pending_calls.take(request_id);
    if (!promise.has_value())
        return;

    HTML::TemporaryExecutionContext execution_context { window().relevant_settings_object(), HTML::TemporaryExecutionContext::CallbacksEnabled::Yes };
    if (ok)
        WebIDL::resolve_promise(**promise, Utf16String::from_utf8(json));
    else
        WebIDL::reject_promise(**promise, Utf16String::from_utf8(json));
}

void ExtensionBridge::deliver(String const& json)
{
    HTML::queue_global_task(HTML::Task::Source::PostedMessage, window().relevant_settings_object(), GC::create_function(GC::Heap::the(), GC::captures(GC::Ref { *this }, json), [](ExtensionBridge& self, String const& json) {
        self.deliver_now(json);
    }));
}

void ExtensionBridge::deliver_now(String const& json)
{
    if (!m_message_handler)
        return;
    HTML::TemporaryExecutionContext execution_context { m_message_handler->callback_context(), HTML::TemporaryExecutionContext::CallbacksEnabled::Yes };
    ExtensionWorld::invoke_with_string(*m_message_handler, Utf16String::from_utf8(json));
}

}
