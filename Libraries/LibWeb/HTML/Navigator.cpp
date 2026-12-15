/*
 * Copyright (c) 2022, Andrew Kaster <akaster@serenityos.org>
 * Copyright (c) 2022, Linus Groh <linusg@serenityos.org>
 * Copyright (c) 2024, Jamie Mansfield <jmansfield@cadixdev.org>
 * Copyright (c) 2025, Jelle Raaijmakers <jelle@ladybird.org>
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <LibCore/System.h>
#include <LibFetch/Loader/LoaderConfig.h>
#include <LibGC/Heap.h>
#include <LibWeb/Bindings/Wrappable.h>
#include <LibWeb/Clipboard/Clipboard.h>
#include <LibWeb/CredentialManagement/CredentialsContainer.h>
#include <AK/CharacterTypes.h>
#include <AK/JsonArray.h>
#include <AK/JsonObject.h>
#include <AK/JsonValue.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/DOMURL/DOMURL.h>
#include <LibWeb/FileAPI/File.h>
#include <LibWeb/HTML/Scripting/TemporaryExecutionContext.h>
#include <LibWeb/WebIDL/DOMException.h>
#include <LibWebCommon/PermissionsPolicy/PermissionsPolicy.h>
#include <LibWeb/Fetch/Fetching/ClientContextSnapshots.h>
#include <LibWeb/Geolocation/Geolocation.h>
#include <LibWeb/HTML/Keyboard.h>
#include <LibWeb/HTML/Navigator.h>
#include <LibWeb/HTML/WakeLock.h>
#include <LibWeb/HTML/Scripting/Environments.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/Loader/ResourceLoader.h>
#include <LibWeb/MediaCapture/MediaDevices.h>
#include <LibWeb/MediaSession/MediaSession.h>
#include <LibWeb/Page/Page.h>
#include <LibWeb/PermissionsAPI/Permissions.h>
#include <LibWeb/ServiceWorker/ServiceWorkerContainer.h>
#include <LibWeb/WebIDL/AbstractOperations.h>
#include <LibWeb/WebIDL/CallbackType.h>
#include <LibWeb/WebIDL/Promise.h>
#include <LibWebCommon/Loader/UserAgent.h>

namespace Web::HTML {

extern "C" {

// The objects of a Navigator that web_html_navigator_object() reads.
enum class NavigatorObject : u8 {
    Clipboard,
    Geolocation,
    UserActivation,
    ServiceWorker,
    MediaCapabilities,
    MediaSession,
    MediaDevices,
    Credentials,
    Permissions,
    Plugins,
    MimeTypes,
    BatteryPromise,
};

// The booleans of a Navigator that web_html_navigator_boolean() reads.
enum class NavigatorBoolean : u8 {
    PdfViewerEnabled,
    Webdriver,
};

// Defined in Bindings/Rust/src/webidl/promise.rs.
void web_webidl_react_to_promise_with_callbacks(WebIDL::Promise&, WebIDL::CallbackType& on_fulfilled, WebIDL::CallbackType& on_rejected);

// Called by Bindings/Rust/src/html/navigator.rs.
Window* web_html_navigator_window(Navigator&);
Window* web_html_navigator_window_and_current_window(Navigator&, Window** current_window);
void* web_html_navigator_object(Navigator&, NavigatorObject);
bool web_html_navigator_boolean(Navigator&, NavigatorBoolean);
void web_html_navigator_set_battery_promise(Navigator&, WebIDL::Promise*);

// Called by Bindings/Rust/src/html/navigator_mixins.rs.
void web_html_environment_default_user_agent_value(EnvironmentSettingsObject*, void* context, void (*on_value)(void*, ReadonlyBytes));
void web_html_default_platform(void* context, void (*on_value)(void*, ReadonlyBytes));
void web_html_preferred_languages(void* context, void (*on_language)(void*, ReadonlyBytes));
bool web_html_global_privacy_control_enabled();
u32 web_html_hardware_concurrency();
u64 web_html_physical_memory_bytes();
StorageAPI::StorageManager* web_html_environment_settings_object_storage_manager(EnvironmentSettingsObject*);
WebLocks::LockManager* web_html_environment_settings_object_lock_manager(EnvironmentSettingsObject*);
}

GC_DEFINE_ALLOCATOR(Navigator);

GC::Ref<Navigator> Navigator::create(Window& window)
{
    return GC::Heap::the().allocate<Navigator>(window);
}

Navigator::Navigator(Window& window)
    : m_window(window)
{
    NavigatorGamepadPartial::check_for_connected_gamepads();
}

Navigator::~Navigator() = default;

// https://html.spec.whatwg.org/multipage/system-state.html#dom-navigator-pdfviewerenabled
bool Navigator::pdf_viewer_enabled() const
{
    // The NavigatorPlugins mixin's pdfViewerEnabled getter steps are to return the user agent's PDF viewer supported.
    // NOTE: The NavigatorPlugins mixin should only be exposed on the Window object.
    return m_window->page().pdf_viewer_supported();
}

// https://w3c.github.io/webdriver/#dfn-webdriver
bool Navigator::webdriver() const
{
    // Returns true if webdriver-active flag is set, false otherwise.

    // NOTE: The NavigatorAutomationInformation interface should not be exposed on WorkerNavigator.
    return m_window->page().is_webdriver_active();
}

void Navigator::visit_edges(GC::Cell::Visitor& visitor)
{
    Base::visit_edges(visitor);
    visitor.visit(m_window);
    visitor.visit(m_battery_promise);
    visitor.visit(m_share_promise);
    visitor.visit(m_keyboard);
    visitor.visit(m_wake_lock);
    visitor.visit(m_mime_type_array);
    visitor.visit(m_plugin_array);
    visitor.visit(m_clipboard);
    visitor.visit(m_geolocation);
    visitor.visit(m_user_activation);
    visitor.visit(m_service_worker_container);
    visitor.visit(m_media_capabilities);
    visitor.visit(m_media_session);
    visitor.visit(m_media_devices);
    visitor.visit(m_credentials);
    visitor.visit(m_permissions);
}

GC::Ref<MimeTypeArray> Navigator::mime_types()
{
    if (!m_mime_type_array)
        m_mime_type_array = MimeTypeArray::create(*m_window);
    return *m_mime_type_array;
}

GC::Ref<PluginArray> Navigator::plugins()
{
    if (!m_plugin_array)
        m_plugin_array = PluginArray::create(*m_window);
    return *m_plugin_array;
}

GC::Ref<Clipboard::Clipboard> Navigator::clipboard()
{
    if (!m_clipboard)
        m_clipboard = Clipboard::Clipboard::create(m_window->relevant_settings_object());
    return *m_clipboard;
}

GC::Ref<Geolocation::Geolocation> Navigator::geolocation()
{
    if (!m_geolocation)
        m_geolocation = Geolocation::Geolocation::create(*m_window);
    return *m_geolocation;
}

GC::Ref<UserActivation> Navigator::user_activation()
{
    if (!m_user_activation)
        m_user_activation = UserActivation::create(*m_window);
    return *m_user_activation;
}

GC::Ref<CredentialManagement::CredentialsContainer> Navigator::credentials()
{
    if (!m_credentials)
        m_credentials = CredentialManagement::CredentialsContainer::create();
    return *m_credentials;
}

// https://w3c.github.io/pointerevents/#dom-navigator-maxtouchpoints
WebIDL::Long Navigator::max_touch_points()
{
    // FIXME: Implement this for touch-capable devices.
    return 0;
}

GC::Ref<ServiceWorker::ServiceWorkerContainer> Navigator::service_worker()
{
    if (!m_service_worker_container)
        m_service_worker_container = ServiceWorker::ServiceWorkerContainer::of_service_worker_client(relevant_settings_object(*m_window));
    return *m_service_worker_container;
}

GC::Ref<MediaCapabilitiesAPI::MediaCapabilities> Navigator::media_capabilities()
{
    if (!m_media_capabilities)
        m_media_capabilities = MediaCapabilitiesAPI::MediaCapabilities::create();
    return *m_media_capabilities;
}

// https://w3c.github.io/mediasession/#dom-navigator-mediasession
GC::Ref<MediaSession::MediaSession> Navigator::media_session()
{
    // The mediaSession attribute MUST return the MediaSession instance associated with the Navigator object.
    if (!m_media_session)
        m_media_session = MediaSession::MediaSession::create(*m_window);
    return *m_media_session;
}

GC::Ref<MediaCapture::MediaDevices> Navigator::media_devices()
{
    if (!m_media_devices)
        m_media_devices = MediaCapture::MediaDevices::create(*m_window);
    return *m_media_devices;
}

// https://w3c.github.io/mediacapture-main/#dom-navigator-getusermedia
void Navigator::webkit_get_user_media(MediaCapture::MediaStreamConstraints const& constraints, GC::Ref<WebIDL::CallbackType> success_callback, GC::Ref<WebIDL::CallbackType> error_callback)
{
    // 1. Let constraints be the method's first argument.
    // 2. Let successCallback be the callback indicated by the method's second argument.
    // 3. Let errorCallback be the callback indicated by the method's third argument.

    // 4. Run the steps specified by the getUserMedia() algorithm with constraints as the argument, and let p be the
    //    resulting promise.
    auto promise = WebIDL::create_promise_for(*m_window);
    media_devices()->get_user_media(constraints, promise);

    // 5. Upon fulfillment of p with value stream, run the following step:
    //     1. Invoke successCallback with stream as the argument.
    // 6. Upon rejection of p with reason r, run the following step:
    //     1. Invoke errorCallback with r as the argument.
    // NB: The Rust bindings react to the promise, and invoke the callbacks with "report".
    web_webidl_react_to_promise_with_callbacks(*promise, *success_callback, *error_callback);
}

// Zendia: the most files, and bytes of them, one share carries to the browser's share sheet.
static constexpr size_t max_shared_files = 10;
static constexpr u64 max_shared_bytes = 50 * MiB;

// https://w3c.github.io/web-share/#dfn-validate-and-apply-sharedata
// Returns the share's details as the browser takes them (title, text, the serialized URL, the files' names and types),
// or nothing for data that cannot be shared.
static Optional<JsonObject> validate_and_apply_share_data(Bindings::ShareData const& data, Window& window)
{
    // 1. If none of data's members title, text, or url or files are present, return false.
    auto has_files = data.files.has_value() && !data.files->is_empty();
    if (!data.title.has_value() && !data.text.has_value() && !data.url.has_value() && !has_files)
        return {};

    JsonObject details;

    // 2. Let titleTextOrUrl be true if any of title, or text, or url is present.
    // 3. If data's files member is present:
    if (data.files.has_value()) {
        // 1. If titleTextOrUrl is false and data's files member is empty, return false.
        if (!data.title.has_value() && !data.text.has_value() && !data.url.has_value() && data.files->is_empty())
            return {};

        // 2. If the implementation doesn't support file sharing, return false.
        // NB: The browser's sheet takes a few files of a bounded size; more than that it doesn't support.
        if (data.files->size() > max_shared_files)
            return {};
        u64 total = 0;
        JsonArray files;
        for (auto const& file : *data.files) {
            total += file->size();
            if (total > max_shared_bytes)
                return {};
            JsonObject entry;
            entry.set("name"sv, file->name().to_utf8());
            entry.set("type"sv, file->type().to_utf8());
            entry.set("size"sv, file->size());
            files.must_append(move(entry));
        }
        details.set("files"sv, move(files));
    }

    // 4. If data's url member is present:
    if (data.url.has_value()) {
        // 1. Let url be the result of running the URL parser on data's url member, with base, and no encoding override.
        auto url = DOMURL::parse(data.url->utf16_view(), relevant_settings_object(window).api_base_url());

        // 2. If url is failure, return false.
        if (!url.has_value())
            return {};

        // 3. If the scheme of url is anything other than "http" or "https", return false.
        if (!url->scheme().is_one_of("http"sv, "https"sv))
            return {};

        // 4. Set data to a copy of data, with its url member set to the result of running the URL serializer on url.
        details.set("url"sv, url->serialize());
    }

    if (data.title.has_value())
        details.set("title"sv, data.title->to_utf8());
    if (data.text.has_value())
        details.set("text"sv, data.text->to_utf8());

    // 5. Return true.
    return details;
}

// https://w3c.github.io/web-share/#canshare-method
bool Navigator::can_share(Bindings::ShareData const& data)
{
    // 1. Let document be the current settings object's relevant global object's associated Document.
    auto& document = m_window->associated_document();

    // 2. If document is not fully active, return false.
    if (!document.is_fully_active())
        return false;

    // 3. If document is not allowed to use "web-share", return false.
    if (!document.is_allowed_to_use_feature(PermissionsPolicy::PolicyControlledFeature::WebShare))
        return false;

    // 4. Return the result of validate and apply ShareData with data and this.
    return validate_and_apply_share_data(data, *m_window).has_value();
}

// https://w3c.github.io/web-share/#share-method
void Navigator::share(Bindings::ShareData const& data, GC::Ref<WebIDL::Promise> promise)
{
    auto& window = *m_window;

    // 1. Let global be this's relevant global object.
    // 2. Let document be global's associated Document.
    auto& document = window.associated_document();

    // 3. If document is not fully active, return a promise rejected with an "InvalidStateError" DOMException.
    if (!document.is_fully_active()) {
        WebIDL::reject_promise(promise, WebIDL::InvalidStateError::create("Document is not fully active"_utf16));
        return;
    }

    // 4. If document is not allowed to use "web-share", return a promise rejected with a "NotAllowedError" DOMException.
    if (!document.is_allowed_to_use_feature(PermissionsPolicy::PolicyControlledFeature::WebShare)) {
        WebIDL::reject_promise(promise, WebIDL::NotAllowedError::create("Sharing is not allowed in this document"_utf16));
        return;
    }

    // 5. If this.[[sharePromise]] is not null, return a promise rejected with an "InvalidStateError" DOMException.
    if (m_share_promise) {
        WebIDL::reject_promise(promise, WebIDL::InvalidStateError::create("A share is already in progress"_utf16));
        return;
    }

    // 6. Let window be relevant global object of this.
    // 7. If window does not have transient activation, return a promise rejected with a "NotAllowedError" DOMException.
    if (!window.has_transient_activation()) {
        WebIDL::reject_promise(promise, WebIDL::NotAllowedError::create("Sharing requires a user gesture"_utf16));
        return;
    }

    // 8. Consume user activation of window.
    window.consume_user_activation();

    // 9. Let base be this's relevant settings object's API base URL.
    // 10. If validate and apply ShareData with data and base returns false, then return a promise rejected with a
    //     TypeError.
    auto details = validate_and_apply_share_data(data, window);
    if (!details.has_value()) {
        WebIDL::reject_promise(promise, WebIDL::SimpleException { WebIDL::SimpleExceptionType::TypeError, "Invalid share data"_utf16 });
        return;
    }

    // 11. If data's url member is present: [...] (done by validate and apply ShareData).

    // 12. Set this.[[sharePromise]] to be a new promise.
    m_share_promise = promise;

    // 13. Return this.[[sharePromise]] and in parallel:
    //     1. If there are no share targets available, queue a global task on the user interaction task source using
    //        global to reject [[sharePromise]] with an "AbortError" DOMException, set [[sharePromise]] to null, and
    //        abort these steps.
    //     2. Present the user with a choice of one or more share targets, selected at the user agent's discretion. The
    //        user MUST be given the option to cancel rather than choosing any of the share targets. Wait for the user's
    //        choice.
    //     3. If the user chose to cancel the share operation, queue a global task on the user interaction task source
    //        using global to reject [[sharePromise]] with an "AbortError" DOMException, set [[sharePromise]] to null,
    //        and abort these steps.
    //     4.-6. Activate the chosen share target, convert data to a format suitable for ingestion into the target, and
    //        transmit the converted data to the target. If an error occurs, [...] reject [[sharePromise]] with a
    //        "DataError" DOMException, set [[sharePromise]] to null, and abort these steps.
    //     7. Once the data has been successfully transmitted to the target, queue a global task on the user interaction
    //        task source using global to resolve [[sharePromise]] with undefined, and set [[sharePromise]] to null.
    // NB: The browser presents the choice and transmits the data; it answers with what came of it.
    Vector<ByteBuffer> blobs;
    if (data.files.has_value()) {
        for (auto const& file : *data.files)
            blobs.append(MUST(ByteBuffer::copy(file->raw_bytes())));
    }
    window.page().zendia_ask_embedder(document.id(), "share"_string, details->serialized(), move(blobs),
        GC::create_function(heap(), GC::captures(GC::Ref(*this)), [](auto& navigator, String const& answer_json) {
            auto& window = navigator->window();
            HTML::queue_global_task(HTML::Task::Source::UserInteraction, HTML::relevant_settings_object(window), GC::create_function(navigator->heap(), GC::captures(navigator, answer_json), [](auto& navigator, auto& answer_json) {
                auto promise = navigator->m_share_promise;
                navigator->m_share_promise = nullptr;
                if (!promise)
                    return;
                HTML::TemporaryExecutionContext execution_context { WebIDL::promise_relevant_settings_object(*promise), HTML::TemporaryExecutionContext::CallbacksEnabled::Yes };
                auto answer = JsonValue::from_string(answer_json);
                auto object = answer.is_error() || !answer.value().is_object() ? JsonObject {} : answer.value().as_object();
                if (object.get_bool("shared"sv).value_or(false)) {
                    WebIDL::resolve_promise(*promise);
                    return;
                }
                auto error = object.get_string("error"sv).value_or("AbortError"_string);
                if (error == "NotAllowedError"sv)
                    WebIDL::reject_promise(*promise, WebIDL::NotAllowedError::create("Sharing is not allowed"_utf16));
                else if (error == "DataError"sv)
                    WebIDL::reject_promise(*promise, WebIDL::DataError::create("The share target could not take the data"_utf16));
                else if (error == "InvalidStateError"sv)
                    WebIDL::reject_promise(*promise, WebIDL::InvalidStateError::create("Document is not fully active"_utf16));
                else
                    WebIDL::reject_promise(*promise, WebIDL::AbortError::create("Share canceled"_utf16));
            }));
        }));
}

// https://html.spec.whatwg.org/multipage/system-state.html#safelisted-scheme
static constexpr Array safelisted_schemes = {
    "bitcoin"sv, "cabal"sv, "dat"sv, "did"sv, "doi"sv, "dweb"sv, "ethereum"sv, "ftp"sv, "ftps"sv, "geo"sv, "im"sv,
    "ipfs"sv, "ipns"sv, "irc"sv, "ircs"sv, "magnet"sv, "mailto"sv, "matrix"sv, "mms"sv, "news"sv, "nntp"sv,
    "openpgp4fpr"sv, "sftp"sv, "sip"sv, "sms"sv, "smsto"sv, "ssb"sv, "ssh"sv, "tel"sv, "urn"sv, "webcal"sv, "wtai"sv,
    "xmpp"sv
};

// https://html.spec.whatwg.org/multipage/system-state.html#normalize-protocol-handler-parameters
static WebIDL::ExceptionOr<JsonObject> normalize_protocol_handler_parameters(Utf16String const& scheme_utf16, Utf16String const& url_utf16, EnvironmentSettingsObject& environment)
{
    auto scheme = scheme_utf16.to_utf8();
    auto url = url_utf16.to_utf8();
    // 1. Set scheme to scheme, converted to ASCII lowercase.
    auto normalized_scheme = scheme.to_ascii_lowercase();

    // 2. If scheme is neither a safelisted scheme nor a string starting with "web+" followed by one or more ASCII lower
    //    alphas, then throw a "SecurityError" DOMException.
    auto is_web_plus = normalized_scheme.starts_with_bytes("web+"sv) && normalized_scheme.bytes().size() > 4
        && all_of(normalized_scheme.bytes_as_string_view().substring_view(4), [](char c) { return is_ascii_lower_alpha(c); });
    if (!is_web_plus && !safelisted_schemes.contains_slow(normalized_scheme.bytes_as_string_view()))
        return WebIDL::SecurityError::create("The scheme can't be handled by a site"_utf16);

    // 3. If url does not contain "%s", then throw a "SyntaxError" DOMException.
    if (!url.contains("%s"sv))
        return WebIDL::SyntaxError::create("The URL has no %s"_utf16);

    // 4. Let urlRecord be the result of encoding-parsing a URL given url, relative to environment.
    auto url_record = DOMURL::parse(url_utf16.utf16_view(), environment.api_base_url());

    // 5. If urlRecord is failure, then throw a "SyntaxError" DOMException.
    if (!url_record.has_value())
        return WebIDL::SyntaxError::create("The URL is not valid"_utf16);

    // 6. If urlRecord's scheme is not an HTTP(S) scheme or urlRecord's origin is not same origin with environment's
    //    origin, then throw a "SecurityError" DOMException.
    if (!url_record->scheme().is_one_of("http"sv, "https"sv) || !url_record->origin().is_same_origin(environment.origin()))
        return WebIDL::SecurityError::create("The URL is not on the page's origin"_utf16);

    // 7. Assert: the result of Is url potentially trustworthy? given urlRecord is "Potentially Trustworthy".
    // 8. Return (scheme, urlRecord).
    JsonObject details;
    details.set("scheme"sv, normalized_scheme);
    details.set("url"sv, url_record->serialize());
    return details;
}

// https://html.spec.whatwg.org/multipage/system-state.html#dom-navigator-registerprotocolhandler
WebIDL::ExceptionOr<void> Navigator::register_protocol_handler(Utf16String const& scheme, Utf16String const& url)
{
    // 1. Let (normalizedScheme, normalizedURLString) be the result of running normalize protocol handler parameters
    //    with scheme, url, and this's relevant settings object.
    auto details = TRY(normalize_protocol_handler_parameters(scheme, url, relevant_settings_object(*m_window)));

    // 2. In parallel: register a protocol handler for normalizedScheme and normalizedURLString. User agents may, within
    //    the constraints described, do whatever they like. A user agent could, for instance, prompt the user and offer
    //    the user the opportunity to add the site to a shortlist of handlers, or make the handlers their default, or
    //    cancel the request.
    // NB: The browser asks the user and keeps the handler.
    auto& document = m_window->associated_document();
    if (document.is_fully_active())
        m_window->page().zendia_ask_embedder(document.id(), "registerProtocolHandler"_string, details.serialized(), {}, GC::create_function(heap(), [](String const&) { }));
    return {};
}

// https://html.spec.whatwg.org/multipage/system-state.html#dom-navigator-unregisterprotocolhandler
WebIDL::ExceptionOr<void> Navigator::unregister_protocol_handler(Utf16String const& scheme, Utf16String const& url)
{
    // 1. Let (normalizedScheme, normalizedURLString) be the result of running normalize protocol handler parameters
    //    with scheme, url, and this's relevant settings object.
    auto details = TRY(normalize_protocol_handler_parameters(scheme, url, relevant_settings_object(*m_window)));

    // 2. In parallel: unregister the handler described by normalizedScheme and normalizedURLString.
    auto& document = m_window->associated_document();
    if (document.is_fully_active())
        m_window->page().zendia_ask_embedder(document.id(), "unregisterProtocolHandler"_string, details.serialized(), {}, GC::create_function(heap(), [](String const&) { }));
    return {};
}

GC::Ref<Keyboard> Navigator::keyboard()
{
    if (!m_keyboard)
        m_keyboard = Keyboard::create(*m_window);
    return *m_keyboard;
}

GC::Ref<WakeLock> Navigator::wake_lock()
{
    if (!m_wake_lock)
        m_wake_lock = WakeLock::create(*m_window);
    return *m_wake_lock;
}

GC::Ref<PermissionsAPI::Permissions> Navigator::permissions()
{
    if (!m_permissions)
        m_permissions = PermissionsAPI::Permissions::create();
    return *m_permissions;
}

Window* web_html_navigator_window(Navigator& navigator)
{
    return &navigator.window();
}

Window* web_html_navigator_window_and_current_window(Navigator& navigator, Window** current_window)
{
    *current_window = &HTML::current_window();
    return &navigator.window();
}

void* web_html_navigator_object(Navigator& navigator, NavigatorObject which)
{
    switch (which) {
    case NavigatorObject::Clipboard:
        return navigator.clipboard().ptr();
    case NavigatorObject::Geolocation:
        return navigator.geolocation().ptr();
    case NavigatorObject::UserActivation:
        return navigator.user_activation().ptr();
    case NavigatorObject::ServiceWorker:
        return navigator.service_worker().ptr();
    case NavigatorObject::MediaCapabilities:
        return navigator.media_capabilities().ptr();
    case NavigatorObject::MediaSession:
        return navigator.media_session().ptr();
    case NavigatorObject::MediaDevices:
        return navigator.media_devices().ptr();
    case NavigatorObject::Credentials:
        return navigator.credentials().ptr();
    case NavigatorObject::Permissions:
        return navigator.permissions().ptr();
    case NavigatorObject::Plugins:
        return navigator.plugins().ptr();
    case NavigatorObject::MimeTypes:
        return navigator.mime_types().ptr();
    case NavigatorObject::BatteryPromise:
        // NB: This is null until getBattery() sets it.
        return navigator.battery_promise().ptr();
    }
    VERIFY_NOT_REACHED();
}

void web_html_navigator_set_battery_promise(Navigator& navigator, WebIDL::Promise* promise)
{
    navigator.set_battery_promise(*promise);
}

bool web_html_navigator_boolean(Navigator& navigator, NavigatorBoolean which)
{
    switch (which) {
    case NavigatorBoolean::PdfViewerEnabled:
        return navigator.pdf_viewer_enabled();
    case NavigatorBoolean::Webdriver:
        return navigator.webdriver();
    }
    VERIFY_NOT_REACHED();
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

StorageAPI::StorageManager* web_html_environment_settings_object_storage_manager(EnvironmentSettingsObject* settings)
{
    return settings->storage_manager().ptr();
}

WebLocks::LockManager* web_html_environment_settings_object_lock_manager(EnvironmentSettingsObject* settings)
{
    return settings->lock_manager().ptr();
}

}
