//! Where the pages go in a document window: one column, top to bottom, centred, with space around and
//! between them. All sizes are in points of the window; a page's size is its size in PDF points times
//! the zoom (1.0 = real size: one PDF point is one screen point).

/// Space around the column of pages, in points.
pub const PAD: f64 = 16.0;
/// Space between two pages, in points.
pub const GAP: f64 = 12.0;
/// The zoom range, and the steps of Zoom In and Zoom Out.
pub const MIN_ZOOM: f64 = 0.25;
pub const MAX_ZOOM: f64 = 4.0;
const STEPS: [f64; 15] = [0.25, 0.33, 0.5, 0.67, 0.75, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Layout {
    pub zoom: f64,
    pub pages: Vec<Rect>,
    /// The size of the whole column, at least the window's width.
    pub width: f64,
    pub height: f64,
    /// The space below each page (a gap, or a gap with the page number in it).
    pub gap: f64,
}

/// The pages of `sizes` (PDF points) at `zoom`, in a window `view_width` points wide.
pub fn layout(sizes: &[(f32, f32)], zoom: f64, view_width: f64) -> Layout {
    let widest = sizes.iter().map(|s| s.0 as f64).fold(0.0, f64::max) * zoom;
    // Within half a point counts as fitting: the zoom that fits a page to the window comes back from
    // a division a hair wider than the window, which would bring a horizontal scroll bar.
    let column = widest + 2.0 * PAD;
    let width = if column <= view_width + 0.5 { view_width } else { column.ceil() };
    let mut y = PAD;
    let pages = sizes
        .iter()
        .map(|&(w, h)| {
            let (w, h) = (w as f64 * zoom, h as f64 * zoom);
            let rect = Rect { x: ((width - w) / 2.0).round(), y, w, h };
            y += h + GAP;
            rect
        })
        .collect::<Vec<_>>();
    let height = if pages.is_empty() { 0.0 } else { y - GAP + PAD };
    Layout { zoom, pages, width, height, gap: GAP }
}

/// Pairs pages into spreads:
/// - `cover_alone == false`: `(0, 1), (2, 3), …` (Two pages)
/// - `cover_alone == true`: for 3+ pages, cover page 0 stands alone followed by `(1, 2)`,
///   `(3, 4)`, …; for 1–2 pages, they sit together on one row.
pub fn spreads_mode(count: usize, cover_alone: bool) -> Vec<(usize, Option<usize>)> {
    if count == 0 {
        return Vec::new();
    }
    if !cover_alone || count <= 2 {
        let mut out = Vec::with_capacity(count.div_ceil(2));
        let mut i = 0;
        while i < count {
            out.push((i, (i + 1 < count).then_some(i + 1)));
            i += 2;
        }
        return out;
    }
    let mut out = vec![(0, None)];
    let mut i = 1;
    while i < count {
        out.push((i, (i + 1 < count).then_some(i + 1)));
        i += 2;
    }
    out
}

/// Two-page spread layout: paired pages sit side by side centred in the window, with `GAP`
/// between them and between rows.
pub fn layout_spreads(sizes: &[(f32, f32)], zoom: f64, view_width: f64, cover_alone: bool) -> Layout {
    let rows = spreads_mode(sizes.len(), cover_alone);
    let widest = rows
        .iter()
        .map(|&(a, b)| match b {
            Some(b) => (sizes[a].0 as f64 + sizes[b].0 as f64) * zoom + GAP,
            None => sizes[a].0 as f64 * zoom,
        })
        .fold(0.0, f64::max);
    let column = widest + 2.0 * PAD;
    let width = if column <= view_width + 0.5 { view_width } else { column.ceil() };
    let mut pages = vec![Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 }; sizes.len()];
    let mut y = PAD;
    for (a, b) in rows {
        let (wa, ha) = (sizes[a].0 as f64 * zoom, sizes[a].1 as f64 * zoom);
        match b {
            Some(b) => {
                let (wb, hb) = (sizes[b].0 as f64 * zoom, sizes[b].1 as f64 * zoom);
                let row_w = wa + GAP + wb;
                let row_h = ha.max(hb);
                let left = ((width - row_w) / 2.0).round();
                pages[a] = Rect { x: left, y: y + ((row_h - ha) / 2.0).round(), w: wa, h: ha };
                pages[b] = Rect { x: left + wa + GAP, y: y + ((row_h - hb) / 2.0).round(), w: wb, h: hb };
                y += row_h + GAP;
            }
            None => {
                pages[a] = Rect { x: ((width - wa) / 2.0).round(), y, w: wa, h: ha };
                y += ha + GAP;
            }
        }
    }
    let height = if pages.is_empty() { 0.0 } else { y - GAP + PAD };
    Layout { zoom, pages, width, height, gap: GAP }
}

#[cfg(test)]
pub fn layout_two_page(sizes: &[(f32, f32)], zoom: f64, view_width: f64) -> Layout {
    layout_spreads(sizes, zoom, view_width, true)
}

/// The zoom at which the widest two-page spread fills a window `view_width` points wide.
pub fn fit_width_spreads(sizes: &[(f32, f32)], view_width: f64, cover_alone: bool) -> f64 {
    let rows = spreads_mode(sizes.len(), cover_alone);
    let mut best = MAX_ZOOM;
    let mut any = false;
    for (a, b) in rows {
        let (sum_w, extra) = match b {
            Some(b) => (sizes[a].0 as f64 + sizes[b].0 as f64, GAP),
            None => (sizes[a].0 as f64, 0.0),
        };
        if sum_w > 0.0 {
            any = true;
            let z = (view_width - 2.0 * PAD - extra) / sum_w;
            best = best.min(z);
        }
    }
    if !any {
        return 1.0;
    }
    best.clamp(MIN_ZOOM, MAX_ZOOM)
}

#[cfg(test)]
pub fn fit_width_two_page(sizes: &[(f32, f32)], view_width: f64) -> f64 {
    fit_width_spreads(sizes, view_width, true)
}

/// Space around the column of thumbnails in the sidebar, in points.
pub const THUMB_PAD: f64 = 12.0;
/// Below each thumbnail: room for its page number.
pub const THUMB_GAP: f64 = 26.0;
/// The largest a thumbnail is drawn, against its page's real size.
const THUMB_MAX_ZOOM: f64 = 0.5;

/// The sidebar's thumbnails: one column in a sidebar `view_width` points wide, the widest page as wide as
/// the sidebar allows and the others at the same scale, each with its page number below it.
pub fn thumbnails(sizes: &[(f32, f32)], view_width: f64) -> Layout {
    let widest = sizes.iter().map(|s| s.0 as f64).fold(0.0, f64::max);
    let room = (view_width - 2.0 * THUMB_PAD).max(16.0);
    let zoom = if widest > 0.0 { (room / widest).min(THUMB_MAX_ZOOM) } else { THUMB_MAX_ZOOM };
    let mut y = THUMB_PAD;
    let pages = sizes
        .iter()
        .map(|&(w, h)| {
            let (w, h) = ((w as f64 * zoom).round().max(1.0), (h as f64 * zoom).round().max(1.0));
            let rect = Rect { x: ((view_width - w) / 2.0).round(), y, w, h };
            y += h + THUMB_GAP;
            rect
        })
        .collect::<Vec<_>>();
    let height = if pages.is_empty() { 0.0 } else { y + THUMB_PAD / 2.0 };
    Layout { zoom, pages, width: view_width, height, gap: THUMB_GAP }
}

/// The zoom at which the widest page fills a window `view_width` points wide.
pub fn fit_width(sizes: &[(f32, f32)], view_width: f64) -> f64 {
    let widest = sizes.iter().map(|s| s.0 as f64).fold(0.0, f64::max);
    if widest <= 0.0 {
        return 1.0;
    }
    ((view_width - 2.0 * PAD) / widest).clamp(MIN_ZOOM, MAX_ZOOM)
}

/// The zoom at which the current page (or spread row) fits completely in `(view_width, view_height)`.
pub fn fit_page(
    sizes: &[(f32, f32)],
    current_page: usize,
    view_width: f64,
    view_height: f64,
    spread: Option<bool>,
) -> f64 {
    if sizes.is_empty() || view_width <= 0.0 || view_height <= 0.0 {
        return 1.0;
    }
    let current = current_page.min(sizes.len() - 1);
    let (row_w, row_h, extra_w) = match spread {
        None => (sizes[current].0 as f64, sizes[current].1 as f64, 0.0),
        Some(cover_alone) => {
            let rows = spreads_mode(sizes.len(), cover_alone);
            let (a, b) = rows
                .into_iter()
                .find(|&(a, b)| a == current || b == Some(current))
                .unwrap_or((current, None));
            match b {
                Some(b) => (
                    sizes[a].0 as f64 + sizes[b].0 as f64,
                    (sizes[a].1 as f64).max(sizes[b].1 as f64),
                    GAP,
                ),
                None => (sizes[a].0 as f64, sizes[a].1 as f64, 0.0),
            }
        }
    };
    if row_w <= 0.0 || row_h <= 0.0 {
        return 1.0;
    }
    let zw = (view_width - 2.0 * PAD - extra_w) / row_w;
    let zh = (view_height - 2.0 * PAD) / row_h;
    zw.min(zh).clamp(MIN_ZOOM, MAX_ZOOM)
}

/// The next zoom step up or down from `zoom`.
pub fn step(zoom: f64, up: bool) -> f64 {
    let next = if up {
        STEPS.iter().copied().find(|s| *s > zoom + 0.005)
    } else {
        STEPS.iter().rev().copied().find(|s| *s < zoom - 0.005)
    };
    next.unwrap_or(if up { MAX_ZOOM } else { MIN_ZOOM })
}

impl Layout {
    /// The page at height `y`: the first whose bottom (with the gap after it) is below `y`.
    pub fn page_at(&self, y: f64) -> usize {
        let i = self.pages.partition_point(|p| p.bottom() + self.gap <= y);
        i.min(self.pages.len().saturating_sub(1))
    }

    /// The page at point `(x, y)` (checking both x and y so two-page spreads pick the right page).
    pub fn page_at_point(&self, x: f64, y: f64) -> Option<usize> {
        self.pages
            .iter()
            .position(|r| x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.bottom())
    }

    /// The pages that reach into the band from `top` to `bottom`.
    pub fn pages_in(&self, top: f64, bottom: f64) -> std::ops::Range<usize> {
        let Some(first) = self.pages.iter().position(|p| p.bottom() + self.gap >= top) else {
            return self.pages.len()..self.pages.len();
        };
        let Some(last) = self.pages.iter().rposition(|p| p.y < bottom) else {
            return first..first;
        };
        if last < first {
            return first..first;
        }
        first..(last + 1)
    }

    /// A point as a page and a place on it (0..1 across and down), to keep it in view when the zoom
    /// or the window changes.
    pub fn anchor(&self, x: f64, y: f64) -> Option<(usize, f64, f64)> {
        let page = self.page_at(y);
        let r = self.pages.get(page)?;
        Some((page, (x - r.x) / r.w.max(1.0), (y - r.y) / r.h.max(1.0)))
    }

    /// Where an anchor is in this layout.
    pub fn point(&self, (page, fx, fy): (usize, f64, f64)) -> Option<(f64, f64)> {
        let r = self.pages.get(page)?;
        Some((r.x + fx * r.w, r.y + fy * r.h))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A4: (f32, f32) = (595.0, 842.0);

    #[test]
    fn pages_stack_in_one_centred_column() {
        let l = layout(&[A4, (842.0, 595.0)], 1.0, 1000.0);
        assert_eq!(l.width, 1000.0);
        assert_eq!(l.pages[0], Rect { x: 203.0, y: PAD, w: 595.0, h: 842.0 });
        assert_eq!(l.pages[1].y, PAD + 842.0 + GAP);
        assert_eq!(l.pages[1].x, 79.0);
        assert_eq!(l.height, PAD + 842.0 + GAP + 595.0 + PAD);
    }

    #[test]
    fn a_column_wider_than_the_window_widens_the_view() {
        let l = layout(&[A4], 2.0, 600.0);
        assert_eq!(l.width, 1190.0 + 2.0 * PAD);
        assert_eq!(l.pages[0].x, PAD);
    }

    #[test]
    fn pages_fitted_to_the_width_are_never_wider_than_the_window() {
        for view_width in [480.0, 593.0, 777.7, 1013.0, 1279.5] {
            for page in [A4, (612.0, 792.0), (419.53, 595.28), (1000.1, 700.0)] {
                let l = layout(&[page], fit_width(&[page], view_width), view_width);
                assert_eq!(l.width, view_width, "{page:?} in {view_width}");
            }
        }
    }

    #[test]
    fn fit_width_fills_the_window_inside_the_padding() {
        assert!((fit_width(&[A4], 595.0 + 2.0 * PAD) - 1.0).abs() < 1e-9);
        assert_eq!(fit_width(&[A4], 10.0), MIN_ZOOM);
        assert_eq!(fit_width(&[], 500.0), 1.0);
    }

    #[test]
    fn zoom_steps_go_to_the_next_round_value() {
        assert_eq!(step(1.0, true), 1.1);
        assert_eq!(step(1.0, false), 0.9);
        assert_eq!(step(1.03, true), 1.1);
        assert_eq!(step(1.03, false), 1.0);
        assert_eq!(step(MAX_ZOOM, true), MAX_ZOOM);
        assert_eq!(step(MIN_ZOOM, false), MIN_ZOOM);
    }

    #[test]
    fn the_page_at_a_height_and_the_pages_in_a_band() {
        let l = layout(&[A4, A4, A4], 1.0, 800.0);
        assert_eq!(l.page_at(0.0), 0);
        assert_eq!(l.page_at(PAD + 842.0 + GAP + 1.0), 1);
        assert_eq!(l.page_at(1e9), 2);
        assert_eq!(l.pages_in(0.0, 100.0), 0..1);
        assert_eq!(l.pages_in(800.0, 900.0), 0..2);
        assert_eq!(l.pages_in(1e9, 2e9), 3..3);
    }

    #[test]
    fn thumbnails_fit_the_sidebar_and_leave_room_for_page_numbers() {
        let l = thumbnails(&[A4, (842.0, 595.0), A4], 200.0);
        let room = 200.0 - 2.0 * THUMB_PAD;
        // The landscape page is the widest: it fills the sidebar, and the others share its scale.
        assert_eq!(l.pages[1].w, room);
        assert_eq!(l.pages[0].w, (595.0 * room / 842.0_f64).round());
        assert!(l.pages.iter().all(|p| p.x >= THUMB_PAD && p.x + p.w <= 200.0 - THUMB_PAD + 0.5));
        assert_eq!(l.pages[1].y, l.pages[0].bottom() + THUMB_GAP);
        assert!(l.height >= l.pages[2].bottom() + THUMB_GAP);
        // A click on a page number below a thumbnail counts as that page.
        assert_eq!(l.page_at(l.pages[0].bottom() + THUMB_GAP / 2.0), 0);
        // A wide sidebar does not blow small pages up past half their size.
        assert_eq!(thumbnails(&[A4], 2000.0).pages[0].w, 297.5_f64.round());
        assert_eq!(thumbnails(&[], 200.0).height, 0.0);
    }

    #[test]
    fn an_anchor_stays_on_the_same_spot_of_its_page_after_a_zoom() {
        let small = layout(&[A4, A4], 1.0, 800.0);
        let at = small.pages[1];
        let anchor = small.anchor(at.x + at.w / 2.0, at.y + at.h / 4.0).unwrap();
        assert_eq!(anchor.0, 1);
        let big = layout(&[A4, A4], 2.0, 800.0);
        let (x, y) = big.point(anchor).unwrap();
        let r = big.pages[1];
        assert!((x - (r.x + r.w / 2.0)).abs() < 1e-9 && (y - (r.y + r.h / 4.0)).abs() < 1e-9);
    }

    #[test]
    fn two_page_layout_pairs_pages_and_picks_left_or_right_on_click() {
        let l = layout_two_page(&[A4, A4, A4], 1.0, 1400.0);
        // Cover page 0 alone, pages 1 and 2 side-by-side on row 2.
        assert_eq!(l.pages[1].y, l.pages[2].y);
        assert!(l.pages[2].x > l.pages[1].x + l.pages[1].w);
        assert_eq!(l.page_at_point(l.pages[1].x + 10.0, l.pages[1].y + 10.0), Some(1));
        assert_eq!(l.page_at_point(l.pages[2].x + 10.0, l.pages[2].y + 10.0), Some(2));
        let z = fit_width_two_page(&[A4, A4, A4], 1240.0);
        let fitted = layout_two_page(&[A4, A4, A4], z, 1240.0);
        assert_eq!(fitted.width, 1240.0);

        // Spread without cover alone puts pages 0 and 1 together on the first row.
        let s = layout_spreads(&[A4, A4, A4], 1.0, 1400.0, false);
        assert_eq!(s.pages[0].y, s.pages[1].y);
        assert!(s.pages[2].y > s.pages[0].y);

        // Fit page scales a tall A4 sheet into the viewport height.
        let fp = fit_page(&[A4], 0, 1000.0, 842.0 + 2.0 * PAD, None);
        assert!((fp - 1.0).abs() < 1e-9);
    }
}
