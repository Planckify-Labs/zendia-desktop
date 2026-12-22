/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The icon table (`IconGuide.md`, section 10, step 4): every meaning at every size, beside text, on light, dark and
//! glass backdrops (over a busy wallpaper), with its label hidden for the metaphor test, its duotone with the
//! secondary layer hidden, and every animation with and without Reduce Motion. A settings panel at the top changes
//! all of it, as the Liquid Glass section's icon test does for glass.

use std::cell::RefCell;

use freya::animation::*;
use freya::prelude::*;

use crate::gallery::sections::demo_card;
use crate::ui::kit::animated_icon::IconEvent;
use crate::ui::kit::icon_set::{ICON_ALIASES, IconEntry, IconMotion, SPACE_ICON_ALIASES};
use crate::ui::kit::{
    AnimatedIcon, ICON_TABLE, Icon, IconAnimation, IconSize, KitChip, KitSlider, SPACE_ICON_TABLE, SpaceIcon, TextField,
};
use crate::ui::liquid_glass::appearance::{GlassAppearance, use_provide_glass_appearance};
use crate::ui::liquid_glass::corners::Corners;
use crate::ui::liquid_glass::glass::Glass;
use crate::ui::liquid_glass::picture::{
    GLASS_OVER_BACKDROP, GlassBackdrop, backdrop_picture, picture, use_provide_glass_backdrop,
};
use crate::ui::liquid_glass::tokens::{GlassTokens, use_glass_tokens, use_provide_glass_tokens};
use crate::ui::theme::{ThemeRole, use_theme};

#[derive(Clone, PartialEq)]
pub struct IconsSection {
    pub state_id: String,
}

/// Which sizes the table shows.
#[derive(Clone, Copy, Debug, PartialEq)]
enum SizeChoice {
    One(IconSize),
    /// Small, Regular, Large and 32px side by side.
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backdrop {
    Light,
    Dark,
    /// Glass buttons over a busy wallpaper.
    Glass,
}

/// The demo's settings, kept while the gallery moves between states.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Settings {
    size: SizeChoice,
    backdrop: Backdrop,
    role: ThemeRole,
    duotone: bool,
    secondary: f32,
    hide_secondary: bool,
    hide_labels: bool,
    beside_text: bool,
    reduce_motion: bool,
    progress: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            size: SizeChoice::All,
            backdrop: Backdrop::Light,
            role: ThemeRole::Text,
            duotone: false,
            secondary: crate::ui::kit::icon_set::DEFAULT_SECONDARY,
            hide_secondary: false,
            hide_labels: false,
            beside_text: false,
            reduce_motion: false,
            progress: 0.6,
        }
    }
}

thread_local! {
    static KEPT: RefCell<Option<Settings>> = const { RefCell::new(None) };
}

const SIZE_CHOICES: [(&str, SizeChoice); 7] = [
    ("All sizes", SizeChoice::All),
    ("Small 12", SizeChoice::One(IconSize::Small)),
    ("Regular 16", SizeChoice::One(IconSize::Regular)),
    ("Large 20", SizeChoice::One(IconSize::Large)),
    ("Display 32", SizeChoice::One(IconSize::Display(32))),
    ("48", SizeChoice::One(IconSize::Display(48))),
    ("64", SizeChoice::One(IconSize::Display(64))),
];

impl Component for IconsSection {
    fn render_key(&self) -> DiffKey {
        DiffKey::from(&self.state_id)
    }

    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let kept = KEPT.with(|kept| *kept.borrow());
        let settings = use_state(move || kept.unwrap_or_default());
        let filter = use_state(String::new);
        let now = *settings.read();
        KEPT.with(|kept| *kept.borrow_mut() = Some(now));

        // The table's own appearance settings, so Increase Contrast and Reduce Motion can be tried here.
        let mut appearance = use_provide_glass_appearance(GlassAppearance::default);
        let wanted = GlassAppearance {
            increase_contrast: now.hide_secondary,
            reduce_motion: now.reduce_motion,
            ..*appearance.peek()
        };
        appearance.set_if_modified(wanted);

        let query = filter.read().trim().to_lowercase();
        let state = self.state_id.as_str();

        let body: Element = match state {
            "motion" => MotionTable { settings: now }.into_element(),
            "spaces" => IconGrid {
                settings: now,
                spaces: true,
                query,
            }
            .into_element(),
            "aliases" => aliases(),
            _ => IconGrid {
                settings: now,
                spaces: false,
                query,
            }
            .into_element(),
        };

        ScrollView::new().width(Size::fill()).height(Size::fill()).child(
            rect()
                .width(Size::fill())
                .padding(Gaps::new_all(theme.spacing.xxl))
                .spacing(theme.spacing.lg)
                .child(SettingsPanel {
                    settings,
                    filter,
                    motion: state == "motion",
                })
                .child(body),
        )
    }
}

/// The settings: chips for choices, switches as chips, and sliders for amounts.
#[derive(Clone, PartialEq)]
struct SettingsPanel {
    settings: State<Settings>,
    filter: State<String>,
    motion: bool,
}

impl Component for SettingsPanel {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let settings = self.settings;
        let now = *settings.read();
        let row = |title: &str| {
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::wrap())
                .cross_align(Alignment::Center)
                .spacing(theme.spacing.sm)
                .child(
                    rect().width(Size::px(110.0)).child(
                        label()
                            .text(title.to_string())
                            .font_size(theme.font_sizes.sm)
                            .font_weight(FontWeight::MEDIUM)
                            .color(theme.color(ThemeRole::TextMuted)),
                    ),
                )
        };
        let chip = |text: &'static str, on: bool, apply: fn(&mut Settings)| {
            let mut settings = settings;
            KitChip::new(text)
                .selected(on)
                .on_press(move |_| apply(&mut settings.write()))
                .into_element()
        };

        let sizes = row("Size").children(SIZE_CHOICES.iter().map(|(text, choice)| {
            let mut settings = settings;
            let choice = *choice;
            KitChip::new(*text)
                .selected(now.size == choice)
                .on_press(move |_| settings.write().size = choice)
                .into_element()
        }));
        let backdrops = row("Backdrop").children(
            [
                ("Light page", Backdrop::Light),
                ("Dark page", Backdrop::Dark),
                ("Glass over a wallpaper", Backdrop::Glass),
            ]
            .into_iter()
            .map(|(text, backdrop)| {
                let mut settings = settings;
                KitChip::new(text)
                    .selected(now.backdrop == backdrop)
                    .on_press(move |_| settings.write().backdrop = backdrop)
                    .into_element()
            }),
        );
        let colours = row("Colour").children(
            [
                ("Text", ThemeRole::Text),
                ("Secondary text", ThemeRole::TextMuted),
                ("Accent", ThemeRole::Accent),
                ("Danger", ThemeRole::Danger),
            ]
            .into_iter()
            .map(|(text, role)| {
                let mut settings = settings;
                KitChip::new(text)
                    .selected(now.role == role)
                    .on_press(move |_| settings.write().role = role)
                    .into_element()
            }),
        );
        let tests = row("Tests")
            .child(chip("Duotone (20px and up)", now.duotone, |s| s.duotone = !s.duotone))
            .child(chip("Increase Contrast: hide secondary", now.hide_secondary, |s| {
                s.hide_secondary = !s.hide_secondary
            }))
            .child(chip("Hide labels (metaphor test)", now.hide_labels, |s| {
                s.hide_labels = !s.hide_labels
            }))
            .child(chip("Beside text", now.beside_text, |s| s.beside_text = !s.beside_text))
            .child(chip("Reduce Motion", now.reduce_motion, |s| {
                s.reduce_motion = !s.reduce_motion
            }));

        let mut secondary = settings;
        let mut progress = settings;
        let amounts = row("Amounts")
            .child(
                KitSlider::new(now.secondary)
                    .label(format!("Duotone secondary {:.0}%", now.secondary * 100.0))
                    .range(0.1, 0.8)
                    .step(Some(0.05))
                    .width(Size::px(240.0))
                    .on_change(move |value: f32| secondary.write().secondary = value),
            )
            .child(
                KitSlider::new(now.progress)
                    .label(format!("Progress {:.0}%", now.progress * 100.0))
                    .range(0.0, 1.0)
                    .step(Some(0.01))
                    .width(Size::px(240.0))
                    .on_change(move |value: f32| progress.write().progress = value),
            );
        let search = row("Find").child(
            rect()
                .width(Size::px(280.0))
                .child(TextField::new(self.filter).placeholder("A name or what it means")),
        );

        rect()
            .width(Size::fill())
            .padding(Gaps::new_all(theme.spacing.lg))
            .spacing(theme.spacing.sm)
            .corner_radius(CornerRadius::new_all(theme.radii.md))
            .background(theme.color(ThemeRole::Surface))
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(theme.color(ThemeRole::BorderSubtle)),
            )
            .child(sizes)
            .child(backdrops)
            .child(colours)
            .child(tests)
            .child(amounts)
            .maybe_child((!self.motion).then_some(search))
    }
}

/// The colours a backdrop gives: its background and the icons' colour on it.
fn backdrop_colours(backdrop: Backdrop, role: ThemeRole) -> (Color, Color) {
    let theme = use_theme();
    match backdrop {
        Backdrop::Light => (
            Color::from_rgb(255, 255, 255),
            if role == ThemeRole::Text {
                Color::from_rgb(28, 30, 38)
            } else {
                theme.color(role)
            },
        ),
        Backdrop::Dark => (
            Color::from_rgb(22, 23, 30),
            if role == ThemeRole::Text {
                Color::from_rgb(236, 238, 245)
            } else {
                theme.color(role)
            },
        ),
        Backdrop::Glass => (Color::TRANSPARENT, Color::WHITE),
    }
}

/// Every icon of a set as tiles (or as text rows), filtered by name and meaning.
#[derive(Clone, PartialEq)]
struct IconGrid {
    settings: Settings,
    spaces: bool,
    query: String,
}

impl Component for IconGrid {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let settings = self.settings;
        let table: &'static [IconEntry] = if self.spaces { SPACE_ICON_TABLE } else { ICON_TABLE };
        let entries: Vec<&'static IconEntry> = table
            .iter()
            .filter(|entry| {
                self.query.is_empty()
                    || entry.name.contains(&self.query)
                    || entry.meaning.to_lowercase().contains(&self.query)
            })
            .collect();
        let count = entries.len();
        let backdrop = use_glass_stage(settings.backdrop == Backdrop::Glass);
        let spaces = self.spaces;

        let tiles = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::wrap())
            .spacing(theme.spacing.md)
            .padding(Gaps::new_all(theme.spacing.lg))
            .children(entries.into_iter().map(move |entry| {
                if settings.beside_text {
                    TextRow {
                        entry,
                        settings,
                        spaces,
                    }
                    .into_element()
                } else {
                    Tile {
                        entry,
                        settings,
                        spaces,
                    }
                    .into_element()
                }
            }));

        let title = if self.spaces {
            format!("Space icons ({count})")
        } else {
            format!("Interface icons ({count})")
        };
        let subtitle = if self.spaces {
            "What people pick to name a space: a separate set, filled and rounded, never used as interface icons."
        } else {
            "Every meaning, drawn on each size's own grid. Names are meanings; the faint line under each is what it means."
        };

        demo_card(&title, subtitle, stage(&backdrop, settings, tiles))
    }
}

/// Provides the busy wallpaper glass bends over; it is drawn only when the backdrop is glass.
fn use_glass_stage(glass: bool) -> GlassBackdrop {
    use_provide_glass_tokens(GlassTokens::DARK);
    let backdrop = use_hook(GlassBackdrop::new);
    backdrop.set_picture(if glass {
        picture("sky", include_bytes!("../assets/liquid_glass/sky.webp"))
    } else {
        None
    });
    use_provide_glass_backdrop(backdrop.clone());
    backdrop
}

/// `content` over the wallpaper, or on the backdrop's colour.
fn stage(backdrop: &GlassBackdrop, settings: Settings, content: impl IntoElement) -> Element {
    let theme = use_theme();
    let (background, _) = backdrop_colours(settings.backdrop, settings.role);
    if settings.backdrop == Backdrop::Glass {
        rect()
            .width(Size::fill())
            .overflow(Overflow::Clip)
            .corner_radius(CornerRadius::new_all(12.0))
            .child(
                rect()
                    .position(Position::new_absolute())
                    .width(Size::percent(100.0))
                    .height(Size::percent(100.0))
                    .child(backdrop_picture(backdrop)),
            )
            .child(
                rect()
                    .layer(Layer::Relative(GLASS_OVER_BACKDROP))
                    .width(Size::fill())
                    .child(content),
            )
            .into_element()
    } else {
        rect()
            .width(Size::fill())
            .corner_radius(CornerRadius::new_all(theme.radii.md))
            .background(background)
            .child(content)
            .into_element()
    }
}

fn sizes_of(choice: SizeChoice) -> Vec<IconSize> {
    match choice {
        SizeChoice::One(size) => vec![size],
        SizeChoice::All => IconSize::ALL.to_vec(),
    }
}

/// One icon drawn as the settings say, on a glass button when the backdrop is glass.
fn glyph(entry: &'static IconEntry, size: IconSize, settings: Settings, spaces: bool) -> Element {
    let (_, colour) = backdrop_colours(settings.backdrop, settings.role);
    let progress =
        (!spaces && entry.motion == IconMotion::Progress && settings.progress < 1.0).then_some(settings.progress);
    if settings.backdrop == Backdrop::Glass {
        // Glass goes behind an icon, not into it, at these sizes (IconGuide.md, section 4.7).
        let button = size.px() + 2.0 * (size.px() * 0.3).round().max(6.0);
        return Glass::new()
            .size(button, button)
            .corners(Corners::Capsule)
            .child(rect().width(Size::fill()).height(Size::fill()).center().child(OnGlass {
                content: GlassContent::Entry {
                    entry,
                    spaces,
                    progress,
                },
                size,
            }))
            .into_element();
    }
    if spaces {
        SpaceIcon::new(entry.name).size(size).color(colour).into_element()
    } else {
        Icon::new(entry.name)
            .size(size)
            .color(colour)
            .duotone(settings.duotone)
            .progress(progress)
            .into_element()
    }
}

/// What sits on a glass button.
#[derive(Clone, PartialEq)]
enum GlassContent {
    Entry {
        entry: &'static IconEntry,
        spaces: bool,
        progress: Option<f32>,
    },
    Animated(AnimatedIcon),
}

/// An icon on glass, in the glass's own colour, which flips light or dark with what's behind it.
#[derive(Clone, PartialEq)]
struct OnGlass {
    content: GlassContent,
    size: IconSize,
}

impl Component for OnGlass {
    fn render(&self) -> impl IntoElement {
        let colour = use_glass_tokens().foreground.color();
        match &self.content {
            GlassContent::Entry {
                entry, spaces: true, ..
            } => SpaceIcon::new(entry.name).size(self.size).color(colour).into_element(),
            GlassContent::Entry { entry, progress, .. } => Icon::new(entry.name)
                .size(self.size)
                .color(colour)
                .on_glass(true)
                .progress(*progress)
                .into_element(),
            GlassContent::Animated(icon) => icon.clone().size(self.size).color(colour).on_glass(true).into_element(),
        }
    }
}

/// A label that stays readable over a wallpaper: on a dark plate when the backdrop is glass.
fn caption(settings: Settings, content: impl IntoElement) -> Element {
    if settings.backdrop == Backdrop::Glass {
        rect()
            .padding(Gaps::new(2.0, 6.0, 2.0, 6.0))
            .corner_radius(CornerRadius::new_all(6.0))
            .background(Color::from_argb(150, 10, 12, 20))
            .child(content)
            .into_element()
    } else {
        content.into_element()
    }
}

#[derive(Clone, PartialEq)]
struct Tile {
    entry: &'static IconEntry,
    settings: Settings,
    spaces: bool,
}

impl Component for Tile {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let settings = self.settings;
        let (_, colour) = backdrop_colours(settings.backdrop, settings.role);
        let sizes = sizes_of(settings.size);
        let width = sizes
            .iter()
            .map(|size| {
                size.px()
                    + if settings.backdrop == Backdrop::Glass {
                        24.0
                    } else {
                        10.0
                    }
            })
            .sum::<f32>()
            .max(120.0)
            + 16.0;
        let (entry, spaces) = (self.entry, self.spaces);
        rect()
            .width(Size::px(width))
            .padding(Gaps::new_all(theme.spacing.sm))
            .spacing(theme.spacing.xs)
            .cross_align(Alignment::Center)
            .child(
                rect()
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::End)
                    .spacing(10.0)
                    .min_height(Size::px(36.0))
                    .children(sizes.into_iter().map(move |size| glyph(entry, size, settings, spaces))),
            )
            .maybe_child((!settings.hide_labels).then(|| {
                caption(
                    settings,
                    rect()
                        .width(Size::fill())
                        .cross_align(Alignment::Center)
                        .child(
                            label()
                                .width(Size::fill())
                                .text(self.entry.name)
                                .text_align(TextAlign::Center)
                                .font_size(theme.font_sizes.xs)
                                .font_family("monospace")
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis)
                                .color(colour),
                        )
                        .maybe_child((!spaces).then(|| {
                            label()
                                .width(Size::fill())
                                .text(self.entry.meaning)
                                .font_size(10.0)
                                .max_lines(2)
                                .text_align(TextAlign::Center)
                                .text_overflow(TextOverflow::Ellipsis)
                                .color(colour.with_a(150))
                        })),
                )
            }))
    }
}

/// An icon beside a line of text, as in a menu or list row: the test that it sits on the text.
#[derive(Clone, PartialEq)]
struct TextRow {
    entry: &'static IconEntry,
    settings: Settings,
    spaces: bool,
}

impl Component for TextRow {
    fn render(&self) -> impl IntoElement {
        let settings = self.settings;
        let (_, colour) = backdrop_colours(settings.backdrop, settings.role);
        let size = match settings.size {
            SizeChoice::One(size) => size,
            SizeChoice::All => IconSize::Regular,
        };
        let font = match size {
            IconSize::Small => 12.0,
            IconSize::Regular => 13.0,
            IconSize::Large => 15.0,
            IconSize::Display(px) => px as f32 * 0.6,
        };
        let text = if settings.hide_labels {
            "Label hidden".to_string()
        } else if self.spaces {
            self.entry.name.to_string()
        } else {
            self.entry.meaning.to_string()
        };
        rect()
            .width(Size::px(300.0))
            .direction(Direction::Horizontal)
            .cross_align(Alignment::Center)
            .spacing(8.0)
            .padding(Gaps::new(4.0, 8.0, 4.0, 8.0))
            .child(glyph(self.entry, size, settings, self.spaces))
            .child(
                label()
                    .text(text)
                    .font_size(font)
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .color(colour),
            )
            .maybe_child((!settings.hide_labels).then(|| {
                label()
                    .text(self.entry.name)
                    .font_size(10.0)
                    .font_family("monospace")
                    .color(colour.with_a(140))
            }))
    }
}

/// Every animated meaning, playing on its own every 1.6 seconds, with and without Reduce Motion.
#[derive(Clone, PartialEq)]
struct MotionTable {
    settings: Settings,
}

/// One demo: what it shows and how it plays at cycle `n`.
struct MotionDemo {
    title: &'static str,
    kind: &'static str,
    make: fn(u64, f32) -> AnimatedIcon,
}

const MOTION_DEMOS: &[MotionDemo] = &[
    MotionDemo {
        title: "Play ↔ pause",
        kind: "State change",
        make: |n, _| AnimatedIcon::new(if n % 2 == 0 { "play" } else { "pause" }),
    },
    MotionDemo {
        title: "Sound ↔ muted",
        kind: "State change",
        make: |n, _| AnimatedIcon::new(if n % 2 == 0 { "sound" } else { "sound-off" }),
    },
    MotionDemo {
        title: "Reload ↔ stop",
        kind: "State change",
        make: |n, _| AnimatedIcon::new(if n % 2 == 0 { "reload" } else { "stop" }),
    },
    MotionDemo {
        title: "Pin ↔ unpin",
        kind: "State change",
        make: |n, _| AnimatedIcon::new(if n % 2 == 0 { "pin" } else { "unpin" }),
    },
    MotionDemo {
        title: "Bookmark ↔ bookmarked",
        kind: "State change",
        make: |n, _| AnimatedIcon::new(if n % 2 == 0 { "bookmark" } else { "bookmarked" }),
    },
    MotionDemo {
        title: "Full screen ↔ leave",
        kind: "State change",
        make: |n, _| AnimatedIcon::new(if n % 2 == 0 { "fullscreen" } else { "fullscreen-exit" }),
    },
    MotionDemo {
        title: "Light ↔ dark",
        kind: "State change",
        make: |n, _| AnimatedIcon::new(if n % 2 == 0 { "light" } else { "dark" }),
    },
    MotionDemo {
        title: "Microphone allowed ↔ blocked",
        kind: "State change",
        make: |n, _| AnimatedIcon::new(if n % 2 == 0 { "microphone" } else { "microphone-blocked" }),
    },
    MotionDemo {
        title: "Camera allowed ↔ blocked",
        kind: "State change",
        make: |n, _| AnimatedIcon::new(if n % 2 == 0 { "camera" } else { "camera-blocked" }),
    },
    MotionDemo {
        title: "Copied",
        kind: "Confirmation",
        make: |n, _| AnimatedIcon::new("copy").confirm(n / 2, "check"),
    },
    MotionDemo {
        title: "Download progress",
        kind: "Progress",
        make: |_, p| AnimatedIcon::new("downloads").progress(Some(p)),
    },
    MotionDemo {
        title: "Sound playing",
        kind: "Activity",
        make: |_, _| AnimatedIcon::new("sound").active(true),
    },
    MotionDemo {
        title: "Dictation listening",
        kind: "Activity",
        make: |_, _| AnimatedIcon::new("dictation").active(true),
    },
    MotionDemo {
        title: "An agent working",
        kind: "Activity",
        make: |_, _| AnimatedIcon::new("agent").active(true),
    },
    MotionDemo {
        title: "A download added",
        kind: "Event",
        make: |n, _| {
            AnimatedIcon::new("downloads").animation(IconAnimation::Event {
                trigger: n,
                event: IconEvent::Drop,
            })
        },
    },
    MotionDemo {
        title: "A download finished",
        kind: "Event",
        make: |n, _| {
            AnimatedIcon::new("downloads").animation(IconAnimation::Event {
                trigger: n,
                event: IconEvent::Bounce,
            })
        },
    },
    MotionDemo {
        title: "Looking up a video",
        kind: "Activity",
        make: |_, _| AnimatedIcon::new("look-up-video").active(true),
    },
    MotionDemo {
        title: "Notifications come on",
        kind: "Event",
        make: |n, _| {
            AnimatedIcon::new("notifications").animation(IconAnimation::Event {
                trigger: n,
                event: IconEvent::Swing,
            })
        },
    },
    MotionDemo {
        title: "Sound comes on",
        kind: "Event",
        make: |n, _| {
            AnimatedIcon::new("sound").animation(IconAnimation::Event {
                trigger: n,
                event: IconEvent::Enable,
            })
        },
    },
    MotionDemo {
        title: "Chapters come on",
        kind: "Event",
        make: |n, _| {
            AnimatedIcon::new("chapters").animation(IconAnimation::Event {
                trigger: n,
                event: IconEvent::Enable,
            })
        },
    },
    MotionDemo {
        title: "Cover art comes on",
        kind: "Event",
        make: |n, _| {
            AnimatedIcon::new("cover-art").animation(IconAnimation::Event {
                trigger: n,
                event: IconEvent::Enable,
            })
        },
    },
    MotionDemo {
        title: "Sponsors are skipped",
        kind: "Event",
        make: |n, _| {
            AnimatedIcon::new("skip-sponsors").animation(IconAnimation::Event {
                trigger: n,
                event: IconEvent::Enable,
            })
        },
    },
    MotionDemo {
        title: "Connections change",
        kind: "Event",
        make: |n, _| {
            AnimatedIcon::new("connections").animation(IconAnimation::Event {
                trigger: n,
                event: IconEvent::Enable,
            })
        },
    },
    MotionDemo {
        title: "A file is checked",
        kind: "Event",
        make: |n, _| {
            AnimatedIcon::new("file-check").animation(IconAnimation::Event {
                trigger: n,
                event: IconEvent::Enable,
            })
        },
    },
    MotionDemo {
        title: "Asking for a file list",
        kind: "Activity",
        make: |_, _| AnimatedIcon::new("find-peers").active(true),
    },
    MotionDemo {
        title: "Trackers are asked",
        kind: "Event",
        make: |n, _| {
            AnimatedIcon::new("tracker").animation(IconAnimation::Event {
                trigger: n,
                event: IconEvent::Enable,
            })
        },
    },
    MotionDemo {
        title: "Pieces are checked",
        kind: "Event",
        make: |n, _| {
            AnimatedIcon::new("pieces").animation(IconAnimation::Event {
                trigger: n,
                event: IconEvent::Enable,
            })
        },
    },
    MotionDemo {
        title: "In order comes on",
        kind: "Event",
        make: |n, _| {
            AnimatedIcon::new("in-order").animation(IconAnimation::Event {
                trigger: n,
                event: IconEvent::Enable,
            })
        },
    },
    MotionDemo {
        title: "A send limit changes",
        kind: "Event",
        make: |n, _| {
            AnimatedIcon::new("upload").animation(IconAnimation::Event {
                trigger: n,
                event: IconEvent::Enable,
            })
        },
    },
    MotionDemo {
        title: "Library (hover)",
        kind: "Signature hover",
        make: |n, _| AnimatedIcon::new("library").animation(IconAnimation::Hover(n % 2 == 1)),
    },
];

impl Component for MotionTable {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let settings = self.settings;
        // One clock for every demo: each pass flips the states and fires the events.
        let clock = use_animation(|conf| {
            conf.on_creation(OnCreation::Run);
            conf.on_finish(OnFinish::restart());
            AnimNum::new(0.0, 1.0).duration(std::time::Duration::from_millis(1600))
        });
        // Freya's restart doesn't count runs, so count the clock's wrap-arounds: each one flips the states and fires
        // the events.
        let now = clock.get().value();
        let mut last = use_state(|| 0.0f32);
        let mut cycles = use_state(|| 0u64);
        if now + 0.5 < *last.peek() {
            let next = *cycles.peek() + 1;
            cycles.set(next);
        }
        if *last.peek() != now {
            last.set(now);
        }
        let n = *cycles.peek();
        let backdrop = use_glass_stage(settings.backdrop == Backdrop::Glass);
        let (_, colour) = backdrop_colours(settings.backdrop, settings.role);
        let on_glass = settings.backdrop == Backdrop::Glass;
        let sizes = sizes_of(settings.size);

        let rows = MOTION_DEMOS.iter().map(move |demo| {
            let sizes = sizes.clone();
            rect()
                .width(Size::px(320.0))
                .padding(Gaps::new_all(theme.spacing.md))
                .spacing(theme.spacing.sm)
                .child(
                    rect()
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::End)
                        .spacing(14.0)
                        .min_height(Size::px(36.0))
                        .children(sizes.into_iter().map(move |size| {
                            let icon = (demo.make)(n, settings.progress);
                            if on_glass {
                                let button = size.px() + 2.0 * (size.px() * 0.3).round().max(6.0);
                                Glass::new()
                                    .size(button, button)
                                    .corners(Corners::Capsule)
                                    .child(rect().width(Size::fill()).height(Size::fill()).center().child(OnGlass {
                                        content: GlassContent::Animated(icon),
                                        size,
                                    }))
                                    .into_element()
                            } else {
                                icon.size(size).color(colour).into_element()
                            }
                        })),
                )
                .child(caption(
                    settings,
                    rect()
                        .child(
                            label()
                                .text(demo.title)
                                .font_size(theme.font_sizes.sm)
                                .font_weight(FontWeight::MEDIUM)
                                .color(colour),
                        )
                        .child(label().text(demo.kind).font_size(11.0).color(colour.with_a(150))),
                ))
                .into_element()
        });

        demo_card(
            "Animated icons",
            "Each plays on its own every 1.6 s. Turn on Reduce Motion above: state changes and confirmations cross-fade, progress stays, activity, events and hover stop.",
            stage(
                &backdrop,
                settings,
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::wrap())
                    .spacing(theme.spacing.md)
                    .padding(Gaps::new_all(theme.spacing.md))
                    .children(rows),
            ),
        )
    }
}

/// The synonyms: every other name for a meaning, and the names spaces had before the redesign.
fn aliases() -> Element {
    let theme = use_theme();
    let pair = |from: &'static str, to: &'static str, space: bool| {
        rect()
            .width(Size::px(260.0))
            .direction(Direction::Horizontal)
            .cross_align(Alignment::Center)
            .spacing(8.0)
            .child(if space {
                SpaceIcon::new(to).size(IconSize::Regular).into_element()
            } else {
                Icon::new(to).size(IconSize::Regular).into_element()
            })
            .child(
                label()
                    .text(format!("{from} → {to}"))
                    .font_size(theme.font_sizes.xs)
                    .font_family("monospace")
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .color(theme.color(ThemeRole::Text)),
            )
            .into_element()
    };
    rect()
        .width(Size::fill())
        .spacing(theme.spacing.lg)
        .child(demo_card(
            "Synonyms",
            "Other names for a meaning. An alias may only name the same meaning (IconGuide.md, section 9).",
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::wrap())
                .spacing(theme.spacing.sm)
                .children(ICON_ALIASES.iter().map(|(from, to)| pair(from, to, false))),
        ))
        .child(demo_card(
            "Former space icon names",
            "Spaces keep their icon across the redesign: each old name shows the space icon that replaced it.",
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::wrap())
                .spacing(theme.spacing.sm)
                .children(SPACE_ICON_ALIASES.iter().map(|(from, to)| pair(from, to, true))),
        ))
        .into_element()
}
