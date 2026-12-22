// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Fields the download panels share, for inside a control tile (`kit::tile`).

use crate::ui::core_view::use_core;
use crate::ui::downloads::icons::category_icon;
use crate::ui::kit::tile::well_color;
use crate::ui::kit::{CapsuleButton, RoundAction, TextField};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::downloads::categories::Category;

const FIELD_HEIGHT: f32 = 32.0;

/// A line of text in a well.
#[derive(Clone, PartialEq)]
pub struct WellField {
    draft: State<String>,
    placeholder: String,
    width: Size,
    align: TextAlign,
    masked: bool,
    focused: bool,
    focus_again: u64,
    select_all: bool,
    /// The height of a field of several lines.
    lines: Option<f32>,
    /// The draft is taken when the field is left or Enter is pressed.
    on_done: Option<EventHandler<String>>,
    /// Enter was pressed.
    on_submit: Option<EventHandler<String>>,
}

impl WellField {
    pub fn new(draft: State<String>, placeholder: impl Into<String>) -> Self {
        Self {
            draft,
            placeholder: placeholder.into(),
            width: Size::flex(1.0),
            align: TextAlign::default(),
            masked: false,
            focused: false,
            focus_again: 0,
            select_all: false,
            lines: None,
            on_done: None,
            on_submit: None,
        }
    }

    /// Dots in place of what is typed.
    pub fn masked(mut self, masked: bool) -> Self {
        self.masked = masked;
        self
    }

    /// Takes the keyboard when it is shown.
    pub fn focused(mut self) -> Self {
        self.focused = true;
        self
    }

    /// Takes the keyboard back each time `seq` changes, after a press on something beside it.
    pub fn focus_again(mut self, seq: u64) -> Self {
        self.focus_again = seq;
        self
    }

    /// Takes the keyboard when it is shown, with everything in it selected.
    pub fn selected(mut self) -> Self {
        self.select_all = true;
        self.focused()
    }

    /// Several lines, `height` tall. Enter starts a new one.
    pub fn lines(mut self, height: f32) -> Self {
        self.lines = Some(height);
        self
    }

    pub fn on_submit(mut self, handler: impl Into<EventHandler<String>>) -> Self {
        self.on_submit = Some(handler.into());
        self
    }

    pub fn width(mut self, width: Size) -> Self {
        self.width = width;
        self
    }

    pub fn align(mut self, align: TextAlign) -> Self {
        self.align = align;
        self
    }

    pub fn on_done(mut self, handler: impl Into<EventHandler<String>>) -> Self {
        self.on_done = Some(handler.into());
        self
    }
}

impl Component for WellField {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let well = well_color(&theme);
        let mut field = TextField::new(self.draft)
            .placeholder(self.placeholder.clone())
            .width(Size::fill())
            .padding(Gaps::new(7.0, 11.0, 7.0, 11.0))
            .masked(self.masked)
            .auto_focus(self.focused)
            .select_all_on_open(self.select_all)
            .select_all_seq(self.focus_again)
            .corner_radius(CornerRadius::new_all(FIELD_HEIGHT / 2.0))
            .background(well)
            .focus_background(well)
            .focus_border(theme.color(ThemeRole::FocusRing), 1.5)
            .text_align(self.align)
            .color(theme.color(ThemeRole::Text))
            .placeholder_color(theme.color(ThemeRole::TextMuted));
        if let Some(done) = &self.on_done {
            field = field.on_submit(done.clone()).on_blur(done.clone());
        }
        if let Some(height) = self.lines {
            field = field.multiline(true).height(Size::px(height));
        } else if let Some(submit) = &self.on_submit {
            field = field.on_submit(submit.clone());
        }
        rect().width(self.width.clone()).font_size(13.0).child(field)
    }
}

/// A folder: its path, typed or chosen in the system's dialog.
#[derive(Clone, PartialEq)]
pub struct FolderField {
    draft: State<String>,
    title: &'static str,
    on_done: Option<EventHandler<String>>,
}

impl FolderField {
    /// `title` names the system's dialog.
    pub fn new(draft: State<String>, title: &'static str) -> Self {
        Self {
            draft,
            title,
            on_done: None,
        }
    }

    /// The folder was typed or chosen.
    pub fn on_done(mut self, handler: impl Into<EventHandler<String>>) -> Self {
        self.on_done = Some(handler.into());
        self
    }
}

impl Component for FolderField {
    fn render(&self) -> impl IntoElement {
        let mut draft = self.draft;
        let title = self.title;
        let done = self.on_done.clone();
        let choose = move |()| {
            let (send, receive) = async_channel::bounded(1);
            let start = draft.peek().clone();
            let _ = std::thread::Builder::new()
                .name("zendia-download-folder".to_string())
                .spawn(move || {
                    let mut dialog = rfd::FileDialog::new().set_title(title);
                    if std::path::Path::new(&start).is_dir() {
                        dialog = dialog.set_directory(&start);
                    }
                    let _ = send.send_blocking(dialog.pick_folder());
                });
            let done = done.clone();
            spawn(async move {
                if let Ok(Some(folder)) = receive.recv().await {
                    let folder = folder.to_string_lossy().into_owned();
                    draft.set(folder.clone());
                    if let Some(done) = done {
                        done.call(folder);
                    }
                }
            });
        };
        let mut field = WellField::new(self.draft, "Folder");
        if let Some(done) = &self.on_done {
            field = field.on_done(done.clone());
        }
        rect()
            .width(Size::flex(1.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(6.0)
            .child(field)
            .child(CapsuleButton::new("Choose…", choose).height(FIELD_HEIGHT))
    }
}

/// A row in a tile: what it is, then the thing itself.
#[derive(Clone, PartialEq)]
pub struct FieldRow {
    name: &'static str,
    child: Element,
}

impl FieldRow {
    pub fn new(name: &'static str, child: impl IntoElement) -> Self {
        Self {
            name,
            child: child.into_element(),
        }
    }
}

impl Component for FieldRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(10.0)
            .child(
                label()
                    .width(Size::px(52.0))
                    .text(self.name)
                    .font_size(13.0)
                    .font_weight(FontWeight::MEDIUM)
                    .color(theme.color(ThemeRole::TextMuted)),
            )
            .child(self.child.clone())
    }
}

/// A category's name and icon; no category stands for "by file type".
pub fn category_face(categories: &[Category], id: &str) -> (String, &'static str) {
    if id.is_empty() {
        return ("By file type".to_string(), "by-type");
    }
    categories.iter().find(|category| category.id == id).map_or_else(
        || (id.to_string(), "folder"),
        |category| (category.name.clone(), category_icon(&category.id)),
    )
}

/// Every category as a disc with its name, four to a row, the chosen one green.
#[derive(Clone, PartialEq)]
pub struct CategoryChoices {
    chosen: String,
    /// The width there is for them.
    width: f32,
    on_choose: EventHandler<String>,
}

impl CategoryChoices {
    pub fn new(chosen: impl Into<String>, width: f32, on_choose: impl Into<EventHandler<String>>) -> Self {
        Self {
            chosen: chosen.into(),
            width,
            on_choose: on_choose.into(),
        }
    }
}

impl Component for CategoryChoices {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let categories = core.model().read().download_prefs.general.categories.clone();
        let mut choices = vec![String::new()];
        choices.extend(categories.iter().map(|category| category.id.clone()));
        let cell = self.width / 4.0;
        rect()
            .width(Size::fill())
            .spacing(10.0)
            .children(choices.chunks(4).enumerate().map(|(index, row)| {
                rect()
                    .key(index)
                    .direction(Direction::Horizontal)
                    .children(row.iter().map(|id| {
                        let (name, icon) = category_face(&categories, id);
                        let (choose, to) = (self.on_choose.clone(), id.clone());
                        RoundAction::new(icon, name, move |()| choose.call(to.clone()))
                            .choice(*id == self.chosen)
                            .width(cell)
                            .key(id.clone())
                            .into_element()
                    }))
                    .into_element()
            }))
    }
}
