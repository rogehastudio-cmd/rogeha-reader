//! The Rogeha Studio About window on macOS (`8-about.png` / `crates/app/src/app/about.rs`),
//! using the Studio cover banner on its own `canvas` ground, IBM Plex type, clickable steel-500
//! links, and the single primary OK button.

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSBackingStoreType, NSBezierPath, NSButton, NSImage, NSImageView, NSLineBreakMode, NSRectFill,
    NSScreen, NSTextField, NSView, NSWindow, NSWindowDelegate, NSWindowStyleMask, NSWorkspace,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSNotification, NSObject, NSObjectProtocol, NSURL};

use super::document;
use super::{ns, studio};
use crate::app::about as shared;
use crate::theme;

const MARGIN: f64 = 24.0;
const BANNER_W: f64 = 480.0;
const BANNER_H: f64 = 160.0;
const ICON_SZ: f64 = 56.0;
const WIN_W: f64 = BANNER_W + 2.0 * MARGIN;
const WIN_H: f64 = 434.0;

thread_local! {
    static ABOUT: RefCell<Option<AboutWin>> = const { RefCell::new(None) };
}

struct AboutWin {
    window: Retained<NSWindow>,
    _delegate: Retained<AboutDelegate>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "RogehaAboutDelegate"]
    struct AboutDelegate;

    unsafe impl NSObjectProtocol for AboutDelegate {}

    unsafe impl NSWindowDelegate for AboutDelegate {
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _notification: &NSNotification) {
            ABOUT.with(|c| *c.borrow_mut() = None);
            document::sync_all_toolbars();
        }
    }

    impl AboutDelegate {
        #[unsafe(method(closeAbout:))]
        fn close_about(&self, _sender: Option<&AnyObject>) {
            ABOUT.with(|c| {
                if let Some(a) = c.borrow().as_ref() {
                    a.window.close();
                }
            });
        }

        #[unsafe(method(openEmail:))]
        fn open_email(&self, _sender: Option<&AnyObject>) {
            open_url(&format!("mailto:{}", shared::SUPPORT_EMAIL));
        }

        #[unsafe(method(openSource:))]
        fn open_source(&self, _sender: Option<&AnyObject>) {
            open_url(shared::SOURCE_URL);
        }

        #[unsafe(method(openLegal:))]
        fn open_legal(&self, _sender: Option<&AnyObject>) {
            open_url(shared::LEGAL_URL);
        }
    }
);

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "RogehaAboutRootView"]
    struct AboutRootView;

    unsafe impl NSObjectProtocol for AboutRootView {}

    impl AboutRootView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: CGRect) {
            let t = studio::tokens(Some(self));
            studio::color(t.canvas).setFill();
            NSRectFill(self.bounds());
        }
    }
);

define_class!(
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[name = "RogehaPrimaryButton"]
    struct PrimaryButton;

    unsafe impl NSObjectProtocol for PrimaryButton {}

    impl PrimaryButton {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: CGRect) {
            let t = studio::tokens(Some(self));
            let b = self.bounds();
            let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                b,
                theme::RADIUS_SM as f64,
                theme::RADIUS_SM as f64,
            );
            studio::color(t.steel_500).setFill();
            path.fill();
            let title = self.title().to_string();
            let font = studio::sans(13.0);
            let ink = studio::color(t.on_steel);
            let font_obj: &AnyObject = &font;
            let ink_obj: &AnyObject = &ink;
            unsafe {
                use objc2_app_kit::{NSFontAttributeName, NSForegroundColorAttributeName, NSStringDrawing};
                let attrs = objc2_foundation::NSDictionary::<objc2_foundation::NSString, AnyObject>::from_slices(
                    &[NSFontAttributeName, NSForegroundColorAttributeName],
                    &[font_obj, ink_obj],
                );
                let s = ns(&title);
                let sz = s.sizeWithAttributes(Some(&attrs));
                s.drawAtPoint_withAttributes(
                    CGPoint {
                        x: (b.size.width - sz.width) / 2.0,
                        y: (b.size.height - sz.height) / 2.0,
                    },
                    Some(&attrs),
                );
            }
        }
    }
);

pub(super) fn is_open() -> bool {
    ABOUT.with(|c| c.borrow().is_some())
}

pub(super) fn show(mtm: MainThreadMarker) {
    if let Some(existing) = ABOUT.with(|c| c.borrow().as_ref().map(|a| a.window.clone())) {
        existing.makeKeyAndOrderFront(None);
        return;
    }

    let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable;
    let rect = CGRect {
        origin: CGPoint::ZERO,
        size: CGSize { width: WIN_W, height: WIN_H },
    };
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            rect,
            style,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&ns(&format!("About {}", shared::APP_NAME)));

    let delegate: Retained<AboutDelegate> = unsafe { msg_send![AboutDelegate::alloc(mtm), init] };
    window.setDelegate(Some(objc2::runtime::ProtocolObject::from_ref(&*delegate)));
    let target: &AnyObject = &delegate;

    let root: Retained<AboutRootView> = unsafe { msg_send![AboutRootView::alloc(mtm), initWithFrame: rect] };
    let dark = studio::is_dark(Some(&root));
    let t = theme::tokens(dark);
    let scale = NSScreen::mainScreen(mtm).map_or(2.0, |s| s.backingScaleFactor()).max(1.0);

    let mut y = MARGIN;
    if let Some(img) = svg_image(if dark { shared::BANNER_DARK } else { shared::BANNER_LIGHT }, BANNER_W, scale, false) {
        let iv = NSImageView::initWithFrame(
            NSImageView::alloc(mtm),
            CGRect { origin: CGPoint { x: MARGIN, y }, size: CGSize { width: BANNER_W, height: BANNER_H } },
        );
        iv.setImage(Some(&img));
        root.addSubview(&iv);
        y += BANNER_H + 16.0;
    }

    if let Some(icon) = svg_image(shared::ICON, ICON_SZ, scale, true) {
        let iv = NSImageView::initWithFrame(
            NSImageView::alloc(mtm),
            CGRect { origin: CGPoint { x: MARGIN, y }, size: CGSize { width: ICON_SZ, height: ICON_SZ } },
        );
        iv.setImage(Some(&icon));
        root.addSubview(&iv);
    }

    let title_x = MARGIN + ICON_SZ + 12.0;
    let title = NSTextField::labelWithString(&ns(shared::APP_NAME), mtm);
    title.setFont(Some(&studio::semibold(24.0)));
    title.setTextColor(Some(&studio::color(t.ink)));
    title.setFrame(CGRect { origin: CGPoint { x: title_x, y: y + 2.0 }, size: CGSize { width: 360.0, height: 30.0 } });
    root.addSubview(&title);

    let ver = NSTextField::labelWithString(&ns(&shared::version_text()), mtm);
    ver.setFont(Some(&studio::mono(12.5)));
    ver.setTextColor(Some(&studio::color(t.ink_muted)));
    ver.setFrame(CGRect { origin: CGPoint { x: title_x, y: y + 32.0 }, size: CGSize { width: 360.0, height: 18.0 } });
    root.addSubview(&ver);

    y += ICON_SZ + 16.0;

    let desc = NSTextField::labelWithString(&ns("A fast, free reader for PDF and EPUB files."), mtm);
    desc.setFont(Some(&studio::sans(13.5)));
    desc.setTextColor(Some(&studio::color(t.ink)));
    desc.setFrame(CGRect { origin: CGPoint { x: MARGIN, y }, size: CGSize { width: BANNER_W, height: 20.0 } });
    root.addSubview(&desc);
    y += 22.0;

    let copy = NSTextField::labelWithString(&ns(shared::COPYRIGHT), mtm);
    copy.setFont(Some(&studio::sans(13.0)));
    copy.setTextColor(Some(&studio::color(t.ink_muted)));
    copy.setFrame(CGRect { origin: CGPoint { x: MARGIN, y }, size: CGSize { width: BANNER_W, height: 18.0 } });
    root.addSubview(&copy);
    y += 26.0;

    let q_lbl = NSTextField::labelWithString(&ns("Questions or feedback:"), mtm);
    q_lbl.setFont(Some(&studio::sans(13.0)));
    q_lbl.setTextColor(Some(&studio::color(t.ink_muted)));
    q_lbl.sizeToFit();
    let qw = q_lbl.frame().size.width;
    q_lbl.setFrameOrigin(CGPoint { x: MARGIN, y });
    root.addSubview(&q_lbl);

    let mail_btn = link_button(mtm, shared::SUPPORT_EMAIL, target, sel!(openEmail:), t.steel_500);
    mail_btn.setFrameOrigin(CGPoint { x: MARGIN + qw + 6.0, y: y - 1.0 });
    root.addSubview(&mail_btn);
    y += 24.0;

    let src_btn = link_button(mtm, "Source code", target, sel!(openSource:), t.steel_500);
    src_btn.sizeToFit();
    let sw = src_btn.frame().size.width;
    src_btn.setFrameOrigin(CGPoint { x: MARGIN, y });
    root.addSubview(&src_btn);

    let leg_btn = link_button(mtm, "Legal notice", target, sel!(openLegal:), t.steel_500);
    leg_btn.setFrameOrigin(CGPoint { x: MARGIN + sw + 16.0, y });
    root.addSubview(&leg_btn);
    y += 28.0;

    let license = NSTextField::wrappingLabelWithString(
        &ns("Free software under the GNU Affero General Public License, version 3 or later. Built on MuPDF by Artifex Software (AGPL) and Tesseract (Apache License 2.0). Set in IBM Plex."),
        mtm,
    );
    license.setFont(Some(&studio::sans(12.0)));
    license.setTextColor(Some(&studio::color(t.ink_muted)));
    license.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    license.setFrame(CGRect { origin: CGPoint { x: MARGIN, y }, size: CGSize { width: BANNER_W, height: 38.0 } });
    root.addSubview(&license);

    let ok: Retained<PrimaryButton> = unsafe { msg_send![PrimaryButton::alloc(mtm), initWithFrame: CGRect {
        origin: CGPoint { x: WIN_W - MARGIN - 88.0, y: WIN_H - MARGIN - 30.0 },
        size: CGSize { width: 88.0, height: 30.0 },
    }] };
    ok.setTitle(&ns("OK"));
    ok.setKeyEquivalent(&ns("\r"));
    unsafe {
        ok.setTarget(Some(target));
        ok.setAction(Some(sel!(closeAbout:)));
    }
    root.addSubview(&ok);

    window.setContentView(Some(&root));
    window.center();
    window.makeKeyAndOrderFront(None);

    ABOUT.with(|c| {
        *c.borrow_mut() = Some(AboutWin {
            window,
            _delegate: delegate,
        });
    });
}

fn link_button(
    mtm: MainThreadMarker,
    title: &str,
    target: &AnyObject,
    action: objc2::runtime::Sel,
    colour: egui::Color32,
) -> Retained<NSButton> {
    let b = unsafe { NSButton::buttonWithTitle_target_action(&ns(title), Some(target), Some(action), mtm) };
    b.setBordered(false);
    b.setFont(Some(&studio::sans(13.0)));
    b.setContentTintColor(Some(&studio::color(colour)));
    b.sizeToFit();
    b
}

fn svg_image(svg: &[u8], width_points: f64, scale: f64, cut_corners: bool) -> Option<Retained<NSImage>> {
    let w_px = (width_points * scale).round().max(1.0) as usize;
    let img = rogeha_core::render_svg(svg, w_px).ok()?;
    let (w, h) = (img.width, img.height);
    let radius = w as f32 * 28.0 / 128.0;
    let mut xrgb = img.pixels;
    let cg = document::bitmap_with_alpha(w, h, |out| {
        for (i, (to, from)) in out.chunks_exact_mut(4).zip(xrgb.iter().copied()).enumerate() {
            let mut a = 255.0_f32;
            if cut_corners {
                let (x, y) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
                let dx = (radius - x).max(x - (w as f32 - radius)).max(0.0);
                let dy = (radius - y).max(y - (h as f32 - radius)).max(0.0);
                let cover = (radius - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0);
                a *= cover;
            }
            let r = ((from >> 16) & 0xff) as f32;
            let g = ((from >> 8) & 0xff) as f32;
            let b = (from & 0xff) as f32;
            let factor = a / 255.0;
            to[0] = (r * factor).round() as u8;
            to[1] = (g * factor).round() as u8;
            to[2] = (b * factor).round() as u8;
            to[3] = a.round() as u8;
        }
    })?;
    let _ = &mut xrgb;
    Some(NSImage::initWithCGImage_size(
        NSImage::alloc(),
        &cg,
        CGSize {
            width: width_points,
            height: width_points * (h as f64 / w as f64),
        },
    ))
}

pub(super) fn open_url(url: &str) {
    if let Some(u) = NSURL::URLWithString(&ns(url)) {
        NSWorkspace::sharedWorkspace().openURL(&u);
    }
}
