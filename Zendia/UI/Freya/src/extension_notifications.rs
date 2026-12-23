/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Extensions' notifications (`chrome.notifications`), shown the way pages' are: by the desktop, or in the window when
//! there is no service for it, and held while Do Not Disturb is on.

use crate::ui::extensions::icon::icon_pixels;
use serde_json::{Value, json};
use std::collections::HashMap;
use zendia_browser_core::modules::ExtensionIcon;
use zendia_browser_core::notifications::{
    EXTENSION_NOTIFICATION_IDS, NOTIFICATION_ICON_MAX_SIDE, NotificationDelivery, NotificationDirection,
    NotificationReport, WebNotification,
};

/// As many as Chrome shows.
const MAX_BUTTONS: usize = 2;

/// Which extension showed which notification, under the name the extension gave it.
#[derive(Default)]
pub struct ExtensionNotifications {
    count: u64,
    owners: HashMap<u64, (String, String)>,
}

impl ExtensionNotifications {
    /// A number for a notification about to be shown, and the one it replaces: the same extension's with the same name.
    pub fn add(&mut self, extension_id: &str, name: &str) -> (u64, Option<u64>) {
        let replaces = self.find(extension_id, name);
        if let Some(old) = replaces {
            self.owners.remove(&old);
        }
        let id = EXTENSION_NOTIFICATION_IDS + self.count;
        self.count += 1;
        self.owners.insert(id, (extension_id.to_string(), name.to_string()));
        (id, replaces)
    }

    pub fn find(&self, extension_id: &str, name: &str) -> Option<u64> {
        let is_it = |owner: &(String, String)| owner.0 == extension_id && owner.1 == name;
        self.owners.iter().find(|(_, owner)| is_it(owner)).map(|(id, _)| *id)
    }

    /// The notifications of extensions that `runs` says do not run any more.
    pub fn left_behind(&self, runs: impl Fn(&str) -> bool) -> Vec<u64> {
        let gone = self.owners.iter().filter(|(_, (extension_id, _))| !runs(extension_id));
        gone.map(|(id, _)| *id).collect()
    }

    /// The `notificationEvent` for cgx-webext about what became of notification `id`; `None` for one that was replaced.
    pub fn event(&mut self, id: u64, report: NotificationReport) -> Option<Value> {
        let (extension_id, name) = self.owners.get(&id)?.clone();
        let mut event = json!({ "extensionId": extension_id, "notificationId": name });
        event["event"] = json!(match report {
            NotificationReport::Shown => "shown",
            NotificationReport::Clicked => "clicked",
            NotificationReport::ButtonClicked(button) => {
                event["buttonIndex"] = json!(button);
                "buttonClicked"
            }
            NotificationReport::Failed | NotificationReport::Closed { .. } => {
                event["byUser"] = json!(report == NotificationReport::Closed { by_user: true });
                self.owners.remove(&id);
                "closed"
            }
        });
        Some(event)
    }
}

/// The notification for the options cgx-webext passes on. `icon` is the one the extension gave, if it can be shown.
pub fn notification_from(
    options: &Value,
    id: u64,
    replaces: Option<u64>,
    extension_name: &str,
    icon: Option<&ExtensionIcon>,
) -> WebNotification {
    let text = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).unwrap_or("").trim().to_string();
    let list = |key: &str| options.get(key).and_then(Value::as_array).into_iter().flatten();
    let kind = text(options, "type");
    // The desktop shows a title and a text, so the parts of the other kinds become lines of it.
    let mut lines = vec![text(options, "message")];
    if kind == "list" {
        lines.extend(list("items").map(|item| format!("{} {}", text(item, "title"), text(item, "message"))));
    }
    if kind == "progress"
        && let Some(progress) = options.get("progress").and_then(Value::as_u64)
    {
        lines.push(format!("{}%", progress.min(100)));
    }
    lines.push(text(options, "contextMessage"));
    lines.retain(|line| !line.trim().is_empty());
    let flag = |key: &str| options.get(key).and_then(Value::as_bool);
    WebNotification {
        id,
        page_id: 0,
        tab_id: None,
        replaces,
        attribution: extension_name.to_string(),
        title: text(options, "title"),
        body: lines.join("\n"),
        tag: String::new(),
        language: String::new(),
        direction: NotificationDirection::Auto,
        silent: flag("silent"),
        require_interaction: flag("requireInteraction").unwrap_or(false),
        renotify: false,
        icon: icon.and_then(|icon| icon_pixels(icon, NOTIFICATION_ICON_MAX_SIDE)),
        buttons: list("buttons")
            .map(|button| text(button, "title"))
            .take(MAX_BUTTONS)
            .collect(),
        delivery: NotificationDelivery::System,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notification_is_replaced_by_its_name_and_forgotten_when_closed() {
        let mut shown = ExtensionNotifications::default();
        let (first, replaces) = shown.add("ext", "n");
        assert_eq!(replaces, None);
        assert!(zendia_browser_core::notifications::is_from_extension(first));
        assert_eq!(shown.add("other", "n").1, None, "another extension's");
        let (second, replaces) = shown.add("ext", "n");
        assert_eq!(replaces, Some(first));

        assert_eq!(shown.event(first, NotificationReport::Closed { by_user: false }), None);
        assert_eq!(
            shown.event(second, NotificationReport::ButtonClicked(1)),
            Some(json!({ "extensionId": "ext", "notificationId": "n", "event": "buttonClicked", "buttonIndex": 1 }))
        );
        assert_eq!(shown.left_behind(|id| id == "other"), [second]);
        assert_eq!(
            shown.event(second, NotificationReport::Closed { by_user: true }),
            Some(json!({ "extensionId": "ext", "notificationId": "n", "event": "closed", "byUser": true }))
        );
        assert_eq!(shown.find("ext", "n"), None);
    }

    #[test]
    fn every_kind_of_notification_has_a_text() {
        let body = |options: Value| notification_from(&options, 1, None, "Ext", None).body;
        assert_eq!(body(json!({ "message": "Hi" })), "Hi");
        assert_eq!(
            body(json!({ "type": "progress", "message": "Copying", "progress": 42, "contextMessage": "disk" })),
            "Copying\n42%\ndisk"
        );
        let items = json!([{ "title": "A", "message": "one" }, { "title": "B", "message": "two" }]);
        assert_eq!(
            body(json!({ "type": "list", "message": "", "items": items })),
            "A one\nB two"
        );

        let buttons = json!([{ "title": "Yes" }, { "title": "No" }, { "title": "More" }]);
        let made = notification_from(&json!({ "title": "T", "buttons": buttons }), 1, None, "Ext", None);
        assert_eq!((made.attribution.as_str(), made.title.as_str()), ("Ext", "T"));
        assert_eq!(made.buttons, ["Yes", "No"]);
    }
}
