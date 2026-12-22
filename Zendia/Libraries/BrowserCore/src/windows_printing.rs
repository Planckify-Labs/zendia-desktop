/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Printing on Windows. A Windows printer takes drawing commands and no PDF, so the finished PDF is drawn onto the
//! printer's own pages by Windows' PDF renderer, at the printer's resolution. Where that is missing, the pictures of
//! the pages are drawn in the same places.

use std::path::Path;

use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Graphics::Imaging::BitmapEncoder;
use windows::Storage::Streams::{DataReader, DataWriter, InMemoryRandomAccessStream};
use windows::UI::Color;
use windows_sys::Win32::Foundation::{ERROR_CANCELLED, GetLastError, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_BITFIELDS, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateDCW, CreateFontW, CreateSolidBrush,
    DEFAULT_CHARSET, DEVMODEW, DIB_RGB_COLORS, DM_COLLATE, DM_COLOR, DM_COPIES, DM_DUPLEX, DM_ORIENTATION,
    DM_PAPERSIZE, DMCOLLATE_TRUE, DMCOLOR_COLOR, DMCOLOR_MONOCHROME, DMDUP_HORIZONTAL, DMDUP_SIMPLEX, DMDUP_VERTICAL,
    DMORIENT_LANDSCAPE, DMORIENT_PORTRAIT, DeleteDC, DeleteObject, FrameRect, GetDeviceCaps, HALFTONE, HDC, LOGPIXELSX,
    LOGPIXELSY, PHYSICALHEIGHT, PHYSICALOFFSETX, PHYSICALOFFSETY, PHYSICALWIDTH, SRCCOPY, SelectObject, SetBkMode,
    SetBrushOrgEx, SetStretchBltMode, SetTextAlign, SetTextColor, StretchDIBits, TA_BASELINE, TA_LEFT, TA_RIGHT,
    TRANSPARENT, TextOutW,
};
use windows_sys::Win32::Graphics::Printing::{
    ClosePrinter, DocumentPropertiesW, EnumPrintersW, GetDefaultPrinterW, OpenPrinterW, PRINTER_ENUM_CONNECTIONS,
    PRINTER_ENUM_LOCAL, PRINTER_HANDLE, PRINTER_INFO_4W,
};
use windows_sys::Win32::Storage::Xps::{
    AbortDoc, DC_COLLATE, DC_COPIES, DOCINFOW, DeviceCapabilitiesW, EndDoc, EndPage, StartDocW, StartPage,
};
use windows_sys::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows_sys::Win32::UI::WindowsAndMessaging::IDOK;

use crate::print::{
    self, PAGE_TEXT_SIZE, PageGeometry, PageTexts, Paper, PlacedText, PrintSettings, SheetImage, TwoSided,
};

const POINTS_PER_INCH: f64 = 72.0;
/// Text is as sharp as paper shows at this many dots an inch.
const MOST_DOTS_PER_INCH: f64 = 600.0;
/// An A4 sheet at 600 dots an inch has 35 million; a larger sheet is drawn less finely than that.
const MOST_PIXELS: f64 = 36_000_000.0;
/// Pictures go to the printer a strip at a time: drivers refuse ones that are too large.
const STRIP_ROWS: usize = 512;

/// What to print.
pub struct Printout<'a> {
    /// The document as Save to PDF would write it.
    pub pdf: &'a [u8],
    /// The pages in it as pictures, and how they are laid out.
    pub pages: &'a [SheetImage],
    pub geometry: &'a PageGeometry,
    pub content_width_px: usize,
    pub texts: Option<&'a PageTexts>,
    pub settings: &'a PrintSettings,
    pub title: &'a str,
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The printers of this computer, the default one first.
pub fn list_printers() -> Vec<String> {
    let mut default_len: u32 = 0;
    // SAFETY: The buffer is as long as the first call asked for.
    let default_name = unsafe {
        GetDefaultPrinterW(std::ptr::null_mut(), &mut default_len);
        let mut name = vec![0u16; default_len as usize];
        (default_len > 1 && GetDefaultPrinterW(name.as_mut_ptr(), &mut default_len) != 0).then(|| {
            let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            String::from_utf16_lossy(&name[..end])
        })
    };

    let flags = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
    let mut needed: u32 = 0;
    let mut returned: u32 = 0;
    // SAFETY: Asking for the size writes only to `needed` and `returned`.
    unsafe {
        EnumPrintersW(
            flags,
            std::ptr::null(),
            4,
            std::ptr::null_mut(),
            0,
            &mut needed,
            &mut returned,
        );
    }
    // NB: The structures hold pointers, so the buffer is aligned as they are.
    let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
    // SAFETY: The buffer has at least `needed` bytes.
    let listed = needed > 0
        && unsafe {
            EnumPrintersW(
                flags,
                std::ptr::null(),
                4,
                buffer.as_mut_ptr().cast(),
                needed,
                &mut needed,
                &mut returned,
            )
        } != 0;
    if !listed {
        return default_name.into_iter().collect();
    }
    // SAFETY: Windows wrote `returned` structures to the start of the buffer, whose names it keeps in the rest of it.
    let printers = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<PRINTER_INFO_4W>(), returned as usize) };
    let mut names: Vec<String> = Vec::new();
    for printer in printers.iter().filter(|printer| !printer.pPrinterName.is_null()) {
        // SAFETY: The name ends with a zero.
        let name = unsafe {
            let len = (0..).take_while(|i| *printer.pPrinterName.add(*i) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(printer.pPrinterName, len))
        };
        if !name.trim().is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    if let Some(default) = default_name
        && let Some(at) = names.iter().position(|name| name.eq_ignore_ascii_case(&default))
    {
        names[..=at].rotate_right(1);
    }
    names
}

/// Sends the printout to `printer`. The error is empty if the user cancelled in a dialog of the printer's.
pub fn print(printer: &str, printout: &Printout<'_>) -> Result<(), String> {
    print_to(printer, printout, None)
}

fn print_to(printer: &str, printout: &Printout<'_>, file: Option<&Path>) -> Result<(), String> {
    struct Apartment(bool);
    impl Drop for Apartment {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: Balances the call below, on the same thread.
                unsafe { CoUninitialize() };
            }
        }
    }
    // SAFETY: Nothing on this thread uses COM yet, and it may already be set up.
    let _apartment = Apartment(unsafe { CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32) } >= 0);

    let paper = print::lay_out_paper(
        printout.pages,
        printout.geometry,
        printout.content_width_px,
        printout.settings.pages_per_sheet,
    );
    let document = RenderedPdf::open(printout.pdf)
        .and_then(|document| {
            (document.page_count == paper.sheets.len())
                .then_some(document)
                .ok_or_else(|| "it has other pages than were laid out".to_string())
        })
        .inspect_err(|error| eprintln!("zendia: printing pictures of the pages, Windows cannot draw the PDF: {error}"))
        .ok();

    let mode = printer_mode(printer, printout.settings, &paper);
    let copies = printout.settings.copies.max(1);
    let printer_copies = mode.as_ref().is_some_and(|mode| mode.makes_copies);
    let job = PrintJob::start(printer, printout.title, mode.as_ref(), file)?;
    for copy in 0..if printer_copies { 1 } else { copies } {
        for sheet in 0..paper.sheets.len() {
            job.page(|dc| {
                let drawn =
                    document
                        .as_ref()
                        .is_some_and(|document| match draw_pdf_page(dc, document, sheet, &paper) {
                            Ok(()) => true,
                            Err(error) => {
                                eprintln!("zendia: printing a picture of sheet {}: {error}", sheet + 1);
                                false
                            }
                        });
                if drawn {
                    Ok(())
                } else {
                    draw_pictures(dc, printout, &paper, sheet)
                }
            })?;
        }
        // The next copy starts on the front of a sheet.
        if copy + 1 < copies
            && !printer_copies
            && printout.settings.two_sided != TwoSided::Off
            && paper.sheets.len() % 2 == 1
        {
            job.page(|_| Ok(()))?;
        }
    }
    job.finish()
}

/// How a printer is set up for a job: its `DEVMODEW`, which the driver's own settings follow.
struct PrinterMode {
    buffer: Vec<u64>,
    makes_copies: bool,
}

impl PrinterMode {
    fn as_ptr(&self) -> *const DEVMODEW {
        self.buffer.as_ptr().cast()
    }
}

/// The printer's settings with the paper, orientation, colour, sides and copies of the job.
fn printer_mode(printer: &str, settings: &PrintSettings, paper: &Paper) -> Option<PrinterMode> {
    struct Printer(PRINTER_HANDLE);
    impl Drop for Printer {
        fn drop(&mut self) {
            // SAFETY: The handle is open, and closed only here.
            unsafe { ClosePrinter(self.0) };
        }
    }
    let name = wide(printer);
    let mut handle: PRINTER_HANDLE = unsafe { std::mem::zeroed() };
    // SAFETY: The name ends with a zero, and the handle is only used if the call succeeds.
    if unsafe { OpenPrinterW(name.as_ptr(), &mut handle, std::ptr::null()) } == 0 {
        return None;
    }
    let handle = Printer(handle);
    const DM_OUT_BUFFER: u32 = 2;
    const DM_IN_BUFFER: u32 = 8;
    let properties = |output: *mut DEVMODEW, input: *const DEVMODEW, mode: u32| {
        // SAFETY: Both pointers are null or a buffer of the size the driver asked for.
        unsafe { DocumentPropertiesW(std::ptr::null_mut(), handle.0, name.as_ptr(), output, input, mode) }
    };
    let size = properties(std::ptr::null_mut(), std::ptr::null(), 0);
    if size < std::mem::size_of::<DEVMODEW>() as i32 {
        return None;
    }
    let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
    let mode: *mut DEVMODEW = buffer.as_mut_ptr().cast();
    if properties(mode, std::ptr::null(), DM_OUT_BUFFER) != IDOK {
        return None;
    }
    let capability = |which| {
        // SAFETY: Neither capability writes to a buffer.
        unsafe { DeviceCapabilitiesW(name.as_ptr(), std::ptr::null(), which, std::ptr::null_mut(), mode) }
    };
    let copies = settings.copies.max(1);
    let makes_copies = copies > 1
        && i32::try_from(copies).is_ok_and(|copies| capability(DC_COPIES) >= copies)
        && (paper.sheets.len() == 1 || capability(DC_COLLATE) == 1);
    // SAFETY: The driver filled the structure in, and the buffer is aligned for it.
    unsafe {
        let page = &mut (*mode).Anonymous1.Anonymous1;
        page.dmPaperSize = settings.paper.windows_paper();
        page.dmOrientation = if paper.width_pt > paper.height_pt {
            DMORIENT_LANDSCAPE as i16
        } else {
            DMORIENT_PORTRAIT as i16
        };
        page.dmCopies = if makes_copies { copies as i16 } else { 1 };
        (*mode).dmCollate = DMCOLLATE_TRUE as i16;
        (*mode).dmColor = if settings.color {
            DMCOLOR_COLOR as i16
        } else {
            DMCOLOR_MONOCHROME as i16
        };
        (*mode).dmDuplex = match settings.two_sided {
            TwoSided::Off => DMDUP_SIMPLEX as i16,
            TwoSided::LongEdge => DMDUP_VERTICAL as i16,
            TwoSided::ShortEdge => DMDUP_HORIZONTAL as i16,
        };
        (*mode).dmFields |= (DM_PAPERSIZE | DM_ORIENTATION | DM_COPIES | DM_COLLATE | DM_COLOR | DM_DUPLEX) as u32;
    }
    // The driver changes what it cannot do.
    if properties(mode, mode, DM_IN_BUFFER | DM_OUT_BUFFER) != IDOK {
        return None;
    }
    // SAFETY: As above.
    let kept_copies = unsafe { (*mode).Anonymous1.Anonymous1.dmCopies };
    Some(PrinterMode {
        buffer,
        makes_copies: makes_copies && i32::from(kept_copies) == copies as i32,
    })
}

/// A job that was started; it is thrown away unless it is finished.
struct PrintJob {
    dc: HDC,
    printer: String,
    finished: bool,
}

impl PrintJob {
    fn start(printer: &str, title: &str, mode: Option<&PrinterMode>, file: Option<&Path>) -> Result<Self, String> {
        let (driver, device) = (wide("WINSPOOL"), wide(printer));
        let mode = mode.map_or(std::ptr::null(), PrinterMode::as_ptr);
        // SAFETY: The names end with a zero, and the mode is null or one the driver wrote.
        let dc = unsafe { CreateDCW(driver.as_ptr(), device.as_ptr(), std::ptr::null(), mode) };
        if dc.is_null() {
            return Err(format!("Could not open the printer \u{201c}{printer}\u{201d}"));
        }
        let mut job = Self {
            dc,
            printer: printer.to_string(),
            finished: true,
        };
        let name = wide(title);
        let file = file.map(|file| wide(&file.to_string_lossy()));
        let info = DOCINFOW {
            cbSize: std::mem::size_of::<DOCINFOW>() as i32,
            lpszDocName: name.as_ptr(),
            lpszOutput: file.as_ref().map_or(std::ptr::null(), |file| file.as_ptr()),
            lpszDatatype: std::ptr::null(),
            fwType: 0,
        };
        // SAFETY: The structure and its strings live until the call returns.
        if unsafe { StartDocW(dc, &info) } <= 0 {
            // SAFETY: Reads this thread's last error.
            return Err(if unsafe { GetLastError() } == ERROR_CANCELLED {
                String::new()
            } else {
                format!("Could not start a print job on \u{201c}{printer}\u{201d}")
            });
        }
        job.finished = false;
        Ok(job)
    }

    fn failed(&self) -> String {
        format!("Printing on \u{201c}{}\u{201d} failed", self.printer)
    }

    fn page(&self, draw: impl FnOnce(&Page) -> Result<(), String>) -> Result<(), String> {
        // SAFETY: The device context has a document open.
        if unsafe { StartPage(self.dc) } <= 0 {
            return Err(self.failed());
        }
        draw(&Page::of(self.dc))?;
        // SAFETY: As above, with a page open.
        if unsafe { EndPage(self.dc) } <= 0 {
            return Err(self.failed());
        }
        Ok(())
    }

    fn finish(mut self) -> Result<(), String> {
        self.finished = true;
        // SAFETY: The document is open, and every page is closed.
        if unsafe { EndDoc(self.dc) } <= 0 {
            return Err(self.failed());
        }
        Ok(())
    }
}

impl Drop for PrintJob {
    fn drop(&mut self) {
        // SAFETY: The device context is this job's own.
        unsafe {
            if !self.finished {
                AbortDoc(self.dc);
            }
            DeleteDC(self.dc);
        }
    }
}

/// The sheet of paper in the printer, in its own dots. Its corner is outside of what the printer can reach.
struct Page {
    dc: HDC,
    width: f64,
    height: f64,
    offset: (f64, f64),
    dots_per_inch: (f64, f64),
}

impl Page {
    fn of(dc: HDC) -> Self {
        // SAFETY: Reads the capabilities of an open device context.
        let caps = |which| f64::from(unsafe { GetDeviceCaps(dc, which as i32) });
        Self {
            dc,
            width: caps(PHYSICALWIDTH).max(1.0),
            height: caps(PHYSICALHEIGHT).max(1.0),
            offset: (caps(PHYSICALOFFSETX), caps(PHYSICALOFFSETY)),
            dots_per_inch: (caps(LOGPIXELSX).max(1.0), caps(LOGPIXELSY).max(1.0)),
        }
    }

    /// Where the laid out paper goes on the printer's: as it is where they are of one size, and fitted to the middle
    /// where the printer has another paper in it.
    fn placement(&self, paper: &Paper) -> Placement {
        let natural = (
            paper.width_pt / POINTS_PER_INCH * self.dots_per_inch.0,
            paper.height_pt / POINTS_PER_INCH * self.dots_per_inch.1,
        );
        let fit = (self.width / natural.0).min(self.height / natural.1);
        let same = (self.width / natural.0 - 1.0).abs() < 0.02 && (self.height / natural.1 - 1.0).abs() < 0.02;
        let fit = if same { 1.0 } else { fit };
        Placement {
            left: (self.width - natural.0 * fit) / 2.0 - self.offset.0,
            top: (self.height - natural.1 * fit) / 2.0 - self.offset.1,
            dots_per_point: (natural.0 * fit / paper.width_pt, natural.1 * fit / paper.height_pt),
            paper_height_pt: paper.height_pt,
        }
    }
}

struct Placement {
    left: f64,
    top: f64,
    dots_per_point: (f64, f64),
    paper_height_pt: f64,
}

impl Placement {
    /// The dot at a point of the paper, which is measured from its lower left corner.
    fn dot(&self, x: f64, y: f64) -> (f64, f64) {
        (
            self.left + x * self.dots_per_point.0,
            self.top + (self.paper_height_pt - y) * self.dots_per_point.1,
        )
    }
}

/// A picture as Windows draws it: four bytes a pixel (blue, green, red, nothing), rows from the top.
#[derive(Debug, PartialEq)]
struct Picture {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

/// Draws the picture over the box between two dots.
fn draw_picture(dc: HDC, picture: &Picture, from: (f64, f64), to: (f64, f64)) -> Result<(), String> {
    let (left, right) = (from.0.round() as i32, to.0.round() as i32);
    let row_top = |row: usize| (from.1 + (to.1 - from.1) * row as f64 / picture.height as f64).round() as i32;
    // SAFETY: The device context is open. The brush origin has to be set again after the mode was.
    unsafe {
        SetStretchBltMode(dc, HALFTONE);
        SetBrushOrgEx(dc, 0, 0, std::ptr::null_mut::<POINT>());
    }
    for first in (0..picture.height).step_by(STRIP_ROWS) {
        let rows = STRIP_ROWS.min(picture.height - first);
        let strip = &picture.pixels[first * picture.width * 4..(first + rows) * picture.width * 4];
        // Paper is white already.
        if strip.as_chunks::<4>().0.iter().all(|pixel| pixel[..3] == [255; 3]) {
            continue;
        }
        // SAFETY: Zeroes are a valid header.
        let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: picture.width as i32,
            // Rows go from the top down where this is negative.
            biHeight: -(rows as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..info.bmiHeader
        };
        let (top, bottom) = (row_top(first), row_top(first + rows));
        // SAFETY: The strip has as many bytes as the header says.
        let drawn = unsafe {
            StretchDIBits(
                dc,
                left,
                top,
                (right - left).max(1),
                (bottom - top).max(1),
                0,
                0,
                picture.width as i32,
                rows as i32,
                strip.as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            )
        };
        if drawn == 0 {
            return Err("The printer did not take the picture of a page".to_string());
        }
    }
    Ok(())
}

/// The PDF as Windows reads it.
struct RenderedPdf {
    document: PdfDocument,
    page_count: usize,
}

impl RenderedPdf {
    fn open(pdf: &[u8]) -> Result<Self, String> {
        let open = || -> windows::core::Result<PdfDocument> {
            let stream = InMemoryRandomAccessStream::new()?;
            let writer = DataWriter::CreateDataWriter(&stream)?;
            writer.WriteBytes(pdf)?;
            writer.StoreAsync()?.join()?;
            writer.DetachStream()?;
            stream.Seek(0)?;
            PdfDocument::LoadFromStreamAsync(&stream)?.join()
        };
        let document = open().map_err(|error| error.to_string())?;
        let page_count = document.PageCount().map_err(|error| error.to_string())? as usize;
        Ok(Self { document, page_count })
    }

    fn picture(&self, page: usize, width: u32, height: u32) -> Result<Picture, String> {
        let draw = || -> windows::core::Result<Vec<u8>> {
            let page = self.document.GetPage(page as u32)?;
            let options = PdfPageRenderOptions::new()?;
            options.SetDestinationWidth(width)?;
            options.SetDestinationHeight(height)?;
            options.SetIsIgnoringHighContrast(true)?;
            options.SetBackgroundColor(Color {
                A: 255,
                R: 255,
                G: 255,
                B: 255,
            })?;
            options.SetBitmapEncoderId(BitmapEncoder::BmpEncoderId()?)?;
            let stream = InMemoryRandomAccessStream::new()?;
            page.RenderWithOptionsToStreamAsync(&stream, &options)?.join()?;
            page.Close()?;
            let size = stream.Size()? as u32;
            let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
            reader.LoadAsync(size)?.join()?;
            let mut bytes = vec![0u8; size as usize];
            reader.ReadBytes(&mut bytes)?;
            Ok(bytes)
        };
        read_bmp(&draw().map_err(|error| error.to_string())?).ok_or_else(|| "its picture could not be read".to_string())
    }
}

/// An uncompressed BMP file of 24 or 32 bits a pixel, which is what Windows' encoder writes.
fn read_bmp(file: &[u8]) -> Option<Picture> {
    let number = |at: usize| Some(u32::from_le_bytes(*file.get(at..)?.first_chunk()?));
    if !file.starts_with(b"BM") {
        return None;
    }
    let start = number(10)? as usize;
    let width = usize::try_from(number(18)? as i32).ok()?;
    let height = number(22)? as i32;
    let bytes_per_pixel = usize::from(u16::from_le_bytes(*file.get(28..)?.first_chunk()?)) / 8;
    if !matches!(bytes_per_pixel, 3 | 4) || !matches!(number(30)?, BI_RGB | BI_BITFIELDS) || width == 0 || height == 0 {
        return None;
    }
    let rows = height.unsigned_abs() as usize;
    let stride = width.checked_mul(bytes_per_pixel)?.next_multiple_of(4);
    let data = file.get(start..start.checked_add(stride.checked_mul(rows)?)?)?;
    let mut pixels = Vec::with_capacity(width * rows * 4);
    for row in 0..rows {
        // The rows go from the bottom up unless the height is negative.
        let row = if height > 0 { rows - 1 - row } else { row };
        for pixel in data[row * stride..][..width * bytes_per_pixel].chunks_exact(bytes_per_pixel) {
            pixels.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
        }
    }
    Some(Picture {
        width,
        height: rows,
        pixels,
    })
}

fn draw_pdf_page(page: &Page, document: &RenderedPdf, sheet: usize, paper: &Paper) -> Result<(), String> {
    let placement = page.placement(paper);
    let from = placement.dot(0.0, paper.height_pt);
    let to = placement.dot(paper.width_pt, 0.0);
    let (width, height) = (to.0 - from.0, to.1 - from.1);
    let coarser = (MOST_DOTS_PER_INCH / page.dots_per_inch.0.max(page.dots_per_inch.1))
        .min((MOST_PIXELS / (width * height)).sqrt())
        .min(1.0);
    let picture = document.picture(
        sheet,
        (width * coarser).round().max(1.0) as u32,
        (height * coarser).round().max(1.0) as u32,
    )?;
    draw_picture(page.dc, &picture, from, to)
}

fn draw_pictures(page: &Page, printout: &Printout<'_>, paper: &Paper, sheet: usize) -> Result<(), String> {
    let placement = page.placement(paper);
    for placed in &paper.sheets[sheet] {
        let image = &printout.pages[placed.index];
        if image.width == 0 || image.height == 0 {
            continue;
        }
        let mut pixels = Vec::with_capacity(image.width * image.height * 4);
        for [red, green, blue] in image.rgb.as_chunks::<3>().0 {
            pixels.extend_from_slice(&if printout.settings.color {
                [*blue, *green, *red, 255]
            } else {
                let grey = ((u32::from(*red) * 299 + u32::from(*green) * 587 + u32::from(*blue) * 114) / 1000) as u8;
                [grey, grey, grey, 255]
            });
        }
        let picture = Picture {
            width: image.width,
            height: image.height,
            pixels,
        };
        draw_picture(
            page.dc,
            &picture,
            placement.dot(placed.x, placed.y + placed.height),
            placement.dot(placed.x + placed.width, placed.y),
        )?;
        if printout.settings.pages_per_sheet > 1 {
            let [left, bottom, width, height] = placed.outline;
            let (from, to) = (
                placement.dot(left, bottom + height),
                placement.dot(left + width, bottom),
            );
            let frame = RECT {
                left: from.0.round() as i32,
                top: from.1.round() as i32,
                right: to.0.round() as i32,
                bottom: to.1.round() as i32,
            };
            // SAFETY: The brush is made and freed here.
            unsafe {
                let brush = CreateSolidBrush(0x00cc_cccc);
                FrameRect(page.dc, &frame, brush);
                DeleteObject(brush);
            }
        }
    }
    let texts = printout
        .texts
        .map(|texts| print::sheet_texts(texts, printout.geometry, paper, sheet))
        .unwrap_or_default();
    draw_texts(page.dc, &placement, &texts);
    Ok(())
}

fn draw_texts(dc: HDC, placement: &Placement, texts: &[PlacedText]) {
    let face = wide("Arial");
    let height = (PAGE_TEXT_SIZE * placement.dots_per_point.1).round() as i32;
    // SAFETY: The font is selected for these calls alone, then freed.
    unsafe {
        let font = CreateFontW(
            -height,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            ANTIALIASED_QUALITY as u32,
            0,
            face.as_ptr(),
        );
        let previous = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, 0x0045_4545);
        for text in texts {
            SetTextAlign(dc, TA_BASELINE | if text.right_aligned { TA_RIGHT } else { TA_LEFT });
            let (x, y) = placement.dot(text.x, text.y);
            let letters: Vec<u16> = text.text.encode_utf16().collect();
            TextOutW(
                dc,
                x.round() as i32,
                y.round() as i32,
                letters.as_ptr(),
                letters.len() as i32,
            );
        }
        SelectObject(dc, previous);
        DeleteObject(font);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::print::{Orientation, PaperSize, PdfLayout};

    /// A page with a red bar at its top, as wide as it is, and a blue one down its left.
    fn page(width: usize, height: usize) -> SheetImage {
        let mut rgba = Vec::new();
        for y in 0..height {
            for x in 0..width {
                rgba.extend_from_slice(if y < 40 {
                    &[220, 0, 0, 255]
                } else if x < 40 {
                    &[0, 0, 220, 255]
                } else {
                    &[255; 4]
                });
            }
        }
        print::sheet_image(&rgba, width, (0, height))
    }

    #[test]
    fn a_bmp_is_read_whichever_way_its_rows_go() {
        let file = |height: i32, bits: u16, rows: &[u8]| {
            let mut file = b"BM".to_vec();
            file.extend_from_slice(&[0; 8]);
            file.extend_from_slice(&54u32.to_le_bytes());
            file.extend_from_slice(&40u32.to_le_bytes());
            file.extend_from_slice(&1i32.to_le_bytes());
            file.extend_from_slice(&height.to_le_bytes());
            file.extend_from_slice(&1u16.to_le_bytes());
            file.extend_from_slice(&bits.to_le_bytes());
            file.extend_from_slice(&[0; 24]);
            file.extend_from_slice(rows);
            read_bmp(&file).map(|picture| (picture.width, picture.height, picture.pixels))
        };
        let expected = Some((1, 2, vec![1, 2, 3, 255, 4, 5, 6, 255]));
        assert_eq!(file(-2, 32, &[1, 2, 3, 0, 4, 5, 6, 0]), expected);
        assert_eq!(file(2, 24, &[4, 5, 6, 0, 1, 2, 3, 0]), expected);
        assert_eq!(file(2, 32, &[4, 5, 6]), None);
        assert_eq!(read_bmp(b"PNG"), None);
    }

    #[test]
    fn a_missing_printer_is_an_error() {
        let settings = PrintSettings::default();
        let geometry = settings.geometry();
        let result = print(
            "no such printer",
            &Printout {
                pdf: b"",
                pages: &[page(100, 100)],
                geometry: &geometry,
                content_width_px: 100,
                texts: None,
                settings: &settings,
                title: "test",
            },
        );
        assert!(result.unwrap_err().contains("no such printer"));
    }

    /// Prints on the printer and into the folder that `ZENDIA_TEST_PRINTER` and `ZENDIA_TEST_PRINT_FOLDER` name, for
    /// the files to be looked at. Wine's PostScript driver crashes on text: `ZENDIA_TEST_PRINT_NO_TEXTS` leaves the
    /// headers and footers out.
    #[test]
    fn prints_to_files() {
        let (Ok(printer), Ok(folder)) = (
            std::env::var("ZENDIA_TEST_PRINTER"),
            std::env::var("ZENDIA_TEST_PRINT_FOLDER"),
        ) else {
            return;
        };
        println!("printers: {:?}", list_printers());
        let texts = PageTexts {
            title: "A title, \u{65e5}\u{672c}\u{8a9e}".to_string(),
            url: "https://example.com/".to_string(),
            date: "22 December 2026".to_string(),
            outline: None,
        };
        let texts = std::env::var_os("ZENDIA_TEST_PRINT_NO_TEXTS")
            .is_none()
            .then_some(&texts);
        let jobs: [(&str, PrintSettings); 5] = [
            ("plain", PrintSettings::default()),
            (
                "landscape-letter",
                PrintSettings {
                    orientation: Orientation::Landscape,
                    paper: PaperSize::Letter,
                    ..Default::default()
                },
            ),
            (
                "two-on-a-sheet",
                PrintSettings {
                    pages_per_sheet: 2,
                    ..Default::default()
                },
            ),
            (
                "grey-copies",
                PrintSettings {
                    color: false,
                    copies: 2,
                    ..Default::default()
                },
            ),
            (
                "duplex-copies",
                PrintSettings {
                    two_sided: TwoSided::LongEdge,
                    copies: 2,
                    ..Default::default()
                },
            ),
        ];
        for (name, settings) in jobs {
            let geometry = settings.geometry();
            let width = geometry.content_width_css as usize;
            let full = geometry.content_height_css as usize;
            // The last page of a document is seldom full.
            let pages = [page(width, full), page(width, full), page(width, full / 4)];
            let layout = PdfLayout {
                pages_per_sheet: settings.pages_per_sheet,
                grayscale: !settings.color,
            };
            let pdf = print::write_pdf(&pages, None, &geometry, width, texts, layout);
            print_to(
                &printer,
                &Printout {
                    pdf: &pdf,
                    pages: &pages,
                    geometry: &geometry,
                    content_width_px: width,
                    texts,
                    settings: &settings,
                    title: name,
                },
                Some(&Path::new(&folder).join(format!("{name}.ps"))),
            )
            .unwrap();
        }
    }
}
