/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/CharacterTypes.h>
#include <AK/JsonArray.h>
#include <AK/JsonObject.h>
#include <LibGC/Heap.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/HTML/EventLoop/EventLoop.h>
#include <LibWeb/HTML/Keyboard.h>
#include <LibWeb/HTML/LocalNavigable.h>
#include <LibWeb/HTML/Scripting/TemporaryExecutionContext.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/Page/Page.h>
#include <LibWeb/WebIDL/DOMException.h>

namespace Web::HTML {

GC_DEFINE_ALLOCATOR(Keyboard);

GC::Ref<Keyboard> Keyboard::create(Window& window)
{
    return GC::Heap::the().allocate<Keyboard>(window);
}

Keyboard::Keyboard(Window& window)
    : m_window(window)
{
}

void Keyboard::visit_edges(Cell::Visitor& visitor)
{
    Base::visit_edges(visitor);
    visitor.visit(m_window);
    visitor.visit(m_keyboard_lock_promise);
}

// A KeyboardEvent code value: letters and digits, as "KeyW", "Escape", "MetaLeft" and "F11" are.
static bool is_valid_key_code(Utf16String const& code)
{
    if (code.is_empty())
        return false;
    for (auto code_unit : code.utf16_view()) {
        if (!is_ascii_alphanumeric(code_unit))
            return false;
    }
    return true;
}

// https://wicg.github.io/keyboard-lock/#h-keyboard-lock
void Keyboard::lock(Vector<Utf16String> const& key_codes, GC::Ref<WebIDL::Promise> promise)
{
    auto& document = m_window->associated_document();

    // 1. Let p be a new promise.
    // 2. If not currently executing in the currently active top-level browsing context, then reject p with an
    //    "InvalidStateError" DOMException.
    if (!document.is_fully_active() || !document.navigable() || !document.navigable()->is_top_level_traversable()) {
        WebIDL::reject_promise(promise, WebIDL::InvalidStateError::create("Keyboard lock is only available to a top-level document"_utf16));
        return;
    }

    // 3. If this.[[keyboardLockPromise]] is not null, reject it with an "AbortError" DOMException.
    if (auto previous = m_keyboard_lock_promise) {
        m_keyboard_lock_promise = nullptr;
        WebIDL::reject_promise(*previous, WebIDL::AbortError::create("Keyboard lock was requested again"_utf16));
    }

    // 4. Set this.[[keyboardLockPromise]] to p.
    m_keyboard_lock_promise = promise;

    // 5. Run the following steps in parallel:
    //     1. Reset the reserved keys. 2. For each code of keyCodes: if it is not a valid code value, queue a task to
    //        reject p with an "InvalidAccessError" DOMException and abort; otherwise add it to the reserved keys.
    JsonArray keys;
    for (auto const& code : key_codes) {
        if (!is_valid_key_code(code)) {
            m_keyboard_lock_promise = nullptr;
            WebIDL::reject_promise(promise, WebIDL::InvalidAccessError::create("Invalid key code"_utf16));
            return;
        }
        keys.must_append(code.to_utf8());
    }

    //     3. If the reserved keys are empty, all keys are reserved.
    //     4. Ask the user agent to reserve them; queue a task to resolve p, and set [[keyboardLockPromise]] to null.
    // NB: The browser holds the lock while the page is fullscreen.
    Vector<String> reserved_key_codes;
    for (auto const& code : key_codes)
        reserved_key_codes.append(code.to_utf8());
    m_reserved_key_codes = move(reserved_key_codes);
    JsonObject details;
    details.set("keys"sv, move(keys));
    m_window->page().zendia_ask_embedder(document.id(), "keyboardLock"_string, details.serialized(), {},
        GC::create_function(heap(), GC::captures(GC::Ref(*this), promise), [](auto& keyboard, auto& promise, String const&) {
            HTML::queue_global_task(HTML::Task::Source::UserInteraction, HTML::relevant_settings_object(keyboard->m_window), GC::create_function(keyboard->heap(), GC::captures(keyboard, promise), [](auto& keyboard, auto& promise) {
                if (keyboard->m_keyboard_lock_promise.ptr() != promise.ptr())
                    return;
                keyboard->m_keyboard_lock_promise = nullptr;
                HTML::TemporaryExecutionContext execution_context { WebIDL::promise_relevant_settings_object(*promise), HTML::TemporaryExecutionContext::CallbacksEnabled::Yes };
                WebIDL::resolve_promise(*promise);
            }));
        }));
}

// https://wicg.github.io/keyboard-lock/#h-keyboard-unlock
void Keyboard::unlock()
{
    // 1. If this.[[keyboardLockPromise]] is not null, reject it with an "AbortError" DOMException and set it to null.
    if (auto previous = m_keyboard_lock_promise) {
        m_keyboard_lock_promise = nullptr;
        WebIDL::reject_promise(*previous, WebIDL::AbortError::create("Keyboard lock was released"_utf16));
    }

    // 2. Reset the reserved keys, and ask the user agent to release them.
    m_reserved_key_codes.clear();
    auto& document = m_window->associated_document();
    if (document.is_fully_active())
        m_window->page().zendia_ask_embedder(document.id(), "keyboardUnlock"_string, "{}"_string, {}, GC::create_function(heap(), [](String const&) { }));
}

bool Keyboard::reserves_key(StringView code) const
{
    if (!m_reserved_key_codes.has_value())
        return false;
    return m_reserved_key_codes->is_empty() || m_reserved_key_codes->contains_slow(code);
}

}
