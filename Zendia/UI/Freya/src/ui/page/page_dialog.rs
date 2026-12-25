/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What a page asks of the user, drawn over that page only (`page_dialog.rs` in the core): the `alert`, `confirm`,
//! `prompt` and "Leave page?" card, the card that asks before another application opens a link, and the colour and
//! date pickers at their field. The page under a card can't be used until it is answered, but the rest of the
//! browser can, as in the old Zendia's tab-modal dialogs.

use crate::ui::core_view::use_core;
use crate::ui::kit::Pressable;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::{
    IconButton, IconSize, KitCheckbox, PopupPresence, TextField, mix_color, surface_glass, use_interactive_feedback,
    use_last_some,
};
use crate::ui::liquid_glass::motion::tokens as glass_motion;
use crate::ui::liquid_glass::spring::use_spring_spec;
use crate::ui::liquid_glass::{Corners, use_glass_appearance};
use crate::ui::theme::{ResolvedScheme, ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::date_picker::{
    self, CivilDate, DateLimits, MONTH_NAMES, PickerValue, TimeOfDay, TimePrecision, WEEKDAY_SHORT_FROM_SUNDAY,
};
use zendia_browser_core::model::TabId;
use zendia_browser_core::page_dialog::{
    DateInputKind, PageDialog, PageDialogKind, color_hex, hsv_to_rgb, parse_color_hex, rgb_to_hsv,
};

/// The card's width, as the old Zendia's tab dialogs had it (Firefox's `min-width: 29em` at 12.6px, about 370px).
const CARD_WIDTH: f32 = 420.0;
/// How far below the page's top edge a card hangs.
const CARD_TOP: f32 = 56.0;

/// The dialogs and pickers of the page in `tab_id`, over that page.
#[derive(Clone, PartialEq)]
pub struct PageDialogLayer {
    tab_id: TabId,
    /// The page's viewport in logical pixels, to keep pickers inside it.
    viewport: (f32, f32),
    key: DiffKey,
}

impl PageDialogLayer {
    pub fn new(tab_id: TabId, viewport: (f32, f32)) -> Self {
        Self {
            tab_id,
            viewport,
            key: DiffKey::None,
        }
    }
}

impl KeyExt for PageDialogLayer {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for PageDialogLayer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let reduce_motion = use_glass_appearance().reduce_motion;
        let (dialog, http_auth, web_share, favicon, active, zoom) = {
            use crate::ui::core_view::SliceMask;
            let overlay_model = core.read_slices(SliceMask::OVERLAYS);
            let dialog = overlay_model.page_dialogs.get(&self.tab_id).cloned();
            let http_auth = overlay_model.http_auth_prompts.get(&self.tab_id).cloned();
            let web_share = overlay_model.web_share_prompts.get(&self.tab_id).cloned();
            if dialog.is_none() && http_auth.is_none() && web_share.is_none() {
                (None, None, None, None, false, 1.0)
            } else {
                drop(overlay_model);
                let model = core.read_slices(SliceMask::OVERLAYS | SliceMask::TABS | SliceMask::PAGE | SliceMask::VIM);
                let tab = model.tab(self.tab_id);
                (
                    dialog,
                    http_auth,
                    web_share,
                    tab.map(|tab| (tab.favicon_image.clone(), tab.favicon.clone())),
                    model.effective_keyed_tab() == Some(self.tab_id) || model.active_tab == Some(self.tab_id),
                    model.zoom_for_tab(self.tab_id),
                )
            }
        };
        let modal = dialog.clone().filter(|dialog| dialog.kind.is_modal());
        let picker = dialog.filter(|dialog| !dialog.kind.is_modal());
        let shown_modal = use_last_some(&modal);
        let shown_picker = use_last_some(&picker);
        // NB: An HTTP login waits behind a script dialog of the same page, which answers first.
        let http_auth = http_auth.filter(|_| modal.is_none());
        let shown_http_auth = use_last_some(&http_auth);
        // NB: A share sheet waits behind a script dialog and a login prompt of the same page.
        let web_share = web_share.filter(|_| modal.is_none() && http_auth.is_none());
        let shown_web_share = use_last_some(&web_share);
        let any_modal = modal.is_some() || http_auth.is_some() || web_share.is_some();

        // The page under a card dims as the card comes, on the card's own spring.
        let mut scrim = use_spring_spec(if any_modal { 1.0 } else { 0.0 }, glass_motion::MORPH_OPEN);
        let mut scrim_target = use_state(|| any_modal);
        if *scrim_target.peek() != any_modal {
            scrim_target.set(any_modal);
            let spec = if any_modal {
                glass_motion::MORPH_OPEN
            } else {
                glass_motion::MORPH_CLOSE
            };
            scrim.spec(spec.motion(reduce_motion));
            scrim.set(if any_modal { 1.0 } else { 0.0 }, false, None);
        }
        let scrim_strength = scrim.value().clamp(0.0, 1.0);

        if shown_modal.is_none()
            && shown_picker.is_none()
            && shown_http_auth.is_none()
            && shown_web_share.is_none()
            && scrim_strength <= 0.01
        {
            return rect().into_element();
        }

        let scrim_alpha = match theme.scheme {
            ResolvedScheme::Dark => 0.42,
            ResolvedScheme::Light => 0.22,
        } * scrim_strength;

        let card = shown_modal.map(|dialog| {
            rect()
                .width(Size::fill())
                .cross_align(Alignment::Center)
                .padding(Gaps::new(CARD_TOP, 16.0, 16.0, 16.0))
                .child(
                    PopupPresence::inline(modal.is_some()).layer(Layer::Relative(4)).child(
                        PageDialogCard {
                            dialog: dialog.clone(),
                            favicon: favicon.clone(),
                            active,
                            key: DiffKey::None,
                        }
                        .key(dialog.seq),
                    ),
                )
        });

        let http_auth_card = shown_http_auth.filter(|_| modal.is_none()).map(|prompt| {
            rect()
                .width(Size::fill())
                .cross_align(Alignment::Center)
                .padding(Gaps::new(CARD_TOP, 16.0, 16.0, 16.0))
                .child(
                    PopupPresence::inline(http_auth.is_some())
                        .layer(Layer::Relative(4))
                        .child(
                            HttpAuthCard {
                                prompt: prompt.clone(),
                                favicon: favicon.clone(),
                                active,
                                key: DiffKey::None,
                            }
                            .key(prompt.seq),
                        ),
                )
        });

        let web_share_card = shown_web_share
            .filter(|_| modal.is_none() && http_auth.is_none())
            .map(|prompt| {
                rect()
                    .width(Size::fill())
                    .cross_align(Alignment::Center)
                    .padding(Gaps::new(CARD_TOP, 16.0, 16.0, 16.0))
                    .child(
                        PopupPresence::inline(web_share.is_some())
                            .layer(Layer::Relative(4))
                            .child(
                                WebShareCard {
                                    prompt: prompt.clone(),
                                    favicon: favicon.clone(),
                                    active,
                                    key: DiffKey::None,
                                }
                                .key(prompt.seq),
                            ),
                    )
            });

        let picker_el = shown_picker.map(|dialog| {
            let (width, height) = picker_size(&dialog.kind);
            // NB: The field's box is in the page's CSS pixels, which the page's zoom scales on screen.
            let anchor = dialog.anchor.map(|(x, y, w, h)| {
                let z = |v: i32| (v as f32 * zoom).round() as i32;
                (z(x), z(y), z(w), z(h))
            });
            let (x, y) = picker_origin(anchor, (width, height), self.viewport);
            let tab_id = self.tab_id;
            let open = picker.is_some();
            rect()
                .position(Position::new_absolute().left(0.0).top(0.0))
                .width(Size::percent(100.0))
                .height(Size::percent(100.0))
                .layer(Layer::Relative(8))
                // NB: A press beside the picker closes it as Cancel, as the old Zendia's popups did.
                .interactive(if open { Interactive::Yes } else { Interactive::No })
                .on_mouse_down(move |e: Event<MouseEventData>| {
                    e.stop_propagation();
                    if open {
                        core.invoke_or_log(Command::PageDialogAnswer {
                            tab_id: Some(tab_id),
                            accepted: false,
                            text: None,
                            color: None,
                            checked: false,
                        });
                    }
                })
                .child(
                    rect()
                        .position(Position::new_absolute().left(x).top(y))
                        .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                        .child(
                            PopupPresence::inline(open).child(match &dialog.kind {
                                PageDialogKind::Color { .. } => ColorPickerCard {
                                    dialog: dialog.clone(),
                                    active,
                                    key: DiffKey::None,
                                }
                                .key(dialog.seq)
                                .into_element(),
                                _ => DatePickerCard {
                                    dialog: dialog.clone(),
                                    active,
                                    key: DiffKey::None,
                                }
                                .key(dialog.seq)
                                .into_element(),
                            }),
                        ),
                )
        });

        rect()
            .position(Position::new_absolute().left(0.0).top(0.0))
            .width(Size::percent(100.0))
            .height(Size::percent(100.0))
            .layer(Layer::Relative(8))
            .interactive(if any_modal || picker.is_some() {
                Interactive::Yes
            } else {
                Interactive::No
            })
            .background(Color::from_argb((scrim_alpha * 255.0).round() as u8, 0, 0, 0))
            // NB: The page under a card takes no input until the card is answered.
            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .on_mouse_up(|e: Event<MouseEventData>| e.stop_propagation())
            .on_wheel(|e: Event<WheelEventData>| e.stop_propagation())
            .maybe_child(card)
            .maybe_child(http_auth_card)
            .maybe_child(web_share_card)
            .maybe_child(picker_el)
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Glass for what stands over a page's text: frosted enough that the text under it doesn't show through, as the
/// agent's Instructions sheet is (`LiquidGlassEverywhere.md`, "Sheets that cover text").
fn sheet_glass() -> crate::ui::liquid_glass::Glass {
    surface_glass(16.0)
        .clarity(1.0)
        .tune(crate::ui::liquid_glass::GlassTune {
            blur: Some(22.0),
            saturate: Some(1.6),
            rim_shine: Some(0.5),
            ..Default::default()
        })
}

/// A text field standing on a dialog's glass: a light well with the accent ring while it has the keys.
fn glass_field(field: TextField, theme: &crate::ui::theme::ResolvedTheme) -> TextField {
    let well = theme.rgba(ThemeRole::Text).with_alpha(0.07).to_color();
    field
        .background(well)
        .focus_background(well)
        .border(theme.rgba(ThemeRole::Text).with_alpha(0.16).to_color(), 1.0)
        .focus_border(theme.color(ThemeRole::Accent), 1.5)
}

/// A picker's size, to place it.
fn picker_size(kind: &PageDialogKind) -> (f32, f32) {
    match kind {
        PageDialogKind::Color { .. } => (264.0, 330.0),
        PageDialogKind::Date { input, .. } => match input {
            DateInputKind::Time => (236.0, 132.0),
            DateInputKind::Month => (280.0, 250.0),
            DateInputKind::DateTimeLocal => (300.0, 404.0),
            DateInputKind::Week => (316.0, 338.0),
            _ => (300.0, 338.0),
        },
        _ => (0.0, 0.0),
    }
}

/// Under the field, or above it when there is no room below; inside the page.
fn picker_origin(anchor: Option<(i32, i32, i32, i32)>, size: (f32, f32), viewport: (f32, f32)) -> (f32, f32) {
    let margin = 8.0;
    let (vw, vh) = viewport;
    let Some((x, y, _w, h)) = anchor else {
        return (((vw - size.0) / 2.0).max(margin), CARD_TOP);
    };
    let (x, y, h) = (x as f32, y as f32, h as f32);
    let below = y + h + 4.0;
    let top = if below + size.1 + margin <= vh || y - size.1 - 4.0 < margin {
        below
    } else {
        y - size.1 - 4.0
    };
    let left = x.min(vw - size.0 - margin).max(margin);
    (left, top.min(vh - size.1 - margin).max(margin))
}

/// The card of one dialog.
#[derive(Clone, PartialEq)]
struct PageDialogCard {
    dialog: PageDialog,
    favicon: Option<(Option<zendia_browser_core::model::FaviconImage>, Option<String>)>,
    /// Its tab is the one in front, so the keys are its.
    active: bool,
    key: DiffKey,
}

impl KeyExt for PageDialogCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for PageDialogCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let initial_text = match &self.dialog.kind {
            PageDialogKind::Prompt { text, .. } => text.clone(),
            // NB: A link sites handle starts on the application, or on the first site when there is none.
            PageDialogKind::ExternalUrl {
                application,
                web_handlers,
                ..
            } if !web_handlers.is_empty() => {
                if application.is_empty() {
                    web_handlers[0].url_template.clone()
                } else {
                    "system".to_string()
                }
            }
            _ => String::new(),
        };
        let mut text = use_state(|| initial_text.clone());
        // NB: The page can change the prompt's text while it is open (WebDriver).
        let mut seen_text = use_state(|| initial_text.clone());
        if *seen_text.peek() != initial_text {
            seen_text.set(initial_text.clone());
            text.set(initial_text);
        }
        let mut checked = use_state(|| false);
        let focus_id = use_a11y();
        let focused_once = use_state(|| false);
        let is_prompt = matches!(self.dialog.kind, PageDialogKind::Prompt { .. });
        if self.active && !is_prompt && !*focused_once.peek() {
            let mut focused_once = focused_once;
            focused_once.set(true);
            focus_id.request_focus();
        }

        let tab_id = self.dialog.tab_id;
        let answer = {
            let core = core.clone();
            move |accepted: bool| {
                core.invoke_or_log(Command::PageDialogAnswer {
                    tab_id: Some(tab_id),
                    accepted,
                    text: Some(text.peek().clone()),
                    color: None,
                    checked: *checked.peek(),
                });
            }
        };
        let (cancel_label, accept_label) = self.dialog.buttons();
        // An alert has only OK, which Escape presses too.
        let escape_accepts = cancel_label.is_none();
        let active = self.active;

        let on_key = {
            let answer = answer.clone();
            move |e: Event<KeyboardEventData>| {
                if !active {
                    return;
                }
                match &e.key {
                    Key::Named(NamedKey::Enter) => {
                        e.stop_propagation();
                        e.prevent_default();
                        answer(true);
                    }
                    Key::Named(NamedKey::Escape) => {
                        e.stop_propagation();
                        e.prevent_default();
                        answer(escape_accepts);
                    }
                    _ => {}
                }
            }
        };

        let heading = self.dialog.heading();
        let message = self.dialog.message();
        let is_external = matches!(self.dialog.kind, PageDialogKind::ExternalUrl { .. });
        let favicon = self.favicon.clone().map(|(image, icon)| {
            crate::ui::chrome::sidebar::favicon::TabFavicon::new(image, icon).tile(20.0, 12.0, 5.0)
        });

        let header = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .spacing(10.0)
            .maybe_child(favicon.filter(|_| !matches!(self.dialog.kind, PageDialogKind::BeforeUnload)))
            .child(
                label()
                    .width(Size::flex(1.0))
                    .text(heading)
                    .font_size(14.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .color(theme.color(ThemeRole::Text)),
            );

        // A long message scrolls inside the card rather than growing it past the page.
        let long_message = message.chars().count() > 700 || message.lines().count() > 14;
        let body = (!message.is_empty()).then(|| {
            let mut text_label = label()
                .width(Size::fill())
                .text(message)
                .font_size(13.0)
                .color(theme.color(if is_external {
                    ThemeRole::TextMuted
                } else {
                    ThemeRole::Text
                }));
            if is_external {
                text_label = text_label.max_lines(2).text_overflow(TextOverflow::Ellipsis);
            }
            if long_message {
                ScrollView::new()
                    .width(Size::fill())
                    .height(Size::px(300.0))
                    .child(text_label)
                    .into_element()
            } else {
                text_label.into_element()
            }
        });

        let field = is_prompt.then(|| {
            let submit = answer.clone();
            glass_field(TextField::new(text), &theme)
                .width(Size::fill())
                .auto_focus(active)
                .select_all_on_open(true)
                .corner_radius(CornerRadius::new_all(8.0))
                .padding(Gaps::new(7.0, 10.0, 7.0, 10.0))
                .on_submit(move |_| submit(true))
        });

        // A link whose scheme sites handle: the application and each site, one chosen.
        let choices = match &self.dialog.kind {
            PageDialogKind::ExternalUrl {
                application,
                web_handlers,
                ..
            } if !web_handlers.is_empty() => {
                use crate::ui::kit::{Icon, IconSize};
                let mut options: Vec<(String, String, &'static str)> = Vec::new();
                if !application.is_empty() {
                    options.push(("system".to_string(), application.clone(), "open-app"));
                }
                for handler in web_handlers {
                    options.push((handler.url_template.clone(), handler.name.clone(), "globe"));
                }
                let selected = text.read().clone();
                // The chosen row is marked by glass's gliding plate (LiquidGlassEverywhere.md, "Adding a surface").
                const CHOICE_ROW_HEIGHT: f32 = 34.0;
                const CHOICE_ROW_GAP: f32 = 2.0;
                let selected_index = options.iter().position(|(id, _, _)| *id == selected);
                let accent = theme.color(ThemeRole::Accent);
                let lens_tint =
                    crate::ui::liquid_glass::tokens::rgba(accent.r() as f32, accent.g() as f32, accent.b() as f32, 0.3);
                let mut list = rect().width(Size::fill()).spacing(CHOICE_ROW_GAP).child(
                    crate::ui::kit::selection_plate::SelectionPlate::new(
                        selected_index
                            .map(|index| (index as f32 * (CHOICE_ROW_HEIGHT + CHOICE_ROW_GAP), CHOICE_ROW_HEIGHT)),
                        Color::TRANSPARENT,
                    )
                    .glass(lens_tint)
                    .corner_radius(8.0)
                    .key("handler-plate")
                    .into_element(),
                );
                for (id, name, icon) in options {
                    let is_selected = selected == id;
                    let mut pick = text;
                    let pick_id = id.clone();
                    list = list.child(
                        Pressable::new(8.0).width(Size::fill()).child(
                            rect()
                                .width(Size::fill())
                                .height(Size::px(CHOICE_ROW_HEIGHT))
                                .direction(Direction::Horizontal)
                                .content(Content::Flex)
                                .cross_align(Alignment::Center)
                                .spacing(10.0)
                                .padding(Gaps::new(0.0, 10.0, 0.0, 10.0))
                                .corner_radius(CornerRadius::new_all(8.0))
                                .cursor(CursorIcon::Pointer)
                                .a11y_role(AccessibilityRole::RadioButton)
                                .a11y_alt(name.clone())
                                .on_press(move |e: Event<PressEventData>| {
                                    e.stop_propagation();
                                    pick.set(pick_id.clone());
                                })
                                .child(Icon::new(icon).size(IconSize::Regular).role(ThemeRole::Text))
                                .child(
                                    label()
                                        .width(Size::flex(1.0))
                                        .text(name)
                                        .font_size(13.0)
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis)
                                        .color(theme.color(ThemeRole::Text)),
                                )
                                .maybe_child(
                                    is_selected
                                        .then(|| Icon::new("check").size(IconSize::Regular).role(ThemeRole::Accent)),
                                ),
                        ),
                    );
                }
                Some(list)
            }
            _ => None,
        };

        let offer = self.dialog.offer_label().map(|label| {
            KitCheckbox::new(*checked.read())
                .label(label)
                .on_toggle(move |value: bool| checked.set(value))
        });

        let accent = theme.color(ThemeRole::Accent);
        let on_accent = theme.color(ThemeRole::TextOnAccent);
        let buttons = {
            let mut row = rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .main_align(Alignment::End)
                .spacing(8.0);
            if let Some(cancel) = cancel_label {
                let decline = answer.clone();
                row = row.child(DialogButton {
                    label: cancel.to_string(),
                    primary: false,
                    accent,
                    on_accent,
                    on_press: EventHandler::new(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        decline(false);
                    }),
                    key: DiffKey::from(&"cancel"),
                });
            }
            let accept = answer.clone();
            row.child(DialogButton {
                label: accept_label.to_string(),
                primary: true,
                accent,
                on_accent,
                on_press: EventHandler::new(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    accept(true);
                }),
                key: DiffKey::from(&"accept"),
            })
        };

        sheet_glass().child(
            rect()
                .width(Size::px(CARD_WIDTH))
                .max_width(Size::percent(100.0))
                .padding(Gaps::new(16.0, 18.0, 14.0, 18.0))
                .spacing(12.0)
                .a11y_id(focus_id)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::AlertDialog)
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .on_key_down(on_key.clone())
                .on_global_key_down(move |e: Event<KeyboardEventData>| {
                    // NB: Keys reach the card wherever focus went (a click on the page's chrome), while its tab is in
                    // front, the way a tab-modal dialog keeps them.
                    if matches!(e.key, Key::Named(NamedKey::Enter) | Key::Named(NamedKey::Escape)) {
                        on_key(e);
                    }
                })
                .child(header)
                .maybe_child(body)
                .maybe_child(choices)
                .maybe_child(field)
                .maybe_child(offer)
                .child(buttons),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// The HTTP login of a page (Basic and Digest): "This site is asking you to sign in", the username and password,
/// whether to keep the login, Cancel and Sign in, as the old Zendia's (Firefox's) tab-modal prompt has them.
#[derive(Clone, PartialEq)]
struct HttpAuthCard {
    prompt: zendia_browser_core::http_auth::HttpAuthPrompt,
    favicon: Option<(Option<zendia_browser_core::model::FaviconImage>, Option<String>)>,
    active: bool,
    key: DiffKey,
}

impl KeyExt for HttpAuthCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for HttpAuthCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let username = use_state(|| self.prompt.username.clone());
        let password = use_state(|| self.prompt.password.clone());
        let mut remember = use_state(|| true);
        let mut show_password = use_state(|| false);
        let tab_id = self.prompt.tab_id;
        let offer_save = self.prompt.offer_save;
        let answer = {
            let core = core.clone();
            move |sign_in: bool| {
                core.invoke_or_log(Command::HttpAuthAnswer {
                    tab_id: Some(tab_id),
                    login: sign_in.then(|| (username.peek().clone(), password.peek().clone())),
                    remember: offer_save && *remember.peek(),
                });
            }
        };
        let active = self.active;
        let on_key = {
            let answer = answer.clone();
            move |e: Event<KeyboardEventData>| {
                if !active {
                    return;
                }
                match &e.key {
                    Key::Named(NamedKey::Enter) => {
                        e.stop_propagation();
                        e.prevent_default();
                        answer(true);
                    }
                    Key::Named(NamedKey::Escape) => {
                        e.stop_propagation();
                        e.prevent_default();
                        answer(false);
                    }
                    _ => {}
                }
            }
        };

        let favicon = self.favicon.clone().map(|(image, icon)| {
            crate::ui::chrome::sidebar::favicon::TabFavicon::new(image, icon).tile(20.0, 12.0, 5.0)
        });
        let header = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .spacing(10.0)
            .maybe_child(favicon)
            .child(
                label()
                    .width(Size::flex(1.0))
                    .text(if self.prompt.proxy {
                        "The proxy is asking you to sign in."
                    } else {
                        "This site is asking you to sign in."
                    })
                    .font_size(14.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .color(theme.color(ThemeRole::Text)),
            );
        let warning = self.prompt.warning().map(|text| {
            label()
                .width(Size::fill())
                .text(text)
                .font_size(12.5)
                .color(theme.color(if self.prompt.retry {
                    ThemeRole::Danger
                } else {
                    ThemeRole::Warning
                }))
        });
        let titled = |title: &'static str, field: TextField| {
            rect()
                .width(Size::fill())
                .spacing(4.0)
                .child(
                    label()
                        .text(title)
                        .font_size(11.5)
                        .font_weight(FontWeight::MEDIUM)
                        .color(theme.color(ThemeRole::TextMuted)),
                )
                .child(field)
        };
        let field = |state: State<String>| {
            glass_field(TextField::new(state), &theme)
                .width(Size::fill())
                .corner_radius(CornerRadius::new_all(8.0))
                .padding(Gaps::new(7.0, 10.0, 7.0, 10.0))
        };
        // NB: The first empty field has the keys, so a filled username leaves them to the password.
        let password_first = !self.prompt.username.is_empty() && self.prompt.password.is_empty();
        let user_submit = answer.clone();
        let pass_submit = answer.clone();
        let fields = rect()
            .width(Size::fill())
            .spacing(10.0)
            .font_size(13.0)
            .child(titled(
                "Username",
                field(username)
                    .auto_focus(active && !password_first)
                    .on_submit(move |_| user_submit(true)),
            ))
            .child(titled(
                "Password",
                field(password)
                    .masked(!*show_password.read())
                    .auto_focus(active && password_first)
                    .on_submit(move |_| pass_submit(true)),
            ));
        let checks = rect()
            .width(Size::fill())
            .spacing(6.0)
            .child(
                KitCheckbox::new(*show_password.read())
                    .label("Show password")
                    .on_toggle(move |on: bool| show_password.set(on)),
            )
            .maybe_child(offer_save.then(|| {
                KitCheckbox::new(*remember.read())
                    .label("Use Password Manager to remember this password")
                    .on_toggle(move |on: bool| remember.set(on))
            }));

        let accent = theme.color(ThemeRole::Accent);
        let on_accent = theme.color(ThemeRole::TextOnAccent);
        let decline = answer.clone();
        let accept = answer.clone();
        let buttons = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .main_align(Alignment::End)
            .spacing(8.0)
            .child(DialogButton {
                label: "Cancel".to_string(),
                primary: false,
                accent,
                on_accent,
                on_press: EventHandler::new(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    decline(false);
                }),
                key: DiffKey::from(&"cancel"),
            })
            .child(DialogButton {
                label: "Sign in".to_string(),
                primary: true,
                accent,
                on_accent,
                on_press: EventHandler::new(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    accept(true);
                }),
                key: DiffKey::from(&"accept"),
            });

        sheet_glass().child(
            rect()
                .width(Size::px(CARD_WIDTH))
                .max_width(Size::percent(100.0))
                .padding(Gaps::new(16.0, 18.0, 14.0, 18.0))
                .spacing(12.0)
                .a11y_role(AccessibilityRole::AlertDialog)
                .a11y_alt("Sign in")
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .on_global_key_down(on_key)
                .child(header)
                .child(
                    label()
                        .width(Size::fill())
                        .text(self.prompt.message())
                        .font_size(13.0)
                        .color(theme.color(ThemeRole::Text)),
                )
                .maybe_child(warning)
                .child(fields)
                .child(checks)
                .child(buttons),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// The share sheet a page opened (`navigator.share`): what it shares (title, text, link, files) and where it can go:
/// copy, email, a web chat site, or the link's QR code. Closing it tells the page the share was cancelled.
#[derive(Clone, PartialEq)]
struct WebShareCard {
    prompt: zendia_browser_core::web_share::WebSharePrompt,
    favicon: Option<(Option<zendia_browser_core::model::FaviconImage>, Option<String>)>,
    active: bool,
    key: DiffKey,
}

impl KeyExt for WebShareCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for WebShareCard {
    fn render(&self) -> impl IntoElement {
        use crate::ui::kit::{Icon, IconSize};
        use zendia_browser_core::web_share::WebShareTargetKind;
        let core = use_core();
        let theme = use_theme();
        let tab_id = self.prompt.tab_id;
        let active = self.active;
        let showing_qr = self.prompt.showing_qr;
        let on_key = {
            let core = core.clone();
            move |e: Event<KeyboardEventData>| {
                if !active {
                    return;
                }
                match &e.key {
                    Key::Named(NamedKey::Escape) => {
                        e.stop_propagation();
                        e.prevent_default();
                        core.invoke_or_log(Command::WebShareCancel { tab_id: Some(tab_id) });
                    }
                    Key::Named(NamedKey::Enter) if showing_qr => {
                        e.stop_propagation();
                        e.prevent_default();
                        core.invoke_or_log(Command::WebShareChoose {
                            tab_id: Some(tab_id),
                            target: "done".to_string(),
                        });
                    }
                    _ => {}
                }
            }
        };

        let favicon = self.favicon.clone().map(|(image, icon)| {
            crate::ui::chrome::sidebar::favicon::TabFavicon::new(image, icon).tile(20.0, 12.0, 5.0)
        });
        let header = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .spacing(10.0)
            .maybe_child(favicon)
            .child(
                label()
                    .width(Size::flex(1.0))
                    .text(self.prompt.heading())
                    .font_size(14.0)
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .color(theme.color(ThemeRole::Text)),
            );

        // What is shared, as the targets will get it.
        let mut preview = rect().width(Size::fill()).spacing(3.0);
        if let Some(title) = self.prompt.title.clone().filter(|t| !t.trim().is_empty()) {
            preview = preview.child(
                label()
                    .width(Size::fill())
                    .text(title)
                    .font_size(13.0)
                    .max_lines(2)
                    .text_overflow(TextOverflow::Ellipsis)
                    .font_weight(FontWeight::MEDIUM)
                    .color(theme.color(ThemeRole::Text)),
            );
        }
        if let Some(text) = self.prompt.text.clone().filter(|t| !t.trim().is_empty()) {
            preview = preview.child(
                label()
                    .width(Size::fill())
                    .text(text)
                    .font_size(12.5)
                    .max_lines(3)
                    .text_overflow(TextOverflow::Ellipsis)
                    .color(theme.color(ThemeRole::TextMuted)),
            );
        }
        if let Some(url) = self.prompt.url.clone() {
            preview = preview.child(
                label()
                    .width(Size::fill())
                    .text(url)
                    .font_size(12.0)
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .color(theme.color(ThemeRole::Accent)),
            );
        }
        for file in &self.prompt.files {
            preview = preview.child(
                rect()
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::Center)
                    .spacing(6.0)
                    .child(
                        Icon::new(if file.is_image() { "image" } else { "document" })
                            .size(IconSize::Small)
                            .role(ThemeRole::TextMuted),
                    )
                    .child(
                        label()
                            .text(format!("{} · {}", file.name, human_size(file.size)))
                            .font_size(12.0)
                            .max_lines(1)
                            .color(theme.color(ThemeRole::TextMuted)),
                    ),
            );
        }

        let accent = theme.color(ThemeRole::Accent);
        let on_accent = theme.color(ThemeRole::TextOnAccent);
        let body: Element = if showing_qr {
            let url = self.prompt.url.clone().unwrap_or_default();
            let svg = zendia_browser_core::web_share::qr_svg(&url).unwrap_or_default();
            rect()
                .width(Size::fill())
                .cross_align(Alignment::Center)
                .spacing(8.0)
                .child(
                    rect()
                        .padding(Gaps::new_all(6.0))
                        .corner_radius(CornerRadius::new_all(12.0))
                        .background(Color::WHITE)
                        .a11y_role(AccessibilityRole::Image)
                        .a11y_alt("QR code of the link")
                        .child(
                            SvgViewer::new((("webshare-qr", self.prompt.seq), Bytes::from(svg.into_bytes())))
                                .width(Size::px(196.0))
                                .height(Size::px(196.0))
                                .show_loader(false),
                        ),
                )
                .child(
                    label()
                        .text("Scan with a phone to open the link")
                        .font_size(12.0)
                        .color(theme.color(ThemeRole::TextMuted)),
                )
                .into_element()
        } else {
            let mut tiles = rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::wrap_spacing(6.0))
                .spacing(6.0);
            for target in &self.prompt.targets {
                let core = core.clone();
                let id = target.kind.id();
                let glyph: Element = match &target.kind {
                    WebShareTargetKind::WebChat(site) => {
                        crate::ui::webchat::logos::chat_site_logo(&site.0, 22.0, theme.color(ThemeRole::Text))
                    }
                    _ => Icon::new(target.icon.clone())
                        .size(IconSize::Large)
                        .role(ThemeRole::Text)
                        .on_glass(true)
                        .into_element(),
                };
                tiles = tiles.child(
                    Pressable::new(12.0).child(
                        rect()
                            .width(Size::px(88.0))
                            .padding(Gaps::new(10.0, 4.0, 8.0, 4.0))
                            .corner_radius(CornerRadius::new_all(12.0))
                            .cross_align(Alignment::Center)
                            .spacing(6.0)
                            .cursor(CursorIcon::Pointer)
                            .a11y_role(AccessibilityRole::Button)
                            .a11y_alt(target.label.clone())
                            .on_press(move |e: Event<PressEventData>| {
                                e.stop_propagation();
                                core.invoke_or_log(Command::WebShareChoose {
                                    tab_id: Some(tab_id),
                                    target: id.clone(),
                                });
                            })
                            .child(
                                rect()
                                    .width(Size::px(40.0))
                                    .height(Size::px(40.0))
                                    .corner_radius(CornerRadius::new_all(20.0))
                                    // NB: A fill inside the sheet's glass, as the neutral pill's (never glass on glass).
                                    .background(theme.color(ThemeRole::SurfaceGlass))
                                    .border(
                                        Border::new()
                                            .width(1.0)
                                            .alignment(BorderAlignment::Inner)
                                            .fill(theme.glass.outline.to_color()),
                                    )
                                    .center()
                                    .child(glyph),
                            )
                            .child(
                                label()
                                    .width(Size::fill())
                                    .text_align(TextAlign::Center)
                                    .text(target.label.clone())
                                    .font_size(11.5)
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis)
                                    .color(theme.color(ThemeRole::Text)),
                            ),
                    ),
                );
            }
            tiles.into_element()
        };

        let cancel_core = core.clone();
        let done_core = core.clone();
        let buttons = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .main_align(Alignment::End)
            .spacing(8.0)
            .child(DialogButton {
                label: "Cancel".to_string(),
                primary: false,
                accent,
                on_accent,
                on_press: EventHandler::new(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    cancel_core.invoke_or_log(Command::WebShareCancel { tab_id: Some(tab_id) });
                }),
                key: DiffKey::from(&"cancel"),
            })
            .maybe_child(showing_qr.then(|| DialogButton {
                label: "Done".to_string(),
                primary: true,
                accent,
                on_accent,
                on_press: EventHandler::new(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    done_core.invoke_or_log(Command::WebShareChoose {
                        tab_id: Some(tab_id),
                        target: "done".to_string(),
                    });
                }),
                key: DiffKey::from(&"done"),
            }));

        sheet_glass().child(
            rect()
                .width(Size::px(CARD_WIDTH))
                .max_width(Size::percent(100.0))
                .padding(Gaps::new(16.0, 18.0, 14.0, 18.0))
                .spacing(12.0)
                .a11y_role(AccessibilityRole::Dialog)
                .a11y_alt("Share")
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .on_global_key_down(on_key)
                .child(header)
                .child(preview)
                .child(body)
                .child(buttons),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// "1.2 MB"
fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// A dialog's button: the accent-filled one answers yes.
#[derive(Clone, PartialEq)]
struct DialogButton {
    label: String,
    primary: bool,
    accent: Color,
    on_accent: Color,
    on_press: EventHandler<Event<PressEventData>>,
    key: DiffKey,
}

impl KeyExt for DialogButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for DialogButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(true);
        let fb_liquid = use_liquid_press(true);
        let (bg, fg) = if self.primary {
            let hover = mix_color(self.accent, theme.color(ThemeRole::Text), 0.14);
            let press = mix_color(self.accent, Color::BLACK, 0.12);
            (fb.background(self.accent, hover, press), self.on_accent)
        } else {
            let base = theme.rgba(ThemeRole::Text).with_alpha(0.08).to_color();
            let hover = theme.rgba(ThemeRole::Text).with_alpha(0.15).to_color();
            let press = theme.rgba(ThemeRole::Text).with_alpha(0.22).to_color();
            (fb.background(base, hover, press), theme.color(ThemeRole::Text))
        };
        let on_press = self.on_press.clone();
        fb_liquid.attach(
            rect()
                .child(fb_liquid.lift_in(Corners::Fixed(9.0), Gaps::new(7.0, 16.0, 7.0, 16.0)))
                .padding(Gaps::new(7.0, 16.0, 7.0, 16.0))
                .corner_radius(CornerRadius::new_all(9.0))
                .background(bg)
                .cursor(CursorIcon::Pointer)
                .a11y_role(AccessibilityRole::Button)
                .on_pointer_over(fb.on_pointer_over())
                .on_pointer_out(fb.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| on_press.call(e))
                .child(
                    label()
                        .text(self.label.clone())
                        .font_size(13.0)
                        .max_lines(1)
                        .font_weight(if self.primary {
                            FontWeight::SEMI_BOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .color(fg),
                ),
            Some(fb),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// The colours offered at once, as the desktop's colour chooser offers a palette.
const SWATCHES: [[u8; 3]; 16] = [
    [0xe0, 0x1b, 0x24],
    [0xff, 0x78, 0x00],
    [0xf6, 0xd3, 0x2d],
    [0x33, 0xd1, 0x7a],
    [0x26, 0xa2, 0x69],
    [0x2e, 0xc2, 0x7e],
    [0x62, 0xa0, 0xea],
    [0x1c, 0x71, 0xd8],
    [0x91, 0x41, 0xac],
    [0xc0, 0x61, 0xcb],
    [0x98, 0x6a, 0x44],
    [0x63, 0x45, 0x2c],
    [0xff, 0xff, 0xff],
    [0xc0, 0xbf, 0xbc],
    [0x5e, 0x5c, 0x64],
    [0x00, 0x00, 0x00],
];

const SV_WIDTH: f32 = 236.0;
const SV_HEIGHT: f32 = 132.0;

/// `<input type=color>`: a palette, a saturation and value field over a hue strip, and the colour as hex. The page
/// sees each change at once; Cancel puts the first colour back.
#[derive(Clone, PartialEq)]
struct ColorPickerCard {
    dialog: PageDialog,
    active: bool,
    key: DiffKey,
}

impl KeyExt for ColorPickerCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ColorPickerCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let PageDialogKind::Color { rgba, initial } = self.dialog.kind else {
            return rect().into_element();
        };
        let tab_id = self.dialog.tab_id;
        // The hue is kept apart, so dragging to grey or black doesn't lose it.
        let mut hsv = use_state(|| rgb_to_hsv(rgba));
        let mut hex = use_state(|| color_hex(rgba));
        let mut last_rgba = use_state(|| rgba);
        if *last_rgba.peek() != rgba {
            last_rgba.set(rgba);
            let (h, s, v) = rgb_to_hsv(rgba);
            let keep_hue = hsv.peek().0;
            hsv.set((
                if s <= f32::EPSILON || v <= f32::EPSILON {
                    keep_hue
                } else {
                    h
                },
                s,
                v,
            ));
            hex.set(color_hex(rgba));
        }
        let mut sv_area = use_state(|| None::<Area>);
        let mut hue_area = use_state(|| None::<Area>);
        let mut dragging = use_state(|| None::<bool>);

        let set_color = {
            let core = core.clone();
            move |rgba: [u8; 4]| {
                core.invoke_or_log(Command::PageDialogColor {
                    tab_id: Some(tab_id),
                    color: color_hex(rgba),
                });
            }
        };
        let finish = {
            let core = core.clone();
            move |accepted: bool| {
                core.invoke_or_log(Command::PageDialogAnswer {
                    tab_id: Some(tab_id),
                    accepted,
                    text: None,
                    // NB: Cancel gives the field back the colour it had.
                    color: Some(color_hex(if accepted { *last_rgba.peek() } else { initial })),
                    checked: false,
                });
            }
        };

        let pick_sv = {
            let set_color = set_color.clone();
            move |(px, py): (f64, f64)| {
                let mut hsv = hsv;
                let Some(area) = *sv_area.peek() else { return };
                let s = ((px as f32 - area.min_x()) / area.width()).clamp(0.0, 1.0);
                let v = 1.0 - ((py as f32 - area.min_y()) / area.height()).clamp(0.0, 1.0);
                let h = hsv.peek().0;
                hsv.set((h, s, v));
                set_color(hsv_to_rgb(h, s, v));
            }
        };
        let pick_hue = {
            let set_color = set_color.clone();
            move |(px, _py): (f64, f64)| {
                let mut hsv = hsv;
                let Some(area) = *hue_area.peek() else { return };
                let h = ((px as f32 - area.min_x()) / area.width()).clamp(0.0, 1.0) * 359.9;
                let (_, s, v) = *hsv.peek();
                hsv.set((h, s, v));
                set_color(hsv_to_rgb(h, s, v));
            }
        };

        let (h, s, v) = *hsv.read();
        let hue_color = {
            let [r, g, b, _] = hsv_to_rgb(h, 1.0, 1.0);
            Color::from_rgb(r, g, b)
        };
        let marker = |x: f32, y: f32, color: Color| {
            rect()
                .position(Position::new_absolute().left(x - 7.0).top(y - 7.0))
                .width(Size::px(14.0))
                .height(Size::px(14.0))
                .corner_radius(CornerRadius::new_all(7.0))
                .background(color)
                .border(
                    Border::new()
                        .width(2.0)
                        .alignment(BorderAlignment::Inner)
                        .fill(Color::WHITE),
                )
                .shadow(Shadow::new().blur(4.0).color(Color::from_argb(110, 0, 0, 0)))
                .interactive(Interactive::No)
        };
        let current = {
            let [r, g, b, _] = rgba;
            Color::from_rgb(r, g, b)
        };

        let sv_field = {
            let pick_down = pick_sv.clone();
            rect()
                .width(Size::px(SV_WIDTH))
                .height(Size::px(SV_HEIGHT))
                .corner_radius(CornerRadius::new_all(8.0))
                .overflow(Overflow::Clip)
                .background(
                    // NB: Freya's gradient angles turn the other way from CSS's: 270 runs left to right.
                    LinearGradient::new()
                        .angle(270.0)
                        .stop((Color::WHITE, 0.0))
                        .stop((hue_color, 100.0)),
                )
                .cursor(CursorIcon::Crosshair)
                .on_sized(move |e: Event<SizedEventData>| sv_area.set(Some(e.area)))
                .on_mouse_down(move |e: Event<MouseEventData>| {
                    e.stop_propagation();
                    dragging.set(Some(true));
                    pick_down((e.global_location.x, e.global_location.y));
                })
                .child(
                    rect()
                        .width(Size::fill())
                        .height(Size::fill())
                        .background(
                            LinearGradient::new()
                                .angle(0.0)
                                .stop((Color::TRANSPARENT, 0.0))
                                .stop((Color::BLACK, 100.0)),
                        )
                        .interactive(Interactive::No),
                )
                .child(marker(s * SV_WIDTH, (1.0 - v) * SV_HEIGHT, current))
        };

        let hue_strip = {
            let pick_down = pick_hue.clone();
            let mut gradient = LinearGradient::new().angle(270.0);
            for (i, hue) in [0.0, 60.0, 120.0, 180.0, 240.0, 300.0, 359.9].into_iter().enumerate() {
                let [r, g, b, _] = hsv_to_rgb(hue, 1.0, 1.0);
                gradient = gradient.stop((Color::from_rgb(r, g, b), i as f32 * 100.0 / 6.0));
            }
            rect()
                .width(Size::px(SV_WIDTH))
                .height(Size::px(14.0))
                .corner_radius(CornerRadius::new_all(7.0))
                .background(gradient)
                .cursor(CursorIcon::Pointer)
                .on_sized(move |e: Event<SizedEventData>| hue_area.set(Some(e.area)))
                .on_mouse_down(move |e: Event<MouseEventData>| {
                    e.stop_propagation();
                    dragging.set(Some(false));
                    pick_down((e.global_location.x, e.global_location.y));
                })
                .child(marker(h / 360.0 * SV_WIDTH, 7.0, hue_color))
        };

        let swatches = {
            let mut grid = rect()
                .width(Size::px(SV_WIDTH))
                .direction(Direction::Horizontal)
                .content(Content::wrap_spacing(6.0))
                .spacing(6.0);
            for swatch in SWATCHES {
                let set_color = set_color.clone();
                let selected = rgba[..3] == swatch;
                grid = grid.child(
                    Pressable::new(12.0).child(
                        rect()
                            .width(Size::px(24.0))
                            .height(Size::px(24.0))
                            .corner_radius(CornerRadius::new_all(12.0))
                            .background(Color::from_rgb(swatch[0], swatch[1], swatch[2]))
                            .border(
                                Border::new()
                                    .width(if selected { 2.5 } else { 1.0 })
                                    .alignment(BorderAlignment::Outer)
                                    .fill(if selected {
                                        theme.color(ThemeRole::Accent)
                                    } else {
                                        theme.rgba(ThemeRole::Text).with_alpha(0.18).to_color()
                                    }),
                            )
                            .cursor(CursorIcon::Pointer)
                            .a11y_role(AccessibilityRole::Button)
                            .on_press(move |e: Event<PressEventData>| {
                                e.stop_propagation();
                                set_color([swatch[0], swatch[1], swatch[2], 255]);
                            }),
                    ),
                );
            }
            grid
        };

        let hex_row = {
            let set_color = set_color.clone();
            let finish_submit = finish.clone();
            rect()
                .width(Size::px(SV_WIDTH))
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::Center)
                .spacing(8.0)
                .child(
                    rect()
                        .width(Size::px(28.0))
                        .height(Size::px(28.0))
                        .corner_radius(CornerRadius::new_all(8.0))
                        .background(current)
                        .border(
                            Border::new()
                                .width(1.0)
                                .alignment(BorderAlignment::Inner)
                                .fill(theme.rgba(ThemeRole::Text).with_alpha(0.18).to_color()),
                        ),
                )
                .child(
                    glass_field(TextField::new(hex), &theme)
                        .width(Size::flex(1.0))
                        .corner_radius(CornerRadius::new_all(8.0))
                        .padding(Gaps::new(5.0, 8.0, 5.0, 8.0))
                        .max_chars(7)
                        .on_change(move |value: String| {
                            if let Some(rgba) = parse_color_hex(&value)
                                && value.trim_start_matches('#').len() == 6
                            {
                                set_color(rgba);
                            }
                        })
                        .on_submit(move |_| finish_submit(true)),
                )
        };

        let buttons = {
            let cancel = finish.clone();
            let done = finish.clone();
            rect()
                .width(Size::px(SV_WIDTH))
                .direction(Direction::Horizontal)
                .main_align(Alignment::End)
                .spacing(8.0)
                .child(DialogButton {
                    label: "Cancel".to_string(),
                    primary: false,
                    accent: theme.color(ThemeRole::Accent),
                    on_accent: theme.color(ThemeRole::TextOnAccent),
                    on_press: EventHandler::new(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        cancel(false);
                    }),
                    key: DiffKey::from(&"cancel"),
                })
                .child(DialogButton {
                    label: "Done".to_string(),
                    primary: true,
                    accent: theme.color(ThemeRole::Accent),
                    on_accent: theme.color(ThemeRole::TextOnAccent),
                    on_press: EventHandler::new(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        done(true);
                    }),
                    key: DiffKey::from(&"done"),
                })
        };

        let active = self.active;
        let key_finish = finish.clone();
        sheet_glass()
            .child(
                rect()
                    .padding(Gaps::new_all(14.0))
                    .spacing(12.0)
                    .a11y_role(AccessibilityRole::Dialog)
                    .on_global_pointer_move(move |e: Event<PointerEventData>| {
                        let point = (e.global_location().x, e.global_location().y);
                        let drag = *dragging.peek();
                        match drag {
                            Some(true) => pick_sv(point),
                            Some(false) => pick_hue(point),
                            None => {}
                        }
                    })
                    .on_global_pointer_up(move |_| {
                        if dragging.peek().is_some() {
                            dragging.set(None);
                        }
                    })
                    .on_global_key_down(move |e: Event<KeyboardEventData>| {
                        if !active {
                            return;
                        }
                        match e.key {
                            Key::Named(NamedKey::Escape) => {
                                e.stop_propagation();
                                key_finish(false);
                            }
                            Key::Named(NamedKey::Enter) => {
                                e.stop_propagation();
                                key_finish(true);
                            }
                            _ => {}
                        }
                    })
                    .child(swatches)
                    .child(sv_field)
                    .child(hue_strip)
                    .child(hex_row)
                    .child(buttons),
            )
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// `<input type=date|month|week|time|datetime-local>`: a month of days (or a year of months), with the time below
/// for the kinds that have one. Picking a day, month or week answers at once; a time waits for Done.
#[derive(Clone, PartialEq)]
struct DatePickerCard {
    dialog: PageDialog,
    active: bool,
    key: DiffKey,
}

impl KeyExt for DatePickerCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

fn today() -> CivilDate {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64 / 86_400)
        .unwrap_or(0);
    // NB: The day is the local one, which the time zone offset of the desktop decides.
    let offset = local_utc_offset_seconds() / 86_400;
    CivilDate::from_days_since_epoch(days + offset)
}

fn local_utc_offset_seconds() -> i64 {
    #[cfg(unix)]
    // SAFETY: `localtime_r` writes only into `tm`.
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() {
            return 0;
        }
        tm.tm_gmtoff
    }
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
        const TIME_ZONE_ID_DAYLIGHT: u32 = 2;
        let mut tzi: TIME_ZONE_INFORMATION = std::mem::zeroed();
        let state = GetTimeZoneInformation(&mut tzi);
        let bias_minutes = if state == TIME_ZONE_ID_DAYLIGHT {
            i64::from(tzi.Bias) + i64::from(tzi.DaylightBias)
        } else {
            i64::from(tzi.Bias) + i64::from(tzi.StandardBias)
        };
        -bias_minutes * 60
    }
    #[cfg(not(any(unix, windows)))]
    {
        0
    }
}

impl Component for DatePickerCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let PageDialogKind::Date { input, value, min, max } = &self.dialog.kind else {
            return rect().into_element();
        };
        let input = *input;
        let limits = DateLimits::parse(input, min, max);
        let initial = date_picker::parse_value(input, value);
        let today = today();
        let mut selected = use_state(|| initial.date);
        // The month shown: the value's, or this month.
        let shown = use_state(|| {
            let anchor = initial.date.unwrap_or(today);
            CivilDate { day: 1, ..anchor }
        });
        let start_time = initial.time.unwrap_or(TimeOfDay {
            hour: 0,
            minute: 0,
            second: 0,
            millisecond: 0,
            precision: TimePrecision::Minutes,
        });
        let hours = use_state(|| format!("{:02}", start_time.hour));
        let minutes = use_state(|| format!("{:02}", start_time.minute));
        let seconds = use_state(|| format!("{:02}", start_time.second));
        let tab_id = self.dialog.tab_id;

        let finish = {
            let core = core.clone();
            move |accepted: bool, date: Option<CivilDate>| {
                let time = input.picks_time().then(|| {
                    let field = |state: &State<String>, max: u32| {
                        state
                            .peek()
                            .trim()
                            .parse::<u32>()
                            .ok()
                            .filter(|v| *v <= max)
                            .unwrap_or(0)
                    };
                    TimeOfDay {
                        hour: field(&hours, 23),
                        minute: field(&minutes, 59),
                        second: field(&seconds, 59),
                        millisecond: start_time.millisecond,
                        precision: start_time.precision,
                    }
                });
                let value = date_picker::format_value(input, PickerValue { date, time });
                core.invoke_or_log(Command::PageDialogAnswer {
                    tab_id: Some(tab_id),
                    accepted: accepted && value.is_some(),
                    text: value,
                    color: None,
                    checked: false,
                });
            }
        };

        let month_step = move |months: i32| {
            let mut shown = shown;
            let next = shown.peek().add_months(months);
            shown.set(next);
        };

        let header_title = if input == DateInputKind::Month {
            format!("{}", shown.read().year)
        } else {
            let shown = *shown.read();
            format!("{} {}", MONTH_NAMES[shown.month as usize - 1], shown.year)
        };
        let step = if input == DateInputKind::Month { 12 } else { 1 };
        let header = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .child(
                label()
                    .width(Size::flex(1.0))
                    .text(header_title)
                    .font_size(14.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .color(theme.color(ThemeRole::Text)),
            )
            .child(
                IconButton::new(
                    "chevron-left",
                    if step == 12 { "Previous year" } else { "Previous month" },
                )
                .size(26.0)
                .icon_size(IconSize::Regular)
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    month_step(-step);
                }),
            )
            .child(
                IconButton::new("chevron-right", if step == 12 { "Next year" } else { "Next month" })
                    .size(26.0)
                    .icon_size(IconSize::Regular)
                    .on_press(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        month_step(step);
                    }),
            );

        let accent = theme.color(ThemeRole::Accent);
        let on_accent = theme.color(ThemeRole::TextOnAccent);
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let picks_at_once = !input.picks_time();
        let selected_now = *selected.read();

        let grid: Element = if input == DateInputKind::Month {
            let year = shown.read().year;
            let mut grid = rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::wrap());
            for month in 1..=12u32 {
                let date = CivilDate { year, month, day: 1 };
                let last = CivilDate {
                    day: date_picker::days_in_month(year, month),
                    ..date
                };
                let allowed = limits.allows(last) || limits.allows(date);
                let is_selected = selected_now.is_some_and(|s| s.year == year && s.month == month);
                let finish = finish.clone();
                grid = grid.child(DayButton {
                    caption: MONTH_NAMES[month as usize - 1][..3].to_string(),
                    width: 84.0,
                    selected: is_selected,
                    today: today.year == year && today.month == month,
                    enabled: allowed,
                    dim: false,
                    accent,
                    on_accent,
                    text,
                    muted,
                    on_pick: EventHandler::new(move |_| {
                        selected.set(Some(date));
                        finish(true, Some(date));
                    }),
                    key: DiffKey::from(&month),
                });
            }
            grid.into_element()
        } else {
            let shown_month = *shown.read();
            let monday_first = input.first_weekday_is_monday();
            let week_mode = input == DateInputKind::Week;
            let cell_width = if week_mode { 36.0 } else { 38.0 };
            debug_assert!(cell_width * if week_mode { 8.0 } else { 7.0 } + 24.0 <= picker_size(&self.dialog.kind).0);
            let mut weekdays = rect().width(Size::fill()).direction(Direction::Horizontal);
            if week_mode {
                weekdays = weekdays.child(
                    label()
                        .width(Size::px(cell_width))
                        .text("Wk")
                        .font_size(11.0)
                        .text_align(TextAlign::Center)
                        .color(muted),
                );
            }
            for i in 0..7 {
                let index = if monday_first { (i + 1) % 7 } else { i };
                weekdays = weekdays.child(
                    label()
                        .width(Size::px(cell_width))
                        .text(WEEKDAY_SHORT_FROM_SUNDAY[index])
                        .font_size(11.0)
                        .text_align(TextAlign::Center)
                        .color(muted),
                );
            }
            let cells = date_picker::month_grid(shown_month.year, shown_month.month, monday_first);
            let mut rows = rect().width(Size::fill()).spacing(2.0).child(weekdays);
            for week in cells.chunks(7) {
                let mut row = rect().width(Size::fill()).direction(Direction::Horizontal);
                let week_selected = week_mode && selected_now.is_some_and(|s| s.iso_week() == week[0].date.iso_week());
                if week_mode {
                    row = row.child(
                        rect()
                            .width(Size::px(cell_width))
                            .height(Size::px(32.0))
                            .center()
                            .child(
                                label()
                                    .text(format!("{}", week[0].date.iso_week().1))
                                    .font_size(11.0)
                                    .color(muted),
                            ),
                    );
                }
                for day in week {
                    let date = day.date;
                    let finish = finish.clone();
                    let is_selected = if week_mode {
                        week_selected
                    } else {
                        selected_now == Some(date)
                    };
                    row = row.child(DayButton {
                        caption: format!("{}", date.day),
                        width: cell_width,
                        selected: is_selected,
                        today: date == today,
                        enabled: limits.allows(date),
                        dim: !day.in_month,
                        accent,
                        on_accent,
                        text,
                        muted,
                        on_pick: EventHandler::new(move |_| {
                            selected.set(Some(date));
                            if picks_at_once {
                                finish(true, Some(date));
                            }
                        }),
                        key: DiffKey::from(&(date.days_since_epoch() as u64)),
                    });
                }
                rows = rows.child(row);
            }
            rows.into_element()
        };

        let time_row = input.picks_time().then(|| {
            let field = |state: State<String>| {
                glass_field(TextField::new(state), &theme)
                    .width(Size::px(46.0))
                    .max_chars(2)
                    .text_align(TextAlign::Center)
                    .corner_radius(CornerRadius::new_all(8.0))
                    .padding(Gaps::new(5.0, 6.0, 5.0, 6.0))
            };
            let colon = || label().text(":").font_size(14.0).color(text);
            let mut row = rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::Center)
                .spacing(4.0)
                .child(label().width(Size::flex(1.0)).text("Time").font_size(13.0).color(muted))
                .child(field(hours).auto_focus(input == DateInputKind::Time && self.active))
                .child(colon())
                .child(field(minutes));
            if start_time.precision > TimePrecision::Minutes {
                row = row.child(colon()).child(field(seconds));
            }
            row
        });

        let buttons = input.picks_time().then(|| {
            let cancel = finish.clone();
            let done = finish.clone();
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .main_align(Alignment::End)
                .spacing(8.0)
                .child(DialogButton {
                    label: "Cancel".to_string(),
                    primary: false,
                    accent,
                    on_accent,
                    on_press: EventHandler::new(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        cancel(false, None);
                    }),
                    key: DiffKey::from(&"cancel"),
                })
                .child(DialogButton {
                    label: "Done".to_string(),
                    primary: true,
                    accent,
                    on_accent,
                    on_press: EventHandler::new(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        // NB: A time alone needs no day; a date and time takes the day picked, or the one shown.
                        let date = if input.picks_date() {
                            Some(selected.peek().unwrap_or(today))
                        } else {
                            None
                        };
                        done(true, date);
                    }),
                    key: DiffKey::from(&"done"),
                })
        });

        let active = self.active;
        let key_finish = finish.clone();
        let width = picker_size(&self.dialog.kind).0;
        sheet_glass()
            .child(
                rect()
                    .width(Size::px(width))
                    .padding(Gaps::new_all(12.0))
                    .spacing(10.0)
                    .a11y_role(AccessibilityRole::Dialog)
                    .on_global_key_down(move |e: Event<KeyboardEventData>| {
                        if !active {
                            return;
                        }
                        let current = *selected.peek();
                        let move_by = |days: i64| {
                            let (mut selected, mut shown) = (selected, shown);
                            let base = current.unwrap_or(today);
                            let next = base.add_days(days);
                            if limits.allows(next) {
                                selected.set(Some(next));
                                shown.set(CivilDate { day: 1, ..next });
                            }
                        };
                        match &e.key {
                            Key::Named(NamedKey::Escape) => {
                                e.stop_propagation();
                                key_finish(false, None);
                            }
                            Key::Named(NamedKey::Enter) => {
                                e.stop_propagation();
                                let date = if input.picks_date() {
                                    Some(current.unwrap_or(today))
                                } else {
                                    None
                                };
                                key_finish(true, date);
                            }
                            Key::Named(NamedKey::ArrowLeft) if input.picks_date() => {
                                e.stop_propagation();
                                move_by(if input == DateInputKind::Month { -31 } else { -1 });
                            }
                            Key::Named(NamedKey::ArrowRight) if input.picks_date() => {
                                e.stop_propagation();
                                move_by(if input == DateInputKind::Month { 31 } else { 1 });
                            }
                            Key::Named(NamedKey::ArrowUp) if input.picks_date() => {
                                e.stop_propagation();
                                move_by(if input == DateInputKind::Month { -92 } else { -7 });
                            }
                            Key::Named(NamedKey::ArrowDown) if input.picks_date() => {
                                e.stop_propagation();
                                move_by(if input == DateInputKind::Month { 92 } else { 7 });
                            }
                            Key::Named(NamedKey::PageUp) if input.picks_date() => {
                                e.stop_propagation();
                                month_step(-step);
                            }
                            Key::Named(NamedKey::PageDown) if input.picks_date() => {
                                e.stop_propagation();
                                month_step(step);
                            }
                            _ => {}
                        }
                    })
                    .maybe_child(input.picks_date().then_some(header))
                    .maybe_child(input.picks_date().then_some(grid))
                    .maybe_child(time_row)
                    .maybe_child(buttons),
            )
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// One day, month or week of the date picker.
#[derive(Clone, PartialEq)]
struct DayButton {
    caption: String,
    width: f32,
    selected: bool,
    today: bool,
    enabled: bool,
    dim: bool,
    accent: Color,
    on_accent: Color,
    text: Color,
    muted: Color,
    on_pick: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for DayButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for DayButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(self.enabled);
        let fb_liquid = use_liquid_press(self.enabled);
        let bg = if self.selected {
            self.accent
        } else {
            fb.background(
                Color::TRANSPARENT,
                theme.rgba(ThemeRole::Text).with_alpha(0.10).to_color(),
                theme.rgba(ThemeRole::Text).with_alpha(0.18).to_color(),
            )
        };
        let fg = if self.selected {
            self.on_accent
        } else if !self.enabled {
            theme.rgba(ThemeRole::Text).with_alpha(0.25).to_color()
        } else if self.dim {
            self.muted
        } else {
            self.text
        };
        let on_pick = self.on_pick.clone();
        let enabled = self.enabled;
        let mut cell = rect()
            .width(Size::px(self.width))
            .height(Size::px(32.0))
            .padding(Gaps::new_all(2.0))
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::fill())
                    .corner_radius(CornerRadius::new_all(9.0))
                    .background(bg)
                    .center()
                    .child(fb_liquid.lift_in(Corners::Fixed(9.0), Gaps::new_all(0.0)))
                    .child(
                        label()
                            .text(self.caption.clone())
                            .font_size(13.0)
                            .font_weight(if self.today || self.selected {
                                FontWeight::SEMI_BOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .color(fg),
                    ),
            );
        if self.today && !self.selected {
            cell = cell.border(
                Border::new()
                    .width(1.5)
                    .alignment(BorderAlignment::Inner)
                    .fill(self.accent),
            );
            cell = cell.corner_radius(CornerRadius::new_all(10.0));
        }
        if enabled {
            cell = cell
                .cursor(CursorIcon::Pointer)
                .a11y_role(AccessibilityRole::Button)
                .on_pointer_over(fb.on_pointer_over())
                .on_pointer_out(fb.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    on_pick.call(());
                });
        }
        fb_liquid.attach(cell, Some(fb))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pickers_open_below_their_field_and_stay_inside() {
        assert_eq!(
            picker_origin(Some((20, 100, 120, 24)), (300.0, 200.0), (800.0, 600.0)),
            (20.0, 128.0)
        );
        // No room below: above the field.
        assert_eq!(
            picker_origin(Some((20, 500, 120, 24)), (300.0, 200.0), (800.0, 600.0)),
            (20.0, 296.0)
        );
        // Too far right: pulled in.
        assert_eq!(
            picker_origin(Some((700, 100, 80, 24)), (300.0, 200.0), (800.0, 600.0)).0,
            492.0
        );
        // No field known: centred under the top.
        assert_eq!(picker_origin(None, (300.0, 200.0), (800.0, 600.0)), (250.0, CARD_TOP));
    }
}
