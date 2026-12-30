//! Document tools that run in helper processes: **Compress PDF** (`Tools > Compress PDF…`) and
//! **Recognize Text (OCR)** (`Tools > Recognize Text (OCR)…`). Both reuse the Windows reader's
//! helper runners (`--compress`, `--ocr`), `Stopper` cancellation, and Tesseract language downloads.

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{
    NSBackingStoreType, NSButton, NSColor, NSControlStateValueOff, NSControlStateValueOn, NSFont, NSLineBreakMode,
    NSModalResponseOK, NSSavePanel, NSTextField, NSWindow, NSWindowStyleMask,
};
use objc2_core_foundation::{CGPoint, CGSize};
use objc2_foundation::{NSArray, NSURL};
use rogeha_core::Preset;

use super::document::{self, Document, with};
use super::find::rect;
use super::ns;
use crate::app::{
    CompressOutcome, OCR_LANGUAGES, OcrMsg, Stopper, megabytes, ocr_download, ocr_installed, run_compress_helper,
    run_ocr_helper,
};

const COMP_W: f64 = 460.0;
const COMP_H: f64 = 410.0;
const OCR_W: f64 = 460.0;
const OCR_H: f64 = 380.0;

#[derive(Default)]
pub(super) struct Tools {
    compress: Option<CompressSheet>,
    ocr: Option<OcrSheet>,
}

struct CompressSheet {
    window: Retained<NSWindow>,
    preset: Preset,
    radios: Vec<Retained<NSButton>>,
    status: Retained<NSTextField>,
    start_btn: Retained<NSButton>,
    cancel_btn: Retained<NSButton>,
    open_btn: Retained<NSButton>,
    close_btn: Retained<NSButton>,
    running: bool,
    stopper: Stopper,
    output: Option<PathBuf>,
}

struct OcrSheet {
    window: Retained<NSWindow>,
    chosen: [bool; OCR_LANGUAGES.len()],
    checks: Vec<Retained<NSButton>>,
    missing_lbl: Retained<NSTextField>,
    download_btn: Retained<NSButton>,
    status: Retained<NSTextField>,
    start_btn: Retained<NSButton>,
    cancel_btn: Retained<NSButton>,
    open_btn: Retained<NSButton>,
    close_btn: Retained<NSButton>,
    running: bool,
    downloading: bool,
    stopper: Stopper,
    output: Option<PathBuf>,
}

// ----- Pure helpers (unit-tested) -----

fn suggested_name(path: &Path, suffix: &str) -> String {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "document".into());
    format!("{stem}-{suffix}.pdf")
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

fn compress_summary(outcome: &CompressOutcome) -> (String, bool) {
    match outcome {
        CompressOutcome::Done { before, after, restored, images_untouched, pictures, picture_dpi, limit_dpi, output } => {
            let mut lines = Vec::new();
            let saved = if *before > 0 { 100.0 - *after as f64 * 100.0 / *before as f64 } else { 0.0 };
            if saved >= 1.0 {
                lines.push(format!("{} to {} ({saved:.0}% smaller).", megabytes(*before), megabytes(*after)));
            } else {
                lines.push("This file is already compact; the copy is not smaller.".into());
            }
            let share = if *before > 0 { *pictures as f64 * 100.0 / *before as f64 } else { 0.0 };
            if share < 25.0 {
                lines.push(format!("Pictures were only {share:.0}% of this file; other settings give about the same size."));
            } else if *picture_dpi > 0 && (*picture_dpi as f32) <= *limit_dpi as f32 * 1.125 {
                let advice = if *limit_dpi > 96 {
                    "Only a setting with a lower limit makes them smaller."
                } else {
                    "There is little left to save."
                };
                lines.push(format!(
                    "Pictures are at about {picture_dpi} dpi (within this setting's {limit_dpi} dpi limit). {advice}"
                ));
            }
            if *images_untouched {
                lines.push("Images were left untouched to protect other content in this file.".into());
            } else if *restored > 0 {
                lines.push(format!("{restored} page(s) were kept as in the original to protect their text."));
            }
            lines.push(output.display().to_string());
            (lines.join("\n"), false)
        }
        CompressOutcome::Failed(err) => (err.clone(), true),
        CompressOutcome::Cancelled => ("Cancelled. No copy was written; the original is unchanged.".into(), false),
    }
}

fn ocr_language_spec(chosen: &[bool; OCR_LANGUAGES.len()]) -> String {
    OCR_LANGUAGES
        .iter()
        .zip(chosen.iter())
        .filter(|(_, on)| **on)
        .map(|((code, _), _)| *code)
        .collect::<Vec<_>>()
        .join("+")
}

fn ocr_done_summary(recognised: u64, with_text: u64, words: u64, output: &Path) -> String {
    let mut lines = Vec::new();
    if recognised == 0 {
        lines.push("Every page already had text; nothing needed to be recognized.".into());
    } else {
        let p = if recognised == 1 { "1 page".into() } else { format!("{recognised} pages") };
        lines.push(format!("Recognized text on {p} ({words} words)."));
        if with_text > 0 {
            lines.push(format!("{with_text} page(s) already had text and were left as they are."));
        }
    }
    lines.push(output.display().to_string());
    lines.join("\n")
}

// ----- Shared UI helpers -----

fn wrapping_label(text: &str, mtm: MainThreadMarker, width: f64, size: f64, muted: bool) -> Retained<NSTextField> {
    let lbl = NSTextField::wrappingLabelWithString(&ns(text), mtm);
    lbl.setFont(Some(&NSFont::systemFontOfSize(size)));
    let color = if muted { NSColor::secondaryLabelColor() } else { NSColor::labelColor() };
    lbl.setTextColor(Some(&color));
    lbl.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    lbl.setPreferredMaxLayoutWidth(width);
    let fit = lbl.sizeThatFits(CGSize { width, height: 10_000.0 });
    lbl.setFrame(rect(0.0, 0.0, width, fit.height.max(16.0)));
    lbl
}

fn set_status(lbl: &NSTextField, text: &str, is_error: bool) {
    lbl.setStringValue(&ns(text));
    let color = if is_error { NSColor::systemRedColor() } else { NSColor::labelColor() };
    lbl.setTextColor(Some(&color));
}

pub(super) fn closing(id: usize) {
    let sheets = with(id, |d| {
        let mut out = Vec::new();
        if let Some(s) = d.tools.compress.take() {
            if s.running {
                s.stopper.cancel();
            }
            out.push((d.window.clone(), s.window));
        }
        if let Some(s) = d.tools.ocr.take() {
            if s.running {
                s.stopper.cancel();
            }
            out.push((d.window.clone(), s.window));
        }
        out
    })
    .unwrap_or_default();
    for (parent, sheet) in sheets {
        parent.endSheet(&sheet);
        sheet.orderOut(None);
    }
}

// ----- Compress PDF sheet -----

pub(super) fn show_compress(id: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let Some(delegate) = document::delegate(id) else { return };
    if with(id, |d| d.tools.compress.is_some() || d.tools.ocr.is_some()).unwrap_or(true) {
        return;
    }
    super::forms::finish(id, true);
    let Some((path, dirty, parent)) = with(id, |d| {
        let dirty = d.info.as_ref().is_some_and(|i| i.dirty);
        (d.path.clone(), dirty, d.window.clone())
    }) else {
        return;
    };
    let size = std::fs::metadata(&path).ok().map(|m| m.len());
    let sheet = build_compress_sheet(mtm, &delegate, size, dirty);
    let window = sheet.window.clone();
    with(id, |d| d.tools.compress = Some(sheet));
    parent.beginSheet_completionHandler(&window, None);
}

fn build_compress_sheet(mtm: MainThreadMarker, delegate: &document::WindowDelegate, size: Option<u64>, dirty: bool) -> CompressSheet {
    let top = |y: f64, h: f64| COMP_H - y - h;
    // SAFETY: plain titled sheet window owned by `CompressSheet` and closed explicitly.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            rect(0.0, 0.0, COMP_W, COMP_H),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: owned by `CompressSheet`.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&ns("Compress PDF"));
    let content = window.contentView().expect("a window has a content view");
    let target: &AnyObject = delegate;
    let button = |title: &str, action: objc2::runtime::Sel| {
        // SAFETY: delegate implements every compress…: action and outlives the sheet.
        unsafe { NSButton::buttonWithTitle_target_action(&ns(title), Some(target), Some(action), mtm) }
    };

    let intro = wrapping_label(
        "Makes a PDF smaller by re-encoding pictures and removing data no reader shows. Text, comments and black-and-white pages stay exact. You get a new file; the original is unchanged.",
        mtm,
        COMP_W - 32.0,
        12.5,
        false,
    );
    intro.setFrameOrigin(CGPoint { x: 16.0, y: top(14.0, intro.frame().size.height) });
    content.addSubview(&intro);

    if let Some(bytes) = size {
        let sz = wrapping_label(&format!("Current size: {}", megabytes(bytes)), mtm, COMP_W - 32.0, 11.5, true);
        sz.setFrameOrigin(CGPoint { x: 16.0, y: top(72.0, sz.frame().size.height) });
        content.addSubview(&sz);
    }

    let mut radios = Vec::new();
    let mut y = 96.0;
    for (i, preset) in Preset::ALL.iter().enumerate() {
        // SAFETY: delegate implements compressPreset:.
        let radio = unsafe { NSButton::radioButtonWithTitle_target_action(&ns(preset.label()), Some(target), Some(sel!(compressPreset:)), mtm) };
        radio.setTag(i as isize);
        radio.setState(if *preset == Preset::Balanced { NSControlStateValueOn } else { NSControlStateValueOff });
        radio.sizeToFit();
        radio.setFrameOrigin(CGPoint { x: 16.0, y: top(y, 18.0) });
        content.addSubview(&radio);
        radios.push(radio);

        let desc = wrapping_label(preset.description(), mtm, COMP_W - 52.0, 11.0, true);
        desc.setFrameOrigin(CGPoint { x: 36.0, y: top(y + 20.0, desc.frame().size.height) });
        content.addSubview(&desc);
        y += 42.0;
    }

    let status = NSTextField::wrappingLabelWithString(&ns(if dirty { "Save your changes first, then compress." } else { "" }), mtm);
    status.setFont(Some(&NSFont::systemFontOfSize(12.0)));
    status.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    status.setFrame(rect(16.0, 52.0, COMP_W - 32.0, 86.0));
    content.addSubview(&status);

    let open_btn = button("Open Compressed File", sel!(compressOpenResult:));
    open_btn.sizeToFit();
    let ow = open_btn.frame().size.width.max(150.0);
    open_btn.setFrame(rect(16.0, 14.0, ow, 28.0));
    open_btn.setHidden(true);
    content.addSubview(&open_btn);

    let cancel_btn = button("Cancel", sel!(compressCancel:));
    cancel_btn.sizeToFit();
    let canw = cancel_btn.frame().size.width.max(76.0);
    cancel_btn.setFrame(rect(16.0, 14.0, canw, 28.0));
    cancel_btn.setHidden(true);
    content.addSubview(&cancel_btn);

    let start_btn = button("Compress and Save Copy\u{2026}", sel!(compressStart:));
    start_btn.setKeyEquivalent(&ns("\r"));
    start_btn.sizeToFit();
    let sw = start_btn.frame().size.width.max(176.0);
    start_btn.setFrame(rect(COMP_W - 16.0 - sw, 14.0, sw, 28.0));
    start_btn.setEnabled(!dirty);
    content.addSubview(&start_btn);

    let close_btn = button("Close", sel!(compressClose:));
    close_btn.setKeyEquivalent(&ns("\u{1b}"));
    close_btn.sizeToFit();
    let clw = close_btn.frame().size.width.max(76.0);
    close_btn.setFrame(rect(COMP_W - 16.0 - sw - 10.0 - clw, 14.0, clw, 28.0));
    content.addSubview(&close_btn);

    CompressSheet {
        window,
        preset: Preset::Balanced,
        radios,
        status,
        start_btn,
        cancel_btn,
        open_btn,
        close_btn,
        running: false,
        stopper: Stopper::default(),
        output: None,
    }
}

pub(super) fn compress_preset(id: usize, tag: isize) {
    with(id, |d| {
        let Some(sheet) = &mut d.tools.compress else { return };
        let Ok(idx) = usize::try_from(tag) else { return };
        let Some(&preset) = Preset::ALL.get(idx) else { return };
        sheet.preset = preset;
        for (i, r) in sheet.radios.iter().enumerate() {
            r.setState(if i == idx { NSControlStateValueOn } else { NSControlStateValueOff });
        }
    });
}

pub(super) fn compress_start(id: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let info = with(id, |d| {
        let sheet = d.tools.compress.as_ref()?;
        if sheet.running || d.info.as_ref().is_some_and(|i| i.dirty) {
            return None;
        }
        Some((d.path.clone(), sheet.preset))
    })
    .flatten();
    let Some((input, preset)) = info else { return };

    let panel = NSSavePanel::savePanel(mtm);
    #[allow(deprecated)]
    panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&[ns("pdf")])));
    panel.setNameFieldStringValue(&ns(&suggested_name(&input, "compressed")));
    if let Some(dir) = input.parent() {
        panel.setDirectoryURL(Some(&NSURL::fileURLWithPath(&ns(&dir.to_string_lossy()))));
    }
    if panel.runModal() != NSModalResponseOK {
        return;
    }
    let Some(output) = panel.URL().and_then(|u| u.path()).map(|p| PathBuf::from(p.to_string())) else { return };
    if same_file(&input, &output) {
        with(id, |d| {
            if let Some(sheet) = &d.tools.compress {
                set_status(&sheet.status, "Choose a different name: the original file is always kept.", true);
            }
        });
        return;
    }

    let stopper = Stopper::default();
    let worker_stopper = stopper.clone();
    with(id, |d| {
        let Some(sheet) = &mut d.tools.compress else { return };
        sheet.running = true;
        sheet.stopper = stopper;
        sheet.output = None;
        for r in &sheet.radios {
            r.setEnabled(false);
        }
        sheet.start_btn.setEnabled(false);
        sheet.close_btn.setEnabled(false);
        sheet.open_btn.setHidden(true);
        sheet.cancel_btn.setHidden(false);
        set_status(&sheet.status, "Compressing\u{2026} large scans can take a minute.", false);
    });

    std::thread::spawn(move || {
        let outcome = run_compress_helper(input, output, preset, &worker_stopper);
        dispatch2::DispatchQueue::main().exec_async(move || {
            with(id, |d| {
                let Some(sheet) = &mut d.tools.compress else { return };
                sheet.running = false;
                for r in &sheet.radios {
                    r.setEnabled(true);
                }
                sheet.start_btn.setEnabled(true);
                sheet.close_btn.setEnabled(true);
                sheet.cancel_btn.setHidden(true);
                let (msg, is_err) = compress_summary(&outcome);
                set_status(&sheet.status, &msg, is_err);
                if let CompressOutcome::Done { output, .. } = outcome {
                    sheet.output = Some(output);
                    sheet.open_btn.setHidden(false);
                }
            });
        });
    });
}

pub(super) fn compress_cancel(id: usize) {
    with(id, |d| {
        if let Some(sheet) = &d.tools.compress
            && sheet.running
        {
            sheet.stopper.cancel();
        }
    });
}

pub(super) fn compress_close(id: usize) {
    let sheet = with(id, |d| {
        if d.tools.compress.as_ref().is_some_and(|s| s.running) {
            return None;
        }
        d.tools.compress.take().map(|s| (d.window.clone(), s.window))
    })
    .flatten();
    if let Some((parent, sheet)) = sheet {
        parent.endSheet(&sheet);
        sheet.orderOut(None);
    }
}

pub(super) fn compress_open_result(id: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let path = with(id, |d| d.tools.compress.as_ref().and_then(|s| s.output.clone())).flatten();
    compress_close(id);
    if let Some(path) = path {
        document::open(mtm, path);
    }
}

// ----- Recognize Text (OCR) sheet -----

pub(super) fn show_ocr(id: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let Some(delegate) = document::delegate(id) else { return };
    if with(id, |d| d.tools.compress.is_some() || d.tools.ocr.is_some()).unwrap_or(true) {
        return;
    }
    super::forms::finish(id, true);
    let Some((dirty, parent)) = with(id, |d| (d.info.as_ref().is_some_and(|i| i.dirty), d.window.clone())) else {
        return;
    };
    let sheet = build_ocr_sheet(mtm, &delegate, dirty);
    let window = sheet.window.clone();
    with(id, |d| {
        d.tools.ocr = Some(sheet);
        refresh_ocr_ui(d);
    });
    parent.beginSheet_completionHandler(&window, None);
}

fn build_ocr_sheet(mtm: MainThreadMarker, delegate: &document::WindowDelegate, dirty: bool) -> OcrSheet {
    let top = |y: f64, h: f64| OCR_H - y - h;
    // SAFETY: plain titled sheet window owned by `OcrSheet` and closed explicitly.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            rect(0.0, 0.0, OCR_W, OCR_H),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: owned by `OcrSheet`.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&ns("Recognize Text (OCR)"));
    let content = window.contentView().expect("a window has a content view");
    let target: &AnyObject = delegate;
    let button = |title: &str, action: objc2::runtime::Sel| {
        // SAFETY: delegate implements every ocr…: action and outlives the sheet.
        unsafe { NSButton::buttonWithTitle_target_action(&ns(title), Some(target), Some(action), mtm) }
    };

    let intro = wrapping_label(
        "Reads the text in scanned pages so you can search, select and copy it. The pages look the same; text is added as an invisible layer. You get a new file; the original is unchanged.",
        mtm,
        OCR_W - 32.0,
        12.5,
        false,
    );
    intro.setFrameOrigin(CGPoint { x: 16.0, y: top(14.0, intro.frame().size.height) });
    content.addSubview(&intro);

    let lang_heading = NSTextField::labelWithString(&ns("Language of the document:"), mtm);
    lang_heading.setFrame(rect(16.0, top(74.0, 18.0), 220.0, 18.0));
    content.addSubview(&lang_heading);

    let mut chosen = [false; OCR_LANGUAGES.len()];
    chosen[0] = true;
    let mut checks = Vec::new();
    for (i, (_, name)) in OCR_LANGUAGES.iter().enumerate() {
        // SAFETY: delegate implements ocrToggleLang:.
        let cb = unsafe { NSButton::checkboxWithTitle_target_action(&ns(name), Some(target), Some(sel!(ocrToggleLang:)), mtm) };
        cb.setTag(i as isize);
        cb.setState(if chosen[i] { NSControlStateValueOn } else { NSControlStateValueOff });
        let col = (i % 4) as f64;
        let row = (i / 4) as f64;
        cb.setFrame(rect(16.0 + col * 108.0, top(98.0 + row * 24.0, 20.0), 104.0, 20.0));
        content.addSubview(&cb);
        checks.push(cb);
    }

    let missing_lbl = NSTextField::wrappingLabelWithString(&ns(""), mtm);
    missing_lbl.setFont(Some(&NSFont::systemFontOfSize(11.5)));
    missing_lbl.setTextColor(Some(&NSColor::secondaryLabelColor()));
    missing_lbl.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    missing_lbl.setFrame(rect(16.0, top(152.0, 34.0), OCR_W - 32.0, 34.0));
    content.addSubview(&missing_lbl);

    let download_btn = button("Download Language Data", sel!(ocrDownload:));
    download_btn.sizeToFit();
    let dw = download_btn.frame().size.width.max(170.0);
    download_btn.setFrame(rect(16.0, top(192.0, 26.0), dw, 26.0));
    download_btn.setHidden(true);
    content.addSubview(&download_btn);

    let status = NSTextField::wrappingLabelWithString(&ns(if dirty { "Save your changes first, then recognize text." } else { "" }), mtm);
    status.setFont(Some(&NSFont::systemFontOfSize(12.0)));
    status.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    status.setFrame(rect(16.0, 52.0, OCR_W - 32.0, 96.0));
    content.addSubview(&status);

    let open_btn = button("Open Searchable File", sel!(ocrOpenResult:));
    open_btn.sizeToFit();
    let ow = open_btn.frame().size.width.max(150.0);
    open_btn.setFrame(rect(16.0, 14.0, ow, 28.0));
    open_btn.setHidden(true);
    content.addSubview(&open_btn);

    let cancel_btn = button("Cancel", sel!(ocrCancel:));
    cancel_btn.sizeToFit();
    let canw = cancel_btn.frame().size.width.max(76.0);
    cancel_btn.setFrame(rect(16.0, 14.0, canw, 28.0));
    cancel_btn.setHidden(true);
    content.addSubview(&cancel_btn);

    let start_btn = button("Recognize and Save Copy\u{2026}", sel!(ocrStart:));
    start_btn.setKeyEquivalent(&ns("\r"));
    start_btn.sizeToFit();
    let sw = start_btn.frame().size.width.max(182.0);
    start_btn.setFrame(rect(OCR_W - 16.0 - sw, 14.0, sw, 28.0));
    content.addSubview(&start_btn);

    let close_btn = button("Close", sel!(ocrClose:));
    close_btn.setKeyEquivalent(&ns("\u{1b}"));
    close_btn.sizeToFit();
    let clw = close_btn.frame().size.width.max(76.0);
    close_btn.setFrame(rect(OCR_W - 16.0 - sw - 10.0 - clw, 14.0, clw, 28.0));
    content.addSubview(&close_btn);

    OcrSheet {
        window,
        chosen,
        checks,
        missing_lbl,
        download_btn,
        status,
        start_btn,
        cancel_btn,
        open_btn,
        close_btn,
        running: false,
        downloading: false,
        stopper: Stopper::default(),
        output: None,
    }
}

fn refresh_ocr_ui(d: &Document) {
    let Some(sheet) = &d.tools.ocr else { return };
    let dirty = d.info.as_ref().is_some_and(|i| i.dirty);
    let busy = sheet.running || sheet.downloading;
    let any_chosen = sheet.chosen.iter().any(|&on| on);
    let missing: Vec<&str> = OCR_LANGUAGES
        .iter()
        .zip(sheet.chosen)
        .filter(|((code, _), on)| *on && !ocr_installed(code))
        .map(|((_, name), _)| *name)
        .collect();

    for cb in &sheet.checks {
        cb.setEnabled(!busy);
    }
    if missing.is_empty() {
        sheet.missing_lbl.setStringValue(&ns(""));
        sheet.download_btn.setHidden(true);
    } else {
        sheet.missing_lbl.setStringValue(&ns(&format!(
            "Language data needed for: {} (about 4 MB each, downloaded once from GitHub).",
            missing.join(", ")
        )));
        sheet.download_btn.setHidden(false);
        sheet.download_btn.setEnabled(!busy);
    }
    sheet.start_btn.setEnabled(!busy && !dirty && any_chosen && missing.is_empty());
    sheet.close_btn.setEnabled(!busy);
    sheet.cancel_btn.setHidden(!sheet.running);
}

pub(super) fn ocr_toggle_lang(id: usize, tag: isize) {
    with(id, |d| {
        let Some(sheet) = &mut d.tools.ocr else { return };
        let Ok(idx) = usize::try_from(tag) else { return };
        if idx < sheet.chosen.len() {
            sheet.chosen[idx] = sheet.checks[idx].state() == NSControlStateValueOn;
        }
        refresh_ocr_ui(d);
    });
}

pub(super) fn ocr_download_missing(id: usize) {
    let codes: Vec<&'static str> = with(id, |d| {
        let sheet = d.tools.ocr.as_ref()?;
        if sheet.running || sheet.downloading {
            return None;
        }
        Some(
            OCR_LANGUAGES
                .iter()
                .zip(sheet.chosen)
                .filter(|((code, _), on)| *on && !ocr_installed(code))
                .map(|((code, _), _)| *code)
                .collect(),
        )
    })
    .flatten()
    .unwrap_or_default();
    if codes.is_empty() {
        return;
    }

    with(id, |d| {
        if let Some(sheet) = &mut d.tools.ocr {
            sheet.downloading = true;
            set_status(&sheet.status, "Downloading language data\u{2026}", false);
        }
        refresh_ocr_ui(d);
    });

    std::thread::spawn(move || {
        let result = ocr_download(codes);
        dispatch2::DispatchQueue::main().exec_async(move || {
            with(id, |d| {
                if let Some(sheet) = &mut d.tools.ocr {
                    sheet.downloading = false;
                    match result {
                        Ok(()) => set_status(&sheet.status, "Language data downloaded and verified.", false),
                        Err(e) => set_status(&sheet.status, &e, true),
                    }
                }
                refresh_ocr_ui(d);
            });
        });
    });
}

pub(super) fn ocr_start(id: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let info = with(id, |d| {
        let sheet = d.tools.ocr.as_ref()?;
        if sheet.running || sheet.downloading || d.info.as_ref().is_some_and(|i| i.dirty) {
            return None;
        }
        let lang = ocr_language_spec(&sheet.chosen);
        if lang.is_empty() {
            return None;
        }
        Some((d.path.clone(), lang))
    })
    .flatten();
    let Some((input, language)) = info else { return };

    let panel = NSSavePanel::savePanel(mtm);
    #[allow(deprecated)]
    panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&[ns("pdf")])));
    panel.setNameFieldStringValue(&ns(&suggested_name(&input, "searchable")));
    if let Some(dir) = input.parent() {
        panel.setDirectoryURL(Some(&NSURL::fileURLWithPath(&ns(&dir.to_string_lossy()))));
    }
    if panel.runModal() != NSModalResponseOK {
        return;
    }
    let Some(output) = panel.URL().and_then(|u| u.path()).map(|p| PathBuf::from(p.to_string())) else { return };
    if same_file(&input, &output) {
        with(id, |d| {
            if let Some(sheet) = &d.tools.ocr {
                set_status(&sheet.status, "Choose a different name: the original file is always kept.", true);
            }
        });
        return;
    }

    let stopper = Stopper::default();
    let worker_stopper = stopper.clone();
    with(id, |d| {
        if let Some(sheet) = &mut d.tools.ocr {
            sheet.running = true;
            sheet.stopper = stopper;
            sheet.output = None;
            sheet.open_btn.setHidden(true);
            set_status(&sheet.status, "Starting text recognition\u{2026}", false);
        }
        refresh_ocr_ui(d);
    });

    let (tx, rx) = mpsc::channel::<OcrMsg>();
    std::thread::spawn(move || {
        let wake = move || {
            while let Ok(msg) = rx.try_recv() {
                if let OcrMsg::Progress(page, of) = msg {
                    dispatch2::DispatchQueue::main().exec_async(move || {
                        with(id, |d| {
                            if let Some(sheet) = &d.tools.ocr
                                && sheet.running
                            {
                                set_status(&sheet.status, &format!("Reading page {page} of {of}\u{2026}"), false);
                            }
                        });
                    });
                }
            }
        };
        let result = run_ocr_helper(input, output, language, &worker_stopper, &tx, &wake);
        dispatch2::DispatchQueue::main().exec_async(move || {
            with(id, |d| {
                if let Some(sheet) = &mut d.tools.ocr {
                    sheet.running = false;
                    match result {
                        OcrMsg::Done { recognised, with_text, words, output } => {
                            set_status(&sheet.status, &ocr_done_summary(recognised, with_text, words, &output), false);
                            sheet.output = Some(output);
                            sheet.open_btn.setHidden(false);
                        }
                        OcrMsg::Failed(e) => set_status(&sheet.status, &e, true),
                        OcrMsg::Cancelled => {
                            set_status(&sheet.status, "Cancelled. No copy was written; the original is unchanged.", false);
                        }
                        OcrMsg::Progress(_, _) | OcrMsg::Downloaded(_) => {}
                    }
                }
                refresh_ocr_ui(d);
            });
        });
    });
}

pub(super) fn ocr_cancel(id: usize) {
    with(id, |d| {
        if let Some(sheet) = &d.tools.ocr
            && sheet.running
        {
            sheet.stopper.cancel();
        }
    });
}

pub(super) fn ocr_close(id: usize) {
    let sheet = with(id, |d| {
        if d.tools.ocr.as_ref().is_some_and(|s| s.running || s.downloading) {
            return None;
        }
        d.tools.ocr.take().map(|s| (d.window.clone(), s.window))
    })
    .flatten();
    if let Some((parent, sheet)) = sheet {
        parent.endSheet(&sheet);
        sheet.orderOut(None);
    }
}

pub(super) fn ocr_open_result(id: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let path = with(id, |d| d.tools.ocr.as_ref().and_then(|s| s.output.clone())).flatten();
    ocr_close(id);
    if let Some(path) = path {
        document::open(mtm, path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggested_names_keep_the_stem() {
        assert_eq!(suggested_name(Path::new("/tmp/scan.pdf"), "compressed"), "scan-compressed.pdf");
        assert_eq!(suggested_name(Path::new("/tmp/scan.pdf"), "searchable"), "scan-searchable.pdf");
    }

    #[test]
    fn ocr_language_spec_joins_selected_codes() {
        let mut chosen = [false; OCR_LANGUAGES.len()];
        chosen[0] = true;
        chosen[1] = true;
        assert_eq!(ocr_language_spec(&chosen), "eng+deu");
    }

    #[test]
    fn compress_summary_reports_savings_and_cancellation() {
        let (msg, err) = compress_summary(&CompressOutcome::Done {
            before: 8_000_000,
            after: 1_000_000,
            restored: 0,
            images_untouched: false,
            pictures: 7_500_000,
            picture_dpi: 300,
            limit_dpi: 200,
            output: PathBuf::from("/tmp/out.pdf"),
        });
        assert!(!err);
        assert!(msg.contains("8.0 MB to 1.0 MB (88% smaller)"));

        let (msg, err) = compress_summary(&CompressOutcome::Cancelled);
        assert!(!err);
        assert!(msg.contains("Cancelled"));
    }

    #[test]
    fn ocr_done_summary_reports_pages_and_words() {
        let msg = ocr_done_summary(3, 1, 420, Path::new("/tmp/out.pdf"));
        assert!(msg.contains("3 pages (420 words)"));
        assert!(msg.contains("1 page(s) already had text"));
    }
}
