/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The print dialog (`page.print`, Ctrl+P, a page's `window.print()`): the preview of the sheets on the left and the
//! old Zendia's (Firefox's) settings on the right — destination, copies, orientation, pages, paper size, scale,
//! margins, backgrounds, headers and footers, Simplify page — with Cancel and Print (Save for a PDF).

use crate::ui::core_view::use_core;
use crate::ui::kit::{GlassPanel, PopupPresence, Spinner, TextField, use_last_some};
use crate::ui::settings::controls::{SettingsButton, SettingsCheckboxRow, SettingsChoiceRow, SettingsDropdownRow};
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ResolvedScheme, ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::print::{
    Destination, Margins, Orientation, PAGES_PER_SHEET, PageSet, PaperSize, PrintDialog, PrintStatus,
};

const PREVIEW_SHEET_WIDTH: f32 = 300.0;
const SETTINGS_WIDTH: f32 = 360.0;
/// The settings' dropdowns, beside their titles in the column.
const TRIGGER_WIDTH: f32 = 176.0;
const SCALES: [u32; 9] = [50, 70, 80, 90, 100, 110, 125, 150, 200];

#[derive(Clone, PartialEq)]
pub struct PrintDialogLayer;

impl Component for PrintDialogLayer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let (dialog, simplifiable) = {
            use crate::ui::core_view::SliceMask;
            let overlay_model = core.read_slices(SliceMask::OVERLAYS);
            let dialog = overlay_model.print_dialog.clone();
            if dialog.is_none() {
                (None, false)
            } else {
                drop(overlay_model);
                let model = core.read_slices(SliceMask::OVERLAYS | SliceMask::PAGE);
                let simplifiable = dialog
                    .as_ref()
                    .and_then(|d| model.tab_reader.get(&d.tab_id))
                    .is_some_and(|(available, active)| *available || *active);
                (dialog, simplifiable)
            }
        };
        let is_open = dialog.is_some();
        let shown = use_last_some(&dialog);
        let Some(dialog) = shown else {
            return rect().into_element();
        };
        let root_size = *Platform::get().current_window().root_size.read();
        let width = (root_size.width - 48.0).clamp(560.0, 1040.0);
        let height = (root_size.height - 48.0).clamp(560.0, 760.0);
        let escape = core.clone();
        PopupPresence::centered(is_open)
            .open_seq(dialog.tab_id.0)
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            .backdrop_color(Color::from_argb(90, 0, 0, 0))
            .on_backdrop_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .on_escape(move |_| {
                escape.invoke_or_log(Command::PrintCancel);
            })
            .child(
                rect().a11y_role(AccessibilityRole::Dialog).a11y_alt("Print").child(
                    GlassPanel::new()
                        .width(Size::px(width))
                        .height(Size::px(height))
                        .padding(Gaps::new_all(0.0))
                        .child(
                            rect()
                                .width(Size::fill())
                                .height(Size::fill())
                                .direction(Direction::Horizontal)
                                .content(Content::Flex)
                                .child(PrintPreview { dialog: dialog.clone() })
                                .child(PrintSettingsPanel {
                                    dialog: dialog.clone(),
                                    simplifiable,
                                }),
                        ),
                ),
            )
            .into_element()
    }
}

/// The sheets that will be printed, as they will look.
#[derive(Clone, PartialEq)]
struct PrintPreview {
    dialog: PrintDialog,
}

impl Component for PrintPreview {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let well = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(235, 24, 24, 28),
            ResolvedScheme::Light => Color::from_argb(235, 222, 224, 229),
        };
        let muted = theme.color(ThemeRole::TextMuted);
        let body: Element = match &self.dialog.status {
            PrintStatus::Rendering => rect()
                .width(Size::fill())
                .height(Size::fill())
                .center()
                .spacing(10.0)
                .child(Spinner::new(22.0, theme.color(ThemeRole::Accent)))
                .child(label().text("Preparing preview\u{2026}").font_size(13.0).color(muted))
                .into_element(),
            PrintStatus::Failed(error) => rect()
                .width(Size::fill())
                .height(Size::fill())
                .center()
                .padding(Gaps::new_all(24.0))
                .child(
                    label()
                        .text(error.clone())
                        .text_align(TextAlign::Center)
                        .font_size(13.0)
                        .color(theme.color(ThemeRole::Danger)),
                )
                .into_element(),
            PrintStatus::Ready { .. } | PrintStatus::Printing => {
                let job = crate::print::job(self.dialog.job);
                let count = job.as_ref().map_or(0, |job| job.previews.len());
                let chosen = self.dialog.chosen_pages().unwrap_or_else(|| (0..count).collect());
                let mut sheets = rect()
                    .width(Size::fill())
                    .cross_align(Alignment::Center)
                    .padding(Gaps::new(24.0, 16.0, 24.0, 16.0))
                    .spacing(18.0);
                if let Some(job) = &job {
                    for index in chosen {
                        let Some((png, w, h)) = job.previews.get(index).cloned() else {
                            continue;
                        };
                        let shown_h = PREVIEW_SHEET_WIDTH * h as f32 / (w.max(1) as f32);
                        sheets = sheets.child(
                            rect()
                                .cross_align(Alignment::Center)
                                .spacing(6.0)
                                .child(
                                    rect()
                                        .width(Size::px(PREVIEW_SHEET_WIDTH))
                                        .height(Size::px(shown_h))
                                        .background(Color::WHITE)
                                        .shadow(Shadow::new().y(2.0).blur(10.0).color(Color::from_argb(60, 0, 0, 0)))
                                        .a11y_role(AccessibilityRole::Image)
                                        .a11y_alt(format!("Page {}", index + 1))
                                        .child(
                                            ImageViewer::new(png)
                                                .width(Size::px(PREVIEW_SHEET_WIDTH))
                                                .height(Size::px(shown_h)),
                                        ),
                                )
                                .child(
                                    label()
                                        .text(format!("{} of {count}", index + 1))
                                        .font_size(11.5)
                                        .color(muted),
                                ),
                        );
                    }
                }
                ScrollView::new()
                    .width(Size::fill())
                    .height(Size::fill())
                    .child(sheets)
                    .into_element()
            }
        };
        rect()
            .width(Size::flex(1.0))
            .height(Size::fill())
            .background(well)
            .corner_radius(CornerRadius::new(16.0, 0.0, 0.0, 16.0))
            .overflow(Overflow::Clip)
            .child(body)
    }
}

/// The settings, the summary and the buttons, as Firefox's dialog has them: the main settings, then "More settings".
#[derive(Clone, PartialEq)]
struct PrintSettingsPanel {
    dialog: PrintDialog,
    simplifiable: bool,
}

impl Component for PrintSettingsPanel {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let dialog = &self.dialog;
        let settings = &dialog.settings;
        let mut more = use_state(|| false);
        let pages_text = use_state(|| settings.pages.clone());
        let copies_text = use_state(|| settings.copies.to_string());
        let margin_texts = [
            use_state(|| format!("{:.1}", f64::from(settings.custom_margins[0]) / 10.0)),
            use_state(|| format!("{:.1}", f64::from(settings.custom_margins[1]) / 10.0)),
            use_state(|| format!("{:.1}", f64::from(settings.custom_margins[2]) / 10.0)),
            use_state(|| format!("{:.1}", f64::from(settings.custom_margins[3]) / 10.0)),
        ];

        let setter = {
            let core = core.clone();
            move |key: &'static str| {
                let core = core.clone();
                move |value: String| {
                    core.invoke_or_log(Command::PrintSet {
                        key: key.to_string(),
                        value,
                    });
                }
            }
        };
        let flag = {
            let core = core.clone();
            move |key: &'static str| {
                let core = core.clone();
                move |on: bool| {
                    core.invoke_or_log(Command::PrintSet {
                        key: key.to_string(),
                        value: on.to_string(),
                    });
                }
            }
        };
        let well = theme.rgba(ThemeRole::Text).with_alpha(0.07).to_color();
        let field = |state: State<String>| {
            TextField::new(state)
                .background(well)
                .focus_background(well)
                .border(theme.rgba(ThemeRole::Text).with_alpha(0.16).to_color(), 1.0)
                .focus_border(theme.color(ThemeRole::Accent), 1.5)
                .corner_radius(CornerRadius::new_all(6.0))
                .padding(Gaps::new(6.0, 10.0, 6.0, 10.0))
        };
        // NB: Return in a field prints, as it does elsewhere in the dialog.
        let submit = {
            let core = core.clone();
            move |_: String| {
                core.invoke_or_log(Command::PrintRun);
            }
        };
        let label_text = |text: &str| {
            label()
                .text(text.to_string())
                .font_size(13.0)
                .font_weight(FontWeight::MEDIUM)
                .color(theme.color(ThemeRole::Text))
        };
        let dropdown = |title: &str, selected: String, options: Vec<(String, String)>, key: &'static str| {
            SettingsDropdownRow::new(title, selected, options, setter(key)).trigger_width(TRIGGER_WIDTH)
        };

        let mut destinations = vec![("pdf".to_string(), "Save to PDF".to_string())];
        destinations.extend(dialog.printers.iter().map(|p| (p.clone(), p.clone())));
        let destination = match &settings.destination {
            Destination::SaveAsPdf => "pdf".to_string(),
            Destination::Printer(name) => name.clone(),
        };
        let to_printer = matches!(settings.destination, Destination::Printer(_));

        let summary = match (&dialog.status, dialog.chosen_sheets()) {
            (PrintStatus::Ready { .. } | PrintStatus::Printing, Some(n)) => {
                let sheets = n * if to_printer { settings.copies as usize } else { 1 };
                format!("{sheets} sheet{} of paper", if sheets == 1 { "" } else { "s" })
            }
            (PrintStatus::Rendering, _) => "Preparing\u{2026}".to_string(),
            _ => String::new(),
        };

        let copies = to_printer.then(|| {
            let core = core.clone();
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::Center)
                .padding(Gaps::new(6.0, 4.0, 6.0, 4.0))
                .child(label_text("Copies").width(Size::flex(1.0)))
                .child(
                    field(copies_text)
                        .width(Size::px(72.0))
                        .on_submit(submit.clone())
                        .on_change(move |value: String| {
                            if value.parse::<u32>().is_ok() {
                                core.invoke_or_log(Command::PrintSet {
                                    key: "copies".to_string(),
                                    value,
                                });
                            }
                        }),
                )
        });

        let custom_pages = (settings.page_set == PageSet::Custom).then(|| {
            let core = core.clone();
            rect()
                .width(Size::fill())
                .padding(Gaps::new(0.0, 4.0, 4.0, 4.0))
                .spacing(4.0)
                .child(
                    field(pages_text)
                        .width(Size::fill())
                        .placeholder("e.g. 1-3, 5")
                        .auto_focus(true)
                        .on_submit(submit.clone())
                        .on_change(move |value: String| {
                            core.invoke_or_log(Command::PrintSet {
                                key: "pages".to_string(),
                                value,
                            });
                        }),
                )
        });
        let pages_error = dialog.pages_error.clone().map(|error| {
            label()
                .text(error)
                .font_size(12.0)
                .color(theme.color(ThemeRole::Danger))
        });

        let custom_margins = (settings.margins == Margins::Custom).then(|| {
            let mut row = rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .spacing(6.0)
                .padding(Gaps::new(0.0, 4.0, 4.0, 4.0));
            for (index, (name, key)) in [
                ("Top", "margin_top"),
                ("Right", "margin_right"),
                ("Bottom", "margin_bottom"),
                ("Left", "margin_left"),
            ]
            .into_iter()
            .enumerate()
            {
                let core = core.clone();
                row = row.child(
                    rect()
                        .width(Size::flex(1.0))
                        .spacing(3.0)
                        .child(
                            label()
                                .text(format!("{name} (mm)"))
                                .font_size(11.0)
                                .color(theme.color(ThemeRole::TextMuted)),
                        )
                        .child(
                            field(margin_texts[index])
                                .width(Size::fill())
                                .on_change(move |value: String| {
                                    if value.trim().parse::<f64>().is_ok_and(|mm| (0.0..=80.0).contains(&mm)) {
                                        core.invoke_or_log(Command::PrintSet {
                                            key: key.to_string(),
                                            value,
                                        });
                                    }
                                }),
                        ),
                );
            }
            row
        });

        let main = rect()
            .width(Size::fill())
            .spacing(2.0)
            .child(dropdown("Destination", destination, destinations, "destination"))
            .maybe_child(copies)
            .child(SettingsChoiceRow::new(
                "Orientation",
                match settings.orientation {
                    Orientation::Portrait => "portrait",
                    Orientation::Landscape => "landscape",
                },
                vec![
                    ("portrait".to_string(), "Portrait".to_string()),
                    ("landscape".to_string(), "Landscape".to_string()),
                ],
                setter("orientation"),
            ))
            .child(dropdown(
                "Pages",
                settings.page_set.key().to_string(),
                PageSet::ALL
                    .iter()
                    .map(|set| (set.key().to_string(), set.label().to_string()))
                    .collect(),
                "page_set",
            ))
            .maybe_child(custom_pages)
            .maybe_child(pages_error)
            .child(dropdown(
                "Color mode",
                if settings.color { "true" } else { "false" }.to_string(),
                vec![
                    ("true".to_string(), "Color".to_string()),
                    ("false".to_string(), "Black and white".to_string()),
                ],
                "color",
            ));

        let more_toggle = {
            let is_more = *more.read();
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .cross_align(Alignment::Center)
                .spacing(6.0)
                .padding(Gaps::new(8.0, 4.0, 6.0, 4.0))
                .cursor(CursorIcon::Pointer)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(if is_more { "Fewer settings" } else { "More settings" })
                .on_press(move |_| {
                    let next = !*more.peek();
                    more.set(next);
                })
                .child(label_text("More settings"))
                .child(
                    crate::ui::kit::Icon::new(if is_more { "chevron-up" } else { "chevron-down" })
                        .size(crate::ui::kit::IconSize::Small)
                        .role(ThemeRole::TextMuted),
                )
        };

        let more_settings = more.read().then(|| {
            rect()
                .width(Size::fill())
                .spacing(2.0)
                .child(dropdown(
                    "Paper size",
                    settings.paper.cups_media().to_string(),
                    PaperSize::ALL
                        .iter()
                        .map(|p| (p.cups_media().to_string(), p.label().to_string()))
                        .collect(),
                    "paper",
                ))
                .child(dropdown(
                    "Scale",
                    settings.scale.to_string(),
                    SCALES.iter().map(|s| (s.to_string(), format!("{s}%"))).collect(),
                    "scale",
                ))
                .child(dropdown(
                    "Pages per sheet",
                    settings.pages_per_sheet.to_string(),
                    PAGES_PER_SHEET.iter().map(|n| (n.to_string(), n.to_string())).collect(),
                    "pages_per_sheet",
                ))
                .child(dropdown(
                    "Margins",
                    settings.margins.key().to_string(),
                    [Margins::Default, Margins::Minimum, Margins::None, Margins::Custom]
                        .iter()
                        .map(|m| (m.key().to_string(), m.label().to_string()))
                        .collect(),
                    "margins",
                ))
                .maybe_child(custom_margins)
                .maybe_child(to_printer.then(|| {
                    dropdown(
                        "Two-sided",
                        settings.two_sided.key().to_string(),
                        vec![
                            ("off".to_string(), "Off".to_string()),
                            ("long".to_string(), "Flip on long edge".to_string()),
                            ("short".to_string(), "Flip on short edge".to_string()),
                        ],
                        "two_sided",
                    )
                }))
                .child(SettingsCheckboxRow::new(
                    "Print headers and footers",
                    settings.headers_footers,
                    flag("headers_footers"),
                ))
                .child(SettingsCheckboxRow::new(
                    "Print backgrounds",
                    settings.backgrounds,
                    flag("backgrounds"),
                ))
                .maybe_child(
                    (self.simplifiable || settings.simplify)
                        .then(|| SettingsCheckboxRow::new("Simplify page", settings.simplify, flag("simplify"))),
                )
                .maybe_child((dialog.has_selection || settings.selection_only).then(|| {
                    SettingsCheckboxRow::new("Print selection only", settings.selection_only, flag("selection_only"))
                }))
        });

        let print_core = core.clone();
        let cancel_core = core.clone();
        let can_print = dialog.can_print();
        let printing = dialog.status == PrintStatus::Printing;
        let primary_label = if printing {
            if to_printer {
                "Printing\u{2026}"
            } else {
                "Saving\u{2026}"
            }
        } else if to_printer {
            "Print"
        } else {
            "Save"
        };

        rect()
            .width(Size::px(SETTINGS_WIDTH))
            .height(Size::fill())
            .content(Content::Flex)
            .padding(Gaps::new(20.0, 18.0, 16.0, 18.0))
            .spacing(10.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::Center)
                    .child(
                        label()
                            .width(Size::flex(1.0))
                            .text("Print")
                            .font_size(18.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .child(
                        label()
                            .text(summary)
                            .font_size(12.0)
                            .color(theme.color(ThemeRole::TextMuted)),
                    ),
            )
            // NB: Not in a scroll view: a dropdown's list would be clipped by it. "More settings" keeps it short.
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.0))
                    .child(main)
                    .child(more_toggle)
                    .maybe_child(more_settings),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::End)
                    .spacing(8.0)
                    .child(SettingsButton::new("Cancel", move |_| {
                        cancel_core.invoke_or_log(Command::PrintCancel);
                    }))
                    .child(
                        SettingsButton::new(primary_label, move |_| {
                            print_core.invoke_or_log(Command::PrintRun);
                        })
                        .primary(true)
                        .disabled(!can_print),
                    ),
            )
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                if e.key == Key::Named(NamedKey::Enter) && e.modifiers.is_empty() && can_print {
                    e.stop_propagation();
                    core.invoke_or_log(Command::PrintRun);
                }
            })
    }
}
