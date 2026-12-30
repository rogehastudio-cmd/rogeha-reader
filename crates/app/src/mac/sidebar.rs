//! The sidebar, as in Preview: page thumbnails (View > Thumbnails, ⌥⌘2), the document's table of
//! contents (View > Table of Contents, ⌥⌘3) or its comments (View > Comments, ⌥⌘4, `comments.rs`), shown and hidden with View > Show Sidebar (⌃⌘S). It is a
//! sidebar item of the window's split view controller, so it has the Mac's sidebar look and collapses the
//! way sidebars do. A click on a thumbnail or a heading goes to its page; the thumbnail of the page at
//! the top of the window is marked and kept in view.
//!
//! The thumbnails are drawn from the same document thread as the pages: the window asks for the pages
//! on screen first and then for the thumbnails in view (`document::send_wanted`).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSBezierPath, NSButton, NSColor, NSEvent, NSEventModifierFlags, NSFont,
    NSFontAttributeName, NSForegroundColorAttributeName, NSFrameRect, NSGraphicsContext, NSLineBreakMode,
    NSOutlineView, NSRectFill, NSResponder, NSScrollView, NSSplitViewItem, NSStringDrawing,
    NSTableColumn, NSTableColumnResizingOptions, NSTableViewStyle, NSTextField, NSView,
    NSViewController, NSViewFrameDidChangeNotification,
};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGContext, CGImage, CGInterpolationQuality};
use objc2_foundation::{NSDictionary, NSNotificationCenter, NSNumber, NSObject, NSObjectProtocol, NSString, NSUserDefaults};
use rogeha_core::{OutlineItem, RenderKey};

use super::comments::CommentList;
use super::document::{self, Document, WindowDelegate, with};
use super::layout::{self, Layout};
use super::{ns, pages, studio};

/// What the sidebar shows.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Mode {
    Thumbnails,
    Contents,
    Comments,
}

/// Thumbnails this far (in pages) outside the sidebar keep their pictures.
const KEEP_AROUND: usize = 30;
/// The sidebar's width when a window opens.
const WIDTH: f64 = 200.0;
const HEADER_H: f64 = 36.0;
const PAGES_BAR_H: f64 = 128.0;

thread_local! {
    /// The last sidebar a window had, for the next window; read from the user defaults at first.
    static LAST: Cell<Option<(bool, Mode)>> = const { Cell::new(None) };
    /// Each window's table of contents. Kept apart from the documents: the outline view asks for its
    /// rows while a document is busy (it reloads from inside an event).
    static TREES: RefCell<HashMap<usize, Rc<Tree>>> = RefCell::new(HashMap::new());
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "RogehaSidebarPane"]
    pub(super) struct SidebarPane;

    unsafe impl NSObjectProtocol for SidebarPane {}

    impl SidebarPane {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: CGRect) {
            let t = studio::tokens(Some(self));
            let b = self.bounds();
            studio::color(t.surface).setFill();
            NSRectFill(b);
            studio::color(t.border_subtle).setFill();
            NSRectFill(CGRect {
                origin: CGPoint { x: b.size.width - 1.0, y: 0.0 },
                size: CGSize { width: 1.0, height: b.size.height },
            });
        }
    }
);

pub(super) struct Sidebar {
    pub(super) item: Retained<NSSplitViewItem>,
    /// Owns the sidebar's view.
    _controller: Retained<NSViewController>,
    pub(super) pane: Retained<SidebarPane>,
    heading: Retained<NSTextField>,
    pages_bar: Retained<NSView>,
    btn_rot_l: Retained<NSButton>,
    btn_rot_r: Retained<NSButton>,
    btn_delete: Retained<NSButton>,
    btn_add_pdf: Retained<NSButton>,
    btn_move_up: Retained<NSButton>,
    btn_move_down: Retained<NSButton>,
    btn_select_all: Retained<NSButton>,
    pages_hint: Retained<NSTextField>,
    pub(super) mode: Mode,
    pub(super) thumbs_scroll: Retained<NSScrollView>,
    pub(super) thumbs: Retained<ThumbView>,
    pub(super) layout: Layout,
    /// Each thumbnail's picture and the render it came from.
    pub(super) images: HashMap<usize, (RenderKey, CFRetained<CGImage>)>,
    contents_scroll: Retained<NSScrollView>,
    pub(super) contents: Retained<NSOutlineView>,
    pub(super) comments_scroll: Retained<NSScrollView>,
    pub(super) comments: Retained<CommentList>,
}

/// Builds the sidebar for window `id`, `height` points tall, collapsed or open as the last window's was.
pub(super) fn build(mtm: MainThreadMarker, id: usize, delegate: &WindowDelegate, height: f64) -> Sidebar {
    let frame = CGRect { origin: CGPoint::ZERO, size: CGSize { width: WIDTH, height } };
    let pane: Retained<SidebarPane> = unsafe { msg_send![SidebarPane::alloc(mtm), initWithFrame: frame] };
    let target: &AnyObject = delegate;

    let heading = NSTextField::labelWithString(&ns("Pages"), mtm);
    heading.setFont(Some(&studio::semibold(19.0)));
    heading.setFrame(CGRect {
        origin: CGPoint { x: 10.0, y: 8.0 },
        size: CGSize { width: WIDTH - 20.0, height: 24.0 },
    });
    heading.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    pane.addSubview(&heading);

    let pages_bar = NSView::initWithFrame(
        NSView::alloc(mtm),
        CGRect {
            origin: CGPoint { x: 0.0, y: HEADER_H },
            size: CGSize { width: WIDTH - 1.0, height: PAGES_BAR_H },
        },
    );
    pages_bar.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    let pbtn = |title: &str, x: f64, y: f64, w: f64, act| {
        let b = unsafe { NSButton::buttonWithTitle_target_action(&ns(title), Some(target), Some(act), mtm) };
        b.setFont(Some(&studio::sans(12.0)));
        b.setFrame(CGRect { origin: CGPoint { x, y }, size: CGSize { width: w, height: 24.0 } });
        b
    };
    let btn_rot_l = pbtn("\u{21ba}", 10.0, 2.0, 32.0, sel!(rotatePagesLeft:));
    btn_rot_l.setToolTip(Some(&ns("Rotate selected pages left")));
    let btn_rot_r = pbtn("\u{21bb}", 46.0, 2.0, 32.0, sel!(rotatePagesRight:));
    btn_rot_r.setToolTip(Some(&ns("Rotate selected pages right")));
    let btn_delete = pbtn("Delete", 84.0, 2.0, 64.0, sel!(deletePages:));
    let btn_add_pdf = pbtn("Add PDF\u{2026}", 10.0, 30.0, 88.0, sel!(insertPdfs:));
    let btn_move_up = pbtn("Move up", 10.0, 58.0, 74.0, sel!(movePagesUp:));
    let btn_move_down = pbtn("Move down", 88.0, 58.0, 88.0, sel!(movePagesDown:));
    let btn_select_all = pbtn("Select all", 10.0, 86.0, 78.0, sel!(selectAllPages:));

    let pages_hint = NSTextField::wrappingLabelWithString(
        &ns("Click a page to go to it. \u{2318} or Shift selects several. Drag to reorder."),
        mtm,
    );
    pages_hint.setFont(Some(&studio::sans(11.0)));
    pages_hint.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    pages_hint.setFrame(CGRect {
        origin: CGPoint { x: 10.0, y: 112.0 },
        size: CGSize { width: WIDTH - 22.0, height: 30.0 },
    });
    pages_hint.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    for sub in [
        &btn_rot_l as &NSView,
        &btn_rot_r,
        &btn_delete,
        &btn_add_pdf,
        &btn_move_up,
        &btn_move_down,
        &btn_select_all,
        &pages_hint,
    ] {
        pages_bar.addSubview(sub);
    }
    pages_bar.setFrameSize(CGSize { width: WIDTH - 1.0, height: 146.0 });
    pane.addSubview(&pages_bar);

    let thumbs_y = HEADER_H + 146.0;
    let thumbs_frame = CGRect {
        origin: CGPoint { x: 0.0, y: thumbs_y },
        size: CGSize { width: WIDTH - 1.0, height: (height - thumbs_y).max(40.0) },
    };
    let fill = NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable;

    let thumbs_scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), thumbs_frame);
    thumbs_scroll.setHasVerticalScroller(true);
    thumbs_scroll.setAutohidesScrollers(true);
    thumbs_scroll.setDrawsBackground(false);
    thumbs_scroll.setAutoresizingMask(fill);
    let thumbs = ThumbView::new(mtm, id, CGRect { origin: CGPoint::ZERO, size: thumbs_scroll.contentSize() });
    thumbs_scroll.setDocumentView(Some(&thumbs));
    pane.addSubview(&thumbs_scroll);
    let clip = thumbs_scroll.contentView();
    clip.setPostsFrameChangedNotifications(true);
    // SAFETY: the delegate implements thumbsChanged:, and is removed as an observer when its window
    // closes (`document::closed`), before it is let go.
    unsafe {
        NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
            delegate,
            sel!(thumbsChanged:),
            Some(NSViewFrameDidChangeNotification),
            Some(&clip),
        );
    }

    let body_frame = CGRect {
        origin: CGPoint { x: 0.0, y: HEADER_H },
        size: CGSize { width: WIDTH - 1.0, height: (height - HEADER_H).max(40.0) },
    };
    let contents_scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), body_frame);
    contents_scroll.setHasVerticalScroller(true);
    contents_scroll.setAutohidesScrollers(true);
    contents_scroll.setDrawsBackground(false);
    contents_scroll.setAutoresizingMask(fill);
    let contents = NSOutlineView::new(mtm);
    let column = NSTableColumn::initWithIdentifier(NSTableColumn::alloc(mtm), &ns("title"));
    column.setEditable(false);
    column.setResizingMask(NSTableColumnResizingOptions::AutoresizingMask);
    contents.addTableColumn(&column);
    contents.setHeaderView(None);
    contents.setStyle(NSTableViewStyle::Plain);
    contents.setBackgroundColor(&NSColor::clearColor());
    // SAFETY: the column is kept by the outline view; the delegate outlives the view's use of it (it is
    // taken off when the window closes); contentsClicked: is a method of the delegate.
    unsafe {
        contents.setOutlineTableColumn(Some(&column));
        contents.setDataSource(Some(ProtocolObject::from_ref(delegate)));
        contents.setDelegate(Some(ProtocolObject::from_ref(delegate)));
        contents.setTarget(Some(target));
        contents.setAction(Some(sel!(contentsClicked:)));
    }
    contents_scroll.setDocumentView(Some(&contents));
    pane.addSubview(&contents_scroll);

    let comments_scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), body_frame);
    comments_scroll.setHasVerticalScroller(true);
    comments_scroll.setAutohidesScrollers(true);
    comments_scroll.setDrawsBackground(false);
    comments_scroll.setAutoresizingMask(fill);
    let comments = CommentList::new(mtm, id, CGRect { origin: CGPoint::ZERO, size: comments_scroll.contentSize() });
    // As wide as the sidebar; as tall as its comments (`comments::refresh_list`).
    comments.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    comments_scroll.setDocumentView(Some(&comments));
    pane.addSubview(&comments_scroll);

    let controller = NSViewController::new(mtm);
    controller.setView(&pane);
    let item = NSSplitViewItem::splitViewItemWithViewController(&controller);
    item.setCanCollapse(true);
    item.setMinimumThickness(196.0);
    item.setMaximumThickness(380.0);
    let (open, mode) = last();
    item.setCollapsed(!open);
    let sidebar = Sidebar {
        item,
        _controller: controller,
        pane,
        heading,
        pages_bar,
        btn_rot_l,
        btn_rot_r,
        btn_delete,
        btn_add_pdf,
        btn_move_up,
        btn_move_down,
        btn_select_all,
        pages_hint,
        mode,
        thumbs_scroll,
        thumbs,
        layout: Layout::default(),
        images: HashMap::new(),
        contents_scroll,
        contents,
        comments_scroll,
        comments,
    };
    show_mode(&sidebar);
    sidebar
}

fn show_mode(s: &Sidebar) {
    s.pages_bar.setHidden(s.mode != Mode::Thumbnails);
    s.thumbs_scroll.setHidden(s.mode != Mode::Thumbnails);
    s.contents_scroll.setHidden(s.mode != Mode::Contents);
    s.comments_scroll.setHidden(s.mode != Mode::Comments);
}

pub(super) fn update_header(d: &Document) {
    let s = &d.sidebar;
    let t = studio::tokens(Some(&s.pane));
    s.heading.setTextColor(Some(&studio::color(t.ink)));
    s.pages_hint.setTextColor(Some(&studio::color(t.ink_subtle)));
    let title = match s.mode {
        Mode::Contents => "Outline".to_owned(),
        Mode::Thumbnails => "Pages".to_owned(),
        Mode::Comments => match d.comments.list.len() {
            0 => "Comments".to_owned(),
            n => format!("Comments ({n})"),
        },
    };
    s.heading.setStringValue(&ns(&title));

    let is_pdf = d.info.as_ref().is_some_and(|i| i.is_pdf && !i.page_sizes.is_empty());
    let count = d.info.as_ref().map(|i| i.page_sizes.len()).unwrap_or(0);
    let target = pages::target_pages(&d.pages.selected, d.shown, count);
    let can_delete = is_pdf && count > 1 && !target.is_empty() && target.len() < count;
    let can_up = is_pdf && count > 1 && target.first().is_some_and(|&p| p > 0);
    let can_down = is_pdf && count > 1 && target.last().is_some_and(|&p| p + 1 < count);
    s.btn_rot_l.setEnabled(is_pdf);
    s.btn_rot_r.setEnabled(is_pdf);
    s.btn_delete.setEnabled(can_delete);
    s.btn_add_pdf.setEnabled(is_pdf);
    s.btn_move_up.setEnabled(can_up);
    s.btn_move_down.setEnabled(can_down);
    s.btn_select_all.setEnabled(count > 0);
    s.pane.setNeedsDisplay(true);
}

/// Toolbar click: collapses the sidebar if it is already open on `mode`, otherwise opens on `mode`.
pub(super) fn toggle_mode(id: usize, mode: Mode) {
    let collapse = with(id, |d| !d.sidebar.item.isCollapsed() && d.sidebar.mode == mode).unwrap_or(false);
    if collapse {
        with(id, |d| {
            d.sidebar.item.setCollapsed(true);
            remember(d);
            super::toolbar::sync(d);
        });
    } else {
        show(id, mode);
    }
}

/// View > Thumbnails, Table of Contents or Comments: opens the sidebar on it.
pub(super) fn show(id: usize, mode: Mode) {
    with(id, |d| {
        let s = &mut d.sidebar;
        s.mode = if mode == Mode::Contents && !has_contents(id) { Mode::Thumbnails } else { mode };
        show_mode(s);
        s.item.setCollapsed(false);
        remember(d);
        relayout(d);
        update_header(d);
        super::comments::refresh_list(d);
        super::toolbar::sync(d);
    });
    reveal_current(id);
}

/// The user default that keeps the sidebar between launches, as Preview does: "Thumbnails",
/// "TableOfContents", "Comments" or "Hidden". Like any user default it can also be given on the command line
/// (`-Sidebar TableOfContents`).
const SIDEBAR_KEY: &str = "Sidebar";

fn last() -> (bool, Mode) {
    if let Some(last) = LAST.with(|l| l.get()) {
        return last;
    }
    let saved = NSUserDefaults::standardUserDefaults().stringForKey(&ns(SIDEBAR_KEY)).map(|s| s.to_string());
    let last = sidebar_from(saved.as_deref());
    LAST.with(|l| l.set(Some(last)));
    last
}

fn sidebar_from(saved: Option<&str>) -> (bool, Mode) {
    match saved {
        Some("Thumbnails") => (true, Mode::Thumbnails),
        Some("TableOfContents") => (true, Mode::Contents),
        Some("Comments") => (true, Mode::Comments),
        _ => (false, Mode::Thumbnails),
    }
}

fn sidebar_name(open: bool, mode: Mode) -> &'static str {
    match (open, mode) {
        (false, _) => "Hidden",
        (true, Mode::Thumbnails) => "Thumbnails",
        (true, Mode::Contents) => "TableOfContents",
        (true, Mode::Comments) => "Comments",
    }
}

/// Keeps this window's sidebar for the next window, and for the next launch. Scripted runs (with
/// `ROGEHA_DATA_DIR` set) leave the person's saved setting alone.
pub(super) fn remember(d: &Document) {
    let now = (!d.sidebar.item.isCollapsed(), d.sidebar.mode);
    LAST.with(|l| l.set(Some(now)));
    if std::env::var_os("ROGEHA_DATA_DIR").is_none() {
        let value = ns(sidebar_name(now.0, now.1));
        // SAFETY: a string is a property-list value, as user defaults require.
        unsafe { NSUserDefaults::standardUserDefaults().setObject_forKey(Some(&value), &ns(SIDEBAR_KEY)) };
    }
}

pub(super) fn forget(id: usize) {
    TREES.with(|t| t.borrow_mut().remove(&id));
}

/// Lays the thumbnails out again for the sidebar's width or a changed document.
pub(super) fn relayout(d: &mut Document) {
    let Some(info) = d.info.as_ref() else { return };
    let width = d.sidebar.thumbs_scroll.contentView().frame().size.width;
    if width < 40.0 {
        return; // collapsed
    }
    let new = layout::thumbnails(&info.page_sizes, width);
    if new != d.sidebar.layout {
        d.sidebar.layout = new;
        let l = &d.sidebar.layout;
        d.sidebar.thumbs.setFrameSize(CGSize { width: l.width, height: l.height });
    }
    d.sidebar.thumbs.setNeedsDisplay(true);
}

/// The page at the top of the window changed: mark its thumbnail and bring it into view.
pub(super) fn current_changed(d: &Document, id: usize) {
    if d.sidebar.item.isCollapsed() {
        return;
    }
    d.sidebar.thumbs.setNeedsDisplay(true);
    // Later: this comes while the page view draws.
    dispatch2::DispatchQueue::main().exec_async(move || reveal_current(id));
}

fn reveal_current(id: usize) {
    with(id, |d| {
        let s = &d.sidebar;
        if s.item.isCollapsed() || s.mode != Mode::Thumbnails {
            return;
        }
        let Some(r) = d.shown.and_then(|p| s.layout.pages.get(p)) else { return };
        let around = CGRect {
            origin: CGPoint { x: r.x, y: r.y - layout::THUMB_PAD / 2.0 },
            size: CGSize { width: r.w, height: r.h + s.layout.gap + layout::THUMB_PAD / 2.0 },
        };
        s.thumbs.scrollRectToVisible(around);
    });
}

// ----- Thumbnails -----

pub(super) struct ThumbIvars {
    id: usize,
}

define_class!(
    // SAFETY: NSView may be subclassed; nothing here needs Drop.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "RogehaReaderThumbnailView"]
    #[ivars = ThumbIvars]
    pub(super) struct ThumbView;

    impl ThumbView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        /// A click goes to the page also when the window was not in front.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            let id = self.ivars().id;
            if matches!(event.keyCode(), 51 | 117) && pages::can_delete(id) {
                pages::delete(id);
                return;
            }
            // SAFETY: NSResponder implements keyDown:.
            let _: () = unsafe { msg_send![super(self), keyDown: event] };
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: CGRect) {
            draw(self, dirty);
        }

        #[unsafe(method(viewDidChangeBackingProperties))]
        fn did_change_backing(&self) {
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if let Some(window) = self.window() {
                window.makeFirstResponder(Some(self));
            }
            let at = self.convertPoint_fromView(event.locationInWindow(), None);
            let id = self.ivars().id;
            with(id, |d| {
                let l = &d.sidebar.layout;
                let page = l.page_at(at.y);
                let hit = l
                    .pages
                    .get(page)
                    .filter(|r| at.y >= r.y - layout::THUMB_PAD / 2.0 && at.y <= r.bottom() + l.gap)
                    .map(|_| page);
                d.pages.pressed = hit.map(|p| (p, at.y));
                d.pages.dragging = false;
                d.pages.drop_before = None;
            });
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            self.autoscroll(event);
            let at = self.convertPoint_fromView(event.locationInWindow(), None);
            let id = self.ivars().id;
            with(id, |d| {
                if !d.info.as_ref().is_some_and(|i| i.is_pdf) {
                    return;
                }
                let Some((page, start_y)) = d.pages.pressed else { return };
                if !d.pages.dragging {
                    if (at.y - start_y).abs() < 4.0 {
                        return;
                    }
                    d.pages.dragging = true;
                    if !d.pages.selected.contains(&page) {
                        d.pages.selected.clear();
                        d.pages.selected.insert(page);
                        d.pages.anchor = Some(page);
                    }
                }
                d.pages.drop_before = pages::drop_target(&d.sidebar.layout.pages, d.sidebar.layout.gap, at.y);
                d.sidebar.thumbs.setNeedsDisplay(true);
            });
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            let id = self.ivars().id;
            let flags = event.modifierFlags();
            let cmd = flags.contains(NSEventModifierFlags::Command);
            let shift = flags.contains(NSEventModifierFlags::Shift);
            enum Action {
                None,
                Go(usize),
                Reorder(Vec<usize>, usize),
            }
            let action = with(id, |d| {
                let pressed = d.pages.pressed.take();
                let was_dragging = std::mem::take(&mut d.pages.dragging);
                let drop_before = d.pages.drop_before.take();
                d.sidebar.thumbs.setNeedsDisplay(true);
                if was_dragging {
                    if let Some(before) = drop_before {
                        let list: Vec<usize> = d.pages.selected.iter().copied().collect();
                        return Action::Reorder(list, before);
                    }
                    return Action::None;
                }
                if let Some((page, _)) = pressed {
                    pages::click_select(&mut d.pages.selected, &mut d.pages.anchor, d.shown, page, cmd, shift);
                    update_header(d);
                    if !cmd && !shift {
                        return Action::Go(page);
                    }
                }
                Action::None
            })
            .unwrap_or(Action::None);
            match action {
                Action::Go(page) => document::go_to_page(id, page),
                Action::Reorder(list, before) => pages::reorder(id, list, before),
                Action::None => {}
            }
        }
    }
);

impl ThumbView {
    fn new(mtm: MainThreadMarker, id: usize, frame: CGRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ThumbIvars { id });
        // SAFETY: NSView's designated initialiser.
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

fn draw(view: &ThumbView, dirty: CGRect) {
    let scale = view.window().map(|w| w.backingScaleFactor()).unwrap_or(2.0);
    let visible = view.visibleRect();
    let thumbs = with(view.ivars().id, |d| {
        let info = d.info.as_ref()?;
        let generation = info.generation;
        let s = &mut d.sidebar;
        let key = |page: usize| {
            let width_pt = info.page_sizes.get(page).map(|p| p.0 as f64).unwrap_or(1.0).max(1.0);
            let w = s.layout.pages.get(page).map(|r| r.w).unwrap_or(1.0);
            RenderKey { page, scale_milli: (w / width_pt * scale * 1000.0).round().max(1.0) as u32, generation, thumb: true }
        };
        let in_view = s.layout.pages_in(visible.origin.y, visible.origin.y + visible.size.height);
        let wanted: Vec<RenderKey> =
            in_view.clone().map(key).filter(|k| s.images.get(&k.page).map(|(have, _)| have) != Some(k)).collect();
        let keep = in_view.start.saturating_sub(KEEP_AROUND)..in_view.end + KEEP_AROUND;
        s.images.retain(|page, _| keep.contains(page));
        let in_dirty = s.layout.pages_in(dirty.origin.y, dirty.origin.y + dirty.size.height);
        let list = in_dirty
            .map(|p| {
                let selected = if d.pages.selected.is_empty() {
                    d.shown == Some(p)
                } else {
                    d.pages.selected.contains(&p)
                };
                (p, s.layout.pages[p], s.images.get(&p).map(|(_, image)| image.clone()), selected)
            })
            .collect::<Vec<_>>();
        let drop_line = d
            .pages
            .dragging
            .then_some(d.pages.drop_before)
            .flatten()
            .and_then(|before| pages::drop_line_y(&s.layout.pages, s.layout.gap, before))
            .map(|y| (y, s.layout.width));
        d.thumbs_wanted = wanted;
        document::send_wanted(d);
        Some((list, drop_line))
    })
    .flatten();
    let Some((thumbs, drop_line)) = thumbs else { return };
    let Some(ctx) = NSGraphicsContext::currentContext().map(|c| c.CGContext()) else { return };
    let t = studio::tokens(Some(view));
    let font = studio::mono(11.0);
    for (page, r, image, current) in thumbs {
        let rect = CGRect { origin: CGPoint { x: r.x, y: r.y }, size: CGSize { width: r.w, height: r.h } };
        if current {
            let mark = CGRect {
                origin: CGPoint { x: r.x - 4.0, y: r.y - 4.0 },
                size: CGSize { width: r.w + 8.0, height: r.h + 8.0 },
            };
            let path = NSBezierPath::bezierPathWithRect(mark);
            path.setLineWidth(2.0);
            studio::color(t.steel_500).setStroke();
            path.stroke();
        }
        NSColor::whiteColor().set();
        NSRectFill(rect);
        if let Some(image) = image {
            CGContext::save_g_state(Some(&ctx));
            CGContext::set_interpolation_quality(Some(&ctx), CGInterpolationQuality::High);
            CGContext::translate_ctm(Some(&ctx), rect.origin.x, rect.origin.y + rect.size.height);
            CGContext::scale_ctm(Some(&ctx), 1.0, -1.0);
            CGContext::draw_image(Some(&ctx), CGRect { origin: CGPoint::ZERO, size: rect.size }, Some(&image));
            CGContext::restore_g_state(Some(&ctx));
        }
        studio::color(t.border_subtle).set();
        NSFrameRect(rect);
        let colour = studio::color(if current { t.steel_500 } else { t.ink_muted });
        label(&format!("{}", page + 1), &font, &colour, r.x + r.w / 2.0, r.bottom() + 5.0);
    }
    if let Some((y, width)) = drop_line {
        NSColor::controlAccentColor().set();
        let bar = CGRect { origin: CGPoint { x: 10.0, y: y - 1.5 }, size: CGSize { width: (width - 20.0).max(20.0), height: 3.0 } };
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bar, 1.5, 1.5).fill();
    }
}

/// Whether the thumbnails view currently has keyboard focus in window `id`.
pub(super) fn thumbs_focused(id: usize) -> bool {
    with(id, |d| {
        if d.sidebar.item.isCollapsed() || d.sidebar.mode != Mode::Thumbnails {
            return false;
        }
        d.window.firstResponder().is_some_and(|r| {
            std::ptr::eq((&*r as &NSResponder) as *const NSResponder, (&*d.sidebar.thumbs as &NSResponder) as *const NSResponder)
        })
    })
    .unwrap_or(false)
}

/// Draws `text` centred on `x`, its top at `y`.
fn label(text: &str, font: &NSFont, colour: &NSColor, x: f64, y: f64) {
    let font: &AnyObject = font;
    let colour: &AnyObject = colour;
    // SAFETY: the attribute statics are AppKit's own constant keys; their values have the types AppKit
    // expects for them (a font and a colour).
    unsafe {
        let attributes = NSDictionary::<NSString, AnyObject>::from_slices(&[NSFontAttributeName, NSForegroundColorAttributeName], &[font, colour]);
        let text = ns(text);
        let size = text.sizeWithAttributes(Some(&attributes));
        text.drawAtPoint_withAttributes(CGPoint { x: (x - size.width / 2.0).round(), y }, Some(&attributes));
    }
}

// ----- Table of contents -----

/// A table of contents as a tree for the outline view: each heading's children, by index.
pub(super) struct Tree {
    items: Vec<OutlineItem>,
    /// The outline view's object for each heading (it tells headings apart by object).
    objects: Vec<Retained<NSNumber>>,
    roots: Vec<usize>,
    children: Vec<Vec<usize>>,
}

/// Each heading's children, and the headings at the top, from a list of headings with levels (as the
/// document thread sends them: in order, each one level deeper than its parent).
fn tree_shape(items: &[OutlineItem]) -> (Vec<usize>, Vec<Vec<usize>>) {
    let mut roots = Vec::new();
    let mut children = vec![Vec::new(); items.len()];
    // The open headings above the current one, with their levels.
    let mut open: Vec<(usize, usize)> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        while open.last().is_some_and(|&(_, level)| level >= item.level) {
            open.pop();
        }
        match open.last() {
            Some(&(parent, _)) => children[parent].push(i),
            None => roots.push(i),
        }
        open.push((i, item.level));
    }
    (roots, children)
}

/// The document thread sent the table of contents (after opening, and after pages moved).
pub(super) fn set_contents(d: &mut Document, id: usize, items: Vec<OutlineItem>) {
    let (roots, children) = tree_shape(&items);
    let objects = (0..items.len()).map(NSNumber::new_usize).collect();
    let small = items.len() <= 40;
    let empty = items.is_empty();
    TREES.with(|t| t.borrow_mut().insert(id, Rc::new(Tree { items, objects, roots, children })));
    d.sidebar.contents.reloadData();
    if small {
        // SAFETY: no item means every heading at the top, which the outline view knows.
        unsafe { d.sidebar.contents.expandItem_expandChildren(None, true) };
    }
    if empty && d.sidebar.mode == Mode::Contents {
        d.sidebar.mode = Mode::Thumbnails;
        show_mode(&d.sidebar);
        relayout(d);
    }
    update_header(d);
}

pub(super) fn has_contents(id: usize) -> bool {
    tree(id).is_some_and(|t| !t.items.is_empty())
}

fn tree(id: usize) -> Option<Rc<Tree>> {
    TREES.with(|t| t.borrow().get(&id).cloned())
}

fn index(item: Option<&AnyObject>) -> Option<usize> {
    item?.downcast_ref::<NSNumber>().map(|n| n.as_usize())
}

/// The headings under `item` (`None`: the top).
fn under<'a>(t: &'a Tree, item: Option<&AnyObject>) -> &'a [usize] {
    match item {
        None => &t.roots,
        Some(_) => index(item).and_then(|i| t.children.get(i)).map(Vec::as_slice).unwrap_or(&[]),
    }
}

pub(super) fn child_count(id: usize, item: Option<&AnyObject>) -> isize {
    tree(id).map(|t| under(&t, item).len() as isize).unwrap_or(0)
}

pub(super) fn child(id: usize, n: isize, item: Option<&AnyObject>) -> Retained<AnyObject> {
    let found = tree(id).and_then(|t| {
        let i = *under(&t, item).get(usize::try_from(n).ok()?)?;
        t.objects.get(i).cloned()
    });
    // AppKit asks only for children it was told exist; a stale question still needs an object.
    let number = found.unwrap_or_else(|| NSNumber::new_usize(usize::MAX));
    Retained::into_super(Retained::into_super(Retained::into_super(number)))
}

pub(super) fn expandable(id: usize, item: &AnyObject) -> bool {
    child_count(id, Some(item)) > 0
}

pub(super) fn title(id: usize, item: Option<&AnyObject>) -> Option<Retained<NSString>> {
    let t = tree(id)?;
    let title = &t.items.get(index(item)?)?.title;
    Some(ns(title))
}

/// A heading was chosen (clicked, or reached with the arrow keys): go to its page.
pub(super) fn contents_chosen(id: usize) {
    let Some(view) = with(id, |d| d.sidebar.contents.clone()) else { return };
    let row = view.selectedRow();
    if row < 0 {
        return;
    }
    let item = view.itemAtRow(row);
    let page = tree(id).and_then(|t| t.items.get(index(item.as_deref())?)?.page);
    if let Some(page) = page {
        document::go_to_page(id, page);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(level: usize) -> OutlineItem {
        OutlineItem { title: String::new(), page: None, level }
    }

    #[test]
    fn headings_nest_under_the_last_heading_one_level_up() {
        // 0 Part one
        //   1 Chapter 1
        //     2 Section
        //   3 Chapter 2
        // 4 Part two
        //     5 A section with no chapter (two levels down)
        let items = [item(0), item(1), item(2), item(1), item(0), item(2)];
        let (roots, children) = tree_shape(&items);
        assert_eq!(roots, vec![0, 4]);
        assert_eq!(children[0], vec![1, 3]);
        assert_eq!(children[1], vec![2]);
        assert_eq!(children[4], vec![5]);
        assert!(children[2].is_empty() && children[3].is_empty() && children[5].is_empty());
    }

    #[test]
    fn the_saved_sidebar_reads_back_as_it_was_saved() {
        for (open, mode) in [(true, Mode::Thumbnails), (true, Mode::Contents), (true, Mode::Comments), (false, Mode::Thumbnails)] {
            assert_eq!(sidebar_from(Some(sidebar_name(open, mode))), (open, mode));
        }
        assert_eq!(sidebar_from(None), (false, Mode::Thumbnails));
        assert_eq!(sidebar_from(Some("something else")), (false, Mode::Thumbnails));
    }

    #[test]
    fn a_list_that_starts_deep_still_has_its_top() {
        let (roots, children) = tree_shape(&[item(1), item(1), item(2)]);
        assert_eq!(roots, vec![0, 1]);
        assert_eq!(children[1], vec![2]);
        assert_eq!(tree_shape(&[]).0, Vec::<usize>::new());
    }
}
