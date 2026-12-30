//! Changing a document: selecting text with the mouse and copying it, marking the selection (highlight,
//! underline, strike through), Undo and Redo, and saving, as in Preview. The document thread does the
//! work with the same requests as the Windows reader (`SelectText`, `AddMarkup`, `Undo`, `Redo`,
//! `Save`); this file turns mouse and menu commands into them.
//!
//! A window with unsaved changes shows the dot in its close button (`setDocumentEdited`) and asks before
//! it closes; quitting asks for each such window and waits for the saves (`NSTerminateLater`).

use std::path::PathBuf;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::MainThreadOnly;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertThirdButtonReturn, NSApplication, NSModalResponse, NSModalResponseOK,
    NSPasteboard, NSPasteboardTypeString, NSSavePanel, NSWindow,
};
use objc2_core_foundation::{CGPoint, CGRect};
use objc2_foundation::NSArray;
use rogeha_core::{MarkupKind, Request, TextSelection};

use super::comments;
use super::forms;
use super::document::{Document, file_name, with};
use super::layout::Rect;
use super::ns;

/// What is selected on a page, and the drag that is selecting it.
#[derive(Default)]
pub(super) struct Selection {
    /// The page and the selection on it, as the document thread last sent it.
    pub(super) current: Option<(usize, TextSelection)>,
    /// The page and the point (in page points) the drag started at.
    anchor: Option<(usize, (f32, f32))>,
    /// Numbers the requests, so only the answer to the latest one is kept.
    seq: u64,
    /// The mouse moved with its button down since it went down: not a click.
    dragged: bool,
}

/// What waits for a save to finish.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum AfterSave {
    Nothing,
    /// The window closes once saved (it was closing with unsaved changes).
    Close,
    /// The app quits once every such save is done.
    Quit,
}

/// A point in the page view as a page and a point on that page, in page points; `None` between pages.
fn on_page(d: &Document, at: CGPoint, page: Option<usize>) -> Option<(usize, (f32, f32))> {
    let page = page.unwrap_or_else(|| d.layout.page_at(at.y));
    let r = d.layout.pages.get(page)?;
    Some((page, page_point(*r, d.layout.zoom, at.x, at.y)))
}

/// A point of the page view on the page laid out at `r`, in page points (clamped to the page).
fn page_point(r: Rect, zoom: f64, x: f64, y: f64) -> (f32, f32) {
    let px = ((x - r.x) / zoom).clamp(0.0, r.w / zoom);
    let py = ((y - r.y) / zoom).clamp(0.0, r.h / zoom);
    (px as f32, py as f32)
}

/// The point `at` of the page view on a page, in page points; `None` between pages.
fn inside_page(d: &Document, at: CGPoint) -> Option<(usize, (f32, f32))> {
    let page = d.layout.page_at_point(at.x, at.y)?;
    on_page(d, at, Some(page))
}

/// The mouse went down on the page view: a new selection starts there (a click alone clears it). While
/// a note is being placed, or in a form field, nothing is selected.
pub(super) fn mouse_down(id: usize, at: CGPoint) {
    with(id, |d| {
        d.selection.dragged = false;
        let start = inside_page(d, at).filter(|(page, p)| !forms::over_field(d, *page, *p));
        d.selection.anchor = if d.comments.note_tool { None } else { start };
        if d.selection.current.take().is_some() {
            d.view.setNeedsDisplay(true);
        }
    });
}

/// The mouse came up: after a click (no drag) on a page, a form field has it (`forms::clicked`),
/// then a document link (`document::follow_link`), or else the comments (`comments::clicked`).
/// While a note is being placed, the note has it.
pub(super) fn mouse_up(id: usize, at: CGPoint) {
    let click = with(id, |d| if d.selection.dragged { None } else { inside_page(d, at).map(|c| (c, d.comments.note_tool)) }).flatten();
    if let Some(((page, p), placing)) = click
        && (placing || (!forms::clicked(id, page, p) && !super::document::follow_link(id, page, p)))
    {
        comments::clicked(id, page, p);
    }
}

/// The mouse moved with its button down: select the text from where it went down to here, on that page.
pub(super) fn mouse_dragged(id: usize, at: CGPoint) {
    with(id, |d| {
        let Some((page, a)) = d.selection.anchor else { return };
        let Some((_, b)) = on_page(d, at, Some(page)) else { return };
        d.selection.dragged = true;
        d.selection.seq += 1;
        d.worker.send(Request::SelectText { page, a, b, seq: d.selection.seq });
    });
}

/// The document thread's answer to the latest drag.
pub(super) fn selected(d: &mut Document, page: usize, seq: u64, selection: TextSelection) {
    if seq != d.selection.seq {
        return;
    }
    d.selection.current = (!selection.quads.is_empty()).then_some((page, selection));
    d.view.setNeedsDisplay(true);
}

/// The selection's boxes on `page`, in the page view.
pub(super) fn marks(d: &Document, page: usize) -> Vec<CGRect> {
    let Some((p, sel)) = &d.selection.current else { return Vec::new() };
    let Some(r) = d.layout.pages.get(page).filter(|_| *p == page) else { return Vec::new() };
    let zoom = d.layout.zoom;
    sel.quads
        .iter()
        .map(|q| {
            let xs = q.iter().map(|p| p.0 as f64);
            let ys = q.iter().map(|p| p.1 as f64);
            let (x0, x1) = (xs.clone().fold(f64::MAX, f64::min), xs.fold(f64::MIN, f64::max));
            let (y0, y1) = (ys.clone().fold(f64::MAX, f64::min), ys.fold(f64::MIN, f64::max));
            super::find::rect(r.x + x0 * zoom, r.y + y0 * zoom, (x1 - x0) * zoom, (y1 - y0) * zoom)
        })
        .collect()
}

/// The document changed: a selection made before no longer fits.
pub(super) fn forget(d: &mut Document) {
    d.selection.current = None;
    d.selection.anchor = None;
}

/// Edit > Copy: the selected text as plain text.
pub(super) fn copy(id: usize) {
    let Some(text) = with(id, |d| d.selection.current.as_ref().map(|(_, s)| s.text.clone())).flatten() else { return };
    let board = NSPasteboard::generalPasteboard();
    board.clearContents();
    // SAFETY: the string type is AppKit's own constant.
    unsafe { board.setString_forType(&ns(&text), NSPasteboardTypeString) };
}

/// Edit > Select All: all the text of the page at the top of the window.
pub(super) fn select_all(id: usize) {
    with(id, |d| {
        let Some(page) = d.shown else { return };
        let Some((w, h)) = d.info.as_ref().and_then(|i| i.page_sizes.get(page).copied()) else { return };
        d.selection.seq += 1;
        d.worker.send(Request::SelectText { page, a: (0.0, 0.0), b: (w, h), seq: d.selection.seq });
    });
}

pub(super) fn has_selection(id: usize) -> bool {
    with(id, |d| d.selection.current.is_some()).unwrap_or(false)
}

/// Tools > Highlight, Underline, Strike Through: marks the selected text, in this person's colour for
/// comments in this document (as on Windows).
pub(super) fn mark(id: usize, kind: MarkupKind) {
    with(id, |d| {
        let Some((page, sel)) = d.selection.current.take() else { return };
        let color = comments::color(d);
        d.worker.send(Request::AddMarkup { page, kind, quads: sel.quads, author: comments::author(), contents: String::new(), color });
        d.view.setNeedsDisplay(true);
    });
}

/// Whether the document can be marked: only PDFs keep comments.
pub(super) fn can_mark(id: usize) -> bool {
    with(id, |d| d.info.as_ref().is_some_and(|i| i.is_pdf) && d.selection.current.is_some()).unwrap_or(false)
}

pub(super) fn undo(id: usize, redo: bool) {
    with(id, |d| d.worker.send(if redo { Request::Redo } else { Request::Undo }));
}

pub(super) fn can_undo(id: usize, redo: bool) -> bool {
    with(id, |d| d.info.as_ref().is_some_and(|i| if redo { i.can_redo } else { i.can_undo })).unwrap_or(false)
}

pub(super) fn is_dirty(id: usize) -> bool {
    with(id, |d| d.info.as_ref().is_some_and(|i| i.dirty)).unwrap_or(false)
}

pub(super) fn is_pdf(id: usize) -> bool {
    with(id, |d| d.info.as_ref().is_some_and(|i| i.is_pdf)).unwrap_or(false)
}

/// File > Save (⌘S): writes the changes into the file. Warns first if the document is digitally signed.
pub(super) fn save(id: usize, after: AfterSave) {
    if !super::dsign::confirm_signed_save(id) {
        if after == AfterSave::Quit {
            super::save_done(false);
        }
        return;
    }
    with(id, |d| {
        d.after_save = after;
        d.worker.send(Request::Save { target: None });
    });
}

/// File > Save As… (⇧⌘S): writes the document to a new file, which the window then shows.
pub(super) fn save_as(id: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let Some(path) = with(id, |d| d.path.clone()) else { return };
    let panel = NSSavePanel::savePanel(mtm);
    #[allow(deprecated)]
    panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&[ns("pdf")])));
    panel.setNameFieldStringValue(&ns(&file_name(&path)));
    if let Some(folder) = path.parent() {
        panel.setDirectoryURL(Some(&objc2_foundation::NSURL::fileURLWithPath(&ns(&folder.to_string_lossy()))));
    }
    if panel.runModal() != NSModalResponseOK {
        return;
    }
    let Some(target) = panel.URL().and_then(|u| u.path()).map(|p| PathBuf::from(p.to_string())) else { return };
    with(id, |d| {
        d.after_save = AfterSave::Nothing;
        d.worker.send(Request::Save { target: Some(target) });
    });
}

/// The answer to "save changes?" when a window with changes closes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Choice {
    Save,
    DontSave,
    Cancel,
}

/// The "save changes?" question for `name`, with the Mac's usual wording and buttons: Save, Cancel and
/// Don't Save (⌘D).
fn save_question(mtm: MainThreadMarker, name: &str) -> Retained<NSAlert> {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&ns(&format!("Do you want to save the changes made to the document \u{201c}{name}\u{201d}?")));
    alert.setInformativeText(&ns("Your changes will be lost if you don\u{2019}t save them."));
    alert.addButtonWithTitle(&ns("Save"));
    alert.addButtonWithTitle(&ns("Cancel"));
    let dont = alert.addButtonWithTitle(&ns("Don\u{2019}t Save"));
    dont.setKeyEquivalent(&ns("d"));
    dont.setKeyEquivalentModifierMask(objc2_app_kit::NSEventModifierFlags::Command);
    alert
}

/// Which button answered the question. Anything else (the session was stopped or aborted) keeps the
/// changes: only the Don't Save button throws them away.
fn choice(response: NSModalResponse) -> Choice {
    if response == NSAlertFirstButtonReturn {
        Choice::Save
    } else if response == NSAlertThirdButtonReturn {
        Choice::DontSave
    } else {
        Choice::Cancel
    }
}

/// Asks whether to save the changes to `name`, in a dialog of its own (used while quitting).
pub(super) fn ask_save(name: &str) -> Choice {
    let Some(mtm) = MainThreadMarker::new() else { return Choice::Cancel };
    let alert = save_question(mtm, name);
    NSApplication::sharedApplication(mtm).activate();
    choice(alert.runModal())
}

/// Asks whether to save the changes to `name` in a sheet on `window`, as a Mac app does when one of its
/// windows closes; `answer` gets the choice once a button is pressed. The window keeps working
/// meanwhile, and a second close while the sheet is up asks nothing more.
pub(super) fn ask_save_in_sheet(window: &NSWindow, name: &str, answer: impl Fn(Choice) + 'static) {
    if window.attachedSheet().is_some() {
        return;
    }
    let alert = save_question(window.mtm(), name);
    let handler = RcBlock::new(move |response: NSModalResponse| answer(choice(response)));
    alert.beginSheetModalForWindow_completionHandler(window, Some(&handler));
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_app_kit::NSAlertSecondButtonReturn;

    #[test]
    fn only_the_dont_save_button_throws_changes_away() {
        assert_eq!(choice(NSAlertFirstButtonReturn), Choice::Save);
        assert_eq!(choice(NSAlertSecondButtonReturn), Choice::Cancel);
        assert_eq!(choice(NSAlertThirdButtonReturn), Choice::DontSave);
        // A stopped or aborted modal session (NSModalResponseStop, NSModalResponseAbort).
        assert_eq!(choice(-1000), Choice::Cancel);
        assert_eq!(choice(-1001), Choice::Cancel);
    }

    #[test]
    fn a_point_on_a_zoomed_page_is_found_in_page_points_and_kept_on_the_page() {
        let r = Rect { x: 100.0, y: 50.0, w: 1190.0, h: 1684.0 };
        assert_eq!(page_point(r, 2.0, 300.0, 250.0), (100.0, 100.0));
        assert_eq!(page_point(r, 2.0, 0.0, 0.0), (0.0, 0.0));
        assert_eq!(page_point(r, 2.0, 5000.0, 5000.0), (595.0, 842.0));
    }
}
