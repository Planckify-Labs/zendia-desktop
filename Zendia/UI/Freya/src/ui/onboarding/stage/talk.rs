/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The agent's side panel, as the app draws it: its header, what's said, and the box to ask in.

use skia_safe::{RRect, Rect};

use super::errand::{Line, Panel};
use super::look::{GO, Look};
use super::pen::{Align, Pen, Role, Type, Words, blend, grey, hex, thin};
use super::play::{Act, Pick, Play};

fn at(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_xywh(x, y, w, h)
}

impl Play {
    pub(super) fn paint_panel(&self, pen: &Pen, area: Rect, radius: f32, look: &Look) {
        let Some(panel) = &self.panel else {
            return;
        };
        pen.clipped(area, radius, || {
            pen.faded(panel.life.v(), area, || {
                self.paint_header(pen, area, look);
                let accent = self.agent().map_or([0.51, 0.67, 1.0], |agent| agent.accent);
                let foot = if panel.agent.is_some() {
                    let tall = 122.0;
                    let composer = at(area.left + 10.0, area.bottom - 10.0 - tall, area.width() - 20.0, tall);
                    self.paint_composer(pen, panel, composer, accent, look);
                    composer.top
                } else {
                    area.bottom
                };
                let talk = Rect::new(area.left + 14.0, area.top + 45.0, area.right - 14.0, foot);
                pen.clipped(Rect::new(area.left, talk.top, area.right, talk.bottom), 0.0, || {
                    if panel.agent.is_none() {
                        self.paint_installs(pen, panel, talk, look);
                    } else if panel.lines.is_empty() {
                        self.paint_empty(pen, talk, accent, look);
                    } else {
                        self.paint_talk(pen, panel, talk, accent, look);
                    }
                });
            });
        });
    }

    fn paint_header(&self, pen: &Pen, area: Rect, look: &Look) {
        let y = area.top + 22.0;
        let narrow = self.narrow();
        pen.plate(
            at(area.left, area.top + 43.0, area.width(), 1.0),
            0.0,
            thin(look.ink, 0.13),
        );
        let agent = self.agent();
        let accent = agent.map_or([0.51, 0.67, 1.0], |agent| agent.accent);
        let name = agent.map_or("Agent", |agent| agent.name.as_str());
        let words = Words::new(name, Type::app(13.5, 600), look.ink);
        let mark = if agent.is_some() { 27.0 } else { 6.0 };
        let chip = at(
            area.left + 10.0,
            y - 14.0,
            5.0 + mark + pen.measure(&words).0 + 7.0 + 12.0 + 9.0,
            28.0,
        );
        let [r, g, b] = accent;
        pen.plate(chip, 14.0, [r, g, b, 0.18]);
        pen.edge(chip, 14.0, 1.0, [r, g, b, 0.34]);
        if let Some(agent) = agent {
            let plate = at(chip.left + 5.0, y - 10.0, 20.0, 20.0);
            pen.plate(plate, 10.0, grey(1.0, 1.0));
            pen.mark(&agent.id, plate.with_inset((3.0, 3.0)));
        }
        pen.line(&words, chip.left + 5.0 + mark, y);
        pen.icon("chevron-down", 12.0, chip.right - 15.0, y, look.ink);

        let gap = if narrow { 9.0 } else { 11.0 };
        let mut x = area.right - 12.0;
        let ink = look.ink2;
        for name in ["close", "swap-sides"] {
            pen.icon(name, 16.0, x - 8.0, y, ink);
            x -= 16.0 + gap;
        }
        if !narrow {
            let seg = at(x - 83.0, y - 13.0, 83.0, 26.0);
            pen.plate(seg, 13.0, look.well);
            pen.plate(at(seg.left + 2.0, y - 11.0, 24.0, 22.0), 11.0, thin(GO, 0.48));
            pen.icon("float", 16.0, seg.left + 14.0, y, look.ink);
            pen.icon("panel-right", 16.0, seg.left + 43.0, y, ink);
            pen.icon("panel-beside", 16.0, seg.left + 68.0, y, ink);
            x = seg.left - gap;
        }
        pen.plate(at(x - 1.0, y - 7.0, 1.0, 14.0), 0.0, thin(ink, 0.3));
        x -= 1.0 + gap;
        for name in ["web-chat", "add", "agents"] {
            pen.icon(name, 16.0, x - 8.0, y, ink);
            x -= 16.0 + gap;
        }
    }

    fn paint_composer(&self, pen: &Pen, panel: &Panel, area: Rect, accent: [f32; 3], look: &Look) {
        pen.plate(area, 20.0, look.well);
        pen.edge(area, 20.0, 1.0, thin(look.ink, 0.26));
        let left = area.left + 14.0;
        let right = area.right - 9.0;
        let mut y = area.top + 9.0;
        pen.icon("globe", 12.0, left + 6.0, y + 8.7, look.ink2);
        pen.line(
            &Words::new("Lisbon to Porto", Type::app(12.0, 500), look.ink2),
            left + 17.0,
            y + 8.7,
        );
        y += 17.0;
        let name = self.agent().map_or("it", |agent| agent.name.as_str());
        let hint = format!("Ask {name} about this tab, or @ another");
        let line = at(left, y, right - left, 32.0);
        let ty = Type::app(14.5, 400);
        let about = format!("Ask {name}");
        self.paint_field(
            pen,
            &panel.ask,
            Act::AskField,
            &about,
            (&hint, look.ink2),
            ty,
            line,
            look.ink,
        );
        y += 32.0;
        let middle = y + 17.0;
        pen.icon("attach", 16.0, left + 8.0, middle, look.ink);
        pen.icon("capture-region", 16.0, left + 37.0, middle, look.ink);

        let ready = panel.busy || !panel.ask.text.trim().is_empty();
        let on = pen.ease("send", if ready { 1.0 } else { 0.0 }, 0.2);
        let [r, g, b] = accent;
        let up = at(right - 34.0, y, 34.0, 34.0);
        pen.plate(up, 17.0, blend(look.well, [r, g, b, 1.0], on));
        let bright = 0.3 * r + 0.59 * g + 0.11 * b > 0.42;
        let over = if bright { hex(0x1b1108) } else { grey(1.0, 1.0) };
        let icon = if panel.busy { "stop" } else { "arrow-up" };
        pen.icon(icon, 16.0, up.center_x(), up.center_y(), blend(look.ink, over, on));
        if !panel.busy {
            pen.hit(Act::Send, up.with_outset((5.0, 5.0)), 22.0, "Send", Role::Button);
        }
        let mut x = up.left - 12.0;
        pen.icon("dictation", 16.0, x - 8.0, middle, look.ink);
        x -= 29.0;
        pen.plate(at(x - 32.0, middle - 16.0, 32.0, 32.0), 16.0, look.well);
        pen.icon("sparkles", 16.0, x - 16.0, middle, look.ink);
        x -= 45.0;
        let words = Words::new("Default", Type::app(13.5, 500), look.ink).align(Align::Right);
        let wide = pen.line(&words, x, middle);
        if let Some(agent) = self.agent() {
            pen.mark(&agent.id, at(x - wide - 6.0 - 16.0, middle - 8.0, 16.0, 16.0));
        }
        y += 34.0;
        pen.line(
            &Words::new("Enter send", Type::app(11.5, 400), look.ink2),
            left,
            y + 13.0,
        );
    }

    fn paint_empty(&self, pen: &Pen, talk: Rect, accent: [f32; 3], look: &Look) {
        let Some(agent) = self.agent() else {
            return;
        };
        let narrow = self.narrow();
        let size = if self.h <= 660.0 {
            40.0
        } else if narrow {
            42.0
        } else {
            50.0
        };
        let wide = talk.width().min(300.0);
        let title = Words::new(
            format!("Ask {} about this tab", agent.name),
            Type::app(15.5, 600),
            look.ink,
        )
        .wide(wide)
        .align(Align::Middle)
        .even();
        let about = Words::new(
            "It reads the page, clicks, types and moves between pages for you, and asks before anything you have to allow.",
            Type::app(14.0, 400).lead(20.7),
            look.ink2,
        )
        .wide(wide)
        .align(Align::Middle);
        let below = if narrow { 0.0 } else { 6.0 + pen.measure(&about).1 };
        let tall = size + 14.0 + pen.measure(&title).1 + below;
        let x = talk.center_x();
        let mut y = (talk.center_y() - tall / 2.0).max(talk.top + 8.0);
        let plate = at(x - size / 2.0, y, size, size);
        let [r, g, b] = accent;
        pen.shadow(plate.with_inset((5.0, 5.0)), size / 2.0, 6.0, 12.0, [r, g, b, 0.6]);
        pen.plate(plate.with_outset((1.0, 1.0)), size / 2.0 + 1.0, [r, g, b, 0.4]);
        pen.plate(plate, size / 2.0, grey(1.0, 1.0));
        pen.mark(&agent.id, plate.with_inset((size * 0.22, size * 0.22)));
        y += size + 14.0;
        y += pen.centred(&title, x, y);
        if !narrow {
            pen.centred(&about, x, y + 6.0);
        }
    }

    fn paint_talk(&self, pen: &Pen, panel: &Panel, talk: Rect, accent: [f32; 3], look: &Look) {
        let wide = talk.width();
        let [r, g, b] = accent;
        let said = |line: &Line| -> (Words, f32) {
            match line {
                Line::Mine(text) => {
                    let words =
                        Words::new(text.clone(), Type::app(14.0, 400).lead(19.6), look.ink).wide(wide * 0.82 - 26.0);
                    let tall = pen.measure(&words).1 + 16.0;
                    (words, tall)
                }
                Line::Doing(text) => (Words::new(text.clone(), Type::app(14.0, 500), look.ink), 38.0),
                Line::Did(steps) => {
                    let words = Words::new(format!("{} steps", steps.len()), Type::app(14.0, 500), look.ink);
                    let open = if panel.open_steps {
                        steps.len() as f32 * 29.0
                    } else {
                        0.0
                    };
                    (words, 30.0 + open)
                }
                Line::Told(text) => {
                    let words = Words::new(text.clone(), Type::app(15.0, 500).lead(22.5), look.ink).wide(wide);
                    let tall = pen.measure(&words).1;
                    (words, tall)
                }
            }
        };
        let laid: Vec<(Words, f32)> = panel.lines.iter().map(|(line, _)| said(line)).collect();
        let whole = laid.iter().map(|(_, tall)| tall + 10.0).sum::<f32>() + 10.0;
        // The newest stays in view.
        let up = pen.ease("talk", (whole - talk.height()).max(0.0), 0.2);
        let mut y = talk.top + 14.0 - up;
        for ((line, life), (words, tall)) in panel.lines.iter().zip(&laid) {
            let row = at(talk.left, y, wide, *tall);
            pen.faded(life.v(), row.with_outset((4.0, 4.0)), || match line {
                Line::Mine(_) => {
                    let long = pen.measure(words).0 + 26.0;
                    let bubble = at(row.right - long, row.top, long, *tall);
                    let round = RRect::new_rect_radii(
                        bubble,
                        &[
                            (14.0, 14.0).into(),
                            (14.0, 14.0).into(),
                            (4.0, 4.0).into(),
                            (14.0, 14.0).into(),
                        ],
                    );
                    pen.canvas.draw_rrect(round, &Pen::paint(thin(look.line, 0.24)));
                    pen.write(words, bubble.left + 13.0, bubble.top + 8.0);
                }
                Line::Doing(_) => {
                    pen.plate(row, 12.0, [r, g, b, 0.16]);
                    pen.edge(row, 12.0, 1.0, [r, g, b, 0.32]);
                    if let Some(agent) = self.agent() {
                        pen.mark(&agent.id, at(row.left + 12.0, row.center_y() - 8.0, 16.0, 16.0));
                    }
                    pen.line(words, row.left + 38.0, row.center_y());
                }
                Line::Did(steps) => {
                    let long = pen.measure(words).0;
                    let pill = at(row.left, row.top, 6.0 + 18.0 + 7.0 + long + 7.0 + 13.0 + 9.0, 30.0);
                    pen.edge(pill, 15.0, 1.0, thin(look.ink, 0.24));
                    pen.circle(pill.left + 15.0, pill.center_y(), 9.0, thin(look.line, 0.36));
                    pen.icon("check", 12.0, pill.left + 15.0, pill.center_y(), look.ink);
                    pen.line(words, pill.left + 31.0, pill.center_y());
                    let icon = if panel.open_steps {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    };
                    pen.icon(icon, 12.0, pill.right - 15.5, pill.center_y(), look.ink);
                    pen.hit(
                        Act::Steps,
                        pill,
                        15.0,
                        format!("{} steps", steps.len()),
                        Role::Toggle(panel.open_steps),
                    );
                    if panel.open_steps {
                        for (index, step) in steps.iter().enumerate() {
                            let y = pill.bottom + 8.0 + index as f32 * 29.0 + 10.0;
                            pen.line(
                                &Words::new(step.clone(), Type::app(14.0, 400), look.ink2),
                                row.left + 15.0,
                                y,
                            );
                        }
                    }
                }
                Line::Told(_) => {
                    pen.write(words, row.left, row.top);
                }
            });
            y += tall + 10.0;
        }
    }

    /// No agent here yet: how to get one.
    fn paint_installs(&self, pen: &Pen, panel: &Panel, talk: Rect, look: &Look) {
        let text = Words::new(
            "No coding agent found on this computer. Zendia works with the one you already use: install one, then look again.",
            Type::app(14.0, 400).lead(21.0),
            look.ink,
        )
        .wide(talk.width());
        let top = talk.top + 14.0;
        let mut y = top + pen.write(&text, talk.left, top).1 + 10.0;
        // As many as leave room for the button.
        let room = talk.bottom - 14.0 - 44.0 - 10.0 - y;
        let gets = self
            .facts
            .agents
            .iter()
            .enumerate()
            .filter(|(_, agent)| !agent.get.is_empty());
        for (index, agent) in gets.take((room / 46.0).max(0.0) as usize) {
            let row = at(talk.left - 8.0, y, talk.width() + 16.0, 44.0);
            let act = Act::CopyFor(index);
            let hot = pen.ease(("get", index), if self.hot(&act) { 1.0 } else { 0.0 }, 0.12);
            pen.plate(row, 12.0, thin(look.well, hot));
            let plate = at(row.left + 8.0, row.center_y() - 11.0, 22.0, 22.0);
            pen.plate(plate, 7.0, grey(1.0, 1.0));
            pen.mark(&agent.id, plate.with_inset((4.0, 4.0)));
            let name = Words::new(agent.name.clone(), Type::app(13.5, 600), look.ink);
            pen.line(&name, row.left + 39.0, row.center_y());
            let x = row.left + 39.0 + 101.0;
            if panel.copied == Some(index) {
                pen.icon("check", 16.0, x + 8.0, row.center_y(), look.ink);
                pen.line(
                    &Words::new("Copied", Type::app(13.5, 500), look.ink),
                    x + 24.0,
                    row.center_y(),
                );
            } else {
                let get = Words::new(agent.get.clone(), Type::mono(12.5, 500), look.ink2);
                pen.fading(&get, x, row.center_y(), row.right - 8.0 - x);
            }
            pen.hit(
                act,
                row,
                12.0,
                format!("Copy the command for {}", agent.name),
                Role::Button,
            );
            y += 46.0;
        }
        let pick = Pick {
            main: true,
            ..Pick::new(
                if self.facts.looking { "Looking…" } else { "Look again" },
                Act::LookAgain,
            )
        };
        let wide = self.pick_wide(&pick);
        self.button(pen, &pick, at(talk.left, y + 8.0, wide, 44.0), look);
    }
}
