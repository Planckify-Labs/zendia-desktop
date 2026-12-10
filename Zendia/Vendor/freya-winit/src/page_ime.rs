//! Input method (IME) composition for a focused editable field inside a web page.
//!
//! While a page's editable element has focus, the embedder sets a [`PageImeOverride`]: winit's IME is allowed and its
//! candidate window placed at the page's caret, and the IME's preedit and commit events go to the embedder as
//! [`PageImeEvent`]s (which hands them to the engine) instead of Freya's own text widgets.
//!
//! Tests drive it without a real input method: with `$ZENDIA_IME_TEST_FIFO` set, lines written to that FIFO
//! (`ENABLED`, `PREEDIT <text>`, `COMMIT <text>`, `DISABLED`) are delivered as if the IME sent them, and with
//! `$ZENDIA_IME_TEST_STATE` set, every IME state change is written there as JSON (`allowed`, `page_override`, `x`,
//! `y`, `width`, `height`, logical window pixels).

use std::io::BufRead;

use winit::event::Ime;
use winit::event_loop::EventLoopProxy;
use winit::window::WindowId;

use crate::renderer::NativeEvent;

/// The IME state for a focused web-page editable field: whether the IME is on, and the caret rectangle (logical window
/// pixels) its candidate window goes next to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageImeOverride {
    pub enabled: bool,
    pub cursor_x: f64,
    pub cursor_y: f64,
    pub cursor_width: f64,
    pub cursor_height: f64,
}

/// An IME event for the focused web page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageImeEvent {
    Enabled {
        window_id: WindowId,
    },
    /// The text being composed, with the cursor (byte offsets in `text`) if the IME gives one; empty text ends the
    /// composition without committing.
    Preedit {
        window_id: WindowId,
        text: String,
        cursor: Option<(usize, usize)>,
    },
    Commit {
        window_id: WindowId,
        text: String,
    },
    Disabled {
        window_id: WindowId,
    },
}

impl PageImeEvent {
    pub fn from_winit(window_id: WindowId, ime: Ime) -> Self {
        match ime {
            Ime::Enabled => Self::Enabled { window_id },
            Ime::Preedit(text, cursor) => Self::Preedit {
                window_id,
                text,
                cursor,
            },
            Ime::Commit(text) => Self::Commit { window_id, text },
            Ime::Disabled => Self::Disabled { window_id },
        }
    }
}

/// Parses one line of the test FIFO into the IME event it stands for.
fn parse_test_command(line: &str) -> Option<Ime> {
    let line = line.trim_end_matches(['\r', '\n']);
    let (command, text) = line.split_once(' ').unwrap_or((line, ""));
    match command {
        "ENABLED" => Some(Ime::Enabled),
        "DISABLED" => Some(Ime::Disabled),
        "PREEDIT" => {
            let end = text.len();
            Some(Ime::Preedit(text.to_string(), (!text.is_empty()).then_some((end, end))))
        }
        "COMMIT" => Some(Ime::Commit(text.to_string())),
        _ => None,
    }
}

/// With `$ZENDIA_IME_TEST_FIFO` set, reads IME commands from that FIFO on a thread of its own and delivers them to the
/// window holding a page IME override, as if an input method had sent them.
pub fn maybe_spawn_test_ime_hook(proxy: EventLoopProxy<NativeEvent>) {
    let Some(path) = std::env::var_os("ZENDIA_IME_TEST_FIFO").filter(|p| !p.is_empty()) else {
        return;
    };
    std::thread::Builder::new()
        .name("zendia-ime-test-hook".to_string())
        .spawn(move || {
            loop {
                // Opening a FIFO waits for a writer; each writer's lines are read until it closes it.
                let Ok(file) = std::fs::File::open(&path) else {
                    return;
                };
                for line in std::io::BufReader::new(file).lines() {
                    let Ok(line) = line else {
                        break;
                    };
                    if let Some(ime) = parse_test_command(&line)
                        && proxy.send_event(NativeEvent::InjectIme(ime)).is_err()
                    {
                        return;
                    }
                }
            }
        })
        .ok();
}

/// With `$ZENDIA_IME_TEST_STATE` set, records the IME state just applied to a window, for tests.
pub fn record_test_ime_state(allowed: bool, page_override: bool, x: f64, y: f64, width: f64, height: f64) {
    let Some(path) = std::env::var_os("ZENDIA_IME_TEST_STATE").filter(|p| !p.is_empty()) else {
        return;
    };
    let json = format!(
        "{{\"allowed\":{allowed},\"page_override\":{page_override},\"x\":{x},\"y\":{y},\"width\":{width},\"height\":{height}}}"
    );
    // Written whole and renamed, so a reader never sees half a file.
    let tmp = {
        let mut tmp = path.clone();
        tmp.push(".tmp");
        tmp
    };
    if std::fs::write(&tmp, json).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_commands_parse_into_ime_events() {
        assert_eq!(parse_test_command("ENABLED\n"), Some(Ime::Enabled));
        assert_eq!(
            parse_test_command("PREEDIT にほん"),
            Some(Ime::Preedit("にほん".to_string(), Some((9, 9))))
        );
        assert_eq!(parse_test_command("PREEDIT "), Some(Ime::Preedit(String::new(), None)));
        assert_eq!(parse_test_command("COMMIT 日本語"), Some(Ime::Commit("日本語".to_string())));
        assert_eq!(parse_test_command("DISABLED"), Some(Ime::Disabled));
        assert_eq!(parse_test_command("NOPE"), None);
    }
}
