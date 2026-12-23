/*
 * Copyright (c) 2026, cgx-webext contributors
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/Array.h>
#include <AK/HashMap.h>
#include <AK/JsonValue.h>
#include <AK/NeverDestroyed.h>
#include <LibCore/System.h>
#include <LibFetch/Fetch/Fetching/ExtensionHooks.h>

namespace Web::Fetch::ExtensionHooks {

static u32 s_interest = 0;
static u64 s_next_token = 1;
static u64 s_next_request = 1;
static Host* s_host = nullptr;

// Whether this is the thread that installed the host: the process's main thread, where its documents fetch and the
// browser process's answers arrive. Workers run on threads of their own and have no page to report to, so their requests
// reach the network without asking extensions. Asking from them would wait for an answer that never comes (and share
// this file's unlocked state across threads).
static thread_local bool s_is_host_thread { false };

static HashMap<u64, Function<void(JsonObject)>>& waiting()
{
    static NeverDestroyed<HashMap<u64, Function<void(JsonObject)>>> s_waiting;
    return *s_waiting;
}

static constexpr Array s_stages = {
    Stage::BeforeRequest,
    Stage::BeforeSendHeaders,
    Stage::SendHeaders,
    Stage::HeadersReceived,
    Stage::AuthRequired,
    Stage::BeforeRedirect,
    Stage::ResponseStarted,
    Stage::Completed,
    Stage::ErrorOccurred,
};

StringView stage_name(Stage stage)
{
    switch (stage) {
    case Stage::BeforeRequest:
        return "beforeRequest"sv;
    case Stage::BeforeSendHeaders:
        return "beforeSendHeaders"sv;
    case Stage::SendHeaders:
        return "sendHeaders"sv;
    case Stage::HeadersReceived:
        return "headersReceived"sv;
    case Stage::AuthRequired:
        return "authRequired"sv;
    case Stage::BeforeRedirect:
        return "beforeRedirect"sv;
    case Stage::ResponseStarted:
        return "responseStarted"sv;
    case Stage::Completed:
        return "completed"sv;
    case Stage::ErrorOccurred:
        return "errorOccurred"sv;
    }
    VERIFY_NOT_REACHED();
}

Optional<Stage> stage_from_name(StringView name)
{
    for (auto stage : s_stages) {
        if (stage_name(stage) == name)
            return stage;
    }
    return {};
}

void set_interest(u32 stages)
{
    s_interest = stages;
}

u32 interest()
{
    return s_is_host_thread ? s_interest : 0;
}

String next_request_id()
{
    return MUST(String::formatted("{}.{}", Core::System::getpid(), s_next_request++));
}

void set_host(Host* host)
{
    s_host = host;
    s_is_host_thread = true;
}

Host* host()
{
    return s_host;
}

void ask(Infrastructure::Request const& request, Stage stage, Optional<HTML::CrossProcessId> navigable_id, JsonObject const& details, Function<void(JsonObject)> on_answer)
{
    if (!is_interested(stage) || !s_host) {
        on_answer({});
        return;
    }
    auto token = s_next_token++;
    waiting().set(token, move(on_answer));
    if (!s_host->report_stage(request, token, stage_name(stage), navigable_id, details)) {
        if (auto answer = waiting().take(token); answer.has_value())
            (*answer)({});
    }
}

void ask_embedder(Infrastructure::Request const& request, StringView stage, Optional<HTML::CrossProcessId> navigable_id, JsonObject const& details, Function<void(JsonObject)> on_answer)
{
    if (!s_host || !s_is_host_thread) {
        on_answer({});
        return;
    }
    auto token = s_next_token++;
    waiting().set(token, move(on_answer));
    if (!s_host->report_stage(request, token, stage, navigable_id, details)) {
        if (auto answer = waiting().take(token); answer.has_value())
            (*answer)({});
    }
}

void notify(Infrastructure::Request const& request, Stage stage, Optional<HTML::CrossProcessId> navigable_id, JsonObject const& details)
{
    if (is_interested(stage) && s_host)
        (void)s_host->report_stage(request, 0, stage_name(stage), navigable_id, details);
}

void did_receive_answer(u64 token, StringView answer_json)
{
    auto on_answer = waiting().take(token);
    if (!on_answer.has_value())
        return;
    auto parsed = JsonValue::from_string(answer_json);
    (*on_answer)(!parsed.is_error() && parsed.value().is_object() ? parsed.value().as_object() : JsonObject {});
}

}
