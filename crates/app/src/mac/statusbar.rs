//! The bottom status bar, matching the Windows reader (`app.rs:1256`):
//! Page [ N ] of M | PDF [ | Unsaved changes ] [ | Signed ]            form hint or message

use std::cell::RefCell;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSButton, NSLineBreakMode, NSRectFill, NSTextAlignment, NSTextField, NSView,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::NSObjectProtocol;

use super::document::{self, Document, WindowDelegate, with};
use super::{ns, studio};

pub(super) const HEIGHT: f64 = 28.0;

pub(super) struct BarIvars {
    seps: RefCell<Vec<CGRect>>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "RogehaStatusBarView"]
    #[ivars = BarIvars]
    pub(super) struct StatusBarView;

    unsafe impl NSObjectProtocol for StatusBarView {}

    impl StatusBarView {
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
            let bounds = self.bounds();
            studio::color(t.surface).setFill();
            NSRectFill(bounds);

            studio::color(t.border_subtle).setFill();
            // Top hairline separating the document area from the status bar.
            NSRectFill(CGRect {
                origin: CGPoint::ZERO,
                size: CGSize { width: bounds.size.width, height: 1.0 },
            });
            for sep in self.ivars().seps.borrow().iter() {
                NSRectFill(*sep);
            }
        }
    }
);

impl StatusBarView {
    fn new(mtm: MainThreadMarker, width: f64) -> Retained<Self> {
        let frame = CGRect {
            origin: CGPoint::ZERO,
            size: CGSize { width, height: HEIGHT },
        };
        let this = Self::alloc(mtm).set_ivars(BarIvars {
            seps: RefCell::new(Vec::new()),
        });
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

pub(super) struct StatusBar {
    pub(super) view: Retained<StatusBarView>,
    page_prefix: Retained<NSTextField>,
    pub(super) page_field: Retained<NSTextField>,
    page_suffix: Retained<NSTextField>,
    kind_label: Retained<NSTextField>,
    dirty_label: Retained<NSTextField>,
    sig_btn: Retained<NSButton>,
    msg_label: Retained<NSTextField>,
}

pub(super) fn build(mtm: MainThreadMarker, delegate: &WindowDelegate, width: f64) -> StatusBar {
    let view = StatusBarView::new(mtm, width);
    let font = studio::sans(12.0);
    let target: &AnyObject = delegate;

    let page_prefix = NSTextField::labelWithString(&ns("Page"), mtm);
    page_prefix.setFont(Some(&font));

    let page_field = NSTextField::initWithFrame(
        NSTextField::alloc(mtm),
        CGRect { origin: CGPoint::ZERO, size: CGSize { width: 42.0, height: 20.0 } },
    );
    page_field.setFont(Some(&font));
    page_field.setAlignment(NSTextAlignment::Center);
    page_field.setToolTip(Some(&ns("Click to type a page number")));
    unsafe {
        page_field.setTarget(Some(target));
        page_field.setAction(Some(sel!(statusPageEntered:)));
    }

    let page_suffix = NSTextField::labelWithString(&ns("of 0"), mtm);
    page_suffix.setFont(Some(&font));

    let kind_label = NSTextField::labelWithString(&ns("No document"), mtm);
    kind_label.setFont(Some(&font));

    let dirty_label = NSTextField::labelWithString(&ns("Unsaved changes"), mtm);
    dirty_label.setFont(Some(&font));
    dirty_label.setHidden(true);

    let sig_btn = unsafe {
        NSButton::buttonWithTitle_target_action(&ns(""), Some(target), Some(sel!(showSignaturesSheet:)), mtm)
    };
    sig_btn.setBordered(false);
    sig_btn.setFont(Some(&font));
    sig_btn.setToolTip(Some(&ns("Show the signature details")));
    sig_btn.setHidden(true);

    let msg_label = NSTextField::labelWithString(&ns(""), mtm);
    msg_label.setFont(Some(&font));
    msg_label.setAlignment(NSTextAlignment::Right);
    msg_label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);

    view.addSubview(&page_prefix);
    view.addSubview(&page_field);
    view.addSubview(&page_suffix);
    view.addSubview(&kind_label);
    view.addSubview(&dirty_label);
    view.addSubview(&sig_btn);
    view.addSubview(&msg_label);

    StatusBar {
        view,
        page_prefix,
        page_field,
        page_suffix,
        kind_label,
        dirty_label,
        sig_btn,
        msg_label,
    }
}

pub(super) fn detach(sb: &StatusBar) {
    unsafe {
        sb.page_field.setTarget(None);
        sb.sig_btn.setTarget(None);
    }
}

pub(super) fn sync(d: &Document) {
    let sb = &d.status_bar;
    let t = studio::tokens(Some(&sb.view));
    let ink = studio::color(t.ink);
    let muted = studio::color(t.ink_muted);

    sb.page_prefix.setTextColor(Some(&ink));
    sb.page_suffix.setTextColor(Some(&ink));
    sb.kind_label.setTextColor(Some(&ink));
    sb.dirty_label.setTextColor(Some(&ink));

    if let Some(info) = &d.info {
        let count = info.page_sizes.len();
        let cur = d.shown.unwrap_or(0) + 1;
        sb.page_prefix.setHidden(false);
        sb.page_field.setHidden(false);
        sb.page_suffix.setHidden(false);
        if sb.page_field.currentEditor().is_none() {
            sb.page_field.setStringValue(&ns(&cur.to_string()));
        }
        sb.page_suffix.setStringValue(&ns(&format!("of {count}")));

        let kind = d
            .path
            .extension()
            .map(|e| e.to_string_lossy().to_uppercase())
            .unwrap_or_else(|| "Document".into());
        sb.kind_label.setStringValue(&ns(&kind));
        sb.dirty_label.setHidden(!info.dirty);

        if let Some((text, warning)) = super::dsign::summary(&d.digital.list) {
            sb.sig_btn.setTitle(&ns(&text));
            let col = studio::color(if warning { t.danger_700 } else { t.steel_500 });
            sb.sig_btn.setContentTintColor(Some(&col));
            sb.sig_btn.setHidden(false);
        } else {
            sb.sig_btn.setHidden(true);
        }
    } else {
        sb.page_prefix.setHidden(true);
        sb.page_field.setHidden(true);
        sb.page_suffix.setHidden(true);
        sb.kind_label.setStringValue(&ns("No document"));
        sb.dirty_label.setHidden(true);
        sb.sig_btn.setHidden(true);
    }

    if let Some((text, at, is_error)) = &d.status_msg {
        if at.elapsed() < Duration::from_secs(8) {
            sb.msg_label.setStringValue(&ns(text));
            let col = if *is_error { studio::color(t.danger_700) } else { ink.clone() };
            sb.msg_label.setTextColor(Some(&col));
        } else {
            sb.msg_label.setStringValue(&ns(""));
        }
    } else if !d.forms.list.is_empty() {
        sb.msg_label.setStringValue(&ns("This document is a form: click a field to fill it in"));
        sb.msg_label.setTextColor(Some(&muted));
    } else {
        sb.msg_label.setStringValue(&ns(""));
    }

    layout(sb, sb.view.frame().size.width);
}

pub(super) fn layout(sb: &StatusBar, width: f64) {
    let mut x = 10.0;
    let mid_y = HEIGHT / 2.0 + 0.5;
    let mut seps = Vec::new();

    let place_lbl = |lbl: &NSTextField, x: &mut f64| {
        lbl.sizeToFit();
        let sz = lbl.frame().size;
        lbl.setFrameOrigin(CGPoint { x: *x, y: (mid_y - sz.height / 2.0).round() });
        *x += sz.width + 6.0;
    };

    if !sb.page_field.isHidden() {
        place_lbl(&sb.page_prefix, &mut x);
        sb.page_field.setFrame(CGRect {
            origin: CGPoint { x, y: (mid_y - 10.0).round() },
            size: CGSize { width: 42.0, height: 20.0 },
        });
        x += 42.0 + 6.0;
        place_lbl(&sb.page_suffix, &mut x);
        seps.push(CGRect {
            origin: CGPoint { x: x + 2.0, y: 6.0 },
            size: CGSize { width: 1.0, height: HEIGHT - 12.0 },
        });
        x += 11.0;
    }

    place_lbl(&sb.kind_label, &mut x);

    if !sb.dirty_label.isHidden() {
        seps.push(CGRect {
            origin: CGPoint { x: x + 2.0, y: 6.0 },
            size: CGSize { width: 1.0, height: HEIGHT - 12.0 },
        });
        x += 11.0;
        place_lbl(&sb.dirty_label, &mut x);
    }

    if !sb.sig_btn.isHidden() {
        seps.push(CGRect {
            origin: CGPoint { x: x + 2.0, y: 6.0 },
            size: CGSize { width: 1.0, height: HEIGHT - 12.0 },
        });
        x += 11.0;
        sb.sig_btn.sizeToFit();
        let sz = sb.sig_btn.frame().size;
        sb.sig_btn.setFrameOrigin(CGPoint { x, y: (mid_y - sz.height / 2.0).round() });
        x += sz.width + 8.0;
    }

    let right_x = x + 12.0;
    let right_w = (width - right_x - 10.0).max(0.0);
    sb.msg_label.sizeToFit();
    let msg_h = sb.msg_label.frame().size.height;
    sb.msg_label.setFrame(CGRect {
        origin: CGPoint { x: right_x, y: (mid_y - msg_h / 2.0).round() },
        size: CGSize { width: right_w, height: msg_h },
    });

    *sb.view.ivars().seps.borrow_mut() = seps;
    sb.view.setNeedsDisplay(true);
}

/// Schedules automatic clearing of transient status messages after 8 seconds.
pub(super) fn set_message(id: usize, text: String, is_error: bool) {
    let stamp = Instant::now();
    with(id, |d| {
        d.status_msg = Some((text, stamp, is_error));
        sync(d);
    });
    let _ = dispatch2::DispatchQueue::main().after(
        dispatch2::DispatchTime::NOW.time(8_000_000_000),
        move || {
            with(id, |d| {
                if d.status_msg.as_ref().is_some_and(|(_, at, _)| *at == stamp) {
                    d.status_msg = None;
                    sync(d);
                }
            });
        },
    );
}

/// Jumps to the page typed into the status bar page box.
pub(super) fn page_entered(id: usize) {
    let target = with(id, |d| {
        let count = d.layout.pages.len();
        if count == 0 {
            return None;
        }
        let raw = d.status_bar.page_field.stringValue().to_string();
        if let Ok(p) = raw.trim().parse::<usize>() {
            Some(p.clamp(1, count) - 1)
        } else {
            sync(d);
            None
        }
    })
    .flatten();
    if let Some(page) = target {
        document::go_to_page(id, page);
    }
}
