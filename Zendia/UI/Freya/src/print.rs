/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Printing (`print.rs` in the core): the print dialog's page is copied (scripts left out, its stylesheets read as on
//! paper), loaded into a hidden view at the paper's width, pictured, and cut into sheets between lines of text. The
//! sheets make the dialog's preview, and the PDF that Print saves or hands to CUPS (`lp`).

use crate::hub_adapter::HubTabAdapter;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use zendia_automation::{AutomationRequest, AutomationResponse};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::model::TabId;
use zendia_browser_core::print::{self, Destination, PageTexts, PdfLayout, PrintSettings, RenderInfo, SheetImage};
use zendia_browser_core::stub::StubBackend;

/// How sharp the sheets are: device pixels per CSS pixel (192 dpi at 100%).
const PRINT_DPR: f64 = 2.0;
/// The most pixels a rendered page may have before it is pictured less sharply (about 240 MB of RGBA).
const MOST_PIXELS: f64 = 60_000_000.0;
/// The width of a preview picture of a sheet.
const PREVIEW_WIDTH: usize = 420;

/// A rendered job: its sheets, how wide the printable area is in their pixels, and their previews (PNG, with
/// their size).
pub struct RenderedJob {
    pub sheets: Vec<SheetImage>,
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
                text_runs: Vec::new(),
            }
        })
        .collect();
    let previews = sheets.iter().map(|sheet| preview_png(sheet, height)).collect();
    RenderedJob {
        sheets,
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

/// Renders `tab_id`'s page for `settings` on a worker thread, and tells the core.
pub fn render(adapter: Arc<HubTabAdapter>, core: Arc<StubBackend>, tab_id: TabId, job: u64, settings: PrintSettings) {
    let _ = std::thread::Builder::new()
        .name("zendia-print-render".into())
        .spawn(move || {
            core.feed_print_printers(list_printers());
            let result = render_job(&adapter, &core, tab_id, &settings);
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
                    store.insert(job, Arc::new(rendered));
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
    // A PDF prints its own pages, as the viewer's pdf.js renders them for printing (as Firefox prints a PDF).
    let geometry = settings.geometry();
    let pdf = if settings.simplify {
        None
    } else {
        pdf_pages(adapter, view_id)?
    };
    let marker = format!("{:x}", u128::from(view_id) ^ rand_seed());
    let (html, has_selection, scroll_fraction) = if let Some(pages) = &pdf {
        (
            pdf_copy(pages, geometry.content_width_css, geometry.content_height_css),
            false,
            0.0,
        )
    } else if settings.simplify {
        (simplified_copy(adapter, core, view_id)?, false, 0.0)
    } else {
        page_copy(adapter, view_id, settings.selection_only)?
    };
    let html = with_marker(&html, &marker);

    let print_view = adapter
        .create_print_view(html, geometry.content_width_css, geometry.content_height_css, PRINT_DPR)
        .ok_or("Could not open the print view")?;
    let result = picture_copy(
        adapter,
        print_view,
        settings,
        &marker,
        geometry.content_width_css,
        geometry.content_height_css,
    );
    adapter.destroy_print_view(print_view);
    let (rgba, width, height, dpr, breaks, text_runs) = result?;

    let sheet_rows = (geometry.content_height_css * dpr).floor() as usize;
    let breaks: Vec<usize> = breaks.iter().map(|y| (y * dpr).round() as usize).collect();
    let cuts = print::cut_sheets(&rgba, width, height, sheet_rows, &breaks);
    let sheets: Vec<SheetImage> = cuts
        .iter()
        .map(|rows| {
            let mut sheet = print::sheet_image(&rgba, width, *rows);
            sheet.text_runs = print::slice_text_runs(
                text_runs
                    .iter()
                    .map(|r| (r.x, r.y, r.w, r.h, r.font_size, r.text.as_str())),
                dpr,
                *rows,
            );
            sheet
        })
        .collect();
    let previews = sheets.iter().map(|sheet| preview_png(sheet, sheet_rows)).collect();
    let current_page = ((scroll_fraction * sheets.len() as f64) as usize).min(sheets.len().saturating_sub(1));
    Ok(RenderedJob {
        current_page,
        has_selection,
        content_width_px: (geometry.content_width_css * dpr).round() as usize,
        sheets,
        previews,
    })
}

/// A PDF tab's pages for printing (PNG data URLs), or `None` when the tab is not the PDF viewer. The viewer draws
/// them at its page width, behind the dialog, and goes back to the zoom and place the user had.
fn pdf_pages(adapter: &HubTabAdapter, view_id: u64) -> Result<Option<Vec<String>>, String> {
    let pages = match adapter.eval_automation_view_sync(
        view_id,
        AutomationRequest::PdfPrintCapture { render: true },
        Duration::from_secs(180),
    ) {
        Ok(AutomationResponse::PdfPrintCapture { pages }) => pages,
        Ok(AutomationResponse::Message { text }) => return Err(text),
        _ => return Ok(None),
    };
    if pages == 0 {
        return Ok(None);
    }
    (0..pages)
        .map(|index| {
            match adapter.eval_automation_view_sync(
                view_id,
                AutomationRequest::PdfPrintPage { index },
                Duration::from_secs(30),
            ) {
                Ok(AutomationResponse::PdfPrintPage { png }) if png.starts_with("data:image/") => Ok(png),
                _ => Err("The PDF could not be prepared for printing".to_string()),
            }
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

/// A PDF's pages as a print copy: each page fitted into a box the size of the printable area, a page break after
/// each, so the sheets are its pages.
fn pdf_copy(pages: &[String], width_css: f64, height_css: f64) -> String {
    let mut html = format!(
        "<!DOCTYPE html><html><head><style>html, body {{ margin: 0; background: #fff; }} \
         .page {{ width: {width_css}px; height: {height_css}px; display: flex; justify-content: center; \
         align-items: flex-start; break-after: page; overflow: hidden; }} \
         .page img {{ max-width: 100%; max-height: 100%; object-fit: contain; }}</style></head><body>"
    );
    for page in pages {
        html.push_str("<div class=\"page\"><img src=\"");
        html.push_str(page);
        html.push_str("\"></div>");
    }
    html.push_str("</body></html>");
    html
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

type Picture = (
    Vec<u8>,
    usize,
    usize,
    f64,
    Vec<f64>,
    Vec<zendia_automation::PrintTextRun>,
);

/// Waits for the copy, measures it and pictures it whole.
fn picture_copy(
    adapter: &HubTabAdapter,
    view_id: u64,
    settings: &PrintSettings,
    marker: &str,
    width_css: f64,
    height_css: f64,
) -> Result<Picture, String> {
    let deadline = Instant::now() + Duration::from_secs(30);
    let (layout_height, breaks, text_runs) = loop {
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
                height,
                breaks,
                marker: seen,
                text_runs,
                ..
            }) if seen == marker => {
                break (height, breaks, text_runs);
            }
            _ => std::thread::sleep(Duration::from_millis(250)),
        }
    };
    // NB: A long page is pictured less sharply rather than not at all.
    let mut dpr = PRINT_DPR;
    let pixels = width_css * layout_height.max(height_css) * dpr * dpr;
    if pixels > MOST_PIXELS {
        dpr = (MOST_PIXELS / (width_css * layout_height.max(1.0))).sqrt().max(0.75);
        adapter.set_print_view_size(view_id, width_css, height_css, dpr);
        std::thread::sleep(Duration::from_millis(400));
    }
    let request = adapter.request_screenshot(view_id, true);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(result) = adapter.take_screenshot_result(request) {
            let (width, height, rgba) = result.ok_or("The page could not be pictured")?;
            return Ok((rgba, width as usize, height as usize, dpr, breaks, text_runs));
        }
        if Instant::now() > deadline {
            return Err("The page could not be pictured".to_string());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A small picture of a sheet for the preview, on a white sheet of the paper's proportions.
fn preview_png(sheet: &SheetImage, sheet_rows: usize) -> (freya::prelude::Bytes, u32, u32) {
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
            rgba[dst..dst + 3].copy_from_slice(&sheet.rgb[src..src + 3]);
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
        windows_list_printers()
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::process::Command::new("lpstat")
            .arg("-e")
            .output()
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

#[cfg(target_os = "windows")]
fn windows_list_printers() -> Vec<String> {
    use windows_sys::Win32::Graphics::Printing::{
        EnumPrintersW, GetDefaultPrinterW, PRINTER_ENUM_CONNECTIONS, PRINTER_ENUM_LOCAL, PRINTER_INFO_4W,
    };

    let mut default_len: u32 = 0;
    let default_name = unsafe {
        GetDefaultPrinterW(std::ptr::null_mut(), &mut default_len);
        if default_len > 1 {
            let mut buf = vec![0u16; default_len as usize];
            if GetDefaultPrinterW(buf.as_mut_ptr(), &mut default_len) != 0 {
                let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                Some(String::from_utf16_lossy(&buf[..end]))
            } else {
                None
            }
        } else {
            None
        }
    };

    let flags = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
    let mut needed: u32 = 0;
    let mut returned: u32 = 0;
    unsafe {
        EnumPrintersW(flags, std::ptr::null_mut(), 4, std::ptr::null_mut(), 0, &mut needed, &mut returned);
    }
    if needed == 0 {
        return default_name.into_iter().collect();
    }
    let mut buf = vec![0u8; needed as usize];
    let ok = unsafe {
        EnumPrintersW(
            flags,
            std::ptr::null_mut(),
            4,
            buf.as_mut_ptr(),
            needed,
            &mut needed,
            &mut returned,
        )
    };
    if ok == 0 {
        return default_name.into_iter().collect();
    }
    let infos = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<PRINTER_INFO_4W>(), returned as usize) };
    let mut names: Vec<String> = Vec::new();
    for info in infos {
        if info.pPrinterName.is_null() {
            continue;
        }
        let mut len = 0usize;
        while unsafe { *info.pPrinterName.add(len) } != 0 {
            len += 1;
        }
        let name = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(info.pPrinterName, len) });
        if !name.trim().is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    if let Some(def) = default_name
        && let Some(pos) = names.iter().position(|n| n.eq_ignore_ascii_case(&def))
    {
        let item = names.remove(pos);
        names.insert(0, item);
    }
    names
}

#[cfg(target_os = "windows")]
fn windows_print_sheets(
    printer: &str,
    sheets: &[SheetImage],
    settings: &PrintSettings,
    doc_title: &str,
) -> Result<Option<String>, String> {
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateDCW, DIB_RGB_COLORS, DeleteDC, GetDeviceCaps, HORZRES,
        SRCCOPY, StretchDIBits, VERTRES,
    };
    use windows_sys::Win32::Storage::Xps::{DOCINFOW, EndDoc, EndPage, StartDocW, StartPage};

    let driver: Vec<u16> = "WINSPOOL\0".encode_utf16().collect();
    let device: Vec<u16> = printer.encode_utf16().chain(std::iter::once(0)).collect();
    let dc = unsafe { CreateDCW(driver.as_ptr(), device.as_ptr(), std::ptr::null(), std::ptr::null()) };
    if dc.is_null() {
        return Err(format!("Could not open Windows printer \u{201c}{printer}\u{201d}"));
    }

    let doc_name: Vec<u16> = doc_title.encode_utf16().chain(std::iter::once(0)).collect();
    let doc_info = DOCINFOW {
        cbSize: std::mem::size_of::<DOCINFOW>() as i32,
        lpszDocName: doc_name.as_ptr(),
        lpszOutput: std::ptr::null(),
        lpszDatatype: std::ptr::null(),
        fwType: 0,
    };

    if unsafe { StartDocW(dc, &doc_info) } <= 0 {
        unsafe { DeleteDC(dc) };
        return Err(format!("Could not start print job on \u{201c}{printer}\u{201d}"));
    }

    let page_w = unsafe { GetDeviceCaps(dc, HORZRES as i32) }.max(1);
    let page_h = unsafe { GetDeviceCaps(dc, VERTRES as i32) }.max(1);
    let copies = settings.copies.max(1);

    for _ in 0..copies {
        for sheet in sheets {
            if unsafe { StartPage(dc) } <= 0 {
                unsafe {
                    EndDoc(dc);
                    DeleteDC(dc);
                }
                return Err(format!("Failed while printing to \u{201c}{printer}\u{201d}"));
            }
            let src_w = sheet.width as i32;
            let src_h = sheet.height as i32;
            if src_w > 0 && src_h > 0 && sheet.rgb.len() >= (sheet.width * sheet.height * 3) as usize {
                // Convert RGB24 -> top-down BGRA32 (and optionally grayscale).
                let mut bgra = vec![0u8; (sheet.width * sheet.height * 4) as usize];
                for (px, dst) in sheet.rgb.chunks_exact(3).zip(bgra.chunks_exact_mut(4)) {
                    if settings.color {
                        dst[0] = px[2];
                        dst[1] = px[1];
                        dst[2] = px[0];
                    } else {
                        let luma = ((u16::from(px[0]) * 77 + u16::from(px[1]) * 150 + u16::from(px[2]) * 29) >> 8) as u8;
                        dst[0] = luma;
                        dst[1] = luma;
                        dst[2] = luma;
                    }
                    dst[3] = 255;
                }
                let scale = (page_w as f64 / src_w as f64).min(page_h as f64 / src_h as f64);
                let dst_w = ((src_w as f64 * scale).round() as i32).max(1);
                let dst_h = ((src_h as f64 * scale).round() as i32).max(1);
                let dst_x = (page_w - dst_w) / 2;
                let dst_y = (page_h - dst_h) / 2;

                let mut bmi: BITMAPINFO = unsafe { std::mem::zeroed() };
                bmi.bmiHeader = BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: src_w,
                    biHeight: -src_h, // top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    biSizeImage: 0,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                };
                unsafe {
                    StretchDIBits(
                        dc,
                        dst_x,
                        dst_y,
                        dst_w,
                        dst_h,
                        0,
                        0,
                        src_w,
                        src_h,
                        bgra.as_ptr().cast(),
                        &bmi,
                        DIB_RGB_COLORS,
                        SRCCOPY,
                    );
                }
            }
            unsafe { EndPage(dc) };
        }
    }

    unsafe {
        EndDoc(dc);
        DeleteDC(dc);
    }
    Ok(Some(format!("Sent to {printer}")))
}

/// Saves job `job` as a PDF, or sends it to the printer, on a worker thread; tells the core.
pub fn output(core: Arc<StubBackend>, job: u64, settings: PrintSettings, title: String, url: String) {
    let _ = std::thread::Builder::new()
        .name("zendia-print-output".into())
        .spawn(move || {
            let result = output_job(job, &settings, &title, &url);
            if let Err(error) = &result
                && !error.is_empty()
            {
                eprintln!("zendia: printing failed: {error}");
            }
            core.feed_print_finished(job, result);
        });
}

fn output_job(job_id: u64, settings: &PrintSettings, title: &str, url: &str) -> Result<Option<String>, String> {
    let rendered = job(job_id).ok_or("The preview is gone; open Print again")?;
    let chosen = settings.chosen_pages(rendered.sheets.len(), rendered.current_page)?;
    let sheets: Vec<SheetImage> = chosen.iter().map(|i| rendered.sheets[*i].clone()).collect();
    let texts = settings.headers_footers.then(|| PageTexts {
        title: title.to_string(),
        url: url.to_string(),
        date: today(),
    });
    let geometry = settings.geometry();
    let layout = PdfLayout {
        pages_per_sheet: settings.pages_per_sheet,
        grayscale: !settings.color,
    };
    let pdf = print::write_pdf(&sheets, &geometry, rendered.content_width_px, texts.as_ref(), layout);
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
                return windows_print_sheets(printer, &sheets, settings, doc_title);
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
