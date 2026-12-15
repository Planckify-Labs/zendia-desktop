/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/Vector.h>
#include <LibWeb/Bindings/WakeLock.h>
#include <LibWeb/Bindings/Wrappable.h>
#include <LibWeb/Forward.h>
#include <LibWeb/WebIDL/Promise.h>

namespace Web::HTML {

// Zendia: https://w3c.github.io/screen-wake-lock/#the-wakelock-interface
class WakeLock final : public Bindings::GCAllocatedWrappable {
    WEB_WRAPPABLE(WakeLock, Bindings::GCAllocatedWrappable);
    GC_DECLARE_ALLOCATOR(WakeLock);

public:
    [[nodiscard]] static GC::Ref<WakeLock> create(Window&);

    void request(Bindings::WakeLockType type, GC::Ref<WebIDL::Promise>);

    void unregister_sentinel(WakeLockSentinel const&);
    void release_all_for_visibility_change();

private:
    explicit WakeLock(Window&);
    virtual void visit_edges(Cell::Visitor&) override;

    GC::Ref<Window> m_window;
    Vector<GC::Ref<WakeLockSentinel>> m_active_sentinels;
};

}
