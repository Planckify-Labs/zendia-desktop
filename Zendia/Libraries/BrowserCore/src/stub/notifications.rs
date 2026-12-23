/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Core handling for web notifications (`notifications.rs`): queue management, fullscreen and Do Not Disturb holding,
//! platform delivery with Zendia toast fallback, and click-to-focus across tabs and spaces.

use super::StubBackend;
use crate::BrowserCore;
use crate::commands::{Command, CommandError, CommandResult};
use crate::events::{Event, ViewRequest};
use crate::model::TabId;
use crate::notifications::{
    EnqueueResult, NotificationBackend, NotificationBackendEvent, NotificationDelivery, NotificationQueue,
    NotificationReport, WebNotification, is_from_extension,
};
use std::sync::Arc;

impl StubBackend {
    /// Installs the platform notification backend (`org.freedesktop.Notifications` on Linux, etc.).
    pub fn set_notification_backend(&self, backend: Arc<dyn NotificationBackend>) {
        *self
            .notification_backend
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(backend);
    }

    pub(crate) fn current_notification_backend(&self) -> Option<Arc<dyn NotificationBackend>> {
        self.notification_backend
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// Tells whoever showed notification `id`, the engine for a page's or the extension service for an extension's, what
    /// became of it. Returns whether there was anyone to tell.
    fn report_notification(&self, id: u64, report: NotificationReport) -> bool {
        if is_from_extension(id) {
            let Some(source) = self.current_extension_source() else {
                return false;
            };
            source.notification_event(id, report);
            return true;
        }
        let Some(source) = self.current_tab_source() else {
            return false;
        };
        match report {
            NotificationReport::Shown => source.notification_shown(id),
            NotificationReport::Failed => source.notification_failed(id),
            NotificationReport::Clicked => source.notification_clicked(id),
            // Pages' notifications have no buttons.
            NotificationReport::ButtonClicked(_) => {}
            NotificationReport::Closed { by_user } => source.notification_closed(id, by_user),
        }
        true
    }

    fn sync_and_publish_notifications(&self) {
        let (active, held_count) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.web_notifications = state.notification_queue.active.clone();
            state.model.held_web_notifications_count = state.notification_queue.held_count();
            (
                state.model.web_notifications.clone(),
                state.model.held_web_notifications_count,
            )
        };
        self.bus.publish(Event::WebNotificationsChanged { active, held_count });
    }

    /// Feeds a `notification_show` request from the engine into the core notification queue.
    pub fn feed_notification_show(&self, mut notification: WebNotification) {
        let result = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if notification.icon.is_none()
                && let Some(tab_id) = notification.tab_id
            {
                notification.icon = state.model.tab(tab_id).and_then(|t| t.favicon_image.clone());
            }
            let hold = NotificationQueue::should_hold(
                state.model.window_fullscreen,
                state.model.settings.notifications_hold_in_fullscreen,
                state.model.settings.notifications_do_not_disturb,
            );
            let result = state.notification_queue.enqueue(notification, hold);
            state.model.web_notifications = state.notification_queue.active.clone();
            state.model.held_web_notifications_count = state.notification_queue.held_count();
            result
        };
        self.sync_and_publish_notifications();

        if let EnqueueResult::Deliver(to_deliver) = result {
            self.deliver_web_notification(to_deliver);
        }
    }

    /// Delivers one notification via the platform backend, falling back to a Zendia in-window toast when no platform
    /// service is available or refuses the call.
    fn deliver_web_notification(&self, notification: WebNotification) {
        let id = notification.id;
        if let Some(backend) = self.current_notification_backend()
            && backend.is_available()
            && backend.show(&notification).is_ok()
        {
            return;
        }
        // No desktop notification service (or Notify failed): show as a Zendia Liquid Glass notification toast.
        let marked = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.notification_queue.mark_fallback_toast(id)
        };
        if marked {
            self.sync_and_publish_notifications();
            self.report_notification(id, NotificationReport::Shown);
        } else {
            self.report_notification(id, NotificationReport::Failed);
        }
    }

    /// Feeds a `notification_close` request from the engine (e.g. `notification.close()` in JS or replacement).
    pub fn feed_notification_close(&self, id: u64) {
        let removed = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.notification_queue.remove(id)
        };
        let Some(removed) = removed else {
            return;
        };
        self.sync_and_publish_notifications();
        match removed.delivery {
            NotificationDelivery::System => {
                if let Some(backend) = self.current_notification_backend() {
                    backend.close(id);
                } else {
                    self.report_notification(id, NotificationReport::Closed { by_user: false });
                }
            }
            NotificationDelivery::Held | NotificationDelivery::FallbackToast => {
                self.report_notification(id, NotificationReport::Closed { by_user: false });
            }
        }
    }

    /// Processes an asynchronous callback event from the platform [`NotificationBackend`].
    pub fn feed_notification_backend_event(&self, event: NotificationBackendEvent) {
        match event {
            NotificationBackendEvent::Shown(id) => {
                self.report_notification(id, NotificationReport::Shown);
            }
            NotificationBackendEvent::Failed(id) => {
                let marked = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.notification_queue.mark_fallback_toast(id)
                };
                if marked {
                    self.sync_and_publish_notifications();
                    self.report_notification(id, NotificationReport::Shown);
                } else {
                    self.report_notification(id, NotificationReport::Failed);
                }
            }
            NotificationBackendEvent::Clicked(id) => {
                let tab_id = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.notification_queue.active_by_id(id).and_then(|n| n.tab_id)
                };
                if !self.report_notification(id, NotificationReport::Clicked)
                    && let Some(tab_id) = tab_id
                {
                    let _ = self.focus_tab_and_space(tab_id);
                }
            }
            NotificationBackendEvent::ButtonClicked { id, button } => {
                self.report_notification(id, NotificationReport::ButtonClicked(button));
            }
            NotificationBackendEvent::Closed { id, by_user } => {
                let removed = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.notification_queue.remove(id).is_some()
                };
                if removed {
                    self.sync_and_publish_notifications();
                }
                self.report_notification(id, NotificationReport::Closed { by_user });
            }
        }
    }

    /// Releases any web notifications held during fullscreen or Do Not Disturb, if neither hold condition applies now.
    pub fn flush_held_web_notifications_if_unheld(&self) {
        let released = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let still_held = NotificationQueue::should_hold(
                state.model.window_fullscreen,
                state.model.settings.notifications_hold_in_fullscreen,
                state.model.settings.notifications_do_not_disturb,
            );
            if still_held || state.notification_queue.held_count() == 0 {
                return;
            }
            state.notification_queue.release_held()
        };
        self.sync_and_publish_notifications();
        for notification in released {
            self.deliver_web_notification(notification);
        }
    }

    /// Unconditionally releases all currently held web notifications.
    pub fn flush_held_web_notifications(&self) {
        let released = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.notification_queue.held_count() == 0 {
                return;
            }
            state.notification_queue.release_held()
        };
        self.sync_and_publish_notifications();
        for notification in released {
            self.deliver_web_notification(notification);
        }
    }

    /// Switches to `tab_id`'s space (when different from the active space), activates `tab_id`, and requests OS window
    /// focus. Used by notification click focus and the sharing card's focus action.
    pub(crate) fn focus_tab_and_space(&self, tab_id: TabId) -> CommandResult {
        let space_switch = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(tab) = state.model.tab(tab_id).cloned() else {
                return Err(CommandError::TargetNotFound {
                    command: "notification.focus_tab".to_string(),
                    target: format!("tab {}", tab_id.0),
                });
            };
            if let Some(space_id) = tab.space_id
                && state.model.active_space != Some(space_id)
            {
                state.model.active_space = Some(space_id);
                if let Some(window) = state.model.windows.first_mut() {
                    window.active_space = Some(space_id);
                }
                Some(space_id)
            } else {
                None
            }
        };
        if let Some(space_id) = space_switch {
            self.bus.publish(Event::SpaceSwitched { space_id });
        }
        if let Some(source) = self.current_tab_source() {
            source.activate_tab(tab_id)?;
        } else {
            self.feed_tab_activated(Some(tab_id));
        }
        self.request_view(ViewRequest::FocusWindow);
        Ok(())
    }

    pub(crate) fn handle_notifications_command(&self, command: Command) -> CommandResult {
        match command {
            Command::NotificationClick { id } => {
                let removed = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.notification_queue.remove(id)
                };
                if removed.is_some() {
                    self.sync_and_publish_notifications();
                }
                let tab_id = removed.as_ref().and_then(|n| n.tab_id);
                // Report click before close so NotificationManager dispatches JS `onclick` while the record exists.
                if self.report_notification(id, NotificationReport::Clicked) {
                    self.report_notification(id, NotificationReport::Closed { by_user: true });
                } else if let Some(tab_id) = tab_id {
                    self.focus_tab_and_space(tab_id)?;
                }
                Ok(())
            }
            Command::NotificationButtonClick { id, button } => {
                let removed = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.notification_queue.remove(id)
                };
                if removed.is_some() {
                    self.sync_and_publish_notifications();
                    self.report_notification(id, NotificationReport::ButtonClicked(button));
                    self.report_notification(id, NotificationReport::Closed { by_user: true });
                }
                Ok(())
            }
            Command::WebNotificationDismiss { id, by_user } => {
                let removed = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.notification_queue.remove(id)
                };
                if let Some(removed) = removed {
                    self.sync_and_publish_notifications();
                    match removed.delivery {
                        NotificationDelivery::System => {
                            if let Some(backend) = self.current_notification_backend() {
                                backend.close(id);
                            } else {
                                self.report_notification(id, NotificationReport::Closed { by_user });
                            }
                        }
                        NotificationDelivery::Held | NotificationDelivery::FallbackToast => {
                            self.report_notification(id, NotificationReport::Closed { by_user });
                        }
                    }
                }
                Ok(())
            }
            Command::NotificationFocusTab { tab_id } => self.focus_tab_and_space(tab_id),
            Command::NotificationOpenUrl { url, after } => {
                self.invoke(Command::TabNew {
                    url: Some(url),
                    after,
                    activate: true,
                })?;
                self.request_view(ViewRequest::FocusWindow);
                Ok(())
            }
            Command::NotificationsToggleDoNotDisturb => {
                let settings = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.settings.notifications_do_not_disturb =
                        !state.model.settings.notifications_do_not_disturb;
                    state.model.settings.clone()
                };
                self.bus.publish(Event::BrowserSettingsChanged {
                    settings: settings.clone(),
                });
                if !settings.notifications_do_not_disturb {
                    self.flush_held_web_notifications_if_unheld();
                }
                Ok(())
            }
            Command::NotificationsFlushHeld => {
                self.flush_held_web_notifications();
                Ok(())
            }
            _ => unreachable!("non-notification command routed to handle_notifications_command"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notifications::NotificationDirection;
    use std::sync::Mutex;

    struct RecordingBackend {
        available: bool,
        shown: Mutex<Vec<u64>>,
        closed: Mutex<Vec<u64>>,
    }

    impl NotificationBackend for RecordingBackend {
        fn is_available(&self) -> bool {
            self.available
        }

        fn show(&self, notification: &WebNotification) -> Result<(), String> {
            if !self.available {
                return Err("unavailable".to_string());
            }
            self.shown.lock().unwrap().push(notification.id);
            Ok(())
        }

        fn close(&self, id: u64) {
            self.closed.lock().unwrap().push(id);
        }
    }

    fn make_notification(id: u64, tab_id: Option<TabId>) -> WebNotification {
        WebNotification {
            id,
            page_id: 1,
            tab_id,
            replaces: None,
            attribution: "chat.example.org".to_string(),
            title: format!("Message #{id}"),
            body: "Hello from the site".to_string(),
            tag: String::new(),
            language: "en".to_string(),
            direction: NotificationDirection::Auto,
            silent: None,
            require_interaction: false,
            renotify: false,
            icon: None,
            buttons: Vec::new(),
            delivery: NotificationDelivery::System,
        }
    }

    #[test]
    fn falls_back_to_zendia_toast_when_no_platform_daemon_exists() {
        let core = StubBackend::new();
        core.set_notification_backend(Arc::new(RecordingBackend {
            available: false,
            shown: Mutex::new(Vec::new()),
            closed: Mutex::new(Vec::new()),
        }));

        let target_tab = core
            .model()
            .tabs
            .iter()
            .find(|t| t.space_id != core.model().active_space && t.space_id.is_some())
            .map(|t| (t.id, t.space_id.unwrap()))
            .expect("sample model has a tab in another space");

        core.feed_notification_show(make_notification(11, Some(target_tab.0)));
        let model = core.model();
        assert_eq!(model.web_notifications.len(), 1);
        assert_eq!(model.web_notifications[0].delivery, NotificationDelivery::FallbackToast);

        // Clicking the fallback toast switches BOTH the space and the active tab.
        core.invoke(Command::NotificationClick { id: 11 }).unwrap();
        let after = core.model();
        assert!(after.web_notifications.is_empty());
        assert_eq!(after.active_tab, Some(target_tab.0));
        assert_eq!(after.active_space, Some(target_tab.1));
    }

    #[test]
    fn holds_notifications_in_fullscreen_and_dnd_then_flushes() {
        let core = StubBackend::new();
        let backend = Arc::new(RecordingBackend {
            available: true,
            shown: Mutex::new(Vec::new()),
            closed: Mutex::new(Vec::new()),
        });
        core.set_notification_backend(Arc::clone(&backend) as Arc<dyn NotificationBackend>);

        core.set_window_fullscreen(true);
        core.feed_notification_show(make_notification(20, None));
        assert_eq!(core.model().held_web_notifications_count, 1);
        assert!(backend.shown.lock().unwrap().is_empty());

        core.set_window_fullscreen(false);
        assert_eq!(core.model().held_web_notifications_count, 0);
        assert_eq!(*backend.shown.lock().unwrap(), vec![20]);

        core.invoke(Command::NotificationsToggleDoNotDisturb).unwrap();
        core.feed_notification_show(make_notification(21, None));
        assert_eq!(core.model().held_web_notifications_count, 1);
        assert_eq!(*backend.shown.lock().unwrap(), vec![20]);

        core.invoke(Command::NotificationsToggleDoNotDisturb).unwrap();
        assert_eq!(core.model().held_web_notifications_count, 0);
        assert_eq!(*backend.shown.lock().unwrap(), vec![20, 21]);
    }
}
