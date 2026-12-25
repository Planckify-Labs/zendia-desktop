// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The panel that asks for an archive's password, opened from the row or its menu. It stays while the password is
//! tried: it closes once the archive opens, and shakes when it doesn't.

use crate::ui::core_view::use_core;
use crate::ui::downloads::fields::WellField;
use crate::ui::downloads::sheet::{Sheet, SheetHead, gap, sheet_foot, sheet_inside, use_openings};
use crate::ui::kit::{CapsuleButton, ControlTile, DiscTone, IconButton, IconSize, Tile, use_last_some};
use crate::ui::liquid_glass::appearance::use_glass_appearance;
use crate::ui::theme::{motion, use_theme};
use freya::animation::*;
use freya::prelude::*;
use std::time::Duration;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::archives::ArchivePhase;
use zendia_browser_core::model::{Download, DownloadId};

const WIDTH: f32 = 400.0;
/// How long after a password is given it counts as refused when the archive still asks for one.
const ANSWER_WAIT: Duration = Duration::from_millis(600);

/// Which download's archive password is being asked for; window view state.
#[derive(Clone, Copy, PartialEq)]
pub struct ArchivePasswordState(pub State<Option<DownloadId>>);

pub fn use_provide_archive_password_state() -> ArchivePasswordState {
    let open = use_state(|| None::<DownloadId>);
    use_provide_context(|| ArchivePasswordState(open))
}

/// How the password given last is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Trial {
    /// None was given.
    Idle,
    /// Given, with nothing heard of it yet; whether the archive had refused one before.
    Given {
        refused_before: bool,
    },
    /// The archive is being read with it.
    Began,
    Refused,
    Opened,
}

/// How a trial goes on now that the archive is in `phase`.
fn next(trial: Trial, phase: Option<&ArchivePhase>) -> Trial {
    let refused_before = match trial {
        Trial::Idle | Trial::Refused | Trial::Opened => return trial,
        Trial::Given { refused_before } => Some(refused_before),
        Trial::Began => None,
    };
    match phase {
        Some(ArchivePhase::NeedPassword { wrong }) => match refused_before {
            None => Trial::Refused,
            // It failed before it was seen to begin.
            Some(false) if *wrong => Trial::Refused,
            Some(_) => trial,
        },
        Some(ArchivePhase::Testing | ArchivePhase::Extracting { done: 0, .. }) => Trial::Began,
        _ => Trial::Opened,
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Drafts {
    password: State<String>,
    remember: State<bool>,
    trial: State<Trial>,
    /// Counts the passwords refused while the panel was open.
    refusals: State<u64>,
}

impl Drafts {
    fn refuse(mut self) {
        self.trial.set(Trial::Refused);
        let next = *self.refusals.peek() + 1;
        self.refusals.set(next);
    }
}

#[derive(Clone, PartialEq)]
pub struct ArchivePasswordLayer;

impl Component for ArchivePasswordLayer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let state = try_consume_context::<ArchivePasswordState>();
        let open_id = state.and_then(|s| *s.0.read());
        let row = open_id.and_then(|id| {
            core.read_slices(crate::ui::core_view::SliceMask::DOWNLOADS)
                .downloads
                .iter()
                .find(|d| d.id == id)
                .cloned()
        });
        let is_open = row.is_some();
        let opening = use_openings(is_open);
        let shown = use_last_some(&row);
        let mut drafts = Drafts {
            password: use_state(String::new),
            remember: use_state(|| true),
            trial: use_state(|| Trial::Idle),
            refusals: use_state(|| 0u64),
        };
        let mut for_opening = use_state(|| 0u64);
        let close = move || {
            if let Some(state) = state {
                let mut open = state.0;
                open.set(None);
            }
        };

        let Some(download) = shown else {
            return rect().into_element();
        };
        if *for_opening.peek() != opening {
            for_opening.set(opening);
            drafts.password.set(String::new());
            drafts.remember.set(true);
            drafts.trial.set(Trial::Idle);
        }
        let trial = *drafts.trial.read();
        let now = next(trial, download.archive.as_ref().map(|archive| &archive.phase));
        if is_open && now != trial {
            match now {
                Trial::Refused => drafts.refuse(),
                _ => drafts.trial.set(now),
            }
            if now == Trial::Opened {
                close();
            }
        }
        Sheet {
            open: is_open,
            opening,
            name: "Archive password",
            width: WIDTH,
            closes_beside: true,
            on_close: EventHandler::new(move |()| close()),
        }
        .show(PasswordTiles {
            download,
            drafts,
            opening,
            room: Sheet::room(),
            on_close: EventHandler::new(move |()| close()),
        })
    }
}

#[derive(Clone, PartialEq)]
struct PasswordTiles {
    download: Download,
    drafts: Drafts,
    opening: u64,
    room: f32,
    on_close: EventHandler<()>,
}

impl Component for PasswordTiles {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let drafts = self.drafts;
        let mut shown = use_state(|| false);
        let mut to_field = use_state(|| 0u64);
        let trial = *drafts.trial.read();
        let trying = matches!(trial, Trial::Given { .. } | Trial::Began);
        let refused_before = matches!(
            self.download.archive.as_ref().map(|archive| &archive.phase),
            Some(ArchivePhase::NeedPassword { wrong: true })
        );
        let refused = !trying && (refused_before || trial == Trial::Refused);
        let refusals = *drafts.refusals.read();
        let shake = use_animation_with_dependencies(&refusals, |conf, _| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            AnimNum::new(0.0, 1.0).duration(motion::REFUSED_SHAKE)
        });
        let t = shake.get().value();
        let aside = if use_glass_appearance().reduce_motion {
            0.0
        } else {
            9.0 * (1.0 - t) * (t * std::f32::consts::TAU * 3.0).sin()
        };

        let download_id = self.download.id;
        let give_core = core.clone();
        let give = move || {
            let password = drafts.password.peek().clone();
            if password.is_empty() || matches!(*drafts.trial.peek(), Trial::Given { .. } | Trial::Began) {
                return;
            }
            let mut trial = drafts.trial;
            let given = Trial::Given { refused_before };
            trial.set(given);
            if !give_core.invoke_or_log(Command::DownloadArchivePassword {
                download_id,
                password,
                remember: *drafts.remember.peek(),
            }) {
                trial.set(Trial::Idle);
                return;
            }
            spawn(async move {
                timer(ANSWER_WAIT).await;
                // It failed before it was seen to begin, as one before it had.
                if *trial.peek() == given {
                    drafts.refuse();
                }
            });
        };
        let give_enter = give.clone();

        let head = SheetHead::new(
            "archive-locked",
            self.download.filename.clone(),
            if trying {
                "Trying the password"
            } else if refused {
                "The passwords tried so far don't open it"
            } else {
                "Locked with a password"
            },
            self.on_close.clone(),
        )
        .tone(if refused { DiscTone::Danger } else { DiscTone::Off });

        let field = rect()
            .width(Size::fill())
            .offset_x(aside)
            // Empty and focused again each time the panel opens.
            .key(self.opening)
            .child(
                Tile::new().child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(6.0)
                        .child(
                            WellField::new(drafts.password, "Password")
                                .masked(!*shown.read())
                                .focused()
                                .focus_again(*to_field.read())
                                .on_submit(move |_: String| give_enter()),
                        )
                        .child(
                            IconButton::new(
                                if *shown.read() { "hide-text" } else { "show-text" },
                                if *shown.read() {
                                    "Hide the password"
                                } else {
                                    "Show the password"
                                },
                            )
                            .size(32.0)
                            .icon_size(IconSize::Regular)
                            .on_press(move |_| {
                                let (next, seq) = (!*shown.peek(), *to_field.peek() + 1);
                                shown.set(next);
                                to_field.set(seq);
                            }),
                        ),
                ),
            );
        let remember = *drafts.remember.read();
        let mut set_remember = drafts.remember;
        let remember_tile = ControlTile::switch("key", "Remember it", remember)
            .value(if remember {
                "Tried on other archives too"
            } else {
                "Only for this one"
            })
            .width(Size::fill())
            .on_press(move |()| set_remember.set(!remember));

        let on_cancel = self.on_close.clone();
        let foot = sheet_foot(
            &theme,
            "",
            vec![
                CapsuleButton::new(if trying { "Close" } else { "Cancel" }, move |()| on_cancel.call(()))
                    .into_element(),
                CapsuleButton::new(if trying { "Opening" } else { "Open" }, move |()| give())
                    .icon("extract")
                    .primary(true)
                    .disabled(trying || drafts.password.read().is_empty())
                    .into_element(),
            ],
        );
        sheet_inside(
            self.room,
            rect()
                .child(head)
                .child(gap())
                .child(field)
                .child(gap())
                .child(remember_tile),
            foot,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_is_refused_only_after_it_was_tried() {
        let locked = |wrong| ArchivePhase::NeedPassword { wrong };
        let working = |done| ArchivePhase::Extracting {
            done,
            total: None,
            current: String::new(),
        };
        let first = Trial::Given { refused_before: false };
        let again = Trial::Given { refused_before: true };
        assert_eq!(next(Trial::Idle, Some(&locked(true))), Trial::Idle);
        // Right after it was given, the old answer still stands.
        assert_eq!(next(first, Some(&locked(false))), first);
        assert_eq!(next(again, Some(&locked(true))), again);
        // Refused at once.
        assert_eq!(next(first, Some(&locked(true))), Trial::Refused);
        assert_eq!(next(again, Some(&working(0))), Trial::Began);
        assert_eq!(next(Trial::Began, Some(&ArchivePhase::Testing)), Trial::Began);
        assert_eq!(next(Trial::Began, Some(&locked(true))), Trial::Refused);
        assert_eq!(next(Trial::Began, Some(&working(4096))), Trial::Opened);
        assert_eq!(next(Trial::Began, Some(&ArchivePhase::Good)), Trial::Opened);
    }
}
