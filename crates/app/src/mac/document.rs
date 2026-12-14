//! A document window: the page on a grey background, one page at a time, fitted to the window. The
//! document thread (`rogeha_core::Worker`) opens and draws the pages, as on Windows; its events reach the
//! main thread through the main dispatch queue.
//!
//! AppKit may draw a window while a dialog of it is open (the password question runs its own event loop),
//! so a document is never borrowed across a dialog, and drawing uses `try_borrow_mut`, as in Rogeha
//! Capture's editor.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAutoresizingMaskOptions, NSBackingStoreType, NSColor, NSEvent,
    NSGraphicsContext, NSRectFill, NSResponder, NSScreen, NSSecureTextField, NSView, NSWindow, NSWindowDelegate,
    NSWindowStyleMask,
};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGBitmapContextGetData, CGColorSpace, CGContext, CGImage,
    CGImageAlphaInfo, CGInterpolationQuality, kCGColorSpaceSRGB,
};
use objc2_foundation::{NSNotification, NSObject, NSObjectProtocol, NSURL};
use rogeha_core::{DocInfo, Event, PageRgb, RenderKey, Request, Worker};

use super::{message, ns};

/// Space around the page, in points.
const PAD: f64 = 16.0;

struct Document {
    path: PathBuf,
    worker: Worker,
    window: Retained<NSWindow>,
    view: Retained<PageView>,
    info: Option<DocInfo>,
    page: usize,
    /// The page on screen and the render it was drawn from.
    image: Option<(RenderKey, CFRetained<CGImage>)>,
    /// The render last asked for, so it is asked for once.
    wanted: Option<RenderKey>,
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
fn with<R>(id: usize, f: impl FnOnce(&mut Document) -> R) -> Option<R> {
    let rc = get(id)?;
    let mut d = rc.try_borrow_mut().ok()?;
    Some(f(&mut d))
}

pub(super) fn any_open() -> bool {
    DOCUMENTS.with(|d| !d.borrow().is_empty())
}

// ----- The page view -----

struct ViewIvars {
    id: usize,
}

define_class!(
    // SAFETY: NSView may be subclassed; nothing here needs Drop.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "RogehaReaderPageView"]
    #[ivars = ViewIvars]
    struct PageView;

    impl PageView {
        /// Top left origin, as the page's pixels.
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: CGRect) {
            draw(self);
        }

        /// A new size needs the page drawn again at the new scale.
        #[unsafe(method(setFrameSize:))]
        fn set_frame_size(&self, size: CGSize) {
            // SAFETY: NSView implements setFrameSize:.
            let _: () = unsafe { msg_send![super(self), setFrameSize: size] };
            self.setNeedsDisplay(true);
        }

        /// The window moved to a screen with another scale.
        #[unsafe(method(viewDidChangeBackingProperties))]
        fn did_change_backing(&self) {
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            // Key codes of the Mac keyboard: arrows, Page Up/Down, Home, End, Space.
            let step = match event.keyCode() {
                124 | 125 | 121 | 49 => Some(Step::Next),
                123 | 126 | 116 => Some(Step::Previous),
                115 => Some(Step::First),
                119 => Some(Step::Last),
                _ => None,
            };
            match step {
                Some(step) => go(self.ivars().id, step),
                // SAFETY: NSResponder implements keyDown: (it passes the key on, or beeps).
                None => unsafe { msg_send![super(self), keyDown: event] },
            }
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

#[derive(Clone, Copy)]
enum Step {
    Next,
    Previous,
    First,
    Last,
}

/// The page to show after `step` from `page`, in a document of `count` pages.
fn step_page(page: usize, count: usize, step: Step) -> usize {
    let last = count.saturating_sub(1);
    match step {
        Step::Next => (page + 1).min(last),
        Step::Previous => page.saturating_sub(1),
        Step::First => 0,
        Step::Last => last,
    }
}

fn go(id: usize, step: Step) {
    with(id, |d| {
        let Some(count) = d.info.as_ref().map(|i| i.page_sizes.len()) else { return };
        let page = step_page(d.page, count, step);
        if page != d.page {
            d.page = page;
            show_page_number(d);
            d.view.setNeedsDisplay(true);
        }
    });
}

/// Where a page of `page_pt` points goes in a view of `view_pt` points: its box, fitted inside the
/// padding and centred, and the points-to-points factor.
fn fit(page_pt: (f32, f32), view_pt: (f64, f64)) -> (CGRect, f64) {
    let (pw, ph) = (page_pt.0.max(1.0) as f64, page_pt.1.max(1.0) as f64);
    let (vw, vh) = ((view_pt.0 - 2.0 * PAD).max(1.0), (view_pt.1 - 2.0 * PAD).max(1.0));
    let k = (vw / pw).min(vh / ph);
    let (w, h) = (pw * k, ph * k);
    let origin = CGPoint { x: ((view_pt.0 - w) / 2.0).round(), y: ((view_pt.1 - h) / 2.0).round() };
    (CGRect { origin, size: CGSize { width: w, height: h } }, k)
}

fn draw(view: &PageView) {
    let bounds = view.bounds();
    // The grey around the page, as in Preview.
    NSColor::underPageBackgroundColor().set();
    NSRectFill(bounds);
    let scale = view.scale();
    let shown = with(view.ivars().id, |d| {
        let size = d.info.as_ref()?.page_sizes.get(d.page).copied()?;
        let (rect, k) = fit(size, (bounds.size.width, bounds.size.height));
        let generation = d.info.as_ref()?.generation;
        // Pixels on this screen per page point (1000 = one pixel per point).
        let key = RenderKey { page: d.page, scale_milli: (k * scale * 1000.0).round().max(1.0) as u32, generation, thumb: false };
        if d.image.as_ref().map(|(k, _)| *k) != Some(key) && d.wanted != Some(key) {
            d.wanted = Some(key);
            d.worker.send(Request::Want(vec![key]));
        }
        // The last picture of this page, even at another scale, until the new one is ready.
        let image = d.image.as_ref().filter(|(k, _)| k.page == d.page).map(|(_, image)| image.clone());
        Some((rect, image))
    })
    .flatten();
    let Some((rect, image)) = shown else { return };
    NSColor::whiteColor().set();
    NSRectFill(rect);
    let Some(image) = image else { return };
    let Some(ctx) = NSGraphicsContext::currentContext().map(|c| c.CGContext()) else { return };
    // The view is flipped: flip back around the page so the picture is drawn upright.
    CGContext::save_g_state(Some(&ctx));
    CGContext::set_interpolation_quality(Some(&ctx), CGInterpolationQuality::High);
    CGContext::translate_ctm(Some(&ctx), rect.origin.x, rect.origin.y + rect.size.height);
    CGContext::scale_ctm(Some(&ctx), 1.0, -1.0);
    let at = CGRect { origin: CGPoint::ZERO, size: rect.size };
    CGContext::draw_image(Some(&ctx), at, Some(&image));
    CGContext::restore_g_state(Some(&ctx));
}

/// A rendered page as a Core Graphics image (RGB, the fourth byte unused).
fn cg_image(page: &PageRgb) -> Option<CFRetained<CGImage>> {
    let (w, h) = (page.width, page.height);
    if w == 0 || h == 0 || page.rgb.len() < w * h * 3 {
        return None;
    }
    // SAFETY: the bitmap context allocates and owns its memory (w × h × 4 bytes, as asked), which is
    // written only within those bounds before the image is made from it.
    unsafe {
        let space = CGColorSpace::with_name(Some(kCGColorSpaceSRGB));
        let info = CGImageAlphaInfo::NoneSkipLast.0;
        let context = CGBitmapContextCreate(std::ptr::null_mut(), w, h, 8, w * 4, space.as_deref(), info)?;
        let data = CGBitmapContextGetData(Some(&context)) as *mut u8;
        if data.is_null() {
            return None;
        }
        let out = std::slice::from_raw_parts_mut(data, w * h * 4);
        for (to, from) in out.chunks_exact_mut(4).zip(page.rgb.chunks_exact(3)) {
            to[..3].copy_from_slice(from);
            to[3] = 255;
        }
        CGBitmapContextCreateImage(Some(&context))
    }
}

fn show_page_number(d: &Document) {
    let count = d.info.as_ref().map_or(0, |i| i.page_sizes.len());
    let text = if count == 0 { String::new() } else { format!("Page {} of {count}", d.page + 1) };
    d.window.setSubtitle(&ns(&text));
}

// ----- The window -----

struct DelegateIvars {
    id: usize,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; nothing here needs Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "RogehaReaderWindowDelegate"]
    #[ivars = DelegateIvars]
    struct WindowDelegate;

    unsafe impl NSObjectProtocol for WindowDelegate {}

    unsafe impl NSWindowDelegate for WindowDelegate {
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _notification: &NSNotification) {
            closed(self.ivars().id);
        }
    }
);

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
    // SAFETY: a new window, kept by the document and released only after it has closed.
    let window = unsafe {
        let w = NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(mtm), frame, style, NSBackingStoreType::Buffered, false);
        w.setReleasedWhenClosed(false);
        w
    };
    window.setContentMinSize(CGSize { width: 320.0, height: 240.0 });
    window.setTitle(&ns(&file_name(&path)));
    window.setRepresentedURL(Some(&NSURL::fileURLWithPath(&ns(&path.to_string_lossy()))));
    let delegate = WindowDelegate::new(mtm, id);
    window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    let view = PageView::new(mtm, id, frame);
    view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
    window.setContentView(Some(&view));
    window.makeFirstResponder(Some(&view));
    window.center();

    // The document thread wakes the main thread for each event it sends.
    let worker = Worker::spawn(move || dispatch2::DispatchQueue::main().exec_async(move || pump(id)));
    worker.send(Request::Open(path.clone()));
    let doc = Document { path, worker, window: window.clone(), view, info: None, page: 0, image: None, wanted: None };
    DOCUMENTS.with(|d| d.borrow_mut().insert(id, Rc::new(RefCell::new(doc))));
    DELEGATES.with(|d| d.borrow_mut().insert(id, delegate));
    window.makeKeyAndOrderFront(None);
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn closed(id: usize) {
    let doc = DOCUMENTS.with(|d| d.borrow_mut().remove(&id));
    let delegate = DELEGATES.with(|d| d.borrow_mut().remove(&id));
    if let (Some(doc), Some(delegate)) = (doc, delegate) {
        let window = doc.borrow().window.clone();
        window.setDelegate(None);
        CLOSED.with(|c| c.borrow_mut().push((window, delegate)));
        // Dropping the document drops its worker, which ends the document thread.
    }
}

/// What the main thread does after taking an event from the document thread, once the document is no
/// longer borrowed (a dialog runs its own event loop).
enum After {
    Nothing,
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
            d.page = d.page.min(info.page_sizes.len().saturating_sub(1));
            d.info = Some(info);
            show_page_number(d);
            d.view.setNeedsDisplay(true);
        }
        Event::Page { key, page } => {
            if d.wanted == Some(key) {
                if let Some(image) = cg_image(&page) {
                    d.image = Some((key, image));
                }
                d.view.setNeedsDisplay(true);
            }
        }
        Event::RenderFailed { message, .. } => d.window.setSubtitle(&ns(&format!("This page could not be drawn: {message}"))),
        Event::PasswordNeeded { path, wrong } => return After::Password { path, wrong },
        // Before the document is open, an error means it could not be opened.
        Event::Error(text) if d.info.is_none() => return After::Failed(text),
        Event::Error(text) => d.window.setSubtitle(&ns(&text)),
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
    fn a_page_is_fitted_and_centred_inside_the_padding() {
        // A4 portrait in a wide view: the height decides.
        let (rect, k) = fit((595.0, 842.0), (1000.0, 874.0));
        assert!((rect.size.height - 842.0).abs() < 0.01);
        assert!((k - 1.0).abs() < 1e-6);
        assert_eq!(rect.origin.y, PAD);
        assert_eq!(rect.origin.x, ((1000.0 - 595.0) / 2.0_f64).round());
    }
}
