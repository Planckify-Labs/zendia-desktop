/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/Atomic.h>
#include <AK/AtomicRefCounted.h>
#include <AK/OwnPtr.h>
#include <LibCore/EventLoop.h>
#include <LibCore/System.h>
#include <LibDatabase/Database.h>
#include <LibTest/TemporaryDirectory.h>
#include <LibTest/TestCase.h>
#include <LibWebView/BackgroundDatabaseRead.h>

struct Shared : public AtomicRefCounted<Shared> {
    Atomic<bool> has_started { false };
    i64 value { 0 };
};

static i64 first_value(Database::Database& database, StringView statement)
{
    i64 value = 0;
    auto id = MUST(database.prepare_statement(statement));
    // NB: An interrupted statement reports an error.
    (void)database.try_execute_statement(id, [&](auto statement_id) -> ErrorOr<void> {
        value = database.result_column<i64>(statement_id, 0);
        return {};
    });
    return value;
}

TEST_CASE(reads_what_another_connection_committed)
{
    Core::EventLoop event_loop;
    Test::TemporaryDirectory directory { "background-database-read"sv };
    auto database = TRY_OR_FAIL(Database::Database::create(directory.path().string(), "Test"sv));
    TRY_OR_FAIL(database->execute_raw("CREATE TABLE Numbers (value INTEGER); INSERT INTO Numbers VALUES (42);"));

    auto shared = adopt_ref(*new Shared);
    bool has_finished = false;
    auto read = TRY_OR_FAIL(WebView::BackgroundDatabaseRead::start(
        *database->database_path(),
        [shared](Database::Database& database) { shared->value = first_value(database, "SELECT value FROM Numbers;"sv); },
        [&] { has_finished = true; }));
    event_loop.spin_until([&] { return has_finished; });
    EXPECT_EQ(shared->value, 42);
}

TEST_CASE(the_end_of_a_read_may_destroy_it)
{
    Core::EventLoop event_loop;
    Test::TemporaryDirectory directory { "background-database-read"sv };
    auto database = TRY_OR_FAIL(Database::Database::create(directory.path().string(), "Test"sv));

    OwnPtr<WebView::BackgroundDatabaseRead> read;
    bool has_finished = false;
    read = TRY_OR_FAIL(WebView::BackgroundDatabaseRead::start(
        *database->database_path(), [](auto&) { }, [&] {
            read = nullptr;
            has_finished = true; }));
    event_loop.spin_until([&] { return has_finished; });
    EXPECT(!read);
}

TEST_CASE(a_read_that_is_not_wanted_any_more_ends_right_away)
{
    Core::EventLoop event_loop;
    Test::TemporaryDirectory directory { "background-database-read"sv };
    auto database = TRY_OR_FAIL(Database::Database::create(directory.path().string(), "Test"sv));

    auto shared = adopt_ref(*new Shared);
    bool has_finished = false;
    OwnPtr<WebView::BackgroundDatabaseRead> read = TRY_OR_FAIL(WebView::BackgroundDatabaseRead::start(
        *database->database_path(),
        [shared](Database::Database& database) {
            shared->has_started = true;
            // NB: Two statements that never end by themselves, the second of which starts after an interrupt.
            for (auto i = 0; i < 2; ++i)
                (void)first_value(database, "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n) SELECT COUNT(*) FROM n;"sv);
        },
        [&] { has_finished = true; }));
    while (!shared->has_started)
        MUST(Core::System::sleep_ms(1));
    read = nullptr;
    event_loop.pump(Core::EventLoop::WaitMode::PollForEvents);
    EXPECT(!has_finished);
}
