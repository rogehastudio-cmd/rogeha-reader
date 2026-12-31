//! A document window: every page in one scrolling column, as in Preview, fitted to the window's width or
//! zoomed. The document thread (`rogeha_core::Worker`) opens and draws the pages, as on Windows; its events
//! reach the main thread through the main dispatch queue. Only the pages on screen are asked for, at the
//! screen's own scale; a page whose new picture is not ready yet shows its last one, stretched.
//!
//! The window's content is a split view controller: the sidebar (`sidebar.rs`) on the left, and on the
//! right the pages with the find bar above them (`find.rs`).
//!
//! AppKit may draw a window while a dialog of it is open (the password question runs its own event loop),
//! so a document is never borrowed across a dialog, and drawing uses `try_borrow_mut`, as in Rogeha
//! Capture's editor.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAutoresizingMaskOptions, NSBackingStoreType, NSColor, NSCompositingOperation,
    NSControl, NSControlStateValueOff, NSControlStateValueOn, NSControlTextEditingDelegate, NSCursor, NSEvent, NSEventModifierFlags,
    NSGraphicsContext, NSMenuItem, NSOutlineView, NSOutlineViewDataSource, NSOutlineViewDelegate, NSPopover, NSPopoverDelegate, NSRectFill,
    NSRectFillUsingOperation, NSResponder, NSScreen, NSScrollView, NSSearchFieldDelegate, NSSecureTextField,
    NSButton, NSSegmentedControl, NSSplitViewController, NSSplitViewItem, NSTableColumn, NSTextDelegate, NSTextFieldDelegate,
    NSTextView, NSTextViewDelegate, NSView,
    NSViewController, NSViewFrameDidChangeNotification, NSWindow, NSWindowDelegate, NSWindowStyleMask,
};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGBitmapContextGetData, CGColorSpace, CGContext, CGImage,
    CGImageAlphaInfo, CGInterpolationQuality, kCGColorSpaceSRGB,
};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSObject, NSObjectProtocol, NSString, NSURL, NSUserDefaults};
use rogeha_core::{DocInfo, Event, LinkTarget, MarkupKind, PageImage, PageLink, PageRgb, RenderKey, Request, Worker};

use super::assistant::{self, Assistant};
use super::comments::{self, Comments};
use super::dsign::{self, Digital};
use super::forms::{self, Forms};
use super::sign::{self, Signing};
use super::edit::{self, AfterSave, Choice, Selection};
use super::find::{self, FindBar, Search};
use super::layout::{self, Layout, MAX_ZOOM, MIN_ZOOM};
use super::pages::{self, Pages};
use super::places::{self, Place};
use super::print;
use super::redact::{self, Redact};
use super::sidebar::{self, Mode, Sidebar};
use super::statusbar::{self, StatusBar};
use super::studio;
use super::toolbar::{self, Toolbar};
use super::tools::{self, Tools};
use super::{message, ns};

/// How the zoom is chosen: from the window's width, whole page, or set by the person.
#[derive(Clone, Copy, PartialEq)]
enum Zoom {
    FitWidth,
    FitPage,
    Set(f64),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ViewMode {
    Single,
    Spread,
    SpreadCover,
}

impl ViewMode {
    fn from_saved(s: Option<&str>, legacy_two: bool) -> Self {
        match s {
            Some("Spread") => Self::Spread,
            Some("SpreadCover") => Self::SpreadCover,
            Some("Single") => Self::Single,
            _ if legacy_two => Self::SpreadCover,
            _ => Self::Single,
        }
    }

    fn as_saved(self) -> &'static str {
        match self {
            Self::Single => "Single",
            Self::Spread => "Spread",
            Self::SpreadCover => "SpreadCover",
        }
    }

    fn spread(self) -> Option<bool> {
        match self {
            Self::Single => None,
            Self::Spread => Some(false),
            Self::SpreadCover => Some(true),
        }
    }
}

/// Flipped container hosting the Rogeha Studio toolbar (top), split view (middle), and status bar (bottom).
pub(super) struct RootIvars {
    id: usize,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "RogehaDocumentRootView"]
    #[ivars = RootIvars]
    pub(super) struct RootView;

    unsafe impl NSObjectProtocol for RootView {}

    impl RootView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(layout))]
        fn layout_subviews(&self) {
            let _: () = unsafe { msg_send![super(self), layout] };
            let id = self.ivars().id;
            with(id, |d| layout_chrome(d));
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            let t = studio::tokens(Some(self));
            let id = self.ivars().id;
            with(id, |d| {
                d.scroll.setBackgroundColor(&studio::color(t.canvas));
                d.view.setNeedsDisplay(true);
                sidebar::update_header(d);
                d.sidebar.thumbs.setNeedsDisplay(true);
                d.sidebar.comments.setNeedsDisplay(true);
                toolbar::sync(d);
                statusbar::sync(d);
                assistant::refresh_ui(d);
            });
        }
    }
);

impl RootView {
    fn new(mtm: MainThreadMarker, id: usize, frame: CGRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(RootIvars { id });
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

/// Pages this far (in pages) outside the window keep their pictures.
const KEEP_AROUND: usize = 2;

pub(super) struct Document {
    pub(super) id: usize,
    pub(super) path: PathBuf,
    pub(super) worker: Worker,
    pub(super) window: Retained<NSWindow>,
    _root: Retained<NSViewController>,
    pub(super) root_view: Retained<RootView>,
    /// Holds the sidebar and the page area.
    pub(super) split: Retained<NSSplitViewController>,
    _main: Retained<NSViewController>,
    pub(super) toolbar: Toolbar,
    pub(super) status_bar: StatusBar,
    pub(super) status_msg: Option<(String, Instant, bool)>,
    /// The page area: the find bar over the scrolling pages.
    pub(super) main: Retained<NSView>,
    pub(super) scroll: Retained<NSScrollView>,
    pub(super) view: Retained<PageView>,
    pub(super) info: Option<DocInfo>,
    zoom: Zoom,
    pub(super) layout: Layout,
    /// Each page's picture and the render it came from.
    images: HashMap<usize, (RenderKey, CFRetained<CGImage>)>,
    /// The pages on screen that need a picture, and the thumbnails in view that need one.
    pages_wanted: Vec<RenderKey>,
    pub(super) thumbs_wanted: Vec<RenderKey>,
    /// The renders last asked for, so they are asked for once.
    sent: Vec<RenderKey>,
    /// The page at the top of the window: shown in the subtitle, marked in the sidebar.
    pub(super) shown: Option<usize>,
    pub(super) sidebar: Sidebar,
    pub(super) find: FindBar,
    pub(super) search: Search,
    /// Where the reader was in this file last time, to go back to once it has opened.
    restore: Option<Place>,
    pub(super) selection: Selection,
    pub(super) comments: Comments,
    pub(super) forms: Forms,
    pub(super) signing: Signing,
    pub(super) digital: Digital,
    pub(super) pages: Pages,
    pub(super) redact: Redact,
    pub(super) tools: Tools,
    pub(super) assistant: Assistant,
    /// What happens once the save under way is done.
    pub(super) after_save: AfterSave,
    /// Single page vs two-page spread view, and dark-pages inversion.
    pub(super) view_mode: ViewMode,
    pub(super) dark_pages: bool,
    pub(super) nav_back: Vec<usize>,
    pub(super) nav_forward: Vec<usize>,
    pub(super) translate_to: String,
    /// Links per page for the current document generation.
    links: HashMap<usize, Vec<PageLink>>,
    links_asked: HashSet<usize>,
    /// Last time a crash-recovery copy was written for this document.
    last_recovery: Option<Instant>,
}

impl Document {
    pub(super) fn is_fit_width(&self) -> bool {
        self.zoom == Zoom::FitWidth
    }

    pub(super) fn is_fit_page(&self) -> bool {
        self.zoom == Zoom::FitPage
    }
}

thread_local! {
    static DOCUMENTS: RefCell<HashMap<usize, Rc<RefCell<Document>>>> = RefCell::new(HashMap::new());
    static NEXT_ID: Cell<usize> = const { Cell::new(1) };
    /// Closed windows and their delegates, kept until the next window opens: neither may be freed while
    /// it is still handling the close.
    static CLOSED: RefCell<Vec<(Retained<NSWindow>, Retained<WindowDelegate>)>> = const { RefCell::new(Vec::new()) };
}

fn get(id: usize) -> Option<Rc<RefCell<Document>>> {
    DOCUMENTS.with(|d| d.borrow().get(&id).cloned())
}

/// Runs `f` on document `id` unless it is gone or busy further up the stack.
pub(super) fn with<R>(id: usize, f: impl FnOnce(&mut Document) -> R) -> Option<R> {
    let rc = get(id)?;
    let mut d = rc.try_borrow_mut().ok()?;
    Some(f(&mut d))
}

/// Where the reader is in a document that has opened.
fn place(d: &Document) -> Option<Place> {
    d.info.as_ref()?;
    let zoom = match d.zoom {
        Zoom::FitWidth | Zoom::FitPage => None,
        Zoom::Set(z) => Some(z),
    };
    Some(Place { path: d.path.clone(), page: top_page(d), zoom })
}

/// Asks to save changes before window `id` closes. Returns whether it may close now.
fn should_close(id: usize) -> bool {
    if !edit::is_dirty(id) {
        return true;
    }
    let Some((name, window)) = with(id, |d| (file_name(&d.path), d.window.clone())) else { return true };
    edit::ask_save_in_sheet(&window, &name, move |choice| match choice {
        Choice::Save => edit::save(id, AfterSave::Close),
        // `close` does not ask `windowShouldClose:` again.
        Choice::DontSave => {
            forget_recovery(id);
            if let Some(window) = with(id, |d| d.window.clone()) {
                window.close();
            }
        }
        Choice::Cancel => {}
    });
    false
}

/// The windows with unsaved changes, each with its file's name and window, in the order they opened.
pub(super) fn dirty_documents() -> Vec<(usize, String, Retained<NSWindow>)> {
    let mut ids: Vec<usize> = DOCUMENTS.with(|d| d.borrow().keys().copied().collect());
    ids.sort();
    ids.into_iter()
        .filter(|id| edit::is_dirty(*id))
        .filter_map(|id| with(id, |d| (id, file_name(&d.path), d.window.clone())))
        .collect()
}

/// Every open document's place, in the order the windows were opened (for quitting).
pub(super) fn all_places() -> Vec<Place> {
    let mut docs: Vec<(usize, Rc<RefCell<Document>>)> = DOCUMENTS.with(|d| d.borrow().iter().map(|(id, d)| (*id, d.clone())).collect());
    docs.sort_by_key(|(id, _)| *id);
    docs.iter().filter_map(|(_, d)| d.try_borrow().ok().and_then(|d| place(&d))).collect()
}

pub(super) fn any_open() -> bool {
    DOCUMENTS.with(|d| !d.borrow().is_empty())
}

pub(super) fn forget_recovery(id: usize) {
    if let Some(path) = with(id, |d| d.path.clone()) {
        crate::app::forget_recovery(&path);
    }
}

pub(super) fn sync_all_toolbars() {
    let ids: Vec<usize> = DOCUMENTS.with(|d| d.borrow().keys().copied().collect());
    for id in ids {
        with(id, |d| toolbar::sync(d));
    }
}

pub(super) fn relayout_chrome(id: usize) {
    with(id, |d| layout_chrome(d));
}

fn layout_chrome(d: &Document) {
    let size = d.root_view.bounds().size;
    let tb_h = toolbar::layout(&d.toolbar, size.width);
    let sb_h = statusbar::HEIGHT;
    let mid_h = (size.height - tb_h - sb_h).max(0.0);
    d.toolbar.view.setFrame(CGRect {
        origin: CGPoint::ZERO,
        size: CGSize { width: size.width, height: tb_h },
    });
    d.split.view().setFrame(CGRect {
        origin: CGPoint { x: 0.0, y: tb_h },
        size: CGSize { width: size.width, height: mid_h },
    });
    d.status_bar.view.setFrame(CGRect {
        origin: CGPoint { x: 0.0, y: size.height - sb_h },
        size: CGSize { width: size.width, height: sb_h },
    });
    statusbar::layout(&d.status_bar, size.width);
}

pub(super) fn step_zoom_doc(id: usize, up: bool) {
    step_zoom(id, up);
}

pub(super) fn fit_width_doc(id: usize) {
    set_zoom(id, Zoom::FitWidth, None);
}

pub(super) fn fit_page_doc(id: usize) {
    set_zoom(id, Zoom::FitPage, None);
}

pub(super) fn set_view_mode(id: usize, mode: ViewMode) {
    with(id, |d| {
        d.view_mode = mode;
        if std::env::var_os("ROGEHA_DATA_DIR").is_none() {
            let defaults = NSUserDefaults::standardUserDefaults();
            let val = ns(mode.as_saved());
            unsafe { defaults.setObject_forKey(Some(&val), &ns("ViewMode")) };
            defaults.setBool_forKey(mode != ViewMode::Single, &ns("TwoPages"));
        }
        relayout(d, None);
    });
}

pub(super) fn toggle_dark_pages_doc(id: usize) {
    with(id, |d| {
        d.dark_pages = !d.dark_pages;
        if std::env::var_os("ROGEHA_DATA_DIR").is_none() {
            NSUserDefaults::standardUserDefaults().setBool_forKey(d.dark_pages, &ns("DarkPages"));
        }
        d.images.clear();
        d.view.setNeedsDisplay(true);
        toolbar::sync(d);
    });
}

pub(super) fn go_back_doc(id: usize) {
    let target = with(id, |d| {
        let page = d.nav_back.pop()?;
        if let Some(cur) = d.shown {
            d.nav_forward.push(cur);
        }
        toolbar::sync(d);
        Some(page)
    })
    .flatten();
    if let Some(page) = target {
        go_to_page(id, page);
    }
}

pub(super) fn go_forward_doc(id: usize) {
    let target = with(id, |d| {
        let page = d.nav_forward.pop()?;
        if let Some(cur) = d.shown {
            d.nav_back.push(cur);
        }
        toolbar::sync(d);
        Some(page)
    })
    .flatten();
    if let Some(page) = target {
        go_to_page(id, page);
    }
}

pub(super) fn translate_language(id: usize) -> String {
    with(id, |d| d.translate_to.clone()).unwrap_or_else(|| "English".into())
}

pub(super) fn set_translate_language(id: usize, language: &str) {
    let lang = language.trim();
    if lang.is_empty() {
        return;
    }
    with(id, |d| {
        d.translate_to = lang.to_owned();
        if std::env::var_os("ROGEHA_DATA_DIR").is_none() {
            let val = ns(lang);
            unsafe { NSUserDefaults::standardUserDefaults().setObject_forKey(Some(&val), &ns("TranslateTo")) };
        }
    });
}

/// Checks whether `(page, p)` hits a link on that page; follows internal links and safe external URLs.
pub(super) fn follow_link(id: usize, page: usize, p: (f32, f32)) -> bool {
    let hit = with(id, |d| {
        let links = d.links.get(&page)?;
        links
            .iter()
            .find(|l| p.0 >= l.rect.0 && p.0 <= l.rect.2 && p.1 >= l.rect.1 && p.1 <= l.rect.3)
            .map(|l| l.target.clone())
    })
    .flatten();
    let Some(target) = hit else { return false };
    match target {
        LinkTarget::Page(dest) => {
            let from = with(id, |d| {
                let cur = d.shown.unwrap_or(0);
                if dest != cur {
                    d.nav_back.push(cur);
                    d.nav_forward.clear();
                    toolbar::sync(d);
                    Some(cur + 1)
                } else {
                    None
                }
            })
            .flatten();
            go_to_page(id, dest);
            if let Some(from) = from {
                statusbar::set_message(id, format!("\u{2318}[ goes back to page {from}"), false);
            }
            true
        }
        LinkTarget::Url(uri) => {
            if allowed_uri(&uri) {
                let _ = std::process::Command::new("/usr/bin/open").arg(&uri).spawn();
            } else {
                message("Link not opened", &format!("This kind of link is not opened: {uri}"));
            }
            true
        }
    }
}

fn allowed_uri(uri: &str) -> bool {
    let lower = uri.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:")
}

// ----- The page view (the scroll view's document view) -----

pub(super) struct ViewIvars {
    id: usize,
}

define_class!(
    // SAFETY: NSView may be subclassed; nothing here needs Drop.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "RogehaReaderPageView"]
    #[ivars = ViewIvars]
    pub(super) struct PageView;

    impl PageView {
        /// Top left origin: the first page at the top.
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: CGRect) {
            draw(self, dirty);
        }

        /// The window moved to a screen with another scale.
        #[unsafe(method(viewDidChangeBackingProperties))]
        fn did_change_backing(&self) {
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if !key(self, event) {
                // SAFETY: NSResponder implements keyDown: (it passes the key on, or beeps).
                let _: () = unsafe { msg_send![super(self), keyDown: event] };
            }
        }

        /// Text is selected by dragging over it, as in Preview's text tool.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let at = self.convertPoint_fromView(event.locationInWindow(), None);
            // A signature being placed (`sign.rs`) or Black out (`redact.rs`) has the mouse first.
            if !sign::mouse_down(self.ivars().id, at) && !redact::mouse_down(self.ivars().id, at) {
                edit::mouse_down(self.ivars().id, at);
            }
        }

        /// A click (no drag) opens the comment under it, or places a note (Tools > Add Note).
        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            let at = self.convertPoint_fromView(event.locationInWindow(), None);
            if !sign::mouse_up(self.ivars().id) && !redact::mouse_up(self.ivars().id, at) {
                edit::mouse_up(self.ivars().id, at);
            }
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            let at = self.convertPoint_fromView(event.locationInWindow(), None);
            // Scroll when the drag leaves the window.
            self.autoscroll(event);
            if !sign::mouse_dragged(self.ivars().id, at) && !redact::mouse_dragged(self.ivars().id, at) {
                edit::mouse_dragged(self.ivars().id, at);
            }
        }

        /// The text cursor over the pages; cross hairs while a note, signature, or redaction box is being placed.
        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            let id = self.ivars().id;
            let cursor = if comments::note_tool_on(id) || sign::placing(id) || redact::active(id) {
                NSCursor::crosshairCursor()
            } else {
                NSCursor::IBeamCursor()
            };
            self.addCursorRect_cursor(self.visibleRect(), &cursor);
        }

        /// Trackpad pinch: zoom around the pointer.
        #[unsafe(method(magnifyWithEvent:))]
        fn magnify(&self, event: &NSEvent) {
            let at = self.convertPoint_fromView(event.locationInWindow(), None);
            let id = self.ivars().id;
            let Some(zoom) = with(id, |d| d.layout.zoom) else { return };
            set_zoom(id, Zoom::Set(zoom * (1.0 + event.magnification())), Some(at));
        }
    }
);

impl PageView {
    fn new(mtm: MainThreadMarker, id: usize, frame: CGRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ViewIvars { id });
        // SAFETY: NSView's designated initialiser.
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    fn scale(&self) -> f64 {
        self.window().map(|w| w.backingScaleFactor()).unwrap_or(2.0)
    }
}

/// Arrows and Page Up/Down scroll, Space scrolls a screen (with Shift, back), Home and End go to the
/// ends, left and right turn a page. Keys with ⌘ belong to the menus. Returns whether the key was used.
fn key(view: &PageView, event: &NSEvent) -> bool {
    let flags = event.modifierFlags();
    if flags.intersects(NSEventModifierFlags::Command | NSEventModifierFlags::Control | NSEventModifierFlags::Option) {
        return false;
    }
    let id = view.ivars().id;
    // A signature being placed: Return applies it, Escape drops it.
    if sign::placing(id) && matches!(event.keyCode(), 36 | 76) {
        return sign::apply(id);
    }
    if event.keyCode() == 53 && sign::cancel_placing(id) {
        return true;
    }
    if event.keyCode() == 53 && redact::active(id) {
        redact::close(id);
        return true;
    }
    // Escape stops placing a note, or else closes the find bar.
    if event.keyCode() == 53 && comments::cancel_note_tool(id) {
        return true;
    }
    if event.keyCode() == 53 && with(id, |d| !d.find.bar.isHidden()).unwrap_or(false) {
        find::hide(id);
        return true;
    }
    // Delete (⌫, or ⌦) takes the chosen comment away.
    if matches!(event.keyCode(), 51 | 117) && comments::can_delete(id) {
        comments::delete(id);
        return true;
    }
    let screen = (view.visibleRect().size.height - 40.0).max(40.0);
    let back = flags.contains(NSEventModifierFlags::Shift);
    match event.keyCode() {
        125 => scroll_by(view, 40.0),
        126 => scroll_by(view, -40.0),
        121 => scroll_by(view, screen),
        116 => scroll_by(view, -screen),
        49 => scroll_by(view, if back { -screen } else { screen }),
        115 => go(id, Step::First),
        119 => go(id, Step::Last),
        124 => go(id, Step::Next),
        123 => go(id, Step::Previous),
        _ => return false,
    }
    true
}

fn scroll_by(view: &PageView, dy: f64) {
    let visible = view.visibleRect();
    let most = (view.bounds().size.height - visible.size.height).max(0.0);
    let y = (visible.origin.y + dy).clamp(0.0, most);
    view.scrollPoint(CGPoint { x: visible.origin.x, y });
}

#[derive(Clone, Copy)]
enum Step {
    Next,
    Previous,
    First,
    Last,
}

/// The page to go to after `step` from `page`, in a document of `count` pages.
fn step_page(page: usize, count: usize, step: Step) -> usize {
    let last = count.saturating_sub(1);
    match step {
        Step::Next => (page + 1).min(last),
        Step::Previous => page.saturating_sub(1),
        Step::First => 0,
        Step::Last => last,
    }
}

/// The page at the top of the window (a little below its edge, so a page that only shows its last
/// line does not count).
fn top_page(d: &Document) -> usize {
    let visible = d.view.visibleRect();
    d.layout.page_at(visible.origin.y + 24.0)
}

fn go(id: usize, step: Step) {
    if let Some(page) = with(id, |d| step_page(top_page(d), d.layout.pages.len(), step)) {
        go_to_page(id, page);
    }
}

/// Scrolls the top of `page` to the top of the window.
pub(super) fn go_to_page(id: usize, page: usize) {
    let target = with(id, |d| {
        let top = d.layout.pages.get(page)?.y - layout::GAP / 2.0;
        Some((d.view.clone(), top))
    })
    .flatten();
    if let Some((view, top)) = target {
        let x = view.visibleRect().origin.x;
        view.scrollPoint(CGPoint { x, y: top.max(0.0) });
    }
}

fn step_zoom(id: usize, up: bool) {
    if let Some(zoom) = with(id, |d| d.layout.zoom) {
        set_zoom(id, Zoom::Set(layout::step(zoom, up)), None);
    }
}

/// Changes the zoom, keeping the spot under `at` (in the page view's points) where it is in the window,
/// or else the top left of the window.
fn set_zoom(id: usize, zoom: Zoom, at: Option<CGPoint>) {
    let zoom = match zoom {
        Zoom::Set(z) => Zoom::Set(z.clamp(MIN_ZOOM, MAX_ZOOM)),
        fit => fit,
    };
    with(id, |d| {
        d.zoom = zoom;
        relayout(d, at);
    });
}

/// Lays the pages out again (after a zoom, a new window size or a changed document), keeping the spot
/// at `at`, or the window's top left, in the same place in the window.
fn relayout(d: &mut Document, at: Option<CGPoint>) {
    let Some(info) = d.info.as_ref() else { return };
    let visible = d.view.visibleRect();
    let at = at.unwrap_or(CGPoint { x: visible.origin.x, y: visible.origin.y });
    let offset = (at.x - visible.origin.x, at.y - visible.origin.y);
    let anchor = if d.layout.pages.is_empty() { None } else { d.layout.anchor(at.x, at.y) };
    // The clip view's own width: with a mouse (classic scroll bars) a vertical scroll bar takes room
    // from it once the column is taller than the window. The clip view then changes size, and the
    // pages are fitted again (`clipViewChanged:`).
    let view_frame = d.scroll.contentView().frame();
    let view_width = view_frame.size.width;
    let view_height = view_frame.size.height;
    let spread = d.view_mode.spread();
    let current = d.shown.unwrap_or(0);
    let zoom = match d.zoom {
        Zoom::FitWidth => match spread {
            Some(cover_alone) => layout::fit_width_spreads(&info.page_sizes, view_width, cover_alone),
            None => layout::fit_width(&info.page_sizes, view_width),
        },
        Zoom::FitPage => layout::fit_page(&info.page_sizes, current, view_width, view_height, spread),
        Zoom::Set(z) => z,
    };
    let new = match spread {
        Some(cover_alone) => layout::layout_spreads(&info.page_sizes, zoom, view_width, cover_alone),
        None => layout::layout(&info.page_sizes, zoom, view_width),
    };
    if new != d.layout {
        d.layout = new;
        d.view.setFrameSize(CGSize { width: d.layout.width, height: d.layout.height });
        if let Some((x, y)) = anchor.and_then(|a| d.layout.point(a)) {
            d.view.scrollPoint(CGPoint { x: (x - offset.0).max(0.0), y: (y - offset.1).max(0.0) });
        }
    }
    forms::relayout(d);
    sign::relayout(d);
    d.view.setNeedsDisplay(true);
    show_page_number(d);
    toolbar::sync(d);
    statusbar::sync(d);
}

fn draw(view: &PageView, dirty: CGRect) {
    let t = studio::tokens(Some(view));
    studio::color(t.canvas).set();
    NSRectFill(dirty);
    let scale = view.scale();
    let visible = view.visibleRect();
    let pages = with(view.ivars().id, |d| {
        let generation = d.info.as_ref()?.generation;
        let key = |page: usize| RenderKey {
            page,
            // Pixels on this screen per page point (1000 = one pixel per point).
            scale_milli: (d.layout.zoom * scale * 1000.0).round().max(1.0) as u32,
            generation,
            thumb: false,
        };
        // Ask for the pages on screen that are not drawn at this scale yet, nearest the top first.
        let on_screen = d.layout.pages_in(visible.origin.y, visible.origin.y + visible.size.height);
        for p in on_screen.clone() {
            if d.links_asked.insert(p) {
                d.worker.send(Request::Links { page: p });
            }
        }
        d.pages_wanted =
            on_screen.clone().map(key).filter(|k| d.images.get(&k.page).map(|(have, _)| have) != Some(k)).collect();
        send_wanted(d);
        // Forget pictures of pages far from the window.
        let keep = on_screen.start.saturating_sub(KEEP_AROUND)..on_screen.end + KEEP_AROUND;
        d.images.retain(|page, _| keep.contains(page));
        show_page_number(d);
        let in_dirty = d.layout.pages_in(dirty.origin.y, dirty.origin.y + dirty.size.height);
        let dark = d.dark_pages;
        Some((
            dark,
            in_dirty
                .map(|p| {
                    let image = d.images.get(&p).map(|(_, image)| image.clone());
                    (
                        d.layout.pages[p],
                        image,
                        forms::boxes(d, p),
                        find::marks(d, p),
                        edit::marks(d, p),
                        comments::outline(d, p),
                        sign::preview(d, p),
                        redact::boxes(d, p),
                    )
                })
                .collect::<Vec<_>>(),
        ))
    })
    .flatten();
    let Some((dark, pages)) = pages else { return };
    let Some(ctx) = NSGraphicsContext::currentContext().map(|c| c.CGContext()) else { return };
    let paper = if dark {
        NSColor::colorWithSRGBRed_green_blue_alpha(30.0 / 255.0, 30.0 / 255.0, 30.0 / 255.0, 1.0)
    } else {
        NSColor::whiteColor()
    };
    for (r, image, fields, marks, selected, outline, signature, redactions) in pages {
        let rect = CGRect { origin: CGPoint { x: r.x, y: r.y }, size: CGSize { width: r.w, height: r.h } };
        paper.set();
        NSRectFill(rect);
        let Some(image) = image else { continue };
        // The view is flipped: flip back around the page so the picture is drawn upright.
        CGContext::save_g_state(Some(&ctx));
        CGContext::set_interpolation_quality(Some(&ctx), CGInterpolationQuality::High);
        CGContext::translate_ctm(Some(&ctx), rect.origin.x, rect.origin.y + rect.size.height);
        CGContext::scale_ctm(Some(&ctx), 1.0, -1.0);
        CGContext::draw_image(Some(&ctx), CGRect { origin: CGPoint::ZERO, size: rect.size }, Some(&image));
        CGContext::restore_g_state(Some(&ctx));
        forms::draw_boxes(&fields);
        draw_marks(view, &marks);
        if !selected.is_empty() {
            let colour = NSColor::selectedTextBackgroundColor();
            colour.set();
            for rect in selected {
                NSRectFillUsingOperation(rect, NSCompositingOperation::Multiply);
            }
        }
        if let Some(rect) = outline {
            comments::draw_outline(rect);
        }
        if let Some((image, rect)) = signature {
            sign::draw_preview(image.as_deref(), rect);
        }
        redact::draw_boxes(&redactions);
    }
}

/// The places found by Find: all of them in a light yellow, the current one in the studio's
/// `signal_500` orange. They are multiplied with the page, so the letters under them stay dark.
fn draw_marks(view: &PageView, marks: &[(CGRect, bool)]) {
    if marks.is_empty() {
        return;
    }
    let t = studio::tokens(Some(view));
    let others = NSColor::systemYellowColor().colorWithAlphaComponent(0.35);
    let current = studio::color(t.signal_500).colorWithAlphaComponent(0.5);
    for (rect, is_current) in marks {
        if *is_current { &current } else { &others }.set();
        NSRectFillUsingOperation(*rect, NSCompositingOperation::Multiply);
    }
}

/// Asks the document thread for the pages on screen and then the thumbnails in view, when that changed.
pub(super) fn send_wanted(d: &mut Document) {
    let wanted: Vec<RenderKey> = d.pages_wanted.iter().chain(&d.thumbs_wanted).copied().collect();
    if wanted != d.sent {
        d.worker.send(Request::Want(wanted.clone()));
        d.sent = wanted;
    }
}

/// A rendered page as a Core Graphics image (with lightness flipped when `dark` is on).
fn cg_image(page: &PageRgb, dark: bool) -> Option<CFRetained<CGImage>> {
    if page.rgb.len() < page.width * page.height * 3 {
        return None;
    }
    let mut darkened;
    let rgb = if dark {
        darkened = page.rgb.clone();
        crate::app::darken(&mut darkened);
        darkened.as_slice()
    } else {
        page.rgb.as_slice()
    };
    bitmap(page.width, page.height, |out| {
        for (to, from) in out.chunks_exact_mut(4).zip(rgb.chunks_exact(3)) {
            to[..3].copy_from_slice(from);
            to[3] = 255;
        }
    })
}

/// A thumbnail (one 0x00RRGGBB number per pixel) as a Core Graphics image.
pub(super) fn cg_image_xrgb(image: &PageImage) -> Option<CFRetained<CGImage>> {
    if image.pixels.len() < image.width * image.height {
        return None;
    }
    bitmap(image.width, image.height, |out| {
        for (to, &p) in out.chunks_exact_mut(4).zip(&image.pixels) {
            to.copy_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8, 255]);
        }
    })
}

/// A `w` × `h` picture with transparency (premultiplied red, green, blue, alpha), as a Core Graphics
/// image.
pub(super) fn rgba_image(w: usize, h: usize, rgba: &[u8]) -> Option<CFRetained<CGImage>> {
    if rgba.len() < w * h * 4 {
        return None;
    }
    image(w, h, CGImageAlphaInfo::PremultipliedLast.0, |out| out.copy_from_slice(&rgba[..w * h * 4]))
}

/// A `w` × `h` image with premultiplied RGBA written by `fill`.
pub(super) fn bitmap_with_alpha(w: usize, h: usize, fill: impl FnOnce(&mut [u8])) -> Option<CFRetained<CGImage>> {
    image(w, h, CGImageAlphaInfo::PremultipliedLast.0, fill)
}

/// A `w` × `h` image whose pixels `fill` writes, four bytes each: red, green, blue and one unused.
fn bitmap(w: usize, h: usize, fill: impl FnOnce(&mut [u8])) -> Option<CFRetained<CGImage>> {
    image(w, h, CGImageAlphaInfo::NoneSkipLast.0, fill)
}

fn image(w: usize, h: usize, info: u32, fill: impl FnOnce(&mut [u8])) -> Option<CFRetained<CGImage>> {
    if w == 0 || h == 0 {
        return None;
    }
    // SAFETY: the bitmap context allocates and owns its memory (w × h × 4 bytes, as asked), which is
    // written only within those bounds before the image is made from it.
    unsafe {
        let space = CGColorSpace::with_name(Some(kCGColorSpaceSRGB));
        let context = CGBitmapContextCreate(std::ptr::null_mut(), w, h, 8, w * 4, space.as_deref(), info)?;
        let data = CGBitmapContextGetData(Some(&context)) as *mut u8;
        if data.is_null() {
            return None;
        }
        fill(std::slice::from_raw_parts_mut(data, w * h * 4));
        CGBitmapContextCreateImage(Some(&context))
    }
}

/// "Page 3 of 12" (plus any digital signature status) in the window's subtitle and bottom status bar.
pub(super) fn show_page_number(d: &mut Document) {
    let count = d.layout.pages.len();
    let page = (count > 0).then(|| top_page(d));
    if page == d.shown {
        return;
    }
    d.shown = page;
    refresh_subtitle(d);
    sidebar::current_changed(d, d.id);
    sidebar::update_header(d);
    statusbar::sync(d);
}

/// Updates the window's subtitle from the current page and digital signature state.
pub(super) fn refresh_subtitle(d: &mut Document) {
    let count = d.layout.pages.len();
    let page_text = d.shown.map(|p| format!("Page {} of {count}", p + 1)).unwrap_or_default();
    let text = dsign::subtitle(&page_text, &d.digital.list);
    d.window.setSubtitle(&ns(&text));
}

// ----- The window -----

pub(super) struct WindowIvars {
    id: usize,
}

define_class!(
    // SAFETY: NSWindow may be subclassed; nothing here needs Drop.
    #[unsafe(super(NSWindow, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "RogehaReaderDocumentWindow"]
    #[ivars = WindowIvars]
    pub(super) struct DocumentWindow;

    /// NSWindow answers Undo and Redo itself, from its own (empty) undo manager, before the window's
    /// delegate is asked, so the document's undo (MuPDF's journal) goes here. A text field being
    /// edited (the find field) still undoes its typing first.
    impl DocumentWindow {
        #[unsafe(method(undo:))]
        fn undo(&self, sender: Option<&AnyObject>) {
            if forms::editing(self.ivars().id) {
                // SAFETY: NSWindow implements undo: (its undo manager has the typing).
                let _: () = unsafe { msg_send![super(self), undo: sender] };
            } else {
                edit::undo(self.ivars().id, false);
            }
        }

        #[unsafe(method(redo:))]
        fn redo(&self, sender: Option<&AnyObject>) {
            if forms::editing(self.ivars().id) {
                // SAFETY: as for undo:.
                let _: () = unsafe { msg_send![super(self), redo: sender] };
            } else {
                edit::undo(self.ivars().id, true);
            }
        }

        #[unsafe(method(validateMenuItem:))]
        fn validate_menu_item(&self, item: &NSMenuItem) -> bool {
            window_validate(self, item)
        }
    }
);

fn window_validate(window: &DocumentWindow, item: &NSMenuItem) -> bool {
    let action = item.action();
    if (action == Some(sel!(undo:)) || action == Some(sel!(redo:))) && !forms::editing(window.ivars().id) {
        return edit::can_undo(window.ivars().id, action == Some(sel!(redo:)));
    }
    // Everything else as NSWindow decides it, through whichever check it has.
    let class = NSWindow::class();
    if class.responds_to(sel!(validateMenuItem:)) {
        // SAFETY: NSWindow implements validateMenuItem:, checked just above.
        return unsafe { msg_send![super(window), validateMenuItem: item] };
    }
    if class.responds_to(sel!(validateUserInterfaceItem:)) {
        // SAFETY: NSWindow implements validateUserInterfaceItem:, checked just above; NSMenuItem
        // conforms to NSValidatedUserInterfaceItem.
        return unsafe { msg_send![super(window), validateUserInterfaceItem: item] };
    }
    true
}

impl DocumentWindow {
    fn create(mtm: MainThreadMarker, id: usize, frame: CGRect, style: NSWindowStyleMask) -> Retained<NSWindow> {
        let this = Self::alloc(mtm).set_ivars(WindowIvars { id });
        // SAFETY: NSWindow's designated initialiser, with a valid frame and style.
        let this: Retained<Self> = unsafe {
            msg_send![super(this), initWithContentRect: frame, styleMask: style, backing: NSBackingStoreType::Buffered, defer: false]
        };
        Retained::into_super(this)
    }
}

pub(super) struct DelegateIvars {
    id: usize,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; nothing here needs Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "RogehaReaderWindowDelegate"]
    #[ivars = DelegateIvars]
    pub(super) struct WindowDelegate;

    unsafe impl NSObjectProtocol for WindowDelegate {}

    unsafe impl NSWindowDelegate for WindowDelegate {
        /// A window with unsaved changes asks first; with Save it closes once they are saved.
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, _sender: &NSWindow) -> bool {
            // A comment being written is kept first, so it counts as a change.
            comments::close_editor(self.ivars().id);
            forms::finish(self.ivars().id, true);
            sign::cancel_placing(self.ivars().id);
            should_close(self.ivars().id)
        }

        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _notification: &NSNotification) {
            sign::closing(self.ivars().id);
            dsign::closing(self.ivars().id);
            redact::closing(self.ivars().id);
            tools::closing(self.ivars().id);
            assistant::closing(self.ivars().id);
            closed(self.ivars().id);
        }
    }

    unsafe impl NSControlTextEditingDelegate for WindowDelegate {
        /// The find field: Escape closes the bar (instead of only emptying the field). A form field
        /// being typed in has Return, Tab and Escape first.
        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn text_command(&self, control: &NSControl, text_view: &AnyObject, command: Sel) -> bool {
            text_command(self.ivars().id, control, text_view, command)
        }

        /// The name typed into the Sign or Create Certificate sheet changed (`sign.rs`, `dsign.rs`).
        #[unsafe(method(controlTextDidChange:))]
        fn text_did_change(&self, notification: &NSNotification) {
            if let Some(control) = notification.object() {
                sign::text_changed(self.ivars().id, &control);
                dsign::text_changed(self.ivars().id, &control);
            }
        }

        /// A form field stopped being typed in (`forms.rs`): what was typed is kept.
        #[unsafe(method(controlTextDidEndEditing:))]
        fn text_did_end(&self, notification: &NSNotification) {
            if let Some(control) = notification.object() {
                forms::ended(self.ivars().id, &control);
            }
        }
    }

    unsafe impl NSTextFieldDelegate for WindowDelegate {}

    unsafe impl NSTextDelegate for WindowDelegate {}

    unsafe impl NSTextViewDelegate for WindowDelegate {
        #[unsafe(method(textView:clickedOnLink:atIndex:))]
        unsafe fn text_view_clicked_on_link_at_index(&self, _text_view: &NSTextView, link: &AnyObject, _char_index: usize) -> bool {
            assistant::citation_clicked(self.ivars().id, link)
        }
    }

    /// A comment's popover closed: its text goes into the document (`comments.rs`).
    unsafe impl NSPopoverDelegate for WindowDelegate {
        #[unsafe(method(popoverDidClose:))]
        fn popover_did_close(&self, notification: &NSNotification) {
            if let Some(popover) = notification.object().and_then(|o| o.downcast::<NSPopover>().ok()) {
                comments::popover_closed(self.ivars().id, &popover);
            }
        }
    }

    unsafe impl NSSearchFieldDelegate for WindowDelegate {}

    /// The table of contents (`sidebar.rs` keeps its headings).
    unsafe impl NSOutlineViewDataSource for WindowDelegate {
        #[unsafe(method(outlineView:numberOfChildrenOfItem:))]
        fn child_count(&self, _view: &NSOutlineView, item: Option<&AnyObject>) -> isize {
            sidebar::child_count(self.ivars().id, item)
        }

        #[unsafe(method_id(outlineView:child:ofItem:))]
        fn child(&self, _view: &NSOutlineView, index: isize, item: Option<&AnyObject>) -> Retained<AnyObject> {
            sidebar::child(self.ivars().id, index, item)
        }

        #[unsafe(method(outlineView:isItemExpandable:))]
        fn expandable(&self, _view: &NSOutlineView, item: &AnyObject) -> bool {
            sidebar::expandable(self.ivars().id, item)
        }

        #[unsafe(method_id(outlineView:objectValueForTableColumn:byItem:))]
        fn value(&self, _view: &NSOutlineView, _column: Option<&NSTableColumn>, item: Option<&AnyObject>) -> Option<Retained<NSString>> {
            sidebar::title(self.ivars().id, item)
        }
    }

    unsafe impl NSOutlineViewDelegate for WindowDelegate {
        /// A heading reached with the arrow keys (or clicked).
        #[unsafe(method(outlineViewSelectionDidChange:))]
        fn selection_changed(&self, _notification: &NSNotification) {
            sidebar::contents_chosen(self.ivars().id);
        }
    }

    /// The window's menu commands. They are here, not on the page view, so they work wherever the focus
    /// is in the window (the find field, the sidebar): the window's delegate comes after its views in
    /// the responder chain.
    impl WindowDelegate {
        /// The window or its scroll bars changed the room for the pages: a new width may need a new
        /// zoom (fit to width) and a new column of pages.
        #[unsafe(method(clipViewChanged:))]
        fn clip_view_changed(&self, _notification: &NSNotification) {
            // Later, not now: this comes while a layout is changing the page view's size, with the
            // document borrowed.
            let id = self.ivars().id;
            dispatch2::DispatchQueue::main().exec_async(move || {
                with(id, |d| relayout(d, None));
            });
        }

        /// The sidebar changed width (or opened): the thumbnails are fitted again.
        #[unsafe(method(thumbsChanged:))]
        fn thumbs_changed(&self, _notification: &NSNotification) {
            let id = self.ivars().id;
            dispatch2::DispatchQueue::main().exec_async(move || {
                with(id, sidebar::relayout);
            });
        }

        /// A click on a heading, also on the one already chosen.
        #[unsafe(method(contentsClicked:))]
        fn contents_clicked(&self, _sender: Option<&AnyObject>) {
            sidebar::contents_chosen(self.ivars().id);
        }

        #[unsafe(method(showThumbnails:))]
        fn show_thumbnails(&self, _sender: Option<&AnyObject>) {
            sidebar::show(self.ivars().id, Mode::Thumbnails);
        }

        #[unsafe(method(showContents:))]
        fn show_contents(&self, _sender: Option<&AnyObject>) {
            sidebar::show(self.ivars().id, Mode::Contents);
        }

        #[unsafe(method(showComments:))]
        fn show_comments(&self, _sender: Option<&AnyObject>) {
            sidebar::show(self.ivars().id, Mode::Comments);
        }

        #[unsafe(method(addNote:))]
        fn add_note(&self, _sender: Option<&AnyObject>) {
            comments::toggle_note_tool(self.ivars().id);
        }

        #[unsafe(method(commentOnSelectedText:))]
        fn comment_on_selected_text(&self, _sender: Option<&AnyObject>) {
            comments::comment_on_selection(self.ivars().id);
        }

        /// The comment popover's Done button (⌘Return).
        #[unsafe(method(commentDone:))]
        fn comment_done(&self, _sender: Option<&AnyObject>) {
            comments::close_editor(self.ivars().id);
        }

        #[unsafe(method(commentDelete:))]
        fn comment_delete(&self, _sender: Option<&AnyObject>) {
            comments::delete(self.ivars().id);
        }

        /// Edit > Delete: the chosen comment.
        /// Tools > Sign…, and the Sign sheet's controls (`sign.rs`).
        #[unsafe(method(showSignSheet:))]
        fn show_sign_sheet(&self, _sender: Option<&AnyObject>) {
            sign::show_sheet(self.ivars().id);
        }

        #[unsafe(method(signMode:))]
        fn sign_mode(&self, sender: Option<&AnyObject>) {
            if let Some(control) = sender.and_then(|s| s.downcast_ref::<NSSegmentedControl>()) {
                sign::mode_changed(self.ivars().id, control);
            }
        }

        #[unsafe(method(signInk:))]
        fn sign_ink(&self, _sender: Option<&AnyObject>) {
            sign::ink_changed(self.ivars().id);
        }

        #[unsafe(method(signClear:))]
        fn sign_clear(&self, _sender: Option<&AnyObject>) {
            sign::clear(self.ivars().id);
        }

        #[unsafe(method(signChoosePicture:))]
        fn sign_choose_picture(&self, _sender: Option<&AnyObject>) {
            sign::choose_picture(self.ivars().id);
        }

        #[unsafe(method(signPaper:))]
        fn sign_paper(&self, _sender: Option<&AnyObject>) {
            sign::paper_changed(self.ivars().id);
        }

        /// The checkbox keeps its own state, read when the signature is placed.
        #[unsafe(method(signRemember:))]
        fn sign_remember(&self, _sender: Option<&AnyObject>) {}

        #[unsafe(method(signPlace:))]
        fn sign_place(&self, _sender: Option<&AnyObject>) {
            sign::place(self.ivars().id);
        }

        #[unsafe(method(signCancel:))]
        fn sign_cancel(&self, _sender: Option<&AnyObject>) {
            sign::close_sheet(self.ivars().id);
        }

        #[unsafe(method(signUseSaved:))]
        fn sign_use_saved(&self, sender: Option<&AnyObject>) {
            if let Some(button) = sender.and_then(|s| s.downcast_ref::<NSButton>()) {
                sign::use_saved(self.ivars().id, button.tag());
            }
        }

        #[unsafe(method(signRemoveSaved:))]
        fn sign_remove_saved(&self, sender: Option<&AnyObject>) {
            if let Some(button) = sender.and_then(|s| s.downcast_ref::<NSButton>()) {
                sign::remove_saved(self.ivars().id, button.tag());
            }
        }

        #[unsafe(method(signApply:))]
        fn sign_apply(&self, _sender: Option<&AnyObject>) {
            sign::apply(self.ivars().id);
        }

        #[unsafe(method(signCancelPlacing:))]
        fn sign_cancel_placing(&self, _sender: Option<&AnyObject>) {
            sign::cancel_placing(self.ivars().id);
        }

        /// Tools > Black Out (Redact)… (`redact.rs`).
        #[unsafe(method(showRedactPanel:))]
        fn show_redact_panel(&self, _sender: Option<&AnyObject>) {
            redact::show(self.ivars().id);
        }

        #[unsafe(method(redactEveryPage:))]
        fn redact_every_page(&self, _sender: Option<&AnyObject>) {
            redact::toggle_every_page(self.ivars().id);
        }

        #[unsafe(method(redactFind:))]
        fn redact_find(&self, _sender: Option<&AnyObject>) {
            redact::find(self.ivars().id);
        }

        #[unsafe(method(redactClear:))]
        fn redact_clear(&self, _sender: Option<&AnyObject>) {
            redact::clear(self.ivars().id);
        }

        #[unsafe(method(redactApply:))]
        fn redact_apply(&self, _sender: Option<&AnyObject>) {
            redact::apply(self.ivars().id);
        }

        #[unsafe(method(redactCancel:))]
        fn redact_cancel(&self, _sender: Option<&AnyObject>) {
            redact::close(self.ivars().id);
        }

        /// Tools > Compress PDF… and Recognize Text (OCR)… (`tools.rs`).
        #[unsafe(method(showCompressSheet:))]
        fn show_compress_sheet(&self, _sender: Option<&AnyObject>) {
            tools::show_compress(self.ivars().id);
        }

        #[unsafe(method(compressPreset:))]
        fn compress_preset(&self, sender: Option<&AnyObject>) {
            if let Some(btn) = sender.and_then(|s| s.downcast_ref::<NSButton>()) {
                tools::compress_preset(self.ivars().id, btn.tag());
            }
        }

        #[unsafe(method(compressStart:))]
        fn compress_start(&self, _sender: Option<&AnyObject>) {
            tools::compress_start(self.ivars().id);
        }

        #[unsafe(method(compressCancel:))]
        fn compress_cancel(&self, _sender: Option<&AnyObject>) {
            tools::compress_cancel(self.ivars().id);
        }

        #[unsafe(method(compressClose:))]
        fn compress_close(&self, _sender: Option<&AnyObject>) {
            tools::compress_close(self.ivars().id);
        }

        #[unsafe(method(compressOpenResult:))]
        fn compress_open_result(&self, _sender: Option<&AnyObject>) {
            tools::compress_open_result(self.ivars().id);
        }

        #[unsafe(method(showOcrSheet:))]
        fn show_ocr_sheet(&self, _sender: Option<&AnyObject>) {
            tools::show_ocr(self.ivars().id);
        }

        #[unsafe(method(ocrToggleLang:))]
        fn ocr_toggle_lang(&self, sender: Option<&AnyObject>) {
            if let Some(btn) = sender.and_then(|s| s.downcast_ref::<NSButton>()) {
                tools::ocr_toggle_lang(self.ivars().id, btn.tag());
            }
        }

        #[unsafe(method(ocrDownload:))]
        fn ocr_download(&self, _sender: Option<&AnyObject>) {
            tools::ocr_download_missing(self.ivars().id);
        }

        #[unsafe(method(ocrStart:))]
        fn ocr_start(&self, _sender: Option<&AnyObject>) {
            tools::ocr_start(self.ivars().id);
        }

        #[unsafe(method(ocrCancel:))]
        fn ocr_cancel(&self, _sender: Option<&AnyObject>) {
            tools::ocr_cancel(self.ivars().id);
        }

        #[unsafe(method(ocrClose:))]
        fn ocr_close(&self, _sender: Option<&AnyObject>) {
            tools::ocr_close(self.ivars().id);
        }

        #[unsafe(method(ocrOpenResult:))]
        fn ocr_open_result(&self, _sender: Option<&AnyObject>) {
            tools::ocr_open_result(self.ivars().id);
        }

        /// Tools > Sign with Certificate… and Signatures… (`dsign.rs`).
        #[unsafe(method(showCertSignSheet:))]
        fn show_cert_sign_sheet(&self, _sender: Option<&AnyObject>) {
            dsign::show_sign_sheet(self.ivars().id);
        }

        #[unsafe(method(showSignaturesSheet:))]
        fn show_signatures_sheet(&self, _sender: Option<&AnyObject>) {
            dsign::show_list(self.ivars().id);
        }

        #[unsafe(method(dsignCloseList:))]
        fn dsign_close_list(&self, _sender: Option<&AnyObject>) {
            dsign::close_list_sheet(self.ivars().id);
        }

        #[unsafe(method(dsignOpenFromList:))]
        fn dsign_open_from_list(&self, _sender: Option<&AnyObject>) {
            dsign::list_to_sign(self.ivars().id);
        }

        #[unsafe(method(dsignChooseCert:))]
        fn dsign_choose_cert(&self, _sender: Option<&AnyObject>) {
            dsign::choose_cert(self.ivars().id);
        }

        #[unsafe(method(dsignShowCreate:))]
        fn dsign_show_create(&self, _sender: Option<&AnyObject>) {
            dsign::show_create(self.ivars().id);
        }

        #[unsafe(method(dsignBack:))]
        fn dsign_back(&self, _sender: Option<&AnyObject>) {
            dsign::back_to_sign(self.ivars().id);
        }

        #[unsafe(method(dsignCancel:))]
        fn dsign_cancel(&self, _sender: Option<&AnyObject>) {
            dsign::close_sign_sheet(self.ivars().id);
        }

        #[unsafe(method(dsignSign:))]
        fn dsign_sign(&self, _sender: Option<&AnyObject>) {
            dsign::sign(self.ivars().id);
        }

        #[unsafe(method(dsignCreate:))]
        fn dsign_create(&self, _sender: Option<&AnyObject>) {
            dsign::create_cert(self.ivars().id);
        }

        /// Tools > Assistant (`assistant.rs`).
        #[unsafe(method(toggleAssistant:))]
        fn toggle_assistant(&self, _sender: Option<&AnyObject>) {
            assistant::toggle(self.ivars().id);
        }

        #[unsafe(method(assistantToggleSettings:))]
        fn assistant_toggle_settings(&self, _sender: Option<&AnyObject>) {
            assistant::toggle_settings(self.ivars().id);
        }

        #[unsafe(method(assistantNewChat:))]
        fn assistant_new_chat(&self, _sender: Option<&AnyObject>) {
            assistant::new_chat(self.ivars().id);
        }

        #[unsafe(method(assistantSummarize:))]
        fn assistant_summarize(&self, _sender: Option<&AnyObject>) {
            assistant::ask(self.ivars().id, "Summarize this document.".into());
        }

        #[unsafe(method(assistantExplain:))]
        fn assistant_explain(&self, _sender: Option<&AnyObject>) {
            assistant::ask(self.ivars().id, "Explain the page I am looking at in simple terms.".into());
        }

        #[unsafe(method(assistantTranslateMenu:))]
        fn assistant_translate_menu(&self, _sender: Option<&AnyObject>) {
            assistant::show_translate_menu(self.ivars().id);
        }

        #[unsafe(method(assistantTranslateLang:))]
        fn assistant_translate_lang(&self, sender: Option<&AnyObject>) {
            if let Some(item) = sender.and_then(|s| s.downcast_ref::<NSMenuItem>()) {
                assistant::translate_lang(self.ivars().id, item.tag());
            }
        }

        #[unsafe(method(assistantTranslate:))]
        fn assistant_translate(&self, _sender: Option<&AnyObject>) {
            assistant::ask(
                self.ivars().id,
                "Translate the page I am looking at into English. Give only the translation.".into(),
            );
        }

        #[unsafe(method(assistantSend:))]
        fn assistant_send(&self, _sender: Option<&AnyObject>) {
            assistant::send_input(self.ivars().id);
        }

        #[unsafe(method(assistantSendOrStop:))]
        fn assistant_send_or_stop(&self, _sender: Option<&AnyObject>) {
            assistant::send_or_stop(self.ivars().id);
        }

        #[unsafe(method(assistantProviderChanged:))]
        fn assistant_provider_changed(&self, sender: Option<&AnyObject>) {
            let tag = sender.and_then(|s| s.downcast_ref::<NSButton>()).map(|b| b.tag()).unwrap_or(0);
            assistant::provider_changed(self.ivars().id, tag);
        }

        #[unsafe(method(assistantPreset:))]
        fn assistant_preset(&self, sender: Option<&AnyObject>) {
            if let Some(btn) = sender.and_then(|s| s.downcast_ref::<NSButton>()) {
                assistant::preset_chosen(self.ivars().id, btn.tag());
            }
        }

        #[unsafe(method(assistantSaveSettings:))]
        fn assistant_save_settings(&self, _sender: Option<&AnyObject>) {
            assistant::save_settings(self.ivars().id, false);
        }

        #[unsafe(method(assistantRemoveKey:))]
        fn assistant_remove_key(&self, _sender: Option<&AnyObject>) {
            assistant::save_settings(self.ivars().id, true);
        }

        /// A choice in a form's dropdown menu (`forms.rs`).
        #[unsafe(method(formChoice:))]
        fn form_choice(&self, sender: Option<&AnyObject>) {
            if let Some(item) = sender.and_then(|s| s.downcast_ref::<NSMenuItem>()) {
                forms::chose(self.ivars().id, item.tag());
            }
        }

        #[unsafe(method(delete:))]
        fn delete(&self, _sender: Option<&AnyObject>) {
            if sidebar::thumbs_focused(self.ivars().id) {
                pages::delete(self.ivars().id);
            } else {
                comments::delete(self.ivars().id);
            }
        }

        /// Page operations and combining PDFs (`pages.rs`).
        #[unsafe(method(rotatePagesLeft:))]
        fn rotate_pages_left(&self, _sender: Option<&AnyObject>) {
            pages::rotate(self.ivars().id, -90);
        }

        #[unsafe(method(rotatePagesRight:))]
        fn rotate_pages_right(&self, _sender: Option<&AnyObject>) {
            pages::rotate(self.ivars().id, 90);
        }

        #[unsafe(method(movePagesUp:))]
        fn move_pages_up(&self, _sender: Option<&AnyObject>) {
            pages::move_step(self.ivars().id, true);
        }

        #[unsafe(method(movePagesDown:))]
        fn move_pages_down(&self, _sender: Option<&AnyObject>) {
            pages::move_step(self.ivars().id, false);
        }

        #[unsafe(method(deletePages:))]
        fn delete_pages(&self, _sender: Option<&AnyObject>) {
            pages::delete(self.ivars().id);
        }

        #[unsafe(method(insertPdfs:))]
        fn insert_pdfs(&self, _sender: Option<&AnyObject>) {
            pages::insert_pdfs(self.ivars().id);
        }

        #[unsafe(method(showFindBar:))]
        fn show_find_bar(&self, _sender: Option<&AnyObject>) {
            find::show(self.ivars().id);
        }

        #[unsafe(method(hideFindBar:))]
        fn hide_find_bar(&self, _sender: Option<&AnyObject>) {
            find::hide(self.ivars().id);
        }

        #[unsafe(method(findNextMatch:))]
        fn find_next(&self, _sender: Option<&AnyObject>) {
            find::step(self.ivars().id, true);
        }

        #[unsafe(method(findPreviousMatch:))]
        fn find_previous(&self, _sender: Option<&AnyObject>) {
            find::step(self.ivars().id, false);
        }

        #[unsafe(method(copy:))]
        fn copy(&self, _sender: Option<&AnyObject>) {
            edit::copy(self.ivars().id);
        }

        #[unsafe(method(selectAll:))]
        fn select_all(&self, _sender: Option<&AnyObject>) {
            if sidebar::thumbs_focused(self.ivars().id) {
                pages::select_all(self.ivars().id);
            } else {
                edit::select_all(self.ivars().id);
            }
        }

        #[unsafe(method(saveDocument:))]
        fn save_document(&self, _sender: Option<&AnyObject>) {
            forms::finish(self.ivars().id, true);
            edit::save(self.ivars().id, AfterSave::Nothing);
        }

        #[unsafe(method(saveDocumentAs:))]
        fn save_document_as(&self, _sender: Option<&AnyObject>) {
            forms::finish(self.ivars().id, true);
            edit::save_as(self.ivars().id);
        }

        #[unsafe(method(printDocument:))]
        fn print_document(&self, _sender: Option<&AnyObject>) {
            print::show(self.ivars().id);
        }

        #[unsafe(method(highlightText:))]
        fn highlight_text(&self, _sender: Option<&AnyObject>) {
            edit::mark(self.ivars().id, MarkupKind::Highlight);
        }

        #[unsafe(method(underlineText:))]
        fn underline_text(&self, _sender: Option<&AnyObject>) {
            edit::mark(self.ivars().id, MarkupKind::Underline);
        }

        #[unsafe(method(strikeThroughText:))]
        fn strike_through_text(&self, _sender: Option<&AnyObject>) {
            edit::mark(self.ivars().id, MarkupKind::StrikeOut);
        }

        #[unsafe(method(findFieldAction:))]
        fn find_field_action(&self, _sender: Option<&AnyObject>) {
            find::field_action(self.ivars().id);
        }

        /// The find bar's arrows.
        #[unsafe(method(findStep:))]
        fn find_step(&self, sender: Option<&AnyObject>) {
            let forward = sender.and_then(|s| s.downcast_ref::<NSSegmentedControl>()).is_none_or(|s| s.selectedSegment() == 1);
            find::step(self.ivars().id, forward);
        }

        /// Marks the sidebar's current view in the View menu, and greys out Table of Contents for a
        /// document without one.
        #[unsafe(method(validateMenuItem:))]
        fn validate_menu_item(&self, item: &NSMenuItem) -> bool {
            validate(self.ivars().id, item)
        }

        #[unsafe(method(nextPage:))]
        fn next_page(&self, _sender: Option<&AnyObject>) {
            go(self.ivars().id, Step::Next);
        }

        #[unsafe(method(previousPage:))]
        fn previous_page(&self, _sender: Option<&AnyObject>) {
            go(self.ivars().id, Step::Previous);
        }

        #[unsafe(method(firstPage:))]
        fn first_page(&self, _sender: Option<&AnyObject>) {
            go(self.ivars().id, Step::First);
        }

        #[unsafe(method(lastPage:))]
        fn last_page(&self, _sender: Option<&AnyObject>) {
            go(self.ivars().id, Step::Last);
        }

        #[unsafe(method(zoomIn:))]
        fn zoom_in(&self, _sender: Option<&AnyObject>) {
            step_zoom(self.ivars().id, true);
        }

        #[unsafe(method(zoomOut:))]
        fn zoom_out(&self, _sender: Option<&AnyObject>) {
            step_zoom(self.ivars().id, false);
        }

        #[unsafe(method(zoomToActualSize:))]
        fn zoom_actual(&self, _sender: Option<&AnyObject>) {
            set_zoom(self.ivars().id, Zoom::Set(1.0), None);
        }

        #[unsafe(method(zoomToFit:))]
        fn zoom_fit(&self, _sender: Option<&AnyObject>) {
            set_zoom(self.ivars().id, Zoom::FitWidth, None);
        }

        #[unsafe(method(zoomToFitPage:))]
        fn zoom_fit_page(&self, _sender: Option<&AnyObject>) {
            set_zoom(self.ivars().id, Zoom::FitPage, None);
        }

        #[unsafe(method(goBack:))]
        fn go_back(&self, _sender: Option<&AnyObject>) {
            go_back_doc(self.ivars().id);
        }

        #[unsafe(method(goForward:))]
        fn go_forward(&self, _sender: Option<&AnyObject>) {
            go_forward_doc(self.ivars().id);
        }

        #[unsafe(method(statusPageEntered:))]
        fn status_page_entered(&self, _sender: Option<&AnyObject>) {
            statusbar::page_entered(self.ivars().id);
        }

        #[unsafe(method(selectAllPages:))]
        fn select_all_pages(&self, _sender: Option<&AnyObject>) {
            pages::select_all(self.ivars().id);
        }

        #[unsafe(method(toggleSidebar:))]
        fn toggle_sidebar(&self, _sender: Option<&AnyObject>) {
            with(self.ivars().id, |d| {
                let next = !d.sidebar.item.isCollapsed();
                d.sidebar.item.setCollapsed(next);
                sidebar::remember(d);
                sidebar::update_header(d);
                toolbar::sync(d);
            });
        }

        #[unsafe(method(toggleTwoPages:))]
        fn toggle_two_pages(&self, _sender: Option<&AnyObject>) {
            let next = with(self.ivars().id, |d| {
                if d.view_mode == ViewMode::Single {
                    ViewMode::SpreadCover
                } else {
                    ViewMode::Single
                }
            });
            if let Some(mode) = next {
                set_view_mode(self.ivars().id, mode);
            }
        }

        #[unsafe(method(toggleDarkPages:))]
        fn toggle_dark_pages(&self, _sender: Option<&AnyObject>) {
            toggle_dark_pages_doc(self.ivars().id);
        }
    }
);

fn text_command(id: usize, control: &NSControl, text_view: &AnyObject, command: Sel) -> bool {
    if forms::command(id, control, text_view, command) {
        return true;
    }
    let escape = command == sel!(cancelOperation:);
    if escape {
        find::hide(id);
    }
    escape
}

fn validate(id: usize, item: &NSMenuItem) -> bool {
    let action = item.action();
    let Some(sel) = action else { return true };
    if sel == sel!(copy:) {
        return edit::has_selection(id);
    }
    if sel == sel!(saveDocument:) {
        return edit::is_dirty(id);
    }
    if sel == sel!(saveDocumentAs:) {
        return edit::is_pdf(id);
    }
    if sel == sel!(printDocument:) {
        return print::can_print(id);
    }
    if sel == sel!(highlightText:) || sel == sel!(underlineText:) || sel == sel!(strikeThroughText:) || sel == sel!(commentOnSelectedText:) {
        return edit::can_mark(id);
    }
    if sel == sel!(showSignSheet:) {
        return sign::can_sign(id);
    }
    if sel == sel!(toggleAssistant:) {
        item.setState(if with(id, |d| assistant::is_open(d)).unwrap_or(false) { NSControlStateValueOn } else { NSControlStateValueOff });
        return with(id, |d| d.info.is_some()).unwrap_or(false);
    }
    if sel == sel!(showRedactPanel:)
        || sel == sel!(showCompressSheet:)
        || sel == sel!(showOcrSheet:)
        || sel == sel!(showCertSignSheet:)
        || sel == sel!(showSignaturesSheet:)
    {
        return edit::is_pdf(id);
    }
    if sel == sel!(addNote:) {
        item.setState(if comments::note_tool_on(id) { NSControlStateValueOn } else { NSControlStateValueOff });
        return edit::is_pdf(id);
    }
    if sel == sel!(delete:) {
        return if sidebar::thumbs_focused(id) { pages::can_delete(id) } else { comments::can_delete(id) };
    }
    if sel == sel!(rotatePagesLeft:) || sel == sel!(rotatePagesRight:) || sel == sel!(insertPdfs:) {
        return pages::can_edit(id);
    }
    if sel == sel!(movePagesUp:) {
        return pages::can_move(id, true);
    }
    if sel == sel!(movePagesDown:) {
        return pages::can_move(id, false);
    }
    if sel == sel!(deletePages:) {
        return pages::can_delete(id);
    }
    if sel == sel!(toggleTwoPages:) {
        item.setState(if with(id, |d| d.view_mode != ViewMode::Single).unwrap_or(false) { NSControlStateValueOn } else { NSControlStateValueOff });
        return true;
    }
    if sel == sel!(toggleDarkPages:) {
        item.setState(if with(id, |d| d.dark_pages).unwrap_or(false) { NSControlStateValueOn } else { NSControlStateValueOff });
        return true;
    }
    if sel == sel!(goBack:) {
        return with(id, |d| !d.nav_back.is_empty()).unwrap_or(false);
    }
    if sel == sel!(goForward:) {
        return with(id, |d| !d.nav_forward.is_empty()).unwrap_or(false);
    }
    let mode = if action == Some(sel!(showThumbnails:)) {
        Mode::Thumbnails
    } else if action == Some(sel!(showContents:)) {
        Mode::Contents
    } else if action == Some(sel!(showComments:)) {
        Mode::Comments
    } else {
        return true;
    };
    let current = with(id, |d| !d.sidebar.item.isCollapsed() && d.sidebar.mode == mode).unwrap_or(false);
    item.setState(if current { NSControlStateValueOn } else { NSControlStateValueOff });
    mode != Mode::Contents || sidebar::has_contents(id)
}

impl WindowDelegate {
    fn new(mtm: MainThreadMarker, id: usize) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DelegateIvars { id });
        // SAFETY: plain NSObject initialisation.
        unsafe { msg_send![super(this), init] }
    }
}

thread_local! {
    static DELEGATES: RefCell<HashMap<usize, Retained<WindowDelegate>>> = RefCell::new(HashMap::new());
}

/// Window `id`'s delegate, which also takes its popovers' buttons.
pub(super) fn delegate(id: usize) -> Option<Retained<WindowDelegate>> {
    DELEGATES.with(|d| d.borrow().get(&id).cloned())
}

/// Opens `path` in a new window, or brings its window to the front when it is open already.
pub(super) fn open(mtm: MainThreadMarker, path: PathBuf) {
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    let open_already = DOCUMENTS.with(|d| d.borrow().values().find(|d| d.borrow().path == path).map(|d| d.borrow().window.clone()));
    if let Some(window) = open_already {
        window.makeKeyAndOrderFront(None);
        return;
    }
    CLOSED.with(|c| c.borrow_mut().clear());
    let id = NEXT_ID.with(|n| n.replace(n.get() + 1));

    // A window like Preview's for a portrait page: most of the screen's height.
    let visible = NSScreen::mainScreen(mtm).map(|s| s.visibleFrame());
    let visible = visible.unwrap_or(CGRect { origin: CGPoint::ZERO, size: CGSize { width: 1440.0, height: 900.0 } });
    let height = (visible.size.height * 0.9).max(400.0);
    let width = (height * 0.8).clamp(500.0, visible.size.width * 0.9);
    let frame = CGRect { origin: CGPoint::ZERO, size: CGSize { width, height } };
    let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable | NSWindowStyleMask::Resizable;
    let window = DocumentWindow::create(mtm, id, frame, style);
    // SAFETY: the document keeps the window, and releases it only after it has closed.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setContentMinSize(CGSize { width: 320.0, height: 240.0 });
    window.setTitle(&ns(&file_name(&path)));
    window.setRepresentedURL(Some(&NSURL::fileURLWithPath(&ns(&path.to_string_lossy()))));
    let delegate = WindowDelegate::new(mtm, id);
    window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    // Windows of documents become tabs of one window when the person prefers tabs (System Settings >
    // Desktop & Dock), or with Window > Merge All Windows.
    window.setTabbingIdentifier(&ns("RogehaReaderDocument"));

    // The page area: the column of pages scrolls; scroll bars show only while scrolling. The find bar
    // sits above it when shown.
    let fill = NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable;
    let main = NSView::initWithFrame(NSView::alloc(mtm), frame);
    let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), frame);
    scroll.setHasVerticalScroller(true);
    scroll.setHasHorizontalScroller(true);
    scroll.setAutohidesScrollers(true);
    scroll.setBackgroundColor(&studio::color(studio::tokens(None).canvas));
    scroll.setAutoresizingMask(fill);
    let view = PageView::new(mtm, id, CGRect { origin: CGPoint::ZERO, size: scroll.contentSize() });
    scroll.setDocumentView(Some(&view));
    main.addSubview(&scroll);
    let find = find::build(mtm, &delegate, width);
    find.bar.setFrameOrigin(CGPoint { x: 0.0, y: height - find::HEIGHT });
    main.addSubview(&find.bar);
    let clip = scroll.contentView();
    clip.setPostsFrameChangedNotifications(true);
    // SAFETY: the delegate implements clipViewChanged:, and is removed as an observer when its window
    // closes (`closed`), before it is let go.
    unsafe {
        NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
            &delegate,
            sel!(clipViewChanged:),
            Some(NSViewFrameDidChangeNotification),
            Some(&clip),
        );
    }

    // The sidebar on the left, pages in the middle, AI assistant on the right; framed by the
    // Rogeha Studio toolbar (top) and status bar (bottom).
    let sidebar = sidebar::build(mtm, id, &delegate, height);
    let assistant = assistant::build(mtm, id, &delegate, height);
    let main_controller = NSViewController::new(mtm);
    main_controller.setView(&main);
    let split = NSSplitViewController::new(mtm);
    split.addSplitViewItem(&sidebar.item);
    split.addSplitViewItem(&NSSplitViewItem::splitViewItemWithViewController(&main_controller));
    if let Some(ref item) = assistant.item {
        split.addSplitViewItem(item);
    }

    let toolbar = toolbar::build(mtm, id, width);
    let status_bar = statusbar::build(mtm, &delegate, width);
    let root_view = RootView::new(mtm, id, frame);
    root_view.addSubview(&toolbar.view);
    root_view.addSubview(&split.view());
    root_view.addSubview(&status_bar.view);
    let root_controller = NSViewController::new(mtm);
    root_controller.setView(&root_view);
    root_controller.addChildViewController(&split);
    window.setContentViewController(Some(&root_controller));
    window.setContentSize(frame.size);
    window.makeFirstResponder(Some(&view));
    window.center();

    // The document thread wakes the main thread for each event it sends.
    let worker = Worker::spawn(move || dispatch2::DispatchQueue::main().exec_async(move || pump(id)));
    worker.send(Request::Open(path.clone()));
    let restore = places::place_of(&path);
    let defaults = NSUserDefaults::standardUserDefaults();
    let legacy_two = defaults.boolForKey(&ns("TwoPages"));
    let saved_view = defaults.stringForKey(&ns("ViewMode")).map(|s| s.to_string());
    let view_mode = ViewMode::from_saved(saved_view.as_deref(), legacy_two);
    let dark_pages = defaults.boolForKey(&ns("DarkPages"));
    let translate_to = defaults
        .stringForKey(&ns("TranslateTo"))
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "English".to_owned());
    let doc = Document {
        id,
        path,
        worker,
        window: window.clone(),
        _root: root_controller,
        root_view,
        split,
        _main: main_controller,
        toolbar,
        status_bar,
        status_msg: None,
        main,
        scroll,
        view,
        info: None,
        zoom: Zoom::FitWidth,
        layout: Layout::default(),
        images: HashMap::new(),
        pages_wanted: Vec::new(),
        thumbs_wanted: Vec::new(),
        sent: Vec::new(),
        shown: None,
        sidebar,
        find,
        search: Search::default(),
        restore,
        selection: Selection::default(),
        comments: Comments::default(),
        forms: Forms::default(),
        signing: Signing::default(),
        digital: Digital::default(),
        pages: Pages::default(),
        redact: Redact::default(),
        tools: Tools::default(),
        assistant,
        after_save: AfterSave::Nothing,
        view_mode,
        dark_pages,
        nav_back: Vec::new(),
        nav_forward: Vec::new(),
        translate_to,
        links: HashMap::new(),
        links_asked: HashSet::new(),
        last_recovery: None,
    };
    layout_chrome(&doc);
    sidebar::update_header(&doc);
    toolbar::sync(&doc);
    statusbar::sync(&doc);
    DOCUMENTS.with(|d| d.borrow_mut().insert(id, Rc::new(RefCell::new(doc))));
    DELEGATES.with(|d| d.borrow_mut().insert(id, delegate));
    window.makeKeyAndOrderFront(None);
}

pub(super) fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn closed(id: usize) {
    let doc = DOCUMENTS.with(|d| d.borrow_mut().remove(&id));
    let delegate = DELEGATES.with(|d| d.borrow_mut().remove(&id));
    sidebar::forget(id);
    if let (Some(doc), Some(delegate)) = (doc, delegate) {
        let (window, contents) = {
            let d = doc.borrow();
            sidebar::remember(&d);
            if let Some(place) = place(&d) {
                places::remember(place);
            }
            (d.window.clone(), d.sidebar.contents.clone())
        };
        window.setDelegate(None);
        // SAFETY: takes the delegate off the views that keep it (weakly) before it goes.
        unsafe {
            contents.setDataSource(None);
            contents.setDelegate(None);
        }
        find::detach(&doc.borrow().find);
        statusbar::detach(&doc.borrow().status_bar);
        assistant::detach(&doc.borrow().assistant);
        // SAFETY: removes this delegate from every notification it was added for.
        unsafe { NSNotificationCenter::defaultCenter().removeObserver(&delegate) };
        CLOSED.with(|c| c.borrow_mut().push((window, delegate)));
        // Dropping the document drops its worker, which ends the document thread.
    }
}

/// What the main thread does after taking an event from the document thread, once the document is no
/// longer borrowed (a dialog runs its own event loop).
enum After {
    Nothing,
    /// Saved, and the window was waiting to close.
    Close,
    /// A save failed: say why (and stop quitting).
    SaveFailed(String),
    Alert { title: String, text: String },
    Password { path: PathBuf, wrong: bool },
    Failed(String),
}

/// Takes the events the document thread has sent and acts on them.
fn pump(id: usize) {
    loop {
        let after = with(id, |d| {
            let Ok(event) = d.worker.events.try_recv() else { return None };
            Some(handle(d, event))
        })
        .flatten();
        match after {
            None => return,
            Some(After::Nothing) => {}
            Some(After::Password { path, wrong }) => ask_password(id, path, wrong),
            Some(After::Close) => {
                if let Some(window) = with(id, |d| d.window.clone()) {
                    window.close();
                }
                return;
            }
            Some(After::SaveFailed(text)) => {
                super::save_done(false);
                message("The document could not be saved", &text);
            }
            Some(After::Alert { title, text }) => redact::show_report(&title, &text),
            Some(After::Failed(text)) => {
                let (window, name) = match with(id, |d| (d.window.clone(), file_name(&d.path))) {
                    Some(w) => w,
                    None => return,
                };
                message(&format!("\u{201c}{name}\u{201d} could not be opened"), &text);
                window.performClose(None);
                return;
            }
        }
    }
}

fn handle(d: &mut Document, event: Event) -> After {
    match event {
        Event::Doc(info) => {
            if !info.title.is_empty() {
                d.window.setTitle(&ns(&info.title));
            }
            if d.info.as_ref().is_some_and(|old| old.generation != info.generation) {
                d.images.clear();
                d.sidebar.images.clear();
                d.links.clear();
                d.links_asked.clear();
                find::forget(d);
                edit::forget(d);
            }
            // Keep a crash-recovery copy up to date while a PDF has unsaved changes.
            if info.is_pdf {
                if !info.dirty {
                    crate::app::forget_recovery(&d.path);
                    d.last_recovery = None;
                } else if d.last_recovery.is_none_or(|t| t.elapsed() >= Duration::from_secs(10))
                    && let Some(target) = crate::app::prepare_recovery_copy(&d.path)
                {
                    d.worker.send(Request::WriteCopy { target });
                    d.last_recovery = Some(Instant::now());
                }
            }
            // The dot in the close button, and the file's own edited mark.
            d.window.setDocumentEdited(info.dirty);
            let first = d.info.is_none();
            d.info = Some(info);
            if let Some(zoom) = d.restore.as_ref().and_then(|p| p.zoom).filter(|_| first) {
                d.zoom = Zoom::Set(zoom.clamp(MIN_ZOOM, MAX_ZOOM));
            }
            relayout(d, None);
            sidebar::relayout(d);
            sidebar::update_header(d);
            pages::doc_updated(d, d.id);
            comments::opened(d);
            forms::opened(d);
            dsign::opened(d);
            assistant::edit_outcome(d, Ok(()));
            toolbar::sync(d);
            statusbar::sync(d);
            if first {
                // Back to the page it was left at, and to the top of Open Recent.
                if let Some(r) = d.restore.take().and_then(|p| d.layout.pages.get(p.page).copied()) {
                    d.view.scrollPoint(CGPoint { x: 0.0, y: (r.y - layout::GAP / 2.0).max(0.0) });
                }
                if let Some(place) = place(d) {
                    places::remember(place);
                }
            }
        }
        Event::Page { key, page } => {
            if d.pages_wanted.contains(&key) {
                if let Some(image) = cg_image(&page, d.dark_pages) {
                    d.images.insert(key.page, (key, image));
                }
                let r = d.layout.pages.get(key.page).copied();
                if let Some(r) = r {
                    let rect = CGRect { origin: CGPoint { x: r.x, y: r.y }, size: CGSize { width: r.w, height: r.h } };
                    d.view.setNeedsDisplayInRect(rect);
                }
            }
        }
        Event::Rendered { key, image } => {
            if d.thumbs_wanted.contains(&key) {
                if let Some(image) = cg_image_xrgb(&image) {
                    d.sidebar.images.insert(key.page, (key, image));
                }
                // Done: not to be asked for again, also when the sidebar closes before it draws again.
                d.thumbs_wanted.retain(|k| *k != key);
                if let Some(r) = d.sidebar.layout.pages.get(key.page) {
                    let rect = CGRect { origin: CGPoint { x: r.x, y: r.y }, size: CGSize { width: r.w, height: r.h } };
                    d.sidebar.thumbs.setNeedsDisplayInRect(rect);
                }
            }
        }
        Event::SearchResults { query, hits } => {
            if !assistant::search_done(d, &hits) {
                find::results(d, query, hits);
            }
        }
        Event::PagesText(result) => assistant::pages_text(d, result),
        Event::Selection { page, seq, selection } => edit::selected(d, page, seq, selection),
        Event::Annotations { list, .. } => comments::listed(d, list),
        Event::AnnotationAdded { page, xref } => comments::added(d, page, xref),
        Event::Fields { list, .. } => {
            forms::listed(d, list);
            statusbar::sync(d);
        }
        Event::FoundAll { query, hits } => redact::found(d, query, hits),
        Event::Redacted { path, report } => {
            let (title, text) = redact::done(d, path, report);
            return After::Alert { title, text };
        }
        Event::Signatures { list, .. } => {
            dsign::listed(d, list);
            statusbar::sync(d);
        }
        Event::Signed(path) => dsign::signed(d, path),
        Event::Saved(path) => {
            if path != d.path {
                // Save As: the window now shows the new file.
                d.window.setTitle(&ns(&file_name(&path)));
                d.window.setRepresentedURL(Some(&NSURL::fileURLWithPath(&ns(&path.to_string_lossy()))));
                d.path = path;
            }
            match std::mem::replace(&mut d.after_save, AfterSave::Nothing) {
                AfterSave::Nothing => {}
                AfterSave::Close => return After::Close,
                AfterSave::Quit => super::save_done(true),
            }
        }
        Event::Outline(items) => sidebar::set_contents(d, d.id, items),
        Event::Links { generation, page, links } => {
            if d.info.as_ref().is_some_and(|i| i.generation == generation) {
                d.links.insert(page, links);
            }
        }
        Event::RenderFailed { key, message } if !key.thumb => {
            let text = format!("This page could not be drawn: {message}");
            d.window.setSubtitle(&ns(&text));
            statusbar::set_message(d.id, text, true);
        }
        Event::PasswordNeeded { path, wrong } => return After::Password { path, wrong },
        // Before the document is open, an error means it could not be opened.
        Event::Error(text) if d.info.is_none() => return After::Failed(text),
        Event::Error(text) if d.after_save != AfterSave::Nothing => {
            d.after_save = AfterSave::Nothing;
            return After::SaveFailed(text);
        }
        Event::Error(text) => {
            assistant::edit_outcome(d, Err(&text));
            if !redact::error(d, &text) && !dsign::error(d, &text) {
                d.window.setSubtitle(&ns(&text));
                statusbar::set_message(d.id, text, true);
            }
        }
        _ => {}
    }
    After::Nothing
}

fn ask_password(id: usize, path: PathBuf, wrong: bool) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let Some(window) = with(id, |d| d.window.clone()) else { return };
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&ns(&format!("\u{201c}{}\u{201d} is protected with a password", file_name(&path))));
    alert.setInformativeText(&ns(if wrong { "That password does not fit. Try again." } else { "Type the password to open it." }));
    alert.addButtonWithTitle(&ns("Open"));
    alert.addButtonWithTitle(&ns("Cancel"));
    let field = NSSecureTextField::initWithFrame(NSSecureTextField::alloc(mtm), CGRect { origin: CGPoint::ZERO, size: CGSize { width: 260.0, height: 24.0 } });
    alert.setAccessoryView(Some(&field));
    alert.window().setInitialFirstResponder(Some(&field));
    if alert.runModal() == NSAlertFirstButtonReturn {
        let password = field.stringValue().to_string();
        with(id, |d| d.worker.send(Request::OpenWithPassword { path, password }));
    } else {
        window.performClose(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paging_stops_at_the_first_and_last_page() {
        assert_eq!(step_page(0, 3, Step::Previous), 0);
        assert_eq!(step_page(0, 3, Step::Next), 1);
        assert_eq!(step_page(2, 3, Step::Next), 2);
        assert_eq!(step_page(1, 3, Step::Last), 2);
        assert_eq!(step_page(2, 3, Step::First), 0);
        assert_eq!(step_page(0, 0, Step::Next), 0);
    }

    #[test]
    fn only_web_and_mail_links_are_allowed() {
        assert!(allowed_uri("https://rogehastudio.com"));
        assert!(allowed_uri("http://example.com"));
        assert!(allowed_uri("mailto:hello@example.com"));
        assert!(!allowed_uri("file:///Applications/Calculator.app"));
        assert!(!allowed_uri("javascript:alert(1)"));
    }
}
