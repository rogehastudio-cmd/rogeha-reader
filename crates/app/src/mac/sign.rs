//! Signing by hand, as in Preview's signatures: Tools > Sign… opens a sheet where a signature is drawn
//! with the mouse or trackpad, typed, or taken from a picture, or one saved before is chosen. It is then
//! placed on a page: a click puts it there, a drag moves it, the corner handle resizes it, and Apply
//! Signature (Return) stamps it into the page; Cancel (Escape) drops it.
//!
//! The signature is stamped by the document thread with the Windows reader's request
//! (`StampSignature`), so it is undone like any change and saved with the document. The previews are
//! drawn by the same engine code that stamps (`rogeha_core::render_signature`), so what is placed is
//! what the page gets. Saved signatures are shared with the egui window (`signatures.json` in the data
//! folder; `crate::app::saved_signatures`).
//!
//! This is a picture of a signature, not a digital signature with a certificate.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSBackingStoreType, NSBezierPath, NSBox, NSBoxType, NSTitlePosition, NSButton, NSColor, NSEvent, NSFont, NSImage, NSImageScaling, NSModalResponseOK,
    NSOpenPanel, NSResponder, NSSegmentSwitchTracking, NSSegmentedControl, NSStringDrawing, NSTextField, NSView, NSWindow,
    NSWindowStyleMask,
};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGContext, CGImage, CGInterpolationQuality};
use objc2_foundation::{NSArray, NSDictionary, NSObject, NSString};
use rogeha_core::{INK_BLACK, INK_BLUE, Request, SignatureArt, load_signature_image, render_signature};

use super::document::{self, Document, with};
use super::find::rect;
use super::ns;

/// The drawing pad, in points.
const PAD: (f64, f64) = (448.0, 150.0);
/// The sheet's width, and its height without and with saved signatures.
const WIDTH: f64 = 480.0;
const HEIGHT: f64 = 346.0;
const SAVED_HEIGHT: f64 = 104.0;
/// A new signature's width on the page, in page points (about 6 cm).
const DEFAULT_WIDTH: f32 = 170.0;
const MIN_WIDTH: f32 = 30.0;
/// The resize handle's size in the page view.
const HANDLE: f64 = 10.0;

/// What a signature looks like, its shape (width / height) and its ink.
#[derive(Clone)]
struct Sig {
    art: SignatureArt,
    aspect: f32,
    ink: [u8; 3],
}

impl Sig {
    /// Its picture, `width` pixels wide, drawn as it will be stamped.
    fn image(&self, width: usize) -> Option<CFRetained<CGImage>> {
        let (rgba, w, h) = render_signature(&self.art, self.aspect, self.ink, width).ok()?;
        document::rgba_image(w, h, &rgba)
    }

    /// Its picture on white paper, for the saved signatures' buttons (ink reads badly on a dark button).
    fn on_paper(&self, width: usize) -> Option<CFRetained<CGImage>> {
        let (mut rgba, w, h) = render_signature(&self.art, self.aspect, self.ink, width).ok()?;
        on_white(&mut rgba);
        document::rgba_image(w, h, &rgba)
    }
}

/// Premultiplied pixels laid over white.
fn on_white(rgba: &mut [u8]) {
    for px in rgba.chunks_exact_mut(4) {
        let paper = 255 - px[3];
        for c in &mut px[..3] {
            *c = c.saturating_add(paper);
        }
        px[3] = 255;
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Draw,
    Type,
    Picture,
}

/// Signing in one document window: the sheet, or a signature being placed.
#[derive(Default)]
pub(super) struct Signing {
    sheet: Option<Sheet>,
    placing: Option<Placement>,
}

/// The sheet where a signature is made or chosen.
struct Sheet {
    window: Retained<NSWindow>,
    mode: Mode,
    /// Pen strokes in pad points (top-left origin).
    strokes: Vec<Vec<(f64, f64)>>,
    picture: Option<Sig>,
    /// The picture file's bytes and extension, read again when "Remove the paper" changes.
    picture_source: Option<(Vec<u8>, String)>,
    /// The typed or picture signature as it will look.
    preview: Option<(Sig, CFRetained<CGImage>)>,
    saved: Vec<crate::app::SavedSignature>,
    pad: Retained<SignaturePad>,
    typed: Retained<NSTextField>,
    clear: Retained<NSButton>,
    choose: Retained<NSButton>,
    paper: Retained<NSButton>,
    ink_label: Retained<NSTextField>,
    ink: Retained<NSSegmentedControl>,
    remember: Retained<NSButton>,
    note: Retained<NSTextField>,
    place: Retained<NSButton>,
}

/// A signature on its way onto a page.
struct Placement {
    sig: Sig,
    image: Option<CFRetained<CGImage>>,
    /// The page and box (page points, top-left origin, as shown) once the page has been clicked.
    at: Option<(usize, (f32, f32, f32, f32))>,
    drag: Option<Drag>,
    /// Apply Signature and Cancel, under the box (in the page view once the box is on a page).
    bar: Retained<NSBox>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    /// Moving, held at this point of the box.
    Move((f32, f32)),
    Resize,
}

// ----- Boxes on the page (page points) -----

type Box = (f32, f32, f32, f32);

/// A new signature box `aspect` wide per 1 high, centred at `p` and inside a `w` × `h` page.
fn new_box(p: (f32, f32), aspect: f32, (w, h): (f32, f32)) -> Box {
    let bw = DEFAULT_WIDTH.min(w * 0.6);
    let bh = bw / aspect;
    keep_inside((p.0 - bw / 2.0, p.1 - bh / 2.0, p.0 + bw / 2.0, p.1 + bh / 2.0), (w, h))
}

/// `r` moved (and if need be shrunk) so it lies on a `w` × `h` page.
fn keep_inside(r: Box, (w, h): (f32, f32)) -> Box {
    let (bw, bh) = ((r.2 - r.0).min(w), (r.3 - r.1).min(h));
    let x = r.0.clamp(0.0, w - bw);
    let y = r.1.clamp(0.0, h - bh);
    (x, y, x + bw, y + bh)
}

/// `r` with its bottom-right corner dragged to `p`, keeping its shape and staying on the page.
fn resized(r: Box, p: (f32, f32), aspect: f32, (w, h): (f32, f32)) -> Box {
    let max_w = (w - r.0).min((h - r.1) * aspect);
    let bw = (p.0 - r.0).clamp(MIN_WIDTH.min(max_w), max_w);
    (r.0, r.1, r.0 + bw, r.1 + bw / aspect)
}

/// What a mouse-down at `p` does to the box `r` (if there is one), `handle` page points around its
/// corner counting as the handle.
fn grab(r: Option<Box>, p: (f32, f32), handle: f32) -> Option<Drag> {
    let r = r?;
    if (p.0 - r.2).abs() <= handle && (p.1 - r.3).abs() <= handle {
        Some(Drag::Resize)
    } else if p.0 >= r.0 && p.0 <= r.2 && p.1 >= r.1 && p.1 <= r.3 {
        Some(Drag::Move((p.0 - r.0, p.1 - r.1)))
    } else {
        None
    }
}

/// Drawn strokes in pad points as a signature: fitted to the ink's own box, with a little room for
/// the pen. `None` when nothing was drawn.
fn strokes_signature(strokes: &[Vec<(f64, f64)>], ink: [u8; 3]) -> Option<Sig> {
    let drawn: Vec<&Vec<(f64, f64)>> = strokes.iter().filter(|s| s.len() >= 2).collect();
    if drawn.is_empty() {
        return None;
    }
    let points = drawn.iter().flat_map(|s| s.iter());
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for &(x, y) in points {
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
    }
    let (w, h) = ((x1 - x0).max(24.0), (y1 - y0).max(12.0));
    let (x0, y0, w, h) = (x0 - w * 0.03, y0 - h * 0.03, w * 1.06, h * 1.06);
    let art = SignatureArt::Strokes(drawn.iter().map(|s| s.iter().map(|&(x, y)| (((x - x0) / w) as f32, ((y - y0) / h) as f32)).collect()).collect());
    Some(Sig { art, aspect: ((w / h) as f32).clamp(0.5, 12.0), ink })
}

/// The largest rectangle of shape `aspect` centred in `outer`.
fn fit_inside(outer: CGRect, aspect: f64) -> CGRect {
    let (w, h) = if outer.size.width / outer.size.height > aspect {
        (outer.size.height * aspect, outer.size.height)
    } else {
        (outer.size.width, outer.size.width / aspect)
    };
    rect(outer.origin.x + (outer.size.width - w) / 2.0, outer.origin.y + (outer.size.height - h) / 2.0, w, h)
}

// ----- The sheet -----

/// Tools > Sign…: the sheet for making or choosing a signature.
pub(super) fn show_sheet(id: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let Some(delegate) = document::delegate(id) else { return };
    if with(id, |d| d.signing.sheet.is_some()).unwrap_or(true) {
        return;
    }
    cancel_placing(id);
    super::forms::finish(id, true);
    super::comments::close_editor(id);
    with(id, |d| d.comments.note_tool = false);
    let saved = crate::app::saved_signatures();
    let sheet = build_sheet(mtm, id, &delegate, saved);
    let (window, parent) = (sheet.window.clone(), with(id, |d| d.window.clone()));
    with(id, |d| d.signing.sheet = Some(sheet));
    set_mode(id, Mode::Draw);
    if let Some(parent) = parent {
        parent.beginSheet_completionHandler(&window, None);
    }
}

fn label(text: &str, mtm: MainThreadMarker, frame: CGRect) -> Retained<NSTextField> {
    let label = NSTextField::labelWithString(&ns(text), mtm);
    label.setFrame(frame);
    label
}

fn build_sheet(mtm: MainThreadMarker, id: usize, delegate: &document::WindowDelegate, saved: Vec<crate::app::SavedSignature>) -> Sheet {
    let height = HEIGHT + if saved.is_empty() { 0.0 } else { SAVED_HEIGHT };
    // From the top: AppKit's y grows upwards.
    let top = |y: f64, h: f64| height - y - h;
    // SAFETY: a plain titled window; it is kept (not released when closed) while the document has it.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            rect(0.0, 0.0, WIDTH, height),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: the window is owned by `Sheet` and closed through it, never released by AppKit.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&ns("Sign"));
    let content = window.contentView().expect("a window has a content view");
    let target: &AnyObject = delegate;
    let button = |title: &str, action: objc2::runtime::Sel| {
        // SAFETY: the delegate has every sign…: action and outlives the sheet (both go with the window).
        unsafe { NSButton::buttonWithTitle_target_action(&ns(title), Some(target), Some(action), mtm) }
    };
    let checkbox = |title: &str, action: objc2::runtime::Sel| {
        // SAFETY: as above.
        unsafe { NSButton::checkboxWithTitle_target_action(&ns(title), Some(target), Some(action), mtm) }
    };

    // Draw, Type or Picture.
    let labels = NSArray::from_retained_slice(&[ns("Draw"), ns("Type"), ns("Picture")]);
    // SAFETY: as above.
    let modes = unsafe { NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(&labels, NSSegmentSwitchTracking::SelectOne, Some(target), Some(sel!(signMode:)), mtm) };
    modes.setSelectedSegment(0);
    let size = modes.frame().size;
    modes.setFrameOrigin(CGPoint { x: (WIDTH - size.width) / 2.0, y: top(14.0, size.height) });
    content.addSubview(&modes);

    // The row for the mode: Clear; the name; Choose Picture… and Remove the paper.
    let clear = button("Clear", sel!(signClear:));
    clear.sizeToFit();
    let w = clear.frame().size.width.max(72.0);
    clear.setFrame(rect(16.0, top(46.0, 24.0), w, 24.0));
    content.addSubview(&clear);
    let typed = NSTextField::initWithFrame(NSTextField::alloc(mtm), rect(16.0, top(48.0, 22.0), PAD.0, 22.0));
    typed.setPlaceholderString(Some(&ns("Your name")));
    // SAFETY: the delegate outlives the field (both go with the window); a delegate is not retained.
    unsafe { typed.setDelegate(Some(objc2::runtime::ProtocolObject::from_ref(delegate))) };
    content.addSubview(&typed);
    let choose = button("Choose Picture\u{2026}", sel!(signChoosePicture:));
    choose.sizeToFit();
    let w = choose.frame().size.width;
    choose.setFrame(rect(16.0, top(46.0, 24.0), w, 24.0));
    content.addSubview(&choose);
    let paper = checkbox("Remove the paper around the ink", sel!(signPaper:));
    paper.setState(1);
    paper.sizeToFit();
    let size = paper.frame().size;
    paper.setFrame(rect(16.0 + w + 16.0, top(48.0, size.height), size.width, size.height));
    content.addSubview(&paper);

    // The pad: drawn on, or showing the typed name or the picture.
    let pad = SignaturePad::new(mtm, id, rect(16.0, top(80.0, PAD.1), PAD.0, PAD.1));
    content.addSubview(&pad);

    // Ink and remembering.
    let ink_label = label("Ink:", mtm, rect(16.0, top(242.0, 18.0), 32.0, 18.0));
    content.addSubview(&ink_label);
    let inks = NSArray::from_retained_slice(&[ns("Blue"), ns("Black")]);
    // SAFETY: as above.
    let ink = unsafe { NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(&inks, NSSegmentSwitchTracking::SelectOne, Some(target), Some(sel!(signInk:)), mtm) };
    ink.setSelectedSegment(0);
    let size = ink.frame().size;
    ink.setFrameOrigin(CGPoint { x: 50.0, y: top(240.0, size.height) });
    content.addSubview(&ink);
    let remember = checkbox("Remember this signature on this Mac", sel!(signRemember:));
    remember.setState(1);
    remember.sizeToFit();
    let size = remember.frame().size;
    remember.setFrame(rect(WIDTH - 16.0 - size.width, top(242.0, size.height), size.width, size.height));
    remember.setToolTip(Some(&ns("Kept in the reader's data folder, not encrypted: anyone using your Mac account can use it.")));
    content.addSubview(&remember);

    let note = label("This adds a picture of your signature. It is not a digital signature with a certificate.", mtm, rect(16.0, top(272.0, 30.0), PAD.0, 30.0));
    note.setFont(Some(&NSFont::systemFontOfSize(11.0)));
    note.setTextColor(Some(&NSColor::secondaryLabelColor()));
    note.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByWordWrapping);
    content.addSubview(&note);

    // Signatures saved before: a click uses one.
    if !saved.is_empty() {
        content.addSubview(&label("Your signatures:", mtm, rect(16.0, top(306.0, 18.0), 200.0, 18.0)));
        let mut x = 16.0;
        for (i, (art, aspect, ink)) in saved.iter().enumerate() {
            let w = (44.0 * *aspect as f64).clamp(60.0, 140.0);
            if x + w > WIDTH - 16.0 {
                break;
            }
            let sig = Sig { art: art.clone(), aspect: *aspect, ink: *ink };
            // The title is not shown, but VoiceOver reads it.
            let use_it = button(&format!("Saved signature {}", i + 1), sel!(signUseSaved:));
            use_it.setImagePosition(objc2_app_kit::NSCellImagePosition::ImageOnly);
            use_it.setTag(i as isize);
            use_it.setBezelStyle(objc2_app_kit::NSBezelStyle::SmallSquare);
            if let Some(image) = sig.on_paper(360) {
                let picture = NSImage::initWithCGImage_size(NSImage::alloc(), &image, CGSize { width: w - 8.0, height: 36.0 });
                use_it.setImage(Some(&picture));
                use_it.setImageScaling(NSImageScaling::ScaleProportionallyDown);
            }
            use_it.setToolTip(Some(&ns("Place this signature")));
            use_it.setFrame(rect(x, top(328.0, 44.0), w, 44.0));
            content.addSubview(&use_it);
            let remove = button("Remove", sel!(signRemoveSaved:));
            remove.setTag(i as isize);
            remove.setControlSize(objc2_app_kit::NSControlSize::Small);
            remove.setFont(Some(&NSFont::systemFontOfSize(11.0)));
            remove.setFrame(rect(x, top(374.0, 20.0), w, 20.0));
            content.addSubview(&remove);
            x += w + 8.0;
        }
    }

    // Cancel and Place on Page.
    let place = button("Place on Page", sel!(signPlace:));
    place.setKeyEquivalent(&ns("\r"));
    place.sizeToFit();
    let pw = place.frame().size.width.max(110.0);
    place.setFrame(rect(WIDTH - 16.0 - pw, 14.0, pw, 28.0));
    content.addSubview(&place);
    let cancel = button("Cancel", sel!(signCancel:));
    cancel.setKeyEquivalent(&ns("\u{1b}"));
    cancel.sizeToFit();
    let cw = cancel.frame().size.width.max(82.0);
    cancel.setFrame(rect(WIDTH - 16.0 - pw - 12.0 - cw, 14.0, cw, 28.0));
    content.addSubview(&cancel);

    Sheet {
        window,
        mode: Mode::Draw,
        strokes: Vec::new(),
        picture: None,
        picture_source: None,
        preview: None,
        saved,
        pad,
        typed,
        clear,
        choose,
        paper,
        ink_label,
        ink,
        remember,
        note,
        place,
    }
}

fn ink(sheet: &Sheet) -> [u8; 3] {
    if sheet.ink.selectedSegment() == 1 { INK_BLACK } else { INK_BLUE }
}

/// The signature made in the sheet so far, if there is one.
fn current(sheet: &Sheet) -> Option<Sig> {
    match sheet.mode {
        Mode::Draw => strokes_signature(&sheet.strokes, ink(sheet)),
        Mode::Type => {
            let art = SignatureArt::Text(sheet.typed.stringValue().to_string().trim().to_owned());
            (!art.is_empty()).then(|| Sig { aspect: art.aspect(), art, ink: ink(sheet) })
        }
        Mode::Picture => sheet.picture.clone(),
    }
}

/// The typed name or the picture changed: draws its preview again, and Place on Page follows.
fn refresh(sheet: &mut Sheet) {
    sheet.preview = match sheet.mode {
        Mode::Draw => None,
        _ => current(sheet).and_then(|sig| Some((sig.clone(), sig.image(900)?))),
    };
    sheet.place.setEnabled(current(sheet).is_some());
    sheet.pad.setNeedsDisplay(true);
}

/// Draw, Type or Picture: shows that mode's controls.
fn set_mode(id: usize, mode: Mode) {
    let focus = with(id, |d| {
        let sheet = d.signing.sheet.as_mut()?;
        sheet.mode = mode;
        sheet.clear.setHidden(mode != Mode::Draw);
        sheet.typed.setHidden(mode != Mode::Type);
        sheet.choose.setHidden(mode != Mode::Picture);
        sheet.paper.setHidden(mode != Mode::Picture);
        // Pictures keep their own colours.
        sheet.ink.setHidden(mode == Mode::Picture);
        sheet.ink_label.setHidden(mode == Mode::Picture);
        refresh(sheet);
        Some((sheet.window.clone(), (mode == Mode::Type).then(|| sheet.typed.clone())))
    })
    .flatten();
    if let Some((window, Some(field))) = focus {
        window.makeFirstResponder(Some(&field));
    }
}

pub(super) fn mode_changed(id: usize, control: &NSSegmentedControl) {
    let mode = match control.selectedSegment() {
        1 => Mode::Type,
        2 => Mode::Picture,
        _ => Mode::Draw,
    };
    set_mode(id, mode);
}

pub(super) fn ink_changed(id: usize) {
    with(id, |d| {
        if let Some(sheet) = d.signing.sheet.as_mut() {
            refresh(sheet);
        }
    });
}

/// The name typed into the sheet changed.
pub(super) fn text_changed(id: usize, control: &AnyObject) {
    with(id, |d| {
        if let Some(sheet) = d.signing.sheet.as_mut()
            && std::ptr::eq(Retained::as_ptr(&sheet.typed).cast::<AnyObject>(), control)
        {
            refresh(sheet);
        }
    });
}

pub(super) fn clear(id: usize) {
    with(id, |d| {
        if let Some(sheet) = d.signing.sheet.as_mut() {
            sheet.strokes.clear();
            refresh(sheet);
        }
    });
}

/// Choose Picture…: a photo or scan of a signature on white paper.
pub(super) fn choose_picture(id: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseDirectories(false);
    panel.setAllowsMultipleSelection(false);
    panel.setMessage(Some(&ns("Choose a picture of your signature on white paper")));
    // Starts in the document's folder.
    if let Some(folder) = with(id, |d| d.path.parent().map(|p| p.to_path_buf())).flatten() {
        panel.setDirectoryURL(Some(&objc2_foundation::NSURL::fileURLWithPath(&ns(&folder.to_string_lossy()))));
    }
    let types: Vec<Retained<NSString>> = ["png", "jpg", "jpeg", "bmp", "gif", "tif", "tiff", "webp", "heic"].iter().map(|e| ns(e)).collect();
    #[allow(deprecated)]
    panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&types)));
    if panel.runModal() != NSModalResponseOK {
        return;
    }
    let Some(path) = panel.URL().and_then(|u| u.path()).map(|p| std::path::PathBuf::from(p.to_string())) else { return };
    let read = std::fs::read(&path).map_err(|e| format!("The picture could not be read: {e}"));
    with(id, |d| {
        let Some(sheet) = d.signing.sheet.as_mut() else { return };
        match read {
            Ok(bytes) => {
                let extension = path.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_else(|| "png".into());
                sheet.picture_source = Some((bytes, extension));
                load_picture(sheet);
            }
            Err(e) => sheet.note.setStringValue(&ns(&e)),
        }
    });
}

/// Remove the paper around the ink: the picture is read again.
pub(super) fn paper_changed(id: usize) {
    with(id, |d| {
        if let Some(sheet) = d.signing.sheet.as_mut() {
            load_picture(sheet);
        }
    });
}

fn load_picture(sheet: &mut Sheet) {
    let Some((bytes, extension)) = &sheet.picture_source else { return };
    match load_signature_image(bytes, extension, sheet.paper.state() == 1) {
        Ok(art) => {
            sheet.picture = Some(Sig { aspect: art.aspect(), art, ink: INK_BLACK });
            sheet.note.setStringValue(&ns("This adds a picture of your signature. It is not a digital signature with a certificate."));
        }
        Err(e) => {
            sheet.picture = None;
            sheet.note.setStringValue(&ns(&format!("This picture cannot be used: {e}")));
        }
    }
    refresh(sheet);
}

/// Place on Page: the sheet closes (the signature is remembered, if asked) and placing starts.
pub(super) fn place(id: usize) {
    let made = with(id, |d| {
        let sheet = d.signing.sheet.as_ref()?;
        Some((current(sheet)?, sheet.remember.state() == 1))
    })
    .flatten();
    let Some((sig, remember)) = made else { return };
    if remember && let Err(e) = crate::app::remember_saved_signature((sig.art.clone(), sig.aspect, sig.ink)) {
        with(id, |d| d.window.setSubtitle(&ns(&format!("The signature could not be remembered: {e}"))));
    }
    close_sheet(id);
    start_placing(id, sig);
}

/// A saved signature's button: places it.
pub(super) fn use_saved(id: usize, index: isize) {
    let sig = with(id, |d| {
        let (art, aspect, ink) = d.signing.sheet.as_ref()?.saved.get(usize::try_from(index).ok()?)?.clone();
        Some(Sig { art, aspect, ink })
    })
    .flatten();
    if let Some(sig) = sig {
        close_sheet(id);
        start_placing(id, sig);
    }
}

/// A saved signature's Remove: forgets it, and the sheet shows the rest.
pub(super) fn remove_saved(id: usize, index: isize) {
    let art = with(id, |d| d.signing.sheet.as_ref()?.saved.get(usize::try_from(index).ok()?).map(|s| s.0.clone())).flatten();
    let Some(art) = art else { return };
    let _ = crate::app::forget_saved_signature(&art);
    close_sheet(id);
    show_sheet(id);
}

/// Cancel, or the sheet's work is done: it goes.
pub(super) fn close_sheet(id: usize) {
    let windows = with(id, |d| d.signing.sheet.take().map(|s| (d.window.clone(), s.window))).flatten();
    if let Some((parent, sheet)) = windows {
        parent.endSheet(&sheet);
        sheet.orderOut(None);
    }
}

pub(super) fn is_active(d: &Document) -> bool {
    d.signing.sheet.is_some() || d.signing.placing.is_some()
}

pub(super) fn can_sign(id: usize) -> bool {
    with(id, |d| d.info.as_ref().is_some_and(|i| i.is_pdf) && d.signing.sheet.is_none()).unwrap_or(false)
}

// ----- The pad -----

pub(super) struct PadIvars {
    id: usize,
}

define_class!(
    // SAFETY: NSView may be subclassed; nothing here needs Drop.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "RogehaReaderSignaturePad"]
    #[ivars = PadIvars]
    pub(super) struct SignaturePad;

    impl SignaturePad {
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
            draw_pad(self);
        }

        /// A new stroke starts where the pen goes down.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            pen(self, event, true);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            pen(self, event, false);
        }

        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            self.addCursorRect_cursor(self.bounds(), &objc2_app_kit::NSCursor::crosshairCursor());
        }
    }
);

impl SignaturePad {
    fn new(mtm: MainThreadMarker, id: usize, frame: CGRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(PadIvars { id });
        // SAFETY: NSView's designated initialiser.
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

fn pen(pad: &SignaturePad, event: &NSEvent, start: bool) {
    let at = pad.convertPoint_fromView(event.locationInWindow(), None);
    let p = (at.x.clamp(0.0, PAD.0), at.y.clamp(0.0, PAD.1));
    with(pad.ivars().id, |d| {
        let Some(sheet) = d.signing.sheet.as_mut().filter(|s| s.mode == Mode::Draw) else { return };
        if start {
            sheet.strokes.push(vec![p]);
        } else if let Some(stroke) = sheet.strokes.last_mut()
            && stroke.last().is_none_or(|l| (l.0 - p.0).hypot(l.1 - p.1) > 1.0)
        {
            stroke.push(p);
        }
        sheet.place.setEnabled(current(sheet).is_some());
        sheet.pad.setNeedsDisplay(true);
    });
}

fn draw_pad(pad: &SignaturePad) {
    let bounds = pad.bounds();
    // Paper, whatever the Mac's appearance.
    NSColor::whiteColor().set();
    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bounds, 6.0, 6.0).fill();
    NSColor::separatorColor().set();
    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect(0.5, 0.5, bounds.size.width - 1.0, bounds.size.height - 1.0), 6.0, 6.0).stroke();
    let what = with(pad.ivars().id, |d| {
        let sheet = d.signing.sheet.as_ref()?;
        Some((sheet.mode, sheet.strokes.clone(), sheet.preview.as_ref().map(|(s, i)| (s.aspect, i.clone())), ink(sheet)))
    })
    .flatten();
    let Some((mode, strokes, preview, ink)) = what else { return };
    let hint = |text: &str| {
        let font = NSFont::systemFontOfSize(13.0);
        let colour = NSColor::colorWithSRGBRed_green_blue_alpha(0.55, 0.55, 0.55, 1.0);
        // SAFETY: the keys are AppKit's own attribute names, with values of the kinds they take.
        let attrs = unsafe {
            NSDictionary::<NSString, AnyObject>::from_slices(
                &[objc2_app_kit::NSFontAttributeName, objc2_app_kit::NSForegroundColorAttributeName],
                &[&*font as &AnyObject, &*colour as &AnyObject],
            )
        };
        let text = ns(text);
        // SAFETY: the attributes are of the kinds AppKit's string drawing takes (above).
        unsafe {
            let size = text.sizeWithAttributes(Some(&attrs));
            text.drawAtPoint_withAttributes(CGPoint { x: (bounds.size.width - size.width) / 2.0, y: (bounds.size.height - size.height) / 2.0 }, Some(&attrs));
        }
    };
    match mode {
        Mode::Draw => {
            // A line to sign on.
            NSColor::colorWithSRGBRed_green_blue_alpha(0.8, 0.8, 0.8, 1.0).set();
            let y = (bounds.size.height * 0.72).round() + 0.5;
            let line = NSBezierPath::bezierPath();
            line.moveToPoint(CGPoint { x: 20.0, y });
            line.lineToPoint(CGPoint { x: bounds.size.width - 20.0, y });
            line.stroke();
            if strokes.is_empty() {
                hint("Sign here with the trackpad or the mouse");
            }
            NSColor::colorWithSRGBRed_green_blue_alpha(ink[0] as f64 / 255.0, ink[1] as f64 / 255.0, ink[2] as f64 / 255.0, 1.0).set();
            for stroke in strokes.iter().filter(|s| s.len() >= 2) {
                let path = NSBezierPath::bezierPath();
                path.setLineWidth(2.2);
                path.setLineCapStyle(objc2_app_kit::NSLineCapStyle::Round);
                path.setLineJoinStyle(objc2_app_kit::NSLineJoinStyle::Round);
                path.moveToPoint(CGPoint { x: stroke[0].0, y: stroke[0].1 });
                for p in &stroke[1..] {
                    path.lineToPoint(CGPoint { x: p.0, y: p.1 });
                }
                path.stroke();
            }
        }
        Mode::Type | Mode::Picture => match preview {
            Some((aspect, image)) => {
                let inner = rect(12.0, 12.0, bounds.size.width - 24.0, bounds.size.height - 24.0);
                draw_image(&image, fit_inside(inner, aspect as f64));
            }
            None if mode == Mode::Type => hint("Type your name above"),
            None => hint("A photo or scan of your signature on white paper"),
        },
    }
}

/// Draws `image` upright into `r` of a flipped view.
fn draw_image(image: &CGImage, r: CGRect) {
    let Some(ctx) = objc2_app_kit::NSGraphicsContext::currentContext().map(|c| c.CGContext()) else { return };
    CGContext::save_g_state(Some(&ctx));
    CGContext::set_interpolation_quality(Some(&ctx), CGInterpolationQuality::High);
    CGContext::translate_ctm(Some(&ctx), r.origin.x, r.origin.y + r.size.height);
    CGContext::scale_ctm(Some(&ctx), 1.0, -1.0);
    CGContext::draw_image(Some(&ctx), CGRect { origin: CGPoint::ZERO, size: r.size }, Some(image));
    CGContext::restore_g_state(Some(&ctx));
}

// ----- Placing on a page -----

fn start_placing(id: usize, sig: Sig) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let Some(delegate) = document::delegate(id) else { return };
    let target: &AnyObject = &delegate;
    // Apply Signature and Cancel, on a small panel of their own under the box once it is on a page.
    let bar = NSBox::initWithFrame(NSBox::alloc(mtm), rect(0.0, 0.0, 250.0, 40.0));
    bar.setBoxType(NSBoxType::Custom);
    bar.setTitlePosition(NSTitlePosition::NoTitle);
    bar.setFillColor(&NSColor::windowBackgroundColor());
    bar.setBorderColor(&NSColor::separatorColor());
    bar.setBorderWidth(1.0);
    bar.setCornerRadius(8.0);
    bar.setContentViewMargins(CGSize { width: 0.0, height: 0.0 });
    // SAFETY: the delegate has both actions and outlives the buttons (they go with the window).
    let apply = unsafe { NSButton::buttonWithTitle_target_action(&ns("Apply Signature"), Some(target), Some(sel!(signApply:)), mtm) };
    apply.sizeToFit();
    let aw = apply.frame().size.width;
    // SAFETY: as above.
    let cancel = unsafe { NSButton::buttonWithTitle_target_action(&ns("Cancel"), Some(target), Some(sel!(signCancelPlacing:)), mtm) };
    cancel.sizeToFit();
    let cw = cancel.frame().size.width.max(72.0);
    apply.setFrame(rect(6.0, 6.0, aw, 28.0));
    cancel.setFrame(rect(6.0 + aw + 8.0, 6.0, cw, 28.0));
    bar.setFrameSize(CGSize { width: aw + cw + 20.0, height: 40.0 });
    if let Some(inside) = bar.contentView() {
        inside.addSubview(&apply);
        inside.addSubview(&cancel);
    }
    let image = sig.image(900);
    let view = with(id, |d| {
        d.selection.current = None;
        d.signing.placing = Some(Placement { sig, image, at: None, drag: None, bar });
        d.window.setSubtitle(&ns("Click on the page where the signature goes"));
        d.view.setNeedsDisplay(true);
        (d.window.clone(), d.view.clone())
    });
    if let Some((window, view)) = view {
        window.invalidateCursorRectsForView(&view);
        window.makeFirstResponder(Some(&view));
    }
}

pub(super) fn placing(id: usize) -> bool {
    with(id, |d| d.signing.placing.is_some()).unwrap_or(false)
}

/// The box in the page view.
fn view_box(d: &Document, page: usize, (x0, y0, x1, y1): Box) -> Option<CGRect> {
    let r = d.layout.pages.get(page)?;
    let z = d.layout.zoom;
    Some(rect(r.x + x0 as f64 * z, r.y + y0 as f64 * z, (x1 - x0) as f64 * z, (y1 - y0) as f64 * z))
}

/// The page's size in points.
fn page_size(d: &Document, page: usize) -> Option<(f32, f32)> {
    d.info.as_ref()?.page_sizes.get(page).copied()
}

/// The point `at` of the page view on page `page`, in page points.
fn page_point(d: &Document, page: usize, at: CGPoint) -> Option<(f32, f32)> {
    let r = d.layout.pages.get(page)?;
    let z = d.layout.zoom;
    Some((((at.x - r.x) / z) as f32, ((at.y - r.y) / z) as f32))
}

/// The mouse went down on the page view while a signature is being placed. Returns whether it was
/// (the text is not selected then).
pub(super) fn mouse_down(id: usize, at: CGPoint) -> bool {
    with(id, |d| {
        let page = d.layout.page_at(at.y);
        let on_page = d.layout.pages.get(page).is_some_and(|r| at.y >= r.y && at.y <= r.bottom() && at.x >= r.x && at.x <= r.x + r.w);
        let zoom = d.layout.zoom as f32;
        let p = page_point(d, page, at);
        let size = page_size(d, page);
        let Some(placing) = d.signing.placing.as_mut() else { return false };
        let here = placing.at.filter(|(p, _)| *p == page).map(|(_, r)| r);
        let (Some(p), Some(size)) = (p, size) else { return true };
        placing.drag = match grab(here, p, (HANDLE as f32 + 4.0) / zoom) {
            Some(drag) => Some(drag),
            None if on_page => {
                // Somewhere new: the box goes there, held at its middle.
                let r = new_box(p, placing.sig.aspect, size);
                placing.at = Some((page, r));
                Some(Drag::Move(((r.2 - r.0) / 2.0, (r.3 - r.1) / 2.0)))
            }
            None => None,
        };
        moved(d);
        true
    })
    .unwrap_or(false)
}

pub(super) fn mouse_dragged(id: usize, at: CGPoint) -> bool {
    with(id, |d| {
        let Some((page, r, drag, aspect)) = d.signing.placing.as_ref().and_then(|p| Some((p.at?.0, p.at?.1, p.drag?, p.sig.aspect))) else {
            return d.signing.placing.is_some();
        };
        let (Some(p), Some(size)) = (page_point(d, page, at), page_size(d, page)) else { return true };
        let r = match drag {
            Drag::Move(held) => keep_inside((p.0 - held.0, p.1 - held.1, p.0 - held.0 + (r.2 - r.0), p.1 - held.1 + (r.3 - r.1)), size),
            Drag::Resize => resized(r, p, aspect, size),
        };
        if let Some(placing) = d.signing.placing.as_mut() {
            placing.at = Some((page, r));
        }
        moved(d);
        true
    })
    .unwrap_or(false)
}

pub(super) fn mouse_up(id: usize) -> bool {
    with(id, |d| {
        let Some(placing) = d.signing.placing.as_mut() else { return false };
        placing.drag = None;
        true
    })
    .unwrap_or(false)
}

/// The box moved (or the page was laid out again): the bar follows under it, and the page is drawn
/// again.
fn moved(d: &Document) {
    let Some(placing) = &d.signing.placing else { return };
    let Some(r) = placing.at.and_then(|(page, r)| view_box(d, page, r)) else { return };
    let size = placing.bar.frame().size;
    let visible = d.view.visibleRect();
    let x = (r.origin.x + r.size.width / 2.0 - size.width / 2.0).clamp(visible.origin.x + 8.0, (visible.origin.x + visible.size.width - size.width - 8.0).max(visible.origin.x));
    let y = (r.origin.y + r.size.height + 10.0).min(visible.origin.y + visible.size.height - size.height - 8.0);
    placing.bar.setFrameOrigin(CGPoint { x, y });
    // SAFETY: only asked whether it has one; the view it would return is not kept.
    if unsafe { placing.bar.superview() }.is_none() {
        d.view.addSubview(&placing.bar);
    }
    d.view.setNeedsDisplay(true);
}

/// The page was laid out again.
pub(super) fn relayout(d: &Document) {
    moved(d);
}

/// The signature being placed on `page`: its picture and box, and the handle.
pub(super) fn preview(d: &Document, page: usize) -> Option<(Option<CFRetained<CGImage>>, CGRect)> {
    let placing = d.signing.placing.as_ref()?;
    let (p, r) = placing.at?;
    if p != page {
        return None;
    }
    Some((placing.image.clone(), view_box(d, page, r)?))
}

/// Draws the signature being placed, its frame and its resize handle.
pub(super) fn draw_preview(image: Option<&CGImage>, r: CGRect) {
    if let Some(image) = image {
        draw_image(image, r);
    }
    NSColor::controlAccentColor().set();
    let frame = NSBezierPath::bezierPathWithRect(rect(r.origin.x - 0.5, r.origin.y - 0.5, r.size.width + 1.0, r.size.height + 1.0));
    frame.setLineWidth(1.0);
    frame.stroke();
    let corner = rect(r.origin.x + r.size.width - HANDLE / 2.0, r.origin.y + r.size.height - HANDLE / 2.0, HANDLE, HANDLE);
    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(corner, 2.0, 2.0).fill();
}

/// Apply Signature (Return): stamps it into the page.
pub(super) fn apply(id: usize) -> bool {
    let done = with(id, |d| {
        let placing = d.signing.placing.take()?;
        placing.bar.removeFromSuperview();
        if let Some((page, rect)) = placing.at {
            d.worker.send(Request::StampSignature { page, rect, art: placing.sig.art, ink: placing.sig.ink });
        }
        // The page number comes back in the subtitle.
        d.shown = None;
        document::show_page_number(d);
        d.view.setNeedsDisplay(true);
        Some((d.window.clone(), d.view.clone()))
    })
    .flatten();
    if let Some((window, view)) = &done {
        window.invalidateCursorRectsForView(view);
    }
    done.is_some()
}

/// Cancel (Escape): the signature is not placed. Returns whether one was being placed.
pub(super) fn cancel_placing(id: usize) -> bool {
    let done = with(id, |d| {
        let placing = d.signing.placing.take()?;
        placing.bar.removeFromSuperview();
        // The page number comes back in the subtitle.
        d.shown = None;
        document::show_page_number(d);
        d.view.setNeedsDisplay(true);
        Some((d.window.clone(), d.view.clone()))
    })
    .flatten();
    if let Some((window, view)) = &done {
        window.invalidateCursorRectsForView(view);
    }
    done.is_some()
}

/// The window is closing: the sheet goes with it.
pub(super) fn closing(id: usize) {
    close_sheet(id);
    cancel_placing(id);
}

#[cfg(test)]
mod tests {
    use super::*;

    const A4: (f32, f32) = (595.0, 842.0);

    #[test]
    fn a_new_box_is_centred_where_clicked_and_stays_on_the_page() {
        let r = new_box((300.0, 400.0), 3.4, A4);
        assert_eq!(r, (215.0, 375.0, 385.0, 425.0));
        let r = new_box((590.0, 840.0), 3.4, A4);
        assert_eq!((r.2, r.3), A4);
        assert_eq!(r.2 - r.0, 170.0);
    }

    #[test]
    fn a_box_is_moved_back_onto_the_page() {
        assert_eq!(keep_inside((-20.0, 10.0, 150.0, 60.0), A4), (0.0, 10.0, 170.0, 60.0));
        assert_eq!(keep_inside((500.0, 820.0, 670.0, 870.0), A4), (425.0, 792.0, 595.0, 842.0));
    }

    #[test]
    fn resizing_keeps_the_shape_and_the_page() {
        let r = (100.0, 100.0, 270.0, 150.0);
        let bigger = resized(r, (440.0, 999.0), 3.4, A4);
        assert_eq!(bigger.2, 440.0);
        assert!((bigger.3 - (100.0 + 340.0 / 3.4)).abs() < 1e-3);
        assert_eq!(resized(r, (101.0, 101.0), 3.4, A4).2, 130.0, "no smaller than the least width");
        assert_eq!(resized(r, (9999.0, 101.0), 3.4, A4).2, 595.0, "no wider than the page");
    }

    #[test]
    fn a_press_on_the_corner_resizes_and_inside_moves() {
        let r = Some((100.0, 100.0, 270.0, 150.0));
        assert_eq!(grab(r, (271.0, 151.0), 4.0), Some(Drag::Resize));
        assert_eq!(grab(r, (110.0, 120.0), 4.0), Some(Drag::Move((10.0, 20.0))));
        assert_eq!(grab(r, (50.0, 50.0), 4.0), None);
        assert_eq!(grab(None, (110.0, 120.0), 4.0), None);
    }

    #[test]
    fn drawn_strokes_fit_their_own_box() {
        assert!(strokes_signature(&[vec![(5.0, 5.0)]], INK_BLUE).is_none(), "a dot is not a signature");
        let sig = strokes_signature(&[vec![(100.0, 50.0), (300.0, 100.0)]], INK_BLUE).unwrap();
        let SignatureArt::Strokes(strokes) = &sig.art else { panic!() };
        let (a, b) = (strokes[0][0], strokes[0][1]);
        assert!(a.0 > 0.0 && a.0 < 0.05 && b.0 > 0.95 && b.0 < 1.0, "{a:?} {b:?}");
        assert!((sig.aspect - 4.0).abs() < 1e-3);
    }

    #[test]
    fn saved_signatures_are_shown_on_white() {
        let mut px = vec![0, 0, 0, 0, 20, 40, 60, 255, 10, 10, 10, 128];
        on_white(&mut px);
        assert_eq!(px, vec![255, 255, 255, 255, 20, 40, 60, 255, 137, 137, 137, 255]);
    }

    #[test]
    fn previews_keep_their_shape() {
        let r = fit_inside(rect(0.0, 0.0, 400.0, 100.0), 2.0);
        assert_eq!((r.origin.x, r.size.width, r.size.height), (100.0, 200.0, 100.0));
    }
}
