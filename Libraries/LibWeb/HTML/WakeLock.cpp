/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <LibGC/Heap.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/HTML/WakeLock.h>
#include <LibWeb/HTML/WakeLockSentinel.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/WebIDL/DOMException.h>
#include <LibWebCommon/HTML/VisibilityState.h>

namespace Web::HTML {

GC_DEFINE_ALLOCATOR(WakeLock);

GC::Ref<WakeLock> WakeLock::create(Window& window)
{
    return GC::Heap::the().allocate<WakeLock>(window);
}

WakeLock::WakeLock(Window& window)
    : m_window(window)
{
}

void WakeLock::visit_edges(Cell::Visitor& visitor)
{
    Base::visit_edges(visitor);
    visitor.visit(m_window);
    visitor.visit(m_active_sentinels);
}

// https://w3c.github.io/screen-wake-lock/#the-request-method
void WakeLock::request(Bindings::WakeLockType type, GC::Ref<WebIDL::Promise> promise)
{
    // 1. Let document be this's relevant settings object's associated Document.
    auto& document = m_window->associated_document();

    // 2. If document is not fully active, return a promise rejected with a "NotAllowedError" DOMException.
    if (!document.is_fully_active()) {
        WebIDL::reject_promise(promise, WebIDL::NotAllowedError::create("Document is not fully active"_utf16));
        return;
    }

    // 3. If document's visibility state is "hidden", return a promise rejected with a "NotAllowedError" DOMException.
    if (document.visibility_state() == VisibilityState::Hidden) {
        WebIDL::reject_promise(promise, WebIDL::NotAllowedError::create("The requesting page is not visible"_utf16));
        return;
    }

    // 4. Acquire a screen wake lock and return a WakeLockSentinel that holds it until released or the document hides.
    auto sentinel = WakeLockSentinel::create(*m_window, *this, type);
    m_active_sentinels.append(sentinel);
    WebIDL::resolve_promise(promise, sentinel);
}

void WakeLock::unregister_sentinel(WakeLockSentinel const& sentinel)
{
    m_active_sentinels.remove_first_matching([&](auto const& candidate) {
        return candidate.ptr() == &sentinel;
    });
}

// https://w3c.github.io/screen-wake-lock/#handling-document-loss-of-visibility
void WakeLock::release_all_for_visibility_change()
{
    auto active = move(m_active_sentinels);
    for (auto& sentinel : active)
        sentinel->release_internal();
}

}
