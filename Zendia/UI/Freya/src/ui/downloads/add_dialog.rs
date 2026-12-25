// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The add download panel: an address, a batch pattern, or text full of links. A single address is checked with the
//! server first, and what it answers opens under the address. The panel's main button is always the next step: it
//! looks at what is typed, then adds it. The core owns the dialog; this view keeps only what is being typed.

use crate::ui::core_view::{CoreView, use_core};
use crate::ui::downloads::details_card::fact;
use crate::ui::downloads::fields::{CategoryChoices, FieldRow, FolderField, WellField, category_face};
use crate::ui::downloads::icons::download_file_icon;
use crate::ui::downloads::sheet::{
    AddressList, Ghosts, Notice, SHEET_PADDING, Sheet, SheetHead, counted, drawer_tile, gap, sheet_foot, sheet_inside,
    tile_row, use_openings,
};
use crate::ui::kit::reveal::Reveal;
use crate::ui::kit::{
    CapsuleButton, ControlTile, DiscTone, Flag, RoundAction, Segment, Segmented, Tile, use_last_some,
};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use std::path::{Path, PathBuf};
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::add::{AddDialogState, AddMode, AddPhase, ProbeInfo, StartWhen};
use zendia_browser_core::downloads::categories::{Category, category_dir};
use zendia_browser_core::downloads::geo::country_name;
use zendia_browser_core::downloads::queues::{LATER_QUEUE, MAIN_QUEUE};
use zendia_browser_core::downloads::{display_host, format_bytes, format_display_url};
use zendia_browser_core::model::DownloadKind;

const WIDTH: f32 = 484.0;
const INNER_WIDTH: f32 = WIDTH - 2.0 * SHEET_PADDING;

const MODES: [(AddMode, &str); 3] = [
    (AddMode::Single, "single"),
    (AddMode::Batch, "batch"),
    (AddMode::List, "list"),
];

/// What the panel's main button does next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// Asks the server about the address, or works out the addresses; nothing to look at while nothing is typed.
    Look {
        ready: bool,
    },
    /// The server is being asked.
    Wait,
    /// The address is already in the list.
    Choose,
    Add,
}

fn next_step(dialog: &AddDialogState, typed: &str) -> Step {
    let typed = typed.trim();
    let look = Step::Look {
        ready: !typed.is_empty(),
    };
    // What was found is about what was typed then.
    if typed.is_empty() || typed != dialog.input.trim() {
        return look;
    }
    match (&dialog.phase, dialog.mode) {
        (_, AddMode::Batch | AddMode::List) if dialog.expanded.is_empty() => look,
        (_, AddMode::Batch | AddMode::List) => Step::Add,
        (AddPhase::Editing, _) => look,
        (AddPhase::Probing, _) => Step::Wait,
        (AddPhase::Duplicate { .. }, _) => Step::Choose,
        (AddPhase::Info { .. } | AddPhase::ProbeFailed { .. }, _) => Step::Add,
    }
}

/// Whether there is something to show under what is `typed`: what was found for exactly that.
fn has_answer(dialog: &AddDialogState, typed: &str) -> bool {
    let typed = typed.trim();
    if typed.is_empty() || typed != dialog.input.trim() {
        return false;
    }
    match dialog.mode {
        AddMode::Single => dialog.phase != AddPhase::Editing,
        AddMode::Batch | AddMode::List => !dialog.expanded.is_empty() || dialog.problem.is_some(),
    }
}

/// The folder of the category `picked`, worked out from the folder the core chose for the category it chose. `None`
/// when that doesn't tell where the main folder is.
fn folder_of_category(categories: &[Category], dialog: &AddDialogState, picked: &str) -> Option<String> {
    if picked.is_empty() || dialog.category.as_deref() == Some(picked) {
        return Some(dialog.folder.clone());
    }
    let folder_of = |id: &str| {
        categories
            .iter()
            .find(|category| category.id == id)
            .and_then(|category| category.folder.clone())
    };
    let chosen = PathBuf::from(&dialog.folder);
    let main = match dialog.category.as_deref().and_then(folder_of) {
        None => Some(chosen),
        Some(folder) if Path::new(&folder).is_absolute() || folder.starts_with("~/") => None,
        Some(folder) => {
            let parts = Path::new(&folder).components().count();
            chosen
                .ends_with(&folder)
                .then(|| chosen.ancestors().nth(parts).map(Path::to_path_buf))
                .flatten()
        }
    };
    let folder = match folder_of(picked) {
        Some(folder) if Path::new(&folder).is_absolute() => PathBuf::from(folder),
        Some(folder) => category_dir(&folder, &main?),
        None => main?,
    };
    Some(folder.to_string_lossy().into_owned())
}

/// What the panel holds until something is added.
#[derive(Clone, Copy, PartialEq)]
struct Drafts {
    input: State<String>,
    name: State<String>,
    folder: State<String>,
    note: State<String>,
    category: State<String>,
    queue: State<String>,
}

/// The tile whose drawer is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drawer {
    Category,
    Server,
    Queue,
}

#[derive(Clone, PartialEq)]
pub struct AddDownloadLayer;

impl Component for AddDownloadLayer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let current = core
            .read_slices(crate::ui::core_view::SliceMask::DOWNLOADS)
            .download_add
            .clone();
        let is_open = current.is_some();
        let opening = use_openings(is_open);
        let shown = use_last_some(&current);

        let mut for_request = use_state(|| 0u64);
        let mut drafts = Drafts {
            input: use_state(String::new),
            name: use_state(String::new),
            folder: use_state(String::new),
            note: use_state(String::new),
            category: use_state(String::new),
            queue: use_state(|| MAIN_QUEUE.to_string()),
        };
        let mut drawer = use_state(|| None::<Drawer>);
        // The answer the drafts were last filled from.
        let mut filled = use_state(|| None::<(String, AddPhase)>);

        let Some(dialog) = shown else {
            return rect().into_element();
        };
        if *for_request.peek() != dialog.request_id {
            for_request.set(dialog.request_id);
            drafts.note.set(String::new());
            drafts.queue.set(MAIN_QUEUE.to_string());
            drawer.set(None);
            filled.set(None);
        }
        let answer = (dialog.input.clone(), dialog.phase.clone());
        if filled.peek().as_ref() != Some(&answer) {
            filled.set(Some(answer));
            // The core completes an address (`example.org/x` gets its scheme).
            drafts.input.set(dialog.input.clone());
            drafts.folder.set(dialog.folder.clone());
            drafts.category.set(dialog.category.clone().unwrap_or_default());
            if let AddPhase::Info { probe } = &dialog.phase {
                drafts.name.set(probe.filename.clone());
            }
        }
        let close = EventHandler::new(move |()| {
            core.invoke_or_log(Command::DownloadAddDialogClose);
        });
        Sheet {
            open: is_open,
            opening,
            name: "Add download",
            width: WIDTH,
            closes_beside: false,
            on_close: close.clone(),
        }
        .show(AddTiles {
            dialog,
            drafts,
            drawer,
            opening,
            room: Sheet::room(),
            on_close: close,
        })
    }
}

/// The panel inside its glass (so its colours are the glass's ink).
#[derive(Clone, PartialEq)]
struct AddTiles {
    dialog: AddDialogState,
    drafts: Drafts,
    drawer: State<Option<Drawer>>,
    opening: u64,
    room: f32,
    on_close: EventHandler<()>,
}

/// Adds what was found, started when `later` and the chosen queue say.
fn add(core: &CoreView, drafts: Drafts, later: bool) {
    let filled = |draft: State<String>| Some(draft.peek().trim().to_string()).filter(|text| !text.is_empty());
    let queue = drafts.queue.peek().clone();
    core.invoke_or_log(Command::DownloadAddDialogConfirm {
        filename: filled(drafts.name),
        folder: filled(drafts.folder),
        category: filled(drafts.category),
        description: filled(drafts.note),
        start: match queue.as_str() {
            _ if later => StartWhen::Later,
            MAIN_QUEUE => StartWhen::Now,
            _ => StartWhen::Queue { id: queue },
        },
    });
}

impl AddTiles {
    fn head(&self) -> SheetHead {
        let name = self.drafts.name.read().clone();
        match &self.dialog.phase {
            AddPhase::Info { probe } if self.dialog.mode == AddMode::Single => {
                let size = probe
                    .total_bytes
                    .map(format_bytes)
                    .unwrap_or_else(|| "Unknown size".to_string());
                SheetHead::new(
                    download_file_icon(&name, DownloadKind::Http).0,
                    if name.trim().is_empty() {
                        probe.filename.clone()
                    } else {
                        name
                    },
                    format!("{size} · {}", display_host(&probe.final_url)),
                    self.on_close.clone(),
                )
            }
            AddPhase::Probing => SheetHead::new(
                "downloads",
                "Add download",
                format!("Asking {}", display_host(&self.dialog.input)),
                self.on_close.clone(),
            ),
            _ => SheetHead::new("downloads", "Add download", "", self.on_close.clone()),
        }
    }

    /// Where the address, the pattern or the text is typed.
    fn source(&self, theme: &crate::ui::theme::ResolvedTheme, on_submit: EventHandler<String>) -> Tile {
        let mode = self.dialog.mode;
        let field = WellField::new(
            self.drafts.input,
            match mode {
                AddMode::Single => "https://example.org/file.zip",
                AddMode::Batch => "https://example.org/photos/img[001-120].jpg",
                AddMode::List => "Paste text with links in it, or a list from another download manager",
            },
        )
        .width(Size::fill())
        .focused();
        Tile::new()
            .spacing(7.0)
            .child(
                rect()
                    .width(Size::fill())
                    // Another field for each way of typing, and focused again each time the panel opens.
                    .key((self.opening, mode as u8))
                    .child(if mode == AddMode::List {
                        field.lines(116.0)
                    } else {
                        field.on_submit(on_submit)
                    }),
            )
            .maybe_child((mode == AddMode::Batch).then(|| {
                label()
                    .width(Size::fill())
                    .text("[001-120] counts up. [a-z] and [0-100:5] work too.")
                    .font_size(12.0)
                    .color(theme.color(ThemeRole::TextMuted))
            }))
    }
}

impl Component for AddTiles {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let dialog = &self.dialog;
        let drafts = self.drafts;
        let typed = drafts.input.read().clone();
        let step = next_step(dialog, &typed);
        // What was found goes away with the first letter typed after it.
        let answered = has_answer(dialog, &typed);

        let go = {
            let (core, dialog) = (core.clone(), dialog.clone());
            move |text: String| match next_step(&dialog, &text) {
                Step::Look { ready: true } => {
                    core.invoke_or_log(Command::DownloadAddDialogProbe { input: text });
                }
                Step::Add => add(&core, drafts, false),
                Step::Look { ready: false } | Step::Wait | Step::Choose => {}
            }
        };

        let mode_core = core.clone();
        let modes = Segmented::new(
            vec![
                Segment::new("Address", 104.0).icon("link"),
                Segment::new("Batch", 92.0).icon("numbered-links"),
                Segment::new("Links", 90.0).icon("link-list"),
            ],
            MODES.iter().position(|(mode, _)| *mode == dialog.mode).unwrap_or(0),
            move |index: usize| {
                mode_core.invoke_or_log(Command::DownloadAddDialogOpen {
                    input: Some(drafts.input.peek().clone()),
                    mode: Some(MODES[index].1.to_string()),
                });
            },
        );

        let answer: Element = match (&dialog.phase, dialog.mode) {
            (_, AddMode::Batch | AddMode::List) => Found {
                addresses: dialog.expanded.clone(),
                problem: dialog.problem.clone(),
                drafts,
            }
            .into_element(),
            (AddPhase::Editing, _) => rect().into_element(),
            (AddPhase::Probing, _) => Ghosts(&[(1, 134.0), (2, 54.0)]).into_element(),
            (
                AddPhase::Duplicate {
                    existing_name,
                    finished,
                    ..
                },
                _,
            ) => Notice {
                icon: download_file_icon(existing_name, DownloadKind::Http).0,
                tone: DiscTone::Busy,
                title: existing_name.clone(),
                words: if *finished {
                    "Already in your list, and finished"
                } else {
                    "Already in your list, not finished yet"
                }
                .to_string(),
            }
            .into_element(),
            (AddPhase::Info { probe }, _) => Choices {
                dialog: dialog.clone(),
                probe: Some(probe.clone()),
                drafts,
                drawer: self.drawer,
            }
            .into_element(),
            (AddPhase::ProbeFailed { message }, _) => rect()
                .width(Size::fill())
                .child(Notice {
                    icon: "warning",
                    tone: DiscTone::Busy,
                    title: "The server didn't answer the check".to_string(),
                    words: format!(
                        "{}. You can still add it; the download tries again.",
                        message.trim_end_matches('.')
                    ),
                })
                .child(gap())
                .child(Choices {
                    dialog: dialog.clone(),
                    probe: None,
                    drafts,
                    drawer: self.drawer,
                })
                .into_element(),
        };
        // A new node per answer: swapped in place, the card kept the old one's height.
        let answer_key = (
            dialog.request_id,
            match &dialog.phase {
                AddPhase::Editing => 0u8,
                AddPhase::Probing => 1,
                AddPhase::Info { .. } => 2,
                AddPhase::ProbeFailed { .. } => 3,
                AddPhase::Duplicate { .. } => 4,
            },
        );

        let on_close = self.on_close.clone();
        let mut buttons = vec![CapsuleButton::new("Cancel", move |()| on_close.call(())).into_element()];
        match step {
            Step::Look { ready } => {
                let go = go.clone();
                buttons.push(
                    CapsuleButton::new(
                        match dialog.mode {
                            AddMode::Single => "Check",
                            AddMode::Batch => "Preview",
                            AddMode::List => "Find links",
                        },
                        move |()| go(drafts.input.peek().clone()),
                    )
                    .icon("search")
                    .primary(true)
                    .disabled(!ready)
                    .into_element(),
                );
            }
            Step::Choose => {
                let choose = |label: &'static str, choice: &'static str| {
                    let core = core.clone();
                    CapsuleButton::new(label, move |()| {
                        core.invoke_or_log(Command::DownloadAddDialogDuplicate { choice: choice.into() });
                    })
                };
                let finished = matches!(dialog.phase, AddPhase::Duplicate { finished: true, .. });
                buttons.push(choose("Download again", "number").icon("downloads").into_element());
                buttons.push(
                    if finished {
                        choose("Open it", "resume").icon("open-file")
                    } else {
                        choose("Resume it", "resume").icon("play")
                    }
                    .primary(true)
                    .into_element(),
                );
            }
            Step::Wait | Step::Add => {
                let (later_core, now_core) = (core.clone(), core.clone());
                let waiting = step == Step::Wait;
                let words = if *drafts.queue.read() != MAIN_QUEUE {
                    "Add to queue".to_string()
                } else if dialog.mode == AddMode::Single || dialog.expanded.len() == 1 {
                    "Download".to_string()
                } else {
                    format!("Download {}", dialog.expanded.len())
                };
                let size = match &dialog.phase {
                    AddPhase::Info { probe } if dialog.mode == AddMode::Single => probe.total_bytes.map(format_bytes),
                    _ => None,
                };
                buttons.push(
                    CapsuleButton::new("Later", move |()| add(&later_core, drafts, true))
                        .icon("schedule")
                        .disabled(waiting)
                        .into_element(),
                );
                buttons.push(
                    CapsuleButton::new(words, move |()| add(&now_core, drafts, false))
                        .icon("downloads")
                        .detail(size)
                        .primary(true)
                        .disabled(waiting)
                        .into_element(),
                );
            }
        }

        sheet_inside(
            self.room,
            rect()
                .child(self.head())
                .child(gap())
                .child(modes)
                .child(gap())
                .child(self.source(&theme, EventHandler::new(go)))
                .child(
                    Reveal::new(answered).child(rect().width(Size::fill()).key(answer_key).child(gap()).child(answer)),
                ),
            sheet_foot(&theme, "", buttons),
        )
    }
}

/// The addresses a pattern or a text gives, and where they all go.
#[derive(Clone, PartialEq)]
struct Found {
    addresses: Vec<String>,
    problem: Option<String>,
    drafts: Drafts,
}

impl Component for Found {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        if let Some(problem) = &self.problem {
            return Notice {
                icon: "warning",
                tone: DiscTone::Busy,
                title: "Nothing to download yet".to_string(),
                words: problem.clone(),
            }
            .into_element();
        }
        rect()
            .width(Size::fill())
            .child(
                Tile::new()
                    .padding(Gaps::new(10.0, 8.0, 6.0, 8.0))
                    .spacing(5.0)
                    .child(
                        rect().padding(Gaps::new(0.0, 0.0, 0.0, 8.0)).child(
                            label()
                                .text(counted(self.addresses.len(), "address", "addresses"))
                                .font_size(13.0)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(theme.color(ThemeRole::Text)),
                        ),
                    )
                    .child(AddressList {
                        addresses: self.addresses.clone(),
                        rows: 6.5,
                    }),
            )
            .child(gap())
            .child(Tile::new().child(FieldRow::new(
                "Folder",
                FolderField::new(self.drafts.folder, "Choose where the downloads go"),
            )))
            .into_element()
    }
}

/// What can be chosen for one download: its name and folder, a note, its category and queue; and what the server said.
#[derive(Clone, PartialEq)]
struct Choices {
    dialog: AddDialogState,
    probe: Option<ProbeInfo>,
    drafts: Drafts,
    drawer: State<Option<Drawer>>,
}

impl Component for Choices {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let mut drafts = self.drafts;
        let (categories, queues) = {
            let model = core.model().read();
            let queues: Vec<(String, String)> = model
                .download_queues
                .queues
                .iter()
                .filter(|queue| queue.id != LATER_QUEUE)
                .map(|queue| (queue.id.clone(), queue.name.clone()))
                .collect();
            (model.download_prefs.general.folder_categories(), queues)
        };
        let mut drawer = self.drawer;
        let open = *drawer.read();
        let mut toggle = move |which: Drawer| {
            let next = (*drawer.peek() != Some(which)).then_some(which);
            drawer.set(next);
        };
        // What the drawer shows while it closes.
        let mut last = use_state(|| Drawer::Category);
        if let Some(open) = open
            && *last.peek() != open
        {
            last.set(open);
        }

        let chosen = drafts.category.read().clone();
        let (category, category_icon) = category_face(&categories, &chosen);
        let queue = drafts.queue.read().clone();
        let mut doors = tile_row().child(
            ControlTile::new(category_icon, "Category", category)
                .opens(open == Some(Drawer::Category))
                .on_press(move |()| toggle(Drawer::Category)),
        );
        if let Some(probe) = &self.probe {
            doors = doors.child(
                ControlTile::new("globe", "Server", display_host(&probe.final_url))
                    .opens(open == Some(Drawer::Server))
                    .on_press(move |()| toggle(Drawer::Server)),
            );
        }
        // Only worth a tile when there is a queue to choose.
        let queue_door = (queues.len() > 1).then(|| {
            let name = queues
                .iter()
                .find(|(id, _)| *id == queue)
                .map_or_else(|| queue.clone(), |(_, name)| name.clone());
            rect().width(Size::fill()).child(gap()).child(
                ControlTile::new("queue", "Queue", name)
                    .width(Size::fill())
                    .opens(open == Some(Drawer::Queue))
                    .on_press(move |()| toggle(Drawer::Queue)),
            )
        });

        let shown = open.unwrap_or(*last.peek());
        let room = INNER_WIDTH - 24.0;
        let upper: Element = match (&self.probe, shown) {
            (Some(probe), Drawer::Server) => ServerFacts { probe: probe.clone() }.into_element(),
            _ => {
                let (dialog, categories) = (self.dialog.clone(), categories.clone());
                CategoryChoices::new(chosen, room, move |to: String| {
                    // The folder goes along until another one is chosen.
                    let before = folder_of_category(&categories, &dialog, &drafts.category.peek());
                    if before.as_ref() == Some(&*drafts.folder.peek())
                        && let Some(folder) = folder_of_category(&categories, &dialog, &to)
                    {
                        drafts.folder.set(folder);
                    }
                    drafts.category.set(to);
                })
                .into_element()
            }
        };
        let queue_choices = rect()
            .width(Size::fill())
            .spacing(10.0)
            .children(queues.chunks(3).enumerate().map(|(index, row)| {
                rect()
                    .key(index)
                    .direction(Direction::Horizontal)
                    .children(row.iter().map(|(id, name)| {
                        let to = id.clone();
                        RoundAction::new("queue", name.clone(), move |()| drafts.queue.set(to.clone()))
                            .choice(*id == queue)
                            .width(room / 3.0)
                            .key(id.clone())
                            .into_element()
                    }))
                    .into_element()
            }));

        rect()
            .width(Size::fill())
            .child(
                Tile::new()
                    .spacing(7.0)
                    .child(FieldRow::new("Name", WellField::new(drafts.name, "File name")))
                    .child(FieldRow::new(
                        "Folder",
                        FolderField::new(drafts.folder, "Choose where the download goes"),
                    ))
                    .child(FieldRow::new(
                        "Note",
                        WellField::new(drafts.note, "Anything to remember"),
                    )),
            )
            .child(gap())
            .child(doors)
            .child(Reveal::new(matches!(open, Some(Drawer::Category | Drawer::Server))).child(drawer_tile(upper)))
            .maybe_child(queue_door)
            .child(
                Reveal::new(open == Some(Drawer::Queue))
                    .key("queues")
                    .child(drawer_tile(queue_choices)),
            )
    }
}

/// What the server said of the file.
#[derive(Clone, PartialEq)]
struct ServerFacts {
    probe: ProbeInfo,
}

impl Component for ServerFacts {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let probe = &self.probe;
        let place = probe.server_country.as_ref().map(|country| {
            Flag {
                country: country.clone(),
                height: 11.0,
            }
            .into_element()
        });
        let ip = probe.server_ip.as_ref().map(|ip| {
            let words = match &probe.server_country {
                Some(country) => format!("{ip} · {}", country_name(country)),
                None => ip.clone(),
            };
            fact(&theme, "IP address", words).maybe_child(place)
        });
        rect()
            .width(Size::fill())
            .spacing(9.0)
            .child(fact(&theme, "Address", format_display_url(&probe.final_url)))
            .maybe_child(ip)
            .maybe_child(probe.mime_type.as_ref().map(|kind| fact(&theme, "Type", kind.clone())))
            .child(fact(
                &theme,
                "Resuming",
                if probe.accepts_ranges {
                    "Picks up where it stopped"
                } else {
                    "Starts over if it stops"
                },
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zendia_browser_core::downloads::categories::{built_in_categories, with_folders};
    use zendia_browser_core::model::DownloadId;

    fn dialog(mode: AddMode, phase: AddPhase) -> AddDialogState {
        AddDialogState {
            request_id: 1,
            mode,
            input: "https://a.example/x.zip".into(),
            phase,
            folder: "/dl/Compressed".into(),
            category: Some("compressed".into()),
            expanded: Vec::new(),
            problem: None,
        }
    }

    #[test]
    fn the_main_button_is_the_next_step() {
        let look = Step::Look { ready: true };
        let address = "https://a.example/x.zip";
        let editing = dialog(AddMode::Single, AddPhase::Editing);
        assert_eq!(next_step(&editing, " "), Step::Look { ready: false });
        assert_eq!(next_step(&editing, address), look);
        assert_eq!(
            next_step(&dialog(AddMode::Single, AddPhase::Probing), address),
            Step::Wait
        );
        let known = dialog(
            AddMode::Single,
            AddPhase::Info {
                probe: ProbeInfo::default(),
            },
        );
        assert_eq!(next_step(&known, address), Step::Add);
        // Another address was typed since: that one is looked at first.
        assert_eq!(next_step(&known, "https://a.example/y.zip"), look);
        let twice = AddPhase::Duplicate {
            existing: DownloadId(1),
            existing_name: "x.zip".into(),
            finished: true,
        };
        assert_eq!(next_step(&dialog(AddMode::Single, twice), address), Step::Choose);

        let mut batch = dialog(AddMode::Batch, AddPhase::Editing);
        assert_eq!(next_step(&batch, address), look);
        batch.problem = Some("No pattern".into());
        assert!(has_answer(&batch, address));
        assert!(
            !has_answer(&batch, "https://a.example/[1-3].zip"),
            "that was about other text"
        );
        batch.problem = None;
        assert!(!has_answer(&batch, address));
        batch.expanded.push(address.into());
        assert_eq!(next_step(&batch, address), Step::Add);
    }

    #[test]
    fn the_folder_follows_the_category() {
        let sorted = with_folders(&built_in_categories(), true);
        let known = dialog(AddMode::Single, AddPhase::Editing);
        let to = |picked| folder_of_category(&sorted, &known, picked).map(|folder| folder.replace('\\', "/"));
        assert_eq!(to("music").as_deref(), Some("/dl/Music"));
        assert_eq!(to("compressed").as_deref(), Some("/dl/Compressed"));
        assert_eq!(to("").as_deref(), Some("/dl/Compressed"));
        // `Other` stays in the main folder.
        assert_eq!(to("other").as_deref(), Some("/dl"));

        // A folder that isn't the category's says nothing of the main one.
        let elsewhere = AddDialogState {
            folder: "/media/usb".into(),
            ..known.clone()
        };
        assert_eq!(folder_of_category(&sorted, &elsewhere, "music"), None);

        // Not sorted: everything stays in one folder.
        let flat = with_folders(&built_in_categories(), false);
        assert_eq!(
            folder_of_category(&flat, &known, "music").as_deref(),
            Some("/dl/Compressed")
        );
    }
}
