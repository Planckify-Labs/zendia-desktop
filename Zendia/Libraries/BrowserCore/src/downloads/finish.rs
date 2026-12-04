// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! What happens when a download finishes: the defaults from Settings, overridden per download, turned into steps the
//! stub backend carries out. A command is a program and its arguments, never a shell line.

use serde::{Deserialize, Serialize};

/// Finish actions. `None` in a per-download copy means "use the default".
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FinishActions {
    #[serde(default)]
    pub notify: Option<bool>,
    #[serde(default)]
    pub sound: Option<bool>,
    #[serde(default)]
    pub open: Option<bool>,
    #[serde(default)]
    pub open_folder: Option<bool>,
    /// Test the archive and extract it (D4 carries these out).
    #[serde(default)]
    pub extract: Option<bool>,
    #[serde(default)]
    pub add_to_media: Option<bool>,
    /// Program and arguments; `{file}`, `{folder}`, `{name}` and `{url}` are replaced in each argument.
    #[serde(default)]
    pub command: Option<Vec<String>>,
}

impl FinishActions {
    /// The defaults when Settings has none: a notification only.
    pub fn standard() -> Self {
        Self {
            notify: Some(true),
            sound: Some(false),
            open: Some(false),
            open_folder: Some(false),
            extract: Some(false),
            add_to_media: Some(true),
            command: None,
        }
    }

    /// `self` with every unset part taken from `defaults`.
    pub fn over(&self, defaults: &FinishActions) -> FinishActions {
        FinishActions {
            notify: self.notify.or(defaults.notify),
            sound: self.sound.or(defaults.sound),
            open: self.open.or(defaults.open),
            open_folder: self.open_folder.or(defaults.open_folder),
            extract: self.extract.or(defaults.extract),
            add_to_media: self.add_to_media.or(defaults.add_to_media),
            command: self.command.clone().or_else(|| defaults.command.clone()),
        }
    }
}

/// One thing to do for a finished download.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FinishStep {
    Notify { title: String, body: String },
    Sound,
    Open { path: String },
    OpenFolder { path: String },
    Extract { path: String },
    AddToMedia,
    Run { program: String, args: Vec<String> },
}

/// Splits a command line the way a person types it in Settings: spaces separate, quotes group, no shell meaning.
pub fn split_command(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut any = false;
    for c in text.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => current.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                any = true;
            }
            (None, c) if c.is_whitespace() => {
                if any || !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                    any = false;
                }
            }
            (None, c) => current.push(c),
        }
    }
    if any || !current.is_empty() {
        out.push(current);
    }
    out
}

/// The steps for a finished file at `path` (from `url`), with `actions` already merged over the defaults.
pub fn plan_finish(actions: &FinishActions, path: &str, url: &str) -> Vec<FinishStep> {
    let file = std::path::Path::new(path);
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let folder = file
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut steps = Vec::new();
    if actions.notify == Some(true) {
        steps.push(FinishStep::Notify {
            title: "Download finished".to_string(),
            body: name.clone(),
        });
    }
    if actions.sound == Some(true) {
        steps.push(FinishStep::Sound);
    }
    if actions.extract == Some(true) {
        steps.push(FinishStep::Extract { path: path.to_string() });
    }
    if actions.add_to_media == Some(true) {
        steps.push(FinishStep::AddToMedia);
    }
    if actions.open == Some(true) {
        steps.push(FinishStep::Open { path: path.to_string() });
    }
    if actions.open_folder == Some(true) {
        steps.push(FinishStep::OpenFolder { path: path.to_string() });
    }
    if let Some(command) = actions.command.as_ref().filter(|c| !c.is_empty()) {
        let fill = |arg: &str| {
            arg.replace("{file}", path)
                .replace("{folder}", &folder)
                .replace("{name}", &name)
                .replace("{url}", url)
        };
        steps.push(FinishStep::Run {
            program: fill(&command[0]),
            args: command[1..].iter().map(|a| fill(a)).collect(),
        });
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_overrides_some_defaults() {
        let defaults = FinishActions::standard();
        let mine = FinishActions {
            open_folder: Some(true),
            notify: Some(false),
            ..FinishActions::default()
        };
        let merged = mine.over(&defaults);
        let steps = plan_finish(&merged, "/home/me/Downloads/a b.zip", "https://x/a.zip");
        assert_eq!(
            steps,
            vec![
                FinishStep::AddToMedia,
                FinishStep::OpenFolder {
                    path: "/home/me/Downloads/a b.zip".into()
                }
            ]
        );
    }

    #[test]
    fn commands_get_the_path_as_one_argument_without_a_shell() {
        let actions = FinishActions {
            command: Some(split_command(r#"/usr/bin/sha256sum "{file}" --tag; rm -rf {folder}"#)),
            ..FinishActions::default()
        };
        let steps = plan_finish(&actions, "/d/it's $(here).iso", "https://x");
        let FinishStep::Run { program, args } = &steps[0] else {
            panic!("{steps:?}");
        };
        assert_eq!(program, "/usr/bin/sha256sum");
        // The odd file name stays one argument, and `;` is just text: no shell runs it.
        assert_eq!(args, &["/d/it's $(here).iso", "--tag;", "rm", "-rf", "/d"]);
        assert_eq!(split_command("a  'b c' \"\""), vec!["a", "b c", ""]);
    }
}
