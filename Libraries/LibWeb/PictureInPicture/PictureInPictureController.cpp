/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <LibGC/Heap.h>
#include <LibWeb/Bindings/WrapperWorld.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/HTML/EventLoop/EventLoop.h>
#include <LibWeb/HTML/EventNames.h>
#include <LibWeb/HTML/HTMLVideoElement.h>
#include <LibWeb/HTML/LocalTraversableNavigable.h>
#include <LibWeb/HTML/Scripting/Environments.h>
#include <LibWeb/HTML/Scripting/TemporaryExecutionContext.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/HighResolutionTime/TimeOrigin.h>
#include <LibWeb/Page/Page.h>
#include <LibWeb/PictureInPicture/DocumentPictureInPicture.h>
#include <LibWeb/PictureInPicture/PictureInPictureController.h>
#include <LibWeb/PictureInPicture/PictureInPictureEvent.h>
#include <LibWeb/PictureInPicture/PictureInPicturePlayerDOM.h>
#include <LibWeb/PictureInPicture/PictureInPictureWindow.h>
#include <LibWeb/WebIDL/DOMException.h>
#include <LibWeb/WebIDL/Promise.h>

namespace Web::PictureInPicture {

GC_DEFINE_ALLOCATOR(PictureInPictureController);

PictureInPictureController::PictureInPictureController(Page& page)
    : m_page(page)
{
}

void PictureInPictureController::visit_edges(Cell::Visitor& visitor)
{
    Base::visit_edges(visitor);
    visitor.visit(m_page);
    visitor.visit(m_pending_operations);
    visitor.visit(m_window_awaiting_open);
    visitor.visit(m_open_window);
    visitor.visit(m_document_window_awaiting_open);
    visitor.visit(m_document_window);
}

void PictureInPictureController::DocumentWindow::visit_edges(GC::Cell::Visitor& visitor)
{
    visitor.visit(api);
    visitor.visit(opener);
    visitor.visit(traversable);
    visitor.visit(promise);
}

void PictureInPictureController::WindowAwaitingOpen::visit_edges(GC::Cell::Visitor& visitor)
{
    request.visit_edges(visitor);
    visitor.visit(traversable);
}

static void resolve_promise(WebIDL::Promise& promise, GC::Ptr<PictureInPictureWindow> window = nullptr)
{
    auto& settings_object = WebIDL::promise_relevant_settings_object(promise);
    HTML::TemporaryExecutionContext execution_context { settings_object, HTML::TemporaryExecutionContext::CallbacksEnabled::Yes };
    if (window)
        WebIDL::resolve_promise(promise, GC::Ref { *window });
    else
        WebIDL::resolve_promise(promise);
}

static void reject_promise_with_invalid_state_error(WebIDL::Promise& promise, Utf16String const& message)
{
    auto& settings_object = WebIDL::promise_relevant_settings_object(promise);
    HTML::TemporaryExecutionContext execution_context { settings_object, HTML::TemporaryExecutionContext::CallbacksEnabled::Yes };
    WebIDL::reject_promise(promise, WebIDL::InvalidStateError::create(message));
}

static void fire_picture_in_picture_event(DOM::Element& element, Utf16FlyString const& event_name, PictureInPictureWindow& window)
{
    auto event = create_picture_in_picture_event(HighResolutionTime::current_high_resolution_time(HTML::relevant_settings_object(element)), event_name, { .bubbles = true }, window);
    element.dispatch_event(event);
}

void PictureInPictureController::enqueue_request(HTML::HTMLVideoElement& video, WebIDL::Promise& promise)
{
    enqueue(Request { video, promise });
}

void PictureInPictureController::enqueue_exit(DOM::Document& document, GC::Ptr<WebIDL::Promise> promise)
{
    enqueue(Exit { document, promise });
}

void PictureInPictureController::enqueue_close_window(PictureInPictureWindow& window)
{
    enqueue(CloseWindow { window });
}

void PictureInPictureController::enqueue(Operation operation)
{
    m_pending_operations.append(move(operation));
    process_pending_operations();
}

void PictureInPictureController::process_pending_operations()
{
    // A request suspends the queue until the UI process has opened the window for it.
    while (!m_window_awaiting_open.has_value() && !m_pending_operations.is_empty()) {
        auto operation = m_pending_operations.take_first();
        operation.visit(
            [&](Request const& request) {
                run_request_steps(request);
            },
            [&](Exit const& exit) {
                // https://w3c.github.io/picture-in-picture/#dom-document-exitpictureinpicture
                // AD-HOC: These are the parallel steps of exitPictureInPicture() in the overhaul proposed in
                //         https://github.com/w3c/picture-in-picture/pull/260.
                // 1. If this's Picture-in-Picture element is null:
                if (!exit.document->picture_in_picture_element()) {
                    // 1. Queue a global task on the media element event task source given this's relevant global
                    //    object to resolve p.
                    // AD-HOC: There is no media element to take the task source from, so this uses the DOM
                    //         manipulation task source. The promise is rejected, as the overhaul's reviewers asked.
                    if (exit.promise) {
                        HTML::queue_global_task(HTML::Task::Source::DOMManipulation, HTML::relevant_settings_object(*exit.document), GC::create_function(GC::Heap::the(), GC::captures(GC::Ref { *exit.promise }), [](auto& promise) {
                            reject_promise_with_invalid_state_error(promise, "There is no Picture-in-Picture element to exit"_utf16);
                        }));
                    }

                    // 2. Return.
                    return;
                }

                // 2. Run the exit Picture-in-Picture algorithm given this and p.
                run_exit_steps(exit.document, exit.promise, WindowIsOpenInUserInterface::Yes);
            },
            [&](CloseWindow const& close_window) {
                // https://w3c.github.io/picture-in-picture/#unloading-steps
                // 1. Run the close window algorithm with window.
                this->close_window(close_window.window, WindowIsOpenInUserInterface::Yes);
            },
            [&](UserInterfaceClosedWindow const& closed_window) {
                auto& window = *closed_window.window;
                if (!window.is_open())
                    return;

                // AD-HOC: The spec leaves closing the window to the user agent. When the user closes it, or the UI
                //         process gives it to another page, run the exit algorithm for the document it belongs to.
                auto& video = window.video();
                auto& document = video.document();
                if (video.is_picture_in_picture_element())
                    run_exit_steps(document, nullptr, WindowIsOpenInUserInterface::No);
                else
                    this->close_window(window, WindowIsOpenInUserInterface::No);
            });
    }
}

// The window's page is a player whose video shows the frames of the video in Picture-in-Picture, and plays it
// through its controls.
static void create_player(DOM::Document& document, HTML::HTMLVideoElement& source)
{
    PictureInPicturePlayerDOM player { document, *document.body() };
    as<HTML::HTMLVideoElement>(*player.video).set_visual_source(source);
}

// https://w3c.github.io/picture-in-picture/#request-picture-in-picture
void PictureInPictureController::run_request_steps(Request const& request)
{
    auto& video = *request.video;

    // NB: Nothing is left to do for a request whose promise the disable Picture-in-Picture steps rejected.
    if (!video.has_pending_picture_in_picture_promise(request.promise))
        return;

    // 1. If this is doc's Picture-in-Picture element:
    if (video.is_picture_in_picture_element()) {
        // 1. Queue a global task on the media element event task source given global to resolve p with the
        //    Picture-in-Picture window associated with this.
        HTML::queue_global_task(video.media_element_event_task_source(), HTML::relevant_settings_object(video), GC::create_function(GC::Heap::the(), GC::captures(request.video, request.promise), [](auto& video, auto& promise) {
            if (video->take_pending_picture_in_picture_promise(promise))
                resolve_promise(promise, video->picture_in_picture_window());
        }));

        // 2. Abort these steps.
        return;
    }

    // Zendia: a document's window gives way to the video's, as the UI shows one window.
    if (m_document_window.has_value())
        close_document_window(WindowIsOpenInUserInterface::No);

    // 2. Attempt to associate a Picture-in-Picture window with this.
    // NB: The window shows a page of its own, which the UI process creates along with the window. The UI process lets a
    //     document replace its open window without user activation, as step 7 does, so it is told doc's navigable.
    PageClient::NewWebViewResult new_web_view;
    if (auto navigable = video.document().navigable()) {
        HTML::WebViewHints hints;
        hints.picture_in_picture_window = HTML::PictureInPictureWindowHints {
            .navigable_id = navigable->id(),
            .video_size = Gfx::Size<u32> { video.video_width(), video.video_height() }.to_type<int>(),
        };
        new_web_view = m_page->client().page_did_request_new_web_view(HTML::ActivateTab::No, hints, navigable->id(), {}, HTML::TokenizedFeature::NoOpener::Yes, {});
    }

    // 3. If the previous step failed:
    if (!new_web_view.page) {
        // 1. Queue a global task on the media element event task source given global to reject p with
        //    InvalidStateError DOMException.
        HTML::queue_global_task(video.media_element_event_task_source(), HTML::relevant_settings_object(video), GC::create_function(GC::Heap::the(), GC::captures(request.video, request.promise), [](auto& video, auto& promise) {
            if (video->take_pending_picture_in_picture_promise(promise))
                reject_promise_with_invalid_state_error(promise, "Unable to open a Picture-in-Picture window"_utf16);
        }));

        // 2. Abort these steps.
        return;
    }

    auto traversable = HTML::LocalTraversableNavigable::create_for_new_web_view(move(new_web_view), nullptr, {});
    create_player(*traversable->active_document(), video);
    m_window_awaiting_open = WindowAwaitingOpen { request, traversable };
}

void PictureInPictureController::did_open_window(Gfx::IntSize window_size)
{
    // Zendia: the window of documentPictureInPicture.requestWindow() opened.
    if (m_document_window_awaiting_open.has_value()) {
        auto window = m_document_window_awaiting_open.release_value();
        auto promise = window.promise;
        window.promise = nullptr;
        m_document_window = window;
        if (!window.opener->associated_document().is_fully_active()) {
            close_document_window(WindowIsOpenInUserInterface::Yes);
            return;
        }
        // AD-HOC: The window shows its initial about:blank document, which never finishes loading the way a navigated
        //         one does, so it would never be showing. Pages move their content back into the opener from the
        //         window's pagehide, which unloading fires only for a showing document, as other engines do here.
        if (auto document = window.traversable->active_document(); document && !document->page_showing())
            document->set_page_showing(true);
        // https://wicg.github.io/document-picture-in-picture/#dom-documentpictureinpicture-requestwindow
        // 17. Queue a global task on the DOM manipulation task source given this's relevant global object to fire an
        //     event named enter [...]. 18. Return pip traversable's active window.
        HTML::queue_global_task(HTML::Task::Source::DOMManipulation, HTML::relevant_settings_object(window.opener), GC::create_function(GC::Heap::the(), GC::captures(window.api, window.traversable, GC::Ref { *promise }), [](auto& api, auto& traversable, auto& promise) {
            api->did_open_window(traversable, promise);
        }));
        return;
    }

    if (!m_window_awaiting_open.has_value())
        return;

    // https://w3c.github.io/picture-in-picture/#request-picture-in-picture
    auto [request, traversable] = m_window_awaiting_open.release_value();
    auto& video = *request.video;
    auto& document = video.document();
    // NB: queue_global_task() takes the relevant settings object of global.
    auto& global_settings_object = HTML::relevant_settings_object(video);

    // 4. Let pipWindow be a new instance of PictureInPictureWindow that represents this's associated
    //    Picture-in-Picture window.
    auto picture_in_picture_window = PictureInPictureWindow::create(video, window_size, traversable);

    // NB: The UI process opened the new window in place of any window this page had open. When that window belongs
    //     to doc's Picture-in-Picture element, the next step exits it.
    if (m_open_window) {
        auto& previous_video = m_open_window->video();
        auto& previous_document = previous_video.document();

        // AD-HOC: The spec assumes that each document has its own window. When another document's
        //         Picture-in-Picture element loses its window, run the exit algorithm for that document too.
        if (&previous_document != &document && previous_video.is_picture_in_picture_element())
            run_exit_steps(previous_document, nullptr, WindowIsOpenInUserInterface::No);
        else
            close_window(*m_open_window, WindowIsOpenInUserInterface::No);
    }

    // AD-HOC: This follows the overhaul proposed in https://github.com/w3c/picture-in-picture/pull/260, which runs
    //         the exit algorithm here rather than in the task below, so that leavepictureinpicture fires first.
    // 5. If doc's Picture-in-Picture element is not null, run the exit Picture-in-Picture algorithm given doc and
    //    null.
    if (document.picture_in_picture_element())
        run_exit_steps(document, nullptr, WindowIsOpenInUserInterface::No);

    video.set_picture_in_picture_window(picture_in_picture_window);
    m_open_window = picture_in_picture_window;

    // NB: A document that stopped being fully active while the window opened, such as by unloading, never runs the
    //     task below, so the window would stay open without entering Picture-in-Picture. It is closed again instead.
    if (!document.is_fully_active()) {
        close_window(picture_in_picture_window, WindowIsOpenInUserInterface::Yes);
        process_pending_operations();
        return;
    }

    // 6. Queue a global task on the media element event task source given global, to perform the following steps:
    HTML::queue_global_task(video.media_element_event_task_source(), global_settings_object, GC::create_function(GC::Heap::the(), GC::captures(*this, request.video, request.promise, picture_in_picture_window), [](auto& self, auto& video, auto& promise, auto& picture_in_picture_window) {
        auto& document = video->document();

        // NB: When the disable Picture-in-Picture steps rejected p while the window opened, it is closed again
        //     rather than entered.
        if (!video->take_pending_picture_in_picture_promise(promise)) {
            self.close_window(picture_in_picture_window, WindowIsOpenInUserInterface::Yes);
            return;
        }

        // 1. Set doc's Picture-in-Picture element to this.
        document.set_picture_in_picture_element(video);

        // 2. Append relevant settings object's origin to initiators of active Picture-in-Picture sessions.
        // NB: Nothing reads this list, and https://github.com/w3c/picture-in-picture/issues/263 proposes its removal.

        // 3. If this is fullscreenElement, then exit fullscreen.
        // NB: The spec links "exit fullscreen" to the fully exit fullscreen algorithm. The fullscreen element is
        //     compared before it is retargeted, so that a video in a shadow tree leaves fullscreen as well.
        if (document.fullscreen_element().ptr() == video.ptr())
            document.fully_exit_fullscreen();

        // 4. Fire an event named enterpictureinpicture using PictureInPictureEvent at this with its bubbles attribute
        //    initialized to true and its pictureInPictureWindow attribute initialized to Picture-in-Picture window.
        fire_picture_in_picture_event(video, HTML::EventNames::enterpictureinpicture, picture_in_picture_window);

        // 5. Resolve p with pipWindow.
        PictureInPicture::resolve_promise(promise, picture_in_picture_window);
    }));

    process_pending_operations();
}

// https://w3c.github.io/picture-in-picture/#exit-picture-in-picture-algorithm
// AD-HOC: This follows the overhaul proposed in https://github.com/w3c/picture-in-picture/pull/260. The current text
//         fires leavepictureinpicture from a separately queued task, and does not say which document to exit. See
//         https://github.com/w3c/picture-in-picture/issues/252.
void PictureInPictureController::run_exit_steps(DOM::Document& document, GC::Ptr<WebIDL::Promise> promise, WindowIsOpenInUserInterface window_is_open_in_user_interface)
{
    // 1. Assert that these steps are running on the picture-in-picture parallel queue.

    // 2. Let global be doc's relevant global object.
    // NB: queue_global_task() takes the relevant settings object of global.
    auto& global_settings_object = HTML::relevant_settings_object(document);

    // 3. Run the close window algorithm with the Picture-in-Picture window associated with doc's Picture-in-Picture
    //    element.
    auto& video = as<HTML::HTMLVideoElement>(*document.picture_in_picture_element());
    close_window(*video.picture_in_picture_window(), window_is_open_in_user_interface);

    // 4. Queue a global task on the media element event task source given global, to perform the following steps:
    HTML::queue_global_task(video.media_element_event_task_source(), global_settings_object, GC::create_function(GC::Heap::the(), GC::captures(GC::Ref { document }, promise), [](auto& document, auto& promise) {
        // 1. If doc is not fully active or doc's Picture-in-Picture element is null:
        if (!document->is_fully_active() || !document->picture_in_picture_element()) {
            // 1. If p is not null, resolve p with undefined.
            // AD-HOC: Reject p instead, as the overhaul's reviewers asked.
            if (promise)
                reject_promise_with_invalid_state_error(*promise, "There is no Picture-in-Picture element to exit"_utf16);

            // 2. Return.
            return;
        }

        // 2. Let element be doc's Picture-in-Picture element.
        auto& element = as<HTML::HTMLVideoElement>(*document->picture_in_picture_element());

        // 3. Set doc's Picture-in-Picture element to null.
        document->set_picture_in_picture_element(nullptr);

        // 4. Fire an event named leavepictureinpicture using PictureInPictureEvent at the element with its bubbles
        //    attribute initialized to true and its pictureInPictureWindow attribute initialized to Picture-in-Picture
        //    window associated with element.
        fire_picture_in_picture_event(element, HTML::EventNames::leavepictureinpicture, *element.picture_in_picture_window());

        // 5. Remove one item matching relevant settings object's origin from initiators of active Picture-in-Picture
        //    sessions.
        // NB: Nothing reads this list, and https://github.com/w3c/picture-in-picture/issues/263 proposes its removal.

        // 6. If p is not null, resolve p with undefined.
        if (promise)
            resolve_promise(*promise);
    }));
}

// https://w3c.github.io/picture-in-picture/#close-window-algorithm
void PictureInPictureController::close_window(PictureInPictureWindow& window, WindowIsOpenInUserInterface window_is_open_in_user_interface)
{
    if (window.is_open()) {
        window.close();
        window.video().clear_visual_clones();
        window.traversable().close_top_level_traversable(HTML::LocalTraversableNavigable::PromptToUnload::No);
    }

    if (m_open_window.ptr() != &window)
        return;
    m_open_window = nullptr;
    if (window_is_open_in_user_interface == WindowIsOpenInUserInterface::Yes)
        m_page->client().page_did_exit_picture_in_picture();
}

void PictureInPictureController::window_did_resize(Gfx::IntSize window_size)
{
    // NB: A document's window is a page of its own, whose viewport resizes it.
    if (m_document_window.has_value())
        return;
    if (!m_open_window)
        return;
    m_open_window->set_size(window_size);

    // https://w3c.github.io/picture-in-picture/#interface-picture-in-picture-window
    // When the size of a Picture-in-Picture window pipWindow changes, the user agent MUST queue a task to fire an
    // event named resize at pipWindow.
    auto& video = m_open_window->video();
    HTML::queue_global_task(video.media_element_event_task_source(), HTML::relevant_settings_object(video), GC::create_function(GC::Heap::the(), GC::captures(GC::Ref { *m_open_window }), [](auto& window) {
        window->fire_resize_event();
    }));
}

// The window keeps the aspect ratio of its video, including while it opens.
void PictureInPictureController::video_size_did_change(HTML::HTMLVideoElement& video, Gfx::IntSize video_size)
{
    auto is_open_window_video = m_open_window && &m_open_window->video() == &video;
    auto is_opening_window_video = m_window_awaiting_open.has_value() && m_window_awaiting_open->request.video.ptr() == &video;
    if (!is_open_window_video && !is_opening_window_video)
        return;
    m_page->client().page_did_change_picture_in_picture_video_size(video_size);
}

void PictureInPictureController::window_did_close(bool pause_video)
{
    if (m_document_window.has_value()) {
        close_document_window(WindowIsOpenInUserInterface::No);
        return;
    }
    if (!m_open_window)
        return;
    // The user closed the window to stop watching its video, rather than to go back to its tab and watch it there.
    if (pause_video)
        m_open_window->video().pause();
    enqueue(UserInterfaceClosedWindow { *m_open_window });
}

// https://w3c.github.io/picture-in-picture/#unloading-steps
// AD-HOC: These are the unloading steps from the overhaul proposed in
//         https://github.com/w3c/picture-in-picture/pull/260. The current text runs the exit algorithm, which throws
//         when there is no Picture-in-Picture element.
// Zendia: https://wicg.github.io/document-picture-in-picture/#dom-documentpictureinpicture-requestwindow
void PictureInPictureController::request_document_window(HTML::Window& opener, Gfx::IntSize size, WebIDL::Promise& promise)
{
    auto reject = [&](Utf16String message) {
        reject_promise_with_invalid_state_error(promise, message);
    };
    if (m_window_awaiting_open.has_value() || m_document_window_awaiting_open.has_value()) {
        reject("A Picture-in-Picture window is already opening"_utf16);
        return;
    }

    // 8. If this's last-opened window is not null, close it.
    // 9. Close any existing picture-in-picture windows.
    // NB: The UI process shows one window, and replaces any this page has open: a video's leaves Picture-in-Picture.
    if (m_document_window.has_value())
        close_document_window(WindowIsOpenInUserInterface::No);
    if (m_open_window) {
        auto& video_document = m_open_window->video().document();
        if (m_open_window->video().is_picture_in_picture_element())
            run_exit_steps(video_document, nullptr, WindowIsOpenInUserInterface::No);
        else
            close_window(*m_open_window, WindowIsOpenInUserInterface::No);
    }

    // 10. Let pip traversable be the result of creating a new top-level traversable given null and "_blank".
    // 11.-13. Set pip traversable's active document's mode and origin to this's relevant global object's associated
    //         Document's, and set its is document picture-in-picture to true.
    // NB: The UI process creates the window's page with the opener's browsing context, so its document has the
    //     opener's origin and the opener scripts it, and opens it at the requested size.
    auto navigable = opener.associated_document().navigable();
    if (!navigable) {
        reject("The document has no navigable"_utf16);
        return;
    }
    HTML::WebViewHints hints;
    hints.picture_in_picture_window = HTML::PictureInPictureWindowHints {
        .navigable_id = navigable->id(),
        .video_size = size,
        .is_document = true,
    };
    auto new_web_view = m_page->client().page_did_request_new_web_view(HTML::ActivateTab::No, hints, navigable->id(), {}, HTML::TokenizedFeature::NoOpener::No, opener.associated_document().base_url());
    if (!new_web_view.page) {
        reject("Unable to open a Picture-in-Picture window"_utf16);
        return;
    }
    auto traversable = HTML::LocalTraversableNavigable::create_for_new_web_view(move(new_web_view), opener.browsing_context(), opener.associated_document().active_sandboxing_flag_set());
    m_document_window_awaiting_open = DocumentWindow { opener.document_picture_in_picture(), opener, traversable, promise };
}

bool PictureInPictureController::is_document_window(HTML::Navigable const& navigable) const
{
    auto is = [&](Optional<DocumentWindow> const& window) {
        return window.has_value() && static_cast<HTML::Navigable const*>(window->traversable.ptr()) == &navigable;
    };
    return is(m_document_window) || is(m_document_window_awaiting_open);
}

GC::Ptr<HTML::LocalTraversableNavigable> PictureInPictureController::document_window_opened_by(HTML::Window const& opener) const
{
    if (!m_document_window.has_value() || m_document_window->opener.ptr() != &opener)
        return nullptr;
    if (m_document_window->traversable->has_been_destroyed() || !m_document_window->traversable->active_document())
        return nullptr;
    return m_document_window->traversable;
}

// https://wicg.github.io/document-picture-in-picture/#close-on-destroy
// When the opener's document goes, so does its window.
void PictureInPictureController::close_document_window_of(DOM::Document const& opener_document)
{
    if (m_document_window.has_value() && &m_document_window->opener->associated_document() == &opener_document)
        close_document_window(WindowIsOpenInUserInterface::Yes);
}

void PictureInPictureController::close_document_window(WindowIsOpenInUserInterface window_is_open_in_user_interface)
{
    if (!m_document_window.has_value())
        return;
    auto window = m_document_window.release_value();
    if (!window.traversable->has_been_destroyed())
        window.traversable->close_top_level_traversable(HTML::LocalTraversableNavigable::PromptToUnload::No);
    if (window_is_open_in_user_interface == WindowIsOpenInUserInterface::Yes)
        m_page->client().page_did_exit_picture_in_picture();
}

void run_unloading_cleanup_steps(DOM::Document& document)
{
    // Zendia: a document Picture-in-Picture window closes with its opener's document.
    document.page().picture_in_picture_controller().close_document_window_of(document);

    // 1. If doc's Picture-in-Picture element is null, return.
    auto element = document.picture_in_picture_element();
    if (!element)
        return;

    // 2. Let window be the Picture-in-Picture window associated with doc's Picture-in-Picture element.
    auto window = as<HTML::HTMLVideoElement>(*element).picture_in_picture_window();

    // 3. Set doc's Picture-in-Picture element to null.
    document.set_picture_in_picture_element(nullptr);

    // 4. Remove one item matching relevant settings object's origin from initiators of active Picture-in-Picture
    //    sessions.
    // NB: Nothing reads this list, and https://github.com/w3c/picture-in-picture/issues/263 proposes its removal.

    // 5. Enqueue the following steps to doc's picture-in-picture parallel queue:
    document.page().picture_in_picture_controller().enqueue_close_window(*window);
}

}
