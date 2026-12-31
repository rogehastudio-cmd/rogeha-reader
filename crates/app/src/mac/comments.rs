//! Comments, as in Preview's notes: the document's highlights, underlines, notes and other annotations,
//! listed in the sidebar (View > Comments, ⌥⌘4), outlined on the page when chosen, and read, written
//! and deleted in a popover beside them. Tools > Add Note (⌃⌘N) places a note where the page is clicked
//! next; Tools > Comment on Selected Text turns the selection into a highlight that carries a comment.
//!
//! The document thread keeps the list up to date once it has been asked for (`ListAnnotations`), and
//! does the changes with the Windows reader's requests (`AddNote`, `AddMarkup`, `EditAnnotation`,
//! `DeleteAnnotation`), so they are ordinary PDF annotations with the Mac user's name as their author
//! and the author's own colour (`rogeha_core::author_color`).
//!
//! The popover keeps what was typed when it closes, however it closes (Done, ⌘Return, a click
//! elsewhere), as Preview's notes do; Delete takes the comment away. A new note that is left empty is
//! not added.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSBezierPath, NSButton, NSColor, NSEvent, NSFont, NSFontAttributeName, NSForegroundColorAttributeName, NSLineBreakMode,
    NSMutableParagraphStyle, NSParagraphStyleAttributeName, NSPopover,
    NSPopoverBehavior, NSResponder, NSScrollView, NSStringDrawing, NSTextField, NSTextView, NSView, NSViewController,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSDictionary, NSObject, NSRectEdge, NSString};
use rogeha_core::{AnnotInfo, AnnotKind, HitQuad, MarkupKind, Request, author_color};

use super::document::{self, Document, with};
use super::ns;

/// The comments of one document, and the one being read or written.
#[derive(Default)]
pub(super) struct Comments {
    /// Every comment in the document, in the order of its pages, as the document thread last sent them.
    pub(super) list: Vec<AnnotInfo>,
    /// The comment outlined on its page and marked in the list.
    pub(super) selected: Option<(usize, i32)>,
    /// Tools > Add Note: the next click on a page places a note there.
    pub(super) note_tool: bool,
    pub(super) editor: Option<Editor>,
    /// The list has been asked for (it stays up to date by itself after that).
    asked: bool,
}

/// The popover with one comment's text.
pub(super) struct Editor {
    page: usize,
    /// `None` for a comment that is not in the document yet.
    xref: Option<i32>,
    /// Where a new note goes, in page points.
    at: (f32, f32),
    /// A new comment on selected text: the text's boxes.
    quads: Option<Vec<HitQuad>>,
    original: String,
    popover: Retained<NSPopover>,
    text: Retained<NSTextView>,
}

/// The name written on comments: the Mac user's full name, as Preview uses.
pub(super) fn author() -> String {
    let name = objc2_foundation::NSFullUserName().to_string();
    if name.trim().is_empty() { std::env::var("USER").unwrap_or_default() } else { name }
}

/// The colour of this person's comments in this document: the one they used before, or one nobody
/// else in it uses (as on Windows).
pub(super) fn color(d: &Document) -> [u8; 3] {
    author_color(&author(), &d.comments.list)
}

/// The document opened (or changed): asks once for its comments, which then keep coming.
pub(super) fn opened(d: &mut Document) {
    if !d.comments.asked && d.info.as_ref().is_some_and(|i| i.is_pdf) {
        d.comments.asked = true;
        d.worker.send(Request::ListAnnotations);
    }
}

/// The document thread sent the comments.
pub(super) fn listed(d: &mut Document, list: Vec<AnnotInfo>) {
    d.comments.list = list;
    if let Some(key) = d.comments.selected
        && !d.comments.list.iter().any(|a| (a.page, a.xref) == key)
    {
        d.comments.selected = None;
    }
    refresh_list(d);
    super::sidebar::update_header(d);
    super::toolbar::sync(d);
    d.view.setNeedsDisplay(true);
}

/// A comment was just added: it is the chosen one.
pub(super) fn added(d: &mut Document, page: usize, xref: i32) {
    d.comments.selected = Some((page, xref));
    refresh_list(d);
    super::sidebar::update_header(d);
    super::toolbar::sync(d);
    d.view.setNeedsDisplay(true);
}

fn find(d: &Document, key: (usize, i32)) -> Option<&AnnotInfo> {
    d.comments.list.iter().find(|a| (a.page, a.xref) == key)
}

/// Whether the point `p` (page points) is on `annot`: in one of its marked text boxes, or in its box.
fn hit(annot: &AnnotInfo, p: (f32, f32)) -> bool {
    let inside = |(x0, y0, x1, y1): (f32, f32, f32, f32), pad: f32| p.0 >= x0 - pad && p.0 <= x1 + pad && p.1 >= y0 - pad && p.1 <= y1 + pad;
    if annot.quads.is_empty() { inside(annot.rect, 2.0) } else { annot.quads.iter().any(|q| inside(bounds(q), 1.0)) }
}

fn bounds(q: &HitQuad) -> (f32, f32, f32, f32) {
    let xs = q.iter().map(|p| p.0);
    let ys = q.iter().map(|p| p.1);
    (xs.clone().fold(f32::MAX, f32::min), ys.clone().fold(f32::MAX, f32::min), xs.fold(f32::MIN, f32::max), ys.fold(f32::MIN, f32::max))
}

/// The topmost comment at `p` on `page`.
fn at_point(list: &[AnnotInfo], page: usize, p: (f32, f32)) -> Option<(usize, i32)> {
    list.iter().rev().find(|a| a.page == page && hit(a, p)).map(|a| (a.page, a.xref))
}

/// A box in page points as a rectangle in the page view.
fn view_rect(d: &Document, page: usize, (x0, y0, x1, y1): (f32, f32, f32, f32)) -> Option<CGRect> {
    let r = d.layout.pages.get(page)?;
    let z = d.layout.zoom;
    Some(super::find::rect(r.x + x0 as f64 * z, r.y + y0 as f64 * z, ((x1 - x0) as f64 * z).max(1.0), ((y1 - y0) as f64 * z).max(1.0)))
}

/// The outline around the chosen comment on `page`, in the page view.
pub(super) fn outline(d: &Document, page: usize) -> Option<CGRect> {
    let annot = find(d, d.comments.selected.filter(|k| k.0 == page)?)?;
    let r = view_rect(d, page, annot.rect)?;
    Some(CGRect { origin: CGPoint { x: r.origin.x - 3.0, y: r.origin.y - 3.0 }, size: CGSize { width: r.size.width + 6.0, height: r.size.height + 6.0 } })
}

/// Draws the outline around the chosen comment.
pub(super) fn draw_outline(rect: CGRect) {
    NSColor::controlAccentColor().set();
    let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, 3.0, 3.0);
    path.setLineWidth(2.0);
    path.stroke();
}

/// A click (the mouse went down and up without selecting) at `p` on `page`: places a note when Add
/// Note is on; otherwise opens the comment there, or lets go of the chosen one.
pub(super) fn clicked(id: usize, page: usize, p: (f32, f32)) {
    let placing = with(id, |d| std::mem::take(&mut d.comments.note_tool)).unwrap_or(false);
    if placing {
        tool_cursor_changed(id);
        let title = format!("New note, page {}", page + 1);
        open_editor(id, NewEditor { page, xref: None, at: p, quads: None, title, text: String::new(), anchor: (p.0, p.1, p.0 + 1.0, p.1 + 1.0) });
        return;
    }
    let target = with(id, |d| at_point(&d.comments.list, page, p)).flatten();
    match target {
        Some(key) => open_comment(id, key),
        None => {
            with(id, |d| {
                if d.comments.selected.take().is_some() {
                    refresh_list(d);
                    d.view.setNeedsDisplay(true);
                }
            });
        }
    }
}

/// Tools > Add Note: the next click on a page places a note (again: cancels it).
pub(super) fn toggle_note_tool(id: usize) {
    with(id, |d| d.comments.note_tool = !d.comments.note_tool);
    tool_cursor_changed(id);
}

/// Escape: stops placing a note. Returns whether it was on.
pub(super) fn cancel_note_tool(id: usize) -> bool {
    let was = with(id, |d| std::mem::take(&mut d.comments.note_tool)).unwrap_or(false);
    if was {
        tool_cursor_changed(id);
    }
    was
}

pub(super) fn note_tool_on(id: usize) -> bool {
    with(id, |d| d.comments.note_tool).unwrap_or(false)
}

fn tool_cursor_changed(id: usize) {
    if let Some((window, view)) = with(id, |d| (d.window.clone(), d.view.clone())) {
        window.invalidateCursorRectsForView(&view);
    }
}

/// Tools > Comment on Selected Text: a popover for a comment that is saved as a highlight of the
/// selected text.
pub(super) fn comment_on_selection(id: usize) {
    let new = with(id, |d| {
        let (page, sel) = d.selection.current.clone()?;
        let anchor = sel.quads.iter().map(bounds).reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))?;
        let title = format!("Comment on the selected text, page {}", page + 1);
        Some(NewEditor { page, xref: None, at: (0.0, 0.0), quads: Some(sel.quads), title, text: String::new(), anchor })
    })
    .flatten();
    if let Some(new) = new {
        open_editor(id, new);
    }
}

/// Chooses comment `key`, brings it into view and opens its popover (from a click on the page or in
/// the list).
pub(super) fn open_comment(id: usize, key: (usize, i32)) {
    let new = with(id, |d| {
        let annot = find(d, key)?.clone();
        d.comments.selected = Some(key);
        refresh_list(d);
        d.view.setNeedsDisplay(true);
        let who = if annot.author.is_empty() { String::new() } else { format!(" by {}", annot.author) };
        let title = format!("{}{who}, page {}", annot.kind.label(), annot.page + 1);
        let text = annot.contents.clone();
        Some(NewEditor { page: annot.page, xref: Some(annot.xref), at: (annot.rect.0, annot.rect.1), quads: None, title, text, anchor: annot.rect })
    })
    .flatten();
    if let Some(new) = new {
        open_editor(id, new);
    }
}

struct NewEditor {
    page: usize,
    xref: Option<i32>,
    at: (f32, f32),
    quads: Option<Vec<HitQuad>>,
    title: String,
    text: String,
    /// The box the popover points at, in page points.
    anchor: (f32, f32, f32, f32),
}

/// Closes the popover open now (keeping its text), then opens one for `new` beside its box. Nothing
/// is borrowed while a popover opens or closes: closing one saves its text through the document.
fn open_editor(id: usize, new: NewEditor) {
    close_editor(id);
    let Some(mtm) = MainThreadMarker::new() else { return };
    let Some(delegate) = document::delegate(id) else { return };
    let Some((view, rect, pdf)) = with(id, |d| Some((d.view.clone(), view_rect(d, new.page, new.anchor)?, d.info.as_ref()?.is_pdf))).flatten() else {
        return;
    };
    // Into view first: a popover needs its box on screen.
    let around = CGRect { origin: CGPoint { x: rect.origin.x - 40.0, y: rect.origin.y - 80.0 }, size: CGSize { width: rect.size.width + 80.0, height: rect.size.height + 160.0 } };
    view.scrollRectToVisible(around);
    let (popover, text) = build_popover(mtm, &delegate, &new.title, &new.text, new.xref.is_some() && pdf, pdf);
    with(id, |d| {
        d.comments.editor = Some(Editor {
            page: new.page,
            xref: new.xref,
            at: new.at,
            quads: new.quads,
            original: new.text,
            popover: popover.clone(),
            text: text.clone(),
        });
    });
    popover.showRelativeToRect_ofView_preferredEdge(rect, &view, NSRectEdge::MaxX);
    if let Some(window) = text.window() {
        window.makeFirstResponder(Some(&text));
    }
}

/// Closes the popover, if one is open, keeping its text. The text is taken now: a popover tells it
/// has closed only after its animation, when another may already be open.
pub(super) fn close_editor(id: usize) {
    let popover = with(id, |d| {
        let editor = d.comments.editor.take()?;
        let popover = editor.popover.clone();
        keep(d, editor);
        Some(popover)
    })
    .flatten();
    if let Some(popover) = popover {
        popover.close();
    }
}

/// A popover closed by itself (a click elsewhere, Escape): its text is kept, unless it was kept
/// already.
pub(super) fn popover_closed(id: usize, popover: &NSPopover) {
    with(id, |d| {
        if let Some(editor) = d.comments.editor.take_if(|e| std::ptr::eq(&*e.popover, popover)) {
            keep(d, editor);
        }
    });
}

/// What was typed in a popover goes into the document: a changed comment, or a new one that is not
/// empty.
fn keep(d: &mut Document, editor: Editor) {
    let text = editor.text.string().to_string();
    if !d.info.as_ref().is_some_and(|i| i.is_pdf) {
        return;
    }
    match editor.xref {
        Some(xref) if text != editor.original => {
            d.worker.send(Request::EditAnnotation { page: editor.page, xref, contents: text });
        }
        Some(_) => {}
        None if text.trim().is_empty() => {}
        None => {
            let (author, color) = (author(), color(d));
            match editor.quads {
                // A comment on selected text: a highlight that carries it.
                Some(quads) => {
                    d.selection.current = None;
                    d.worker.send(Request::AddMarkup { page: editor.page, kind: MarkupKind::Highlight, quads, author, contents: text, color });
                }
                None => d.worker.send(Request::AddNote { page: editor.page, at: editor.at, contents: text, author, color }),
            }
            d.view.setNeedsDisplay(true);
        }
    }
}

/// The popover's Delete button, or Edit > Delete (⌫) with a comment chosen: takes the comment away.
pub(super) fn delete(id: usize) {
    let popover = with(id, |d| {
        let key = d.comments.editor.as_ref().and_then(|e| e.xref.map(|x| (e.page, x))).or(d.comments.selected)?;
        // Taken before the popover closes, so closing it saves nothing.
        let popover = d.comments.editor.take().map(|e| e.popover);
        d.comments.selected = None;
        d.worker.send(Request::DeleteAnnotation { page: key.0, xref: key.1 });
        Some(popover)
    })
    .flatten();
    if let Some(Some(popover)) = popover {
        popover.close();
    }
}

pub(super) fn can_delete(id: usize) -> bool {
    with(id, |d| d.comments.selected.is_some() && d.info.as_ref().is_some_and(|i| i.is_pdf)).unwrap_or(false)
}

/// The popover: a title, the text, and Delete (for a comment in the document) and Done.
fn build_popover(mtm: MainThreadMarker, delegate: &document::WindowDelegate, title: &str, text: &str, deletable: bool, editable: bool) -> (Retained<NSPopover>, Retained<NSTextView>) {
    let (w, h) = (300.0, 178.0);
    let pane = NSView::initWithFrame(NSView::alloc(mtm), CGRect { origin: CGPoint::ZERO, size: CGSize { width: w, height: h } });
    let label = NSTextField::labelWithString(&ns(title), mtm);
    label.setFont(Some(&NSFont::boldSystemFontOfSize(12.0)));
    label.setFrame(CGRect { origin: CGPoint { x: 12.0, y: h - 30.0 }, size: CGSize { width: w - 24.0, height: 18.0 } });
    pane.addSubview(&label);

    let frame = CGRect { origin: CGPoint { x: 12.0, y: 46.0 }, size: CGSize { width: w - 24.0, height: h - 84.0 } };
    let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), frame);
    scroll.setHasVerticalScroller(true);
    scroll.setAutohidesScrollers(true);
    scroll.setBorderType(objc2_app_kit::NSBorderType::BezelBorder);
    let view = NSTextView::initWithFrame(NSTextView::alloc(mtm), CGRect { origin: CGPoint::ZERO, size: scroll.contentSize() });
    view.setRichText(false);
    view.setFont(Some(&NSFont::systemFontOfSize(13.0)));
    view.setString(&ns(text));
    view.setEditable(editable);
    view.setTextContainerInset(CGSize { width: 2.0, height: 4.0 });
    view.setAutoresizingMask(objc2_app_kit::NSAutoresizingMaskOptions::ViewWidthSizable);
    scroll.setDocumentView(Some(&view));
    pane.addSubview(&scroll);

    let target: &AnyObject = delegate;
    // SAFETY: the delegate has both actions, and outlives the popover (it closes with its window).
    let done = unsafe { NSButton::buttonWithTitle_target_action(&ns("Done"), Some(target), Some(sel!(commentDone:)), mtm) };
    // ⌘Return, as in other Mac note popovers; Return itself starts a new line.
    done.setKeyEquivalent(&ns("\r"));
    done.setKeyEquivalentModifierMask(objc2_app_kit::NSEventModifierFlags::Command);
    done.sizeToFit();
    let size = done.frame().size;
    done.setFrame(CGRect { origin: CGPoint { x: w - 12.0 - size.width.max(72.0), y: 10.0 }, size: CGSize { width: size.width.max(72.0), height: size.height } });
    pane.addSubview(&done);
    if deletable {
        // SAFETY: as above.
        let delete = unsafe { NSButton::buttonWithTitle_target_action(&ns("Delete"), Some(target), Some(sel!(commentDelete:)), mtm) };
        delete.sizeToFit();
        let size = delete.frame().size;
        delete.setFrame(CGRect { origin: CGPoint { x: 12.0, y: 10.0 }, size: CGSize { width: size.width.max(72.0), height: size.height } });
        pane.addSubview(&delete);
    }

    let controller = NSViewController::new(mtm);
    controller.setView(&pane);
    let popover = NSPopover::new(mtm);
    popover.setContentViewController(Some(&controller));
    popover.setContentSize(CGSize { width: w, height: h });
    // Closes with a click in its window, not when another app comes to the front (so text can be
    // copied from it).
    popover.setBehavior(NSPopoverBehavior::Semitransient);
    popover.setDelegate(Some(ProtocolObject::from_ref(delegate)));
    (popover, view)
}

// ----- The list in the sidebar -----

/// Each comment's row in the sidebar list.
pub(super) const ROW: f64 = 58.0;
const PAD: f64 = 8.0;

/// The list's height for `rows` comments (at least `min`, the sidebar's height).
fn list_height(rows: usize, min: f64) -> f64 {
    (rows as f64 * ROW + 2.0 * PAD).max(min)
}

/// The row at `y` in the list, if there is one there.
fn row_at(y: f64, rows: usize) -> Option<usize> {
    let row = ((y - PAD) / ROW).floor();
    (row >= 0.0 && (row as usize) < rows).then_some(row as usize)
}

/// The text of a comment as one short line or two, for its row.
fn snippet(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        flat
    } else {
        let cut: String = flat.chars().take(max).collect();
        format!("{}\u{2026}", cut.trim_end())
    }
}

/// The row's first line: page, kind and author.
fn head(annot: &AnnotInfo) -> String {
    let mut head = format!("Page {} \u{b7} {}", annot.page + 1, annot.kind.label());
    if !annot.author.is_empty() {
        head.push_str(&format!(" \u{b7} {}", annot.author));
    }
    head
}

/// The list changed (or the chosen comment): fits its view to the rows and draws it again.
pub(super) fn refresh_list(d: &Document) {
    let list = &d.sidebar.comments;
    let min = d.sidebar.comments_scroll.contentSize().height;
    let width = d.sidebar.comments_scroll.contentSize().width;
    list.setFrameSize(CGSize { width, height: list_height(d.comments.list.len(), min) });
    list.setNeedsDisplay(true);
}

pub(super) struct ListIvars {
    id: usize,
}

define_class!(
    // SAFETY: NSView may be subclassed; nothing here needs Drop.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "RogehaReaderCommentList"]
    #[ivars = ListIvars]
    pub(super) struct CommentList;

    impl CommentList {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: CGRect) {
            draw_list(self);
        }

        /// A click on a comment goes to it and opens it.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let at = self.convertPoint_fromView(event.locationInWindow(), None);
            let id = self.ivars().id;
            let key = with(id, |d| row_at(at.y, d.comments.list.len()).map(|r| (d.comments.list[r].page, d.comments.list[r].xref))).flatten();
            if let Some(key) = key {
                open_comment(id, key);
            }
        }
    }
);

impl CommentList {
    pub(super) fn new(mtm: MainThreadMarker, id: usize, frame: CGRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ListIvars { id });
        // SAFETY: NSView's designated initialiser.
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

fn draw_list(view: &CommentList) {
    let rows = with(view.ivars().id, |d| {
        let pdf = d.info.as_ref().is_none_or(|i| i.is_pdf);
        let rows: Vec<_> = d.comments.list.iter().map(|a| (head(a), snippet(&a.contents, 140), a.color, d.comments.selected == Some((a.page, a.xref)), a.kind)).collect();
        (rows, pdf, d.window.isKeyWindow())
    });
    let Some((rows, pdf, key_window)) = rows else { return };
    let width = view.bounds().size.width;
    if rows.is_empty() {
        let text = if pdf {
            "No comments yet.\n\nSelect text and use Tools > Highlight Text or Comment on Selected Text, or Tools > Add Note."
        } else {
            "Comments can be added to PDF files."
        };
        let rect = CGRect { origin: CGPoint { x: 12.0, y: 16.0 }, size: CGSize { width: width - 24.0, height: 120.0 } };
        draw_text(text, &NSFont::systemFontOfSize(12.0), &NSColor::secondaryLabelColor(), rect);
        return;
    }
    let small = super::studio::semibold(11.0);
    let body = super::studio::sans(12.0);
    let t = super::studio::tokens(Some(view));
    for (i, (head, text, colour, selected, kind)) in rows.into_iter().enumerate() {
        let y = PAD + i as f64 * ROW;
        let row = CGRect { origin: CGPoint { x: 6.0, y: y + 2.0 }, size: CGSize { width: width - 12.0, height: ROW - 4.0 } };
        if selected {
            super::studio::color(if key_window { t.steel_100 } else { t.surface_sunken }).setFill();
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(row, 5.0, 5.0).fill();
            super::studio::color(t.border).setStroke();
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(row, 5.0, 5.0).stroke();
        }
        // The author's colour.
        let [r, g, b] = colour.unwrap_or([150, 150, 150]);
        NSColor::colorWithSRGBRed_green_blue_alpha(r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0, 1.0).set();
        let chip = CGRect { origin: CGPoint { x: 14.0, y: y + 9.0 }, size: CGSize { width: 9.0, height: 9.0 } };
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(chip, 2.0, 2.0).fill();
        let first = super::studio::color(t.ink_muted);
        let second = super::studio::color(t.ink);
        draw_line(&head, &small, &first, CGRect { origin: CGPoint { x: 29.0, y: y + 5.0 }, size: CGSize { width: width - 41.0, height: 16.0 } });
        let (text, colour) = if text.is_empty() {
            (if kind == AnnotKind::Note { "(empty note)" } else { "(no text)" }.to_string(), super::studio::color(t.ink_subtle))
        } else {
            (text, second)
        };
        draw_text(&text, &body, &colour, CGRect { origin: CGPoint { x: 14.0, y: y + 22.0 }, size: CGSize { width: width - 26.0, height: 31.0 } });
    }
}

/// Draws `text` wrapped into `rect` (cut off below it).
fn draw_text(text: &str, font: &NSFont, colour: &NSColor, rect: CGRect) {
    let font: &AnyObject = font;
    let colour: &AnyObject = colour;
    // SAFETY: the attribute statics are AppKit's own constant keys; their values have the types AppKit
    // expects for them (a font and a colour).
    unsafe {
        let attributes = NSDictionary::<NSString, AnyObject>::from_slices(&[NSFontAttributeName, NSForegroundColorAttributeName], &[font, colour]);
        ns(text).drawInRect_withAttributes(rect, Some(&attributes));
    }
}

/// Draws `text` on one line in `rect`, ending in "…" when it does not fit.
fn draw_line(text: &str, font: &NSFont, colour: &NSColor, rect: CGRect) {
    let style = NSMutableParagraphStyle::new();
    style.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    let font: &AnyObject = font;
    let colour: &AnyObject = colour;
    let style: &AnyObject = &style;
    // SAFETY: as in `draw_text`; a paragraph style is the value AppKit expects for its key.
    unsafe {
        let attributes = NSDictionary::<NSString, AnyObject>::from_slices(
            &[NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName],
            &[font, colour, style],
        );
        ns(text).drawInRect_withAttributes(rect, Some(&attributes));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn annot(page: usize, xref: i32, rect: (f32, f32, f32, f32), quads: Vec<HitQuad>) -> AnnotInfo {
        AnnotInfo { page, xref, kind: AnnotKind::Note, rect, quads, author: String::new(), contents: String::new(), color: None }
    }

    #[test]
    fn a_click_finds_the_topmost_comment_on_its_page() {
        let line = [(10.0, 10.0), (50.0, 10.0), (50.0, 20.0), (10.0, 20.0)];
        let list = [
            annot(0, 5, (0.0, 0.0, 100.0, 100.0), vec![]),
            annot(0, 7, (10.0, 10.0, 50.0, 40.0), vec![line]),
            annot(1, 9, (0.0, 0.0, 100.0, 100.0), vec![]),
        ];
        // On the marked text: the later (topmost) comment.
        assert_eq!(at_point(&list, 0, (20.0, 15.0)), Some((0, 7)));
        // Inside the highlight's box but off its text: the note under it.
        assert_eq!(at_point(&list, 0, (20.0, 35.0)), Some((0, 5)));
        assert_eq!(at_point(&list, 1, (20.0, 15.0)), Some((1, 9)));
        assert_eq!(at_point(&list, 2, (20.0, 15.0)), None);
        assert_eq!(at_point(&list, 0, (300.0, 300.0)), None);
    }

    #[test]
    fn the_list_has_a_row_per_comment() {
        assert_eq!(row_at(PAD + 1.0, 3), Some(0));
        assert_eq!(row_at(PAD + ROW * 2.5, 3), Some(2));
        assert_eq!(row_at(PAD + ROW * 3.0 + 1.0, 3), None);
        assert_eq!(row_at(1.0, 3), None);
        assert_eq!(list_height(0, 400.0), 400.0);
        assert_eq!(list_height(10, 400.0), 10.0 * ROW + 2.0 * PAD);
    }

    #[test]
    fn a_long_comment_is_cut_to_one_short_paragraph() {
        assert_eq!(snippet("two\nlines", 140), "two lines");
        assert_eq!(snippet("abcdef ghij", 6), "abcdef\u{2026}");
    }
}
