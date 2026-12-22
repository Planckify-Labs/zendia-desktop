/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What Windows Installer says while it works, put as what the stage understands: how far it is, what it is doing, and
//! what went wrong.

use crate::facts::{Doing, Failure, Task, Trouble};

/// What Windows Installer ends with.
pub mod code {
    pub const DONE: u32 = 0;
    pub const STOPPED: u32 = 1602;
    pub const FAILED: u32 = 1603;
    pub const NOT_THERE: u32 = 1605;
    pub const BUSY: u32 = 1618;
    /// Done, but Windows has to restart for some of it.
    pub const RESTARTS: u32 = 1641;
    pub const NEEDS_RESTART: u32 = 3010;
    /// The package can't be opened, is no package, or can't be copied.
    pub const BROKEN: [u32; 5] = [1619, 1620, 1335, 1330, 1635];
    /// Policy, SmartScreen or an administrator.
    pub const FORBIDDEN: [u32; 5] = [1625, 1643, 1644, 1260, 1624];
    pub const FULL: u32 = 112;
}

/// How far all of it is, from messages that count each part anew.
///
/// Windows Installer first writes down what it will do and then does it. While it updates, it does both for the version
/// it takes out, in between. How long a part takes isn't known before, so each gets a share of what is left.
#[derive(Clone, Debug)]
pub struct Progress {
    replaces: bool,
    /// Where this part begins, and how much of the whole it is.
    base: f32,
    share: f32,
    total: f32,
    passed: f32,
    backwards: bool,
    /// Writing down, rather than doing.
    plans: bool,
    /// What each file adds.
    step: f32,
    done_parts: u32,
    doing: Doing,
    removes: bool,
}

impl Progress {
    pub fn new(task: Task, replaces: bool) -> Self {
        Self {
            replaces,
            base: 0.0,
            share: 0.0,
            total: 0.0,
            passed: 0.0,
            backwards: false,
            plans: true,
            step: 0.0,
            done_parts: 0,
            doing: match task {
                Task::Install => Doing::Copying,
                Task::Remove => Doing::Removing,
            },
            removes: task == Task::Remove,
        }
    }

    fn part(&self) -> f32 {
        if self.total <= 0.0 {
            return 0.0;
        }
        let passed = (self.passed / self.total).clamp(0.0, 1.0);
        if self.backwards { 1.0 - passed } else { passed }
    }

    pub fn done(&self) -> f32 {
        (self.base + self.share * self.part()).clamp(0.0, 1.0)
    }

    pub fn doing(&self) -> Doing {
        self.doing
    }

    /// A progress message's numbers.
    pub fn told(&mut self, fields: [i32; 4]) {
        match fields {
            // Counts from the start again: how many ticks there will be, which way they go, and whether it only plans.
            [0, total, way, plans] => {
                self.base += self.share;
                let left = 1.0 - self.base;
                self.plans = plans == 1;
                self.share = left
                    * if self.plans {
                        0.08
                    } else if self.replaces && self.done_parts == 0 {
                        // Taking out the old version.
                        0.3
                    } else {
                        0.94
                    };
                if !self.plans {
                    self.done_parts += 1;
                }
                self.total = total.max(0) as f32;
                self.backwards = way == 1;
                self.passed = if self.backwards { self.total } else { 0.0 };
                self.step = 0.0;
            }
            [1, step, counts, _] => self.step = if counts == 0 { 0.0 } else { step as f32 },
            [2, by, ..] => self.pass(by as f32),
            [3, more, ..] => self.total += more.max(0) as f32,
            _ => {}
        }
    }

    /// One more file, or whatever is being counted.
    pub fn went_on(&mut self) {
        self.pass(self.step);
    }

    fn pass(&mut self, by: f32) {
        self.passed += if self.backwards { -by } else { by };
    }

    /// Windows Installer began `action`.
    pub fn began(&mut self, action: &str) {
        if self.removes || self.plans {
            return;
        }
        self.doing = match action {
            "InstallFiles" | "CreateFolders" => Doing::Copying,
            "CreateShortcuts"
            | "WriteRegistryValues"
            | "RegisterProduct"
            | "PublishProduct"
            | "RegisterUser"
            | "PublishFeatures" => Doing::Adding,
            "RemoveFiles"
            | "RemoveFolders"
            | "RemoveShortcuts"
            | "RemoveRegistryValues"
            | "UnpublishFeatures"
            | "ProcessComponents"
                if self.replaces && self.done_parts <= 1 =>
            {
                Doing::Replacing
            }
            _ => return,
        };
    }
}

/// An error Windows Installer told about: its number, and what it names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Said {
    pub number: i32,
    pub names: Vec<String>,
    pub text: String,
}

/// What went wrong. `holding` are the apps that had files open.
pub fn failure(code: u32, said: &[Said], holding: &[String], folder: &str) -> Failure {
    let with = |numbers: &[i32]| said.iter().find(|said| numbers.contains(&said.number));
    let file = |said: &Said| {
        said.names
            .iter()
            .find(|name| name.contains(['\\', '/']))
            .and_then(|path| path.rsplit(['\\', '/']).next())
            .filter(|name| !name.is_empty())
            .map(str::to_string)
    };
    let trouble = if code::BROKEN.contains(&code) || with(&[1330, 1335, 1334, 1308, 2350]).is_some() {
        Trouble::Damaged
    } else if code::FORBIDDEN.contains(&code) {
        Trouble::NotAllowed
    } else if code == code::BUSY {
        Trouble::Busy
    } else if code == code::FULL || with(&[1601]).is_some() {
        Trouble::Full
    } else if let Some(said) = with(&[1306, 1307, 1309, 1305]) {
        Trouble::InUse {
            app: holding.first().cloned(),
            file: file(said),
        }
    } else if let Some(app) = holding.first() {
        Trouble::InUse {
            app: Some(app.clone()),
            file: None,
        }
    } else if with(&[1303, 1304, 1310, 1311, 1312, 1313, 1321, 1322]).is_some() {
        Trouble::Locked { folder: folder.into() }
    } else {
        Trouble::Other
    };
    Failure {
        trouble,
        code,
        said: said.iter().map(|said| said.text.clone()).collect(),
    }
}

/// A property for Windows Installer's command line. Quotes in it are doubled.
pub fn property(name: &str, value: &str) -> String {
    format!("{name}=\"{}\"", value.replace('"', "\"\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a fresh install says, roughly: it plans, and then copies.
    #[test]
    fn it_only_ever_gets_further() {
        for (replaces, parts) in [(false, vec![1, 0]), (true, vec![1, 1, 0, 0, 0])] {
            let mut progress = Progress::new(Task::Install, replaces);
            let mut last = 0.0;
            for plans in parts {
                progress.told([0, 1000, 0, plans]);
                progress.told([1, 100, 1, 0]);
                for _ in 0..5 {
                    progress.went_on();
                    assert!(progress.done() >= last, "went back");
                    last = progress.done();
                }
                progress.told([2, 700, 0, 0]);
                assert!(progress.done() <= 1.0 && progress.done() > last);
                last = progress.done();
            }
            assert!(last > 0.9, "{last}");
        }
    }

    #[test]
    fn it_counts_down_as_well() {
        let mut progress = Progress::new(Task::Remove, false);
        progress.told([0, 100, 1, 0]);
        assert_eq!(progress.done(), 0.0);
        progress.told([2, 50, 0, 0]);
        assert!((progress.done() - 0.47).abs() < 0.01);
        assert_eq!(progress.doing(), Doing::Removing);
    }

    #[test]
    fn what_it_is_doing_follows_the_work_and_not_the_plan() {
        let mut progress = Progress::new(Task::Install, true);
        progress.told([0, 100, 0, 1]);
        progress.began("CreateShortcuts");
        assert_eq!(progress.doing(), Doing::Copying);
        progress.told([0, 100, 0, 0]);
        progress.began("RemoveFiles");
        assert_eq!(progress.doing(), Doing::Replacing);
        progress.told([0, 100, 0, 0]);
        progress.began("InstallFiles");
        assert_eq!(progress.doing(), Doing::Copying);
        progress.began("SomethingNew");
        assert_eq!(progress.doing(), Doing::Copying);
        progress.began("WriteRegistryValues");
        assert_eq!(progress.doing(), Doing::Adding);
    }

    #[test]
    fn troubles_are_told_apart() {
        let said = |number, name: &str| Said {
            number,
            names: vec![number.to_string(), name.into()],
            text: format!("Error {number}. {name}"),
        };
        let of = |code, said: &[Said], holding: &[&str]| {
            let holding: Vec<String> = holding.iter().map(|app| app.to_string()).collect();
            failure(code, said, &holding, r"D:\Zendia").trouble
        };
        let busy_file = said(1306, r"C:\Users\Ann\AppData\Local\Zendia\bin\zendia.exe");
        assert_eq!(
            of(1603, &[busy_file], &["Backup"]),
            Trouble::InUse {
                app: Some("Backup".into()),
                file: Some("zendia.exe".into()),
            }
        );
        assert_eq!(of(1601, &[said(1601, "C:")], &[]), Trouble::Full);
        assert_eq!(of(1625, &[], &[]), Trouble::NotAllowed);
        assert_eq!(of(1618, &[], &[]), Trouble::Busy);
        assert_eq!(of(1620, &[], &[]), Trouble::Damaged);
        assert_eq!(
            of(1603, &[said(1303, r"D:\Zendia")], &[]),
            Trouble::Locked {
                folder: r"D:\Zendia".into(),
            }
        );
        assert_eq!(of(1603, &[], &[]), Trouble::Other);
    }

    #[test]
    fn a_folder_with_spaces_stays_one_folder() {
        assert_eq!(
            property("INSTALLFOLDER", r"D:\My Apps\Zendia"),
            r#"INSTALLFOLDER="D:\My Apps\Zendia""#
        );
    }
}
