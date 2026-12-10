/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Core handlers for Settings → Keyboard Shortcuts (`crate::shortcuts`).

use super::StubBackend;
use crate::commands::{Command, CommandResult};
use crate::events::Event;
use crate::shortcuts::{ShortcutOverrides, default_keys};

impl StubBackend {
    /// Puts the saved overrides in place at startup (no event: the UI builds its key table from the model).
    pub fn apply_shortcut_overrides(&self, overrides: ShortcutOverrides) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.model.shortcut_overrides = overrides;
    }

    pub(super) fn handle_shortcut_command(&self, command: Command) -> CommandResult {
        let overrides = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let overrides = &mut state.model.shortcut_overrides;
            match command {
                Command::ShortcutSet { id, keys } => match keys {
                    // Setting the default keys again is a restore, so the row shows unchanged.
                    Some(keys) if keys != default_keys(&id) => {
                        overrides.insert(id, keys);
                    }
                    _ => {
                        overrides.remove(&id);
                    }
                },
                Command::ShortcutsRestoreAll => overrides.clear(),
                _ => return Ok(()),
            }
            overrides.clone()
        };
        self.bus.publish(Event::ShortcutsChanged { overrides });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BrowserCore;

    #[test]
    fn set_clear_restore_and_restore_all() {
        let core = StubBackend::new();
        let sub = core.subscribe();
        core.invoke(Command::ShortcutSet {
            id: "window.close".to_string(),
            keys: Some(vec!["<C-A-q>".to_string()]),
        })
        .unwrap();
        assert_eq!(
            core.model().shortcut_overrides["window.close"],
            vec!["<C-A-q>".to_string()]
        );
        assert!(matches!(sub.try_recv().unwrap(), Event::ShortcutsChanged { .. }));

        core.invoke(Command::ShortcutSet {
            id: "window.close".to_string(),
            keys: Some(Vec::new()),
        })
        .unwrap();
        assert!(core.model().shortcut_overrides["window.close"].is_empty());

        core.invoke(Command::ShortcutSet {
            id: "window.close".to_string(),
            keys: None,
        })
        .unwrap();
        assert!(!core.model().shortcut_overrides.contains_key("window.close"));

        core.invoke(Command::ShortcutSet {
            id: "window.close".to_string(),
            keys: Some(default_keys("window.close")),
        })
        .unwrap();
        assert!(core.model().shortcut_overrides.is_empty());

        core.invoke(Command::ShortcutSet {
            id: "window.close".to_string(),
            keys: Some(Vec::new()),
        })
        .unwrap();
        core.invoke(Command::ShortcutsRestoreAll).unwrap();
        assert!(core.model().shortcut_overrides.is_empty());
    }
}
