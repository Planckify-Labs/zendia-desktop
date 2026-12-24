/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Printing (`print.rs` in the core): the print dialog's page is copied (scripts left out, its stylesheets read as on
//! paper), loaded into a hidden view at the paper's width, pictured, and cut into sheets between lines of text. The
//! sheets make the dialog's preview, and the PDF that Print saves or hands to CUPS (`lp`). A PDF tab prints its own
//! pages instead, a sheet to each.

mod text;

use crate::hub_adapter::{HubTabAdapter, PageCapture, PageCaptureRequest, WIDEST_CAPTURE, device_rect};
use base64::Engine as _;
use hub_protocol::Compositing_PageCaptureFormat;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use zendia_automation::{AutomationRequest, AutomationResponse, PdfLayer};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::model::TabId;
use zendia_browser_core::pdf_import::PdfDocument;
use zendia_browser_core::pdf_tab::{PdfTabDocument, TabTarget};
use zendia_browser_core::print::{
    self, Destination, EnginePages, LinkTarget, PageGeometry, PageTexts, PdfLayout, PrintSettings, RenderInfo,
    SheetImage, SheetLink, SheetsDocument,
};
use zendia_browser_core::stub::StubBackend;

/// How sharp the sheets are: device pixels per CSS pixel (192 dpi at 100%).
const PRINT_DPR: f64 = 2.0;
const LEAST_DPR: f64 = 0.5;
/// The most pixels the sheets of a page are kept with, and are pictured with at once (about 240 MB of RGBA).
const MOST_PIXELS: f64 = 60_000_000.0;
/// The most rows of pixels the engine writes as a document (`Web::maximum_vector_screenshot_dimension`): about 500
/// sheets.
const MOST_ROWS: usize = 1 << 20;
/// The width of a preview picture of a sheet.
const PREVIEW_WIDTH: usize = 420;

/// A rendered job: its sheets, how wide the printable area is in their pixels, and their previews (PNG, with
/// their size).
pub struct RenderedJob {
    pub sheets: Vec<SheetImage>,
    /// The same sheets with their text and shapes, unless there are only pictures of them.
    pub document: Option<SheetsDocument>,
    pub content_width_px: usize,
    /// The page the user was reading.
    pub current_page: usize,
    pub has_selection: bool,
    pub previews: Vec<(freya::prelude::Bytes, u32, u32)>,
}

fn jobs() -> &'static Mutex<HashMap<u64, Arc<RenderedJob>>> {
    static JOBS: OnceLock<Mutex<HashMap<u64, Arc<RenderedJob>>>> = OnceLock::new();
    JOBS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Puts a rendered job in place (the gallery's sample).
pub fn insert_job(job: u64, rendered: RenderedJob) {
    jobs()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(job, Arc::new(rendered));
}

/// A sample sheet for the gallery: lines of "text" on white, `index` darker bars at its top.
pub fn sample_job(pages: usize) -> RenderedJob {
    let (width, height) = (720usize, 960usize);
    let sheets: Vec<SheetImage> = (0..pages)
        .map(|index| {
            let mut rgb = vec![255u8; width * height * 3];
            for y in 0..height {
                let line = y % 28;
                let heading = index == 0 && y < 70;
                let ink = heading && (20..56).contains(&y) || !heading && (8..18).contains(&line) && y > 90;
                if !ink {
                    continue;
                }
                let end = if heading { 420 } else { width - 60 - (y * 37 % 180) };
                for x in 48..end {
                    let i = (y * width + x) * 3;
                    let shade = if heading { 40 } else { 110 };
                    rgb[i..i + 3].copy_from_slice(&[shade, shade, shade + 10]);
                }
            }
            SheetImage {
                width,
                height,
                rgb,
                ..Default::default()
            }
        })
        .collect();
    let previews = sheets.iter().map(|sheet| preview_png(sheet, height, false)).collect();
    RenderedJob {
        sheets,
        document: None,
        content_width_px: width,
        current_page: 0,
        has_selection: false,
        previews,
    }
}

/// The newest job's previews, for the dialog.
pub fn job(job: u64) -> Option<Arc<RenderedJob>> {
    jobs()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&job)
        .cloned()
}

/// Releases all rendered print sheets, previews, and PDFs (reclaiming up to ~240 MB) once the print dialog closes.
pub fn clear_jobs() {
    jobs().lock().unwrap_or_else(|error| error.into_inner()).clear();
}

/// Renders `tab_id`'s page for `settings` on a worker thread, and tells the core.
pub fn render(adapter: Arc<HubTabAdapter>, core: Arc<StubBackend>, tab_id: TabId, job: u64, settings: PrintSettings) {
    let _ = std::thread::Builder::new()
        .name("zendia-print-render".into())
        .spawn(move || {
            core.feed_print_printers(list_printers());
            let result = render_job(&adapter, &core, tab_id, &settings);
            let still_wanted = core
                .model()
                .print_dialog
                .as_ref()
                .is_some_and(|dialog| dialog.job == job);
            let mut store = jobs().lock().unwrap_or_else(|error| error.into_inner());
            // NB: Only the newest job is kept; its sheets are large.
            store.retain(|id, _| *id > job);
            let answer = match result {
                Ok(rendered) => {
                    let info = RenderInfo {
                        pages: rendered.sheets.len(),
                        current_page: rendered.current_page,
                        has_selection: rendered.has_selection,
                    };
                    if still_wanted {
                        store.insert(job, Arc::new(rendered));
                    }
                    Ok(info)
                }
                Err(error) => {
                    eprintln!("zendia: printing failed: {error}");
                    Err(error)
                }
            };
            drop(store);
            core.feed_print_rendered(job, answer);
        });
}

fn render_job(
    adapter: &HubTabAdapter,
    core: &StubBackend,
    tab_id: TabId,
    settings: &PrintSettings,
) -> Result<RenderedJob, String> {
    let view_id = core
        .model()
        .tab(tab_id)
        .and_then(|tab| tab.view_id)
        .ok_or("The page is not loaded")?;
    let geometry = settings.geometry();
    if !settings.simplify
        && let Some(rendered) = render_pdf(adapter, view_id, settings, &geometry)?
    {
        return Ok(rendered);
    }
    let marker = format!("{:x}", u128::from(view_id) ^ rand_seed());
    let (html, has_selection, scroll_fraction) = if settings.simplify {
        (simplified_copy(adapter, core, view_id)?, false, 0.0)
    } else {
        page_copy(adapter, view_id, settings.selection_only)?
    };
    let html = with_marker(&html, &marker);

    // NB: A page whose sheets are very large is laid out less sharply, so that two of them can be pictured at once.
    let dpr = (MOST_PIXELS / (geometry.content_width_css * geometry.content_height_css * 2.0))
        .sqrt()
        .clamp(LEAST_DPR, PRINT_DPR);
    let print_view = adapter
        .create_print_view(html, geometry.content_width_css, geometry.content_height_css, dpr)
        .ok_or("Could not open the print view")?;
    let result = wait_for_copy(adapter, print_view, settings, &marker)
        .and_then(|copy| capture_copy(adapter, print_view, settings, &geometry, dpr, &copy));
    adapter.destroy_print_view(print_view);
    let CapturedCopy {
        sheets,
        content_width_px,
        document,
    } = result?;

    let sheet_rows = sheets.iter().map(|sheet| sheet.height).max().unwrap_or(1);
    let sheet_rows = sheet_rows
        .max((geometry.content_height_css / geometry.content_width_css * content_width_px as f64).floor() as usize);
    let previews = sheets
        .iter()
        .map(|sheet| preview_png(sheet, sheet_rows, !settings.color))
        .collect();
    let current_page = ((scroll_fraction * sheets.len() as f64) as usize).min(sheets.len().saturating_sub(1));
    Ok(RenderedJob {
        current_page,
        has_selection,
        content_width_px,
        sheets,
        document,
        previews,
    })
}

/// A PDF tab's own pages, a sheet to each, or `None` when the tab is not the PDF viewer.
fn render_pdf(
    adapter: &HubTabAdapter,
    view_id: u64,
    settings: &PrintSettings,
    geometry: &PageGeometry,
) -> Result<Option<RenderedJob>, String> {
    let shape = geometry.content_height_css / geometry.content_width_css;
    let across = |width: f64| (width, (width * shape).round());
    // Windows prints the pictures, so they have to be sharp. Elsewhere they are for the preview.
    let (width, height) = across(if cfg!(target_os = "windows") {
        geometry.content_width_css * PRINT_DPR
    } else {
        PREVIEW_WIDTH as f64
    });
    let Some(mut capture) = capture_pdf(adapter, view_id, width, height, true)? else {
        return Ok(None);
    };
    let [top, right, bottom, left] = geometry.margins_pt;
    let area = (
        geometry.page_width_pt - left - right,
        geometry.page_height_pt - top - bottom,
    );
    let document = capture
        .document
        .take()
        .ok_or_else(|| "the viewer could not write it".to_string())
        .and_then(|bytes| PdfTabDocument::read(bytes, capture.sheets.len(), capture.rotation, &capture.layers))
        .inspect_err(|error| eprintln!("zendia: printing pictures of the PDF: {error}"))
        .ok();
    if let Some(document) = &document {
        for (index, sheet) in capture.sheets.iter_mut().enumerate() {
            let tenths = |points: f64| (points * width / area.0 * 10.0).round() as i32;
            sheet.links = document
                .links(index, area)
                .into_iter()
                .map(|link| SheetLink {
                    x_tenths: tenths(link.x),
                    y_tenths: tenths(link.y),
                    width_tenths: tenths(link.width),
                    height_tenths: tenths(link.height),
                    target: match link.target {
                        TabTarget::Address(address) => LinkTarget::Address(address),
                        TabTarget::Page { page, y } => LinkTarget::Page {
                            page,
                            y_tenths: tenths(y),
                        },
                    },
                })
                .collect();
        }
    } else {
        // As sharp as so many pictures can be.
        let pages = capture.sheets.len() as f64;
        let sharpest = (MOST_PIXELS / pages / shape).sqrt();
        let (sharp_width, sharp_height) = across(sharpest.min(geometry.content_width_css * PRINT_DPR).floor());
        if sharp_width > width {
            capture = capture_pdf(adapter, view_id, sharp_width, sharp_height, false)?
                .ok_or("The PDF is no longer in its tab")?;
        }
    }
    let previews = capture
        .sheets
        .iter()
        .map(|sheet| preview_png(sheet, sheet.height, !settings.color))
        .collect();
    Ok(Some(RenderedJob {
        content_width_px: capture.sheets.first().map_or(1, |sheet| sheet.width),
        current_page: 0,
        has_selection: false,
        sheets: capture.sheets,
        document: document.map(SheetsDocument::Tab),
        previews,
    }))
}

struct CapturedPdf {
    sheets: Vec<SheetImage>,
    document: Option<Vec<u8>>,
    rotation: u32,
    layers: Vec<PdfLayer>,
}

/// Has the PDF viewer draw its pages onto sheets of `width` by `height` pixels, and write the document when it is
/// wanted.
fn capture_pdf(
    adapter: &HubTabAdapter,
    view_id: u64,
    width: f64,
    height: f64,
    wants_document: bool,
) -> Result<Option<CapturedPdf>, String> {
    let request = AutomationRequest::PdfPrintCapture {
        width: width as u32,
        height: height as u32,
        wants_document,
    };
    let (pages, document_characters, rotation, layers) =
        match adapter.eval_automation_view_sync(view_id, request, Duration::from_secs(600)) {
            Ok(AutomationResponse::PdfPrintCapture {
                pages,
                document_characters,
                rotation,
                layers,
            }) => (pages as usize, document_characters as usize, rotation, layers),
            Ok(AutomationResponse::Message { text }) => return Err(text),
            _ => return Ok(None),
        };
    if pages == 0 {
        return Ok(None);
    }
    let lost = || "The PDF could not be prepared for printing".to_string();
    let most_characters = zendia_automation::PDF_PRINT_BATCH;
    let ask = |request| adapter.eval_automation_view_sync(view_id, request, Duration::from_secs(60));
    let mut sheets = Vec::with_capacity(pages);
    while sheets.len() < pages {
        let first = sheets.len() as u32;
        let request = AutomationRequest::PdfPrintPages { first, most_characters };
        let Ok(AutomationResponse::PdfPrintPages { pngs }) = ask(request) else {
            return Err(lost());
        };
        if pngs.is_empty() {
            return Err(lost());
        }
        for png in &pngs {
            sheets.push(sheet_of_picture(png, width as usize, height as usize).ok_or_else(lost)?);
        }
    }
    let mut base64 = String::with_capacity(document_characters);
    while base64.len() < document_characters {
        let first = base64.len() as u32;
        match ask(AutomationRequest::PdfPrintDocument { first, most_characters }) {
            Ok(AutomationResponse::PdfPrintDocument { base64: part }) if !part.is_empty() => base64.push_str(&part),
            _ => return Err(lost()),
        }
    }
    let document = (!base64.is_empty())
        .then(|| base64::engine::general_purpose::STANDARD.decode(&base64).ok())
        .flatten();
    Ok(Some(CapturedPdf {
        sheets,
        document,
        rotation,
        layers,
    }))
}

/// A sheet with a picture (a PNG data URL) at the top and in the middle.
fn sheet_of_picture(url: &str, width: usize, height: usize) -> Option<SheetImage> {
    let png = base64::engine::general_purpose::STANDARD
        .decode(url.strip_prefix("data:image/png;base64,")?)
        .ok()?;
    let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut pixels).ok()?;
    if info.color_type != png::ColorType::Rgba {
        return None;
    }
    let (picture_width, picture_height) = (info.width as usize, info.height as usize);
    let picture = print::sheet_image(&pixels, picture_width, (0, picture_height));
    let mut rgb = vec![255; width * height * 3];
    let shown = picture_width.min(width) * 3;
    let left = (width - picture_width.min(width)) / 2 * 3;
    for (row, source) in rgb
        .chunks_exact_mut(width * 3)
        .zip(picture.rgb.chunks_exact(picture_width * 3))
    {
        row[left..left + shown].copy_from_slice(&source[..shown]);
    }
    Some(SheetImage {
        width,
        height,
        rgb,
        ..Default::default()
    })
}

fn rand_seed() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos())
}

/// The page as a static copy, its stylesheets and `media` attributes read as on paper.
fn page_copy(adapter: &HubTabAdapter, view_id: u64, selection_only: bool) -> Result<(String, bool, f64), String> {
    let response = adapter.eval_automation_view_sync(
        view_id,
        AutomationRequest::SerializeForPrint { selection_only },
        Duration::from_secs(20),
    )?;
    let AutomationResponse::PrintSnapshot {
        html,
        sheets,
        has_selection,
        scroll_fraction,
        ..
    } = response
    else {
        return Err("The page did not answer".to_string());
    };
    Ok((fill_copy(&html, &sheets), has_selection, scroll_fraction))
}

/// Puts each stylesheet in its place and reads every `media` as on paper.
pub fn fill_copy(html: &str, sheets: &[String]) -> String {
    let mut out = String::with_capacity(html.len() + sheets.iter().map(String::len).sum::<usize>());
    let mut rest = html;
    const SHEET: &str = "<style data-zendia-print-sheet=\"";
    const MEDIA: &str = "data-zendia-print-media=\"";
    loop {
        let next_sheet = rest.find(SHEET);
        let next_media = rest.find(MEDIA);
        match (next_sheet, next_media) {
            (Some(s), media) if media.is_none_or(|m| s < m) => {
                out.push_str(&rest[..s]);
                let after = &rest[s + SHEET.len()..];
                let quote = after.find('"').unwrap_or(0);
                let index: usize = after[..quote].parse().unwrap_or(usize::MAX);
                let tag_end = after.find('>').map_or(after.len(), |p| p + 1);
                // The placeholder's own attributes (its media) stay on the style element.
                let attributes = &after[quote + 1..tag_end - 1];
                let close = after[tag_end..]
                    .find("</style>")
                    .map_or(tag_end, |p| tag_end + p + "</style>".len());
                out.push_str("<style");
                out.push_str(&media_attributes(attributes));
                out.push('>');
                if let Some(css) = sheets.get(index) {
                    // NB: A stylesheet's text cannot end its <style> element.
                    out.push_str(&print::stylesheet_for_print(css).replace("</style", "<\\/style"));
                }
                out.push_str("</style>");
                rest = &after[close..];
            }
            (_, Some(m)) => {
                out.push_str(&rest[..m]);
                let after = &rest[m + MEDIA.len()..];
                let quote = after.find('"').unwrap_or(after.len());
                out.push_str("media=\"");
                out.push_str(&print::media_for_print(&after[..quote]));
                out.push('"');
                rest = &after[(quote + 1).min(after.len())..];
            }
            _ => {
                out.push_str(rest);
                break;
            }
        }
    }
    out
}

fn media_attributes(attributes: &str) -> String {
    const MEDIA: &str = "data-zendia-print-media=\"";
    match attributes.find(MEDIA) {
        Some(at) => {
            let after = &attributes[at + MEDIA.len()..];
            let quote = after.find('"').unwrap_or(after.len());
            format!(" media=\"{}\"", print::media_for_print(&after[..quote]))
        }
        None => String::new(),
    }
}

fn with_marker(html: &str, marker: &str) -> String {
    // NB: The copy is pictured whole, so its viewport's scrollbar would print.
    let meta = format!(
        "<meta name=\"zendia-print\" content=\"{marker}\"><style>html, body {{ scrollbar-width: none !important; }}</style>"
    );
    match html.find("<head>") {
        Some(at) => format!("{}{meta}{}", &html[..at + "<head>".len()], &html[at + "<head>".len()..]),
        None => format!("{meta}{html}"),
    }
}

/// The page as Reader View simplifies it ("Simplify page").
fn simplified_copy(adapter: &HubTabAdapter, core: &StubBackend, view_id: u64) -> Result<String, String> {
    let response = adapter.eval_automation_view_sync(
        view_id,
        AutomationRequest::ExtractReaderArticle { for_simplify: true },
        Duration::from_secs(20),
    )?;
    let AutomationResponse::ReaderArticleExtracted {
        ok,
        error,
        url,
        title,
        byline,
        site_name,
        excerpt,
        dir,
        lang,
        length,
        content_html,
        blocks,
        text_plain_doc,
        ..
    } = response
    else {
        return Err("The page did not answer".to_string());
    };
    if !ok {
        return Err(error.unwrap_or_else(|| "This page cannot be simplified".to_string()));
    }
    let article = zendia_browser_core::reader::ReaderArticle::build(
        url,
        title,
        byline,
        site_name,
        excerpt,
        dir,
        lang,
        length,
        content_html,
        blocks,
        text_plain_doc,
    );
    let settings = core.model().settings.reader.clone();
    Ok(zendia_browser_core::reader::render_simplified_print_html(
        &article, &settings,
    ))
}

/// The print copy as it is laid out, in CSS pixels.
struct CopyLayout {
    width: f64,
    height: f64,
    breaks: Vec<f64>,
    text_runs: Vec<zendia_automation::PrintTextRun>,
    links: Vec<zendia_automation::PrintLink>,
}

/// Waits for the copy and measures it.
fn wait_for_copy(
    adapter: &HubTabAdapter,
    view_id: u64,
    settings: &PrintSettings,
    marker: &str,
) -> Result<CopyLayout, String> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if Instant::now() > deadline {
            return Err("The page took too long to lay out for printing".to_string());
        }
        match adapter.eval_automation_view_sync(
            view_id,
            AutomationRequest::PrintLayout {
                backgrounds: settings.backgrounds,
            },
            Duration::from_secs(15),
        ) {
            Ok(AutomationResponse::PrintLayout {
                width,
                height,
                breaks,
                marker: seen,
                text_runs,
                links,
            }) if seen == marker => {
                return Ok(CopyLayout {
                    width,
                    height,
                    breaks,
                    text_runs,
                    links,
                });
            }
            _ => std::thread::sleep(Duration::from_millis(250)),
        }
    }
}

struct CapturedCopy {
    sheets: Vec<SheetImage>,
    content_width_px: usize,
    document: Option<SheetsDocument>,
}

/// Pictures the copy a few sheets at a time, cuts it between lines, and has the engine write the sheets as a PDF.
fn capture_copy(
    adapter: &HubTabAdapter,
    view_id: u64,
    settings: &PrintSettings,
    geometry: &PageGeometry,
    dpr: f64,
    copy: &CopyLayout,
) -> Result<CapturedCopy, String> {
    let width = ((copy.width.max(geometry.content_width_css) * dpr).ceil() as u32).min(WIDEST_CAPTURE);
    let laid_out_rows = (copy.height.max(1.0) * dpr).ceil() as usize;
    let sheet_rows = ((geometry.content_height_css * dpr).floor() as usize).max(1);
    if laid_out_rows > MOST_ROWS {
        return Err(format!(
            "The page is too long to print ({} sheets)",
            laid_out_rows.div_ceil(sheet_rows)
        ));
    }
    let breaks: Vec<usize> = copy.breaks.iter().map(|y| (y * dpr).round() as usize).collect();
    // NB: The sheets of a long page are kept less sharp than they are pictured; the PDF has them as they are.
    let factor = ((f64::from(width) * laid_out_rows as f64 / MOST_PIXELS).sqrt().ceil() as usize).max(1);
    let window_rows = (MOST_PIXELS as usize / 2 / width as usize / sheet_rows).max(2) * sheet_rows;

    let mut sheets = Vec::new();
    let mut cuts: Vec<(usize, usize)> = Vec::new();
    let mut top = 0;
    let mut rows = laid_out_rows;
    let mut pictured_width = width;
    while top < rows {
        let wanted = window_rows.min(rows - top);
        let (part_width, part_rows, rgba) = adapter.capture_rows(view_id, width, top as u32, wanted as u32)?;
        let part_rows = part_rows as usize;
        if part_rows < wanted {
            // The document may end a rounding away from where its layout does, and nowhere before that.
            if part_rows == 0 || laid_out_rows - (top + part_rows) > (4.0 * dpr).ceil() as usize {
                return Err(format!(
                    "Only {} of the page's {laid_out_rows} rows could be pictured",
                    top + part_rows
                ));
            }
            rows = top + part_rows;
        }
        pictured_width = part_width;
        let part_breaks: Vec<usize> = breaks.iter().filter_map(|y| y.checked_sub(top)).collect();
        let part_width = part_width as usize;
        let settled = print::settled_sheets(
            print::cut_sheets(&rgba, part_width, part_rows, sheet_rows, &part_breaks),
            top + part_rows == rows,
        );
        if settled.is_empty() {
            return Err("The page could not be cut into sheets".to_string());
        }
        for cut in &settled {
            let on_page = (cut.0 + top, cut.1 + top);
            let mut sheet = print::sheet_image(&rgba, part_width, *cut);
            sheet.text_runs = print::slice_text_runs(
                copy.text_runs
                    .iter()
                    .map(|r| (r.x, r.y, r.w, r.h, r.font_size, r.text.as_str())),
                dpr,
                on_page,
            );
            sheet.links = print::slice_links(
                copy.links.iter().map(|l| (l.x, l.y, l.w, l.h, l.url.as_str())),
                dpr,
                on_page,
            );
            sheets.push(print::reduced_sheet(sheet, factor));
            cuts.push(on_page);
        }
        top = cuts.last().map_or(rows, |cut| cut.1);
    }

    let document = engine_document(adapter, view_id, settings, pictured_width, rows, &cuts)
        // The sheets print as pictures then, with their text to be found in them.
        .inspect_err(|error| eprintln!("zendia: printing pictures of the page: {error}"))
        .map(SheetsDocument::Engine)
        .ok();
    Ok(CapturedCopy {
        content_width_px: (geometry.content_width_css * dpr / factor as f64).round() as usize,
        sheets,
        document,
    })
}

/// The sheets as the engine writes them, with their text, shapes and fonts.
fn engine_document(
    adapter: &HubTabAdapter,
    view_id: u64,
    settings: &PrintSettings,
    width: u32,
    rows: usize,
    cuts: &[(usize, usize)],
) -> Result<PdfDocument, String> {
    let request = PageCaptureRequest {
        sheets: cuts
            .iter()
            .map(|(start, end)| device_rect(0, *start as u32, width, (end - start) as u32))
            .collect(),
        grayscale: !settings.color,
        ..PageCaptureRequest::new(
            Compositing_PageCaptureFormat::Pdf,
            Some(device_rect(0, 0, width, rows as u32)),
        )
    };
    let PageCapture::Document(pdf) = adapter.capture_page(view_id, request, Duration::from_secs(180))? else {
        return Err("The page came as a picture in place of a PDF".to_string());
    };
    let document = PdfDocument::read(pdf)?;
    if document.page_count() != cuts.len() {
        return Err(format!(
            "The PDF of the page has {} pages in place of {}",
            document.page_count(),
            cuts.len()
        ));
    }
    Ok(document)
}

/// A small picture of a sheet for the preview, on a white sheet of the paper's proportions.
fn preview_png(sheet: &SheetImage, sheet_rows: usize, grayscale: bool) -> (freya::prelude::Bytes, u32, u32) {
    let scale = PREVIEW_WIDTH as f64 / sheet.width.max(1) as f64;
    let width = PREVIEW_WIDTH;
    let height = ((sheet_rows.max(sheet.height)) as f64 * scale).round().max(1.0) as usize;
    let mut rgba = vec![255u8; width * height * 4];
    let shown = ((sheet.height as f64) * scale).round() as usize;
    for y in 0..shown.min(height) {
        let sy = ((y as f64 / scale) as usize).min(sheet.height.saturating_sub(1));
        for x in 0..width {
            let sx = ((x as f64 / scale) as usize).min(sheet.width.saturating_sub(1));
            let src = (sy * sheet.width + sx) * 3;
            let dst = (y * width + x) * 4;
            let pixel = &sheet.rgb[src..src + 3];
            if grayscale {
                let luma = (u32::from(pixel[0]) * 299 + u32::from(pixel[1]) * 587 + u32::from(pixel[2]) * 114) / 1000;
                rgba[dst..dst + 3].fill(luma as u8);
            } else {
                rgba[dst..dst + 3].copy_from_slice(pixel);
            }
        }
    }
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width as u32, height as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        if let Ok(mut writer) = encoder.write_header() {
            let _ = writer.write_image_data(&rgba);
        }
    }
    (freya::prelude::Bytes::from(out), width as u32, height as u32)
}

/// Available system printers: Windows Print Spooler (`EnumPrintersW`) on Windows, CUPS (`lpstat -e`) elsewhere.
pub fn list_printers() -> Vec<String> {
    #[cfg(target_os = "windows")]
    {
        zendia_browser_core::windows_printing::list_printers()
    }
    #[cfg(not(target_os = "windows"))]
    {
        // NB: The preview is drawn after this, and `lpstat` waits long for a print server that is away.
        let mut lpstat = std::process::Command::new("lpstat");
        zendia_browser_core::bounded::output_within(lpstat.arg("-e"), std::time::Duration::from_secs(3))
            .ok()
            .filter(|output| output.status.success())
            .map(|output| {
                String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// Saves job `job` as a PDF, or sends it to the printer, on a worker thread; tells the core.
pub fn output(core: Arc<StubBackend>, job: u64, settings: PrintSettings, title: String, url: String) {
    let _ = std::thread::Builder::new()
        .name("zendia-print-output".into())
        .spawn(move || {
            let result = output_job(&core, job, &settings, &title, &url);
            if let Err(error) = &result
                && !error.is_empty()
            {
                eprintln!("zendia: printing failed: {error}");
            }
            core.feed_print_finished(job, result);
        });
}

fn pdf_of(
    rendered: &RenderedJob,
    chosen: &[usize],
    sheets: &[SheetImage],
    geometry: &PageGeometry,
    texts: Option<&PageTexts>,
    layout: PdfLayout,
) -> Vec<u8> {
    let engine_pages = rendered.document.as_ref().map(|document| EnginePages {
        document,
        wanted: chosen,
    });
    print::write_pdf(sheets, engine_pages, geometry, rendered.content_width_px, texts, layout)
}

/// A page as a PDF of its own, for Save Page As: on the paper Print is set to, with its backgrounds, and without
/// headers and footers.
pub fn page_as_pdf(adapter: &HubTabAdapter, core: &StubBackend, tab_id: TabId) -> Result<Vec<u8>, String> {
    let settings = PrintSettings {
        backgrounds: true,
        headers_footers: false,
        ..core.settings_of_new_print()
    };
    let rendered = render_job(adapter, core, tab_id, &settings)?;
    let all: Vec<usize> = (0..rendered.sheets.len()).collect();
    Ok(pdf_of(
        &rendered,
        &all,
        &rendered.sheets,
        &settings.geometry(),
        None,
        PdfLayout::default(),
    ))
}

fn output_job(
    core: &StubBackend,
    job_id: u64,
    settings: &PrintSettings,
    title: &str,
    url: &str,
) -> Result<Option<String>, String> {
    let rendered = job(job_id).ok_or("The preview is gone; open Print again")?;
    let chosen = settings.chosen_pages(rendered.sheets.len(), rendered.current_page)?;
    let sheets = print::chosen_sheets(&rendered.sheets, &chosen);
    let texts = settings.headers_footers.then(|| PageTexts {
        title: title.to_string(),
        url: url.to_string(),
        date: today(),
        outline: Some(text::outlined),
    });
    let geometry = settings.geometry();
    let layout = PdfLayout {
        pages_per_sheet: settings.pages_per_sheet,
        grayscale: !settings.color,
    };
    let pdf = pdf_of(&rendered, &chosen, &sheets, &geometry, texts.as_ref(), layout);
    match &settings.destination {
        Destination::SaveAsPdf => {
            let suggested = format!("{}.pdf", crate::save_page::file_name_for_title(title, url));
            let Some(path) = rfd::FileDialog::new()
                .set_directory(zendia_browser_core::downloads_store::default_user_downloads_dir())
                .set_file_name(&suggested)
                .add_filter("PDF", &["pdf"])
                .save_file()
            else {
                return Err(String::new());
            };
            let path = with_pdf_extension(path);
            std::fs::write(&path, &pdf).map_err(|error| format!("Could not save the PDF: {error}"))?;
            crate::save_page::record_file(core, &path, url);
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string();
            Ok(Some(format!("Saved \u{201c}{name}\u{201d}")))
        }
        Destination::Printer(printer) => {
            #[cfg(target_os = "windows")]
            {
                let doc_title = if title.trim().is_empty() { url } else { title };
                zendia_browser_core::windows_printing::print(
                    printer,
                    &zendia_browser_core::windows_printing::Printout {
                        pdf: &pdf,
                        pages: &sheets,
                        geometry: &geometry,
                        content_width_px: rendered.content_width_px,
                        texts: texts.as_ref(),
                        settings,
                        title: doc_title,
                    },
                )?;
                Ok(Some(format!("Sent to {printer}")))
            }
            #[cfg(not(target_os = "windows"))]
            {
                let file = std::env::temp_dir().join(format!("zendia-print-{job_id}.pdf"));
                std::fs::write(&file, &pdf).map_err(|error| format!("Could not prepare the printout: {error}"))?;
                let output = std::process::Command::new("lp")
                    .arg("-d")
                    .arg(printer)
                    .arg("-n")
                    .arg(settings.copies.to_string())
                    .arg("-o")
                    .arg(format!("media={}", settings.paper.cups_media()))
                    .arg("-o")
                    .arg(format!("sides={}", settings.two_sided.cups_sides()))
                    .arg("-o")
                    .arg(if settings.color {
                        "print-color-mode=color"
                    } else {
                        "print-color-mode=monochrome"
                    })
                    .arg("-t")
                    .arg(if title.trim().is_empty() { url } else { title })
                    .arg(&file)
                    .output();
                let _ = std::fs::remove_file(&file);
                match output {
                    Ok(output) if output.status.success() => Ok(Some(format!("Sent to {printer}"))),
                    Ok(output) => Err(format!(
                        "The printer did not take it: {}",
                        String::from_utf8_lossy(&output.stderr).trim()
                    )),
                    Err(error) => Err(format!("Could not reach the printing system: {error}")),
                }
            }
        }
    }
}

fn with_pdf_extension(path: PathBuf) -> PathBuf {
    if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("pdf")) {
        path
    } else {
        path.with_extension("pdf")
    }
}

/// Today's local date as the footer shows it (`12/10/2026`, Firefox's short date).
fn today() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let days = (now + zendia_browser_core::privacy::local_utc_offset_secs()).div_euclid(86_400);
    let (year, month, day) = zendia_browser_core::history::civil_from_days(days);
    format!("{month}/{day}/{year}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_copy_gets_its_stylesheets_read_as_on_paper() {
        let html = r#"<html><head><style data-zendia-print-sheet="0" data-zendia-print-media="screen"></style><link href="https://cdn.test/a.css" rel="stylesheet" data-zendia-print-media="print"><style data-zendia-print-sheet="1"></style></head><body></body></html>"#;
        let sheets = vec![
            ".a { color: red }".to_string(),
            "@media print { nav { display: none } } x { content: '</style>' }".to_string(),
        ];
        let filled = fill_copy(html, &sheets);
        assert!(
            filled.contains(r#"<style media="print">.a { color: red }</style>"#),
            "{filled}"
        );
        assert!(filled.contains(r#"rel="stylesheet" media="all">"#), "{filled}");
        assert!(filled.contains("@media all { nav { display: none } }"), "{filled}");
        assert!(!filled.contains("data-zendia-print"), "{filled}");
        assert!(filled.contains("<\\/style>"));
        assert!(
            with_marker("<html><head></head></html>", "m1")
                .contains(r#"<head><meta name="zendia-print" content="m1">"#)
        );
    }
}
