/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The headers and footers of a printout in scripts that a PDF's own fonts lack, as the shapes of their letters.

use skia_safe::textlayout::{FontCollection, ParagraphBuilder, ParagraphStyle, TextAlign, TextDirection, TextStyle};
use skia_safe::{FontMgr, Path, PathVerb, Point};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use zendia_browser_core::print::{OutlinedLetter, OutlinedText};

/// The size letters are outlined at. A PDF font measures in thousandths too.
const SIZE: f32 = 1000.0;

/// Lays `text` out on one line, with the fonts of the system that have its letters.
pub fn outlined(text: &str) -> Option<OutlinedText> {
    thread_local! {
        static FONTS: FontCollection = {
            let mut fonts = FontCollection::new();
            fonts.set_default_font_manager(FontMgr::default(), None);
            fonts
        };
    }
    let mut style = TextStyle::new();
    style.set_font_size(SIZE);
    style.set_font_families(&["Helvetica", "Arial", "Noto Sans", "sans-serif"]);
    let mut paragraph_style = ParagraphStyle::new();
    paragraph_style.set_text_style(&style);
    paragraph_style.set_max_lines(1);
    paragraph_style.set_text_align(TextAlign::Left);
    if starts_from_the_right(text) {
        paragraph_style.set_text_direction(TextDirection::RTL);
    }
    let mut builder = FONTS.with(|fonts| ParagraphBuilder::new(&paragraph_style, fonts.clone()));
    builder.push_style(&style);
    builder.add_text(text);
    let mut paragraph = builder.build();
    // Wide enough for any title, without the rounding of a limitless line.
    paragraph.layout(SIZE * (text.len() + 1) as f32 * 4.0);

    // Glyphs that share a start in the text are drawn as one letter.
    let mut starts = BTreeSet::from([text.len()]);
    let mut letters: Vec<(usize, OutlinedLetter)> = Vec::new();
    paragraph.visit(|_, run| {
        let Some(run) = run else {
            return;
        };
        let origin = run.origin();
        for (index, ((glyph, position), start)) in run
            .glyphs()
            .iter()
            .zip(run.positions())
            .zip(run.utf8_starts())
            .enumerate()
        {
            let x = f64::from(origin.x + position.x);
            let start = *start as usize;
            starts.insert(start);
            if index == 0 || letters.last().is_none_or(|(known, _)| *known != start) {
                if index > 0
                    && let Some((_, before)) = letters.last_mut()
                {
                    before.advance = x - before.x;
                }
                letters.push((
                    start,
                    OutlinedLetter {
                        text: String::new(),
                        x,
                        advance: 0.0,
                        path: String::new(),
                        bounds: [0.0; 4],
                    },
                ));
            }
            let Some((_, letter)) = letters.last_mut() else {
                continue;
            };
            if let Some(path) = run.font().get_path(*glyph) {
                draw(letter, &path, x - letter.x, f64::from(position.y));
            }
        }
        if let Some((_, last)) = letters.last_mut() {
            // NB: What Skia calls a run's advance is where it ends on the line.
            last.advance = f64::from(run.advance_x()) - last.x;
        }
    });

    let letters: Vec<OutlinedLetter> = letters
        .into_iter()
        .map(|(start, mut letter)| {
            let end = starts.range(start + 1..).next().copied().unwrap_or(text.len());
            letter.text = text.get(start..end).unwrap_or_default().to_string();
            letter
        })
        .collect();
    let width = letters
        .iter()
        .map(|letter| letter.x + letter.advance)
        .fold(0.0, f64::max);
    (!letters.is_empty()).then_some(OutlinedText {
        width: width / f64::from(SIZE),
        letters,
    })
}

/// Whether the first letter that has a direction is of a script that is written from the right.
fn starts_from_the_right(text: &str) -> bool {
    text.chars()
        .find(|c| c.is_alphabetic())
        .is_some_and(|c| matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefc}' | '\u{10800}'..='\u{10fff}' | '\u{1e800}'..='\u{1efff}'))
}

/// Adds a glyph to a letter, `x` right of its start and `y` below the baseline, as PDF path operators.
fn draw(letter: &mut OutlinedLetter, path: &Path, x: f64, y: f64) {
    if path.is_empty() {
        return;
    }
    let bounds = path.compute_tight_bounds();
    let bounds = [
        x + f64::from(bounds.left),
        -y - f64::from(bounds.bottom),
        x + f64::from(bounds.right),
        -y - f64::from(bounds.top),
    ];
    let around = letter.bounds;
    letter.bounds = if letter.path.is_empty() {
        bounds
    } else {
        [
            around[0].min(bounds[0]),
            around[1].min(bounds[1]),
            around[2].max(bounds[2]),
            around[3].max(bounds[3]),
        ]
    };
    let out = &mut letter.path;
    let mut write = |points: &[Point], operator: &str| {
        for point in points {
            let _ = write!(out, "{:.1} {:.1} ", x + f64::from(point.x), -y - f64::from(point.y));
        }
        let _ = write!(out, "{operator} ");
    };
    // PDF has only cubic curves.
    let raised = |from: Point, through: Point, to: Point, weight: f32| {
        let towards = |end: Point| end + (through - end) * weight;
        [towards(from), towards(to), to]
    };
    for part in path.iter() {
        let points = part.points();
        match part.verb() {
            PathVerb::Move => write(&points[..1], "m"),
            PathVerb::Line => write(&points[1..2], "l"),
            PathVerb::Quad => write(&raised(points[0], points[1], points[2], 2.0 / 3.0), "c"),
            PathVerb::Conic => {
                let weight = part.conic_weight();
                let weight = 4.0 * weight / (3.0 * (1.0 + weight));
                write(&raised(points[0], points[1], points[2], weight), "c");
            }
            PathVerb::Cubic => write(&points[1..4], "c"),
            PathVerb::Close => write(&[], "h"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> (OutlinedText, Vec<String>) {
        let outlined = outlined(text).unwrap();
        let letters = outlined.letters.iter().map(|letter| letter.text.clone()).collect();
        (outlined, letters)
    }

    #[test]
    fn letters_go_from_left_to_right_with_their_text() {
        let (japanese, letters) = read("日本 a");
        assert_eq!(letters, ["日", "本", " ", "a"]);
        assert!(japanese.letters.windows(2).all(|pair| pair[0].x < pair[1].x));
        assert!(japanese.letters.iter().all(|letter| letter.advance > 0.0));
        assert!(japanese.letters[2].path.is_empty());
        let mut end = 0.0;
        for letter in &japanese.letters {
            assert!((letter.x - end).abs() < 1.0, "each starts where the one before it ends");
            end = letter.x + letter.advance;
        }
        assert!((japanese.width * 1000.0 - end).abs() < 1.0);

        let (arabic, letters) = read("سلم");
        assert_eq!(letters, ["م", "ل", "س"], "the first letter is on the right");
        assert!(arabic.letters[0].x < 1.0 && arabic.width < 3.0, "{arabic:?}");
        assert!(arabic.letters.windows(2).all(|pair| pair[0].x < pair[1].x));
    }

    #[test]
    fn marks_keep_their_place_in_the_text() {
        let (thai, letters) = read("ที่");
        assert_eq!(letters.concat(), "ที่");
        assert!(thai.width < 1.0, "marks take no room: {}", thai.width);
        let (_, letters) = read("क्षि a");
        assert_eq!(letters.concat().chars().count(), "क्षि a".chars().count(), "{letters:?}");
    }
}
