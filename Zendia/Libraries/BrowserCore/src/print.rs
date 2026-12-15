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

/// One sheet's picture: RGB rows, `width` × `height`, plus optional invisible text runs for PDF search/selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SheetImage {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
    pub text_runs: Vec<SheetTextRun>,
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
        text_runs: Vec::new(),
    }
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
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageTexts {
    pub title: String,
    pub url: String,
    pub date: String,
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

/// Writes the pages as a PDF: each inside its margins, scaled to the printable width (`content_width_px` pixels
/// across), `layout.pages_per_sheet` to a sheet of paper, with the headers and footers when `texts` is given.
pub fn write_pdf(
    pages: &[SheetImage],
    geometry: &PageGeometry,
    content_width_px: usize,
    texts: Option<&PageTexts>,
    layout: PdfLayout,
) -> Vec<u8> {
    let (mut cols, mut rows, turn) = pages_per_sheet_grid(layout.pages_per_sheet);
    let per_sheet = cols * rows;
    let (sheet_w, sheet_h) = if turn {
        (geometry.page_height_pt, geometry.page_width_pt)
    } else {
        (geometry.page_width_pt, geometry.page_height_pt)
    };
    // NB: The grid runs along the sheet's long side: landscape pages turned onto an upright sheet stack.
    if (sheet_h > sheet_w) != (rows > cols) && cols != rows {
        std::mem::swap(&mut cols, &mut rows);
    }
    let sheet_count = pages.len().div_ceil(per_sheet).max(1);
    let mut out: Vec<u8> = Vec::new();
    let mut offsets: Vec<usize> = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n");
    // Objects: 1 catalog, 2 pages, 3 font, then each sheet's page and contents, then each page's image.
    let sheet_ids: Vec<usize> = (0..sheet_count).map(|i| 4 + i * 2).collect();
    let image_ids: Vec<usize> = (0..pages.len()).map(|i| 4 + sheet_count * 2 + i).collect();
    let object = |out: &mut Vec<u8>, offsets: &mut Vec<usize>, body: &[u8]| {
        offsets.push(out.len());
        let id = offsets.len();
        out.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    };
    object(&mut out, &mut offsets, b"<< /Type /Catalog /Pages 2 0 R >>");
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
    let [top_m, right_m, bottom_m, left_m] = geometry.margins_pt;
    let points_per_px = (geometry.page_width_pt - left_m - right_m) / content_width_px.max(1) as f64;
    // A page's box in its cell of the sheet, as the page would be on a sheet of its own, scaled.
    let cell_w = sheet_w / cols as f64;
    let cell_h = sheet_h / rows as f64;
    let fit = (cell_w / geometry.page_width_pt).min(cell_h / geometry.page_height_pt);
    for (sheet, sheet_id) in sheet_ids.iter().enumerate() {
        let first = sheet * per_sheet;
        let on_sheet: Vec<usize> = (first..(first + per_sheet).min(pages.len())).collect();
        let xobjects: String = on_sheet
            .iter()
            .map(|i| format!("/Im{i} {} 0 R ", image_ids[*i]))
            .collect();
        object(
            &mut out,
            &mut offsets,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {sheet_w:.2} {sheet_h:.2}] /Resources << /Font << /F1 3 0 R >> \
                 /XObject << {xobjects}>> >> /Contents {} 0 R >>",
                sheet_id + 1
            )
            .as_bytes(),
        );
        let mut content = String::new();
        for (slot, index) in on_sheet.iter().enumerate() {
            let image = &pages[*index];
            let (col, row) = (slot % cols, slot / cols);
            // The page's own box, centred in its cell.
            let box_w = geometry.page_width_pt * fit;
            let box_h = geometry.page_height_pt * fit;
            let box_x = col as f64 * cell_w + (cell_w - box_w) / 2.0;
            let box_y = sheet_h - (row as f64 * cell_h + (cell_h - box_h) / 2.0) - box_h;
            let image_w = image.width as f64 * points_per_px * fit;
            let image_h = image.height as f64 * points_per_px * fit;
            let x = box_x + left_m * fit;
            let y = box_y + box_h - top_m * fit - image_h;
            let _ = writeln!(
                content,
                "q {image_w:.3} 0 0 {image_h:.3} {x:.3} {y:.3} cm /Im{index} Do Q"
            );
            // Invisible searchable/selectable text layer (`3 Tr` = neither fill nor stroke) aligned over the sheet raster.
            if !image.text_runs.is_empty() {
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
            if per_sheet > 1 {
                // A thin frame shows where each page is.
                let _ = writeln!(
                    content,
                    "q 0.8 0.8 0.8 RG 0.5 w {box_x:.2} {box_y:.2} {box_w:.2} {box_h:.2} re S Q"
                );
            }
        }
        if let Some(texts) = texts
            && top_m.min(bottom_m) >= 14.0
        {
            let size = 8.5;
            let usable = sheet_w - left_m - right_m;
            let header_y = sheet_h - top_m / 2.0 - size / 3.0;
            let footer_y = bottom_m / 2.0 - size / 3.0;
            let text = |content: &mut String, raw: &str, y: f64, right_aligned: bool, room: f64| {
                let fitted = fit_text(raw, room, size);
                if fitted.is_empty() {
                    return;
                }
                let x = if right_aligned {
                    sheet_w - right_m - text_width(&fitted, size)
                } else {
                    left_m
                };
                let _ = writeln!(
                    content,
                    "BT /F1 {size} Tf 0.27 0.27 0.27 rg {x:.2} {y:.2} Td ({}) Tj ET",
                    pdf_string(&fitted)
                );
            };
            text(&mut content, &texts.title, header_y, false, usable * 0.55);
            text(&mut content, &texts.url, header_y, true, usable * 0.42);
            text(
                &mut content,
                &format!("{} of {sheet_count}", sheet + 1),
                footer_y,
                false,
                usable * 0.4,
            );
            text(&mut content, &texts.date, footer_y, true, usable * 0.4);
        }
        let compressed = deflate(content.as_bytes());
        let mut body = format!("<< /Length {} /Filter /FlateDecode >>\nstream\n", compressed.len()).into_bytes();
        body.extend_from_slice(&compressed);
        body.extend_from_slice(b"\nendstream");
        object(&mut out, &mut offsets, &body);
    }
    for image in pages {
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

/// Helvetica's average glyph width, enough to keep a header inside its share of the line.
fn text_width(text: &str, size: f64) -> f64 {
    text.chars().count() as f64 * size * 0.52
}

/// `text` shortened with an ellipsis to fit `room` points.
fn fit_text(text: &str, room: f64, size: f64) -> String {
    let text = text.trim();
    if text_width(text, size) <= room {
        return text.to_string();
    }
    let keep = ((room / (size * 0.52)) as usize).saturating_sub(1);
    let mut short: String = text.chars().take(keep).collect();
    short.push('\u{2026}');
    short
}

/// A PDF literal string in WinAnsiEncoding: what Latin-1 cannot say becomes "?" (Helvetica has no other glyphs).
fn pdf_string(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '(' | ')' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\u{2026}' => out.push_str("\\205"),
            '\u{2013}' => out.push_str("\\226"),
            '\u{2014}' => out.push_str("\\227"),
            '\u{2018}' => out.push_str("\\221"),
            '\u{2019}' => out.push_str("\\222"),
            '\u{201c}' => out.push_str("\\223"),
            '\u{201d}' => out.push_str("\\224"),
            c if (' '..='~').contains(&c) => out.push(c),
            c if (c as u32) >= 0xa0 && (c as u32) <= 0xff => {
                let _ = write!(out, "\\{:03o}", c as u32);
            }
            _ => out.push('?'),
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
            text_runs: Vec::new(),
        };
        let geometry = PrintSettings::default().geometry();
        let texts = PageTexts {
            title: "Caf\u{e9} (menu)".to_string(),
            url: "https://example.org/".to_string(),
            date: "12/10/2026".to_string(),
        };
        let pdf = write_pdf(
            &[sheet.clone(), sheet.clone()],
            &geometry,
            2,
            Some(&texts),
            PdfLayout::default(),
        );
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.starts_with("%PDF-1.4"));
        assert!(text.contains("/Count 2"));
        assert!(text.ends_with("%%EOF\n"));
        assert_eq!(text.matches("/Type /Page ").count(), 2);
        // Four pages two to a sheet: two sheets, turned sideways, in grey.
        let pdf = write_pdf(
            &[sheet.clone(), sheet.clone(), sheet.clone(), sheet],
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
        };
        let geometry = PrintSettings::default().geometry();
        let pdf = write_pdf(&[sheet], &geometry, 400, None, PdfLayout::default());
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
}
