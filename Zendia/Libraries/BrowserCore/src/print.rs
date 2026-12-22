/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Printing (`page.print`, `window.print()`): the print dialog's settings, the page geometry they give, how a
//! rendered page is cut into sheets, and the PDF that is saved or sent to a printer.
//!
//! The settings and their defaults follow the old Zendia's (Firefox's) print dialog: paper size, orientation, pages,
//! copies, scale, margins, "Print backgrounds" (off) and "Print headers and footers" (on: the title and the address
//! above, the page number and the date below), and "Simplify page" for pages Reader View can show.

use crate::pdf_import::{ImportedPages, PdfDocument, packed_stream};
use crate::pdf_tab::PdfTabDocument;
use std::fmt::Write as _;
use std::io::Write as _;

/// CSS pixels per inch, and PDF points per inch.
const CSS_PX_PER_INCH: f64 = 96.0;
const POINTS_PER_INCH: f64 = 72.0;
const MM_PER_INCH: f64 = 25.4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PaperSize {
    #[default]
    A4,
    Letter,
    Legal,
    A3,
    A5,
    Tabloid,
}

impl PaperSize {
    pub const ALL: [PaperSize; 6] = [Self::A4, Self::Letter, Self::Legal, Self::A3, Self::A5, Self::Tabloid];

    /// Width and height in millimetres, portrait.
    pub fn millimetres(self) -> (f64, f64) {
        match self {
            Self::A4 => (210.0, 297.0),
            Self::Letter => (215.9, 279.4),
            Self::Legal => (215.9, 355.6),
            Self::A3 => (297.0, 420.0),
            Self::A5 => (148.0, 210.0),
            Self::Tabloid => (279.4, 431.8),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::A4 => "A4",
            Self::Letter => "US Letter",
            Self::Legal => "US Legal",
            Self::A3 => "A3",
            Self::A5 => "A5",
            Self::Tabloid => "Tabloid",
        }
    }

    /// The name CUPS knows the paper by (`lp -o media=`).
    pub fn cups_media(self) -> &'static str {
        match self {
            Self::A4 => "A4",
            Self::Letter => "Letter",
            Self::Legal => "Legal",
            Self::A3 => "A3",
            Self::A5 => "A5",
            Self::Tabloid => "Tabloid",
        }
    }

    /// The number Windows knows the paper by (`DEVMODEW::dmPaperSize`).
    pub fn windows_paper(self) -> i16 {
        match self {
            Self::Letter => 1,
            Self::Tabloid => 3,
            Self::Legal => 5,
            Self::A3 => 8,
            Self::A4 => 9,
            Self::A5 => 11,
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|size| size.cups_media().eq_ignore_ascii_case(raw) || size.label().eq_ignore_ascii_case(raw))
    }

    /// The paper of the user's locale, as Firefox picks it: Letter where it is used, A4 elsewhere.
    pub fn for_locale(locale: &str) -> Self {
        let region = locale
            .split(['_', '-', '.'])
            .nth(1)
            .unwrap_or_default()
            .to_ascii_uppercase();
        if matches!(
            region.as_str(),
            "US" | "CA" | "MX" | "PH" | "CL" | "CO" | "VE" | "GT" | "PR"
        ) {
            Self::Letter
        } else {
            Self::A4
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Orientation {
    #[default]
    Portrait,
    Landscape,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Margins {
    /// Half an inch on each side, as Firefox's default.
    #[default]
    Default,
    /// A quarter inch.
    Minimum,
    None,
    /// The settings' `custom_margins` (top, right, bottom, left).
    Custom,
}

impl Margins {
    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Minimum => "Minimum",
            Self::None => "None",
            Self::Custom => "Custom",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Minimum => "minimum",
            Self::None => "none",
            Self::Custom => "custom",
        }
    }
}

/// Which sheets print (Firefox's Pages).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PageSet {
    #[default]
    All,
    Odd,
    Even,
    /// The page the user was reading.
    Current,
    /// The settings' `pages` ("1-3, 5").
    Custom,
}

impl PageSet {
    pub const ALL: [PageSet; 5] = [Self::All, Self::Odd, Self::Even, Self::Current, Self::Custom];

    pub fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Odd => "odd",
            Self::Even => "even",
            Self::Current => "current",
            Self::Custom => "custom",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Odd => "Odd pages only",
            Self::Even => "Even pages only",
            Self::Current => "Current page",
            Self::Custom => "Custom",
        }
    }
}

/// Printing on both sides of the paper (printers that can).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TwoSided {
    #[default]
    Off,
    LongEdge,
    ShortEdge,
}

impl TwoSided {
    pub fn key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::LongEdge => "long",
            Self::ShortEdge => "short",
        }
    }

    /// CUPS's `sides` option.
    pub fn cups_sides(self) -> &'static str {
        match self {
            Self::Off => "one-sided",
            Self::LongEdge => "two-sided-long-edge",
            Self::ShortEdge => "two-sided-short-edge",
        }
    }
}

/// Pages per sheet Firefox offers.
pub const PAGES_PER_SHEET: [u32; 6] = [1, 2, 4, 6, 9, 16];

/// Where the printout goes.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Destination {
    #[default]
    SaveAsPdf,
    /// A CUPS printer, by name.
    Printer(String),
}

/// What the print dialog is set to.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PrintSettings {
    pub destination: Destination,
    pub copies: u32,
    pub paper: PaperSize,
    pub orientation: Orientation,
    pub page_set: PageSet,
    /// The custom range, "1-3, 5".
    pub pages: String,
    /// Percent of the page's size (Firefox's "Scale"), 10 to 200.
    pub scale: u32,
    pub margins: Margins,
    pub backgrounds: bool,
    pub headers_footers: bool,
    /// The page as Reader View simplifies it.
    pub simplify: bool,
    /// Colour, or black and white.
    pub color: bool,
    pub pages_per_sheet: u32,
    pub two_sided: TwoSided,
    /// Top, right, bottom and left in tenths of a millimetre, for `Margins::Custom`.
    pub custom_margins: [u32; 4],
    /// Only what is selected on the page.
    pub selection_only: bool,
}

impl Default for PrintSettings {
    fn default() -> Self {
        Self {
            destination: Destination::SaveAsPdf,
            copies: 1,
            paper: PaperSize::A4,
            orientation: Orientation::Portrait,
            page_set: PageSet::All,
            pages: String::new(),
            scale: 100,
            margins: Margins::Default,
            backgrounds: false,
            headers_footers: true,
            simplify: false,
            color: true,
            pages_per_sheet: 1,
            two_sided: TwoSided::Off,
            custom_margins: [127; 4],
            selection_only: false,
        }
    }
}

/// The size of a sheet and of what is printed on it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageGeometry {
    /// The sheet in PDF points.
    pub page_width_pt: f64,
    pub page_height_pt: f64,
    /// Top, right, bottom and left.
    pub margins_pt: [f64; 4],
    /// The printable area in the page's CSS pixels (at the chosen scale): the width the page is laid out at, and
    /// the height of each sheet's slice of it.
    pub content_width_css: f64,
    pub content_height_css: f64,
}

impl PrintSettings {
    pub fn geometry(&self) -> PageGeometry {
        let (mut width_mm, mut height_mm) = self.paper.millimetres();
        if self.orientation == Orientation::Landscape {
            std::mem::swap(&mut width_mm, &mut height_mm);
        }
        let margins_mm = self.margins_mm();
        let scale = f64::from(self.scale.clamp(10, 200)) / 100.0;
        let css = |mm: f64| mm / MM_PER_INCH * CSS_PX_PER_INCH / scale;
        let pt = |mm: f64| mm / MM_PER_INCH * POINTS_PER_INCH;
        let [top, right, bottom, left] = margins_mm;
        PageGeometry {
            page_width_pt: pt(width_mm),
            page_height_pt: pt(height_mm),
            margins_pt: margins_mm.map(pt),
            content_width_css: css((width_mm - left - right).max(20.0)).floor(),
            content_height_css: css((height_mm - top - bottom).max(20.0)).floor(),
        }
    }

    /// Top, right, bottom and left margins in millimetres.
    pub fn margins_mm(&self) -> [f64; 4] {
        match self.margins {
            Margins::Default => [12.7; 4],
            Margins::Minimum => [6.35; 4],
            Margins::None => [0.0; 4],
            Margins::Custom => self
                .custom_margins
                .map(|tenths| (f64::from(tenths) / 10.0).clamp(0.0, 80.0)),
        }
    }

    /// The sheets that print among `count`, 0-based; `current` is the page the user was reading.
    pub fn chosen_pages(&self, count: usize, current: usize) -> Result<Vec<usize>, String> {
        match self.page_set {
            PageSet::All => Ok((0..count).collect()),
            PageSet::Odd => Ok((0..count).step_by(2).collect()),
            PageSet::Even => Ok((1..count).step_by(2).collect()),
            PageSet::Current => Ok(vec![current.min(count.saturating_sub(1))]),
            PageSet::Custom => parse_page_ranges(&self.pages, count),
        }
    }

    /// The physical sheets of paper `pages` pages take.
    pub fn sheets_of_paper(&self, pages: usize) -> usize {
        pages.div_ceil(self.pages_per_sheet.max(1) as usize)
    }
}

/// How `n` pages are laid out on a sheet: columns, rows, and whether the sheet turns sideways for them (2 and 6, as
/// Firefox lays them out).
pub fn pages_per_sheet_grid(n: u32) -> (usize, usize, bool) {
    match n {
        2 => (2, 1, true),
        4 => (2, 2, false),
        6 => (3, 2, true),
        9 => (3, 3, false),
        16 => (4, 4, false),
        _ => (1, 1, false),
    }
}

/// The sheets `pages` asks for (1-based, as typed: "1-3, 5, 8-"), in order, as 0-based indices among `count`.
pub fn parse_page_ranges(pages: &str, count: usize) -> Result<Vec<usize>, String> {
    if pages.trim().is_empty() {
        return Ok((0..count).collect());
    }
    let mut chosen = Vec::new();
    for part in pages.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let number = |text: &str| -> Result<usize, String> {
            text.trim()
                .parse::<usize>()
                .ok()
                .filter(|n| *n >= 1)
                .ok_or_else(|| format!("\u{201c}{part}\u{201d} is not a page range"))
        };
        let (first, last) = match part.split_once('-') {
            Some((a, b)) => (
                if a.trim().is_empty() { 1 } else { number(a)? },
                if b.trim().is_empty() { count } else { number(b)? },
            ),
            None => {
                let n = number(part)?;
                (n, n)
            }
        };
        if first > last {
            return Err(format!("\u{201c}{part}\u{201d} is not a page range"));
        }
        for page in first..=last.min(count) {
            if !chosen.contains(&(page - 1)) {
                chosen.push(page - 1);
            }
        }
    }
    if chosen.is_empty() {
        return Err(format!(
            "This document has {count} page{}",
            if count == 1 { "" } else { "s" }
        ));
    }
    Ok(chosen)
}

/// Where the rendered page is cut into sheets: row ranges of a bitmap `width` pixels wide and `height` high, each at
/// most `sheet_rows` tall. A cut goes on the nearest row above the sheet's end that is one colour across (between
/// lines of text, not through them), looking back a fifth of a sheet; a forced break (`break-before: page`) cuts
/// there.
pub fn cut_sheets(
    rgba: &[u8],
    width: usize,
    height: usize,
    sheet_rows: usize,
    forced_breaks: &[usize],
) -> Vec<(usize, usize)> {
    let sheet_rows = sheet_rows.max(1);
    let row_is_plain = |y: usize| -> bool {
        let row = &rgba[y * width * 4..(y + 1) * width * 4];
        let first = &row[0..4];
        row.as_chunks::<4>()
            .0
            .iter()
            .all(|px| px.iter().zip(first).all(|(a, b)| a.abs_diff(*b) <= 6))
    };
    let mut breaks: Vec<usize> = forced_breaks
        .iter()
        .copied()
        .filter(|y| *y > 0 && *y < height)
        .collect();
    breaks.sort_unstable();
    breaks.dedup();
    let mut sheets = Vec::new();
    let mut start = 0;
    while start < height {
        let limit = (start + sheet_rows).min(height);
        // NB: A break right at the sheet's end (a page that fills its sheet) is the cut itself.
        let forced = breaks.iter().copied().find(|y| *y > start && *y <= limit);
        let end = if let Some(forced) = forced {
            forced
        } else if limit == height {
            height
        } else {
            let earliest = limit.saturating_sub(sheet_rows / 5).max(start + 1);
            (earliest..limit).rev().find(|y| row_is_plain(*y)).unwrap_or(limit)
        };
        sheets.push((start, end));
        start = end;
    }
    sheets
}

/// The sheets of a part of a page, as [`cut_sheets`] cuts it, that stay where they are once the rest is seen: the last
/// one ends where the part does, unless the page ends there too.
pub fn settled_sheets(mut sheets: Vec<(usize, usize)>, ends_the_page: bool) -> Vec<(usize, usize)> {
    if !ends_the_page {
        sheets.pop();
    }
    sheets
}

/// How far the dialog's job is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrintStatus {
    /// The page is being rendered for the settings.
    Rendering,
    /// The preview has `sheets` sheets.
    Ready {
        sheets: usize,
    },
    Failed(String),
    /// The printout is being saved or sent.
    Printing,
}

/// The open print dialog of a window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrintDialog {
    pub tab_id: crate::model::TabId,
    /// Counts the renders, so an old one's answer is ignored.
    pub job: u64,
    pub settings: PrintSettings,
    pub status: PrintStatus,
    pub title: String,
    pub url: String,
    /// The CUPS printers there are (Save to PDF is always there).
    pub printers: Vec<String>,
    /// The page range as typed cannot be printed (the error).
    pub pages_error: Option<String>,
    /// The pages of the last render.
    pub page_count: usize,
    /// The page the user was reading (for "Current page"), as the last render found it.
    pub current_page: usize,
    /// The page had text selected (offers "Print selection only").
    pub has_selection: bool,
}

/// What a render found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RenderInfo {
    pub pages: usize,
    pub current_page: usize,
    pub has_selection: bool,
}

impl PrintDialog {
    /// Whether Print can be pressed.
    pub fn can_print(&self) -> bool {
        matches!(self.status, PrintStatus::Ready { .. }) && self.pages_error.is_none()
    }

    /// The pages that will print, 0-based, once rendered.
    pub fn chosen_pages(&self) -> Option<Vec<usize>> {
        if !matches!(self.status, PrintStatus::Ready { .. } | PrintStatus::Printing) {
            return None;
        }
        self.settings.chosen_pages(self.page_count, self.current_page).ok()
    }

    /// The sheets of paper that will be printed, for the summary ("3 sheets of paper").
    pub fn chosen_sheets(&self) -> Option<usize> {
        self.chosen_pages()
            .map(|pages| self.settings.sheets_of_paper(pages.len()))
    }
}

/// One selectable/searchable text run positioned on a sheet in tenths of a device pixel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SheetTextRun {
    pub x_tenths: i32,
    pub y_tenths: i32,
    pub width_tenths: i32,
    pub height_tenths: i32,
    pub font_size_tenths: u32,
    pub text: String,
}

/// A link on a sheet, in tenths of a device pixel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SheetLink {
    pub x_tenths: i32,
    pub y_tenths: i32,
    pub width_tenths: i32,
    pub height_tenths: i32,
    pub target: LinkTarget,
}

/// Where a link leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkTarget {
    Address(String),
    /// Page `page` (0-based) of the same printout, `y_tenths` down its sheet.
    Page {
        page: usize,
        y_tenths: i32,
    },
}

/// One sheet's picture: RGB rows, `width` × `height`, plus optional invisible text runs for PDF search/selection and
/// the links on it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SheetImage {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
    pub text_runs: Vec<SheetTextRun>,
    pub links: Vec<SheetLink>,
}

/// Cuts a sheet out of the rendered page (RGBA), dropping alpha over white, as paper is.
pub fn sheet_image(rgba: &[u8], width: usize, rows: (usize, usize)) -> SheetImage {
    let (start, end) = rows;
    let mut rgb = Vec::with_capacity(width * (end - start) * 3);
    for px in rgba[start * width * 4..end * width * 4].as_chunks::<4>().0 {
        let alpha = u16::from(px[3]);
        for channel in &px[..3] {
            rgb.push(((u16::from(*channel) * alpha + 255 * (255 - alpha)) / 255) as u8);
        }
    }
    SheetImage {
        width,
        height: end - start,
        rgb,
        ..Default::default()
    }
}

/// A sheet's picture with each `factor` by `factor` pixels made one, for a page too long to keep as sharp as it was
/// pictured. Its text runs and links are measured in the smaller pixels then.
pub fn reduced_sheet(sheet: SheetImage, factor: usize) -> SheetImage {
    if factor <= 1 || sheet.width < factor || sheet.height == 0 {
        return sheet;
    }
    let width = sheet.width / factor;
    let height = sheet.height.div_ceil(factor);
    let mut rgb = Vec::with_capacity(width * height * 3);
    for y in 0..height {
        let rows = y * factor..((y + 1) * factor).min(sheet.height);
        for x in 0..width {
            let mut sums = [0u32; 3];
            for row in rows.clone() {
                let from = (row * sheet.width + x * factor) * 3;
                for pixel in sheet.rgb[from..from + factor * 3].as_chunks::<3>().0 {
                    for (sum, channel) in sums.iter_mut().zip(pixel) {
                        *sum += u32::from(*channel);
                    }
                }
            }
            let count = (rows.len() * factor) as u32;
            rgb.extend(sums.map(|sum| (sum / count) as u8));
        }
    }
    let smaller = |tenths: i32| (f64::from(tenths) / factor as f64).round() as i32;
    SheetImage {
        width,
        height,
        rgb,
        text_runs: sheet
            .text_runs
            .into_iter()
            .map(|run| SheetTextRun {
                x_tenths: smaller(run.x_tenths),
                y_tenths: smaller(run.y_tenths),
                width_tenths: smaller(run.width_tenths),
                height_tenths: smaller(run.height_tenths),
                font_size_tenths: smaller(run.font_size_tenths as i32) as u32,
                text: run.text,
            })
            .collect(),
        links: sheet
            .links
            .into_iter()
            .map(|link| SheetLink {
                x_tenths: smaller(link.x_tenths),
                y_tenths: smaller(link.y_tenths),
                width_tenths: smaller(link.width_tenths),
                height_tenths: smaller(link.height_tenths),
                target: match link.target {
                    LinkTarget::Page { page, y_tenths } => LinkTarget::Page {
                        page,
                        y_tenths: smaller(y_tenths),
                    },
                    address @ LinkTarget::Address(_) => address,
                },
            })
            .collect(),
    }
}

/// The sheets `chosen` (0-based) of a printout. A link to another sheet leads to where that one is among them, and is
/// left out if it is not.
pub fn chosen_sheets(sheets: &[SheetImage], chosen: &[usize]) -> Vec<SheetImage> {
    chosen
        .iter()
        .map(|index| {
            let mut sheet = sheets[*index].clone();
            sheet.links.retain_mut(|link| match &mut link.target {
                LinkTarget::Address(_) => true,
                LinkTarget::Page { page, .. } => {
                    let place = chosen.iter().position(|chosen| chosen == page);
                    *page = place.unwrap_or_default();
                    place.is_some()
                }
            });
            sheet
        })
        .collect()
}

/// Slices page-level links (`x, y, w, h, url` in CSS pixels) into the sheet covering device rows `[start, end)`; one
/// that a cut goes through is on both sheets.
pub fn slice_links<'a>(
    links: impl IntoIterator<Item = (f64, f64, f64, f64, &'a str)>,
    dpr: f64,
    rows: (usize, usize),
) -> Vec<SheetLink> {
    let (start, end) = (rows.0 as f64, rows.1 as f64);
    links
        .into_iter()
        .filter_map(|(x, y, w, h, url)| {
            let top = (y * dpr).max(start);
            let bottom = ((y + h) * dpr).min(end);
            let is_shown = bottom - top >= 1.0 && w * dpr >= 1.0;
            let leads_out = ["http://", "https://", "mailto:", "tel:"].iter().any(|scheme| {
                url.get(..scheme.len())
                    .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
            });
            (is_shown && leads_out).then(|| SheetLink {
                x_tenths: (x * dpr * 10.0).round() as i32,
                y_tenths: ((top - start) * 10.0).round() as i32,
                width_tenths: (w * dpr * 10.0).round() as i32,
                height_tenths: ((bottom - top) * 10.0).round() as i32,
                target: LinkTarget::Address(url.to_string()),
            })
        })
        .collect()
}

/// Slices page-level CSS-pixel text runs (`x, y, w, h, font_size, text`) into the sheet covering device rows `[start, end)`.
pub fn slice_text_runs<'a>(
    runs: impl IntoIterator<Item = (f64, f64, f64, f64, f64, &'a str)>,
    dpr: f64,
    rows: (usize, usize),
) -> Vec<SheetTextRun> {
    let (start, end) = rows;
    let start_f = start as f64;
    let end_f = end as f64;
    let mut out = Vec::new();
    for (x, y, w, h, font_size, text) in runs {
        if text.trim().is_empty() || w <= 0.0 || h <= 0.0 {
            continue;
        }
        let y_px = y * dpr;
        let h_px = h * dpr;
        let mid_y = y_px + h_px * 0.5;
        if mid_y < start_f || mid_y >= end_f {
            continue;
        }
        out.push(SheetTextRun {
            x_tenths: (x * dpr * 10.0).round() as i32,
            y_tenths: ((y_px - start_f) * 10.0).round() as i32,
            width_tenths: (w * dpr * 10.0).round() as i32,
            height_tenths: (h_px * 10.0).round() as i32,
            font_size_tenths: (font_size * dpr * 10.0).round().max(10.0) as u32,
            text: text.to_string(),
        });
    }
    out
}

/// What the headers and footers say.
#[derive(Clone, Debug, Default)]
pub struct PageTexts {
    pub title: String,
    pub url: String,
    pub date: String,
    /// Draws what the PDF's own font has no letters for.
    pub outline: Option<fn(&str) -> Option<OutlinedText>>,
}

/// A line of text as shapes, from left to right.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OutlinedText {
    /// How wide it is at a size of 1.
    pub width: f64,
    pub letters: Vec<OutlinedLetter>,
}

/// What is drawn for one letter, or for several that are drawn as one, in thousandths of the text's size.
#[derive(Clone, Debug, PartialEq)]
pub struct OutlinedLetter {
    pub text: String,
    /// Where it starts on the line.
    pub x: f64,
    pub advance: f64,
    /// PDF path operators, from its start on the baseline upwards. Empty for a space.
    pub path: String,
    /// The left, bottom, right and top of the path.
    pub bounds: [f64; 4],
}

/// How the PDF lays out its pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PdfLayout {
    pub pages_per_sheet: u32,
    /// Black and white.
    pub grayscale: bool,
}

impl Default for PdfLayout {
    fn default() -> Self {
        Self {
            pages_per_sheet: 1,
            grayscale: false,
        }
    }
}

/// The sheets as a document, with their text and shapes.
#[derive(Debug)]
pub enum SheetsDocument {
    /// What the engine wrote of a page, a sheet to a page.
    Engine(PdfDocument),
    /// The document of a PDF tab.
    Tab(PdfTabDocument),
}

impl SheetsDocument {
    /// The sheets `wanted` as form XObjects; `area` is the printable area in points.
    fn import(
        &self,
        wanted: &[usize],
        first_number: usize,
        area: (f64, f64),
        grayscale: bool,
    ) -> Option<ImportedPages> {
        match self {
            Self::Engine(document) => document.import(wanted, first_number),
            Self::Tab(document) => document.import(wanted, first_number, area, grayscale),
        }
    }
}

/// The document that has the pages, and which of its pages each page to write is.
#[derive(Clone, Copy)]
pub struct EnginePages<'a> {
    pub document: &'a SheetsDocument,
    pub wanted: &'a [usize],
}

/// Where a page's picture goes on a sheet of paper, in points from the sheet's lower left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacedPage {
    pub index: usize,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// The page with its margins: left, bottom, width and height.
    pub outline: [f64; 4],
}

/// The sheets of paper a printout takes, and what is on each.
#[derive(Clone, Debug, PartialEq)]
pub struct Paper {
    pub width_pt: f64,
    pub height_pt: f64,
    /// How much smaller the pages are than on a sheet of their own.
    pub fit: f64,
    pub sheets: Vec<Vec<PlacedPage>>,
}

impl Paper {
    /// The sheet that page `index` is on, and where.
    fn find(&self, index: usize) -> Option<(usize, &PlacedPage)> {
        self.sheets
            .iter()
            .enumerate()
            .find_map(|(sheet, pages)| Some((sheet, pages.iter().find(|page| page.index == index)?)))
    }
}

pub fn lay_out_paper(
    pages: &[SheetImage],
    geometry: &PageGeometry,
    content_width_px: usize,
    pages_per_sheet: u32,
) -> Paper {
    let (mut cols, mut rows, turn) = pages_per_sheet_grid(pages_per_sheet);
    let per_sheet = cols * rows;
    let (width_pt, height_pt) = if turn {
        (geometry.page_height_pt, geometry.page_width_pt)
    } else {
        (geometry.page_width_pt, geometry.page_height_pt)
    };
    // NB: The grid runs along the sheet's long side: landscape pages turned onto an upright sheet stack.
    if (height_pt > width_pt) != (rows > cols) && cols != rows {
        std::mem::swap(&mut cols, &mut rows);
    }
    let [top_m, right_m, _, left_m] = geometry.margins_pt;
    let points_per_px = (geometry.page_width_pt - left_m - right_m) / content_width_px.max(1) as f64;
    // A page's box in its cell of the sheet, as the page would be on a sheet of its own, scaled.
    let cell_w = width_pt / cols as f64;
    let cell_h = height_pt / rows as f64;
    let fit = (cell_w / geometry.page_width_pt).min(cell_h / geometry.page_height_pt);
    let place = |index: usize| {
        let (col, row) = (index % per_sheet % cols, index % per_sheet / cols);
        // The page's own box, centred in its cell.
        let box_w = geometry.page_width_pt * fit;
        let box_h = geometry.page_height_pt * fit;
        let box_x = col as f64 * cell_w + (cell_w - box_w) / 2.0;
        let box_y = height_pt - (row as f64 * cell_h + (cell_h - box_h) / 2.0) - box_h;
        let width = pages[index].width as f64 * points_per_px * fit;
        let height = pages[index].height as f64 * points_per_px * fit;
        PlacedPage {
            index,
            x: box_x + left_m * fit,
            y: box_y + box_h - top_m * fit - height,
            width,
            height,
            outline: [box_x, box_y, box_w, box_h],
        }
    };
    let sheet_count = pages.len().div_ceil(per_sheet).max(1);
    Paper {
        width_pt,
        height_pt,
        fit,
        sheets: (0..sheet_count)
            .map(|sheet| {
                (sheet * per_sheet..((sheet + 1) * per_sheet).min(pages.len()))
                    .map(place)
                    .collect()
            })
            .collect(),
    }
}

/// The size of the headers and footers, in points.
pub const PAGE_TEXT_SIZE: f64 = 8.5;

/// A header or a footer: `x` is where it starts, or where it ends if it is right-aligned; `y` is its baseline.
#[derive(Clone, Debug, PartialEq)]
pub struct PlacedText {
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub right_aligned: bool,
    /// How to draw it where the PDF's own font cannot.
    pub outline: Option<OutlinedText>,
}

/// The headers and footers of sheet `sheet` (0-based), where its margins have room for them.
pub fn sheet_texts(texts: &PageTexts, geometry: &PageGeometry, paper: &Paper, sheet: usize) -> Vec<PlacedText> {
    let [top_m, right_m, bottom_m, left_m] = geometry.margins_pt;
    if top_m.min(bottom_m) < 14.0 {
        return Vec::new();
    }
    let usable = paper.width_pt - left_m - right_m;
    let header_y = paper.height_pt - top_m / 2.0 - PAGE_TEXT_SIZE / 3.0;
    let footer_y = bottom_m / 2.0 - PAGE_TEXT_SIZE / 3.0;
    let number = format!("{} of {}", sheet + 1, paper.sheets.len());
    [
        (texts.title.as_str(), header_y, false, usable * 0.55),
        (texts.url.as_str(), header_y, true, usable * 0.42),
        (number.as_str(), footer_y, false, usable * 0.4),
        (texts.date.as_str(), footer_y, true, usable * 0.4),
    ]
    .into_iter()
    .map(|(raw, y, right_aligned, room)| {
        let raw = &raw.split_whitespace().collect::<Vec<_>>().join(" ");
        let (text, outline) = fit_outlined_text(raw, room, PAGE_TEXT_SIZE, texts.outline).map_or_else(
            || (fit_text(raw, room, PAGE_TEXT_SIZE), None),
            |(text, outline)| (text, Some(outline)),
        );
        PlacedText {
            text,
            x: if right_aligned {
                paper.width_pt - right_m
            } else {
                left_m
            },
            y,
            right_aligned,
            outline,
        }
    })
    .filter(|text| !text.text.is_empty())
    .collect()
}

/// Writes the pages as a PDF: each inside its margins, scaled to the printable width (`content_width_px` pixels
/// across), `layout.pages_per_sheet` to a sheet of paper, with the headers and footers when `texts` is given. They are
/// what the engine wrote of them where `engine_pages` is given and has them all, and their pictures otherwise.
pub fn write_pdf(
    pages: &[SheetImage],
    engine_pages: Option<EnginePages<'_>>,
    geometry: &PageGeometry,
    content_width_px: usize,
    texts: Option<&PageTexts>,
    layout: PdfLayout,
) -> Vec<u8> {
    let paper = lay_out_paper(pages, geometry, content_width_px, layout.pages_per_sheet);
    let (sheet_w, sheet_h, fit) = (paper.width_pt, paper.height_pt, paper.fit);
    let sheet_count = paper.sheets.len();
    let mut out: Vec<u8> = Vec::new();
    let mut offsets: Vec<usize> = Vec::new();
    out.extend_from_slice(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n");
    // Objects: 1 catalog, 2 pages, 3 font, then each sheet's page and contents, then each page's image.
    let sheet_ids: Vec<usize> = (0..sheet_count).map(|i| 4 + i * 2).collect();
    let image_ids: Vec<usize> = (0..pages.len()).map(|i| 4 + sheet_count * 2 + i).collect();
    let area = (
        geometry.page_width_pt - geometry.margins_pt[1] - geometry.margins_pt[3],
        geometry.page_height_pt - geometry.margins_pt[0] - geometry.margins_pt[2],
    );
    let forms: Option<ImportedPages> = engine_pages
        .filter(|engine_pages| engine_pages.wanted.len() == pages.len())
        .and_then(|engine_pages| {
            engine_pages
                .document
                .import(engine_pages.wanted, 4 + sheet_count * 2, area, layout.grayscale)
        });
    let object = |out: &mut Vec<u8>, offsets: &mut Vec<usize>, body: &[u8]| {
        offsets.push(out.len());
        let id = offsets.len();
        out.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    };
    let mut catalog = b"<< /Type /Catalog /Pages 2 0 R".to_vec();
    catalog.extend(forms.iter().flat_map(|forms| &forms.catalog));
    catalog.extend_from_slice(b" >>");
    object(&mut out, &mut offsets, &catalog);
    let kids: String = sheet_ids.iter().map(|id| format!("{id} 0 R ")).collect();
    object(
        &mut out,
        &mut offsets,
        format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.trim_end(), sheet_count).as_bytes(),
    );
    object(
        &mut out,
        &mut offsets,
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
    );
    let sheet_texts: Vec<Vec<PlacedText>> = (0..sheet_count)
        .map(|sheet| texts.map_or_else(Vec::new, |texts| sheet_texts(texts, geometry, &paper, sheet)))
        .collect();
    // The fonts of the outlined letters come after everything else.
    let pages_objects = forms.as_ref().map_or(pages.len(), |forms| forms.objects.len());
    let letters = LetterFonts::of(
        sheet_texts.iter().flatten().filter_map(|text| text.outline.as_ref()),
        4 + sheet_count * 2 + pages_objects,
    );
    let [_, right_m, _, left_m] = geometry.margins_pt;
    let points_per_px = (geometry.page_width_pt - left_m - right_m) / content_width_px.max(1) as f64;
    for (sheet, sheet_id) in sheet_ids.iter().enumerate() {
        let on_sheet = &paper.sheets[sheet];
        let xobjects: String = on_sheet
            .iter()
            .map(|page| format!("/Im{} {} 0 R ", page.index, image_ids[page.index]))
            .collect();
        let mut annotations = String::new();
        let mut content = String::new();
        for page in on_sheet {
            let PlacedPage { index, x, y, .. } = *page;
            let (image_w, image_h) = (page.width, page.height);
            let image = &pages[index];
            // A picture is one unit wide and high, and a form is as large as its page was.
            let (unit_w, unit_h) = forms.as_ref().map_or((1.0, 1.0), |forms| forms.sizes[index]);
            let _ = writeln!(
                content,
                "q {:.6} 0 0 {:.6} {x:.3} {y:.3} cm /Im{index} Do Q",
                image_w / unit_w,
                image_h / unit_h
            );
            for link in &image.links {
                let point = |tenths: i32| f64::from(tenths) / 10.0 * points_per_px * fit;
                let left = x + point(link.x_tenths);
                let top = y + image_h - point(link.y_tenths);
                let action = match &link.target {
                    LinkTarget::Address(url) => format!("/A << /S /URI /URI ({}) >>", pdf_uri(url)),
                    LinkTarget::Page { page, y_tenths } => {
                        let Some((sheet, page)) = paper.find(*page) else {
                            continue;
                        };
                        format!(
                            "/Dest [{} 0 R /XYZ {:.2} {:.2} null]",
                            sheet_ids[sheet],
                            page.outline[0],
                            page.y + page.height - point(*y_tenths)
                        )
                    }
                };
                let _ = write!(
                    annotations,
                    "<< /Type /Annot /Subtype /Link /Border [0 0 0] /Rect [{left:.2} {:.2} {:.2} {top:.2}] {action} >> ",
                    top - point(link.height_tenths),
                    left + point(link.width_tenths),
                );
            }
            // Invisible searchable/selectable text layer (`3 Tr` = neither fill nor stroke) aligned over the sheet raster.
            if forms.is_none() && !image.text_runs.is_empty() {
                let px_to_pt = points_per_px * fit;
                let _ = writeln!(content, "BT 3 Tr");
                for run in &image.text_runs {
                    let encoded = pdf_string(&run.text);
                    if encoded.is_empty() {
                        continue;
                    }
                    let font_pt = ((f64::from(run.font_size_tenths) / 10.0) * px_to_pt).clamp(3.0, 200.0);
                    let run_x = x + (f64::from(run.x_tenths) / 10.0) * px_to_pt;
                    let run_h = (f64::from(run.height_tenths) / 10.0) * px_to_pt;
                    let run_top = y + image_h - (f64::from(run.y_tenths) / 10.0) * px_to_pt;
                    // Baseline sits ~80% down from the top of the glyph box.
                    let run_y = run_top - (run_h * 0.8).max(font_pt * 0.75);
                    let target_w = (f64::from(run.width_tenths) / 10.0) * px_to_pt;
                    let est_w = text_width(&run.text, font_pt).max(1.0);
                    let tz = (target_w / est_w * 100.0).clamp(35.0, 250.0);
                    let _ = writeln!(
                        content,
                        "/F1 {font_pt:.2} Tf {tz:.1} Tz 1 0 0 1 {run_x:.2} {run_y:.2} Tm ({encoded}) Tj"
                    );
                }
                let _ = writeln!(content, "0 Tr 100 Tz ET");
            }
            if layout.pages_per_sheet > 1 {
                // A thin frame shows where each page is.
                let [box_x, box_y, box_w, box_h] = page.outline;
                let _ = writeln!(
                    content,
                    "q 0.8 0.8 0.8 RG 0.5 w {box_x:.2} {box_y:.2} {box_w:.2} {box_h:.2} re S Q"
                );
            }
        }
        for text in &sheet_texts[sheet] {
            let width = text.outline.as_ref().map_or_else(
                || text_width(&text.text, PAGE_TEXT_SIZE),
                |outline| outline.width * PAGE_TEXT_SIZE,
            );
            let x = if text.right_aligned { text.x - width } else { text.x };
            let _ = writeln!(content, "0.27 0.27 0.27 rg");
            match &text.outline {
                Some(outline) => letters.write(&mut content, outline, x, text.y),
                None => {
                    let _ = writeln!(
                        content,
                        "BT /F1 {PAGE_TEXT_SIZE} Tf {x:.2} {:.2} Td ({}) Tj ET",
                        text.y,
                        pdf_string(&text.text)
                    );
                }
            }
        }
        let annotations = if annotations.is_empty() {
            annotations
        } else {
            format!(" /Annots [{}]", annotations.trim_end())
        };
        object(
            &mut out,
            &mut offsets,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {sheet_w:.2} {sheet_h:.2}] /Resources << /Font << /F1 3 0 R {}>> \
                 /XObject << {xobjects}>> >> /Contents {} 0 R{annotations} >>",
                letters.resources(),
                sheet_id + 1
            )
            .as_bytes(),
        );
        let compressed = deflate(content.as_bytes());
        let mut body = format!("<< /Length {} /Filter /FlateDecode >>\nstream\n", compressed.len()).into_bytes();
        body.extend_from_slice(&compressed);
        body.extend_from_slice(b"\nendstream");
        object(&mut out, &mut offsets, &body);
    }
    for form in forms.iter().flat_map(|forms| &forms.objects) {
        object(&mut out, &mut offsets, form);
    }
    for image in pages.iter().filter(|_| forms.is_none()) {
        let (color_space, pixels) = if layout.grayscale {
            let gray: Vec<u8> = image
                .rgb
                .as_chunks::<3>()
                .0
                .iter()
                .map(|p| ((u32::from(p[0]) * 299 + u32::from(p[1]) * 587 + u32::from(p[2]) * 114) / 1000) as u8)
                .collect();
            ("/DeviceGray", deflate(&gray))
        } else {
            ("/DeviceRGB", deflate(&image.rgb))
        };
        let mut body = format!(
            "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace {color_space} /BitsPerComponent 8 \
             /Filter /FlateDecode /Length {} >>\nstream\n",
            image.width,
            image.height,
            pixels.len()
        )
        .into_bytes();
        body.extend_from_slice(&pixels);
        body.extend_from_slice(b"\nendstream");
        object(&mut out, &mut offsets, &body);
    }
    for font in letters.objects() {
        object(&mut out, &mut offsets, &font);
    }
    let xref = out.len();
    let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1);
    for offset in &offsets {
        let _ = writeln!(table, "{offset:010} 00000 n ");
    }
    let _ = write!(
        table,
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        offsets.len() + 1
    );
    out.extend_from_slice(table.as_bytes());
    out
}

fn deflate(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
    let _ = encoder.write_all(bytes);
    encoder.finish().unwrap_or_default()
}

/// How wide `text` is in Helvetica, whose widths are in every reader.
fn text_width(text: &str, size: f64) -> f64 {
    /// From the space to the tilde, in thousandths of the size.
    const WIDTHS: [u16; 95] = [
        278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556, 556, 556, 556,
        556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667,
        556, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 278, 278, 278, 469, 556, 333, 556,
        556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722,
        500, 500, 500, 334, 260, 334, 584,
    ];
    let thousandths: u32 = text
        .chars()
        .map(|c| match c {
            ' '..='~' => u32::from(WIDTHS[c as usize - ' ' as usize]),
            '\u{2014}' | '\u{2026}' => 1000,
            '\u{2018}' | '\u{2019}' => 222,
            '\u{201c}' | '\u{201d}' => 333,
            // Ideographs, kana and the like are as wide as they are high.
            '\u{1100}'..='\u{11ff}' | '\u{2e80}'.. => 1000,
            _ => 556,
        })
        .sum();
    f64::from(thousandths) / 1000.0 * size
}

/// `text` as it is, or as much of it as `fits` with an ellipsis after it.
fn shortened(text: &str, fits: impl Fn(&str) -> bool) -> String {
    if fits(text) {
        return text.to_string();
    }
    let ends: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
    let cut = |letters: usize| format!("{}\u{2026}", text[..ends[letters]].trim_end());
    let keep = ends
        .iter()
        .enumerate()
        .collect::<Vec<_>>()
        .partition_point(|(letters, _)| fits(&cut(*letters)));
    if keep <= 1 { String::new() } else { cut(keep - 1) }
}

/// `text` shortened with an ellipsis to fit `room` points.
fn fit_text(text: &str, room: f64, size: f64) -> String {
    shortened(text.trim(), |text| text_width(text, size) <= room)
}

/// The same for a text that the PDF's own font has not all letters of, with how to draw it.
fn fit_outlined_text(
    text: &str,
    room: f64,
    size: f64,
    outline: Option<fn(&str) -> Option<OutlinedText>>,
) -> Option<(String, OutlinedText)> {
    let text = text.trim();
    if text.chars().all(|c| in_win_ansi(c).is_some()) {
        return None;
    }
    let outline = outline?;
    let fitted = shortened(text, |text| {
        outline(text).is_some_and(|outlined| outlined.width * size <= room)
    });
    let outlined = outline(&fitted)?;
    Some((fitted, outlined))
}

/// Letters that were outlined, as fonts of the PDF, so that the text can be found and copied. A font has 256 codes.
struct LetterFonts<'a> {
    letters: Vec<&'a OutlinedLetter>,
    first_object: usize,
}

/// One less than it can have: the last is a letter "m" that is never written, by whose width Poppler (which Evince and
/// Okular read PDFs with) tells how large such a font is.
const LETTERS_IN_FONT: usize = 255;
const SIZE_OF_M: u32 = 600;

impl<'a> LetterFonts<'a> {
    fn of(texts: impl Iterator<Item = &'a OutlinedText>, first_object: usize) -> Self {
        let mut letters: Vec<&OutlinedLetter> = Vec::new();
        for letter in texts.flat_map(|text| &text.letters) {
            if !letters.iter().any(|known| is_same_letter(known, letter)) {
                letters.push(letter);
            }
        }
        Self { letters, first_object }
    }

    /// Each font: its index, its first object (the font, its map to text, the unused letter, then its own) and its letters.
    fn fonts(&self) -> impl Iterator<Item = (usize, usize, &[&'a OutlinedLetter])> {
        self.letters
            .chunks(LETTERS_IN_FONT)
            .enumerate()
            .map(|(font, letters)| (font, self.first_object + font * (LETTERS_IN_FONT + 3), letters))
    }

    fn resources(&self) -> String {
        self.fonts()
            .map(|(font, number, _)| format!("/G{font} {number} 0 R "))
            .collect()
    }

    fn write(&self, content: &mut String, text: &OutlinedText, x: f64, y: f64) {
        for letter in &text.letters {
            let Some(at) = self.letters.iter().position(|known| is_same_letter(known, letter)) else {
                continue;
            };
            let _ = writeln!(
                content,
                "BT /G{} {PAGE_TEXT_SIZE} Tf {:.3} {y:.2} Td <{:02x}> Tj ET",
                at / LETTERS_IN_FONT,
                x + letter.x / 1000.0 * PAGE_TEXT_SIZE,
                at % LETTERS_IN_FONT
            );
        }
    }

    fn objects(&self) -> Vec<Vec<u8>> {
        let stream = |content: &str| packed_stream("", content.as_bytes()).unwrap_or_default();
        let mut objects = Vec::new();
        for (_, number, letters) in self.fonts() {
            let mut font =
                "<< /Type /Font /Subtype /Type3 /FontMatrix [0.001 0 0 0.001 0 0] /Resources << >> ".to_string();
            let around = letters.iter().fold([0.0f64; 4], |around, letter| {
                [
                    around[0].min(letter.bounds[0]),
                    around[1].min(letter.bounds[1]),
                    around[2].max(letter.bounds[2]),
                    around[3].max(letter.bounds[3]),
                ]
            });
            let _ = write!(
                font,
                "/FontBBox [{:.0} {:.0} {:.0} {:.0}] /FirstChar 0 /LastChar {LETTERS_IN_FONT} /ToUnicode {} 0 R /Widths [",
                around[0].floor(),
                around[1].floor(),
                around[2].ceil(),
                around[3].ceil(),
                number + 1
            );
            for code in 0..LETTERS_IN_FONT {
                let _ = write!(font, "{:.1} ", letters.get(code).map_or(0.0, |letter| letter.advance));
            }
            let _ = write!(font, "{SIZE_OF_M}");
            font.push_str("] /Encoding << /Type /Encoding /Differences [0");
            for code in 0..letters.len() {
                let _ = write!(font, " /l{code}");
            }
            let _ = write!(font, " {LETTERS_IN_FONT} /m] >> /CharProcs << /m {} 0 R", number + 2);
            for code in 0..letters.len() {
                let _ = write!(font, " /l{code} {} 0 R", number + 3 + code);
            }
            font.push_str(" >> >>");
            objects.push(font.into_bytes());

            let mut map =
                "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /Letters def /CMapType 2 def \
                           1 begincodespacerange <00> <ff> endcodespacerange\n"
                    .to_string();
            for (part, letters) in letters.chunks(100).enumerate() {
                let _ = writeln!(map, "{} beginbfchar", letters.len());
                for (index, letter) in letters.iter().enumerate() {
                    let text: String = letter.text.encode_utf16().map(|unit| format!("{unit:04x}")).collect();
                    let _ = writeln!(map, "<{:02x}> <{text}>", part * 100 + index);
                }
                map.push_str("endbfchar\n");
            }
            map.push_str("endcmap CMapName currentdict /CMap defineresource pop end end");
            objects.push(stream(&map));
            objects.push(stream(&format!("{SIZE_OF_M} 0 0 0 0 0 d1")));

            for letter in letters {
                let [left, bottom, right, top] = letter.bounds;
                objects.push(stream(&format!(
                    "{:.1} 0 {left:.1} {bottom:.1} {right:.1} {top:.1} d1 {}",
                    letter.advance,
                    if letter.path.is_empty() {
                        String::new()
                    } else {
                        format!("{} f", letter.path)
                    }
                )));
            }
        }
        objects
    }
}

/// Whether two letters look and read the same, wherever they are.
fn is_same_letter(one: &OutlinedLetter, other: &OutlinedLetter) -> bool {
    one.text == other.text && one.path == other.path && one.advance == other.advance
}

/// How WinAnsiEncoding writes a letter in a PDF literal string, if it has it.
fn in_win_ansi(c: char) -> Option<String> {
    Some(match c {
        '(' | ')' | '\\' => format!("\\{c}"),
        '\u{2026}' => "\\205".to_string(),
        '\u{2013}' => "\\226".to_string(),
        '\u{2014}' => "\\227".to_string(),
        '\u{2018}' => "\\221".to_string(),
        '\u{2019}' => "\\222".to_string(),
        '\u{201c}' => "\\223".to_string(),
        '\u{201d}' => "\\224".to_string(),
        ' '..='~' => c.to_string(),
        '\u{a0}'..='\u{ff}' => format!("\\{:03o}", c as u32),
        _ => return None,
    })
}

/// A PDF literal string in WinAnsiEncoding: what it has no letter for becomes "?".
fn pdf_string(text: &str) -> String {
    text.chars()
        .map(|c| in_win_ansi(c).unwrap_or_else(|| "?".to_string()))
        .collect()
}

/// An address as a PDF literal string, which holds ASCII alone.
fn pdf_uri(url: &str) -> String {
    let mut out = String::new();
    for byte in url.bytes() {
        match byte {
            b'(' | b')' | b'\\' => {
                out.push('\\');
                out.push(char::from(byte));
            }
            0x21..=0x7e => out.push(char::from(byte)),
            _ => {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

/// The media queries of a stylesheet or `media` attribute as they read on paper: the media type `print` becomes
/// `all` and `screen` becomes `print`, which an engine that renders for the screen does not match. "not screen" then
/// holds and "not print" does not, as when printing.
pub fn media_for_print(media: &str) -> String {
    let mut out = String::with_capacity(media.len());
    let mut word = String::new();
    let mut depth = 0usize;
    let flush = |word: &mut String, out: &mut String, depth: usize| {
        if depth == 0 && word.eq_ignore_ascii_case("print") {
            out.push_str("all");
        } else if depth == 0 && word.eq_ignore_ascii_case("screen") {
            out.push_str("print");
        } else {
            out.push_str(word);
        }
        word.clear();
    };
    for c in media.chars() {
        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
            word.push(c);
            continue;
        }
        flush(&mut word, &mut out, depth);
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        out.push(c);
    }
    flush(&mut word, &mut out, depth);
    out
}

/// A stylesheet's text as it reads on paper: the preludes of its `@media` and `@import` rules go through
/// [`media_for_print`]. Strings and comments are left as they are.
pub fn stylesheet_for_print(css: &str) -> String {
    let bytes = css.as_bytes();
    let mut out = String::with_capacity(css.len());
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let end = css[i + 2..].find("*/").map_or(css.len(), |p| i + 2 + p + 2);
            out.push_str(&css[i..end]);
            i = end;
            continue;
        }
        if c == b'"' || c == b'\'' {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j] != c {
                if bytes[j] == b'\\' {
                    j += 1;
                }
                j += 1;
            }
            let end = (j + 1).min(css.len());
            out.push_str(&css[i..end]);
            i = end;
            continue;
        }
        if c == b'@' {
            let rest = &css[i..];
            let keyword_end = rest[1..]
                .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-'))
                .map_or(rest.len(), |p| p + 1);
            let keyword = rest[1..keyword_end].to_ascii_lowercase();
            if keyword == "media" || keyword == "import" {
                // The prelude runs to the block or the end of the rule.
                let prelude_end = rest[keyword_end..]
                    .find(['{', ';'])
                    .map_or(rest.len(), |p| keyword_end + p);
                out.push_str(&rest[..keyword_end]);
                let prelude = &rest[keyword_end..prelude_end];
                if keyword == "import" {
                    // Only what follows the URL is media: `@import url("a.css") screen;`.
                    let split = prelude.rfind([')', '"', '\'']).map_or(0, |p| p + 1);
                    out.push_str(&prelude[..split]);
                    out.push_str(&media_for_print(&prelude[split..]));
                } else {
                    out.push_str(&media_for_print(prelude));
                }
                i += prelude_end;
                continue;
            }
        }
        let ch = css[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a4_portrait_lays_out_at_its_printable_width() {
        let geometry = PrintSettings::default().geometry();
        assert!((geometry.page_width_pt - 595.28).abs() < 0.1);
        assert!((geometry.page_height_pt - 841.89).abs() < 0.1);
        assert_eq!(geometry.content_width_css, 697.0);
        assert_eq!(geometry.content_height_css, 1026.0);
        let landscape = PrintSettings {
            orientation: Orientation::Landscape,
            scale: 50,
            ..PrintSettings::default()
        }
        .geometry();
        assert!(landscape.page_width_pt > landscape.page_height_pt);
        // 271.6 mm across at half scale.
        assert_eq!(landscape.content_width_css, 2053.0);
    }

    #[test]
    fn page_sets_choose_their_sheets() {
        let mut settings = PrintSettings::default();
        assert_eq!(settings.chosen_pages(5, 0).unwrap(), vec![0, 1, 2, 3, 4]);
        settings.page_set = PageSet::Odd;
        assert_eq!(settings.chosen_pages(5, 0).unwrap(), vec![0, 2, 4]);
        settings.page_set = PageSet::Even;
        assert_eq!(settings.chosen_pages(5, 0).unwrap(), vec![1, 3]);
        settings.page_set = PageSet::Current;
        assert_eq!(settings.chosen_pages(5, 3).unwrap(), vec![3]);
        settings.pages_per_sheet = 4;
        assert_eq!(settings.sheets_of_paper(5), 2);
        settings.margins = Margins::Custom;
        settings.custom_margins = [100, 200, 100, 200];
        let geometry = settings.geometry();
        assert_eq!(geometry.content_width_css, ((210.0 - 40.0) / 25.4 * 96.0f64).floor());
    }

    #[test]
    fn page_ranges_read_as_typed() {
        assert_eq!(parse_page_ranges("", 3).unwrap(), vec![0, 1, 2]);
        assert_eq!(parse_page_ranges("2, 4-5", 6).unwrap(), vec![1, 3, 4]);
        assert_eq!(parse_page_ranges("3-", 4).unwrap(), vec![2, 3]);
        assert_eq!(parse_page_ranges("-2", 4).unwrap(), vec![0, 1]);
        assert!(parse_page_ranges("5", 3).is_err());
        assert!(parse_page_ranges("3-1", 3).is_err());
        assert!(parse_page_ranges("abc", 3).is_err());
    }

    #[test]
    fn sheets_are_cut_between_lines_and_at_forced_breaks() {
        // 10 px wide: plain white with "text" rows at 40..52 and 95..110.
        let (width, height) = (10usize, 200usize);
        let mut rgba = vec![255u8; width * height * 4];
        for y in (40..52).chain(95..110) {
            for x in 0..width {
                if x % 2 == 0 {
                    let i = (y * width + x) * 4;
                    rgba[i..i + 3].copy_from_slice(&[0, 0, 0]);
                }
            }
        }
        // A 100-row sheet would end inside the second line: the cut moves up above it.
        let sheets = cut_sheets(&rgba, width, height, 100, &[]);
        assert_eq!(sheets[0], (0, 94));
        assert_eq!(sheets.last().unwrap().1, height);
        let forced = cut_sheets(&rgba, width, height, 100, &[60]);
        assert_eq!(forced[0], (0, 60));
        // Pages that each fill a sheet exactly cut on their breaks, with no sliver between.
        let exact = cut_sheets(&vec![255u8; 10 * 200 * 4], 10, 200, 100, &[100, 200]);
        assert_eq!(exact, vec![(0, 100), (100, 200)]);
    }

    #[test]
    fn media_queries_read_as_on_paper() {
        assert_eq!(media_for_print("print"), "all");
        assert_eq!(
            media_for_print("screen and (max-width: 600px)"),
            "print and (max-width: 600px)"
        );
        assert_eq!(media_for_print("not screen"), "not print");
        assert_eq!(media_for_print("only screen, PRINT"), "only print, all");
        let css = r#"/* @media screen */ a { content: "@media screen" } @media screen { .nav { display: block } } @media print { .nav { display: none } } @import url("x.css") screen;"#;
        let printed = stylesheet_for_print(css);
        assert!(printed.contains("/* @media screen */"));
        assert!(printed.contains("\"@media screen\""));
        assert!(printed.contains("@media print { .nav { display: block } }"));
        assert!(printed.contains("@media all { .nav { display: none } }"));
        assert!(printed.contains("@import url(\"x.css\") print;"));
    }

    #[test]
    fn the_pdf_has_a_page_per_sheet_and_its_texts() {
        let sheet = SheetImage {
            width: 2,
            height: 2,
            rgb: vec![255; 12],
            ..Default::default()
        };
        let geometry = PrintSettings::default().geometry();
        let texts = PageTexts {
            title: "Caf\u{e9} (menu)".to_string(),
            url: "https://example.org/".to_string(),
            date: "12/10/2026".to_string(),
            outline: None,
        };
        let pdf = write_pdf(
            &[sheet.clone(), sheet.clone()],
            None,
            &geometry,
            2,
            Some(&texts),
            PdfLayout::default(),
        );
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.starts_with("%PDF-1.7"));
        assert!(text.contains("/Count 2"));
        assert!(text.ends_with("%%EOF\n"));
        assert_eq!(text.matches("/Type /Page ").count(), 2);
        // Four pages two to a sheet: two sheets, turned sideways, in grey.
        let pdf = write_pdf(
            &[sheet.clone(), sheet.clone(), sheet.clone(), sheet],
            None,
            &geometry,
            2,
            None,
            PdfLayout {
                pages_per_sheet: 2,
                grayscale: true,
            },
        );
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/Count 2"));
        assert!(text.contains("/MediaBox [0 0 841.89 595.28]"));
        assert_eq!(pages_per_sheet_grid(6), (3, 2, true));
        assert_eq!(text.matches("/DeviceGray").count(), 4);
        assert_eq!(pdf_string("Caf\u{e9} (menu) \u{4e2d}"), "Caf\\351 \\(menu\\) ?");
    }

    #[test]
    fn locales_pick_their_paper() {
        assert_eq!(PaperSize::for_locale("en_US.UTF-8"), PaperSize::Letter);
        assert_eq!(PaperSize::for_locale("de_DE.UTF-8"), PaperSize::A4);
        assert_eq!(PaperSize::for_locale("C"), PaperSize::A4);
    }

    #[test]
    fn searchable_text_runs_slice_into_sheets_and_embed_invisible_pdf_text() {
        let runs = [
            (10.0, 20.0, 120.0, 16.0, 14.0, "Hello Zendia"),
            (10.0, 520.0, 100.0, 16.0, 14.0, "Page Two Text"),
        ];
        let sheet1_runs = slice_text_runs(runs, 2.0, (0, 500));
        let sheet2_runs = slice_text_runs(runs, 2.0, (500, 1200));
        assert_eq!(sheet1_runs.len(), 1);
        assert_eq!(sheet1_runs[0].text, "Hello Zendia");
        assert_eq!(sheet2_runs.len(), 1);
        assert_eq!(sheet2_runs[0].text, "Page Two Text");
        assert_eq!(sheet2_runs[0].y_tenths, 5400);

        let sheet = SheetImage {
            width: 400,
            height: 500,
            rgb: vec![255; 400 * 500 * 3],
            text_runs: sheet1_runs,
            ..Default::default()
        };
        let geometry = PrintSettings::default().geometry();
        let pdf = write_pdf(&[sheet], None, &geometry, 400, None, PdfLayout::default());
        // Decompress the first FlateDecode stream to confirm the invisible text layer (`3 Tr`) is emitted.
        let needle = b"stream\n";
        let start = pdf
            .windows(needle.len())
            .position(|w| w == needle)
            .expect("content stream")
            + needle.len();
        let end_needle = b"\nendstream";
        let end = pdf[start..]
            .windows(end_needle.len())
            .position(|w| w == end_needle)
            .expect("endstream")
            + start;
        let mut decoder = flate2::read::ZlibDecoder::new(&pdf[start..end]);
        let mut decompressed = String::new();
        std::io::Read::read_to_string(&mut decoder, &mut decompressed).unwrap();
        assert!(decompressed.contains("BT 3 Tr"), "{decompressed}");
        assert!(decompressed.contains("(Hello Zendia) Tj"), "{decompressed}");
    }

    #[test]
    fn a_page_cut_a_part_at_a_time_is_cut_as_a_whole() {
        let (width, height, sheet_rows) = (3usize, 2000usize, 300usize);
        // Lines of text 17 rows high with 6 plain rows between them.
        let mut rgba = vec![255u8; width * height * 4];
        for y in 0..height {
            if y % 23 < 17 {
                rgba[y * width * 4 + 4..y * width * 4 + 7].fill(0);
            }
        }
        let breaks = [450, 1200, 1201];
        let whole = cut_sheets(&rgba, width, height, sheet_rows, &breaks);
        for window in [2 * sheet_rows, 2 * sheet_rows + 7, 5 * sheet_rows] {
            let mut sheets = Vec::new();
            let mut top = 0;
            while top < height {
                let end = (top + window).min(height);
                let breaks: Vec<usize> = breaks.iter().filter_map(|y| y.checked_sub(top)).collect();
                let part = &rgba[top * width * 4..end * width * 4];
                let settled = settled_sheets(cut_sheets(part, width, end - top, sheet_rows, &breaks), end == height);
                sheets.extend(settled.iter().map(|(a, b)| (a + top, b + top)));
                top = sheets.last().unwrap().1;
            }
            assert_eq!(sheets, whole, "{window} rows at a time");
        }
    }

    #[test]
    fn a_reduced_sheet_averages_its_pixels() {
        let sheet = SheetImage {
            width: 5,
            height: 3,
            rgb: (0..15u8).flat_map(|i| [i * 10; 3]).collect(),
            ..Default::default()
        };
        assert_eq!(reduced_sheet(sheet.clone(), 1), sheet);
        let reduced = reduced_sheet(sheet, 2);
        assert_eq!((reduced.width, reduced.height), (2, 2));
        assert_eq!(reduced.rgb.as_chunks::<3>().0, [[30; 3], [50; 3], [105; 3], [125; 3]]);
    }

    #[test]
    fn the_pages_of_the_engine_go_in_with_their_text_and_links() {
        let document = SheetsDocument::Engine(PdfDocument::read(crate::pdf_import::tests::sample(3)).unwrap());
        let links = slice_links(
            [
                (10.0, 20.0, 100.0, 10.0, "https://example.org/a(b)?q=\u{e9}"),
                (10.0, 140.0, 100.0, 20.0, "https://example.org/both"),
                (10.0, 30.0, 100.0, 10.0, "javascript:void(0)"),
            ],
            2.0,
            (0, 300),
        );
        assert_eq!(links.len(), 2, "a script is no link on paper");
        assert_eq!(links[1].height_tenths, 200, "the rest is on the next sheet");
        let sheet = SheetImage {
            width: 200,
            height: 300,
            rgb: vec![255; 200 * 300 * 3],
            text_runs: vec![SheetTextRun {
                x_tenths: 0,
                y_tenths: 0,
                width_tenths: 100,
                height_tenths: 100,
                font_size_tenths: 100,
                text: "unseen".into(),
            }],
            links,
        };
        let geometry = PrintSettings::default().geometry();
        let write = |pages: &[SheetImage], wanted: &[usize]| {
            let engine_pages = EnginePages {
                document: &document,
                wanted,
            };
            write_pdf(pages, Some(engine_pages), &geometry, 200, None, PdfLayout::default())
        };
        let pdf = write(&[sheet.clone(), sheet.clone()], &[2, 1]);
        let text = String::from_utf8_lossy(&pdf);
        assert_eq!(text.matches("/Subtype /Form").count(), 2);
        assert_eq!(text.matches("/Subtype /Image").count(), 0);
        assert_eq!(text.matches("/Subtype /Link").count(), 4);
        assert!(text.contains("/URI (https://example.org/a\\(b\\)?q=%C3%A9)"), "{text}");
        assert!(text.contains("(page 2) Tj") && text.contains("(page 1) Tj") && !text.contains("(page 0) Tj"));
        // What was written can be read back, so every object is where the table says it is.
        assert_eq!(PdfDocument::read(pdf.clone()).unwrap().page_count(), 2);
        // Pages the engine did not write print as pictures.
        let pdf = write(&[sheet.clone(), sheet], &[2, 7]);
        assert_eq!(String::from_utf8_lossy(&pdf).matches("/Subtype /Image").count(), 2);
    }

    /// A letter a size wide each, drawn as a square.
    fn squares(text: &str) -> Option<OutlinedText> {
        let letters: Vec<OutlinedLetter> = text
            .chars()
            .enumerate()
            .map(|(index, letter)| OutlinedLetter {
                text: letter.to_string(),
                x: index as f64 * 1000.0,
                advance: 1000.0,
                path: "0 0 m 900 0 l 900 900 l 0 900 l h ".to_string(),
                bounds: [0.0, 0.0, 900.0, 900.0],
            })
            .collect();
        Some(OutlinedText {
            width: letters.len() as f64,
            letters,
        })
    }

    #[test]
    fn letters_the_font_lacks_are_drawn() {
        assert!(fit_outlined_text("Caf\u{e9}", 100.0, 10.0, Some(squares)).is_none());
        assert!(fit_outlined_text("\u{65e5}", 100.0, 10.0, None).is_none());
        let (text, outline) =
            fit_outlined_text(" \u{65e5}\u{672c}\u{8a9e}\u{65e5} ", 30.0, 10.0, Some(squares)).unwrap();
        assert_eq!(text, "\u{65e5}\u{672c}\u{2026}");
        assert_eq!(outline.width, 3.0);

        let settings = PrintSettings {
            headers_footers: true,
            ..PrintSettings::default()
        };
        let geometry = settings.geometry();
        let texts = PageTexts {
            title: "\u{65e5}\u{672c}\u{65e5}".to_string(),
            url: "https://example.org/".to_string(),
            date: "12/10/2026".to_string(),
            outline: Some(squares),
        };
        let sheet = SheetImage {
            width: 1,
            height: 1,
            rgb: vec![255; 3],
            ..SheetImage::default()
        };
        let pdf = write_pdf(
            &[sheet.clone(), sheet],
            None,
            &geometry,
            1,
            Some(&texts),
            PdfLayout::default(),
        );
        let text = String::from_utf8_lossy(&pdf);
        assert_eq!(text.matches("/Subtype /Type3").count(), 1);
        assert_eq!(text.matches("/G0 ").count(), 2, "both sheets have it");
        assert!(
            text.contains(" /l1 ") && !text.contains("/l2 "),
            "the letter that comes twice is there once"
        );
        let document = PdfDocument::read(pdf.clone());
        assert!(document.is_ok(), "every object is where the table says");
    }

    #[test]
    fn links_lead_to_the_sheets_that_print() {
        let to = |page| SheetLink {
            x_tenths: 0,
            y_tenths: 0,
            width_tenths: 100,
            height_tenths: 100,
            target: LinkTarget::Page { page, y_tenths: 40 },
        };
        let sheet = |links| SheetImage {
            width: 100,
            height: 100,
            rgb: vec![255; 100 * 100 * 3],
            links,
            ..SheetImage::default()
        };
        let sheets = [sheet(vec![to(1), to(2)]), sheet(Vec::new()), sheet(vec![to(0)])];
        let chosen = chosen_sheets(&sheets, &[2, 0]);
        assert_eq!(chosen[0].links[0].target, LinkTarget::Page { page: 1, y_tenths: 40 });
        assert_eq!(
            chosen[1].links.iter().map(|link| &link.target).collect::<Vec<_>>(),
            [&LinkTarget::Page { page: 0, y_tenths: 40 }],
            "the page that is not printed is no place to go"
        );
        assert_eq!(reduced_sheet(chosen[0].clone(), 2).links[0].width_tenths, 50);

        let pdf = write_pdf(
            &chosen,
            None,
            &PrintSettings::default().geometry(),
            100,
            None,
            PdfLayout::default(),
        );
        let text = String::from_utf8_lossy(&pdf);
        assert!(
            text.contains("/Dest [6 0 R /XYZ "),
            "the first sheet leads to the second"
        );
        assert!(text.contains("/Dest [4 0 R /XYZ "), "and back");
    }
}
