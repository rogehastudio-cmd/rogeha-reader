//! "Black out (redact)" in the Mac app (`Tools > Black Out…`): opens a floating utility panel beside
//! the document so the user can drag boxes over areas to remove, click a box to take it away, mark
//! the same box on every page, or search and mark a text everywhere (`Request::FindAll`).
//!
//! Saving runs `Request::Redact` on the document thread to write a brand-new copy (the original is
//! never changed), removes text, picture dots, drawings, overlapping comments/links/fields and hidden
//! metadata, and searches the written copy afterwards to confirm nothing marked remains.

use std::path::{Path, PathBuf};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{
    NSAlert, NSApplication, NSBackingStoreType, NSBezierPath, NSButton, NSColor, NSControlStateValueOff,
    NSControlStateValueOn, NSFont, NSLineBreakMode, NSModalResponseOK, NSPanel, NSRectFillUsingOperation, NSSavePanel,
    NSTextField, NSWindowOrderingMode, NSWindowStyleMask, NSCompositingOperation,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSArray, NSURL};
use rogeha_core::{HitQuad, RedactArea, RedactReport, Request};

use super::document::{self, Document, file_name, with};
use super::find::rect;
use super::layout::Rect;
use super::ns;

const PANEL_W: f64 = 360.0;
const PANEL_H: f64 = 290.0;

#[derive(Default)]
pub(super) struct Redact {
    panel: Option<Panel>,
    pub(super) marks: Vec<RedactArea>,
    pub(super) terms: Vec<String>,
    every_page: bool,
    drag: Option<(usize, (f32, f32), (f32, f32))>,
    dragged: bool,
    finding: Option<String>,
    pub(super) busy: bool,
}

struct Panel {
    window: Retained<NSPanel>,
    every_cb: Retained<NSButton>,
    find_field: Retained<NSTextField>,
    find_btn: Retained<NSButton>,
    note_lbl: Retained<NSTextField>,
    count_lbl: Retained<NSTextField>,
    clear_btn: Retained<NSButton>,
    apply_btn: Retained<NSButton>,
    cancel_btn: Retained<NSButton>,
}

// ----- Pure helpers (unit-tested) -----

fn ordered(a: (f32, f32), b: (f32, f32)) -> (f32, f32, f32, f32) {
    (a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1))
}

fn contains(r: (f32, f32, f32, f32), p: (f32, f32)) -> bool {
    p.0 >= r.0 && p.0 <= r.2 && p.1 >= r.1 && p.1 <= r.3
}

fn hit_area(page: usize, quad: &HitQuad) -> RedactArea {
    let x0 = quad.iter().map(|p| p.0).fold(f32::MAX, f32::min);
    let y0 = quad.iter().map(|p| p.1).fold(f32::MAX, f32::min);
    let x1 = quad.iter().map(|p| p.0).fold(f32::MIN, f32::max);
    let y1 = quad.iter().map(|p| p.1).fold(f32::MIN, f32::max);
    RedactArea { page, rect: (x0 - 1.0, y0 - 1.0, x1 + 1.0, y1 + 1.0) }
}

fn redacted_name(path: &Path) -> String {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Document".into());
    format!("{stem} (redacted).pdf")
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

fn count_summary(marks: &[RedactArea], terms: &[String]) -> String {
    let mut pages: Vec<usize> = marks.iter().map(|m| m.page).collect();
    pages.sort_unstable();
    pages.dedup();
    let mut base = match (marks.len(), pages.len()) {
        (0, _) if terms.is_empty() => "Nothing marked yet.".to_owned(),
        (0, _) => "No page boxes yet (text terms queued).".to_owned(),
        (1, _) => "1 box marked.".to_owned(),
        (n, 1) => format!("{n} boxes marked, on 1 page."),
        (n, p) => format!("{n} boxes marked, on {p} pages."),
    };
    if !terms.is_empty() {
        let quoted: Vec<String> = terms.iter().map(|t| format!("\u{201c}{t}\u{201d}")).collect();
        base.push_str(&format!(" Terms: {}", quoted.join(", ")));
    }
    base
}

fn report_message(path: &Path, report: &RedactReport) -> (String, String) {
    let name = file_name(path);
    if !report.left.is_empty() {
        return (
            "Marked text still found in copy".into(),
            format!(
                "Saved as {name}, but a marked text can still be found in it: in {}. Do not send this copy; \
                 black out those places too, or inspect the file.",
                report.left.join(", ")
            ),
        );
    }
    let pages = if report.pages == 1 { "1 page".to_owned() } else { format!("{} pages", report.pages) };
    let mut extra = match report.annotations_removed {
        0 => String::new(),
        1 => " A comment, link or form field was removed too.".to_owned(),
        n => format!(" {n} comments, links or form fields were removed too."),
    };
    if !report.cleaned.is_empty() {
        extra.push_str(&format!(" Also taken out: {}.", report.cleaned.join(", ")));
    }
    let checked = if report.pages > 0 || !report.cleaned.is_empty() {
        " The copy was searched afterwards: the marked texts are not in it."
    } else {
        ""
    };
    let head = if report.pages == 0 {
        "Nothing on the pages needed blacking out; ".to_owned()
    } else {
        format!("Blacked out on {pages}; ")
    };
    (
        "Blacked-out copy saved".into(),
        format!("{head}saved as {name}. This is the copy you see now; the original is unchanged.{extra}{checked}"),
    )
}

fn page_point(r: Rect, zoom: f64, x: f64, y: f64) -> (f32, f32) {
    let px = ((x - r.x) / zoom).clamp(0.0, r.w / zoom);
    let py = ((y - r.y) / zoom).clamp(0.0, r.h / zoom);
    (px as f32, py as f32)
}

fn inside_page(d: &Document, at: CGPoint) -> Option<(usize, (f32, f32))> {
    let page = d.layout.page_at(at.y);
    let r = d.layout.pages.get(page)?;
    if at.y >= r.y && at.y <= r.bottom() && at.x >= r.x && at.x <= r.x + r.w {
        Some((page, page_point(*r, d.layout.zoom, at.x, at.y)))
    } else {
        None
    }
}

// ----- Public hooks -----

pub(super) fn active(id: usize) -> bool {
    with(id, |d| d.redact.panel.is_some()).unwrap_or(false)
}

pub(super) fn show(id: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let Some(delegate) = document::delegate(id) else { return };
    if active(id) {
        with(id, |d| {
            if let Some(p) = &d.redact.panel {
                p.window.makeKeyAndOrderFront(None);
            }
        });
        return;
    }
    super::sign::cancel_placing(id);
    super::forms::finish(id, true);
    super::comments::close_editor(id);
    with(id, |d| d.comments.note_tool = false);

    let Some((parent, dirty)) = with(id, |d| (d.window.clone(), d.info.as_ref().is_some_and(|i| i.dirty))) else {
        return;
    };
    let panel = build_panel(mtm, &delegate, &parent, dirty);
    let child = panel.window.clone();
    with(id, |d| {
        d.redact.panel = Some(panel);
        d.redact.marks.clear();
        d.redact.terms.clear();
        d.redact.drag = None;
        d.redact.finding = None;
        refresh_panel(d);
        d.window.invalidateCursorRectsForView(&d.view);
        d.view.setNeedsDisplay(true);
    });
    // SAFETY: `child` is a valid non-parent NSPanel owned by `Redact::panel` and removed on close.
    unsafe { parent.addChildWindow_ordered(&child, NSWindowOrderingMode::Above) };
    child.makeKeyAndOrderFront(None);
}

pub(super) fn close(id: usize) {
    let child = with(id, |d| {
        if d.redact.busy {
            return None;
        }
        let panel = d.redact.panel.take()?;
        d.redact.marks.clear();
        d.redact.terms.clear();
        d.redact.drag = None;
        d.redact.finding = None;
        d.window.invalidateCursorRectsForView(&d.view);
        d.view.setNeedsDisplay(true);
        Some((d.window.clone(), panel.window))
    })
    .flatten();
    if let Some((parent, child)) = child {
        parent.removeChildWindow(&child);
        child.orderOut(None);
    }
}

pub(super) fn closing(id: usize) {
    let child = with(id, |d| {
        d.redact.busy = false;
        d.redact.panel.take().map(|p| (d.window.clone(), p.window))
    })
    .flatten();
    if let Some((parent, child)) = child {
        parent.removeChildWindow(&child);
        child.orderOut(None);
    }
}

fn build_panel(mtm: MainThreadMarker, delegate: &document::WindowDelegate, parent: &objc2_app_kit::NSWindow, dirty: bool) -> Panel {
    let pf = parent.frame();
    let origin = CGPoint {
        x: (pf.origin.x + pf.size.width - PANEL_W - 24.0).max(pf.origin.x + 16.0),
        y: (pf.origin.y + pf.size.height - PANEL_H - 64.0).max(pf.origin.y + 40.0),
    };
    let top = |y: f64, h: f64| PANEL_H - y - h;
    let window = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        CGRect { origin, size: CGSize { width: PANEL_W, height: PANEL_H } },
        NSWindowStyleMask::Titled | NSWindowStyleMask::UtilityWindow,
        NSBackingStoreType::Buffered,
        false,
    );
    // SAFETY: owned by `Panel`.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&ns("Black Out (Redact)"));
    let content = window.contentView().expect("a panel has a content view");
    let target: &AnyObject = delegate;
    let button = |title: &str, action: objc2::runtime::Sel| {
        // SAFETY: delegate implements every redact…: action and outlives the panel.
        unsafe { NSButton::buttonWithTitle_target_action(&ns(title), Some(target), Some(action), mtm) }
    };

    let intro = NSTextField::wrappingLabelWithString(
        &ns("Drag a box over what nobody should see. Click a box to remove it. Text and pictures under boxes are removed from a new copy; the original is unchanged."),
        mtm,
    );
    intro.setFont(Some(&NSFont::systemFontOfSize(11.5)));
    intro.setTextColor(Some(&NSColor::secondaryLabelColor()));
    intro.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    intro.setFrame(rect(16.0, top(12.0, 48.0), PANEL_W - 32.0, 48.0));
    content.addSubview(&intro);

    // SAFETY: delegate implements redactEveryPage:.
    let every_cb = unsafe { NSButton::checkboxWithTitle_target_action(&ns("Same box on every page"), Some(target), Some(sel!(redactEveryPage:)), mtm) };
    every_cb.setState(NSControlStateValueOff);
    every_cb.setFrame(rect(16.0, top(68.0, 20.0), PANEL_W - 32.0, 20.0));
    content.addSubview(&every_cb);

    let find_field = NSTextField::initWithFrame(NSTextField::alloc(mtm), rect(16.0, top(98.0, 22.0), 204.0, 22.0));
    find_field.setPlaceholderString(Some(&ns("A name, a number\u{2026}")));
    // SAFETY: delegate implements redactFind:.
    unsafe {
        find_field.setTarget(Some(target));
        find_field.setAction(Some(sel!(redactFind:)));
    }
    content.addSubview(&find_field);

    let find_btn = button("Mark Everywhere", sel!(redactFind:));
    find_btn.sizeToFit();
    let fw = find_btn.frame().size.width.max(116.0);
    find_btn.setFrame(rect(PANEL_W - 16.0 - fw, top(96.0, 26.0), fw, 26.0));
    content.addSubview(&find_btn);

    let note_lbl = NSTextField::wrappingLabelWithString(&ns(if dirty { "Save your changes first, then black out." } else { "" }), mtm);
    note_lbl.setFont(Some(&NSFont::systemFontOfSize(11.5)));
    note_lbl.setTextColor(Some(&NSColor::secondaryLabelColor()));
    note_lbl.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    note_lbl.setFrame(rect(16.0, top(130.0, 44.0), PANEL_W - 32.0, 44.0));
    content.addSubview(&note_lbl);

    let count_lbl = NSTextField::wrappingLabelWithString(&ns("Nothing marked yet."), mtm);
    count_lbl.setFont(Some(&NSFont::systemFontOfSize(12.0)));
    count_lbl.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    count_lbl.setFrame(rect(16.0, top(180.0, 38.0), PANEL_W - 110.0, 38.0));
    content.addSubview(&count_lbl);

    let clear_btn = button("Clear All", sel!(redactClear:));
    clear_btn.sizeToFit();
    let clw = clear_btn.frame().size.width.max(72.0);
    clear_btn.setFrame(rect(PANEL_W - 16.0 - clw, top(180.0, 24.0), clw, 24.0));
    content.addSubview(&clear_btn);

    let apply_btn = button("Black Out and Save As\u{2026}", sel!(redactApply:));
    apply_btn.setKeyEquivalent(&ns("\r"));
    apply_btn.sizeToFit();
    let aw = apply_btn.frame().size.width.max(170.0);
    apply_btn.setFrame(rect(PANEL_W - 16.0 - aw, 14.0, aw, 28.0));
    content.addSubview(&apply_btn);

    let cancel_btn = button("Cancel", sel!(redactCancel:));
    cancel_btn.setKeyEquivalent(&ns("\u{1b}"));
    cancel_btn.sizeToFit();
    let cw = cancel_btn.frame().size.width.max(74.0);
    cancel_btn.setFrame(rect(PANEL_W - 16.0 - aw - 10.0 - cw, 14.0, cw, 28.0));
    content.addSubview(&cancel_btn);

    Panel { window, every_cb, find_field, find_btn, note_lbl, count_lbl, clear_btn, apply_btn, cancel_btn }
}

fn refresh_panel(d: &Document) {
    let Some(panel) = &d.redact.panel else { return };
    let dirty = d.info.as_ref().is_some_and(|i| i.dirty);
    let busy = d.redact.busy;
    let has_marks = !d.redact.marks.is_empty() || !d.redact.terms.is_empty();
    panel.count_lbl.setStringValue(&ns(&count_summary(&d.redact.marks, &d.redact.terms)));
    panel.every_cb.setEnabled(!busy);
    panel.find_field.setEnabled(!busy);
    panel.find_btn.setEnabled(!busy && d.redact.finding.is_none());
    panel.clear_btn.setEnabled(!busy && has_marks);
    panel.apply_btn.setEnabled(!busy && !dirty && has_marks);
    panel.cancel_btn.setEnabled(!busy);
}

// ----- Mouse and drawing on PageView -----

pub(super) fn mouse_down(id: usize, at: CGPoint) -> bool {
    with(id, |d| {
        if d.redact.panel.is_none() {
            return false;
        }
        if d.redact.busy {
            return true;
        }
        d.redact.dragged = false;
        d.redact.drag = inside_page(d, at).map(|(page, p)| (page, p, p));
        true
    })
    .unwrap_or(false)
}

pub(super) fn mouse_dragged(id: usize, at: CGPoint) -> bool {
    with(id, |d| {
        if d.redact.panel.is_none() {
            return false;
        }
        let Some((page, a, _)) = d.redact.drag else { return true };
        let Some(r) = d.layout.pages.get(page).copied() else { return true };
        let b = page_point(r, d.layout.zoom, at.x, at.y);
        if (b.0 - a.0).abs() >= 2.0 || (b.1 - a.1).abs() >= 2.0 {
            d.redact.dragged = true;
        }
        d.redact.drag = Some((page, a, b));
        d.view.setNeedsDisplay(true);
        true
    })
    .unwrap_or(false)
}

pub(super) fn mouse_up(id: usize, at: CGPoint) -> bool {
    with(id, |d| {
        if d.redact.panel.is_none() {
            return false;
        }
        let drag = d.redact.drag.take();
        let was_drag = std::mem::take(&mut d.redact.dragged);
        if was_drag {
            if let Some((page, a, b)) = drag {
                let box_rect = ordered(a, b);
                if box_rect.2 - box_rect.0 >= 2.0 && box_rect.3 - box_rect.1 >= 2.0 {
                    let sizes = d.info.as_ref().map(|i| i.page_sizes.clone()).unwrap_or_default();
                    let pages: Vec<usize> = if d.redact.every_page { (0..sizes.len()).collect() } else { vec![page] };
                    for p in pages {
                        if let Some(&(w, h)) = sizes.get(p) {
                            let clipped = (box_rect.0.min(w), box_rect.1.min(h), box_rect.2.min(w), box_rect.3.min(h));
                            if clipped.2 - clipped.0 >= 2.0 && clipped.3 - clipped.1 >= 2.0 {
                                d.redact.marks.push(RedactArea { page: p, rect: clipped });
                            }
                        }
                    }
                }
            }
        } else if let Some((page, p)) = inside_page(d, at)
            && let Some(i) = d.redact.marks.iter().rposition(|m| m.page == page && contains(m.rect, p))
        {
            d.redact.marks.remove(i);
        }
        refresh_panel(d);
        d.view.setNeedsDisplay(true);
        true
    })
    .unwrap_or(false)
}

/// The redaction boxes on `page`, in PageView coordinates.
pub(super) fn boxes(d: &Document, page: usize) -> Vec<CGRect> {
    if d.redact.panel.is_none() {
        return Vec::new();
    }
    let Some(r) = d.layout.pages.get(page) else { return Vec::new() };
    let zoom = d.layout.zoom;
    let dragged = d.redact.drag.filter(|(p, _, _)| *p == page).map(|(_, a, b)| RedactArea { page, rect: ordered(a, b) });
    d.redact
        .marks
        .iter()
        .filter(|m| m.page == page)
        .chain(dragged.iter())
        .map(|m| {
            let (x0, y0, x1, y1) = m.rect;
            rect(r.x + x0 as f64 * zoom, r.y + y0 as f64 * zoom, (x1 - x0) as f64 * zoom, (y1 - y0) as f64 * zoom)
        })
        .collect()
}

pub(super) fn draw_boxes(rects: &[CGRect]) {
    if rects.is_empty() {
        return;
    }
    let fill = NSColor::blackColor().colorWithAlphaComponent(0.45);
    let stroke = NSColor::colorWithSRGBRed_green_blue_alpha(0.85, 0.18, 0.13, 1.0);
    for &r in rects {
        fill.set();
        NSRectFillUsingOperation(r, NSCompositingOperation::SourceOver);
        stroke.set();
        let path = NSBezierPath::bezierPathWithRect(r);
        path.setLineWidth(1.5);
        path.stroke();
    }
}

// ----- Panel actions & worker events -----

pub(super) fn toggle_every_page(id: usize) {
    with(id, |d| {
        if let Some(panel) = &d.redact.panel {
            d.redact.every_page = panel.every_cb.state() == NSControlStateValueOn;
        }
    });
}

pub(super) fn find(id: usize) {
    with(id, |d| {
        let Some(panel) = &d.redact.panel else { return };
        if d.redact.busy || d.redact.finding.is_some() {
            return;
        }
        let query = panel.find_field.stringValue().to_string().trim().to_owned();
        if query.is_empty() {
            return;
        }
        d.redact.finding = Some(query.clone());
        panel.note_lbl.setStringValue(&ns("Searching\u{2026}"));
        refresh_panel(d);
        d.worker.send(Request::FindAll { query });
    });
}

pub(super) fn found(d: &mut Document, query: String, hits: Vec<(usize, HitQuad)>) {
    if d.redact.finding.as_deref() != Some(query.as_str()) {
        return;
    }
    d.redact.finding = None;
    if !d.redact.terms.iter().any(|t| t.eq_ignore_ascii_case(&query)) {
        d.redact.terms.push(query.clone());
    }
    let before = d.redact.marks.len();
    for (page, quad) in &hits {
        let area = hit_area(*page, quad);
        if !d.redact.marks.contains(&area) {
            d.redact.marks.push(area);
        }
    }
    let added = d.redact.marks.len() - before;
    let msg = match (hits.len(), added) {
        (0, _) => format!(
            "\u{201c}{query}\u{201d} is not on the pages. It will still be taken out of comments, links, form fields and hidden parts."
        ),
        (_, 0) => format!("Every \u{201c}{query}\u{201d} was marked already."),
        (_, n) => format!("Marked \u{201c}{query}\u{201d} {n} time{}.", if n == 1 { "" } else { "s" }),
    };
    if let Some(panel) = &d.redact.panel {
        panel.note_lbl.setStringValue(&ns(&msg));
    }
    refresh_panel(d);
    d.view.setNeedsDisplay(true);
}

pub(super) fn clear(id: usize) {
    with(id, |d| {
        if d.redact.busy {
            return;
        }
        d.redact.marks.clear();
        d.redact.terms.clear();
        if let Some(panel) = &d.redact.panel {
            panel.note_lbl.setStringValue(&ns(""));
        }
        refresh_panel(d);
        d.view.setNeedsDisplay(true);
    });
}

pub(super) fn apply(id: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let info = with(id, |d| {
        if d.redact.busy || d.info.as_ref().is_some_and(|i| i.dirty) {
            return None;
        }
        if d.redact.marks.is_empty() && d.redact.terms.is_empty() {
            return None;
        }
        Some((d.path.clone(), d.redact.marks.clone(), d.redact.terms.clone()))
    })
    .flatten();
    let Some((doc_path, areas, terms)) = info else { return };

    let panel = NSSavePanel::savePanel(mtm);
    #[allow(deprecated)]
    panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&[ns("pdf")])));
    panel.setNameFieldStringValue(&ns(&redacted_name(&doc_path)));
    if let Some(dir) = doc_path.parent() {
        panel.setDirectoryURL(Some(&NSURL::fileURLWithPath(&ns(&dir.to_string_lossy()))));
    }
    if panel.runModal() != NSModalResponseOK {
        return;
    }
    let Some(target) = panel.URL().and_then(|u| u.path()).map(|p| PathBuf::from(p.to_string())) else { return };
    if same_file(&doc_path, &target) {
        with(id, |d| {
            if let Some(p) = &d.redact.panel {
                p.note_lbl.setStringValue(&ns("Choose a new name for the blacked-out copy, so the original stays as it is."));
                p.note_lbl.setTextColor(Some(&NSColor::systemRedColor()));
            }
        });
        return;
    }

    with(id, |d| {
        d.redact.busy = true;
        if let Some(p) = &d.redact.panel {
            p.note_lbl.setTextColor(Some(&NSColor::secondaryLabelColor()));
            p.note_lbl.setStringValue(&ns("Blacking out and saving\u{2026}"));
        }
        refresh_panel(d);
        d.worker.send(Request::Redact { areas, terms, target });
    });
}

/// Returns `(title, message)` to display in an alert once the document borrow ends.
pub(super) fn done(d: &mut Document, path: PathBuf, report: RedactReport) -> (String, String) {
    d.redact.busy = false;
    if let Some(panel) = d.redact.panel.take() {
        d.window.removeChildWindow(&panel.window);
        panel.window.orderOut(None);
    }
    d.redact.marks.clear();
    d.redact.terms.clear();
    d.redact.drag = None;
    d.window.invalidateCursorRectsForView(&d.view);
    d.view.setNeedsDisplay(true);
    if path != d.path {
        d.window.setTitle(&ns(&file_name(&path)));
        d.window.setRepresentedURL(Some(&NSURL::fileURLWithPath(&ns(&path.to_string_lossy()))));
        d.path = path.clone();
    }
    report_message(&path, &report)
}

pub(super) fn show_report(title: &str, text: &str) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&ns(title));
    alert.setInformativeText(&ns(text));
    NSApplication::sharedApplication(mtm).activate();
    alert.runModal();
}

pub(super) fn error(d: &mut Document, text: &str) -> bool {
    if !d.redact.busy {
        return false;
    }
    d.redact.busy = false;
    if let Some(p) = &d.redact.panel {
        p.note_lbl.setTextColor(Some(&NSColor::systemRedColor()));
        p.note_lbl.setStringValue(&ns(text));
    }
    refresh_panel(d);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacted_name_adds_suffix() {
        assert_eq!(redacted_name(Path::new("/tmp/Statement.pdf")), "Statement (redacted).pdf");
    }

    #[test]
    fn ordered_and_contains_handle_any_drag_direction() {
        let r = ordered((120.0, 80.0), (20.0, 10.0));
        assert_eq!(r, (20.0, 10.0, 120.0, 80.0));
        assert!(contains(r, (50.0, 40.0)));
        assert!(!contains(r, (10.0, 40.0)));
    }

    #[test]
    fn hit_area_expands_quad_by_one_point() {
        let area = hit_area(2, &[(10.0, 20.0), (50.0, 20.0), (10.0, 32.0), (50.0, 32.0)]);
        assert_eq!(area, RedactArea { page: 2, rect: (9.0, 19.0, 51.0, 33.0) });
    }

    #[test]
    fn count_summary_describes_boxes_and_terms() {
        assert_eq!(count_summary(&[], &[]), "Nothing marked yet.");
        let marks = vec![
            RedactArea { page: 0, rect: (0.0, 0.0, 10.0, 10.0) },
            RedactArea { page: 1, rect: (0.0, 0.0, 10.0, 10.0) },
        ];
        let s = count_summary(&marks, &["IBAN".into()]);
        assert!(s.contains("2 boxes marked, on 2 pages."));
        assert!(s.contains("IBAN"));
    }

    #[test]
    fn report_message_warns_loudly_when_marked_text_remains() {
        let (title, msg) = report_message(
            Path::new("/tmp/out.pdf"),
            &RedactReport { areas: 1, pages: 1, annotations_removed: 0, cleaned: vec![], left: vec!["an attached file".into()] },
        );
        assert!(title.contains("still found"));
        assert!(msg.contains("Do not send this copy"));
    }
}
