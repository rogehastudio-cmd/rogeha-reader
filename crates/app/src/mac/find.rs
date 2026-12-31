//! Find in the document (⌘F): a bar above the pages, as in Safari and Xcode, with a search field, the
//! previous and next buttons and "3 of 12". The document thread finds every place the text occurs (the
//! same search as the Windows find bar); the page view marks them all and the current one in the find
//! colour, and Return, ⌘G and ⇧⌘G step through them.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{
    NSApplication, NSAutoresizingMaskOptions, NSBox, NSBoxType, NSButton, NSEventModifierFlags, NSImage, NSSearchField,
    NSSegmentSwitchTracking, NSSegmentedControl, NSTextField, NSView,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::NSArray;
use rogeha_core::{HitQuad, Request};

use super::document::{Document, WindowDelegate, with};
use super::layout::Rect;
use super::ns;

/// The bar's height, in points.
pub(super) const HEIGHT: f64 = 32.0;

/// What was searched for and where it was found.
#[derive(Default)]
pub(super) struct Search {
    /// The text the hits belong to.
    searched: String,
    /// The text being searched for now, while the document thread works.
    pending: Option<String>,
    hits: Vec<(usize, HitQuad)>,
    /// The current hit.
    active: usize,
}

pub(super) struct FindBar {
    pub(super) bar: Retained<NSView>,
    field: Retained<NSSearchField>,
    count: Retained<NSTextField>,
}

/// Builds the bar, `width` points wide, hidden; its controls report to `delegate`.
pub(super) fn build(mtm: MainThreadMarker, delegate: &WindowDelegate, width: f64) -> FindBar {
    let bar = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, width, HEIGHT));
    bar.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewMinYMargin);
    bar.setHidden(true);
    let target: &AnyObject = delegate;

    let field = NSSearchField::initWithFrame(NSSearchField::alloc(mtm), rect(10.0, 5.0, 240.0, 22.0));
    field.setPlaceholderString(Some(&ns("Find in document")));
    // Return searches (or goes to the next hit); typing alone does not.
    field.setSendsWholeSearchString(true);
    // SAFETY: the delegate outlives the field's use of it: it is taken off when the window closes.
    unsafe {
        field.setTarget(Some(target));
        field.setAction(Some(sel!(findFieldAction:)));
        field.setDelegate(Some(ProtocolObject::from_ref(delegate)));
    }
    bar.addSubview(&field);

    let images: Vec<Retained<NSImage>> = [("chevron.left", "Previous"), ("chevron.right", "Next")]
        .iter()
        .filter_map(|(symbol, label)| NSImage::imageWithSystemSymbolName_accessibilityDescription(&ns(symbol), Some(&ns(label))))
        .collect();
    // SAFETY: findStep: is a method of the delegate, which outlives the control (see above).
    let steps = unsafe {
        NSSegmentedControl::segmentedControlWithImages_trackingMode_target_action(
            &NSArray::from_retained_slice(&images),
            NSSegmentSwitchTracking::Momentary,
            Some(target),
            Some(sel!(findStep:)),
            mtm,
        )
    };
    steps.setToolTip_forSegment(Some(&ns("Previous match (⇧⌘G)")), 0);
    steps.setToolTip_forSegment(Some(&ns("Next match (⌘G)")), 1);
    steps.setFrameOrigin(CGPoint { x: 258.0, y: 5.0 });
    bar.addSubview(&steps);

    let count = NSTextField::labelWithString(&ns(""), mtm);
    count.setFrame(rect(258.0 + steps.frame().size.width + 10.0, 8.0, 160.0, 16.0));
    bar.addSubview(&count);

    // SAFETY: hideFindBar: is a method of the delegate, which outlives the button (see above).
    let done = unsafe { NSButton::buttonWithTitle_target_action(&ns("Done"), Some(target), Some(sel!(hideFindBar:)), mtm) };
    let size = done.frame().size;
    done.setFrame(rect(width - size.width - 10.0, (HEIGHT - size.height) / 2.0, size.width, size.height));
    done.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
    bar.addSubview(&done);

    // A line between the bar and the pages.
    let line = NSBox::initWithFrame(NSBox::alloc(mtm), rect(0.0, 0.0, width, 1.0));
    line.setBoxType(NSBoxType::Separator);
    line.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    bar.addSubview(&line);

    FindBar { bar, field, count }
}

/// Takes the window's delegate off the field before the delegate goes (the window closed).
pub(super) fn detach(f: &FindBar) {
    // SAFETY: only clears the field's references to the delegate.
    unsafe {
        f.field.setDelegate(None);
        f.field.setTarget(None);
    }
}

pub(super) fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
    CGRect { origin: CGPoint { x, y }, size: CGSize { width: w, height: h } }
}

pub(super) fn toggle(id: usize) {
    let hidden = with(id, |d| d.find.bar.isHidden()).unwrap_or(true);
    if hidden {
        show(id);
    } else {
        hide(id);
    }
}

/// Shows the bar (⌘F) with its text selected, ready to type over.
pub(super) fn show(id: usize) {
    let Some((window, field)) = with(id, |d| {
        if d.find.bar.isHidden() {
            d.find.bar.setHidden(false);
            place(d);
        }
        super::toolbar::sync(d);
        (d.window.clone(), d.find.field.clone())
    }) else {
        return;
    };
    window.makeFirstResponder(Some(&field));
    // SAFETY: selectText: takes any sender, here none.
    unsafe { field.selectText(None) };
}

/// Hides the bar (Done, Escape) and takes the marks off the pages.
pub(super) fn hide(id: usize) {
    let Some((window, view)) = with(id, |d| {
        d.find.bar.setHidden(true);
        place(d);
        d.search = Search::default();
        d.find.count.setStringValue(&ns(""));
        d.view.setNeedsDisplay(true);
        super::toolbar::sync(d);
        (d.window.clone(), d.view.clone())
    }) else {
        return;
    };
    window.makeFirstResponder(Some(&*view));
}

/// Puts the bar at the top of the page area, when shown, and the pages below it.
fn place(d: &Document) {
    let area = d.main.bounds();
    let shown = !d.find.bar.isHidden();
    let bar = if shown { HEIGHT } else { 0.0 };
    d.find.bar.setFrame(rect(0.0, area.size.height - HEIGHT, area.size.width, HEIGHT));
    d.scroll.setFrame(rect(0.0, 0.0, area.size.width, area.size.height - bar));
}

/// Return in the field, or the field's own clear button: search for its text, or go to the next (with
/// Shift, the previous) place when the text was searched already.
pub(super) fn field_action(id: usize) {
    let shift = MainThreadMarker::new()
        .and_then(|mtm| NSApplication::sharedApplication(mtm).currentEvent())
        .is_some_and(|e| e.modifierFlags().contains(NSEventModifierFlags::Shift));
    with(id, |d| {
        let text = d.find.field.stringValue().to_string();
        search(d, &text, !shift);
    });
}

/// ⌘G and ⇧⌘G, and the bar's arrows: the next or previous place, showing the bar first if needed.
pub(super) fn step(id: usize, forward: bool) {
    let hidden = with(id, |d| d.find.bar.isHidden()).unwrap_or(false);
    if hidden {
        show(id);
    }
    with(id, |d| {
        let text = d.find.field.stringValue().to_string();
        search(d, &text, forward);
    });
}

fn search(d: &mut Document, text: &str, forward: bool) {
    let query = text.trim();
    if query.is_empty() {
        d.search = Search::default();
        d.find.count.setStringValue(&ns(""));
        d.view.setNeedsDisplay(true);
        return;
    }
    if d.search.pending.as_deref() == Some(query) {
        return;
    }
    if query == d.search.searched {
        d.search.active = next_index(d.search.active, d.search.hits.len(), forward);
        after_move(d);
        return;
    }
    d.search.pending = Some(query.to_owned());
    d.find.count.setStringValue(&ns("Searching…"));
    d.worker.send(Request::Search { query: query.to_owned() });
}

/// The document thread's answer: mark every place, and go to the first one from the current page on.
pub(super) fn results(d: &mut Document, query: String, hits: Vec<(usize, HitQuad)>) {
    if d.search.pending.as_deref() != Some(query.as_str()) {
        return; // an answer to an older search
    }
    let page = d.shown.unwrap_or(0);
    d.search = Search { active: first_from(&hits, page), searched: query, pending: None, hits };
    after_move(d);
}

/// The document changed (pages turned, moved or taken out): the places found no longer fit.
pub(super) fn forget(d: &mut Document) {
    if !d.search.hits.is_empty() || d.search.pending.is_some() {
        d.search = Search::default();
        d.find.count.setStringValue(&ns(""));
    }
}

fn after_move(d: &mut Document) {
    d.find.count.setStringValue(&ns(&count_text(d.search.active, d.search.hits.len())));
    d.view.setNeedsDisplay(true);
    let Some(&(page, quad)) = d.search.hits.get(d.search.active) else { return };
    let Some(r) = d.layout.pages.get(page).copied() else { return };
    let hit = hit_rect(&quad, r, d.layout.zoom);
    // Scroll only when the place is not in view; then put it a third of the way down, as on Windows.
    let visible = d.view.visibleRect();
    let inside = |a: f64, len: f64, from: f64, size: f64| a >= from && a + len <= from + size;
    let x_in = inside(hit.x, hit.w, visible.origin.x, visible.size.width);
    let y_in = inside(hit.y, hit.h, visible.origin.y, visible.size.height);
    if x_in && y_in {
        return;
    }
    let x = if x_in { visible.origin.x } else { (hit.x + hit.w / 2.0 - visible.size.width / 2.0).max(0.0) };
    let y = if y_in { visible.origin.y } else { (hit.y - visible.size.height * 0.35).max(0.0) };
    d.view.scrollPoint(CGPoint { x, y });
}

/// The places found on `page` as rectangles in the page view, the current one marked.
pub(super) fn marks(d: &Document, page: usize) -> Vec<(CGRect, bool)> {
    let Some(r) = d.layout.pages.get(page).copied() else { return Vec::new() };
    d.search
        .hits
        .iter()
        .enumerate()
        .filter(|(_, (p, _))| *p == page)
        .map(|(i, (_, quad))| {
            let h = hit_rect(quad, r, d.layout.zoom);
            (rect(h.x, h.y, h.w, h.h), i == d.search.active)
        })
        .collect()
}

/// Where a place found on a page (in page points) is in the page view, with a little room around the
/// letters.
fn hit_rect(quad: &HitQuad, page: Rect, zoom: f64) -> Rect {
    let xs = quad.iter().map(|p| p.0 as f64);
    let ys = quad.iter().map(|p| p.1 as f64);
    let (x0, x1) = (xs.clone().fold(f64::MAX, f64::min), xs.fold(f64::MIN, f64::max));
    let (y0, y1) = (ys.clone().fold(f64::MAX, f64::min), ys.fold(f64::MIN, f64::max));
    let pad = 1.0;
    Rect { x: page.x + x0 * zoom - pad, y: page.y + y0 * zoom - pad, w: (x1 - x0) * zoom + 2.0 * pad, h: (y1 - y0) * zoom + 2.0 * pad }
}

/// The first place on or after `page`, or the first of all when there is none after it.
fn first_from(hits: &[(usize, HitQuad)], page: usize) -> usize {
    hits.iter().position(|(p, _)| *p >= page).unwrap_or(0)
}

fn next_index(active: usize, count: usize, forward: bool) -> usize {
    match count {
        0 => 0,
        _ if forward => (active + 1) % count,
        _ => (active + count - 1) % count,
    }
}

fn count_text(active: usize, count: usize) -> String {
    match count {
        0 => "Not found".to_owned(),
        1 => "1 match".to_owned(),
        _ => format!("{} of {count}", active + 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const Q: HitQuad = [(10.0, 20.0), (50.0, 20.0), (10.0, 32.0), (50.0, 32.0)];

    #[test]
    fn a_place_found_is_marked_where_it_is_on_the_zoomed_page() {
        let page = Rect { x: 100.0, y: 1000.0, w: 1190.0, h: 1684.0 };
        assert_eq!(hit_rect(&Q, page, 2.0), Rect { x: 119.0, y: 1039.0, w: 82.0, h: 26.0 });
    }

    #[test]
    fn the_first_place_is_the_one_on_or_after_the_current_page() {
        let hits = [(1, Q), (4, Q), (4, Q), (9, Q)];
        assert_eq!(first_from(&hits, 0), 0);
        assert_eq!(first_from(&hits, 4), 1);
        assert_eq!(first_from(&hits, 5), 3);
        // Nothing after the current page: start again at the top.
        assert_eq!(first_from(&hits, 10), 0);
        assert_eq!(first_from(&[], 3), 0);
    }

    #[test]
    fn next_and_previous_go_round_the_ends() {
        assert_eq!(next_index(0, 3, true), 1);
        assert_eq!(next_index(2, 3, true), 0);
        assert_eq!(next_index(0, 3, false), 2);
        assert_eq!(next_index(0, 0, true), 0);
    }

    #[test]
    fn the_count_reads_naturally() {
        assert_eq!(count_text(0, 0), "Not found");
        assert_eq!(count_text(0, 1), "1 match");
        assert_eq!(count_text(2, 12), "3 of 12");
    }
}
