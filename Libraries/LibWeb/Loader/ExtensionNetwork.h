/*
 * Copyright (c) 2026, cgx-webext contributors
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/StringView.h>
#include <LibFetch/Fetch/Fetching/ExtensionHooks.h>
#include <LibURL/URL.h>
#include <LibWeb/Export.h>
#include <LibWeb/Forward.h>
#include <LibWebCommon/HTML/CrossProcessId.h>

// AD-HOC (cgx-webext): Lets browser extensions watch and change network requests (webRequest, declarativeNetRequest)
// and navigations (webNavigation).
//
// Fetching asks extensions through Fetch::ExtensionHooks, which knows no pages. This renderer's host maps a request to
// the page it is made in and reports to the browser process through that page.
namespace Web::ExtensionNetwork {

using Fetch::ExtensionHooks::did_receive_answer;
using Fetch::ExtensionHooks::interest;
using Fetch::ExtensionHooks::is_interested;
using Fetch::ExtensionHooks::next_request_id;
using Fetch::ExtensionHooks::set_interest;
using Fetch::ExtensionHooks::Stage;
using Fetch::ExtensionHooks::stage_from_name;
using Fetch::ExtensionHooks::stage_name;

// Set in the interest when extensions want to hear about navigations (webNavigation).
inline constexpr u32 navigation_interest = 1u << 16;
// Reports a step of a document's life: "beforeNavigate", "committed", "domContentLoaded", "completed",
// "historyStateUpdated" or "referenceFragmentUpdated".
WEB_API void notify_navigation(Page&, HTML::CrossProcessId navigable_id, StringView event, URL::URL const&, Optional<HTML::CrossProcessId> document_id = {});
WEB_API void notify_navigation(DOM::Document&, StringView event);

}
