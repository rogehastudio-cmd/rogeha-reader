//! Digital (certificate) signatures in the Mac app: checking the signatures in an open PDF, showing
//! them in plain words (`Tools > Signatures…`), signing with a `.p12` / `.pfx` certificate or creating
//! a self-signed one (`Tools > Sign with Certificate…`), and warning before saving changes into a
//! signed document.
//!
//! Passwords are typed by the user, used once and never stored.

use std::path::{Path, PathBuf};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSApplication, NSAutoresizingMaskOptions, NSBackingStoreType, NSBox, NSBoxType,
    NSButton, NSColor, NSFont, NSLineBreakMode, NSModalResponseOK, NSOpenPanel, NSResponder, NSSavePanel, NSScrollView,
    NSSecureTextField, NSTextField, NSView, NSWindow, NSWindowStyleMask,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSArray, NSObject, NSURL};
use rogeha_core::{Identity, Request, SignOptions, SignatureInfo, SignatureStatus, format_time};

use super::document::{self, Document, file_name, with};
use super::find::rect;
use super::ns;

const SIGN_WIDTH: f64 = 480.0;
const SIGN_HEIGHT: f64 = 320.0;
const LIST_WIDTH: f64 = 460.0;
const LIST_HEIGHT: f64 = 360.0;

/// Digital signature state kept per document window.
#[derive(Default)]
pub(super) struct Digital {
    pub(super) list: Vec<SignatureInfo>,
    requested: bool,
    pub(super) busy: bool,
    creating: bool,
    certificate: Option<PathBuf>,
    sign_sheet: Option<SignSheet>,
    list_sheet: Option<Retained<NSWindow>>,
}

struct SignSheet {
    window: Retained<NSWindow>,
    showing_create: bool,
    // Sign view
    sign_view: Retained<NSView>,
    cert_label: Retained<NSTextField>,
    choose_btn: Retained<NSButton>,
    password: Retained<NSSecureTextField>,
    reason: Retained<NSTextField>,
    location: Retained<NSTextField>,
    sign_msg: Retained<NSTextField>,
    create_open_btn: Retained<NSButton>,
    sign_cancel_btn: Retained<NSButton>,
    sign_btn: Retained<NSButton>,
    // Create view
    create_view: Retained<NSView>,
    new_name: Retained<NSTextField>,
    new_org: Retained<NSTextField>,
    new_password: Retained<NSSecureTextField>,
    new_password_again: Retained<NSSecureTextField>,
    create_msg: Retained<NSTextField>,
    back_btn: Retained<NSButton>,
    create_btn: Retained<NSButton>,
}

define_class!(
    // SAFETY: NSView may be subclassed; nothing here needs Drop.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "RogehaReaderFlippedView"]
    struct FlippedView;

    impl FlippedView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

impl FlippedView {
    fn new(mtm: MainThreadMarker, frame: CGRect) -> Retained<Self> {
        // SAFETY: NSView's designated initialiser.
        unsafe { msg_send![Self::alloc(mtm), initWithFrame: frame] }
    }
}

// ----- Pure helpers (unit-tested) -----

/// Something was added to the file after its last signature: no signature covers the whole file.
pub(super) fn changed_after_signing(list: &[SignatureInfo]) -> bool {
    !list.is_empty()
        && list.iter().all(|s| !s.covers_whole_file)
        && list.iter().any(|s| matches!(s.status, SignatureStatus::Intact))
}

/// One short line for the window subtitle, and whether it is a warning.
pub(super) fn summary(list: &[SignatureInfo]) -> Option<(String, bool)> {
    let first = list.first()?;
    let broken = list.iter().filter(|s| matches!(s.status, SignatureStatus::Broken(_))).count();
    Some(if broken > 0 {
        (format!("Signature problem ({broken} of {})", list.len()), true)
    } else if changed_after_signing(list) {
        ("Signed, then changed".to_owned(), true)
    } else if list.len() == 1 {
        (format!("Signed by {}", first.signer), false)
    } else {
        (format!("{} signatures", list.len()), false)
    })
}

/// Combines the page subtitle ("Page 1 of 5") with any digital signature summary.
pub(super) fn subtitle(page_text: &str, list: &[SignatureInfo]) -> String {
    match (page_text.is_empty(), summary(list)) {
        (true, None) => String::new(),
        (true, Some((s, _))) => s,
        (false, None) => page_text.to_owned(),
        (false, Some((s, _))) => format!("{page_text} \u{2014} {s}"),
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tone {
    Normal,
    Muted,
    Warning,
    Error,
}

#[derive(Clone, PartialEq, Debug)]
struct CardLine {
    text: String,
    tone: Tone,
    bold: bool,
    small: bool,
}

/// Turns one signature into the plain-language lines shown in the Signatures sheet.
fn card_lines(s: &SignatureInfo) -> Vec<CardLine> {
    let mut lines = Vec::new();
    let (headline, tone) = match &s.status {
        SignatureStatus::Intact => (format!("Signed by {}", s.signer), Tone::Normal),
        SignatureStatus::Broken(_) => ("This signature is not valid".into(), Tone::Error),
        SignatureStatus::Unsupported(_) => ("This signature could not be checked".into(), Tone::Warning),
    };
    lines.push(CardLine { text: headline, tone, bold: true, small: false });

    match &s.status {
        SignatureStatus::Intact => {
            if s.covers_whole_file {
                lines.push(CardLine {
                    text: "The document has not been changed since it was signed.".into(),
                    tone: Tone::Normal,
                    bold: false,
                    small: false,
                });
            } else if s.added_after.is_empty() {
                lines.push(CardLine {
                    text: "The signed content is unchanged, but something was added to the document afterwards.".into(),
                    tone: Tone::Warning,
                    bold: false,
                    small: false,
                });
            } else {
                lines.push(CardLine {
                    text: format!(
                        "The signed content is unchanged, but this was added to the document afterwards: {}.",
                        s.added_after.join(", ")
                    ),
                    tone: Tone::Warning,
                    bold: false,
                    small: false,
                });
            }
            let identity = if s.self_signed {
                "The certificate is self-signed: anyone can make one with any name, so the signer's identity is not confirmed."
            } else {
                "The signer's identity was not checked against trusted certificate authorities (not available in this version)."
            };
            lines.push(CardLine { text: identity.into(), tone: Tone::Muted, bold: false, small: false });
            if !s.certificate_valid_at_signing {
                lines.push(CardLine {
                    text: "The certificate was outside its validity period at the signing time.".into(),
                    tone: Tone::Warning,
                    bold: false,
                    small: false,
                });
            }
        }
        SignatureStatus::Broken(why) | SignatureStatus::Unsupported(why) => {
            lines.push(CardLine { text: why.clone(), tone: Tone::Normal, bold: false, small: false });
        }
    }

    if let Some(at) = s.signed_at {
        lines.push(CardLine {
            text: format!("Signed {} (the signer's own clock)", format_time(at)),
            tone: Tone::Muted,
            bold: false,
            small: true,
        });
    }
    if !s.reason.is_empty() {
        lines.push(CardLine { text: format!("Reason: {}", s.reason), tone: Tone::Muted, bold: false, small: true });
    }
    if !s.location.is_empty() {
        lines.push(CardLine { text: format!("Place: {}", s.location), tone: Tone::Muted, bold: false, small: true });
    }
    lines
}

/// Whether the Create Certificate button should be enabled, and whether the two passwords differ.
fn can_create(name: &str, password: &str, again: &str, busy: bool) -> (bool, bool) {
    let mismatch = password != again;
    let ready = !busy && !name.trim().is_empty() && !password.is_empty() && !mismatch;
    (ready, mismatch && !again.is_empty())
}

fn default_signed_name(path: &Path) -> String {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "document".into());
    format!("{stem}-signed.pdf")
}

// ----- Document lifecycle hooks -----

/// Ask for the document's digital signatures once a PDF opens.
pub(super) fn opened(d: &mut Document) {
    if !d.digital.requested && d.info.as_ref().is_some_and(|i| i.is_pdf) {
        d.digital.requested = true;
        d.worker.send(Request::ListSignatures);
    }
}

/// New signature check results from the document thread.
pub(super) fn listed(d: &mut Document, list: Vec<SignatureInfo>) {
    d.digital.list = list;
    document::refresh_subtitle(d);
}

/// The document was signed and written to `path`.
pub(super) fn signed(d: &mut Document, path: PathBuf) {
    d.digital.busy = false;
    if let Some(sheet) = d.digital.sign_sheet.take() {
        d.window.endSheet(&sheet.window);
        sheet.window.orderOut(None);
    }
    if path != d.path {
        d.window.setTitle(&ns(&file_name(&path)));
        d.window.setRepresentedURL(Some(&NSURL::fileURLWithPath(&ns(&path.to_string_lossy()))));
        d.path = path;
    }
}

/// If a signing request failed, show the error inside the sheet instead of the window subtitle.
/// Returns `true` if the error belonged to digital signing.
pub(super) fn error(d: &mut Document, text: &str) -> bool {
    if !d.digital.busy {
        return false;
    }
    d.digital.busy = false;
    if let Some(sheet) = &d.digital.sign_sheet {
        set_message(&sheet.sign_msg, text, true);
        update_sign_buttons(sheet, d.digital.certificate.is_some(), false);
    }
    true
}

/// Window is closing: close any attached sheets cleanly.
pub(super) fn closing(id: usize) {
    let sheet = with(id, |d| d.digital.sign_sheet.take().map(|s| (d.window.clone(), s.window))).flatten();
    if let Some((parent, sheet)) = sheet {
        parent.endSheet(&sheet);
        sheet.orderOut(None);
    }
    close_list_sheet(id);
}

/// Whether the document has digital signatures (for the save warning).
pub(super) fn has_signatures(id: usize) -> bool {
    with(id, |d| !d.digital.list.is_empty()).unwrap_or(false)
}

/// Before saving changes into a digitally signed document: explain what happens and ask.
/// Returns `true` to proceed with saving.
pub(super) fn confirm_signed_save(id: usize) -> bool {
    if !has_signatures(id) {
        return true;
    }
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&ns("Save changes to a signed document?"));
    alert.setInformativeText(&ns(
        "This document is digitally signed. Your changes are added after the signature: what was signed stays intact, \
         but anyone who checks the signature will see that the document was changed after signing.\n\nSave anyway?",
    ));
    alert.addButtonWithTitle(&ns("Save"));
    alert.addButtonWithTitle(&ns("Cancel"));
    NSApplication::sharedApplication(mtm).activate();
    alert.runModal() == NSAlertFirstButtonReturn
}

// ----- Signatures list sheet (Tools > Signatures…) -----

pub(super) fn show_list(id: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let Some(delegate) = document::delegate(id) else { return };
    if with(id, |d| d.digital.list_sheet.is_some() || d.digital.sign_sheet.is_some()).unwrap_or(true) {
        return;
    }
    let Some((list, parent)) = with(id, |d| (d.digital.list.clone(), d.window.clone())) else { return };
    let sheet = build_list_sheet(mtm, &delegate, &list);
    let window = sheet.clone();
    with(id, |d| d.digital.list_sheet = Some(sheet));
    parent.beginSheet_completionHandler(&window, None);
}

pub(super) fn close_list_sheet(id: usize) {
    let sheet = with(id, |d| d.digital.list_sheet.take().map(|w| (d.window.clone(), w))).flatten();
    if let Some((parent, sheet)) = sheet {
        parent.endSheet(&sheet);
        sheet.orderOut(None);
    }
}

pub(super) fn list_to_sign(id: usize) {
    close_list_sheet(id);
    dispatch2::DispatchQueue::main().exec_async(move || show_sign_sheet(id));
}

fn build_list_sheet(mtm: MainThreadMarker, delegate: &document::WindowDelegate, list: &[SignatureInfo]) -> Retained<NSWindow> {
    // SAFETY: plain titled window kept by `Digital::list_sheet` and closed explicitly.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            rect(0.0, 0.0, LIST_WIDTH, LIST_HEIGHT),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: owned by `Digital::list_sheet`, never released by AppKit.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&ns("Signatures"));
    let content = window.contentView().expect("a window has a content view");
    let target: &AnyObject = delegate;
    let button = |title: &str, action: objc2::runtime::Sel| {
        // SAFETY: the delegate implements every dsign…: action and outlives the sheet.
        unsafe { NSButton::buttonWithTitle_target_action(&ns(title), Some(target), Some(action), mtm) }
    };

    let scroll_frame = rect(16.0, 54.0, LIST_WIDTH - 32.0, LIST_HEIGHT - 70.0);
    let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), scroll_frame);
    scroll.setHasVerticalScroller(true);
    scroll.setAutohidesScrollers(true);
    scroll.setDrawsBackground(false);
    scroll.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);

    let inner_w = scroll_frame.size.width - 16.0;
    let doc_view = FlippedView::new(mtm, rect(0.0, 0.0, inner_w, scroll_frame.size.height));
    let mut y = 8.0;

    if list.is_empty() {
        let lbl = wrapping_label("This document has no digital signatures.", mtm, inner_w, Tone::Muted, false, false);
        let h = lbl.frame().size.height;
        lbl.setFrameOrigin(CGPoint { x: 0.0, y });
        doc_view.addSubview(&lbl);
        y += h + 8.0;
    } else {
        for (i, sig) in list.iter().enumerate() {
            if i > 0 {
                let sep = NSBox::initWithFrame(NSBox::alloc(mtm), rect(0.0, y + 4.0, inner_w, 1.0));
                sep.setBoxType(NSBoxType::Separator);
                doc_view.addSubview(&sep);
                y += 14.0;
            }
            for line in card_lines(sig) {
                let lbl = wrapping_label(&line.text, mtm, inner_w, line.tone, line.bold, line.small);
                let h = lbl.frame().size.height;
                lbl.setFrameOrigin(CGPoint { x: 0.0, y });
                doc_view.addSubview(&lbl);
                y += h + 4.0;
            }
            y += 6.0;
        }
    }
    doc_view.setFrameSize(CGSize { width: inner_w, height: y.max(scroll_frame.size.height) });
    scroll.setDocumentView(Some(&doc_view));
    content.addSubview(&scroll);

    let sign_btn = button("Sign with Certificate\u{2026}", sel!(dsignOpenFromList:));
    sign_btn.sizeToFit();
    let sw = sign_btn.frame().size.width.max(150.0);
    sign_btn.setFrame(rect(16.0, 14.0, sw, 28.0));
    content.addSubview(&sign_btn);

    let close = button("Close", sel!(dsignCloseList:));
    close.setKeyEquivalent(&ns("\r"));
    close.sizeToFit();
    let cw = close.frame().size.width.max(82.0);
    close.setFrame(rect(LIST_WIDTH - 16.0 - cw, 14.0, cw, 28.0));
    content.addSubview(&close);

    window
}

fn wrapping_label(text: &str, mtm: MainThreadMarker, width: f64, tone: Tone, bold: bool, small: bool) -> Retained<NSTextField> {
    let field = NSTextField::wrappingLabelWithString(&ns(text), mtm);
    let size = if small { 11.0 } else { 13.0 };
    let font = if bold { NSFont::boldSystemFontOfSize(size) } else { NSFont::systemFontOfSize(size) };
    field.setFont(Some(&font));
    let color = match tone {
        Tone::Normal => NSColor::labelColor(),
        Tone::Muted => NSColor::secondaryLabelColor(),
        Tone::Warning => NSColor::systemOrangeColor(),
        Tone::Error => NSColor::systemRedColor(),
    };
    field.setTextColor(Some(&color));
    field.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    field.setPreferredMaxLayoutWidth(width);
    let fit = field.sizeThatFits(CGSize { width, height: 10_000.0 });
    field.setFrame(rect(0.0, 0.0, width, fit.height.max(16.0)));
    field
}

// ----- Sign with Certificate sheet (Tools > Sign with Certificate…) -----

pub(super) fn show_sign_sheet(id: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let Some(delegate) = document::delegate(id) else { return };
    if with(id, |d| d.digital.sign_sheet.is_some() || d.digital.list_sheet.is_some()).unwrap_or(true) {
        return;
    }
    super::sign::cancel_placing(id);
    super::forms::finish(id, true);
    super::comments::close_editor(id);
    with(id, |d| d.comments.note_tool = false);

    let Some((cert, parent)) = with(id, |d| (d.digital.certificate.clone(), d.window.clone())) else { return };
    let sheet = build_sign_sheet(mtm, &delegate, cert.as_deref());
    let window = sheet.window.clone();
    with(id, |d| d.digital.sign_sheet = Some(sheet));
    parent.beginSheet_completionHandler(&window, None);
}

pub(super) fn close_sign_sheet(id: usize) {
    let sheet = with(id, |d| {
        if d.digital.busy || d.digital.creating {
            return None;
        }
        d.digital.sign_sheet.take().map(|s| (d.window.clone(), s.window))
    })
    .flatten();
    if let Some((parent, sheet)) = sheet {
        parent.endSheet(&sheet);
        sheet.orderOut(None);
    }
}

fn label(text: &str, mtm: MainThreadMarker, frame: CGRect) -> Retained<NSTextField> {
    let lbl = NSTextField::labelWithString(&ns(text), mtm);
    lbl.setFrame(frame);
    lbl
}

fn build_sign_sheet(mtm: MainThreadMarker, delegate: &document::WindowDelegate, cert: Option<&Path>) -> SignSheet {
    let top = |y: f64, h: f64| SIGN_HEIGHT - y - h;
    // SAFETY: plain titled window owned by `SignSheet` and closed explicitly.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            rect(0.0, 0.0, SIGN_WIDTH, SIGN_HEIGHT),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: owned by `SignSheet`, never released by AppKit.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&ns("Sign with Certificate"));
    let content = window.contentView().expect("a window has a content view");
    let target: &AnyObject = delegate;
    let button = |title: &str, action: objc2::runtime::Sel| {
        // SAFETY: the delegate implements every dsign…: action and outlives the sheet.
        unsafe { NSButton::buttonWithTitle_target_action(&ns(title), Some(target), Some(action), mtm) }
    };

    // --- Sign sub-view ---
    let sign_view = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, SIGN_WIDTH, SIGN_HEIGHT));
    let intro = wrapping_label(
        "Signs the whole document with your certificate. Readers can then check who signed and that nothing was changed afterwards.",
        mtm,
        SIGN_WIDTH - 32.0,
        Tone::Normal,
        false,
        false,
    );
    intro.setFrameOrigin(CGPoint { x: 16.0, y: top(16.0, intro.frame().size.height) });
    sign_view.addSubview(&intro);

    sign_view.addSubview(&label("Certificate file:", mtm, rect(16.0, top(64.0, 20.0), 110.0, 20.0)));
    let cert_label = label("", mtm, rect(130.0, top(64.0, 20.0), 236.0, 20.0));
    cert_label.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
    update_cert_label(&cert_label, cert);
    sign_view.addSubview(&cert_label);

    let choose_btn = button("Choose\u{2026}", sel!(dsignChooseCert:));
    choose_btn.sizeToFit();
    let cw = choose_btn.frame().size.width.max(82.0);
    choose_btn.setFrame(rect(SIGN_WIDTH - 16.0 - cw, top(62.0, 24.0), cw, 24.0));
    choose_btn.setToolTip(Some(&ns("A .p12 or .pfx file with your certificate and key")));
    sign_view.addSubview(&choose_btn);

    let field_x = 130.0;
    let field_w = SIGN_WIDTH - 16.0 - field_x;
    sign_view.addSubview(&label("Password:", mtm, rect(16.0, top(98.0, 20.0), 110.0, 20.0)));
    let password = NSSecureTextField::initWithFrame(NSSecureTextField::alloc(mtm), rect(field_x, top(98.0, 22.0), field_w, 22.0));
    password.setPlaceholderString(Some(&ns("Used once and never stored")));
    sign_view.addSubview(&password);

    sign_view.addSubview(&label("Reason:", mtm, rect(16.0, top(130.0, 20.0), 110.0, 20.0)));
    let reason = NSTextField::initWithFrame(NSTextField::alloc(mtm), rect(field_x, top(130.0, 22.0), field_w, 22.0));
    reason.setPlaceholderString(Some(&ns("optional, e.g. I approve this document")));
    sign_view.addSubview(&reason);

    sign_view.addSubview(&label("Place:", mtm, rect(16.0, top(162.0, 20.0), 110.0, 20.0)));
    let location = NSTextField::initWithFrame(NSTextField::alloc(mtm), rect(field_x, top(162.0, 22.0), field_w, 22.0));
    location.setPlaceholderString(Some(&ns("optional")));
    sign_view.addSubview(&location);

    let sign_msg = label("", mtm, rect(16.0, top(202.0, 48.0), SIGN_WIDTH - 32.0, 48.0));
    sign_msg.setFont(Some(&NSFont::systemFontOfSize(12.0)));
    sign_msg.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    sign_view.addSubview(&sign_msg);

    let create_open_btn = button("Create a Certificate\u{2026}", sel!(dsignShowCreate:));
    create_open_btn.sizeToFit();
    let crw = create_open_btn.frame().size.width.max(148.0);
    create_open_btn.setFrame(rect(16.0, 14.0, crw, 28.0));
    sign_view.addSubview(&create_open_btn);

    let sign_btn = button("Sign and Save As\u{2026}", sel!(dsignSign:));
    sign_btn.setKeyEquivalent(&ns("\r"));
    sign_btn.sizeToFit();
    let sbw = sign_btn.frame().size.width.max(136.0);
    sign_btn.setFrame(rect(SIGN_WIDTH - 16.0 - sbw, 14.0, sbw, 28.0));
    sign_btn.setEnabled(cert.is_some());
    sign_view.addSubview(&sign_btn);

    let sign_cancel_btn = button("Cancel", sel!(dsignCancel:));
    sign_cancel_btn.setKeyEquivalent(&ns("\u{1b}"));
    sign_cancel_btn.sizeToFit();
    let scw = sign_cancel_btn.frame().size.width.max(76.0);
    sign_cancel_btn.setFrame(rect(SIGN_WIDTH - 16.0 - sbw - 10.0 - scw, 14.0, scw, 28.0));
    sign_view.addSubview(&sign_cancel_btn);

    content.addSubview(&sign_view);

    // --- Create self-signed certificate sub-view ---
    let create_view = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, SIGN_WIDTH, SIGN_HEIGHT));
    create_view.setHidden(true);

    let heading = label("New self-signed certificate", mtm, rect(16.0, top(14.0, 20.0), SIGN_WIDTH - 32.0, 20.0));
    heading.setFont(Some(&NSFont::boldSystemFontOfSize(13.0)));
    create_view.addSubview(&heading);

    let note = wrapping_label(
        "It proves a document is unchanged and was signed with this certificate. Other people's readers will show the signer as not verified until they decide to trust it.",
        mtm,
        SIGN_WIDTH - 32.0,
        Tone::Muted,
        false,
        true,
    );
    note.setFrameOrigin(CGPoint { x: 16.0, y: top(38.0, note.frame().size.height) });
    create_view.addSubview(&note);

    let c_field_x = 136.0;
    let c_field_w = SIGN_WIDTH - 16.0 - c_field_x;
    create_view.addSubview(&label("Your name:", mtm, rect(16.0, top(88.0, 20.0), 116.0, 20.0)));
    let new_name = NSTextField::initWithFrame(NSTextField::alloc(mtm), rect(c_field_x, top(88.0, 22.0), c_field_w, 22.0));
    // SAFETY: the delegate outlives the field (both belong to the document window).
    unsafe { new_name.setDelegate(Some(ProtocolObject::from_ref(delegate))) };
    create_view.addSubview(&new_name);

    create_view.addSubview(&label("Organisation:", mtm, rect(16.0, top(120.0, 20.0), 116.0, 20.0)));
    let new_org = NSTextField::initWithFrame(NSTextField::alloc(mtm), rect(c_field_x, top(120.0, 22.0), c_field_w, 22.0));
    new_org.setPlaceholderString(Some(&ns("optional")));
    create_view.addSubview(&new_org);

    create_view.addSubview(&label("Password:", mtm, rect(16.0, top(152.0, 20.0), 116.0, 20.0)));
    let new_password = NSSecureTextField::initWithFrame(NSSecureTextField::alloc(mtm), rect(c_field_x, top(152.0, 22.0), c_field_w, 22.0));
    // SAFETY: as above.
    unsafe { new_password.setDelegate(Some(ProtocolObject::from_ref(delegate))) };
    create_view.addSubview(&new_password);

    create_view.addSubview(&label("Password again:", mtm, rect(16.0, top(184.0, 20.0), 116.0, 20.0)));
    let new_password_again = NSSecureTextField::initWithFrame(NSSecureTextField::alloc(mtm), rect(c_field_x, top(184.0, 22.0), c_field_w, 22.0));
    // SAFETY: as above.
    unsafe { new_password_again.setDelegate(Some(ProtocolObject::from_ref(delegate))) };
    create_view.addSubview(&new_password_again);

    let create_msg = label("", mtm, rect(16.0, top(220.0, 36.0), SIGN_WIDTH - 32.0, 36.0));
    create_msg.setFont(Some(&NSFont::systemFontOfSize(12.0)));
    create_msg.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    create_view.addSubview(&create_msg);

    let create_btn = button("Create and Save\u{2026}", sel!(dsignCreate:));
    create_btn.setKeyEquivalent(&ns("\r"));
    create_btn.sizeToFit();
    let cbw = create_btn.frame().size.width.max(136.0);
    create_btn.setFrame(rect(SIGN_WIDTH - 16.0 - cbw, 14.0, cbw, 28.0));
    create_btn.setEnabled(false);
    create_view.addSubview(&create_btn);

    let back_btn = button("Back", sel!(dsignBack:));
    back_btn.setKeyEquivalent(&ns("\u{1b}"));
    back_btn.sizeToFit();
    let bbw = back_btn.frame().size.width.max(76.0);
    back_btn.setFrame(rect(SIGN_WIDTH - 16.0 - cbw - 10.0 - bbw, 14.0, bbw, 28.0));
    create_view.addSubview(&back_btn);

    content.addSubview(&create_view);

    SignSheet {
        window,
        showing_create: false,
        sign_view,
        cert_label,
        choose_btn,
        password,
        reason,
        location,
        sign_msg,
        create_open_btn,
        sign_cancel_btn,
        sign_btn,
        create_view,
        new_name,
        new_org,
        new_password,
        new_password_again,
        create_msg,
        back_btn,
        create_btn,
    }
}

fn update_cert_label(lbl: &NSTextField, cert: Option<&Path>) {
    match cert {
        Some(path) => {
            lbl.setStringValue(&ns(&file_name(path)));
            lbl.setFont(Some(&NSFont::boldSystemFontOfSize(13.0)));
            lbl.setTextColor(Some(&NSColor::labelColor()));
        }
        None => {
            lbl.setStringValue(&ns("None chosen"));
            lbl.setFont(Some(&NSFont::systemFontOfSize(13.0)));
            lbl.setTextColor(Some(&NSColor::secondaryLabelColor()));
        }
    }
}

fn set_message(lbl: &NSTextField, text: &str, is_error: bool) {
    lbl.setStringValue(&ns(text));
    let color = if is_error { NSColor::systemRedColor() } else { NSColor::secondaryLabelColor() };
    lbl.setTextColor(Some(&color));
}

fn update_sign_buttons(sheet: &SignSheet, has_cert: bool, busy: bool) {
    sheet.choose_btn.setEnabled(!busy);
    sheet.create_open_btn.setEnabled(!busy);
    sheet.sign_cancel_btn.setEnabled(!busy);
    sheet.sign_btn.setEnabled(has_cert && !busy);
}

fn set_mode(d: &mut Document, create: bool) {
    let Some(sheet) = &mut d.digital.sign_sheet else { return };
    sheet.showing_create = create;
    sheet.sign_view.setHidden(create);
    sheet.create_view.setHidden(!create);
    if create {
        set_message(&sheet.create_msg, "", false);
        sheet.window.makeFirstResponder(Some(&sheet.new_name));
    } else {
        sheet.window.makeFirstResponder(Some(&sheet.password));
    }
}

// ----- Sheet actions -----

pub(super) fn choose_cert(id: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let folder = with(id, |d| d.path.parent().map(Path::to_path_buf)).flatten();
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseDirectories(false);
    panel.setAllowsMultipleSelection(false);
    #[allow(deprecated)]
    panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&[ns("p12"), ns("pfx")])));
    if let Some(folder) = folder {
        panel.setDirectoryURL(Some(&NSURL::fileURLWithPath(&ns(&folder.to_string_lossy()))));
    }
    if panel.runModal() != NSModalResponseOK {
        return;
    }
    let Some(path) = panel.URL().and_then(|u| u.path()).map(|p| PathBuf::from(p.to_string())) else { return };
    with(id, |d| {
        d.digital.certificate = Some(path.clone());
        if let Some(sheet) = &d.digital.sign_sheet {
            update_cert_label(&sheet.cert_label, Some(&path));
            sheet.password.setStringValue(&ns(""));
            set_message(&sheet.sign_msg, "", false);
            update_sign_buttons(sheet, true, d.digital.busy);
            sheet.window.makeFirstResponder(Some(&sheet.password));
        }
    });
}

pub(super) fn show_create(id: usize) {
    with(id, |d| set_mode(d, true));
}

pub(super) fn back_to_sign(id: usize) {
    with(id, |d| {
        if !d.digital.creating {
            set_mode(d, false);
        }
    });
}

/// Called from `controlTextDidChange:` to keep the Create button state up to date.
pub(super) fn text_changed(id: usize, control: &AnyObject) {
    with(id, |d| {
        let Some(sheet) = &d.digital.sign_sheet else { return };
        if !sheet.showing_create {
            return;
        }
        let ours = std::ptr::eq(control as *const AnyObject, (&*sheet.new_name as &AnyObject) as *const AnyObject)
            || std::ptr::eq(control as *const AnyObject, (&*sheet.new_password as &AnyObject) as *const AnyObject)
            || std::ptr::eq(control as *const AnyObject, (&*sheet.new_password_again as &AnyObject) as *const AnyObject);
        if !ours {
            return;
        }
        let (ready, mismatch) = can_create(
            &sheet.new_name.stringValue().to_string(),
            &sheet.new_password.stringValue().to_string(),
            &sheet.new_password_again.stringValue().to_string(),
            d.digital.creating,
        );
        sheet.create_btn.setEnabled(ready);
        if mismatch {
            set_message(&sheet.create_msg, "The two passwords are different.", true);
        } else if !d.digital.creating {
            set_message(&sheet.create_msg, "", false);
        }
    });
}

pub(super) fn sign(id: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let inputs = with(id, |d| {
        if d.digital.busy {
            return None;
        }
        let cert = d.digital.certificate.clone()?;
        let sheet = d.digital.sign_sheet.as_ref()?;
        Some((
            d.path.clone(),
            cert,
            sheet.password.stringValue().to_string(),
            sheet.reason.stringValue().to_string(),
            sheet.location.stringValue().to_string(),
        ))
    })
    .flatten();
    let Some((doc_path, cert, password, reason, location)) = inputs else { return };

    let p12 = match std::fs::read(&cert) {
        Ok(bytes) => bytes,
        Err(e) => {
            with(id, |d| {
                if let Some(sheet) = &d.digital.sign_sheet {
                    set_message(&sheet.sign_msg, &format!("Could not read the certificate file: {e}"), true);
                }
            });
            return;
        }
    };
    // Check the password and certificate before asking where to save.
    if let Err(e) = Identity::from_pkcs12(&p12, &password) {
        with(id, |d| {
            if let Some(sheet) = &d.digital.sign_sheet {
                set_message(&sheet.sign_msg, &e, true);
            }
        });
        return;
    }

    let panel = NSSavePanel::savePanel(mtm);
    #[allow(deprecated)]
    panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&[ns("pdf")])));
    panel.setNameFieldStringValue(&ns(&default_signed_name(&doc_path)));
    if let Some(folder) = doc_path.parent() {
        panel.setDirectoryURL(Some(&NSURL::fileURLWithPath(&ns(&folder.to_string_lossy()))));
    }
    if panel.runModal() != NSModalResponseOK {
        return;
    }
    let Some(target) = panel.URL().and_then(|u| u.path()).map(|p| PathBuf::from(p.to_string())) else { return };

    with(id, |d| {
        d.digital.busy = true;
        if let Some(sheet) = &d.digital.sign_sheet {
            sheet.password.setStringValue(&ns(""));
            set_message(&sheet.sign_msg, "Signing\u{2026}", false);
            update_sign_buttons(sheet, true, true);
        }
        d.worker.send(Request::SignDocument {
            target: Some(target),
            p12,
            password,
            options: SignOptions { reason, location },
        });
    });
}

pub(super) fn create_cert(id: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let inputs = with(id, |d| {
        if d.digital.creating {
            return None;
        }
        let sheet = d.digital.sign_sheet.as_ref()?;
        let name = sheet.new_name.stringValue().to_string();
        let org = sheet.new_org.stringValue().to_string();
        let pw = sheet.new_password.stringValue().to_string();
        let again = sheet.new_password_again.stringValue().to_string();
        let (ready, _) = can_create(&name, &pw, &again, false);
        ready.then_some((d.path.clone(), name, org, pw))
    })
    .flatten();
    let Some((doc_path, name, org, password)) = inputs else { return };

    let panel = NSSavePanel::savePanel(mtm);
    #[allow(deprecated)]
    panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&[ns("p12")])));
    panel.setNameFieldStringValue(&ns(&format!("{}.p12", name.trim())));
    if let Some(folder) = doc_path.parent() {
        panel.setDirectoryURL(Some(&NSURL::fileURLWithPath(&ns(&folder.to_string_lossy()))));
    }
    if panel.runModal() != NSModalResponseOK {
        return;
    }
    let Some(target) = panel.URL().and_then(|u| u.path()).map(|p| PathBuf::from(p.to_string())) else { return };

    with(id, |d| {
        d.digital.creating = true;
        if let Some(sheet) = &d.digital.sign_sheet {
            sheet.create_btn.setEnabled(false);
            sheet.back_btn.setEnabled(false);
            set_message(&sheet.create_msg, "Making the key\u{2026} this takes a few seconds.", false);
        }
    });

    std::thread::spawn(move || {
        let result = Identity::create_self_signed(&name, &org, &password, 5)
            .and_then(|p12| std::fs::write(&target, p12).map_err(|e| format!("Could not save the certificate: {e}")));
        dispatch2::DispatchQueue::main().exec_async(move || {
            with(id, |d| {
                d.digital.creating = false;
                if let Some(sheet) = &d.digital.sign_sheet {
                    sheet.back_btn.setEnabled(true);
                }
                match result {
                    Ok(()) => {
                        d.digital.certificate = Some(target.clone());
                        if let Some(sheet) = &d.digital.sign_sheet {
                            update_cert_label(&sheet.cert_label, Some(&target));
                            sheet.password.setStringValue(&ns(&password));
                            sheet.new_password.setStringValue(&ns(""));
                            sheet.new_password_again.setStringValue(&ns(""));
                            set_message(
                                &sheet.sign_msg,
                                "Certificate created. Keep the file and its password safe: together they are your signature.",
                                false,
                            );
                            update_sign_buttons(sheet, true, d.digital.busy);
                        }
                        set_mode(d, false);
                    }
                    Err(e) => {
                        if let Some(sheet) = &d.digital.sign_sheet {
                            sheet.create_btn.setEnabled(true);
                            set_message(&sheet.create_msg, &e, true);
                        }
                    }
                }
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(signer: &str, status: SignatureStatus, covers: bool) -> SignatureInfo {
        SignatureInfo {
            field: "Signature1".into(),
            signer: signer.into(),
            signed_at: None,
            reason: String::new(),
            location: String::new(),
            status,
            covers_whole_file: covers,
            added_after: Vec::new(),
            self_signed: true,
            certificate_valid_at_signing: true,
        }
    }

    #[test]
    fn subtitle_combines_page_number_and_signature_state() {
        assert_eq!(subtitle("Page 1 of 3", &[]), "Page 1 of 3");
        let intact = [sample("Ada Lovelace", SignatureStatus::Intact, true)];
        assert_eq!(subtitle("Page 1 of 3", &intact), "Page 1 of 3 \u{2014} Signed by Ada Lovelace");

        let changed = [sample("Ada Lovelace", SignatureStatus::Intact, false)];
        assert_eq!(subtitle("Page 2 of 3", &changed), "Page 2 of 3 \u{2014} Signed, then changed");

        let broken = [
            sample("Ada Lovelace", SignatureStatus::Intact, false),
            sample("Charles Babbage", SignatureStatus::Broken("altered".into()), true),
        ];
        assert_eq!(subtitle("Page 1 of 3", &broken), "Page 1 of 3 \u{2014} Signature problem (1 of 2)");
    }

    #[test]
    fn two_intact_signatures_count_as_signed_when_the_latest_covers_the_file() {
        let list = [
            sample("First", SignatureStatus::Intact, false),
            sample("Second", SignatureStatus::Intact, true),
        ];
        assert!(!changed_after_signing(&list));
        assert_eq!(summary(&list), Some(("2 signatures".into(), false)));
    }

    #[test]
    fn create_certificate_requires_name_and_matching_passwords() {
        assert_eq!(can_create("", "secret", "secret", false), (false, false));
        assert_eq!(can_create("Ada", "", "", false), (false, false));
        assert_eq!(can_create("Ada", "secret", "other", false), (false, true));
        assert_eq!(can_create("Ada", "secret", "", false), (false, false));
        assert_eq!(can_create("Ada", "secret", "secret", false), (true, false));
        assert_eq!(can_create("Ada", "secret", "secret", true), (false, false));
    }

    #[test]
    fn card_lines_explain_added_content_and_details() {
        let mut s = sample("Ada Lovelace", SignatureStatus::Intact, false);
        s.added_after = vec!["comments or markup".into()];
        s.reason = "Approved".into();
        s.location = "Zurich".into();
        let lines = card_lines(&s);
        assert_eq!(lines[0].text, "Signed by Ada Lovelace");
        assert!(lines[1].text.contains("comments or markup"));
        assert_eq!(lines[1].tone, Tone::Warning);
        assert!(lines.iter().any(|l| l.text == "Reason: Approved"));
        assert!(lines.iter().any(|l| l.text == "Place: Zurich"));
    }

    #[test]
    fn default_signed_name_appends_signed_suffix() {
        assert_eq!(default_signed_name(Path::new("/tmp/contract.pdf")), "contract-signed.pdf");
    }
}
