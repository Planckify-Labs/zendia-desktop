/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/Optional.h>
#include <LibWeb/Bindings/WakeLock.h>
#include <LibWeb/DOM/EventTarget.h>
#include <LibWeb/Forward.h>
#include <LibWeb/Page/ScreenWakeLockHandle.h>
#include <LibWeb/WebIDL/Promise.h>

namespace Web::HTML {

// Zendia: https://w3c.github.io/screen-wake-lock/#the-wakelocksentinel-interface
class WakeLockSentinel final : public DOM::EventTarget {
    WEB_WRAPPABLE(WakeLockSentinel, DOM::EventTarget);
    GC_DECLARE_ALLOCATOR(WakeLockSentinel);

public:
    [[nodiscard]] static GC::Ref<WakeLockSentinel> create(Window&, WakeLock&, Bindings::WakeLockType);

    bool released() const { return m_released; }
    Bindings::WakeLockType type() const { return m_type; }
    void release(GC::Ref<WebIDL::Promise>);

    void release_internal();

private:
    WakeLockSentinel(Window&, WakeLock&, Bindings::WakeLockType);
    virtual void visit_edges(Cell::Visitor&) override;

    GC::Ref<Window> m_window;
    GC::Ref<WakeLock> m_wake_lock;
    Bindings::WakeLockType m_type;
    bool m_released { false };
    Optional<ScreenWakeLockHandle> m_handle;
};

}
