/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/NeverDestroyed.h>
#include <LibWeb/HTML/Scripting/Environments.h>
#include <LibWeb/Page/Page.h>
#include <LibWeb/ServiceWorker/ServiceWorkerGlobalScope.h>
#include <LibWeb/ServiceWorker/ZendiaServiceWorker.h>

namespace Web::ServiceWorker {

extern "C" {
// Defined in Bindings/Rust/src/service_worker/zendia_requests.rs.
void web_rust_zendia_service_worker_request_settled(u64 request_id, ReadonlyBytes answer, ReadonlyBytes bytes);
u64 web_rust_zendia_dispatch_functional_event(HTML::EnvironmentSettingsObject&, DOM::EventTarget* global, ReadonlyBytes type, ReadonlyBytes details, ReadonlyBytes bytes, void* ctx, void (*on_pending_events_changed)(void*, bool));

// Called by Bindings/Rust/src/service_worker/zendia_requests.rs.
void web_zendia_service_worker_request(HTML::EnvironmentSettingsObject* settings_object, u64 request_id, u64 registration_id, ReadonlyBytes kind, ReadonlyBytes details, ReadonlyBytes bytes);
}

// NB: Set once, while the process starts, before any agent runs; read from every agent's thread after that.
static NeverDestroyed<ZendiaServiceWorkerRequestHandler> s_request_handler;

void set_zendia_service_worker_request_handler(ZendiaServiceWorkerRequestHandler handler)
{
    *s_request_handler = move(handler);
}

void web_zendia_service_worker_request(HTML::EnvironmentSettingsObject* settings_object, u64 request_id, u64 registration_id, ReadonlyBytes kind, ReadonlyBytes details, ReadonlyBytes bytes)
{
    if (!*s_request_handler)
        return;
    auto& settings = *settings_object;
    auto buffer = ByteBuffer::copy(bytes).release_value_but_fixme_should_propagate_errors();
    (*s_request_handler)(settings.page(), settings.id, request_id, registration_id, String::from_utf8_with_replacement_character(StringView { kind }), String::from_utf8_with_replacement_character(StringView { details }), move(buffer));
}

void zendia_service_worker_request_settled(u64 request_id, StringView answer_json, ReadonlyBytes bytes)
{
    web_rust_zendia_service_worker_request_settled(request_id, answer_json.bytes(), bytes);
}

u64 zendia_dispatch_functional_event(ServiceWorkerGlobalScope& global, StringView type, StringView details_json, ReadonlyBytes bytes, void* ctx, void (*on_pending_events_changed)(void*, bool))
{
    auto& settings_object = HTML::relevant_settings_object(global);
    return web_rust_zendia_dispatch_functional_event(settings_object, &global, type.bytes(), details_json.bytes(), bytes, ctx, on_pending_events_changed);
}

}
