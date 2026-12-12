/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/ByteBuffer.h>
#include <AK/Function.h>
#include <AK/String.h>
#include <LibWeb/Export.h>
#include <LibWeb/Forward.h>
#include <LibWebCommon/HTML/Scripting/EnvironmentId.h>

namespace Web::ServiceWorker {

// Zendia: The service worker APIs that Zendia adds (Push, the notifications of a service worker registration,
// Clients.openWindow() and WindowClient.focus()) ask the Hub through the page of the asking environment, a window's
// page or a worker's. The process that hosts both kinds of page tells LibWeb how to reach the Hub from each.
using ZendiaServiceWorkerRequestHandler = Function<void(Page&, HTML::EnvironmentId const&, u64 request_id, u64 registration_id, String kind, String details_json, ByteBuffer bytes)>;
WEB_API void set_zendia_service_worker_request_handler(ZendiaServiceWorkerRequestHandler);

// The Hub answered a request of this process.
WEB_API void zendia_service_worker_request_settled(u64 request_id, StringView answer_json, ReadonlyBytes bytes);

// Dispatches a functional event that the browser sends the service worker ("push", "notificationclick",
// "notificationclose"). Returns the id of the event in the worker's set of extended events, or 0 if it is not in it.
WEB_API u64 zendia_dispatch_functional_event(ServiceWorkerGlobalScope&, StringView type, StringView details_json, ReadonlyBytes bytes, void* ctx, void (*on_pending_events_changed)(void*, bool has_pending_events));

}
