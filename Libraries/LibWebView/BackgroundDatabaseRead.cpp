/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/AtomicRefCounted.h>
#include <AK/Mutex.h>
#include <LibCore/EventLoop.h>
#include <LibCore/System.h>
#include <LibWebView/BackgroundDatabaseRead.h>

namespace WebView {

struct BackgroundDatabaseRead::State : public AtomicRefCounted<State> {
    Mutex mutex;
    // The connection while the thread reads from it.
    Database::Database* database { nullptr };
    bool is_cancelled { false };

    // Only used on the event loop of the caller.
    Function<void()> on_finished;
};

ErrorOr<NonnullOwnPtr<BackgroundDatabaseRead>> BackgroundDatabaseRead::start(LexicalPath const& database_path, Function<void(Database::Database&)> read, Function<void()> on_finished)
{
    auto state = adopt_ref(*new State);
    state->on_finished = move(on_finished);

    auto thread = TRY(Threading::Thread::try_create("Database read"sv, [state, read = move(read), directory = database_path.dirname(), name = ByteString { database_path.title() }, event_loop = Core::EventLoop::current_weak()]() mutable -> intptr_t {
        {
            auto database = Database::Database::create(directory, name);
            if (database.is_error()) {
                warnln("Unable to open the database {} to read from it in the background: {}", name, database.error());
            } else {
                auto may_read = [&] {
                    MutexLocker locker(state->mutex);
                    if (!state->is_cancelled)
                        state->database = database.value().ptr();
                    return !state->is_cancelled;
                }();
                if (may_read)
                    read(*database.value());
                MutexLocker locker(state->mutex);
                state->database = nullptr;
            }
        }
        // NB: What the function holds goes before the caller hears of the end.
        read = nullptr;
        event_loop->deferred_invoke([state] {
            // NB: The callback may destroy the read, which takes the callback away.
            if (auto on_finished = move(state->on_finished))
                on_finished();
        });
        return 0;
    }));
    TRY(thread->try_start());
    return adopt_nonnull_own_or_enomem(new (nothrow) BackgroundDatabaseRead(move(state), move(thread)));
}

BackgroundDatabaseRead::BackgroundDatabaseRead(NonnullRefPtr<State> state, NonnullRefPtr<Threading::Thread> thread)
    : m_state(move(state))
    , m_thread(move(thread))
{
}

BackgroundDatabaseRead::~BackgroundDatabaseRead()
{
    m_state->on_finished = nullptr;
    // NB: An interrupt only ends the statement that runs, and the thread may be about to start its next one.
    while (!m_thread->has_exited()) {
        {
            MutexLocker locker(m_state->mutex);
            m_state->is_cancelled = true;
            if (m_state->database)
                m_state->database->interrupt();
        }
        (void)Core::System::sleep_ms(1);
    }
    (void)m_thread->join();
}

}
