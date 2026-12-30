//! Native macOS printing (`File > Print…`, ⌘P) through AppKit's `NSPrintOperation` and `NSPrintInfo`.
//!
//! AppKit presents the system Print sheet (printers, presets, copies, page range, two-sided,
//! orientation, scale, live preview, and Save as PDF) and asks `PrintView` to draw each chosen page.
//! Each page is rendered on the document thread via `Engine::render_for_print` (up to 300 dpi for
//! printing, 144 dpi for the on-screen preview) and fitted onto the sheet's imageable area.

use std::cell::RefCell;
use std::sync::mpsc;

use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSColor, NSGraphicsContext, NSPrintInfo, NSPrintOperation, NSPrintPanelOptions, NSRectFill, NSResponder, NSView,
};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGContext, CGImage, CGInterpolationQuality};
use objc2_foundation::{NSObject, NSRange};
use rogeha_core::{PageImage, Request};

use super::document::{self, file_name, with};
use super::ns;

/// Target resolution for final print / Save as PDF, and for the live preview in the Print sheet.
const PRINT_DPI: f32 = 300.0;
const PREVIEW_DPI: f32 = 144.0;
/// Cap rendered pixels per page so huge poster pages cannot exhaust memory.
const MAX_PRINT_PIXELS: f64 = 24_000_000.0;
const MAX_PREVIEW_PIXELS: f64 = 4_000_000.0;

// ----- Pure helpers (unit-tested) -----

/// The rectangle of 0-based `page` inside `PrintView` (one sheet tall per page).
fn page_rect(page: usize, sheet_w: f64, sheet_h: f64) -> CGRect {
    CGRect { origin: CGPoint { x: 0.0, y: page as f64 * sheet_h }, size: CGSize { width: sheet_w, height: sheet_h } }
}

/// Computes the largest centered rectangle inside `area` for a `page_w × page_h` page,
/// returning `(rect, rotated_90)` where `rotated_90` is true when turning the page a quarter
/// turn fits the paper better (e.g. a landscape page on portrait paper).
fn fit_page(page_w: f64, page_h: f64, area: CGRect) -> (CGRect, bool) {
    if page_w <= 0.0 || page_h <= 0.0 || area.size.width <= 0.0 || area.size.height <= 0.0 {
        return (area, false);
    }
    let s_normal = (area.size.width / page_w).min(area.size.height / page_h);
    let s_rot = (area.size.width / page_h).min(area.size.height / page_w);
    let rotated = s_rot > s_normal * 1.02;
    let (w, h) = if rotated { (page_h * s_rot, page_w * s_rot) } else { (page_w * s_normal, page_h * s_normal) };
    let r = CGRect {
        origin: CGPoint {
            x: area.origin.x + (area.size.width - w) / 2.0,
            y: area.origin.y + (area.size.height - h) / 2.0,
        },
        size: CGSize { width: w, height: h },
    };
    (r, rotated)
}

/// Scale factor (`pixels / point`) for `target_dpi`, capped so total pixels stay within `max_pixels`.
fn render_scale(page_w: f32, page_h: f32, target_dpi: f32, max_pixels: f64) -> f32 {
    let base = (target_dpi / 72.0).max(0.5);
    let area = (page_w as f64).max(1.0) * (page_h as f64).max(1.0);
    let cap = (max_pixels / area).sqrt() as f32;
    base.min(cap).max(0.5)
}

// ----- Paginated NSView for NSPrintOperation -----

struct PrintIvars {
    doc_id: usize,
    page_sizes: Vec<(f32, f32)>,
    sheet_w: f64,
    sheet_h: f64,
    printable: CGRect,
    /// Last rendered `(page_index, is_preview, image)` to keep preview redraws instant.
    cache: RefCell<Option<(usize, bool, CFRetained<CGImage>)>>,
}

define_class!(
    // SAFETY: NSView may be subclassed; PrintIvars' fields are standard Rust types.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "RogehaReaderPrintView"]
    #[ivars = PrintIvars]
    struct PrintView;

    impl PrintView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(knowsPageRange:))]
        fn knows_page_range(&self, range: *mut NSRange) -> bool {
            if !range.is_null() {
                // SAFETY: AppKit passes a valid pointer to an NSRange out-parameter.
                unsafe {
                    *range = NSRange { location: 1, length: self.ivars().page_sizes.len() };
                }
            }
            true
        }

        #[unsafe(method(rectForPage:))]
        fn rect_for_page(&self, page: isize) -> CGRect {
            let iv = self.ivars();
            let idx = page.saturating_sub(1).max(0) as usize;
            page_rect(idx, iv.sheet_w, iv.sheet_h)
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: CGRect) {
            draw(self, dirty);
        }
    }
);

impl PrintView {
    fn new(mtm: MainThreadMarker, ivars: PrintIvars) -> Retained<Self> {
        let total_h = (ivars.sheet_h * ivars.page_sizes.len().max(1) as f64).max(1.0);
        let frame = CGRect { origin: CGPoint::ZERO, size: CGSize { width: ivars.sheet_w, height: total_h } };
        let this = Self::alloc(mtm).set_ivars(ivars);
        // SAFETY: NSView's designated initialiser.
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

fn draw(view: &PrintView, dirty: CGRect) {
    let iv = view.ivars();
    if iv.sheet_h <= 0.0 || iv.page_sizes.is_empty() {
        return;
    }
    let page = ((dirty.origin.y + dirty.size.height * 0.5) / iv.sheet_h).floor().max(0.0) as usize;
    let Some(&(pw, ph)) = iv.page_sizes.get(page) else { return };

    NSColor::whiteColor().set();
    NSRectFill(dirty);

    let is_preview = NSGraphicsContext::currentContextDrawingToScreen();
    let image = cached_or_render(iv, page, pw, ph, is_preview);
    let Some(image) = image else { return };
    let Some(ctx) = NSGraphicsContext::currentContext().map(|c| c.CGContext()) else { return };

    // Local printable box inside this page's strip.
    let area = CGRect {
        origin: CGPoint { x: iv.printable.origin.x, y: page as f64 * iv.sheet_h + iv.printable.origin.y },
        size: iv.printable.size,
    };
    let (target, rotated) = fit_page(pw as f64, ph as f64, area);

    CGContext::save_g_state(Some(&ctx));
    CGContext::set_interpolation_quality(Some(&ctx), CGInterpolationQuality::High);
    if rotated {
        let cx = target.origin.x + target.size.width / 2.0;
        let cy = target.origin.y + target.size.height / 2.0;
        CGContext::translate_ctm(Some(&ctx), cx, cy);
        // Flip back (view is flipped) and rotate 90 degrees clockwise.
        CGContext::scale_ctm(Some(&ctx), 1.0, -1.0);
        CGContext::rotate_ctm(Some(&ctx), -std::f64::consts::FRAC_PI_2);
        let draw_box = CGRect {
            origin: CGPoint { x: -target.size.height / 2.0, y: -target.size.width / 2.0 },
            size: CGSize { width: target.size.height, height: target.size.width },
        };
        CGContext::draw_image(Some(&ctx), draw_box, Some(&image));
    } else {
        CGContext::translate_ctm(Some(&ctx), target.origin.x, target.origin.y + target.size.height);
        CGContext::scale_ctm(Some(&ctx), 1.0, -1.0);
        CGContext::draw_image(Some(&ctx), CGRect { origin: CGPoint::ZERO, size: target.size }, Some(&image));
    }
    CGContext::restore_g_state(Some(&ctx));
}

fn cached_or_render(iv: &PrintIvars, page: usize, pw: f32, ph: f32, is_preview: bool) -> Option<CFRetained<CGImage>> {
    if let Some((cached_page, cached_preview, img)) = iv.cache.borrow().as_ref()
        && *cached_page == page
        && *cached_preview == is_preview
    {
        return Some(img.clone());
    }
    let scale = if is_preview {
        render_scale(pw, ph, PREVIEW_DPI, MAX_PREVIEW_PIXELS)
    } else {
        render_scale(pw, ph, PRINT_DPI, MAX_PRINT_PIXELS)
    };
    let (tx, rx) = mpsc::sync_channel::<Result<PageImage, String>>(1);
    let sent = with(iv.doc_id, |d| {
        d.worker.send(Request::WithEngine(Box::new(move |engine| {
            let res = engine.render_for_print(page, scale, true);
            let _ = tx.send(res);
            Ok(String::new())
        })));
    })
    .is_some();
    if !sent {
        return None;
    }
    let img = rx.recv().ok()?.ok()?;
    let cg = document::cg_image_xrgb(&img)?;
    *iv.cache.borrow_mut() = Some((page, is_preview, cg.clone()));
    Some(cg)
}

// ----- Public entry points -----

pub(super) fn can_print(id: usize) -> bool {
    with(id, |d| d.info.as_ref().is_some_and(|i| !i.page_sizes.is_empty())).unwrap_or(false)
}

/// File > Print… (⌘P): opens the native macOS Print sheet on the document window.
pub(super) fn show(id: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    super::forms::finish(id, true);
    let info = with(id, |d| {
        let doc = d.info.as_ref()?;
        if doc.page_sizes.is_empty() {
            return None;
        }
        Some((d.window.clone(), file_name(&d.path), doc.page_sizes.clone()))
    })
    .flatten();
    let Some((window, title, page_sizes)) = info else { return };

    let print_info = NSPrintInfo::sharedPrintInfo();
    print_info.setTopMargin(0.0);
    print_info.setBottomMargin(0.0);
    print_info.setLeftMargin(0.0);
    print_info.setRightMargin(0.0);
    print_info.setHorizontallyCentered(false);
    print_info.setVerticallyCentered(false);

    let paper = print_info.paperSize();
    let sheet_w = paper.width.max(100.0);
    let sheet_h = paper.height.max(100.0);
    let bounds = print_info.imageablePageBounds();
    let printable = if bounds.size.width > 20.0 && bounds.size.height > 20.0 {
        bounds
    } else {
        CGRect { origin: CGPoint { x: 18.0, y: 18.0 }, size: CGSize { width: (sheet_w - 36.0).max(20.0), height: (sheet_h - 36.0).max(20.0) } }
    };

    let view = PrintView::new(
        mtm,
        PrintIvars { doc_id: id, page_sizes, sheet_w, sheet_h, printable, cache: RefCell::new(None) },
    );
    let op = NSPrintOperation::printOperationWithView_printInfo(&view, &print_info);
    op.setJobTitle(Some(&ns(&title)));
    op.setShowsPrintPanel(true);
    op.setShowsProgressPanel(true);
    let panel = op.printPanel();
    panel.setOptions(
        panel.options()
            | NSPrintPanelOptions::ShowsCopies
            | NSPrintPanelOptions::ShowsPageRange
            | NSPrintPanelOptions::ShowsPaperSize
            | NSPrintPanelOptions::ShowsOrientation
            | NSPrintPanelOptions::ShowsPreview,
    );
    // SAFETY: `window` is a live NSWindow; delegate/selector/context are null (no callback needed).
    unsafe {
        op.runOperationModalForWindow_delegate_didRunSelector_contextInfo(&window, None, None, std::ptr::null_mut());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_page_centers_portrait_and_rotates_landscape_on_portrait_paper() {
        let paper = CGRect { origin: CGPoint { x: 18.0, y: 18.0 }, size: CGSize { width: 576.0, height: 756.0 } };

        // Portrait page stays upright.
        let (r, rot) = fit_page(595.0, 842.0, paper);
        assert!(!rot);
        assert!(r.size.width <= paper.size.width + 0.01);
        assert!(r.size.height <= paper.size.height + 0.01);

        // Landscape page rotates 90° to fill portrait paper.
        let (r, rot) = fit_page(842.0, 595.0, paper);
        assert!(rot);
        assert!(r.size.height > r.size.width);
    }

    #[test]
    fn render_scale_caps_huge_pages_to_pixel_budget() {
        let normal = render_scale(595.0, 842.0, PRINT_DPI, MAX_PRINT_PIXELS);
        assert!((normal - PRINT_DPI / 72.0).abs() < 0.01);

        // A 20000 × 20000 pt poster is capped below PRINT_DPI / 72.
        let huge = render_scale(20_000.0, 20_000.0, PRINT_DPI, MAX_PRINT_PIXELS);
        assert!(huge < PRINT_DPI / 72.0);
        assert!(huge >= 0.5);
    }

    #[test]
    fn page_rect_stacks_sheets_vertically() {
        let r0 = page_rect(0, 612.0, 792.0);
        let r2 = page_rect(2, 612.0, 792.0);
        assert_eq!(r0.origin.y, 0.0);
        assert_eq!(r2.origin.y, 1584.0);
    }
}
