/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/Function.h>
#include <AK/LexicalPath.h>
#include <AK/Noncopyable.h>
#include <AK/NonnullOwnPtr.h>
#include <AK/NonnullRefPtr.h>
#include <AK/kmalloc.h>
#include <LibDatabase/Database.h>
#include <LibThreading/Thread.h>
#include <LibWebView/Export.h>

namespace WebView {

// Reads much of a database on a thread of its own, over a connection of its own. The browsing database can hold
// gigabytes, which take many seconds to read from the disk after the computer started, and the main thread of Hub has
// to answer the UI and every page meanwhile.
class WEBVIEW_API BackgroundDatabaseRead {
    AK_MAKE_NONCOPYABLE(BackgroundDatabaseRead);
    AK_MAKE_NONMOVABLE(BackgroundDatabaseRead);

public:
    AK_ALLOC_WITH_KMALLOC;

    // Calls read on the thread, unless the database can't be opened, and then on_finished on the event loop of the
    // caller. The two may only share what can go from one thread to another.
    static ErrorOr<NonnullOwnPtr<BackgroundDatabaseRead>> start(LexicalPath const& database_path, Function<void(Database::Database&)> read, Function<void()> on_finished);

    // Interrupts a read that is under way, whose on_finished is not called then.
    ~BackgroundDatabaseRead();

private:
    struct State;

    BackgroundDatabaseRead(NonnullRefPtr<State>, NonnullRefPtr<Threading::Thread>);

    NonnullRefPtr<State> m_state;
    NonnullRefPtr<Threading::Thread> m_thread;
};

}
