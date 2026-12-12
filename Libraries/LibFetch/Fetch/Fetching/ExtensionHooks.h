/*
 * Copyright (c) 2026, cgx-webext contributors
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/ByteBuffer.h>
#include <AK/ByteString.h>
#include <AK/Function.h>
#include <AK/JsonObject.h>
#include <AK/Optional.h>
#include <AK/String.h>
#include <LibFetch/Export.h>
#include <LibFetch/Fetch/Infrastructure/HTTP/Requests.h>
#include <LibURL/Origin.h>
#include <LibURL/URL.h>
#include <LibWebCommon/HTML/CrossProcessId.h>

// AD-HOC (cgx-webext): What fetching asks of browser extensions. Fetching knows no pages, so the renderer that hosts
// documents installs a host, which reports to the browser process for the page a request is made in.
//
// The browser process tells each renderer which stages of a request any extension cares about (webRequest,
// declarativeNetRequest). At those stages fetching describes the request to the browser process and, for the stages
// that can change it, waits for the answer.
namespace Web::Fetch::ExtensionHooks {

enum class Stage : u32 {
    BeforeRequest = 1 << 0,
    BeforeSendHeaders = 1 << 1,
    SendHeaders = 1 << 2,
    HeadersReceived = 1 << 3,
    AuthRequired = 1 << 4,
    BeforeRedirect = 1 << 5,
    ResponseStarted = 1 << 6,
    Completed = 1 << 7,
    ErrorOccurred = 1 << 8,
};

FETCH_API StringView stage_name(Stage);
FETCH_API Optional<Stage> stage_from_name(StringView);

// The stages to report, as a set of Stage bits. Zero (the default) means no extension is interested. Only the thread
// that installed the host (set_host) sees them: requests made on any other thread, such as a worker's, are not reported.
FETCH_API void set_interest(u32 stages);
FETCH_API u32 interest();
inline bool is_interested(Stage stage) { return (interest() & to_underlying(stage)) != 0; }

// An id for a request, unique among the browser's processes.
FETCH_API String next_request_id();

// A file of a browser extension, as the browser process serves it.
struct ExtensionResource {
    u16 status { 0 };
    String mime_type;
    Optional<String> content_security_policy;
    ByteBuffer body;
};

class FETCH_API Host {
public:
    virtual ~Host() = default;

    // Reports a stage of the request to the browser process, for the page the request is made in. A non-zero token
    // wants an answer (did_receive_answer). Returns false if the request belongs to no page.
    virtual bool report_stage(Infrastructure::Request const&, u64 token, StringView stage, Optional<HTML::CrossProcessId> navigable_id, JsonObject const& details) = 0;
    // Whether an extension's own page (background, popup, options) may fetch the URL without CORS.
    virtual bool may_fetch_without_cors(Infrastructure::Request const&, URL::Origin const& origin) = 0;
    // A file of an installed extension (chrome-extension:, moz-extension:), or nothing.
    virtual Optional<ExtensionResource> request_extension_resource(Infrastructure::Request const&, URL::URL const&, ByteString const& initiator_origin) = 0;
};

// Installs the host for the calling thread, which is then the one thread whose requests are reported.
FETCH_API void set_host(Host*);
FETCH_API Host* host();

// Reports a stage and waits for the browser process: `on_answer` gets its answer ({} to go on). `navigable_id` is the
// frame the request is made in, or the frame a navigation request loads into.
FETCH_API void ask(Infrastructure::Request const&, Stage, Optional<HTML::CrossProcessId> navigable_id, JsonObject const& details, Function<void(JsonObject)> on_answer);
// Zendia: asks the embedder of the page the request is made in, whatever extensions care about, under a stage name
// of its own (such as "zendiaHttpAuth"); `on_answer` gets {} when no page or embedder answers.
FETCH_API void ask_embedder(Infrastructure::Request const&, StringView stage, Optional<HTML::CrossProcessId> navigable_id, JsonObject const& details, Function<void(JsonObject)> on_answer);
// Reports a stage nothing can be changed at.
FETCH_API void notify(Infrastructure::Request const&, Stage, Optional<HTML::CrossProcessId> navigable_id, JsonObject const& details);

// The browser process answered ask().
FETCH_API void did_receive_answer(u64 token, StringView answer_json);

}
