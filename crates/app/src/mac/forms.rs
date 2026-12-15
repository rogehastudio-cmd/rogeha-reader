//! Filling in forms, as in Preview: the fields that can be filled are tinted blue on the page; a click
//! on a text field types in it in place, a click on a checkbox or radio button switches it, and a click
//! on a dropdown or list shows its choices in a menu under it. Tab goes on to the next text field
//! (⇧Tab back), Return finishes typing (a new line in a text box of several lines), Escape throws the
//! typing away.
//!
//! The document thread keeps the list of fields up to date once it has been asked for (`ListFields`)
//! and stores the values with the Windows reader's requests (`SetField`, `SetChecked`), the standard
//! way, so other readers show them too.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{MainThreadMarker, MainThreadOnly, msg_send, sel};
use objc2_app_kit::{
    NSColor, NSCompositingOperation, NSControlStateValueOn, NSFont, NSLineBreakMode, NSMenu, NSMenuItem, NSRectFillUsingOperation,
    NSSecureTextField, NSTextField,
};
use objc2_core_foundation::{CGPoint, CGRect};
use rogeha_core::{FieldKind, FormField, Request};

use super::document::{self, Document, with};
use super::ns;

/// The fields of one document, and the one being typed in.
#[derive(Default)]
pub(super) struct Forms {
    /// Every field, in the order of its pages, as the document thread last sent them.
    pub(super) list: Vec<FormField>,
    editor: Option<Editor>,
    /// The dropdown or list whose menu was shown last.
    choosing: Option<(usize, i32)>,
    /// The list has been asked for (it stays up to date by itself after that).
    asked: bool,
}

/// The text field laid over a form's text field while it is typed in.
struct Editor {
    page: usize,
    xref: i32,
    multiline: bool,
    original: String,
    field: Retained<NSTextField>,
}

fn fillable(field: &FormField) -> bool {
    !field.read_only && field.kind != FieldKind::Other
}

fn contains(field: &FormField, p: (f32, f32)) -> bool {
    let (x0, y0, x1, y1) = field.rect;
    p.0 >= x0 && p.0 <= x1 && p.1 >= y0 && p.1 <= y1
}

/// The topmost field that can be filled at `p` on `page`.
fn at_point(list: &[FormField], page: usize, p: (f32, f32)) -> Option<&FormField> {
    list.iter().rev().find(|f| f.page == page && fillable(f) && contains(f, p))
}

/// The text field after (or before) `key` in the form, for Tab and ⇧Tab.
fn next_text_field(list: &[FormField], key: (usize, i32), forward: bool) -> Option<(usize, i32)> {
    let texts: Vec<(usize, i32)> =
        list.iter().filter(|f| fillable(f) && matches!(f.kind, FieldKind::Text { .. })).map(|f| (f.page, f.xref)).collect();
    let at = texts.iter().position(|k| *k == key)?;
    if forward { texts.get(at + 1).copied() } else { at.checked_sub(1).and_then(|i| texts.get(i).copied()) }
}

/// The size of the letters typed into a field `height` points high in the view.
fn font_size(height: f64, multiline: bool, zoom: f64) -> f64 {
    if multiline { (11.0 * zoom).clamp(9.0, 28.0) } else { (height * 0.62).clamp(9.0, 28.0) }
}

fn find(d: &Document, key: (usize, i32)) -> Option<&FormField> {
    d.forms.list.iter().find(|f| (f.page, f.xref) == key)
}

/// A field's box in the page view.
fn frame(d: &Document, field: &FormField) -> Option<CGRect> {
    let r = d.layout.pages.get(field.page)?;
    let z = d.layout.zoom;
    let (x0, y0, x1, y1) = field.rect;
    Some(super::find::rect(r.x + x0 as f64 * z, r.y + y0 as f64 * z, ((x1 - x0) as f64 * z).max(1.0), ((y1 - y0) as f64 * z).max(1.0)))
}

/// The document opened (or changed): asks once for its fields, which then keep coming.
pub(super) fn opened(d: &mut Document) {
    if !d.forms.asked && d.info.as_ref().is_some_and(|i| i.is_pdf) {
        d.forms.asked = true;
        d.worker.send(Request::ListFields);
    }
}

/// The document thread sent the fields. A field being typed in that is gone (its page was deleted, or
/// an undo took it away) stops being typed in.
pub(super) fn listed(d: &mut Document, list: Vec<FormField>) {
    d.forms.list = list;
    let gone = d.forms.editor.as_ref().is_some_and(|e| find(d, (e.page, e.xref)).is_none());
    if gone && let Some(editor) = d.forms.editor.take() {
        // Taken first: ending the typing saves nothing now.
        d.window.makeFirstResponder(Some(&d.view));
        editor.field.removeFromSuperview();
    }
    d.view.setNeedsDisplay(true);
}

/// The boxes of the fields on `page` that can be filled, in the page view, to tint them.
pub(super) fn boxes(d: &Document, page: usize) -> Vec<CGRect> {
    d.forms.list.iter().filter(|f| f.page == page && fillable(f)).filter_map(|f| frame(d, f)).collect()
}

/// Tints the fields light blue, as Preview does.
pub(super) fn draw_boxes(boxes: &[CGRect]) {
    if boxes.is_empty() {
        return;
    }
    NSColor::systemBlueColor().colorWithAlphaComponent(0.13).set();
    for rect in boxes {
        NSRectFillUsingOperation(*rect, NSCompositingOperation::SourceOver);
    }
}

/// Whether `p` on `page` is in a field that can be filled (a drag that starts there selects no text).
pub(super) fn over_field(d: &Document, page: usize, p: (f32, f32)) -> bool {
    at_point(&d.forms.list, page, p).is_some()
}

/// A click at `p` on `page`. Returns whether a field took it; a click anywhere else finishes the
/// typing.
pub(super) fn clicked(id: usize, page: usize, p: (f32, f32)) -> bool {
    let hit = with(id, |d| at_point(&d.forms.list, page, p).map(|f| ((f.page, f.xref), f.kind, f.checked))).flatten();
    let Some((key, kind, checked)) = hit else {
        finish(id, true);
        return false;
    };
    match kind {
        FieldKind::Text { .. } => edit(id, key),
        FieldKind::CheckBox => {
            finish(id, true);
            with(id, |d| d.worker.send(Request::SetChecked { page: key.0, xref: key.1, checked: !checked }));
        }
        FieldKind::Radio => {
            finish(id, true);
            if !checked {
                with(id, |d| d.worker.send(Request::SetChecked { page: key.0, xref: key.1, checked: true }));
            }
        }
        FieldKind::Dropdown | FieldKind::List { .. } => choose(id, key),
        FieldKind::Other => {}
    }
    true
}

/// Starts typing in text field `key`: a text field of the Mac's own laid exactly over it, with what it
/// holds now.
fn edit(id: usize, key: (usize, i32)) {
    finish(id, true);
    let Some(mtm) = MainThreadMarker::new() else { return };
    let Some(delegate) = document::delegate(id) else { return };
    let made = with(id, |d| {
        let field = find(d, key)?.clone();
        let FieldKind::Text { multiline, password } = field.kind else { return None };
        let rect = frame(d, &field)?;
        let editor: Retained<NSTextField> = if password {
            Retained::into_super(NSSecureTextField::initWithFrame(NSSecureTextField::alloc(mtm), rect))
        } else {
            NSTextField::initWithFrame(NSTextField::alloc(mtm), rect)
        };
        // Paper and ink, whatever the Mac's appearance: it sits on the page.
        editor.setBezeled(false);
        editor.setBordered(false);
        editor.setDrawsBackground(true);
        editor.setBackgroundColor(Some(&NSColor::whiteColor()));
        editor.setTextColor(Some(&NSColor::blackColor()));
        editor.setFont(Some(&NSFont::systemFontOfSize(font_size(rect.size.height, multiline, d.layout.zoom))));
        if let Some(cell) = editor.cell() {
            if multiline {
                cell.setWraps(true);
            } else {
                cell.setScrollable(true);
            }
        }
        if multiline {
            editor.setUsesSingleLineMode(false);
            editor.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
        }
        editor.setStringValue(&ns(&field.value));
        if !field.label.is_empty() {
            editor.setToolTip(Some(&ns(&field.label)));
        }
        // SAFETY: the delegate outlives the field (both go with the window); a delegate is not retained.
        unsafe { editor.setDelegate(Some(ProtocolObject::from_ref(&*delegate))) };
        d.view.addSubview(&editor);
        d.view.scrollRectToVisible(rect);
        d.forms.editor = Some(Editor { page: key.0, xref: key.1, multiline, original: field.value, field: editor.clone() });
        Some((editor, d.window.clone()))
    })
    .flatten();
    if let Some((editor, window)) = made {
        window.makeFirstResponder(Some(&editor));
    }
}

/// Ends the typing, if a field is being typed in: what was typed goes into the document (unless `keep`
/// is false: Escape), and the field on top goes away.
pub(super) fn finish(id: usize, keep: bool) {
    let taken = with(id, |d| {
        let editor = d.forms.editor.take()?;
        let text = editor.field.stringValue().to_string();
        if keep && text != editor.original {
            d.worker.send(Request::SetField { page: editor.page, xref: editor.xref, value: text });
        }
        Some((editor.field, d.view.clone(), d.window.clone()))
    })
    .flatten();
    if let Some((field, view, window)) = taken {
        // The page has the keys again (this ends the typing; the editor is taken, so nothing more is
        // kept), then the field goes.
        window.makeFirstResponder(Some(&view));
        field.removeFromSuperview();
    }
}

/// Whether a field is being typed in (Undo then undoes the typing, not the document).
pub(super) fn editing(id: usize) -> bool {
    with(id, |d| d.forms.editor.is_some()).unwrap_or(false)
}

/// Whether `control` is the field being typed in.
fn is_editor(id: usize, control: &AnyObject) -> bool {
    with(id, |d| d.forms.editor.as_ref().is_some_and(|e| std::ptr::eq(Retained::as_ptr(&e.field).cast::<AnyObject>(), control))).unwrap_or(false)
}

/// The text field ended its typing by itself (the window gave the keys to something else).
pub(super) fn ended(id: usize, control: &AnyObject) {
    if is_editor(id, control) {
        finish(id, true);
    }
}

/// A key command in the field being typed in: Return, Tab, ⇧Tab and Escape. Returns whether it was
/// used (false for other controls, such as the find field, and other commands).
pub(super) fn command(id: usize, control: &AnyObject, text_view: &AnyObject, command: objc2::runtime::Sel) -> bool {
    if !is_editor(id, control) {
        return false;
    }
    if command == sel!(insertNewline:) {
        let multiline = with(id, |d| d.forms.editor.as_ref().is_some_and(|e| e.multiline)).unwrap_or(false);
        if multiline {
            // SAFETY: the field editor is an NSTextView, which has this method.
            let _: () = unsafe { msg_send![text_view, insertNewlineIgnoringFieldEditor: None::<&AnyObject>] };
        } else {
            finish(id, true);
        }
        true
    } else if command == sel!(insertTab:) || command == sel!(insertBacktab:) {
        let forward = command == sel!(insertTab:);
        let next = with(id, |d| d.forms.editor.as_ref().and_then(|e| next_text_field(&d.forms.list, (e.page, e.xref), forward))).flatten();
        finish(id, true);
        if let Some(key) = next {
            edit(id, key);
        }
        true
    } else if command == sel!(cancelOperation:) {
        finish(id, false);
        true
    } else {
        false
    }
}

/// The page was laid out again (a zoom, a new window width): the field being typed in moves with it.
pub(super) fn relayout(d: &Document) {
    let Some(editor) = &d.forms.editor else { return };
    let Some(rect) = find(d, (editor.page, editor.xref)).and_then(|f| frame(d, f)) else { return };
    editor.field.setFrame(rect);
    editor.field.setFont(Some(&NSFont::systemFontOfSize(font_size(rect.size.height, editor.multiline, d.layout.zoom))));
}

/// A dropdown or list: its choices in a menu under it, the current one ticked.
fn choose(id: usize, key: (usize, i32)) {
    finish(id, true);
    let Some(mtm) = MainThreadMarker::new() else { return };
    let Some(delegate) = document::delegate(id) else { return };
    let made = with(id, |d| {
        let field = find(d, key)?;
        let rect = frame(d, field)?;
        let choices = (field.options.clone(), field.value.clone());
        d.forms.choosing = Some(key);
        Some((choices, rect, d.view.clone()))
    })
    .flatten();
    let Some(((options, value), rect, view)) = made else { return };
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    let target: &AnyObject = &delegate;
    for (i, (stored, shown)) in options.iter().enumerate() {
        let label = if shown.is_empty() { stored } else { shown };
        // SAFETY: a plain menu item; the delegate has `formChoice:` and outlives the menu.
        let item = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &ns(label), Some(sel!(formChoice:)), &ns("")) };
        // SAFETY: as above.
        unsafe { item.setTarget(Some(target)) };
        item.setTag(i as isize);
        if *stored == value {
            item.setState(NSControlStateValueOn);
        }
        menu.addItem(&item);
    }
    if options.is_empty() {
        // SAFETY: a plain menu item, with no action.
        let item = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &ns("This field has no choices"), None, &ns("")) };
        item.setEnabled(false);
        menu.addItem(&item);
    }
    menu.setMinimumWidth(rect.size.width);
    menu.popUpMenuPositioningItem_atLocation_inView(None, CGPoint { x: rect.origin.x, y: rect.origin.y + rect.size.height + 2.0 }, Some(&view));
}

/// A choice in a dropdown's menu (its number in the field's choices).
pub(super) fn chose(id: usize, index: isize) {
    with(id, |d| {
        let Some(key) = d.forms.choosing else { return };
        let Some(field) = find(d, key) else { return };
        let Some((stored, _)) = usize::try_from(index).ok().and_then(|i| field.options.get(i)) else { return };
        if *stored != field.value {
            let value = stored.clone();
            d.worker.send(Request::SetField { page: key.0, xref: key.1, value });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(page: usize, xref: i32, kind: FieldKind, rect: (f32, f32, f32, f32)) -> FormField {
        FormField {
            page,
            xref,
            kind,
            name: format!("f{xref}"),
            label: String::new(),
            value: String::new(),
            checked: false,
            options: Vec::new(),
            rect,
            read_only: false,
            required: false,
        }
    }

    const TEXT: FieldKind = FieldKind::Text { multiline: false, password: false };

    #[test]
    fn a_click_finds_the_topmost_field_that_can_be_filled() {
        let mut locked = field(0, 3, TEXT, (0.0, 0.0, 100.0, 20.0));
        locked.read_only = true;
        let list = vec![field(0, 1, TEXT, (0.0, 0.0, 100.0, 20.0)), field(0, 2, FieldKind::CheckBox, (50.0, 0.0, 70.0, 20.0)), locked];
        assert_eq!(at_point(&list, 0, (60.0, 10.0)).map(|f| f.xref), Some(2));
        assert_eq!(at_point(&list, 0, (10.0, 10.0)).map(|f| f.xref), Some(1));
        assert!(at_point(&list, 0, (10.0, 30.0)).is_none());
        assert!(at_point(&list, 1, (10.0, 10.0)).is_none());
    }

    #[test]
    fn tab_goes_through_the_text_fields_only() {
        let list = vec![
            field(0, 1, TEXT, (0.0, 0.0, 1.0, 1.0)),
            field(0, 2, FieldKind::CheckBox, (0.0, 0.0, 1.0, 1.0)),
            field(0, 3, FieldKind::Text { multiline: true, password: false }, (0.0, 0.0, 1.0, 1.0)),
            field(1, 4, TEXT, (0.0, 0.0, 1.0, 1.0)),
        ];
        assert_eq!(next_text_field(&list, (0, 1), true), Some((0, 3)));
        assert_eq!(next_text_field(&list, (0, 3), true), Some((1, 4)));
        assert_eq!(next_text_field(&list, (1, 4), true), None);
        assert_eq!(next_text_field(&list, (1, 4), false), Some((0, 3)));
        assert_eq!(next_text_field(&list, (0, 1), false), None);
    }

    #[test]
    fn typed_letters_fit_the_field() {
        assert!((font_size(20.0, false, 1.0) - 12.4).abs() < 1e-9);
        assert_eq!(font_size(4.0, false, 1.0), 9.0);
        assert_eq!(font_size(200.0, false, 1.0), 28.0);
        assert_eq!(font_size(200.0, true, 2.0), 22.0);
    }
}
