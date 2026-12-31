/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/LexicalPath.h>
#include <AK/StringBuilder.h>
#include <Hub/Application.h>
#include <Hub/ConnectionFromUI.h>
#include <Hub/HubReplies.h>
#include <Hub/HubRustFFI.h>
#include <Hub/HubServerEndpoint.h>
#include <Hub/Proxies.h>
#include <LibCore/Environment.h>
#include <LibCore/EventLoop.h>
#include <LibHTTP/HeaderList.h>
#include <LibIPC/Decoder.h>
#include <LibIPC/Encoder.h>
#include <LibRequests/Request.h>
#include <LibRequests/RequestClient.h>
#include <LibURL/Parser.h>
#include <LibWebCommon/Loader/UserAgent.h>
#include <LibWebView/AuthenticatorManager.h>
#include <LibWebView/BrowsingSession.h>
#include <LibWebView/CookieJar.h>
#include <LibWebView/CrashReportStore.h>
#include <LibWebView/DefaultBrowser.h>
#include <LibWebView/ExtensionActions.h>
#include <LibWebView/ExtensionMenus.h>
#include <LibWebView/ExtensionPlaces.h>
#include <LibWebView/ExtensionPopup.h>
#include <LibWebView/ExtensionRegistry.h>
#include <LibWebView/ExtensionTabs.h>
#include <LibWebView/GamepadManager.h>
#include <LibWebView/PageHost.h>
#include <LibWebView/PageTranslation.h>
#include <LibWebView/ProcessSnapshot.h>
#include <LibWebView/ReportSubmission.h>
#include <LibWebView/Settings.h>
#include <LibWebView/TabPerformanceMonitor.h>
#include <LibWebView/URL.h>
#include <LibWebView/UpdateCheck.h>
#include <LibWebView/WebCompatReport.h>
#include <LibWebView/WebContentPage.h>
#include <LibWebView/WebUI/ApplicationWebUI.h>

namespace Hub {

// What the UI knows an input event by, while the Hub has it. The event carries it through the view's queue, in place of
// the data about the event that only the UI can hold. Once the event is gone, the UI can let go of that data.
struct InputFromUI final : public Web::BrowserInputData {
    InputFromUI(u64 view_id, u64 input_id)
        : view_id(view_id)
        , input_id(input_id)
    {
    }

    virtual ~InputFromUI() override
    {
        if (auto* ui = ConnectionFromUI::the())
            ui->send<Messages::HubClient::ViewReleaseInput>(view_id, input_id);
    }

    u64 view_id { 0 };
    u64 input_id { 0 };
};

Optional<u64> ConnectionFromUI::input_id_of(Web::BrowserInputData const* browser_data)
{
    if (auto const* input_from_ui = as_if<InputFromUI>(browser_data))
        return input_from_ui->input_id;
    return {};
}

template<typename EventType>
static void enqueue_input_from_ui(View& view, u64 input_id, EventType event)
{
    event.browser_data = make<InputFromUI>(view.view_id(), input_id);
    view.enqueue_input_event(move(event));
}

namespace FFI {

void hub_quit()
{
    Core::EventLoop::current().quit(0);
}

bool hub_view_accepts_input(View const* view)
{
    return view->accepts_input();
}

bool hub_view_has_traversable(View const* view)
{
    return view->has_traversable();
}

void hub_push_view_state(View* view)
{
    view->push_state_to_ui();
}

PreparedClose hub_prepare_close(View* view)
{
    using Close = Function<void()>;
    return {
        .context = new Close(view->prepare_for_close_without_prompting()),
        .finish = [](void* close) { (*static_cast<Close*>(close))(); },
        .destroy = [](void* close) { delete static_cast<Close*>(close); },
    };
}

void hub_close_immediately(View* view)
{
    view->prepare_for_immediate_close();
}

static void append_fields(void* output, IPC::MessageBuffer& buffer)
{
    auto attachments = IPC::release_raw_attachments(buffer.take_attachments());
    hub_append_fields(output, buffer.data().span(), attachments);
}

template<typename... Fields>
static void respond(void* output, Fields const&... fields)
{
    IPC::MessageBuffer buffer;
    IPC::Encoder encoder { buffer };
    auto encode = [&](auto const& field) { MUST(encoder.encode(field)); };
    (encode(fields), ...);
    append_fields(output, buffer);
}

// The Rust endpoint has read the leading scalar arguments. Only the remaining fields and attachments cross
// this boundary. Their owner travels with the message and destroys them even if its view has gone away.
template<typename Arguments>
static bool decode_arguments(ReadonlyBytes bytes, ReadonlySpan<IPC::RawAttachment> raw_attachments, NativeArguments* result)
{
    Queue<IPC::Attachment> attachments;
    for (auto& attachment : IPC::adopt_raw_attachments(raw_attachments))
        attachments.enqueue(move(attachment));
    FixedMemoryStream stream { bytes };
    IPC::Decoder decoder { stream, attachments };
    auto arguments = Arguments::decode(decoder);
    if (arguments.is_error())
        return false;
    *result = {
        .object = new Arguments(arguments.release_value()),
        .destroy = [](void* object) { delete static_cast<Arguments*>(object); },
        .encode = [](void const* object, void* output) {
            IPC::MessageBuffer buffer;
            IPC::Encoder encoder { buffer };
            if (static_cast<Arguments const*>(object)->encode(encoder).is_error())
                return false;
            append_fields(output, buffer);
            return true; },
    };
    return true;
}

#define DEFINE_ARGUMENTS(Type, function)                                                                                 \
    extern "C" bool function(ReadonlyBytes, ReadonlySpan<IPC::RawAttachment>, NativeArguments*);                         \
    extern "C" bool function(ReadonlyBytes bytes, ReadonlySpan<IPC::RawAttachment> attachments, NativeArguments* result) \
    {                                                                                                                    \
        return decode_arguments<Type>(bytes, attachments, result);                                                       \
    }
#include <Hub/HubArguments.h>
#undef DEFINE_ARGUMENTS

void hub_initialize(void* reply)
{
    auto const& options = Application::browser_options();

    InitialState state;
    state.settings_json = Application::settings().serialize_json().serialized().to_byte_string();
    state.user_agent = Application::the().user_agent_string();
    state.navigator_compatibility_mode = Application::the().navigator_compatibility_mode();
    state.scripting_enabled = Application::the().scripting_enabled();
    state.blocks_pop_ups = Application::the().blocks_pop_ups();
    state.devtools_enabled = Application::the().devtools_enabled();
    state.sandbox_is_disabled = options.disable_sandbox == WebView::DisableSandbox::Yes;
    state.gpu_painting_enabled = Application::the().compositor_gpu_painting_enabled();
    state.downloads = ConnectionFromUI::downloads();
    state.urls = options.urls;
    state.raw_urls = options.raw_urls;
    state.new_window = options.new_window;
    state.crash_report_directory = WebView::CrashReportStore::the().directory();
    state.devtools_port = options.devtools_port;
    auto const& profile = Application::profile();
    state.config_directory = profile.paths().config;
    state.data_directory = profile.paths().data;
    state.persists_sessions = Application::the().persists_sessions();
    state.uses_sql_database = options.disable_sql_database == WebView::DisableSQLDatabase::No;
    state.profile_identifier = profile.identifier();
    state.profile_identity = profile.paths().identity;
    state.profile_is_temporary = profile.is_temporary();
    Core::deferred_invoke([] { Application::the().ensure_deferred_helpers_launched(); });
    return respond(reply, state);
}

static Hub::ViewState empty_view_state()
{
    // IPC decodes a URL by parsing its serialization. A default-constructed URL cannot make that round trip.
    Hub::ViewState state;
    state.url = URL::about_blank();
    state.displayed_url = URL::about_blank();
    state.permission_origin = URL::Origin::create_opaque();
    state.zoom_level = 1.0;
    return state;
}

static void create_view_with_container(Hub::NewViewRequest& request, Optional<String> container, void* reply)
{
    Application::the().ensure_compositor_launched();
    auto* view = Application::the().create_view_for_new_tab({
        .is_private = request.is_private,
        .device_pixel_ratio = request.device_pixel_ratio,
        .maximum_frames_per_second = request.maximum_frames_per_second,
        .display_id = request.display_id,
        .high_dynamic_range_headroom = request.high_dynamic_range_headroom,
        .system_theme = move(request.system_theme),
        .screen_rects = move(request.screen_rects),
        .owner_view_id = request.owner_view_id,
        .page_host_id = request.page_host_id,
        .websites_prefer_dark = request.websites_prefer_dark,
        .is_tab = request.is_tab,
        .zendia_container = move(container),
    });
    if (!view) {
        auto state = empty_view_state();
        state.crash_overlay_active = true;
        return respond(reply, static_cast<u64>(0), state);
    }
    return respond(reply, view->view_id(), view->current_state());
}

void hub_create_view(Arguments::CreateView& arguments, void* reply)
{
    create_view_with_container(arguments.request, {}, reply);
}

void hub_zendia_create_view_in_container(Arguments::ZendiaCreateViewInContainer& arguments, void* reply)
{
    auto container = arguments.container.is_empty() ? Optional<String> {} : Optional<String> { move(arguments.container) };
    create_view_with_container(arguments.request, move(container), reply);
}

void hub_view_description(View* view, void* reply)
{
    // NB: The UI can ask about a view that the Hub has let go of already, and must not take the Hub down by that.
    if (!view)
        return respond(reply, empty_view_state());
    return respond(reply, view->current_state());
}

void hub_add_web_ui_page(Arguments::AddWebUiPage& arguments)
{
    auto& [host, title] = arguments;
    WebView::WebUI::add_application_page(move(host), move(title));
}

void hub_send_web_ui_message(u64 web_ui_id, Arguments::SendWebUiMessage& arguments)
{
    auto& [name, data] = arguments;
    if (auto* web_ui = WebView::ApplicationWebUI::find(web_ui_id))
        web_ui->send_to_page(name, data);
}

bool hub_web_ui_consume_user_activation(u64 web_ui_id)
{
    auto* web_ui = WebView::ApplicationWebUI::find(web_ui_id);
    return web_ui && web_ui->consume_user_activation();
}

static Requests::Request* start_request(u64 id, RequestOptions options, URL::URL const& url, HTTP::HeaderList const& headers, ReadonlyBytes body, WebView::IsPrivate is_private)
{
    auto client = WebView::Application::request_server_client(is_private);
    if (client.is_error())
        return nullptr;
    auto cache_mode = options.no_store ? HTTP::CacheMode::NoStore : HTTP::CacheMode::Default;
    auto credentials = options.include_credentials ? HTTP::Cookie::IncludeCredentials::Yes : HTTP::Cookie::IncludeCredentials::No;
    auto request = client.value()->start_request(ByteString(options.method), url, HTTP::Cookie::SameSiteContext::same_site(), headers, body, cache_mode, credentials);
    if (!request)
        return nullptr;
    request->set_buffered_request_finished_callback(
        [id, request = request.ptr(), header = StringView(options.response_header)](u64, Requests::RequestTimingInfo const&, Optional<Requests::NetworkError> const& network_error,
            HTTP::HeaderList const& headers, Optional<u32> code, Optional<String> const&, Requests::CacheState, Core::ImmutableBytes payload) {
            if (auto* ui = ConnectionFromUI::the()) {
                auto value = headers.get(header);
                hub_request_finished(&ui->service(), id, request, {
                                                                      .had_network_error = network_error.has_value(),
                                                                      .has_code = code.has_value(),
                                                                      .code = code.value_or(0),
                                                                      .has_header = value.has_value(),
                                                                      .header = value.has_value() ? value->bytes() : ReadonlyBytes {},
                                                                      .body = payload.bytes(),
                                                                  });
            }
        });
    return request.leak_ref();
}

Requests::Request* hub_fetch_search_suggestions(u64 request_id, Arguments::FetchSearchSuggestions& arguments, RequestOptions options)
{
    auto& [engine_name, query, is_private] = arguments;
    auto engine = Application::settings().find_search_engine_by_name(engine_name);
    if (!engine.has_value())
        return nullptr;
    auto url = engine->suggestions_url_for_query(query);
    if (!url.has_value())
        return nullptr;

    auto headers = HTTP::HeaderList::create();
    headers->set({ "User-Agent"sv, Web::default_user_agent });
    return start_request(request_id, options, *url, headers, {}, is_private);
}

Requests::Request* hub_post_report(u64 request_id, Arguments::PostReport& arguments, RequestOptions options)
{
    auto& [url, headers, body] = arguments;
    if (!WebView::ReportSubmission::is_report_server_url(url))
        return nullptr;
    auto request_headers = HTTP::HeaderList::create();
    for (auto& header : headers) {
        if (hub_is_report_header(header.name.bytes()))
            request_headers->append(move(header));
    }
    return start_request(request_id, options, url, request_headers, body.bytes(), WebView::IsPrivate::No);
}

void hub_stop_request(Requests::Request* request)
{
    request->stop();
}

void hub_release_request(Requests::Request* request)
{
    request->unref();
}

void hub_toggle_devtools_enabled()
{
    if (auto result = Application::the().toggle_devtools_enabled(); result.is_error())
        static_cast<WebView::Application&>(Application::the()).display_error_dialog(MUST(String::formatted("Unable to start DevTools: {}", result.error())));
}

void hub_check_for_updates(Arguments::CheckForUpdates& arguments)
{
    [[maybe_unused]] auto& trigger = arguments.trigger;
#if defined(LADYBIRD_HAS_UPDATE_CHECK)
    if (auto* update_checker = Application::the().update_checker())
        update_checker->check(trigger);
#endif
}

void hub_skip_update_version(Arguments::SkipUpdateVersion& arguments)
{
    [[maybe_unused]] auto& version = arguments.version;
#if defined(LADYBIRD_HAS_UPDATE_CHECK)
    if (auto* update_checker = Application::the().update_checker())
        update_checker->skip_version(version);
#endif
}

void hub_launch_devtools_client()
{
    if (auto result = Application::the().launch_devtools_client(); result.is_error())
        WebView::Application::the().display_error_dialog(MUST(String::formatted("Unable to launch the DevTools client: {}", result.error())));
}

void hub_ui_info_changed(Arguments::UiInfoChanged& arguments)
{
    auto& info = arguments.info;
    Application::the().set_ui_info(move(info));
}

void hub_process_snapshots(void* reply)
{
    auto snapshots = WebView::process_snapshots(Application::process_manager());
    for (auto& snapshot : snapshots) {
        if (snapshot.type == WebView::ProcessType::Browser)
            snapshot.type = WebView::ProcessType::Hub;
    }
    return respond(reply, snapshots);
}

bool hub_terminate_process(u64 child_id)
{
    return WebView::end_process(Application::process_manager(), child_id);
}

bool hub_view_needs_beforeunload_check(View const* view)
{
    return view->needs_beforeunload_check();
}

void hub_view_session_history_traversal_items(View* view, i32 direction, void* reply)
{
    if (view)
        return respond(reply, view->session_history_traversal_items(direction));
    return respond(reply, Vector<WebView::ViewImplementation::SessionHistoryTraversalItem> {});
}

void hub_view_session_history_snapshot(View* view, void* reply)
{
    if (view)
        return respond(reply, Optional<WebView::SessionHistorySnapshot> { view->session_history_snapshot() });
    return respond(reply, Optional<WebView::SessionHistorySnapshot> {});
}

bool hub_view_restore_session_history_from_snapshot(View* view, Arguments::ViewRestoreSessionHistoryFromSnapshot& arguments)
{
    auto& snapshot = arguments.snapshot;
    return view && !view->restore_session_history_from_snapshot(move(snapshot)).is_error();
}

bool hub_view_keep_state_for_discarding(View* view, u64* id)
{
    auto state = view->keep_state_for_discarding();
    if (!state.has_value())
        return false;
    *id = *state;
    return true;
}

void hub_view_decline_discard(View* view)
{
    view->did_decline_discard();
}

void hub_view_unload_by_user_check(View* view, void* reply)
{
    if (!view)
        return respond(reply, Optional<Vector<u64>> {});
    return respond(reply, view->other_tabs_to_unload_by_user(MonotonicTime::now()));
}

void hub_forget_state_of_discarded_tab(u64 discarded_tab_state_id)
{
    WebView::ViewImplementation::forget_state_of_discarded_tab(discarded_tab_state_id);
}

void hub_release_held_source_of_navigation(Arguments::ReleaseHeldSourceOfNavigation& arguments)
{
    auto& navigation_id = arguments.navigation_id;
    WebView::WebContentPage::release_held_source_of_navigation(navigation_id);
}

size_t hub_current_history_step_index(View const* view)
{
    return view->traversable().effective_current_session_history_step_index();
}

bool hub_history_step(View const* view, size_t index, i32* step)
{
    auto steps = view->traversable().session_history().used_steps();
    if (index >= steps.size())
        return false;
    *step = steps[index];
    return true;
}

bool hub_view_look_up_selected_text_at(View* view, Arguments::ViewLookUpSelectedTextAt& arguments)
{
    auto& position = arguments.position;
    return view && view->look_up_selected_text_at(position);
}

void hub_view_page_description(View* view, void* reply)
{
    if (!view)
        return respond(reply, URL::about_blank(), String {}, Gfx::IntSize {}, 1.0, 1.0);
    auto page = WebView::WebCompatReport::describe_page(*view);
    return respond(reply, page.url, page.user_agent, page.viewport_size, page.device_pixel_ratio, page.zoom_level);
}

void hub_view_load_navigation(View* view, Arguments::ViewLoadNavigation& arguments)
{
    auto& navigation = arguments.navigation;
    if (view)
        view->load(move(navigation));
    else
        WebView::WebContentPage::release_held_source_of_navigation(navigation.navigation_id);
}

void hub_view_translate_to(View* view, Arguments::ViewTranslateTo& arguments)
{
    auto& target_language = arguments.target_language;
    view->page_translation().translate_to(target_language);
}

void hub_view_show_original(View* view)
{
    view->page_translation().show_original();
}

void hub_view_download_translation_languages(View* view, Arguments::ViewDownloadTranslationLanguages& arguments)
{
    auto& target_language = arguments.target_language;
    view->page_translation().download_languages_for(target_language);
}

void hub_view_prefer_higher_quality_translation(View* view, bool prefers_higher_quality)
{
    view->page_translation().prefer_higher_quality_models(prefers_higher_quality);
}

void hub_view_download_url(View* view, Arguments::ViewDownloadUrl& arguments)
{
    auto& [url, prompt_for_path, image_mime_type] = arguments;
    view->download_url(url, prompt_for_path ? WebView::ViewImplementation::PromptForPath::Yes : WebView::ViewImplementation::PromptForPath::No, image_mime_type);
}

void hub_view_click_extension_menu_item(View* view, u64 item_id, u32 modifiers)
{
    WebView::ExtensionMenus::click(*view, item_id, modifiers);
}

void hub_view_authentication_closed(View* view, u64 request_id, Arguments::ViewAuthenticationClosed& arguments)
{
    if (arguments.username.has_value())
        view->authentication_closed(request_id, WebView::AuthenticationStore::Credentials { arguments.username->to_byte_string(), arguments.password.to_byte_string() });
    else
        view->authentication_closed(request_id, {});
}

void hub_view_save_screenshot(View* view, Arguments::ViewSaveScreenshot& arguments)
{
    auto& bitmap = arguments.bitmap;
    if (bitmap.is_valid())
        view->save_screenshot(*bitmap.bitmap());
}

void hub_view_request_selected_text(View* view, u64 request_id)
{
    auto view_id = view->view_id();
    auto promise = view->selected_text();
    promise->when_resolved([view_id, request_id](ByteString& text) {
        if (auto* ui = ConnectionFromUI::the())
            ui->send<Messages::HubClient::ViewSelectedText>(view_id, request_id, text);
    });
    promise->when_rejected([view_id, request_id](Error const&) {
        if (auto* ui = ConnectionFromUI::the())
            ui->send<Messages::HubClient::ViewSelectedText>(view_id, request_id, Optional<ByteString> {});
    });
}

void hub_view_request_close_preflight(View* view, u64 request_id)
{
    auto view_id = view->view_id();
    // NB: A page that nothing would ask in is not waited for: a busy one held up the closing of its window.
    if (!view->needs_beforeunload_check()) {
        if (auto* ui = ConnectionFromUI::the())
            ui->send<Messages::HubClient::ViewClosePreflightFinished>(view_id, request_id, true);
        return;
    }
    view->request_close_preflight([view_id, request_id](bool may_close) {
        if (auto* ui = ConnectionFromUI::the())
            ui->send<Messages::HubClient::ViewClosePreflightFinished>(view_id, request_id, may_close);
    });
}

void hub_view_request_page_dumps(View* view, u64 request_id)
{
    auto view_id = view->view_id();
    auto promise = WebView::WebCompatReport::request_page_dumps(*view);
    promise->when_resolved([view_id, request_id](String& dumps) {
        if (auto* ui = ConnectionFromUI::the())
            ui->send<Messages::HubClient::ViewPageDumps>(view_id, request_id, dumps);
    });
    promise->when_rejected([view_id, request_id](Error const&) {
        if (auto* ui = ConnectionFromUI::the())
            ui->send<Messages::HubClient::ViewPageDumps>(view_id, request_id, Optional<String> {});
    });
}

void hub_request_platform_features_description(u64 request_id)
{
    if (auto* ui = ConnectionFromUI::the())
        ui->send<Messages::HubClient::PlatformFeaturesDescription>(request_id, Application::the().describe_platform_features_for_report({}));
}

void hub_extension_command_activated(View* view, Arguments::ExtensionCommandActivated& arguments)
{
    WebView::ExtensionActions::dispatch_command(*view, arguments.shortcut);
}

void hub_extension_action_clicked(View* view, Arguments::ExtensionActionClicked& arguments)
{
    auto& [extension_id, sidebar] = arguments;
    if (auto result = sidebar ? WebView::ExtensionActions::toggle_sidebar(*view, extension_id) : WebView::ExtensionActions::click(*view, extension_id); result.is_error())
        dbgln("Hub: Unable to run the toolbar button of the extension {}: {}", extension_id, result.error());
}

void hub_extension_button_menu_items(View* view, Arguments::ExtensionButtonMenuItems& arguments, void* reply)
{
    if (!view)
        return respond(reply, Vector<WebView::ExtensionMenu> {});
    return respond(reply, WebView::ExtensionMenus::button_menu_for(*view, arguments.extension_id));
}

void hub_open_extension_options_page(View* view, Arguments::OpenExtensionOptionsPage& arguments)
{
    auto& extension_id = arguments.extension_id;
    if (auto result = WebView::ExtensionActions::open_options_page(*view, extension_id); result.is_error())
        dbgln("Hub: Unable to open the options page of the extension {}: {}", extension_id, result.error());
}

void hub_extension_popup_did_show(u64 view_id)
{
    if (auto* popup = Application::the().extension_popup_with_view(view_id))
        popup->view().set_accepts_input(true);
}

void hub_extension_popup_dismissed(u64 view_id)
{
    if (auto* popup = Application::the().extension_popup_with_view(view_id))
        Application::the().close_extension_popup(popup->owner_view_id());
}

void hub_install_extension_from_file(Arguments::InstallExtensionFromFile& arguments)
{
    auto& path = arguments.path;
    Application::the().begin_extension_install(path);
}

void hub_notification_shown(u64 id)
{
    if (auto* backend = NotificationBackendInUI::the(); backend && backend->on_shown)
        backend->on_shown(id);
}

void hub_notification_failed(u64 id)
{
    if (auto* backend = NotificationBackendInUI::the(); backend && backend->on_failed)
        backend->on_failed(id);
}

void hub_notification_clicked(u64 id)
{
    if (auto* backend = NotificationBackendInUI::the(); backend && backend->on_clicked)
        backend->on_clicked(id);
}

void hub_notification_closed(u64 id, bool by_user)
{
    if (auto* backend = NotificationBackendInUI::the(); backend && backend->on_closed)
        backend->on_closed(id, by_user ? WebView::NotificationBackend::ByUser::Yes : WebView::NotificationBackend::ByUser::No);
}

void hub_media_session_action(Arguments::MediaSessionAction& arguments)
{
    auto& [action, seek_offset, seek_time, fast_seek] = arguments;
    Application::the().media_session_coordinator().handle_action(action, seek_offset, seek_time, fast_seek);
}

void hub_geolocation_position(GeolocationProviderInUI::Callbacks* callbacks, Arguments::GeolocationPosition& arguments)
{
    callbacks->on_success(move(arguments.coordinates));
}

void hub_geolocation_error(GeolocationProviderInUI::Callbacks* callbacks, Arguments::GeolocationError& arguments)
{
    callbacks->on_error(move(arguments.error));
}

void hub_geolocation_authorization_changed(Arguments::GeolocationAuthorizationChanged& arguments)
{
    auto& authorization = arguments.authorization;
    if (auto* provider = GeolocationProviderInUI::the())
        provider->did_change_authorization(authorization);
}

void hub_default_browser_status_changed(Arguments::DefaultBrowserStatusChanged& arguments)
{
    auto& status = arguments.status;
    Application::the().default_browser().did_read_status(status);
}

void hub_gamepad_connected(Arguments::GamepadConnected& arguments)
{
    auto& [description, state] = arguments;
    if (auto* source = GamepadSourceInUI::the(); source && source->on_gamepad_connected)
        source->on_gamepad_connected(move(description), move(state));
}

void hub_gamepad_disconnected(u32 handle)
{
    if (auto* source = GamepadSourceInUI::the(); source && source->on_gamepad_disconnected)
        source->on_gamepad_disconnected(handle);
}

void hub_gamepad_states_changed(Arguments::GamepadStatesChanged& arguments)
{
    auto& states = arguments.states;
    if (auto* source = GamepadSourceInUI::the(); source && source->on_gamepad_states_changed)
        source->on_gamepad_states_changed(move(states));
}

void hub_system_time_zone_changed()
{
    WebView::WebContentClient::for_each_client([](WebView::WebContentClient& client) {
        client.async_system_time_zone_changed();
        return IterationDecision::Continue;
    });
}

void hub_translator_languages_changed()
{
    if (auto* translator = TranslatorInUI::the(); translator && translator->on_languages_changed)
        translator->on_languages_changed();
}

void hub_window_did_report(Arguments::WindowDidReport& arguments)
{
    auto& report = arguments.report;
    (void)WebView::ExtensionTabs::window_did_report(report);
}

void hub_window_request_done(u64 request_id, Arguments::WindowRequestDone& arguments)
{
    auto& [error, window_key] = arguments;
    WebView::ExtensionTabs::window_request_done(request_id, move(error), window_key);
}

void hub_update_settings(u64 change_id, Arguments::UpdateSettings& arguments)
{
    auto& changes_json = arguments.changes_json;
    auto changes = JsonValue::from_string(changes_json);
    if (changes.is_error() || !changes.value().is_object())
        return;

    // NB: This process owns the settings, so what the UI did not change stays as it is here, however old its copy is.
    auto settings = Application::settings().serialize_json();
    WebView::Settings::apply_changes(settings.as_object(), changes.value().as_object());
    hub_applying_settings(&ConnectionFromUI::the()->service(), change_id);
    Application::settings().replace_with_json(settings, WebView::Settings::PersistChange::Yes);
}

void hub_set_private_force_dark_for_host(Arguments::SetPrivateForceDarkForHost& arguments)
{
    auto& [host, enabled] = arguments;
    if (enabled.has_value())
        Application::settings().set_force_dark_for_host(host, *enabled, WebView::IsPrivate::Yes);
    else
        Application::settings().reset_private_force_dark_for_host(host);
}

void hub_release_backing_store(u64 page_id, i32 bitmap_id)
{
    // NB: A page can outlive its view, and a view can stop showing a page, so this goes by the page.
    Web::PageId id { page_id };
    auto client = WebView::WebContentClient::client_for_compositor_context_id(Web::compositor_context_id_for_page(id));
    if (!client.has_value())
        return;
    if (auto* page = client->page(id))
        page->release_presented_bitmap(bitmap_id);
}

void hub_did_refresh_display(u64 display_id, Arguments::DidRefreshDisplay& arguments)
{
    WebView::Application::the().notify_compositor_display_refreshed(display_id, arguments.refresh_time, arguments.refresh_interval);
}

void hub_view_enqueue_key_event(View* view, u64 input_id, Arguments::ViewEnqueueKeyEvent& arguments)
{
    auto& event = arguments.event;
    enqueue_input_from_ui(*view, input_id, move(event));
}

void hub_view_enqueue_mouse_event(View* view, u64 input_id, Arguments::ViewEnqueueMouseEvent& arguments)
{
    auto& event = arguments.event;
    enqueue_input_from_ui(*view, input_id, move(event));
}

void hub_view_enqueue_drag_event(View* view, u64 input_id, Arguments::ViewEnqueueDragEvent& arguments)
{
    auto& event = arguments.event;
    enqueue_input_from_ui(*view, input_id, move(event));
}

void hub_view_enqueue_pinch_event(View* view, Arguments::ViewEnqueuePinchEvent& arguments)
{
    auto& event = arguments.event;
    view->enqueue_input_event(move(event));
}

void hub_view_load(View* view, Arguments::ViewLoad& arguments)
{
    auto& [url, history_behavior] = arguments;

    // WebDriver starts the UI with about:blank. The new tab already has its initial blank document,
    // and a second navigation can still be committing when WebDriver navigates the tab.
    if (Application::browser_options().webdriver_browser_endpoint.has_value() && url == URL::about_blank()) {
        if (auto* ui = ConnectionFromUI::the(); ui && !hub_ui_ready(&ui->service()))
            return;
    }

    if (!url.has_value())
        url = Application::extension_registry().new_tab_page_url(view->is_private(), Application::settings().new_tab_page_url());
    view->load_from_browser_ui(*url, history_behavior);
}

void hub_view_check_single_word_search(View* view, u64 lookup_id, Arguments::ViewCheckSingleWordSearch& arguments)
{
    WebView::check_single_word_search(arguments.input, view->session(), [view_id = view->view_id(), lookup_id](URL::URL url) {
        if (auto* ui = ConnectionFromUI::the())
            ui->send<Messages::HubClient::ViewSingleWordHostResolved>(view_id, lookup_id, url);
    });
}

void hub_page_host_create(u64 page_host_id)
{
    WebView::PageHost::create(page_host_id,
        {
            .on_remote_layer_change = [page_host_id](Compositing::RemoteLayerHostHandle host_handle) {
                if (auto* ui = ConnectionFromUI::the())
                    ui->send<Messages::HubClient::PageHostSetRemoteLayer>(page_host_id, host_handle); },
            .on_synchronized_resize_frame_held = [page_host_id](u64 token) {
                if (auto* ui = ConnectionFromUI::the())
                    hub_resize_frame_held(&ui->service(), page_host_id, token); },
            .on_synchronized_resize_committed = [page_host_id](u64 token) {
                if (auto* ui = ConnectionFromUI::the())
                    hub_resize_committed(&ui->service(), page_host_id, token); },
        });
}

void hub_page_host_destroy(u64 page_host_id)
{
    WebView::PageHost::destroy(page_host_id);
}

void hub_page_host_show_view(u64 page_host_id, View* view)
{
    if (auto* page_host = WebView::PageHost::find(page_host_id))
        page_host->show_view(view);
}

void hub_page_host_begin_synchronized_resize(u64 page_host_id, u64 token)
{
    if (auto* page_host = WebView::PageHost::find(page_host_id))
        page_host->begin_synchronized_resize(token);
}

bool hub_page_host_await_synchronized_resize_frame(u64 page_host_id, u64 token, i32 width, i32 height)
{
    auto* page_host = WebView::PageHost::find(page_host_id);
    if (!page_host)
        return false;
    page_host->await_synchronized_resize_frame(token, { width, height });
    return true;
}

bool hub_page_host_commit_synchronized_resize(u64 page_host_id, u64 token)
{
    auto* page_host = WebView::PageHost::find(page_host_id);
    if (!page_host)
        return false;
    page_host->commit_synchronized_resize(token);
    return true;
}

void hub_view_set_page_host(View* view, u64 const* page_host_id)
{
    auto* page_host = page_host_id ? WebView::PageHost::find(*page_host_id) : nullptr;
    if (page_host)
        page_host->add_view(*view);
    else if (auto* current_page_host = view->page_host())
        current_page_host->remove_view(*view);
}

void hub_view_take_frame_snapshot(View* view, u64 request_id)
{
    auto view_id = view->view_id();
    view->take_frame_snapshot([view_id, request_id](Optional<Gfx::ShareableBitmap> snapshot) {
        if (auto* ui = ConnectionFromUI::the())
            ui->send<Messages::HubClient::ViewDidTakeFrameSnapshot>(view_id, request_id, move(snapshot));
    });
}

void hub_view_paste(View* view, Arguments::ViewPaste& arguments)
{
    auto& paste_mode = arguments.paste_mode;
    view->paste_from_clipboard(paste_mode);
}

void hub_view_dump_gc_graph(View* view)
{
    auto gc_graph_path = view->dump_gc_graph();
    if (gc_graph_path.is_error()) {
        warnln("\033[31;1mFailed to dump GC graph: {}\033[0m", gc_graph_path.error());
        return;
    }
    warnln("\033[33;1mDumped GC graph into {}\033[0m", gc_graph_path.value());
    if (auto source_dir = Core::Environment::get("LADYBIRD_SOURCE_DIR"sv); source_dir.has_value())
        warnln("\033[33;1mGC graph explorer: file://{}/Meta/gc-heap-explorer.html?script=file://{}\033[0m", *source_dir, gc_graph_path.value());
}

static View* find_zendia_view(u64 view_id)
{
    return View::find_live_hub_view(view_id);
}

void hub_view_embedder_message(View* view, u64 request_id, Arguments::ViewEmbedderMessage& arguments)
{
    view->deliver_embedder_message(request_id, move(arguments.world), move(arguments.script));
}

void hub_connect_embedder_channel(Arguments::ConnectEmbedderChannel& arguments)
{
    if (arguments.name == "extensions"sv) {
#if defined(AK_OS_WINDOWS)
        auto attachment = arguments.socket.take_attachment();
        if (attachment.is_socket())
            Application::the().connect_extension_bridge(attachment.release_socket().release());
#else
        Application::the().connect_extension_bridge(arguments.socket.take_fd());
#endif
    }
}

void hub_zendia_set_download_offers(bool enabled)
{
    if (!enabled) {
        Application::the().set_zendia_download_offers_enabled(false);
        return;
    }

    Application::the().set_zendia_download_offers_enabled(true, [](u64 offer_id, WebView::Application::ZendiaDownloadOffer const& offer) {
        if (auto* ui = ConnectionFromUI::the()) {
            ui->send<Messages::HubClient::ZendiaDownloadOffered>(
                offer_id,
                offer.view_id,
                offer.url,
                offer.method,
                offer.referrer,
                offer.suggested_filename,
                offer.total_size,
                offer.mime_type,
                offer.is_private,
                offer.cookie_header,
                offer.user_agent);
        }
    });
}

void hub_zendia_answer_download_offer(u64 offer_id, bool taken)
{
    Application::the().answer_zendia_download_offer(offer_id, taken);
}

void hub_zendia_start_page_download(Arguments::ZendiaStartPageDownload& arguments)
{
    auto& [view_id, url, destination] = arguments;
    auto is_private = WebView::IsPrivate::No;
    if (view_id.has_value()) {
        if (auto* view = find_zendia_view(*view_id))
            is_private = view->is_private();
    }

    if (destination.has_value() && !destination->is_empty()) {
        Application::the().file_downloader().download_file(
            is_private,
            url,
            LexicalPath { *destination },
            WebView::FileDownloader::MayReplaceDestination::Yes);
        return;
    }

    auto suggested_filename = url.has_an_opaque_path() ? ByteString {} : url.basename();
    if (auto download_path = Application::the().default_path_for_downloaded_file(suggested_filename); !download_path.is_error())
        Application::the().file_downloader().download_file(is_private, url, download_path.release_value(), WebView::FileDownloader::MayReplaceDestination::No);
}

static void append_netscape_field(StringBuilder& builder, StringView value)
{
    for (auto ch : value) {
        if (ch == '\t' || ch == '\r' || ch == '\n')
            builder.append(' ');
        else
            builder.append(ch);
    }
}

void hub_zendia_cookies_for_url(Arguments::ZendiaCookiesForUrl& arguments, void* reply)
{
    auto& [view_id, url] = arguments;
    WebView::CookieJar* cookie_jar = nullptr;
    if (view_id.has_value()) {
        if (auto* view = find_zendia_view(*view_id))
            cookie_jar = view->session().cookie_jar.ptr();
    }
    if (!cookie_jar)
        cookie_jar = Application::the().default_cookie_jar();
    if (!cookie_jar)
        return respond(reply, String {}, String {});

    auto cookie_header = cookie_jar->get_cookie(url, HTTP::Cookie::Source::Http, {}, HTTP::Cookie::SameSiteContext::same_site());

    StringBuilder netscape;
    netscape.append("# Netscape HTTP Cookie File\n"sv);
    for (auto const& cookie : cookie_jar->get_all_cookies_webdriver(url)) {
        if (!cookie.host_only && !cookie.domain.starts_with('.'))
            netscape.append('.');
        append_netscape_field(netscape, cookie.domain);
        netscape.append('\t');
        netscape.append(cookie.host_only ? "FALSE\t"sv : "TRUE\t"sv);
        append_netscape_field(netscape, cookie.path.is_empty() ? "/"sv : cookie.path.bytes_as_string_view());
        netscape.append('\t');
        netscape.append(cookie.secure ? "TRUE\t"sv : "FALSE\t"sv);
        auto expiry = cookie.persistent ? max<i64>(0, cookie.expiry_time.seconds_since_epoch()) : 0;
        netscape.appendff("{}\t", expiry);
        append_netscape_field(netscape, cookie.name);
        netscape.append('\t');
        append_netscape_field(netscape, cookie.value);
        netscape.append('\n');
    }

    return respond(reply, move(cookie_header), MUST(netscape.to_string()));
}

void hub_zendia_take_screenshot(u64 view_id, u64 request_id, Arguments::ZendiaTakeScreenshot& arguments)
{
    auto* view = find_zendia_view(view_id);
    if (!view) {
        if (auto* ui = ConnectionFromUI::the())
            ui->send<Messages::HubClient::ZendiaScreenshotTaken>(view_id, request_id, Optional<Gfx::ShareableBitmap> {});
        return;
    }
    view->take_screenshot_bitmap(arguments.screenshot_type)
        ->when_resolved([view_id, request_id](NonnullRefPtr<Gfx::Bitmap> const& bitmap) {
            if (auto* ui = ConnectionFromUI::the())
                ui->send<Messages::HubClient::ZendiaScreenshotTaken>(view_id, request_id, bitmap->to_shareable_bitmap());
        })
        .when_rejected([view_id, request_id](auto const&) {
            if (auto* ui = ConnectionFromUI::the())
                ui->send<Messages::HubClient::ZendiaScreenshotTaken>(view_id, request_id, Optional<Gfx::ShareableBitmap> {});
        });
}

void hub_zendia_capture_page(u64 view_id, u64 request_id, Arguments::ZendiaCapturePage& arguments)
{
    auto answer = [view_id, request_id](WebView::ViewImplementation::PageCapture capture) {
        if (auto* ui = ConnectionFromUI::the())
            ui->send<Messages::HubClient::ZendiaPageCaptured>(view_id, request_id, move(capture.bitmap), move(capture.document));
    };
    auto* view = find_zendia_view(view_id);
    if (!view)
        return answer({});
    auto& [format, from_the_viewport, area, sheets, grayscale, device_pixels_per_unit] = arguments;
    view->capture_page({ format, move(sheets), grayscale, device_pixels_per_unit }, from_the_viewport, area, move(answer));
}

void hub_zendia_site_data_info(Arguments::ZendiaSiteDataInfo& arguments, void* reply)
{
    auto& url = arguments.url;
    if (!url.host().has_value())
        return respond(reply, String {}, false, false, static_cast<u64>(0));
    auto base_domain = url.host()->registrable_domain();
    if (!base_domain.has_value())
        base_domain = MUST(String::from_utf8(url.serialized_host()));
    auto usage = Application::the().clear_site_data(*base_domain, true);
    return respond(reply, *base_domain, usage.has_cookies, usage.has_storage, usage.storage_bytes);
}

void hub_zendia_clear_site_data(Arguments::ZendiaClearSiteData& arguments)
{
    Application::the().clear_site_data(arguments.base_domain);
}

void hub_zendia_engine_settings(void* reply)
{
    return respond(reply, Application::settings().serialize_json().serialized());
}

void hub_zendia_set_engine_setting(Arguments::ZendiaSetEngineSetting& arguments)
{
    auto& [name, value_json] = arguments;
    auto parsed = JsonValue::from_string(value_json);
    if (parsed.is_error())
        return;
    auto value = parsed.release_value();
    auto& settings = Application::settings();

    if (name == "dnsSettings"sv) {
        settings.set_dns_settings(WebView::Settings::parse_dns_settings(value));
    } else if (name == "globalPrivacyControl"sv && value.is_bool()) {
        settings.set_global_privacy_control(value.as_bool() ? WebView::GlobalPrivacyControl::Yes : WebView::GlobalPrivacyControl::No);
    } else if (name == "contentBlockerEnabled"sv && value.is_bool()) {
        settings.set_content_blocker_enabled(value.as_bool());
    } else if (name == "contentBlockerEnabledForSite"sv && value.is_object()) {
        auto site = value.as_object().get_string("site"sv);
        auto enabled = value.as_object().get_bool("enabled"sv);
        if (site.has_value() && enabled.has_value())
            (void)settings.set_content_blocker_enabled_for_site(*site, *enabled);
    }
}

void hub_zendia_estimate_browsing_data(u64 request_id, i64 since_ms)
{
    auto since = since_ms > 0 ? UnixDateTime::from_milliseconds_since_epoch(since_ms) : UnixDateTime::earliest();
    Application::the().estimate_browsing_data_size_accessed_since(since)->when_resolved([request_id](WebView::Application::BrowsingDataSizes const& sizes) {
        JsonObject result;
        result.set("cacheSizeSinceRequestedTime"sv, sizes.cache_size_since_requested_time);
        result.set("totalCacheSize"sv, sizes.total_cache_size);
        result.set("siteDataSizeSinceRequestedTime"sv, sizes.site_data_size_since_requested_time);
        result.set("totalSiteDataSize"sv, sizes.total_site_data_size);
        if (auto* ui = ConnectionFromUI::the())
            ui->send<Messages::HubClient::ZendiaBrowsingDataEstimated>(request_id, result.serialized());
    });
}

void hub_zendia_clear_browsing_data(u64 request_id, Arguments::ZendiaClearBrowsingData& arguments)
{
    auto parsed = JsonValue::from_string(arguments.options_json);
    if (parsed.is_error() || !parsed.value().is_object()) {
        if (auto* ui = ConnectionFromUI::the())
            ui->send<Messages::HubClient::ZendiaBrowsingDataCleared>(request_id, false);
        return;
    }
    auto const& options = parsed.value().as_object();
    using Delete = WebView::Application::ClearBrowsingDataOptions::Delete;
    auto flag = [&](StringView key) { return options.get_bool(key).value_or(false) ? Delete::Yes : Delete::No; };

    WebView::Application::ClearBrowsingDataOptions clear_options;
    if (auto since = options.get_integer<i64>("since"sv); since.has_value() && *since > 0)
        clear_options.since = UnixDateTime::from_milliseconds_since_epoch(*since);
    clear_options.delete_cached_files = flag("cachedFiles"sv);
    clear_options.delete_history = flag("history"sv);
    clear_options.delete_download_history = flag("downloadHistory"sv);
    clear_options.delete_site_data = flag("siteData"sv);

    Application::the().clear_browsing_data(clear_options)
        ->when_resolved([request_id](Empty) {
            if (auto* ui = ConnectionFromUI::the())
                ui->send<Messages::HubClient::ZendiaBrowsingDataCleared>(request_id, true);
        })
        .when_rejected([request_id](Error const&) {
            if (auto* ui = ConnectionFromUI::the())
                ui->send<Messages::HubClient::ZendiaBrowsingDataCleared>(request_id, false);
        });
}

void hub_zendia_watch_network(u64 view_id, bool enabled)
{
    auto* view = find_zendia_view(view_id);
    if (!view)
        return;
    if (enabled) {
        view->on_zendia_network_event = [view_id](String const& event_json) {
            if (auto* ui = ConnectionFromUI::the())
                ui->send<Messages::HubClient::ZendiaNetworkEvent>(view_id, event_json);
        };
        view->on_zendia_network_body = [view_id](u64 request_id, ByteBuffer const& data) {
            if (auto* ui = ConnectionFromUI::the())
                ui->send<Messages::HubClient::ZendiaNetworkBody>(view_id, request_id, data);
        };
    } else {
        view->on_zendia_network_event = nullptr;
        view->on_zendia_network_body = nullptr;
    }
    view->set_zendia_network_watch(enabled);
}

void hub_zendia_import_cookies(Arguments::ZendiaImportCookies& arguments, void* reply)
{
    return respond(reply, Application::the().zendia_import_cookies(arguments.cookies_json));
}

static void zendia_send_passkeys(u64 request_id, Optional<bool> removed)
{
    auto& manager = WebView::AuthenticatorManager::the();
    auto stored_passkeys = manager.platform_passkeys();
    JsonArray passkeys;
    for (auto const& passkey : stored_passkeys.has_value() ? stored_passkeys->span() : ReadonlySpan<WebView::AuthenticatorManager::StoredPasskey> {}) {
        JsonObject entry;
        entry.set("id"sv, passkey.id);
        entry.set("site"sv, passkey.rp_id);
        entry.set("account"sv, passkey.account.to_utf8());
        if (passkey.creation_time.has_value())
            entry.set("created"sv, passkey.creation_time->milliseconds_since_epoch());
        if (passkey.last_used_time.has_value())
            entry.set("lastUsed"sv, passkey.last_used_time->milliseconds_since_epoch());
        passkeys.must_append(move(entry));
    }
    JsonObject data;
    data.set("available"sv, manager.has_platform_passkeys());
    data.set("failed"sv, !stored_passkeys.has_value());
    data.set("passkeys"sv, move(passkeys));
    if (removed.has_value())
        data.set("removed"sv, *removed);
    if (auto* ui = ConnectionFromUI::the())
        ui->send<Messages::HubClient::ZendiaPasskeysLoaded>(request_id, data.serialized());
}

void hub_zendia_load_passkeys(u64 request_id)
{
    WebView::AuthenticatorManager::the().open_platform_passkeys([request_id] {
        zendia_send_passkeys(request_id, {});
    });
}

void hub_zendia_remove_passkey(u64 request_id, Arguments::ZendiaRemovePasskey& arguments)
{
    WebView::AuthenticatorManager::the().open_platform_passkeys([request_id, id = move(arguments.id)] {
        auto removed = WebView::AuthenticatorManager::the().remove_platform_passkey(id);
        zendia_send_passkeys(request_id, removed);
    });
}

void hub_zendia_answer_http_auth(u64 view_id, u64 answer_id, Arguments::ZendiaAnswerHttpAuth& arguments)
{
    if (auto* view = find_zendia_view(view_id))
        view->did_get_http_auth(answer_id, move(arguments.answer_json));
}

void hub_zendia_view_media_session_action(u64 view_id, Arguments::ZendiaViewMediaSessionAction& arguments)
{
    auto& [action, seek_offset, seek_time, fast_seek] = arguments;
    Application::the().media_session_coordinator().handle_action_for_view(view_id, action, seek_offset, seek_time, fast_seek);
}

void hub_zendia_answer_page_request(u64 view_id, u64 answer_id, Arguments::ZendiaAnswerPageRequest& arguments)
{
    if (auto* view = find_zendia_view(view_id))
        view->did_answer_page_request(answer_id, move(arguments.answer_json));
}

void hub_zendia_set_protocol_handlers(Arguments::ZendiaSetProtocolHandlers& arguments)
{
    Application::the().zendia_set_protocol_handlers(arguments.handlers_json);
}

void hub_zendia_set_storage_access_grants(Arguments::ZendiaSetStorageAccessGrants& arguments)
{
    Application::the().zendia_set_storage_access_grants(arguments.grants_json);
}

void hub_zendia_set_display_source(u64 view_id, Arguments::ZendiaSetDisplaySource& arguments)
{
#if !defined(AK_OS_WINDOWS)
    if (auto* view = find_zendia_view(view_id))
        view->zendia_set_display_source(arguments.pipewire_remote.take_fd(), arguments.node_id);
#else
    (void)view_id;
    (void)arguments;
#endif
}

void hub_zendia_set_display_source_target(u64 view_id, Arguments::ZendiaSetDisplaySourceTarget& arguments)
{
    if (auto* view = find_zendia_view(view_id))
        view->zendia_set_display_source_target(move(arguments.target_id));
}

void hub_zendia_clear_display_source(u64 view_id)
{
    if (auto* view = find_zendia_view(view_id))
        view->zendia_clear_display_source();
}

void hub_zendia_set_camera_portal_fd(Arguments::ZendiaSetCameraPortalFd& arguments)
{
#if !defined(AK_OS_WINDOWS)
    WebView::WebContentClient::zendia_set_camera_portal_fd(arguments.pipewire_remote.take_fd());
#else
    (void)arguments;
#endif
}

void hub_zendia_set_capture_muted(u64 view_id, bool is_camera, bool muted)
{
    if (auto* view = find_zendia_view(view_id))
        view->zendia_set_capture_muted(is_camera, muted);
}

void hub_zendia_listen_for_site(u64 view_id, Arguments::ZendiaListenForSite& arguments)
{
    auto url = URL::Parser::basic_parse(arguments.url);
    if (auto* view = find_zendia_view(view_id); view && url.has_value())
        view->zendia_listen_for_site(url->origin());
}

void hub_zendia_answer_service_worker_request(u64 answer_id, Arguments::ZendiaAnswerServiceWorkerRequest& arguments)
{
    WebView::Application::the().zendia_answer_service_worker_request(answer_id, move(arguments.answer_json));
}

void hub_zendia_dispatch_push(Arguments::ZendiaDispatchPush& arguments)
{
    auto& [scope_url, is_private, data] = arguments;
    WebView::Application::the().zendia_dispatch_push(scope_url, is_private ? WebView::IsPrivate::Yes : WebView::IsPrivate::No, move(data));
}

void hub_zendia_dispatch_push_subscription_change(Arguments::ZendiaDispatchPushSubscriptionChange& arguments)
{
    auto& [scope_url, is_private, details_json] = arguments;
    WebView::Application::the().zendia_dispatch_push_subscription_change(scope_url, is_private ? WebView::IsPrivate::Yes : WebView::IsPrivate::No, details_json);
}

void hub_zendia_set_widevine_cdm(Arguments::ZendiaSetWidevineCdm& arguments)
{
    auto& [cdm_path, version, capabilities_json] = arguments;
    Application::the().widevine_cdm_manager().set_cdm_config(move(cdm_path), move(version), move(capabilities_json));
}

}

}
