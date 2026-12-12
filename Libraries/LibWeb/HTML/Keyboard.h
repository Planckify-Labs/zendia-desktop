/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/Utf16String.h>
#include <AK/Vector.h>
#include <LibWeb/DOM/EventTarget.h>
#include <LibWeb/Forward.h>
#include <LibWeb/WebIDL/Promise.h>

namespace Web::HTML {

// Zendia: https://wicg.github.io/keyboard-lock/#keyboard-interface
// A page in fullscreen takes the keys the browser would otherwise act on (Escape, Ctrl+W, Alt+Tab, ...): games, remote
// desktops and video calls. The browser holds the lock while the page is fullscreen, and a held Escape still leaves.
class Keyboard final : public DOM::EventTarget {
    WEB_WRAPPABLE(Keyboard, DOM::EventTarget);
    GC_DECLARE_ALLOCATOR(Keyboard);

public:
    [[nodiscard]] static GC::Ref<Keyboard> create(Window&);

    void lock(Vector<Utf16String> const& key_codes, GC::Ref<WebIDL::Promise>);
    void unlock();

    // Whether the page reserved the key (a KeyboardEvent.code value): it then gets it, rather than the browser.
    bool reserves_key(StringView code) const;

private:
    explicit Keyboard(Window&);
    virtual void visit_edges(Cell::Visitor&) override;

    GC::Ref<Window> m_window;

    // https://wicg.github.io/keyboard-lock/#dfn-keyboardlockpromise
    GC::Ptr<WebIDL::Promise> m_keyboard_lock_promise;

    // https://wicg.github.io/keyboard-lock/#dfn-reservedkeycodes
    // Empty while every key is reserved; none while the keyboard isn't locked.
    Optional<Vector<String>> m_reserved_key_codes;
};

}
