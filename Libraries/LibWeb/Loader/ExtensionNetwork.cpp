/*
 * Copyright (c) 2026, cgx-webext contributors
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/Time.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/HTML/LocalNavigable.h>
#include <LibWeb/HTML/Scripting/Environments.h>
#include <LibWeb/Internals/ExtensionBridge.h>
#include <LibWeb/Loader/ExtensionNetwork.h>
#include <LibWeb/Page/Page.h>

namespace Web::ExtensionNetwork {

// The settings object of the document or worker that made the request, if it lives in this process.
static GC::Ptr<HTML::EnvironmentSettingsObject> request_settings(Fetch::Infrastructure::Request const& request)
{
    if (!request.client().has_value())
        return {};
    if (auto const* address = request.client()->get_pointer<HTML::EnvironmentSettingsObjectAddress>())
        return HTML::environment_settings_object_at(*address);
    return {};
}

// The page a request is made in: its client's, or that of the frame it is made in or loads into.
static GC::Ptr<Page> request_page(Fetch::Infrastructure::Request const& request)
{
    if (auto settings = request_settings(request))
        return &settings->page();

    Optional<HTML::CrossProcessId> navigable_id;
    if (auto const& target = request.extension_navigation_target(); target.has_value())
        navigable_id = target->navigable_id;
    else if (auto const& client = request.client_snapshot())
        navigable_id = client->navigable_id;
    if (navigable_id.has_value()) {
        if (auto navigable = HTML::local_navigable_with_id(*navigable_id))
            return &navigable->page();
    }
    return {};
}

class Host final : public Fetch::ExtensionHooks::Host {
public:
    virtual bool report_stage(Fetch::Infrastructure::Request const& request, u64 token, StringView stage, Optional<HTML::CrossProcessId> navigable_id, JsonObject const& details) override
    {
        auto page = request_page(request);
        if (!page)
            return false;
        page->client().page_did_report_extension_network_stage(token, stage, navigable_id, details.serialized());
        return true;
    }

    virtual bool may_fetch_without_cors(Fetch::Infrastructure::Request const& request, URL::Origin const& origin) override
    {
        if (!Internals::ExtensionBridge::is_extension_origin(origin))
            return false;
        auto settings = request_settings(request);
        if (!settings)
            return false;
        auto bridge = Internals::ExtensionBridge::for_extension_page_client(*settings);
        return bridge && bridge->may_fetch_without_cors(request.current_url());
    }

    virtual Optional<ExtensionResource> request_extension_resource(Fetch::Infrastructure::Request const& request, URL::URL const& url, ByteString const& initiator_origin) override
    {
        auto page = request_page(request);
        if (!page)
            return {};
        return page->client().page_did_request_extension_resource(url, initiator_origin);
    }
};

// NB: Fetching asks the host whenever a request concerns extensions, so it is there before any document loads.
static struct HostInstaller {
    HostInstaller() { Fetch::ExtensionHooks::set_host(&host); }
    Host host;
} s_host_installer;

void notify_navigation(Page& page, HTML::CrossProcessId navigable_id, StringView event, URL::URL const& url, Optional<HTML::CrossProcessId> document_id)
{
    if ((interest() & navigation_interest) == 0)
        return;
    JsonObject details;
    details.set("event"sv, event);
    details.set("url"sv, url.serialize());
    details.set("timeStamp"sv, UnixDateTime::now().milliseconds_since_epoch());
    if (document_id.has_value())
        details.set("documentId"sv, MUST(String::formatted("{}", document_id->local_id)));
    page.client().page_did_report_extension_network_stage(0, "navigation"sv, navigable_id, details.serialized());
}

void notify_navigation(DOM::Document& document, StringView event)
{
    if ((interest() & navigation_interest) == 0)
        return;
    // Only a navigable's own document navigates; one without an id never was one.
    auto navigable = document.navigable();
    if (!navigable || !document.id_if_assigned().has_value())
        return;
    notify_navigation(document.page(), navigable->id(), event, document.url(), document.id_if_assigned());
}

}
