/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <LibGC/Heap.h>
#include <LibWeb/DOM/Event.h>
#include <LibWeb/HTML/EventLoop/EventLoop.h>
#include <LibWeb/HTML/Scripting/Environments.h>
#include <LibWeb/HTML/WakeLock.h>
#include <LibWeb/HTML/WakeLockSentinel.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/HighResolutionTime/TimeOrigin.h>
#include <LibWeb/Page/Page.h>

namespace Web::HTML {

GC_DEFINE_ALLOCATOR(WakeLockSentinel);

GC::Ref<WakeLockSentinel> WakeLockSentinel::create(Window& window, WakeLock& wake_lock, Bindings::WakeLockType type)
{
    return GC::Heap::the().allocate<WakeLockSentinel>(window, wake_lock, type);
}

WakeLockSentinel::WakeLockSentinel(Window& window, WakeLock& wake_lock, Bindings::WakeLockType type)
    : m_window(window)
    , m_wake_lock(wake_lock)
    , m_type(type)
{
    m_handle.emplace(m_window->page());
}

void WakeLockSentinel::visit_edges(Cell::Visitor& visitor)
{
    Base::visit_edges(visitor);
    visitor.visit(m_window);
    visitor.visit(m_wake_lock);
    if (m_handle.has_value())
        m_handle->visit_edges(visitor);
}

// https://w3c.github.io/screen-wake-lock/#the-release-method
void WakeLockSentinel::release(GC::Ref<WebIDL::Promise> promise)
{
    release_internal();
    WebIDL::resolve_promise(promise);
}

// https://w3c.github.io/screen-wake-lock/#release-wake-lock-algorithm
void WakeLockSentinel::release_internal()
{
    if (m_released)
        return;

    m_released = true;
    m_handle.clear();
    m_wake_lock->unregister_sentinel(*this);

    HTML::queue_global_task(HTML::Task::Source::Unspecified, HTML::relevant_settings_object(*m_window), GC::create_function(heap(), GC::captures(GC::Ref(*this)), [](auto& sentinel) {
        auto event = DOM::Event::create(
            "release"_utf16_fly_string,
            HighResolutionTime::current_high_resolution_time(HTML::relevant_settings_object(*sentinel->m_window)));
        sentinel->dispatch_event(event);
    }));
}

}
