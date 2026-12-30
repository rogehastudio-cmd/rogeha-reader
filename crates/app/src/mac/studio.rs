//! Rogeha Studio design tokens, IBM Plex fonts, and vector icon drawing for the macOS AppKit UI.
//!
//! Colour tokens and radii come straight from `crate::theme`, so Windows and macOS share one
//! source of truth. Icons execute `crate::icons::stroke_icon` directly on `NSBezierPath`.

use std::ffi::c_void;
use std::ptr;
use std::sync::Once;

use egui::Color32;
use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication,
    NSBezierPath, NSColor, NSFont, NSLineCapStyle, NSLineJoinStyle, NSView,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::NSArray;

use crate::icons::{self, Icon, IconCanvas};
use crate::theme::{self, Tokens};

const PLEX_REGULAR: &[u8] = include_bytes!("../../assets/fonts/IBMPlexSans-Regular.ttf");
const PLEX_SEMIBOLD: &[u8] = include_bytes!("../../assets/fonts/IBMPlexSans-SemiBold.ttf");
const PLEX_MONO: &[u8] = include_bytes!("../../assets/fonts/IBMPlexMono-Regular.ttf");

static REGISTER_FONTS: Once = Once::new();

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGDataProviderCreateWithData(
        info: *const c_void,
        data: *const c_void,
        size: usize,
        release_data: *const c_void,
    ) -> *const c_void;
    fn CGFontCreateWithDataProvider(provider: *const c_void) -> *const c_void;
    fn CGDataProviderRelease(provider: *const c_void);
    fn CGFontRelease(font: *const c_void);
}

#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
    fn CTFontManagerRegisterGraphicsFont(font: *const c_void, error: *mut *const c_void) -> bool;
}

/// Registers the embedded IBM Plex font files with CoreText for this process so `NSFont` resolves
/// them even when IBM Plex is not installed system-wide.
pub(super) fn register_fonts() {
    REGISTER_FONTS.call_once(|| {
        for bytes in [PLEX_REGULAR, PLEX_SEMIBOLD, PLEX_MONO] {
            // SAFETY: `bytes` has `'static` lifetime, so null release callback is valid and the
            // pointer stays valid for the lifetime of the process.
            unsafe {
                let provider = CGDataProviderCreateWithData(
                    ptr::null(),
                    bytes.as_ptr().cast(),
                    bytes.len(),
                    ptr::null(),
                );
                if provider.is_null() {
                    continue;
                }
                let font = CGFontCreateWithDataProvider(provider);
                if !font.is_null() {
                    let mut err: *const c_void = ptr::null();
                    let _ = CTFontManagerRegisterGraphicsFont(font, &mut err);
                    CGFontRelease(font);
                }
                CGDataProviderRelease(provider);
            }
        }
    });
}

pub(super) fn sans(size: f64) -> Retained<NSFont> {
    register_fonts();
    NSFont::fontWithName_size(&super::ns("IBMPlexSans"), size)
        .or_else(|| NSFont::fontWithName_size(&super::ns("IBM Plex Sans"), size))
        .unwrap_or_else(|| NSFont::systemFontOfSize(size))
}

pub(super) fn semibold(size: f64) -> Retained<NSFont> {
    register_fonts();
    NSFont::fontWithName_size(&super::ns("IBMPlexSans-SemiBold"), size)
        .or_else(|| NSFont::fontWithName_size(&super::ns("IBM Plex Sans SemiBold"), size))
        .unwrap_or_else(|| NSFont::systemFontOfSize_weight(size, 0.3))
}

pub(super) fn mono(size: f64) -> Retained<NSFont> {
    register_fonts();
    NSFont::fontWithName_size(&super::ns("IBMPlexMono"), size)
        .or_else(|| NSFont::fontWithName_size(&super::ns("IBM Plex Mono"), size))
        .unwrap_or_else(|| NSFont::monospacedSystemFontOfSize_weight(size, 0.0))
}

pub(super) fn is_dark(view: Option<&NSView>) -> bool {
    let appearance = view.map(|v| v.effectiveAppearance()).or_else(|| {
        MainThreadMarker::new().map(|mtm| NSApplication::sharedApplication(mtm).effectiveAppearance())
    });
    let Some(appearance) = appearance else {
        return false;
    };
    // SAFETY: `NSAppearanceNameAqua` and `NSAppearanceNameDarkAqua` are static AppKit names.
    let (aqua, dark) = unsafe {
        (
            NSArray::from_slice(&[NSAppearanceNameAqua, NSAppearanceNameDarkAqua]),
            NSAppearanceNameDarkAqua,
        )
    };
    appearance
        .bestMatchFromAppearancesWithNames(&aqua)
        .is_some_and(|matched| &*matched == dark)
}

pub(super) fn tokens(view: Option<&NSView>) -> &'static Tokens {
    theme::tokens(is_dark(view))
}

pub(super) fn color(c: Color32) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(
        c.r() as f64 / 255.0,
        c.g() as f64 / 255.0,
        c.b() as f64 / 255.0,
        c.a() as f64 / 255.0,
    )
}

struct AppKitCanvas<'a> {
    centre: CGPoint,
    unit: f64,
    line_width: f64,
    ink: &'a NSColor,
}

impl AppKitCanvas<'_> {
    fn at(&self, x: f32, y: f32) -> CGPoint {
        CGPoint {
            x: self.centre.x + (x as f64 - 12.0) * self.unit,
            y: self.centre.y + (y as f64 - 12.0) * self.unit,
        }
    }
}

impl IconCanvas for AppKitCanvas<'_> {
    fn polyline(&mut self, points: &[(f32, f32)], closed: bool) {
        let Some((first, rest)) = points.split_first() else {
            return;
        };
        let path = NSBezierPath::bezierPath();
        path.setLineWidth(self.line_width);
        path.setLineCapStyle(NSLineCapStyle::Round);
        path.setLineJoinStyle(NSLineJoinStyle::Round);
        path.moveToPoint(self.at(first.0, first.1));
        for &(x, y) in rest {
            path.lineToPoint(self.at(x, y));
        }
        if closed {
            path.closePath();
        }
        self.ink.setStroke();
        path.stroke();
    }

    fn circle(&mut self, x: f32, y: f32, r: f32) {
        let c = self.at(x, y);
        let rad = r as f64 * self.unit;
        let rect = CGRect {
            origin: CGPoint { x: c.x - rad, y: c.y - rad },
            size: CGSize { width: rad * 2.0, height: rad * 2.0 },
        };
        let path = NSBezierPath::bezierPathWithOvalInRect(rect);
        path.setLineWidth(self.line_width);
        self.ink.setStroke();
        path.stroke();
    }

    fn dot(&mut self, x: f32, y: f32, r: f32) {
        let c = self.at(x, y);
        let rad = r as f64 * self.unit;
        let rect = CGRect {
            origin: CGPoint { x: c.x - rad, y: c.y - rad },
            size: CGSize { width: rad * 2.0, height: rad * 2.0 },
        };
        self.ink.setFill();
        NSBezierPath::bezierPathWithOvalInRect(rect).fill();
    }
}

/// Draws `icon` inside a flipped coordinate system centred at `centre` at `size` points.
pub(super) fn draw_icon(icon: Icon, centre: CGPoint, size: f64, ink: &NSColor) {
    let unit = size / 24.0;
    let mut canvas = AppKitCanvas {
        centre,
        unit,
        line_width: (1.75 * unit).max(0.9),
        ink,
    };
    icons::stroke_icon(icon, &mut canvas);
}

/// Draws the design system's down-chevron inside a flipped coordinate system.
pub(super) fn draw_chevron(centre: CGPoint, size: f64, ink: &NSColor) {
    let unit = size / 24.0;
    let mut canvas = AppKitCanvas {
        centre,
        unit,
        line_width: (1.75 * unit).max(0.85),
        ink,
    };
    canvas.polyline(&icons::CHEVRON_DOWN, false);
}
