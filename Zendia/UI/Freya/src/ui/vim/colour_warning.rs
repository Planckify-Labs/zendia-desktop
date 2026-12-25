/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! [`VimColourWarning`]: says beside the colours of a space or a profile that vim mode covers the one that is picked,
//! and lets people keep it with one press.

use crate::ui::core_view::{try_use_core, use_core};
use crate::ui::kit::tile::detail_color;
use crate::ui::kit::{CapsuleButton, DiscTone, IconDisc, use_vivid};
use crate::ui::spaces::try_use_space_editing_state;
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::input_state::VimWindowColour;

const PADDING: f32 = 12.0;
const DISC: f32 = 36.0;
const BUTTON_HEIGHT: f32 = 34.0;
const GAP: f32 = 10.0;
/// How tall it is, whichever of the two it says.
pub const VIM_COLOUR_WARNING_HEIGHT: f32 = 2.0 * PADDING + DISC + GAP + BUTTON_HEIGHT;

/// The warning, where there is something to warn of: vim mode is on and colours the window by its modes. It stays once
/// that was changed here, to say so and to take it back.
pub fn use_vim_colour_warning() -> Option<VimColourWarning> {
    let kept_here = try_use_space_editing_state().is_some_and(|spaces| *spaces.vim_colour_kept.read());
    let (vim, by_mode) = try_use_core().map(|core| {
        let model = core.read_slices(crate::ui::core_view::SliceMask::VIM);
        (
            model.vim_mode_enabled,
            model.statusline.window_colour == VimWindowColour::Mode,
        )
    })?;
    (vim && (by_mode || kept_here)).then_some(VimColourWarning { kept: !by_mode })
}

#[derive(Clone, PartialEq)]
pub struct VimColourWarning {
    kept: bool,
}

impl Component for VimColourWarning {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let vivid = use_vivid();
        let kept_here = try_use_space_editing_state().map(|spaces| spaces.vim_colour_kept);
        use_drop(move || {
            if let Some(mut kept_here) = kept_here {
                kept_here.set_if_modified(false);
            }
        });

        let kept = self.kept;
        let (icon, tone, fill, title, detail, action) = if kept {
            (
                "check",
                DiscTone::On,
                vivid.on,
                "Vim mode keeps your colour",
                "Also in Settings, under Vim Mode",
                "Undo",
            )
        } else {
            (
                "warning",
                DiscTone::Busy,
                vivid.busy,
                "Vim mode will hide this colour",
                "You only see it while you pick",
                "Keep my colour",
            )
        };
        let words = |text: &'static str, size: f32| label().text(text).font_size(size).max_lines(1);
        rect()
            .a11y_role(AccessibilityRole::Status)
            .a11y_alt(format!("{title}. {detail}."))
            .width(Size::fill())
            .height(Size::px(VIM_COLOUR_WARNING_HEIGHT))
            .padding(Gaps::new_all(PADDING))
            .spacing(GAP)
            .corner_radius(CornerRadius::new_all(18.0))
            .background(fill.with_alpha(0.26).to_color())
            .border(
                Border::new()
                    .width(1.5)
                    .alignment(BorderAlignment::Inner)
                    .fill(fill.with_alpha(0.9).to_color()),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(DISC))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(11.0)
                    .child(IconDisc::new(icon).size(DISC).tone(tone))
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .spacing(2.0)
                            .child(
                                words(title, 14.0)
                                    .font_weight(FontWeight::SEMI_BOLD)
                                    .color(theme.color(ThemeRole::Text)),
                            )
                            .child(words(detail, 12.5).color(detail_color(&theme))),
                    ),
            )
            .child(
                rect().padding(Gaps::new(0.0, 0.0, 0.0, DISC + 11.0)).child(
                    CapsuleButton::new(action, move |_| {
                        if let Some(mut kept_here) = kept_here {
                            kept_here.set(!kept);
                        }
                        core.invoke_or_log(Command::VimSetWindowColour {
                            colour: if kept {
                                VimWindowColour::Mode
                            } else {
                                VimWindowColour::Space
                            },
                        });
                    })
                    .primary(!kept)
                    .height(BUTTON_HEIGHT),
                ),
            )
    }
}
