// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The link grabber in the library's Downloads section: packages of links with ticks, filters, each link's look-up
//! (a shimmer, then its size), the files inside a ZIP on a server, and a bar to download what is ticked.

use crate::ui::chrome::menus::{OpenContextMenu, try_use_menu_state};
use crate::ui::core_view::use_core;
use crate::ui::downloads::icons::{category_icon, download_file_icon};
use crate::ui::kit::{Icon, IconButton, IconSize, KitCheckbox, KitChip, Spinner, TextField};
use crate::ui::theme::{ThemeRole, motion, use_theme};
use freya::animation::*;
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::format_bytes;
use zendia_browser_core::downloads::grabber::{GrabFilters, GrabItem, GrabPackage, Lookup, is_zip, visible};
use zendia_browser_core::menus::ResolvedMenuItem;
use zendia_browser_core::model::DownloadKind;

/// A placeholder that breathes while a link is looked up.
#[derive(Clone, PartialEq)]
struct Shimmer {
    width: f32,
}

impl Component for Shimmer {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let pulse = use_animation(|conf| {
            conf.on_creation(OnCreation::Run);
            conf.on_finish(OnFinish::reverse());
            AnimNum::new(0.35, 0.85)
                .duration(motion::LOADING_BAR_PASS)
                .function(Function::Sine)
                .ease(Ease::InOut)
        });
        rect()
            .width(Size::px(self.width))
            .height(Size::px(9.0))
            .corner_radius(CornerRadius::new_all(4.5))
            .background(theme.color(ThemeRole::TextMuted))
            .opacity(pulse.get().value())
    }
}

/// The chips that filter by category.
const KINDS: [(&str, &str); 6] = [
    ("video", "Video"),
    ("music", "Audio"),
    ("compressed", "Archives"),
    ("documents", "Docs"),
    ("images", "Images"),
    ("programs", "Apps"),
];

#[derive(Clone, PartialEq)]
pub struct GrabberPanel;

impl Component for GrabberPanel {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let menu_state = try_use_menu_state();
        let mut draft = use_state(String::new);
        let (grabber, categories) = {
            let model = core.model().read();
            (model.grabber.clone(), model.download_prefs.general.categories.clone())
        };
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let filters = grabber.filters.clone();

        // The address field and where links can come from.
        let add_core = core.clone();
        let mut add = move || {
            let t = draft.peek().clone();
            if !t.trim().is_empty() {
                add_core.invoke_or_log(Command::DownloadGrabberAdd {
                    text: t,
                    source: Some("pasted text".into()),
                    expand: true,
                });
                draft.set(String::new());
            }
        };
        let mut add_enter = add.clone();
        let from_page = move |e: Event<MouseEventData>| {
            let Some(ms) = menu_state else {
                return;
            };
            let items: Vec<ResolvedMenuItem> = [
                ("page", "All links on the page"),
                ("selection", "Links in the selection"),
                ("images", "Images on the page"),
                ("media", "Video and audio on the page"),
            ]
            .iter()
            .map(|(scope, label)| {
                ResolvedMenuItem::action(format!("grab-{scope}"), label.to_string(), "download.grabber.collect")
                    .with_arg("scope", scope.to_string())
            })
            .collect();
            ms.open_context_menu(OpenContextMenu {
                position: (e.global_location.x as f32, e.global_location.y as f32),
                items,
                tab_id: None,
                open_submenu: None,
            });
        };
        let input_row = rect()
            .width(Size::fill())
            .padding(Gaps::new(0.0, 12.0, 8.0, 12.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(6.0)
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .height(Size::px(30.0))
                    .padding(Gaps::new(0.0, 10.0, 0.0, 10.0))
                    .corner_radius(CornerRadius::new_all(8.0))
                    .background(theme.color(ThemeRole::Hover))
                    .main_align(Alignment::center())
                    .font_size(12.5)
                    .child(
                        TextField::new(draft)
                            .placeholder("Paste links, a folder or a site address".to_string())
                            .width(Size::fill())
                            .background(Color::TRANSPARENT)
                            .focus_background(Color::TRANSPARENT)
                            .color(text)
                            .placeholder_color(muted)
                            .on_submit(move |_: String| add_enter()),
                    ),
            )
            .child(KitChip::new("Add").icon("add").on_press(move |_| add()))
            .child(
                rect()
                    .on_mouse_up(from_page)
                    .child(KitChip::new("From page").icon("link")),
            );

        // Filters.
        let set_filters = {
            let core = core.clone();
            move |f: GrabFilters| {
                core.invoke_or_log(Command::DownloadGrabberSetFilters { filters: Box::new(f) });
            }
        };
        let mut chips: Vec<Element> = vec![{
            let (set, f) = (set_filters.clone(), filters.clone());
            KitChip::new("All")
                .selected(filters.categories.is_empty())
                .on_press(move |_| {
                    let mut f = f.clone();
                    f.categories.clear();
                    set(f);
                })
                .into_element()
        }];
        for (id, label) in KINDS {
            let (set, f) = (set_filters.clone(), filters.clone());
            chips.push(
                KitChip::new(label)
                    .icon(category_icon(id))
                    .selected(filters.categories.iter().any(|c| c == id))
                    .on_press(move |_| {
                        let mut f = f.clone();
                        if let Some(at) = f.categories.iter().position(|c| c == id) {
                            f.categories.remove(at);
                        } else {
                            f.categories.push(id.to_string());
                        }
                        set(f);
                    })
                    .into_element(),
            );
        }
        {
            let (set, f) = (set_filters.clone(), filters.clone());
            chips.push(
                KitChip::new("Hide offline")
                    .selected(filters.hide_offline)
                    .on_press(move |_| {
                        let mut f = f.clone();
                        f.hide_offline = !f.hide_offline;
                        set(f);
                    })
                    .into_element(),
            );
        }
        // Explicit rows of three: Freya's wrap squeezes the last chip in a narrow column until its label breaks.
        let mut chip_iter = chips.into_iter().peekable();
        let mut filter_rows: Vec<Element> = Vec::new();
        while chip_iter.peek().is_some() {
            let row: Vec<Element> = chip_iter.by_ref().take(3).collect();
            filter_rows.push(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .spacing(5.0)
                    .children(row)
                    .into_element(),
            );
        }
        let filter_row = rect()
            .width(Size::fill())
            .padding(Gaps::new(0.0, 12.0, 6.0, 12.0))
            .spacing(5.0)
            .children(filter_rows);

        // Packages.
        let packages: Vec<Element> = grabber
            .packages
            .iter()
            .map(|p| {
                PackageCard {
                    package: p.clone(),
                    shown: p
                        .items
                        .iter()
                        .filter(|i| visible(i, &filters, &categories))
                        .cloned()
                        .collect(),
                }
                .into_element()
            })
            .collect();
        let empty = grabber.packages.is_empty();
        let list = ScrollView::new()
            .width(Size::fill())
            .height(Size::flex(1.0))
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(2.0, 12.0, 12.0, 12.0))
                    .spacing(8.0)
                    .maybe_child(empty.then(|| {
                        label()
                            .width(Size::fill())
                            .text_align(TextAlign::Center)
                            .font_size(12.5)
                            .color(muted)
                            .text("Links you grab from pages, paste or receive with Click'n'Load gather here, so you can pick what to download.")
                            .into_element()
                    }))
                    .children(packages),
            );

        // What is ticked, and the buttons.
        let ticked = grabber.total_checked();
        let size: u64 = grabber.packages.iter().map(GrabPackage::known_size).sum();
        let (start_core, later_core, clear_core) = (core.clone(), core.clone(), core.clone());
        let footer = rect()
            .width(Size::fill())
            .padding(Gaps::new(8.0, 12.0, 10.0, 12.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(6.0)
            .child(
                label()
                    .width(Size::flex(1.0))
                    .font_size(12.0)
                    .color(muted)
                    .max_lines(1)
                    .text(match (ticked, size) {
                        (0, _) => "Nothing ticked".to_string(),
                        (n, 0) => format!("{n} ticked"),
                        (n, s) => format!("{n} ticked · {}", format_bytes(s)),
                    }),
            )
            .child(KitChip::new("Clear").on_press(move |_| {
                clear_core.invoke_or_log(Command::DownloadGrabberClear);
            }))
            .child(KitChip::new("Later").on_press(move |_| {
                later_core.invoke_or_log(Command::DownloadGrabberStart { later: true });
            }))
            .child(
                KitChip::new("Download")
                    .icon("downloads")
                    .selected(ticked > 0)
                    .on_press(move |_| {
                        start_core.invoke_or_log(Command::DownloadGrabberStart { later: false });
                    }),
            );

        let cnl = match (grabber.click_n_load, &grabber.click_n_load_error) {
            (_, Some(err)) => Some(err.clone()),
            (Some(true), None) => Some("Click'n'Load is listening on 127.0.0.1:9666".to_string()),
            _ => None,
        };

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .content(Content::Flex)
            .child(input_row)
            .child(filter_row)
            .maybe_child(cnl.map(|t| {
                label()
                    .width(Size::fill())
                    .padding(Gaps::new(0.0, 14.0, 4.0, 14.0))
                    .font_size(11.0)
                    .color(muted)
                    .text(t)
                    .into_element()
            }))
            .child(match grabber.zip.clone() {
                Some(z) => ZipPickCard { pick: z }.into_element(),
                None => list.into_element(),
            })
            .child(footer)
    }
}

/// One package: its tick, name, count and size, and its links when open.
#[derive(Clone, PartialEq)]
struct PackageCard {
    package: GrabPackage,
    shown: Vec<GrabItem>,
}

impl Component for PackageCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let p = &self.package;
        let open = use_animation_with_dependencies(&p.expanded, |conf, expanded| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *expanded { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(motion::FLOAT_CONTENT_IN)
                .function(motion::ease_out_fn())
        });
        let t = open.get().value();
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let checked = p.checked();
        let all = checked == p.items.len() && checked > 0;
        let (id, expanded) = (p.id, p.expanded);
        let (tick_core, open_core, remove_core) = (core.clone(), core.clone(), core.clone());
        let size = p.known_size();
        let header = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(6.0)
            .child(
                rect().rotation(90.0 * t).child(
                    IconButton::new(
                        "chevron-right",
                        if expanded {
                            "Close the package"
                        } else {
                            "Open the package"
                        },
                    )
                    .size(22.0)
                    .icon_size(IconSize::Small)
                    .on_press(move |_| {
                        open_core.invoke_or_log(Command::DownloadGrabberExpandPackage {
                            id,
                            expanded: !expanded,
                        });
                    }),
                ),
            )
            .child(KitCheckbox::new(all).on_toggle(move |v: bool| {
                tick_core.invoke_or_log(Command::DownloadGrabberToggle { id, checked: v });
            }))
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(1.0)
                    .child(
                        label()
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .font_size(13.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(text)
                            .text(p.name.clone()),
                    )
                    .child(
                        label()
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .font_size(11.0)
                            .color(muted)
                            .text(format!(
                                "{checked} of {} · {}{}",
                                p.items.len(),
                                if size > 0 {
                                    format_bytes(size)
                                } else {
                                    "size unknown".into()
                                },
                                if p.source.is_empty() {
                                    String::new()
                                } else {
                                    format!(" · {}", p.source)
                                }
                            )),
                    ),
            )
            .maybe_child(
                p.expanding
                    .is_some()
                    .then(|| Spinner::new(14.0, theme.color(ThemeRole::Accent)).into_element()),
            )
            .child(
                IconButton::new("close", "Remove the package")
                    .size(22.0)
                    .icon_size(IconSize::Small)
                    .on_press(move |_| {
                        remove_core.invoke_or_log(Command::DownloadGrabberRemove { id });
                    }),
            );
        let note = p.note.clone().map(|n| {
            label()
                .width(Size::fill())
                .padding(Gaps::new(0.0, 0.0, 0.0, 50.0))
                .font_size(11.0)
                .color(theme.color(ThemeRole::Warning))
                .text(n)
                .into_element()
        });
        let rows: Vec<Element> = if expanded {
            self.shown
                .iter()
                .map(|i| ItemRow { item: i.clone() }.into_element())
                .collect()
        } else {
            Vec::new()
        };
        rect()
            .width(Size::fill())
            .padding(Gaps::new_all(8.0))
            .corner_radius(CornerRadius::new_all(10.0))
            .background(theme.color(ThemeRole::Hover))
            .spacing(4.0)
            .child(header)
            .maybe_child(note)
            .child(
                rect()
                    .width(Size::fill())
                    .opacity(t)
                    .offset_y(-6.0 * (1.0 - t))
                    .spacing(2.0)
                    .children(rows),
            )
    }
}

/// One link: tick, name, and its look-up (a shimmer, then the size, or why it is offline).
#[derive(Clone, PartialEq)]
struct ItemRow {
    item: GrabItem,
}

impl Component for ItemRow {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let i = &self.item;
        let id = i.id;
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let (tick_core, zip_core) = (core.clone(), core.clone());
        let state: Element = match &i.lookup {
            Lookup::Checking if i.size.is_none() => Shimmer { width: 46.0 }.into_element(),
            Lookup::Waiting if i.size.is_none() && i.checked => Shimmer { width: 46.0 }.into_element(),
            Lookup::Waiting if i.size.is_none() => rect().into_element(),
            Lookup::Offline { reason } => label()
                .max_lines(1)
                .text_overflow(TextOverflow::Ellipsis)
                .width(Size::px(150.0))
                .text_align(TextAlign::End)
                .font_size(11.0)
                .color(theme.color(ThemeRole::Danger))
                .text(format!("Offline: {reason}"))
                .into_element(),
            _ => label()
                .font_size(11.0)
                .color(muted)
                .text(i.size.map(format_bytes).unwrap_or_else(|| "online".into()))
                .into_element(),
        };
        let url = i.url.clone();
        let (file_icon, file_role) = download_file_icon(&i.path, DownloadKind::Http);
        rect()
            .width(Size::fill())
            .padding(Gaps::new(2.0, 4.0, 2.0, 28.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(6.0)
            .child(KitCheckbox::new(i.checked).on_toggle(move |v: bool| {
                tick_core.invoke_or_log(Command::DownloadGrabberToggle { id, checked: v });
            }))
            .child(Icon::new(file_icon).size(IconSize::Regular).role(if i.checked {
                file_role
            } else {
                ThemeRole::TextMuted
            }))
            .child(
                label()
                    .width(Size::flex(1.0))
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .font_size(12.0)
                    .color(if i.checked { text } else { muted })
                    .text(i.path.clone()),
            )
            .maybe_child(is_zip(&i.url).then(|| {
                KitChip::new("Look inside")
                    .on_press(move |_| {
                        zip_core.invoke_or_log(Command::DownloadGrabberZipOpen { url: url.clone() });
                    })
                    .into_element()
            }))
            .child(state)
    }
}

/// The files inside a ZIP on a server, to download only some of them.
#[derive(Clone, PartialEq)]
struct ZipPickCard {
    pick: zendia_browser_core::downloads::grabber::ZipPick,
}

impl Component for ZipPickCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let z = &self.pick;
        let rise = use_animation(|conf| {
            conf.on_creation(OnCreation::Run);
            AnimNum::new(0.0, 1.0)
                .duration(motion::FLOAT_CONTENT_IN)
                .function(motion::ease_out_fn())
        });
        let t = rise.get().value();
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let (close_core, fetch_core) = (core.clone(), core.clone());
        let chosen_size: u64 = z
            .entries
            .iter()
            .filter(|e| z.chosen.contains(&e.index))
            .map(|e| e.size)
            .sum();
        let rows: Vec<Element> = z
            .entries
            .iter()
            .filter(|e| !e.is_dir)
            .map(|e| {
                let index = e.index as u64;
                let c = core.clone();
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(6.0)
                    .child(
                        KitCheckbox::new(z.chosen.contains(&e.index))
                            .disabled(!e.supported)
                            .on_toggle(move |_: bool| {
                                c.invoke_or_log(Command::DownloadGrabberZipToggle { index });
                            }),
                    )
                    .child(
                        label()
                            .width(Size::flex(1.0))
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .font_size(12.0)
                            .color(if e.supported { text } else { muted })
                            .text(e.name.clone()),
                    )
                    .child(label().font_size(11.0).color(muted).text(if e.supported {
                        format_bytes(e.size)
                    } else {
                        "needs 7-Zip".to_string()
                    }))
                    .into_element()
            })
            .collect();
        rect()
            .width(Size::fill())
            .height(Size::flex(1.0))
            .margin(Gaps::new(0.0, 12.0, 0.0, 12.0))
            .content(Content::Flex)
            .padding(Gaps::new_all(12.0))
            .corner_radius(CornerRadius::new_all(12.0))
            .background(theme.color(ThemeRole::SurfaceRaised))
            .shadow((0.0, 6.0, 18.0, 0.0, Color::from_argb(70, 0, 0, 0)))
            .opacity(t)
            .offset_y(16.0 * (1.0 - t))
            .spacing(6.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .child(
                        label()
                            .width(Size::flex(1.0))
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .font_size(13.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(text)
                            .text(format!("Inside {}", z.name)),
                    )
                    .child(
                        IconButton::new("close", "Close")
                            .size(22.0)
                            .icon_size(IconSize::Small)
                            .on_press(move |_| {
                                close_core.invoke_or_log(Command::DownloadGrabberZipClose);
                            }),
                    ),
            )
            .maybe_child(
                z.loading
                    .then(|| Spinner::new(16.0, theme.color(ThemeRole::Accent)).into_element()),
            )
            .maybe_child(z.error.clone().map(|e| {
                label()
                    .font_size(12.0)
                    .color(theme.color(ThemeRole::Danger))
                    .text(e)
                    .into_element()
            }))
            .child(
                ScrollView::new()
                    .width(Size::fill())
                    .height(Size::flex(1.0))
                    .child(rect().width(Size::fill()).spacing(3.0).children(rows)),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .child(
                        label()
                            .width(Size::flex(1.0))
                            .font_size(11.5)
                            .color(muted)
                            .text(format!(
                                "{} chosen · {} of {}",
                                z.chosen.len(),
                                format_bytes(chosen_size),
                                format_bytes(z.total_bytes)
                            )),
                    )
                    .child(
                        KitChip::new("Download chosen")
                            .icon("downloads")
                            .selected(!z.chosen.is_empty())
                            .on_press(move |_| {
                                fetch_core.invoke_or_log(Command::DownloadGrabberZipFetch);
                            }),
                    ),
            )
    }
}
