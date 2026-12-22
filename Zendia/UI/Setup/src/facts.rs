/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What the setup knows and what it asks for. The stage ([`crate::play`]) is told [`Facts`] and [`News`] and gives
//! [`Order`]s; what carries them out is Windows (`crate::windows`), or a pretence of it ([`crate::pretend`]).

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

/// What the setup was opened for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    Install,
    Remove,
}

/// The Zendia that is on this PC already.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Have {
    pub version: String,
    pub running: bool,
}

/// A place Zendia can go, and how much room there is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// Zendia's own folder.
    pub folder: PathBuf,
    pub free: u64,
}

impl Place {
    /// The drive, as people call it: `C:`. A folder on another computer is called by its share.
    pub fn drive(&self) -> String {
        let text = self.folder.to_string_lossy();
        let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
        if let Some(share) = text.strip_prefix(r"\\") {
            let parts: Vec<&str> = share.split('\\').take(2).collect();
            return format!(r"\\{}", parts.join(r"\"));
        }
        match text.split_once(':') {
            Some((letter, _)) if letter.len() == 1 => format!("{}:", letter.to_uppercase()),
            _ => "this PC".into(),
        }
    }

    /// The folder it goes into, if that is not the drive itself.
    fn within(&self) -> Option<String> {
        let text = self.folder.to_string_lossy();
        let mut parts = text.split(['\\', '/']).rev().filter(|part| !part.is_empty());
        let own = parts.next()?;
        let within = if own.eq_ignore_ascii_case("Zendia") {
            parts.next()?
        } else {
            own
        };
        (!within.contains(':')).then(|| within.to_string())
    }

    /// "C: in Programs".
    pub fn said(&self) -> String {
        match self.within() {
            Some(within) => format!("{} in {within}", self.drive()),
            None => self.drive(),
        }
    }

    /// "Programs on C:".
    pub fn title(&self) -> String {
        match self.within() {
            Some(within) => format!("{within} on {}", self.drive()),
            None => format!("Drive {}", self.drive()),
        }
    }
}

/// The folder Zendia gets inside the one that was picked.
pub fn folder_in(picked: &Path) -> PathBuf {
    let text = picked.to_string_lossy();
    let last = text
        .trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or_default();
    if last.eq_ignore_ascii_case("Zendia") {
        return picked.to_path_buf();
    }
    let separator = if text.ends_with(['\\', '/']) {
        ""
    } else if text.contains('/') && !text.contains('\\') {
        "/"
    } else {
        "\\"
    };
    PathBuf::from(format!("{text}{separator}Zendia"))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Facts {
    pub task: Task,
    /// The version this setup brings, or removes.
    pub version: String,
    /// How much room Zendia takes.
    pub size: u64,
    /// How much room installing takes, which is more: Windows keeps the package, and unpacks it first.
    pub needs: u64,
    pub have: Option<Have>,
    pub place: Place,
    /// Somewhere it would fit, when it does not fit where it was to go.
    pub elsewhere: Option<Place>,
    pub desktop_icon: bool,
    /// The setup itself is not whole.
    pub damaged: bool,
}

impl Facts {
    pub fn fits(&self) -> bool {
        self.place.free >= self.needs
    }

    /// How the version this setup brings compares with the one that is here.
    pub fn against_installed(&self) -> Option<Ordering> {
        let have = self.have.as_ref()?;
        Some(compare_versions(&self.version, &have.version))
    }
}

/// Windows Installer knows three numbers, and so do we: `1.2.3`, whatever follows.
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let numbers = |version: &str| -> [u32; 3] {
        let mut parts = version
            .split(['-', '+'])
            .next()
            .unwrap_or_default()
            .split('.')
            .map(|part| part.parse().unwrap_or(0));
        std::array::from_fn(|_| parts.next().unwrap_or(0))
    };
    numbers(a).cmp(&numbers(b))
}

/// How the person's desktop is set, which may change at any time.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Looks {
    pub dark: bool,
    /// Less motion: things are where they go at once.
    pub still: bool,
    /// Windows' transparency is off, or contrast is raised: the glass turns solid.
    pub solid: bool,
    pub contrast: bool,
}

/// What is being done while it installs or removes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doing {
    Unpacking,
    Closing,
    Replacing,
    Copying,
    Adding,
    Removing,
}

impl Doing {
    pub fn said(self) -> &'static str {
        match self {
            Self::Unpacking => "Unpacking",
            Self::Closing => "Closing Zendia",
            Self::Replacing => "Taking out the old version",
            Self::Copying => "Copying files",
            Self::Adding => "Adding Zendia to Start",
            Self::Removing => "Taking it off",
        }
    }
}

/// Why it did not work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// Another program was using a file.
    InUse {
        app: Option<String>,
        file: Option<String>,
    },
    /// The drive filled up.
    Full,
    /// This PC's administrator does not allow it.
    NotAllowed,
    /// Windows may not write to the folder.
    Locked {
        folder: String,
    },
    /// Windows is installing something else.
    Busy,
    /// Part of the download is missing.
    Damaged,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub trouble: Trouble,
    /// What Windows Installer ended with.
    pub code: u32,
    /// What it said about it, for whoever is asked to help.
    pub said: Vec<String>,
}

impl Failure {
    pub fn title(&self) -> &'static str {
        match self.trouble {
            Trouble::InUse { .. } => "Another app got in the way",
            Trouble::Full => "The drive filled up",
            Trouble::NotAllowed => "This PC doesn’t allow it",
            Trouble::Locked { .. } => "That folder is locked",
            Trouble::Busy => "Something else is installing",
            Trouble::Damaged => "The download isn’t whole",
            Trouble::Other => "It didn’t work",
        }
    }

    pub fn text(&self) -> String {
        const BACK: &str = "so everything went back to how it was.";
        match &self.trouble {
            Trouble::InUse { app, file } => match (app, file) {
                (Some(app), Some(file)) => format!("{app} was holding {file}, {BACK}"),
                (Some(app), None) => format!("{app} was holding one of Zendia’s files, {BACK}"),
                (None, Some(file)) => format!("It was holding {file}, {BACK}"),
                (None, None) => format!("It was holding one of Zendia’s files, {BACK}"),
            },
            Trouble::Full => format!("There was no room left for all of Zendia, {BACK}"),
            Trouble::NotAllowed => "Whoever looks after it has blocked new apps. They can add Zendia for you.".into(),
            Trouble::Locked { folder } => {
                format!("Windows won’t let Zendia into {folder}. It fits just as well elsewhere.")
            }
            Trouble::Busy => "Windows does one at a time. When the other one is done, try again.".into(),
            Trouble::Damaged => "Part of it got lost on the way. Get it again, then open the new one.".into(),
            Trouble::Other => format!("Windows stopped with error {}, {BACK}", self.code),
        }
    }

    /// What the disc offers.
    pub fn way_on(&self) -> &'static str {
        match self.trouble {
            Trouble::Damaged => "Get it again",
            Trouble::Locked { .. } => "Pick another",
            _ => "Try again",
        }
    }

    /// What "Copy details" copies.
    pub fn details(&self, facts: &Facts, system: &str) -> String {
        let mut lines = vec![
            format!("Zendia Setup {}", facts.version),
            format!("{} ({})", self.title(), self.text()),
            format!("Windows Installer: {}", self.code),
            format!("Folder: {}", facts.place.folder.display()),
            format!("Free: {}, needed: {}", room(facts.place.free), room(facts.needs)),
        ];
        if let Some(have) = &facts.have {
            lines.push(format!("Already here: {}", have.version));
        }
        lines.push(system.to_string());
        lines.extend(self.said.iter().cloned());
        lines.join("\n")
    }
}

/// What the stage asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Order {
    Install {
        desktop_icon: bool,
    },
    Stop,
    /// Start Zendia, out of sight until [`Order::Reveal`].
    Open,
    /// Zendia's window may show now.
    Reveal,
    /// Start the Zendia that is here, and leave.
    OpenInstalled,
    PickFolder,
    PutIn(Place),
    /// Look again how much room there is.
    Look,
    Remove {
        keep_data: bool,
    },
    Copy(String),
    Licence,
    Download,
    Close,
}

/// What the stage is told.
#[derive(Clone, Debug, PartialEq)]
pub enum News {
    /// Something in the facts changed.
    Learned(Facts),
    Progress {
        done: f32,
        doing: Doing,
    },
    Installed,
    /// It was stopped, and everything is as before.
    Stopped,
    Removed,
    Failed(Failure),
    /// Zendia is there and has drawn itself. `first_run` if it opens on its first page.
    Opened {
        first_run: bool,
    },
    /// Something is due.
    Due,
}

/// An amount of room, as people say it: whole megabytes, and gigabytes once there are some.
pub fn room(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let mb = bytes as f64 / MB;
    if mb < 1000.0 {
        return format!("{} MB", mb.round().max(if bytes > 0 { 1.0 } else { 0.0 }));
    }
    let gb = mb / 1024.0;
    if gb < 9.95 {
        return format!("{gb:.1} GB");
    }
    if gb < 1000.0 {
        return format!("{} GB", gb.round());
    }
    format!("{:.1} TB", gb / 1024.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(folder: &str) -> Place {
        Place {
            folder: folder.into(),
            free: 0,
        }
    }

    #[test]
    fn places_are_said_as_people_say_them() {
        let programs = place(r"C:\Users\Ann\AppData\Local\Programs\Zendia");
        assert_eq!(programs.said(), "C: in Programs");
        assert_eq!(programs.title(), "Programs on C:");
        assert_eq!(place(r"d:\Zendia").said(), "D:");
        assert_eq!(place(r"D:\Zendia").title(), "Drive D:");
        // A folder that was there before, under a name of its own.
        assert_eq!(place(r"D:\Apps\Browser").said(), "D: in Browser");
        assert_eq!(place(r"\\nas\apps\tools\Zendia").said(), r"\\nas\apps in tools");
    }

    #[test]
    fn zendia_gets_a_folder_of_its_own() {
        assert_eq!(folder_in(Path::new(r"D:\Apps")), Path::new(r"D:\Apps\Zendia"));
        assert_eq!(folder_in(Path::new(r"D:\")), Path::new(r"D:\Zendia"));
        assert_eq!(folder_in(Path::new(r"D:\Apps\zendia")), Path::new(r"D:\Apps\zendia"));
        assert_eq!(folder_in(Path::new(r"D:\Zendia\")), Path::new(r"D:\Zendia\"));
        assert_eq!(folder_in(Path::new("/opt/apps")), Path::new("/opt/apps/Zendia"));
    }

    #[test]
    fn room_is_said_in_few_digits() {
        const MB: u64 = 1024 * 1024;
        assert_eq!(room(0), "0 MB");
        assert_eq!(room(1), "1 MB");
        assert_eq!(room(750 * MB), "750 MB");
        assert_eq!(room(1100 * MB), "1.1 GB");
        assert_eq!(room(214 * 1024 * MB), "214 GB");
        assert_eq!(room(1800 * 1024 * MB), "1.8 TB");
    }

    #[test]
    fn versions_compare_by_their_numbers() {
        assert_eq!(compare_versions("0.10.0", "0.9.9"), Ordering::Greater);
        assert_eq!(compare_versions("0.1.1", "0.1.1.0"), Ordering::Equal);
        assert_eq!(compare_versions("0.2.0-beta.1", "0.2.0"), Ordering::Equal);
        assert_eq!(compare_versions("0.1.1", "0.2"), Ordering::Less);
    }

    #[test]
    fn what_went_wrong_names_who_and_what() {
        let failure = |app: Option<&str>, file: Option<&str>| Failure {
            trouble: Trouble::InUse {
                app: app.map(Into::into),
                file: file.map(Into::into),
            },
            code: 1603,
            said: Vec::new(),
        };
        assert_eq!(
            failure(None, Some("zendia.exe")).text(),
            "It was holding zendia.exe, so everything went back to how it was."
        );
        assert!(
            failure(Some("Backup"), None)
                .text()
                .starts_with("Backup was holding one of")
        );
    }
}
