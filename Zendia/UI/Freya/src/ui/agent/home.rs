/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What the agent and Agents panels show before there is anything to show: a card with the agents' faces and what they
//! do ([`AgentHero`]), over control tiles that start something ([`PagePrompts`], [`StartAgentTiles`]).

use crate::ui::agent::{AgentAvatarOrbit, agent_badge_emblem, agent_badge_emblem_with_glow};
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::{ControlTile, KitTooltip, TILE_GAP, Tile, focus_ring_border, use_interactive_feedback};
use crate::ui::liquid_glass::{Corners, SoftScroll};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::model::AgentId;

/// The card's corners: concentric with the panel's.
const HERO_RADIUS: f32 = 22.0;
const FACE: f32 = 36.0;
const FRONT_FACE: f32 = 50.0;
/// How far one face lies over the next.
const FACE_OVERLAP: f32 = 9.0;
/// Room round what a [`HomeStage`] holds.
const STAGE_EDGE: f32 = 10.0;
/// Faces on each side of the one in front.
const FACES_BESIDE: usize = 2;

/// An agent's face on the card.
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    pub id: AgentId,
    pub name: String,
}

/// The faces before and after the one in front.
fn sides(others: &[Face]) -> (Vec<Face>, Vec<Face>) {
    let shown = &others[..others.len().min(2 * FACES_BESIDE)];
    let (after, before): (Vec<_>, Vec<_>) = shown.iter().cloned().enumerate().partition(|(index, _)| index % 2 == 0);
    let strip = |faces: Vec<(usize, Face)>| faces.into_iter().map(|(_, face)| face).collect::<Vec<_>>();
    let mut before = strip(before);
    before.reverse();
    (before, strip(after))
}

/// The card: the agents' faces, a title and what they do. With one in front, pressing another switches to it.
#[derive(Clone, PartialEq)]
pub struct AgentHero {
    pub title: String,
    pub text: String,
    /// The agent in front, with its colour.
    pub front: Option<(Face, Color)>,
    pub others: Vec<Face>,
    pub on_pick: EventHandler<AgentId>,
    pub static_snapshot: bool,
}

impl Component for AgentHero {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let face = |face: Face, index: usize, first: bool| {
            HeroFace {
                on_pick: self.on_pick.clone(),
                lead: if first { 0.0 } else { -FACE_OVERLAP },
                key: DiffKey::from(&("hero-face", index, face.id.0.clone())),
                face,
            }
            .into_element()
        };
        let mut faces = rect()
            .height(Size::px(FRONT_FACE + 6.0))
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center());
        match &self.front {
            Some((front, colour)) => {
                let (before, after) = sides(&self.others);
                let lead = if before.is_empty() { 0.0 } else { -FACE_OVERLAP };
                let count = before.len();
                for (index, other) in before.into_iter().enumerate() {
                    faces = faces.child(face(other, index, index == 0));
                }
                let glow = Color::from_argb(96, colour.r(), colour.g(), colour.b());
                faces = faces.child(
                    rect()
                        .key(("hero-front", front.id.0.clone()))
                        // Over the faces beside it: siblings have no paint order of their own.
                        .layer(Layer::Relative(4))
                        .margin(Gaps::new(0.0, 0.0, 0.0, lead))
                        .width(Size::px(FRONT_FACE))
                        .height(Size::px(FRONT_FACE))
                        .center()
                        .child(rect().position(Position::new_absolute().top(-14.0).left(-14.0)).child(
                            AgentAvatarOrbit::ambient(*colour, FRONT_FACE + 28.0).static_snapshot(self.static_snapshot),
                        ))
                        .child(agent_badge_emblem_with_glow(
                            &front.id.0,
                            FRONT_FACE,
                            30.0,
                            999.0,
                            Some(glow),
                        )),
                );
                for (index, other) in after.into_iter().enumerate() {
                    faces = faces.child(face(other, count + index, false));
                }
            }
            None => {
                for (index, other) in self.others.iter().take(5).enumerate() {
                    faces = faces.child(face(other.clone(), index, index == 0));
                }
            }
        }
        Tile::new()
            .radius(HERO_RADIUS)
            .padding(Gaps::new(20.0, 22.0, 20.0, 22.0))
            .spacing(6.0)
            .child(
                rect()
                    .width(Size::fill())
                    .cross_align(Alignment::center())
                    .padding(Gaps::new(0.0, 0.0, 6.0, 0.0))
                    .child(faces),
            )
            .child(
                label()
                    .width(Size::fill())
                    .text(self.title.clone())
                    .font_size(17.0)
                    .font_weight(FontWeight::BOLD)
                    .text_align(TextAlign::Center)
                    .color(theme.color(ThemeRole::Text)),
            )
            .child(
                label()
                    .width(Size::fill())
                    .text(self.text.clone())
                    .font_size(13.0)
                    .line_height(1.42)
                    .text_align(TextAlign::Center)
                    .color(theme.color(ThemeRole::TextMuted)),
            )
    }
}

/// One face beside the front one.
#[derive(Clone, PartialEq)]
struct HeroFace {
    face: Face,
    lead: f32,
    on_pick: EventHandler<AgentId>,
    key: DiffKey,
}

impl KeyExt for HeroFace {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for HeroFace {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let id = self.face.id.clone();
        let on_pick = self.on_pick.clone();
        rect().margin(Gaps::new(0.0, 0.0, 0.0, self.lead)).child(
            KitTooltip::new(self.face.name.clone()).child(
                liquid.attach(
                    rect()
                        .child(liquid.lift(Corners::Capsule))
                        .a11y_id(a11y_id)
                        .a11y_focusable(true)
                        .a11y_role(AccessibilityRole::Button)
                        .a11y_alt(self.face.name.clone())
                        .width(Size::px(FACE))
                        .height(Size::px(FACE))
                        .corner_radius(CornerRadius::new_all(FACE / 2.0))
                        .border(focus_ring_border(focus() == Focus::Keyboard, &theme, Border::new()))
                        .scale(1.0 + 0.08 * feedback.hover_progress())
                        .center()
                        .cursor(CursorIcon::Pointer)
                        .on_pointer_over(feedback.on_pointer_over())
                        .on_pointer_out(feedback.on_pointer_out())
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            on_pick.call(id.clone());
                        })
                        .child(agent_badge_emblem(&self.face.id.0, FACE - 2.0, 20.0, 999.0, false)),
                    Some(feedback),
                ),
            ),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// The things most often asked about a page, each sent as soon as its tile is pressed.
#[derive(Clone, PartialEq)]
pub struct PagePrompts {
    /// The name of the language to translate into.
    pub language: String,
    pub enabled: bool,
    pub on_ask: EventHandler<String>,
}

impl Component for PagePrompts {
    fn render(&self) -> impl IntoElement {
        let asks = [
            (
                "text-layout",
                "Summarize",
                "This page".to_string(),
                "Summarize this page in a few short bullet points.".to_string(),
            ),
            (
                "sparkles",
                "Key points",
                "And what to do".to_string(),
                "List the key points of this page, and anything it asks me to do.".to_string(),
            ),
            (
                "translate",
                "Translate",
                format!("To {}", self.language),
                format!("Translate this page into {}.", self.language),
            ),
        ];
        rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .spacing(TILE_GAP)
            .children(asks.into_iter().map(|(icon, title, value, prompt)| {
                let on_ask = self.on_ask.clone();
                ControlTile::new(icon, title, value)
                    .stacked()
                    .disabled(!self.enabled)
                    .on_press(move |()| on_ask.call(prompt.clone()))
                    .key(icon)
                    .into_element()
            }))
    }
}

/// An agent one can start.
#[derive(Clone, Debug, PartialEq)]
pub struct Startable {
    pub face: Face,
    pub installed: bool,
    /// Its state in words: that it is the default, or how to install it.
    pub state: String,
}

/// A tile for each agent, which starts it.
#[derive(Clone, PartialEq)]
pub struct StartAgentTiles {
    pub agents: Vec<Startable>,
    pub on_start: EventHandler<AgentId>,
}

impl Component for StartAgentTiles {
    fn render(&self) -> impl IntoElement {
        rect()
            .width(Size::fill())
            .spacing(TILE_GAP)
            .children(self.agents.iter().map(|agent| {
                let tile = ControlTile::new("agent", agent.face.name.clone(), agent.state.clone())
                    .picture(agent_badge_emblem(&agent.face.id.0, 34.0, 21.0, 999.0, false))
                    .width(Size::fill())
                    .key(agent.face.id.0.clone());
                // One to install does nothing when pressed, but is not dimmed: its command is there to be read.
                if agent.installed {
                    let on_start = self.on_start.clone();
                    let id = agent.face.id.clone();
                    tile.on_press(move |()| on_start.call(id.clone())).into_element()
                } else {
                    tile.into_element()
                }
            }))
    }
}

/// `inside` in the middle of the room it has, scrolling when that is too little.
#[derive(Clone, PartialEq)]
pub struct HomeStage {
    pub inside: Element,
}

/// The room above `content` that puts it in the middle of `room`, or the edge when it does not fit.
fn space_above(room: f32, content: f32) -> f32 {
    ((room - content) / 2.0).floor().max(STAGE_EDGE)
}

impl Component for HomeStage {
    fn render(&self) -> impl IntoElement {
        let mut room = use_state(|| 0.0f32);
        let mut content = use_state(|| 0.0f32);
        let controller = use_scroll_controller(ScrollConfig::default);
        // Measured rather than centred by the layout: with only a least height, that also moves content that is
        // taller than the room, past its end.
        let above = space_above(*room.read(), *content.read());
        rect()
            .width(Size::fill())
            .height(Size::flex(1.0))
            .on_sized(move |e: Event<SizedEventData>| room.set_if_modified(e.area.height()))
            .child(SoftScroll {
                controller,
                inside: ScrollView::new_controlled(controller)
                    .width(Size::fill())
                    .height(Size::fill())
                    .show_scrollbar(false)
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(above, STAGE_EDGE, STAGE_EDGE, STAGE_EDGE))
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .on_sized(move |e: Event<SizedEventData>| content.set_if_modified(e.area.height()))
                                    .child(self.inside.clone()),
                            ),
                    )
                    .into_element(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_is_centred_only_while_it_fits() {
        assert_eq!(space_above(500.0, 300.0), 100.0);
        assert_eq!(space_above(500.0, 495.0), STAGE_EDGE);
        assert_eq!(space_above(300.0, 600.0), STAGE_EDGE);
    }

    #[test]
    fn faces_spread_to_both_sides_of_the_front_one() {
        let faces: Vec<Face> = (0..6)
            .map(|n| Face {
                id: AgentId::new(n.to_string()),
                name: String::new(),
            })
            .collect();
        let ids = |faces: Vec<Face>| faces.into_iter().map(|face| face.id.0).collect::<Vec<_>>();
        let (before, after) = sides(&faces);
        assert_eq!(
            (ids(before), ids(after)),
            (vec!["3".into(), "1".into()], vec!["0".to_string(), "2".into()])
        );
        let (before, after) = sides(&faces[..1]);
        assert_eq!((ids(before), ids(after)), (vec![], vec!["0".to_string()]));
    }
}
