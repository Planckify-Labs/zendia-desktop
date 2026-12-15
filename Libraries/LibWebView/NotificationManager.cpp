/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <LibGfx/Bitmap.h>
#include <LibURL/Parser.h>
#include <LibWebView/Application.h>
#include <LibWebView/CanonicalTraversable.h>
#include <LibWebView/NotificationAttribution.h>
#include <LibWebView/NotificationManager.h>
#include <LibWebView/ServiceWorkerRegistry.h>
#include <LibWebView/ViewImplementation.h>
#include <LibWebView/WebContentPage.h>

namespace WebView {

NotificationManager& NotificationManager::the()
{
    static auto& manager = *new NotificationManager;
    return manager;
}

NotificationBackend& NotificationManager::backend()
{
    if (!m_backend)
        set_backend(Application::the().create_notification_backend());
    return *m_backend;
}

void NotificationManager::set_backend(NonnullOwnPtr<NotificationBackend> backend)
{
    m_backend = move(backend);
    install_backend_callbacks();
}

void NotificationManager::install_backend_callbacks()
{
    m_backend->on_shown = [this](u64 id) { backend_did_show(id); };
    m_backend->on_failed = [this](u64 id) { backend_did_fail(id); };
    m_backend->on_clicked = [this](u64 id) { backend_did_click(id); };
    m_backend->on_closed = [this](u64 id, NotificationBackend::ByUser by_user) { backend_did_close(id, by_user); };
}

void NotificationManager::show(WebContentPage& page, u64 page_notification_id, Web::HTML::CrossProcessId document_id, URL::Origin top_level_origin, Web::NotificationsAPI::NotificationData data, RefPtr<Gfx::Bitmap const> icon)
{
    // Only the page that shows the tab's document may notify for that document. A page hosting a cross-site frame
    // in the tab has its own process, and its renderer refuses the notification; one that asks anyway is misbehaving,
    // and would have the frame's notification attributed to the site it's embedded in.
    if (!page.displays_tab()) {
        page.client().did_misbehave("did_request_show_notification"sv, "notification from a page that doesn't display its tab"sv);
        return;
    }

    // The renderer scales icons down before sending them; one that didn't is sending more than any backend takes.
    if (icon && (icon->width() > icon_maximum_side || icon->height() > icon_maximum_side))
        icon = nullptr;

    // The notification belongs to the top-level origin the browser knows its document by, never to one the page
    // reports. (An origin, not a URL's: An opaque origin, which file: pages have, is the same one for the life of the
    // document, where a URL would make a fresh one on every ask.)
    auto url = page.view().url();
    auto origin = move(top_level_origin);

    Record record {
        .id = m_next_id++,
        .page = page,
        .page_id = page.id(),
        .page_notification_id = page_notification_id,
        .document_id = document_id,
        .origin = origin,
        .origin_url = URL::Parser::basic_parse(origin.serialize()).value_or(url),
        .traversable = page.traversable().make_weak_ptr<CanonicalTraversable>(),
        .tag = data.tag,
        .is_private = page.view().session().is_private(),
        .service_worker = {},
    };

    // Same origin and same tag take the place of the earlier notification (the spec's oldNotification): Its page
    // hears that it closed, and the platform replaces it in place.
    Optional<u64> replaces;
    if (!data.tag.is_empty()) {
        for (size_t index = 0; index < m_records.size(); ++index) {
            auto const& existing = m_records[index];
            if (existing.tag == data.tag && existing.is_private == record.is_private && existing.origin.is_same_origin(origin)) {
                replaces = existing.id;
                report_closed(existing, false);
                m_records.remove(index);
                break;
            }
        }
    }

    // An origin shows a bounded number of notifications at a time; the oldest makes room for a new one.
    size_t live_for_origin = 0;
    for (auto const& existing : m_records) {
        if (existing.is_private == record.is_private && existing.origin.is_same_origin(origin))
            ++live_for_origin;
    }
    while (live_for_origin >= max_live_notifications_per_origin) {
        for (size_t index = 0; index < m_records.size(); ++index) {
            if (m_records[index].is_private == record.is_private && m_records[index].origin.is_same_origin(origin)) {
                close_record_from_browser(index);
                --live_for_origin;
                break;
            }
        }
    }

    auto id = record.id;
    m_records.append(move(record));
    backend().show(PlatformNotification {
        .id = id,
        .page_id = page.id(),
        .replaces = replaces,
        .data = move(data),
        .attribution = attribution_for_origin(origin),
        .icon = move(icon),
    });
}

void NotificationManager::close(WebContentPage& page, u64 page_notification_id)
{
    if (auto index = index_of(page, page_notification_id); index.has_value())
        backend().close(m_records[*index].id);
}

Vector<u64> NotificationManager::ids_without_a_page_for_testing(Web::PageId page_id) const
{
    Vector<u64> ids;
    for (auto const& record : m_records) {
        if (record.page_id == page_id && !record.page)
            ids.append(record.id);
    }
    return ids;
}

void NotificationManager::abandon(WebContentPage& page, u64 page_notification_id)
{
    if (auto index = index_of(page, page_notification_id); index.has_value())
        m_records[*index].page = nullptr;
}

void NotificationManager::click_handled(WebContentPage& page, u64 page_notification_id, bool into_focus)
{
    // Only a click the browser sent can bring the tab into focus; the notification itself may be gone by now, since
    // a click takes it down.
    auto pending = m_clicks_awaiting_reply.find_first_index_if([&](auto const& reply) {
        return reply.page == &page && reply.page_notification_id == page_notification_id;
    });
    if (!pending.has_value())
        return;
    m_clicks_awaiting_reply.remove(*pending);
    if (into_focus)
        Application::the().focus_page_from_notification(page);
}

void NotificationManager::page_did_close(WebContentPage& page)
{
    // The notifications stay up; only their way back to the page is gone.
    for (auto& record : m_records) {
        if (record.page == &page)
            record.page = nullptr;
    }
    m_clicks_awaiting_reply.remove_all_matching([&](auto const& reply) { return reply.page == &page; });
}

void NotificationManager::reset_page_for_testing(WebContentPage& page)
{
    Vector<u64> live;
    for (auto const& record : m_records) {
        if (record.page_id == page.id())
            live.append(record.id);
    }
    for (auto id : live) {
        if (auto index = index_of(id); index.has_value()) {
            m_records.remove(*index);
            backend().close(id);
        }
    }
    m_clicks_awaiting_reply.remove_all_matching([&](auto const& reply) { return reply.page == &page; });
}

Optional<u64> NotificationManager::id_for(WebContentPage const& page, u64 page_notification_id) const
{
    if (auto index = index_of(page, page_notification_id); index.has_value())
        return m_records[*index].id;
    return {};
}

Optional<size_t> NotificationManager::index_of(u64 id) const
{
    for (size_t index = 0; index < m_records.size(); ++index) {
        if (m_records[index].id == id)
            return index;
    }
    return {};
}

Optional<size_t> NotificationManager::index_of(WebContentPage const& page, u64 page_notification_id) const
{
    for (size_t index = 0; index < m_records.size(); ++index) {
        auto const& record = m_records[index];
        if (record.page == &page && record.page_notification_id == page_notification_id)
            return index;
    }
    return {};
}

// Withdraws a notification the browser itself decided to drop, and tells its page.
void NotificationManager::close_record_from_browser(size_t index)
{
    auto record = m_records.take(index);
    backend().close(record.id);
    report_closed(record, false);
}

void NotificationManager::report_closed(Record const& record, bool by_user)
{
    if (record.page && record.page->is_open())
        record.page->async_notification_closed(record.page_notification_id, by_user);
}

void NotificationManager::backend_did_show(u64 id)
{
    auto index = index_of(id);
    if (!index.has_value())
        return;
    auto const& record = m_records[*index];
    if (record.page && record.page->is_open())
        record.page->async_notification_shown(record.page_notification_id);
}

void NotificationManager::backend_did_fail(u64 id)
{
    auto index = index_of(id);
    if (!index.has_value())
        return;
    auto record = m_records.take(*index);
    if (record.page && record.page->is_open())
        record.page->async_notification_show_failed(record.page_notification_id);
}

void NotificationManager::backend_did_click(u64 id)
{
    auto index = index_of(id);
    if (!index.has_value())
        return;

    // Zendia: a persistent notification's click goes to its registration's worker as notificationclick; with no worker
    // to take it, it opens the site.
    if (m_records[*index].service_worker.has_value()) {
        auto record = m_records.take(*index);
        auto& owner = *record.service_worker;
        if (owner.registry && owner.registry->zendia_dispatch_notification_event(owner.registration_id, "notificationclick"sv, owner.notification))
            return;
        Application::the().open_url_in_new_tab_from_notification(record.origin_url, record.page_id, nullptr, record.is_private);
        return;
    }

    auto const& record = m_records[*index];
    if (record.page && record.page->is_open()) {
        // The click is the user's, so the page may open a window from its handler: The UI process checks the
        // activation it granted, not the one the renderer reports.
        record.page->give_user_activation();
        // The renderer gives the notification's window activation too. The UI process keeps that window's sticky
        // activation for documents in other processes.
        record.page->give_sticky_activation_to_window_of(record.document_id);
        m_clicks_awaiting_reply.append({ record.page, record.page_notification_id });
        record.page->async_notification_clicked(record.page_notification_id);
        return;
    }

    // The page is gone, so the click opens the site instead; the notification has done its job.
    auto origin_url = record.origin_url;
    auto page_id = record.page_id;
    auto traversable = record.traversable;
    auto is_private = record.is_private;
    m_records.remove(*index);
    Application::the().open_url_in_new_tab_from_notification(origin_url, page_id, traversable.ptr(), is_private);
}

void NotificationManager::backend_did_close(u64 id, NotificationBackend::ByUser by_user)
{
    auto index = index_of(id);
    if (!index.has_value())
        return;
    auto record = m_records.take(*index);
    // Zendia: the user dismissing a persistent notification is its worker's notificationclose.
    if (record.service_worker.has_value() && by_user == NotificationBackend::ByUser::Yes && record.service_worker->registry)
        record.service_worker->registry->zendia_dispatch_notification_event(record.service_worker->registration_id, "notificationclose"sv, record.service_worker->notification);
    report_closed(record, by_user == NotificationBackend::ByUser::Yes);
}

static RefPtr<Gfx::Bitmap const> decode_service_worker_icon_bytes(ByteBuffer const& icon_bytes)
{
    if (icon_bytes.size() < 8)
        return nullptr;
    u32 width = 0;
    u32 height = 0;
    memcpy(&width, icon_bytes.data(), 4);
    memcpy(&height, icon_bytes.data() + 4, 4);
    if (width == 0 || height == 0 || width > static_cast<u32>(NotificationManager::icon_maximum_side) || height > static_cast<u32>(NotificationManager::icon_maximum_side))
        return nullptr;
    size_t expected_pixels = static_cast<size_t>(width) * static_cast<size_t>(height) * 4;
    if (icon_bytes.size() != 8 + expected_pixels)
        return nullptr;
    auto bitmap_or_error = Gfx::Bitmap::create(Gfx::BitmapFormat::BGRA8888, Gfx::AlphaType::Premultiplied, { static_cast<int>(width), static_cast<int>(height) });
    if (bitmap_or_error.is_error())
        return nullptr;
    auto bitmap = bitmap_or_error.release_value();
    auto const* src = icon_bytes.data() + 8;
    for (u32 y = 0; y < height; ++y)
        memcpy(bitmap->scanline_u8(static_cast<int>(y)), src + static_cast<size_t>(y) * static_cast<size_t>(width) * 4, static_cast<size_t>(width) * 4);
    return bitmap;
}

// Zendia: https://notifications.spec.whatwg.org/#notification-show-steps, for a persistent notification.
u64 NotificationManager::show_for_service_worker(ServiceWorkerRegistry& registry, u64 registration_id, URL::Origin const& origin, IsPrivate is_private, JsonObject notification, ByteBuffer icon_bytes)
{
    auto text = [&](StringView key) { return Utf16String::from_utf8(notification.get_string(key).value_or({})); };
    Web::NotificationsAPI::NotificationData data;
    data.title = text("title"sv);
    data.body = text("body"sv);
    data.tag = text("tag"sv);
    data.language = text("lang"sv);
    auto dir = notification.get_string("dir"sv).value_or({});
    data.direction = dir == "ltr"sv ? Web::Bindings::NotificationDirection::Ltr : dir == "rtl"sv ? Web::Bindings::NotificationDirection::Rtl : Web::Bindings::NotificationDirection::Auto;
    data.silent = notification.get_bool("silent"sv);
    data.require_interaction = notification.get_bool("requireInteraction"sv).value_or(false);
    data.renotify = notification.get_bool("renotify"sv).value_or(false);

    auto origin_url = URL::Parser::basic_parse(origin.serialize());
    Record record {
        .id = m_next_id++,
        .page = nullptr,
        .page_id = {},
        .page_notification_id = 0,
        .document_id = {},
        .origin = origin,
        .origin_url = origin_url.value_or(URL::about_blank()),
        .traversable = {},
        .tag = data.tag,
        .is_private = is_private,
        .service_worker = {},
    };
    notification.set("id"sv, record.id);
    record.service_worker = Record::ServiceWorkerOwner { registry.make_weak_ptr<ServiceWorkerRegistry>(), registration_id, notification };

    // 4. Let oldNotification be the notification in the list of notifications whose tag is notification's tag, and
    //    whose origin is same origin with notification's origin. 5. If oldNotification is non-null, replace it.
    Optional<u64> replaces;
    if (!data.tag.is_empty()) {
        for (size_t index = 0; index < m_records.size(); ++index) {
            auto const& existing = m_records[index];
            if (existing.tag == data.tag && existing.is_private == is_private && existing.origin.is_same_origin(origin)) {
                replaces = existing.id;
                report_closed(existing, false);
                m_records.remove(index);
                break;
            }
        }
    }
    size_t live_for_origin = 0;
    for (auto const& existing : m_records) {
        if (existing.is_private == is_private && existing.origin.is_same_origin(origin))
            ++live_for_origin;
    }
    while (live_for_origin >= max_live_notifications_per_origin) {
        for (size_t index = 0; index < m_records.size(); ++index) {
            if (m_records[index].is_private == is_private && m_records[index].origin.is_same_origin(origin)) {
                close_record_from_browser(index);
                --live_for_origin;
                break;
            }
        }
    }

    auto icon = decode_service_worker_icon_bytes(icon_bytes);
    auto id = record.id;
    m_records.append(move(record));
    backend().show(PlatformNotification {
        .id = id,
        .page_id = {},
        .replaces = replaces,
        .data = move(data),
        .attribution = attribution_for_origin(origin),
        .icon = move(icon),
    });
    return id;
}

Vector<JsonObject> NotificationManager::service_worker_notifications(ServiceWorkerRegistry const& registry, u64 registration_id, StringView tag) const
{
    Vector<JsonObject> notifications;
    for (auto const& record : m_records) {
        if (!record.service_worker.has_value() || record.service_worker->registry.ptr() != &registry || record.service_worker->registration_id != registration_id)
            continue;
        if (!tag.is_empty() && record.tag != Utf16String::from_utf8(tag))
            continue;
        notifications.append(record.service_worker->notification);
    }
    return notifications;
}

void NotificationManager::close_service_worker_notification(ServiceWorkerRegistry const& registry, u64 registration_id, u64 id)
{
    // https://notifications.spec.whatwg.org/#close-steps
    // A persistent notification that the worker closes fires no notificationclose.
    auto index = index_of(id);
    if (!index.has_value())
        return;
    auto const& owner = m_records[*index].service_worker;
    if (!owner.has_value() || owner->registry.ptr() != &registry || owner->registration_id != registration_id)
        return;
    m_records.remove(*index);
    backend().close(id);
}

}
