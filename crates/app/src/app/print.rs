//! Printing. Each page is drawn by MuPDF at the printer's resolution (up to 300 dpi) and
//! sent to the printer as a picture, so what comes out is what the reader shows: comments,
//! filled form fields and signatures included.
//!
//! To keep print jobs small only the parts of the picture that have ink are sent; white paper
//! is not sent at all. The page is cut into pieces along its white space, the way one would
//! cut it with scissors: between columns, between lines, between words. Cuts never go through
//! ink (except in pictures taller than a strip), so no seam can show in letters. A piece
//! without colour is sent as grey, with 16 grey levels where it is text or line art (half a
//! byte per dot) and 256 where it is a photo; only coloured pieces take three bytes per dot.

pub(super) fn document_name(doc: &rogeha_core::DocInfo) -> String {
    doc.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Document".into())
}

/// How a page is sized on the paper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Fit {
    /// Real size, made smaller only when it does not fit (the default).
    Shrink,
    /// As large as the paper allows, smaller or larger.
    Fill,
    /// Real size always; what does not fit is cut off.
    Actual,
}

/// What the Print window asks for, besides the printer's own settings.
#[derive(Debug, Clone)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) struct Options {
    /// The pages to print, 0-based, in the order they go to the printer.
    pub pages: Vec<usize>,
    pub fit: Fit,
    pub comments: bool,
    pub gray: bool,
}

/// Where a page of `page_pt` points lands in a printable area of `area` printer dots, at
/// `dpi`: whether it is turned a quarter, and its box (x, y, width, height) in dots, which can
/// reach past the area when it is printed at real size.
pub(super) fn placement(page_pt: (f32, f32), area: (i32, i32), dpi: f32, fit: Fit) -> (bool, (i32, i32, i32, i32)) {
    let (w_pt, h_pt) = page_pt;
    let (area_w, area_h) = area;
    // Turn a landscape page on portrait paper (and the other way round).
    let turn = (w_pt > h_pt) != (area_w > area_h);
    let (sheet_w, sheet_h) = if turn { (h_pt, w_pt) } else { (w_pt, h_pt) };
    let fits = (area_w as f32 / sheet_w).min(area_h as f32 / sheet_h);
    let real = dpi / 72.0;
    let k = match fit {
        Fit::Shrink => fits.min(real),
        Fit::Fill => fits,
        Fit::Actual => real,
    };
    let (w, h) = ((sheet_w * k).round() as i32, (sheet_h * k).round() as i32);
    (turn, ((area_w - w) / 2, (area_h - h) / 2, w, h))
}

/// Read a list of pages such as `1-3, 7, 10-` (an open end runs to the last page) for a
/// document of `count` pages. Returns 0-based pages in the order given.
pub(super) fn parse_pages(text: &str, count: usize) -> Result<Vec<usize>, String> {
    let mut pages = Vec::new();
    for part in text.split([',', ';']).map(str::trim).filter(|p| !p.is_empty()) {
        let number = |s: &str, default: usize| -> Result<usize, String> {
            let s = s.trim();
            if s.is_empty() {
                return Ok(default);
            }
            match s.parse::<usize>() {
                Ok(n) if (1..=count).contains(&n) => Ok(n),
                Ok(n) => Err(format!("There is no page {n}; this document has {count}")),
                Err(_) => Err(format!("\u{201c}{s}\u{201d} is not a page number")),
            }
        };
        let (from, to) = match part.split_once(['-', '\u{2013}']) {
            Some((a, b)) => (number(a, 1)?, number(b, count)?),
            None => {
                let n = number(part, 1)?;
                (n, n)
            }
        };
        if from <= to {
            pages.extend(from - 1..to);
        } else {
            pages.extend((to - 1..from).rev());
        }
    }
    if pages.is_empty() {
        return Err("Enter the pages to print, for example 1-3, 7".into());
    }
    Ok(pages)
}

/// The pages in the order they are sent when the reader makes the copies itself.
pub(super) fn with_copies(pages: &[usize], copies: usize, collate: bool) -> Vec<usize> {
    let copies = copies.max(1);
    if collate {
        (0..copies).flat_map(|_| pages.iter().copied()).collect()
    } else {
        pages.iter().flat_map(|p| std::iter::repeat_n(*p, copies)).collect()
    }
}

/// The picture in shades of grey, for printing in black and white.
pub(super) fn to_gray(image: &mut rogeha_core::PageImage) {
    for pixel in &mut image.pixels {
        let (r, g, b) = ((*pixel >> 16) & 0xff, (*pixel >> 8) & 0xff, *pixel & 0xff);
        let y = (r * 299 + g * 587 + b * 114 + 500) / 1000;
        *pixel = y << 16 | y << 8 | y;
    }
}

/// How many bits a piece of the page picture needs per pixel.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq)]
enum Depth {
    /// Black, white and the soft edges of letters: 16 grey levels.
    Gray4,
    /// Grey photos and shadings: 256 grey levels.
    Gray8,
    /// Anything with colour.
    Colour,
}

/// A piece of the page picture that has ink and is sent to the printer.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, PartialEq)]
struct Piece {
    /// Columns and rows of the page picture: first, and the one after the last.
    x0: usize,
    x1: usize,
    y0: usize,
    y1: usize,
    depth: Depth,
}

/// White space at least this wide (in dots, at up to 300 per inch) separates columns.
#[cfg_attr(not(windows), allow(dead_code))]
const COLUMN_GAP: usize = 24;
/// White space at least this wide separates words, where the depth may change.
#[cfg_attr(not(windows), allow(dead_code))]
const WORD_GAP: usize = 4;
/// Pieces are at most this tall: some printer drivers refuse very large bitmaps.
#[cfg_attr(not(windows), allow(dead_code))]
const MAX_ROWS: usize = 256;

#[cfg_attr(not(windows), allow(dead_code))]
const WHITE: u32 = 0x00FF_FFFF;

/// The stretches of `true` in `flags`, as (first, one after last), where stretches closer
/// together than `gap` count as one.
#[cfg_attr(not(windows), allow(dead_code))]
fn runs(flags: &[bool], gap: usize) -> Vec<(usize, usize)> {
    let mut found: Vec<(usize, usize)> = Vec::new();
    for (at, _) in flags.iter().enumerate().filter(|(_, flag)| **flag) {
        match found.last_mut() {
            Some(last) if at < last.1 + gap => last.1 = at + 1,
            _ => found.push((at, at + 1)),
        }
    }
    found
}

/// Cut the page picture into the pieces that have ink.
#[cfg_attr(not(windows), allow(dead_code))]
fn pieces(image: &rogeha_core::PageImage) -> Vec<Piece> {
    let mut found = Vec::new();
    cut(image, (0, image.width, 0, image.height), &mut found);
    found
}

/// Cut one rectangle (x0, x1, y0, y1) of the page: into bands at white rows, or else into
/// columns at wide white gaps, and each of those again, until nothing more can be cut.
#[cfg_attr(not(windows), allow(dead_code))]
fn cut(image: &rogeha_core::PageImage, (x0, x1, y0, y1): (usize, usize, usize, usize), found: &mut Vec<Piece>) {
    let mut rows = vec![false; y1 - y0];
    let mut columns = vec![false; x1 - x0];
    for y in y0..y1 {
        let row = &image.pixels[y * image.width + x0..y * image.width + x1];
        for (x, p) in row.iter().enumerate() {
            if p & WHITE != WHITE {
                rows[y - y0] = true;
                columns[x] = true;
            }
        }
    }
    let bands = runs(&rows, 1);
    let blocks = runs(&columns, COLUMN_GAP);
    let (Some(band), Some(block)) = (bands.first(), blocks.first()) else { return };
    if bands.len() > 1 {
        for (top, bottom) in bands {
            cut(image, (x0, x1, y0 + top, y0 + bottom), found);
        }
    } else if blocks.len() > 1 {
        for (left, right) in blocks {
            cut(image, (x0 + left, x0 + right, y0, y1), found);
        }
    } else {
        // One block of ink. Send it in strips of at most MAX_ROWS.
        let (left, right, top, bottom) = (x0 + block.0, x0 + block.1, y0 + band.0, y0 + band.1);
        for strip in (top..bottom).step_by(MAX_ROWS) {
            words(image, (left, right, strip, (strip + MAX_ROWS).min(bottom)), found);
        }
    }
}

/// Send one block of ink, split between words where the depth changes: a blue link in a
/// line of black text should not make the whole line cost three bytes per dot.
#[cfg_attr(not(windows), allow(dead_code))]
fn words(image: &rogeha_core::PageImage, (x0, x1, y0, y1): (usize, usize, usize, usize), found: &mut Vec<Piece>) {
    // Per column: any ink, any colour, and how many dots are neither dark nor light.
    let mut ink = vec![false; x1 - x0];
    let mut colour = vec![false; x1 - x0];
    let mut soft = vec![0u32; x1 - x0];
    for y in y0..y1 {
        let row = &image.pixels[y * image.width + x0..y * image.width + x1];
        for (x, p) in row.iter().enumerate() {
            if p & WHITE != WHITE {
                ink[x] = true;
                // Grey means red, green and blue are equal.
                colour[x] |= (p >> 8) & 0xFFFF != p & 0xFFFF;
                let level = p & 0xFF;
                soft[x] += u32::from(level > 40 && level < 215);
            }
        }
    }
    let first = found.len();
    for (left, right) in runs(&ink, WORD_GAP) {
        // Text and line art are nearly all black and white; a photo is mostly in between.
        let depth = if colour[left..right].contains(&true) {
            Depth::Colour
        } else if soft[left..right].iter().sum::<u32>() as usize * 4 > (right - left) * (y1 - y0) {
            Depth::Gray8
        } else {
            Depth::Gray4
        };
        let joins = found.len() > first;
        match found.last_mut() {
            Some(before) if joins && before.depth == depth => before.x1 = x0 + right,
            _ => found.push(Piece { x0: x0 + left, x1: x0 + right, y0, y1, depth }),
        }
    }
}

/// Pack a piece the way Windows wants bitmap rows: half a byte or one byte of grey, or
/// blue-green-red, per pixel, and each row padded to a multiple of four bytes.
#[cfg_attr(not(windows), allow(dead_code))]
fn pack(image: &rogeha_core::PageImage, piece: &Piece, out: &mut Vec<u8>) {
    out.clear();
    let pixels = piece.x1 - piece.x0;
    let stride = match piece.depth {
        Depth::Gray4 => (pixels.div_ceil(2) + 3) & !3,
        Depth::Gray8 => (pixels + 3) & !3,
        Depth::Colour => (pixels * 3 + 3) & !3,
    };
    for y in piece.y0..piece.y1 {
        let start = out.len();
        let row = &image.pixels[y * image.width + piece.x0..y * image.width + piece.x1];
        match piece.depth {
            Depth::Gray4 => {
                // 256 levels to 16, rounded; two pixels per byte, the left one in the high half.
                let level = |p: &u32| (((p & 0xFF) * 15 + 127) / 255) as u8;
                for pair in row.chunks(2) {
                    out.push(level(&pair[0]) << 4 | pair.get(1).map_or(0, level));
                }
            }
            Depth::Gray8 => out.extend(row.iter().map(|p| *p as u8)),
            Depth::Colour => {
                for p in row {
                    out.extend_from_slice(&[*p as u8, (*p >> 8) as u8, (*p >> 16) as u8]);
                }
            }
        }
        out.resize(start + stride, 0);
    }
}

/// Turn a picture a quarter turn clockwise.
#[cfg_attr(not(windows), allow(dead_code))]
fn quarter_turn(image: &rogeha_core::PageImage) -> rogeha_core::PageImage {
    let (w, h) = (image.width, image.height);
    let mut pixels = Vec::with_capacity(w * h);
    for y in 0..w {
        for x in 0..h {
            pixels.push(image.pixels[(h - 1 - x) * w + y]);
        }
    }
    rogeha_core::PageImage { width: h, height: w, pixels }
}

#[cfg(windows)]
pub(super) mod win {
    use std::path::Path;

    use rogeha_core::Engine;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Graphics::Gdi::{
        BITMAPINFO, BITMAPINFOHEADER, COLORONCOLOR, CreateDCW, CreateICW, DEVMODEW, DIB_RGB_COLORS, DM_COLLATE, DM_COLOR,
        DM_COPIES, DM_DUPLEX, DM_IN_BUFFER, DM_IN_PROMPT, DM_OUT_BUFFER, DMCOLLATE_FALSE, DMCOLLATE_TRUE, DMCOLOR_COLOR,
        DMCOLOR_MONOCHROME, DMDUP_HORIZONTAL, DMDUP_SIMPLEX, DMDUP_VERTICAL, DeleteDC, GetDeviceCaps, HDC, HORZRES,
        LOGPIXELSX, PHYSICALHEIGHT, PHYSICALOFFSETX, PHYSICALOFFSETY, PHYSICALWIDTH, RGBQUAD, SRCCOPY, SetStretchBltMode,
        StretchDIBits, VERTRES,
    };
    use windows_sys::Win32::Graphics::Printing::{
        ClosePrinter, DocumentPropertiesW, EnumPrintersW, GetDefaultPrinterW, GetPrinterW, OpenPrinterW,
        PRINTER_ATTRIBUTE_WORK_OFFLINE, PRINTER_ENUM_CONNECTIONS, PRINTER_ENUM_LOCAL, PRINTER_INFO_2W, PRINTER_INFO_4W,
        PRINTER_STATUS_OFFLINE,
    };
    use windows_sys::Win32::Storage::Xps::{
        AbortDoc, DC_COLORDEVICE, DC_COPIES, DC_DUPLEX, DOCINFOW, DeviceCapabilitiesW, EndDoc, EndPage, StartDocW, StartPage,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;

    /// A bitmap header followed by the greys that grey pixels point into (16 or 256 of them).
    #[repr(C)]
    struct GrayHeader {
        header: BITMAPINFOHEADER,
        grays: [RGBQUAD; 256],
    }

    fn gray_header(levels: usize) -> GrayHeader {
        // SAFETY: both parts are plain numbers, for which all zeroes is a valid value.
        let mut gray: GrayHeader = unsafe { std::mem::zeroed() };
        gray.header.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        gray.header.biPlanes = 1;
        gray.header.biClrUsed = levels as u32;
        for (step, entry) in gray.grays.iter_mut().take(levels).enumerate() {
            let level = (step * 255 / (levels - 1)) as u8;
            *entry = RGBQUAD { rgbBlue: level, rgbGreen: level, rgbRed: level, rgbReserved: 0 };
        }
        gray
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// A NUL-terminated wide string from Windows, as text.
    ///
    /// # Safety
    /// `p` is null or points to a NUL-terminated UTF-16 string.
    unsafe fn read_wide(p: *const u16) -> String {
        if p.is_null() {
            return String::new();
        }
        // SAFETY: the caller promises a NUL-terminated string.
        unsafe {
            let len = (0..).take_while(|&i| *p.add(i) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
        }
    }

    /// The printers this computer can print to, by name, and the one Windows uses by default.
    pub fn printers() -> (Vec<String>, Option<String>) {
        let mut names = Vec::new();
        // SAFETY: the first call asks for the size, the second fills a buffer of that size,
        // which holds `count` PRINTER_INFO_4W records followed by their strings.
        unsafe {
            let flags = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
            let (mut needed, mut count) = (0u32, 0u32);
            EnumPrintersW(flags, std::ptr::null(), 4, std::ptr::null_mut(), 0, &mut needed, &mut count);
            let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
            if needed > 0 && EnumPrintersW(flags, std::ptr::null(), 4, buffer.as_mut_ptr().cast(), needed, &mut needed, &mut count) != 0 {
                let records = std::slice::from_raw_parts(buffer.as_ptr().cast::<PRINTER_INFO_4W>(), count as usize);
                names.extend(records.iter().map(|r| read_wide(r.pPrinterName)).filter(|n| !n.is_empty()));
            }
            let mut size = 0u32;
            GetDefaultPrinterW(std::ptr::null_mut(), &mut size);
            let mut name = vec![0u16; size as usize + 1];
            let default = (size > 0 && GetDefaultPrinterW(name.as_mut_ptr(), &mut size) != 0).then(|| read_wide(name.as_ptr()));
            (names, default)
        }
    }

    /// A printer's settings as its driver keeps them (a DEVMODE with the driver's own part),
    /// held in 8-byte words so the structure is properly aligned.
    #[derive(Clone)]
    pub struct Settings(Vec<u64>);

    impl Settings {
        fn as_ptr(&self) -> *const DEVMODEW {
            self.0.as_ptr().cast()
        }
        fn as_mut_ptr(&mut self) -> *mut DEVMODEW {
            self.0.as_mut_ptr().cast()
        }
    }

    struct Printer(HANDLE);

    impl Printer {
        fn open(name: &[u16]) -> Option<Self> {
            let mut handle: HANDLE = std::ptr::null_mut();
            // SAFETY: `name` is NUL-terminated; the handle is closed in `drop`.
            (unsafe { OpenPrinterW(name.as_ptr(), &mut handle, std::ptr::null()) } != 0 && !handle.is_null()).then_some(Self(handle))
        }
    }

    impl Drop for Printer {
        fn drop(&mut self) {
            // SAFETY: the handle came from OpenPrinterW.
            unsafe { ClosePrinter(self.0) };
        }
    }

    /// The printer's current settings, as its driver gives them.
    pub fn settings(name: &str) -> Option<Settings> {
        let wname = wide(name);
        let printer = Printer::open(&wname)?;
        // SAFETY: asked first for the size, then given a buffer at least that large.
        unsafe {
            let size = DocumentPropertiesW(std::ptr::null_mut(), printer.0, wname.as_ptr(), std::ptr::null_mut(), std::ptr::null(), 0);
            if size <= 0 {
                return None;
            }
            let mut settings = Settings(vec![0u64; (size as usize).div_ceil(8)]);
            let done = DocumentPropertiesW(std::ptr::null_mut(), printer.0, wname.as_ptr(), settings.as_mut_ptr(), std::ptr::null(), DM_OUT_BUFFER);
            (done > 0).then_some(settings)
        }
    }

    /// Show the driver's own settings window (paper, tray, quality…), starting from `current`.
    /// `None` when it is cancelled.
    pub fn driver_window(name: &str, current: &Settings) -> Option<Settings> {
        let wname = wide(name);
        let printer = Printer::open(&wname)?;
        let mut changed = current.clone();
        // SAFETY: both buffers are the size the driver asked for; the window is modal to ours.
        let answer = unsafe {
            DocumentPropertiesW(
                GetActiveWindow(),
                printer.0,
                wname.as_ptr(),
                changed.as_mut_ptr(),
                current.as_ptr(),
                DM_IN_BUFFER | DM_OUT_BUFFER | DM_IN_PROMPT,
            )
        };
        (answer == 1).then_some(changed) // 1 = OK, 2 = Cancel
    }

    /// What a printer can do.
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Abilities {
        pub two_sided: bool,
        pub colour: bool,
        /// The most copies the driver makes by itself.
        pub copies: usize,
    }

    pub fn abilities(name: &str, settings: &Settings) -> Abilities {
        let wname = wide(name);
        // SAFETY: these capabilities answer with a number and write nothing.
        let ask = |what| unsafe { DeviceCapabilitiesW(wname.as_ptr(), std::ptr::null(), what, std::ptr::null_mut(), settings.as_ptr()) };
        Abilities { two_sided: ask(DC_DUPLEX) == 1, colour: ask(DC_COLORDEVICE) == 1, copies: ask(DC_COPIES).max(1) as usize }
    }

    /// The paper as the printer sees it, in printer dots.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct Paper {
        pub width: i32,
        pub height: i32,
        /// The part the printer can print on: offset from the paper's corner, and size.
        pub area: (i32, i32, i32, i32),
        pub dpi: i32,
    }

    pub fn paper(name: &str, settings: &Settings) -> Option<Paper> {
        let wname = wide(name);
        // SAFETY: an information context is only asked and then deleted.
        unsafe {
            let ic = CreateICW(std::ptr::null(), wname.as_ptr(), std::ptr::null(), settings.as_ptr());
            if ic.is_null() {
                return None;
            }
            let cap = |what| GetDeviceCaps(ic, what as i32);
            let paper = Paper {
                width: cap(PHYSICALWIDTH),
                height: cap(PHYSICALHEIGHT),
                area: (cap(PHYSICALOFFSETX), cap(PHYSICALOFFSETY), cap(HORZRES), cap(VERTRES)),
                dpi: cap(LOGPIXELSX),
            };
            DeleteDC(ic);
            (paper.width > 0 && paper.height > 0 && paper.dpi > 0).then_some(paper)
        }
    }

    /// A word on the printer's state ("Ready", "Offline", "3 jobs waiting").
    pub fn status(name: &str) -> Option<String> {
        let wname = wide(name);
        let printer = Printer::open(&wname)?;
        // SAFETY: asked first for the size, then given a buffer of that size.
        unsafe {
            let mut needed = 0u32;
            GetPrinterW(printer.0, 2, std::ptr::null_mut(), 0, &mut needed);
            let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
            if needed == 0 || GetPrinterW(printer.0, 2, buffer.as_mut_ptr().cast(), needed, &mut needed) == 0 {
                return None;
            }
            let info = &*buffer.as_ptr().cast::<PRINTER_INFO_2W>();
            if info.Attributes & PRINTER_ATTRIBUTE_WORK_OFFLINE != 0 || info.Status & PRINTER_STATUS_OFFLINE != 0 {
                Some("Offline".into())
            } else if info.Status != 0 {
                Some("Needs attention".into())
            } else {
                match info.cJobs {
                    0 => Some("Ready".into()),
                    1 => Some("1 job waiting".into()),
                    n => Some(format!("{n} jobs waiting")),
                }
            }
        }
    }

    /// Two-sided printing: off, or turning the sheet on its long or short edge.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Sides {
        One,
        LongEdge,
        ShortEdge,
    }

    /// Open the printer for a job with these choices on top of `settings`. Answers the device
    /// context (as a plain number, to hand to the document thread) and whether the driver
    /// makes the copies itself.
    pub fn open(name: &str, settings: &Settings, copies: usize, collate: bool, sides: Sides, colour: bool) -> Option<(usize, bool)> {
        let wname = wide(name);
        let abilities = abilities(name, settings);
        let driver_copies = copies <= abilities.copies;
        let mut job = settings.clone();
        // SAFETY: `job` holds a whole DEVMODE as the driver gave it; only public fields change.
        unsafe {
            let mode = &mut *job.as_mut_ptr();
            mode.dmFields |= DM_COPIES | DM_COLLATE | DM_COLOR;
            mode.Anonymous1.Anonymous1.dmCopies = if driver_copies { copies as i16 } else { 1 };
            mode.dmCollate = if collate { DMCOLLATE_TRUE } else { DMCOLLATE_FALSE };
            mode.dmColor = if colour { DMCOLOR_COLOR } else { DMCOLOR_MONOCHROME };
            if abilities.two_sided {
                mode.dmFields |= DM_DUPLEX;
                mode.dmDuplex = match sides {
                    Sides::One => DMDUP_SIMPLEX,
                    Sides::LongEdge => DMDUP_VERTICAL,
                    Sides::ShortEdge => DMDUP_HORIZONTAL,
                };
            }
            if let Some(printer) = Printer::open(&wname) {
                let mut merged = job.clone();
                if DocumentPropertiesW(std::ptr::null_mut(), printer.0, wname.as_ptr(), merged.as_mut_ptr(), job.as_ptr(), DM_IN_BUFFER | DM_OUT_BUFFER) > 0 {
                    job = merged;
                }
            }
            let hdc = CreateDCW(std::ptr::null(), wname.as_ptr(), std::ptr::null(), job.as_ptr());
            (!hdc.is_null()).then_some((hdc as usize, driver_copies))
        }
    }

    /// Print. Runs on the document thread; frees the printer when done.
    pub fn run(engine: &Engine, hdc: usize, options: &super::Options, name: &str, output: Option<&Path>) -> Result<String, String> {
        let hdc = hdc as HDC;
        let result = print_pages(engine, hdc, options, name, output);
        // SAFETY: the device context came from CreateDCW and is ours to free.
        unsafe {
            if result.is_err() {
                AbortDoc(hdc);
            }
            DeleteDC(hdc);
        }
        result
    }

    fn print_pages(engine: &Engine, hdc: HDC, options: &super::Options, name: &str, output: Option<&Path>) -> Result<String, String> {
        // SAFETY: plain GDI calls on a valid printer device context; every pointer passed
        // (names, pixels, bitmap header) outlives the call it is passed to.
        unsafe {
            let (paper_w, paper_h) = (GetDeviceCaps(hdc, HORZRES as i32), GetDeviceCaps(hdc, VERTRES as i32));
            let dpi = GetDeviceCaps(hdc, LOGPIXELSX as i32);
            if paper_w <= 0 || paper_h <= 0 || dpi <= 0 {
                return Err("The printer did not report its paper size".into());
            }
            let doc_name = wide(name);
            let out_name = output.map(|p| wide(&p.to_string_lossy()));
            let info = DOCINFOW {
                cbSize: std::mem::size_of::<DOCINFOW>() as i32,
                lpszDocName: doc_name.as_ptr(),
                lpszOutput: out_name.as_ref().map_or(std::ptr::null(), |n| n.as_ptr()),
                lpszDatatype: std::ptr::null(),
                fwType: 0,
            };
            if StartDocW(hdc, &info) <= 0 {
                return Err("The printer did not accept the job".into());
            }
            // The picture never has more dots than the printer, so it is only ever enlarged;
            // plain enlarging keeps every dot as it was drawn and needs no smoothing between pieces.
            SetStretchBltMode(hdc, COLORONCOLOR);
            let sizes = engine.page_sizes();
            let mut printed = 0;
            let (mut full_bytes, mut sent_bytes, mut sent_pieces) = (0usize, 0usize, 0usize);
            let mut packed = Vec::new();
            let (mut gray4, mut gray8, mut colour) = (gray_header(16), gray_header(256), gray_header(2));
            colour.header.biClrUsed = 0;
            for &page in options.pages.iter().filter(|p| **p < sizes.len()) {
                let (w_pt, h_pt) = sizes[page];
                let (turn, (dest_x, dest_y, dest_w, dest_h)) = super::placement((w_pt, h_pt), (paper_w, paper_h), dpi as f32, options.fit);
                // Printer dots per point, and the picture's resolution: never above the printer's
                // or 300 dpi, and never above 40 million dots for a page.
                let k = dest_w as f32 / if turn { h_pt } else { w_pt };
                let scale = k.min(300.0 / 72.0).min((40.0e6 / (w_pt * h_pt)).sqrt());
                let mut image = engine.render_for_print(page, scale, options.comments).map_err(|e| format!("Page {}: {e}", page + 1))?;
                if options.gray {
                    super::to_gray(&mut image);
                }
                if turn {
                    image = super::quarter_turn(&image);
                }
                if StartPage(hdc) <= 0 {
                    return Err("The printer stopped the job".into());
                }
                // Send only the pieces of the picture that have ink.
                let (w, h) = (image.width, image.height);
                full_bytes += w * h * 4;
                let across = |x: usize| dest_x + (x as i64 * dest_w as i64 / w as i64) as i32;
                let down = |y: usize| dest_y + (y as i64 * dest_h as i64 / h as i64) as i32;
                for piece in super::pieces(&image) {
                    super::pack(&image, &piece, &mut packed);
                    sent_bytes += packed.len();
                    sent_pieces += 1;
                    let (bits, header) = match piece.depth {
                        super::Depth::Gray4 => (4, &mut gray4),
                        super::Depth::Gray8 => (8, &mut gray8),
                        super::Depth::Colour => (24, &mut colour),
                    };
                    header.header.biWidth = (piece.x1 - piece.x0) as i32;
                    header.header.biHeight = -((piece.y1 - piece.y0) as i32); // top-down
                    header.header.biBitCount = bits;
                    StretchDIBits(
                        hdc,
                        across(piece.x0),
                        down(piece.y0),
                        across(piece.x1) - across(piece.x0),
                        down(piece.y1) - down(piece.y0),
                        0,
                        0,
                        (piece.x1 - piece.x0) as i32,
                        (piece.y1 - piece.y0) as i32,
                        packed.as_ptr().cast(),
                        (&raw const *header).cast::<BITMAPINFO>(),
                        DIB_RGB_COLORS,
                        SRCCOPY,
                    );
                }
                if EndPage(hdc) <= 0 {
                    return Err("The printer stopped the job".into());
                }
                printed += 1;
            }
            if EndDoc(hdc) <= 0 {
                return Err("The printer did not finish the job".into());
            }
            // For the scripted check: how much smaller the job is than the full pictures.
            if std::env::var_os("ROGEHA_PRINT_STATS").is_some() {
                eprintln!("print: {printed} pages, {sent_bytes} bytes sent in {sent_pieces} pieces, {full_bytes} bytes as full pictures");
            }
            Ok(match printed {
                1 => "Sent 1 page to the printer".to_owned(),
                n => format!("Sent {n} pages to the printer"),
            })
        }
    }
}

/// The printer side of printing on this system. The Print window talks only to `sys`.
#[cfg(windows)]
pub(super) use win as sys;

/// Systems the reader cannot print on yet (macOS and Linux): no printers are found, and the
/// Print window says so. Same functions as `win`, so the window works unchanged.
#[cfg(not(windows))]
pub(super) mod sys {
    use std::path::Path;

    use rogeha_core::Engine;

    #[derive(Clone)]
    pub struct Settings;

    #[derive(Debug, Clone, Copy, Default)]
    #[allow(dead_code)] // `copies` is read on Windows only
    pub struct Abilities {
        pub two_sided: bool,
        pub colour: bool,
        pub copies: usize,
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct Paper {
        pub width: i32,
        pub height: i32,
        pub area: (i32, i32, i32, i32),
        pub dpi: i32,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Sides {
        One,
        LongEdge,
        ShortEdge,
    }

    pub fn printers() -> (Vec<String>, Option<String>) {
        (Vec::new(), None)
    }

    pub fn settings(_name: &str) -> Option<Settings> {
        None
    }

    pub fn driver_window(_name: &str, _current: &Settings) -> Option<Settings> {
        None
    }

    pub fn abilities(_name: &str, _settings: &Settings) -> Abilities {
        Abilities::default()
    }

    pub fn paper(_name: &str, _settings: &Settings) -> Option<Paper> {
        None
    }

    pub fn status(_name: &str) -> Option<String> {
        Some("Printing is not available on this system yet".into())
    }

    pub fn open(_name: &str, _settings: &Settings, _copies: usize, _collate: bool, _sides: Sides, _colour: bool) -> Option<(usize, bool)> {
        None
    }

    pub fn run(_engine: &Engine, _job: usize, _options: &super::Options, _name: &str, _output: Option<&Path>) -> Result<String, String> {
        Err("Printing is not available on this system yet".into())
    }
}

#[cfg(test)]
mod tests {
    use super::{Depth, Fit, Piece, pack, parse_pages, pieces, placement, runs, to_gray, with_copies};

    #[test]
    fn page_lists_are_read_as_people_write_them() {
        assert_eq!(parse_pages("1-3, 7", 10), Ok(vec![0, 1, 2, 6]));
        assert_eq!(parse_pages(" 9- ; 2 ", 10), Ok(vec![8, 9, 1]));
        assert_eq!(parse_pages("-2", 10), Ok(vec![0, 1]));
        assert_eq!(parse_pages("3-1", 10), Ok(vec![2, 1, 0]), "backwards");
        assert_eq!(parse_pages("4\u{2013}5", 10), Ok(vec![3, 4]), "a typographic dash");
        assert!(parse_pages("11", 10).unwrap_err().contains("no page 11"));
        assert!(parse_pages("0", 10).is_err());
        assert!(parse_pages("a-b", 10).unwrap_err().contains("not a page number"));
        assert!(parse_pages(" , ", 10).is_err());
    }

    #[test]
    fn pages_are_placed_on_the_paper_as_chosen() {
        // A4 portrait at 300 dpi, printable area 4760 x 6814 dots.
        let area = (4760, 6814);
        let a4 = (595.0, 842.0);
        // Real size fits: same size either way, centred.
        let (turn, (x, y, w, h)) = placement(a4, area, 300.0, Fit::Shrink);
        assert!(!turn);
        assert_eq!((w, h), (2479, 3508));
        assert_eq!((x, y), ((4760 - 2479) / 2, (6814 - 3508) / 2));
        // Fit to the paper makes it as large as the area allows.
        let (_, (_, _, w, h)) = placement(a4, area, 300.0, Fit::Fill);
        assert!(w == 4760 || h == 6814, "{w} x {h}");
        // A page too large for the paper is shrunk, or left at real size and cut.
        let big = (2000.0, 3000.0);
        let (_, (_, _, w, _)) = placement(big, area, 300.0, Fit::Shrink);
        assert!(w <= 4760);
        let (_, (x, _, w, _)) = placement(big, area, 300.0, Fit::Actual);
        assert_eq!(w, 8333);
        assert!(x < 0, "centred, reaching past both sides");
        // A landscape page on portrait paper is turned.
        let (turn, (_, _, w, h)) = placement((842.0, 595.0), area, 300.0, Fit::Shrink);
        assert!(turn && h > w);
    }

    #[test]
    fn copies_made_by_the_reader_come_in_the_chosen_order() {
        assert_eq!(with_copies(&[0, 1, 2], 2, true), vec![0, 1, 2, 0, 1, 2]);
        assert_eq!(with_copies(&[0, 1, 2], 2, false), vec![0, 0, 1, 1, 2, 2]);
        assert_eq!(with_copies(&[4], 0, true), vec![4]);
    }

    #[test]
    fn black_and_white_keeps_lightness() {
        let mut image = PageImage { width: 3, height: 1, pixels: vec![0x00FF_0000, 0x00FF_FFFF, 0x0000_0000] };
        to_gray(&mut image);
        assert_eq!(image.pixels[1], 0x00FF_FFFF);
        assert_eq!(image.pixels[2], 0);
        let r = image.pixels[0];
        assert!(r == (r & 0xff) * 0x0001_0101 && (r & 0xff) == 76, "{r:x}");
    }
    use rogeha_core::PageImage;

    const W: u32 = 0x00FF_FFFF;

    /// A white page with the given dots: (x, y, colour).
    fn page(width: usize, height: usize, dots: &[(usize, usize, u32)]) -> PageImage {
        let mut pixels = vec![W; width * height];
        for (x, y, colour) in dots {
            pixels[y * width + x] = *colour;
        }
        PageImage { width, height, pixels }
    }

    #[test]
    fn blank_paper_is_not_sent() {
        assert_eq!(pieces(&page(40, 30, &[])), []);
    }

    #[test]
    fn stretches_closer_than_the_gap_count_as_one() {
        let flags = [false, true, false, false, true, true, false];
        assert_eq!(runs(&flags, 1), [(1, 2), (4, 6)]);
        assert_eq!(runs(&flags, 3), [(1, 6)]);
    }

    #[test]
    fn only_the_part_with_ink_is_sent() {
        let image = page(40, 30, &[(5, 10, 0), (7, 11, 0)]);
        assert_eq!(pieces(&image), [Piece { x0: 5, x1: 8, y0: 10, y1: 12, depth: Depth::Gray4 }]);
    }

    #[test]
    fn white_rows_and_wide_white_gaps_cut_the_page() {
        // Two lines; the second has two columns far apart.
        let image = page(100, 30, &[(5, 2, 0), (9, 2, 0), (5, 20, 0), (90, 20, 0)]);
        let found = pieces(&image);
        let boxes: Vec<_> = found.iter().map(|p| (p.x0, p.x1, p.y0, p.y1)).collect();
        assert_eq!(boxes, [(5, 10, 2, 3), (5, 6, 20, 21), (90, 91, 20, 21)]);
    }

    #[test]
    fn colour_and_photos_get_more_bits() {
        // A black word, then a red word after a word gap: two pieces of different depth.
        let found = pieces(&page(40, 3, &[(1, 1, 0), (2, 1, 0), (10, 1, 0xFF0000)]));
        assert_eq!(found.iter().map(|p| p.depth).collect::<Vec<_>>(), [Depth::Gray4, Depth::Colour]);
        // Mostly middle greys: a photo.
        let found = pieces(&page(4, 1, &[(0, 0, 0x808080), (1, 0, 0x707070), (2, 0, 0x909090), (3, 0, 0)]));
        assert_eq!(found[0].depth, Depth::Gray8);
    }

    #[test]
    fn rows_are_packed_and_padded_to_four_bytes() {
        let image = PageImage { width: 4, height: 2, pixels: vec![W, 0x000000, 0x808080, W, W, 0x112233, W, W] };
        let mut out = Vec::new();
        pack(&image, &Piece { x0: 1, x1: 3, y0: 0, y1: 2, depth: Depth::Gray8 }, &mut out);
        assert_eq!(out, [0x00, 0x80, 0, 0, 0x33, 0xFF, 0, 0]);
        // Blue, green, red, then one byte of padding; only the second row.
        pack(&image, &Piece { x0: 1, x1: 2, y0: 1, y1: 2, depth: Depth::Colour }, &mut out);
        assert_eq!(out, [0x33, 0x22, 0x11, 0]);
        // 16 grey levels: black is 0, middle grey 8, white 15; two pixels per byte.
        pack(&image, &Piece { x0: 0, x1: 3, y0: 0, y1: 1, depth: Depth::Gray4 }, &mut out);
        assert_eq!(out, [0xF0, 0x80, 0, 0]);
    }

    #[test]
    fn a_quarter_turn_moves_the_top_left_corner_to_the_top_right() {
        // 3 wide, 2 high:  1 2 3 / 4 5 6
        let image = rogeha_core::PageImage { width: 3, height: 2, pixels: vec![1, 2, 3, 4, 5, 6] };
        let turned = super::quarter_turn(&image);
        assert_eq!((turned.width, turned.height), (2, 3));
        assert_eq!(turned.pixels, vec![4, 1, 5, 2, 6, 3]);
    }
}
