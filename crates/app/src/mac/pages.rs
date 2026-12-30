//! Page operations and combining PDFs in the Mac app: selecting one or several pages in the
//! thumbnails sidebar (click, ⌘-click, ⇧-click), dragging thumbnails to reorder pages, rotating
//! left/right (⌘L / ⌘R), moving pages up/down, deleting pages, and inserting pages from other PDFs.
//!
//! Every change goes through the document thread's existing requests (`Rotate`, `Delete`, `Reorder`,
//! `InsertPdfs`), so each action is one Undo step and saves cleanly.

use std::collections::BTreeSet;
use std::path::PathBuf;

use objc2::MainThreadMarker;
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSApplication, NSModalResponseOK, NSOpenPanel};
use objc2_foundation::{NSArray, NSURL};
use rogeha_core::Request;

use super::document::{self, Document, with};
use super::layout::Rect;
use super::ns;

/// Thumbnail selection and drag-to-reorder state for one document window.
#[derive(Default)]
pub(super) struct Pages {
    /// Pages explicitly selected in the thumbnails sidebar (0-based).
    pub(super) selected: BTreeSet<usize>,
    /// Where a Shift-click range starts.
    pub(super) anchor: Option<usize>,
    /// Mouse-down in the thumbnails sidebar: `(page, start_y)`.
    pub(super) pressed: Option<(usize, f64)>,
    /// True once a drag past the threshold is under way.
    pub(super) dragging: bool,
    /// Where the dragged pages would be inserted (`0..=page_count`).
    pub(super) drop_before: Option<usize>,
    /// Scroll to this page once the next `Event::Doc` arrives (after reorder/delete/insert).
    pub(super) pending_page: Option<usize>,
}

// ----- Pure helpers (unit-tested) -----

/// The pages an operation acts on: the selected thumbnails (clamped to `count`), or the current
/// page when nothing is explicitly selected.
pub(super) fn target_pages(selected: &BTreeSet<usize>, current: Option<usize>, count: usize) -> Vec<usize> {
    if count == 0 {
        return Vec::new();
    }
    let valid: Vec<usize> = selected.iter().copied().filter(|&p| p < count).collect();
    if !valid.is_empty() {
        valid
    } else {
        vec![current.unwrap_or(0).min(count - 1)]
    }
}

/// Updates `selected` and `anchor` for a click on `page` in the thumbnails sidebar.
pub(super) fn click_select(
    selected: &mut BTreeSet<usize>,
    anchor: &mut Option<usize>,
    current: Option<usize>,
    page: usize,
    cmd: bool,
    shift: bool,
) {
    if cmd {
        if !selected.remove(&page) {
            selected.insert(page);
        }
        *anchor = Some(page);
    } else if shift {
        let from = anchor.or(current).unwrap_or(page);
        *selected = (from.min(page)..=from.max(page)).collect();
    } else {
        selected.clear();
        selected.insert(page);
        *anchor = Some(page);
    }
}

/// Where `pages` end up when moved before index `before`: `(first_index, new_selection)`.
pub(super) fn reordered_selection(pages: &[usize], before: usize) -> (usize, BTreeSet<usize>) {
    let start = before - pages.iter().filter(|&&p| p < before).count();
    let sel = (start..start + pages.len()).collect();
    (start, sel)
}

/// True if moving `pages` before `before` leaves the page order unchanged.
pub(super) fn is_noop_reorder(pages: &[usize], before: usize) -> bool {
    if pages.is_empty() {
        return true;
    }
    let contiguous = pages.windows(2).all(|w| w[1] == w[0] + 1);
    contiguous && before >= pages[0] && before <= pages[pages.len() - 1] + 1
}

/// Which insertion slot (`0..=pages.len()`) a pointer at `y` in the thumbnail view corresponds to.
pub(super) fn drop_target(pages: &[Rect], gap: f64, y: f64) -> Option<usize> {
    if pages.is_empty() {
        return None;
    }
    for (i, r) in pages.iter().enumerate() {
        let mid = r.y + r.h / 2.0;
        if y < mid {
            return Some(i);
        }
        if y <= r.bottom() + gap {
            return Some(i + 1);
        }
    }
    Some(pages.len())
}

/// The y coordinate in the thumbnail view where the insertion bar for slot `before` is drawn.
pub(super) fn drop_line_y(pages: &[Rect], gap: f64, before: usize) -> Option<f64> {
    if pages.is_empty() {
        return None;
    }
    if before == 0 {
        Some((pages[0].y - gap / 4.0).max(2.0))
    } else if before >= pages.len() {
        Some(pages[pages.len() - 1].bottom() + gap * 0.75)
    } else {
        Some((pages[before - 1].bottom() + pages[before].y) / 2.0 + 6.0)
    }
}

/// Plain-language confirmation text for deleting `pages` (0-based).
pub(super) fn delete_description(pages: &[usize]) -> String {
    let numbers = pages.iter().map(|p| (p + 1).to_string()).collect::<Vec<_>>().join(", ");
    if pages.len() == 1 {
        format!("Delete page {numbers} from this document?\nThe file changes only when you save.")
    } else {
        format!("Delete pages {numbers} from this document?\nThe file changes only when you save.")
    }
}

// ----- Document actions -----

fn target(d: &Document) -> Vec<usize> {
    let count = d.info.as_ref().map(|i| i.page_sizes.len()).unwrap_or(0);
    target_pages(&d.pages.selected, d.shown, count)
}

pub(super) fn can_edit(id: usize) -> bool {
    with(id, |d| d.info.as_ref().is_some_and(|i| i.is_pdf && !i.page_sizes.is_empty())).unwrap_or(false)
}

pub(super) fn can_delete(id: usize) -> bool {
    with(id, |d| {
        let Some(info) = &d.info else { return false };
        if !info.is_pdf || info.page_sizes.len() <= 1 {
            return false;
        }
        let t = target(d);
        !t.is_empty() && t.len() < info.page_sizes.len()
    })
    .unwrap_or(false)
}

pub(super) fn can_move(id: usize, up: bool) -> bool {
    with(id, |d| {
        let Some(info) = &d.info else { return false };
        if !info.is_pdf || info.page_sizes.len() <= 1 {
            return false;
        }
        let t = target(d);
        if t.is_empty() {
            return false;
        }
        if up { t[0] > 0 } else { t[t.len() - 1] + 1 < info.page_sizes.len() }
    })
    .unwrap_or(false)
}

/// Tools > Rotate Left (⌘L) / Rotate Right (⌘R).
pub(super) fn rotate(id: usize, delta: i32) {
    super::forms::finish(id, true);
    with(id, |d| {
        if !d.info.as_ref().is_some_and(|i| i.is_pdf) {
            return;
        }
        let pages = target(d);
        if pages.is_empty() {
            return;
        }
        d.pages.pending_page = d.shown;
        d.worker.send(Request::Rotate { pages, delta });
    });
}

/// Tools > Move Page Up / Move Page Down.
pub(super) fn move_step(id: usize, up: bool) {
    let req = with(id, |d| {
        let info = d.info.as_ref()?;
        if !info.is_pdf {
            return None;
        }
        let pages = target(d);
        let first = *pages.first()?;
        let last = *pages.last()?;
        let before = if up {
            if first == 0 { return None; }
            first - 1
        } else {
            if last + 1 >= info.page_sizes.len() { return None; }
            last + 2
        };
        Some((pages, before))
    })
    .flatten();
    if let Some((pages, before)) = req {
        reorder(id, pages, before);
    }
}

/// Reorders `pages` before index `before`, keeping them selected at their new spot.
pub(super) fn reorder(id: usize, pages: Vec<usize>, before: usize) {
    if is_noop_reorder(&pages, before) {
        return;
    }
    super::forms::finish(id, true);
    with(id, |d| {
        if !d.info.as_ref().is_some_and(|i| i.is_pdf) {
            return;
        }
        let (start, sel) = reordered_selection(&pages, before);
        d.pages.selected = sel;
        d.pages.anchor = Some(start);
        d.pages.pending_page = Some(start);
        d.worker.send(Request::Reorder { pages, before });
    });
}

/// Tools > Delete Page… (or ⌫ / Edit > Delete when focus is in the thumbnails sidebar).
pub(super) fn delete(id: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let info = with(id, |d| {
        let doc = d.info.as_ref()?;
        if !doc.is_pdf {
            return None;
        }
        let pages = target(d);
        if pages.is_empty() || pages.len() >= doc.page_sizes.len() {
            return None;
        }
        Some((pages, doc.page_sizes.len()))
    })
    .flatten();
    let Some((pages, count)) = info else { return };

    let alert = NSAlert::new(mtm);
    alert.setMessageText(&ns(if pages.len() == 1 { "Delete page?" } else { "Delete pages?" }));
    alert.setInformativeText(&ns(&delete_description(&pages)));
    alert.addButtonWithTitle(&ns("Delete"));
    alert.addButtonWithTitle(&ns("Cancel"));
    NSApplication::sharedApplication(mtm).activate();
    if alert.runModal() != NSAlertFirstButtonReturn {
        return;
    }

    super::forms::finish(id, true);
    super::comments::close_editor(id);
    with(id, |d| {
        let next = pages[0].min(count.saturating_sub(pages.len() + 1));
        d.pages.selected.clear();
        d.pages.anchor = None;
        d.pages.pending_page = Some(next);
        d.worker.send(Request::Delete { pages });
    });
}

/// Tools > Insert Pages from File…: chooses one or more PDFs and inserts their pages after the
/// last selected page (or at the end when nothing is selected).
pub(super) fn insert_pdfs(id: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let ctx = with(id, |d| {
        let info = d.info.as_ref()?;
        if !info.is_pdf {
            return None;
        }
        let before = d.pages.selected.iter().next_back().map(|p| p + 1);
        Some((d.path.parent().map(|p| p.to_path_buf()), before, info.page_sizes.len()))
    })
    .flatten();
    let Some((folder, before, count)) = ctx else { return };

    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseDirectories(false);
    panel.setAllowsMultipleSelection(true);
    #[allow(deprecated)]
    panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&[ns("pdf")])));
    if let Some(folder) = folder {
        panel.setDirectoryURL(Some(&NSURL::fileURLWithPath(&ns(&folder.to_string_lossy()))));
    }
    if panel.runModal() != NSModalResponseOK {
        return;
    }
    let mut paths: Vec<PathBuf> = panel
        .URLs()
        .iter()
        .filter_map(|u| u.path().map(|p| PathBuf::from(p.to_string())))
        .collect();
    if paths.is_empty() {
        return;
    }
    paths.sort();

    super::forms::finish(id, true);
    with(id, |d| {
        d.pages.pending_page = Some(before.unwrap_or(count));
        d.worker.send(Request::InsertPdfs { paths, before });
    });
}

/// Selects all thumbnails in the sidebar (Edit > Select All while thumbnails have focus).
pub(super) fn select_all(id: usize) {
    with(id, |d| {
        let count = d.info.as_ref().map(|i| i.page_sizes.len()).unwrap_or(0);
        d.pages.selected = (0..count).collect();
        d.pages.anchor = (count > 0).then_some(0);
        d.sidebar.thumbs.setNeedsDisplay(true);
    });
}

/// Called after `Event::Doc`: clamps any stale selection and scrolls to `pending_page` if set.
pub(super) fn doc_updated(d: &mut Document, id: usize) {
    let count = d.info.as_ref().map(|i| i.page_sizes.len()).unwrap_or(0);
    d.pages.selected.retain(|&p| p < count);
    if let Some(page) = d.pages.pending_page.take() {
        let page = page.min(count.saturating_sub(1));
        dispatch2::DispatchQueue::main().exec_async(move || document::go_to_page(id, page));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(y: f64, h: f64) -> Rect {
        Rect { x: 20.0, y, w: 120.0, h }
    }

    #[test]
    fn target_pages_uses_selection_or_falls_back_to_current_page() {
        let empty = BTreeSet::new();
        assert_eq!(target_pages(&empty, Some(2), 5), vec![2]);
        assert_eq!(target_pages(&empty, None, 5), vec![0]);
        assert_eq!(target_pages(&empty, Some(9), 5), vec![4]);
        assert_eq!(target_pages(&empty, Some(0), 0), Vec::<usize>::new());

        let sel = BTreeSet::from([1, 3, 99]);
        assert_eq!(target_pages(&sel, Some(0), 5), vec![1, 3]);
    }

    #[test]
    fn click_select_supports_plain_command_and_shift() {
        let mut sel = BTreeSet::new();
        let mut anchor = None;

        click_select(&mut sel, &mut anchor, Some(0), 2, false, false);
        assert_eq!(sel, BTreeSet::from([2]));
        assert_eq!(anchor, Some(2));

        // Command-click adds, then removes.
        click_select(&mut sel, &mut anchor, Some(2), 4, true, false);
        assert_eq!(sel, BTreeSet::from([2, 4]));
        click_select(&mut sel, &mut anchor, Some(2), 2, true, false);
        assert_eq!(sel, BTreeSet::from([4]));

        // Shift-click selects contiguous range from anchor (2) to 5.
        click_select(&mut sel, &mut anchor, Some(0), 5, false, true);
        assert_eq!(sel, BTreeSet::from([2, 3, 4, 5]));
    }

    #[test]
    fn reorder_helpers_compute_new_positions_and_detect_noops() {
        assert!(is_noop_reorder(&[1], 1));
        assert!(is_noop_reorder(&[1], 2));
        assert!(is_noop_reorder(&[1, 2], 3));
        assert!(!is_noop_reorder(&[1], 0));
        assert!(!is_noop_reorder(&[1], 3));
        assert!(!is_noop_reorder(&[0, 2], 2));

        // Move pages [1, 3] before 0 -> land at [0, 1].
        assert_eq!(reordered_selection(&[1, 3], 0), (0, BTreeSet::from([0, 1])));
        // Move page [0] before 3 -> lands at [2].
        assert_eq!(reordered_selection(&[0], 3), (2, BTreeSet::from([2])));
    }

    #[test]
    fn drop_target_splits_each_thumbnail_at_its_middle() {
        let pages = [r(10.0, 100.0), r(136.0, 100.0), r(262.0, 100.0)];
        assert_eq!(drop_target(&pages, 26.0, 30.0), Some(0));
        assert_eq!(drop_target(&pages, 26.0, 90.0), Some(1));
        assert_eq!(drop_target(&pages, 26.0, 150.0), Some(1));
        assert_eq!(drop_target(&pages, 26.0, 220.0), Some(2));
        assert_eq!(drop_target(&pages, 26.0, 330.0), Some(3));
        assert!(drop_line_y(&pages, 26.0, 0).is_some());
        assert!(drop_line_y(&pages, 26.0, 2).is_some());
        assert!(drop_line_y(&pages, 26.0, 3).is_some());
    }

    #[test]
    fn delete_description_uses_singular_and_plural() {
        assert!(delete_description(&[0]).starts_with("Delete page 1 "));
        assert!(delete_description(&[0, 2]).starts_with("Delete pages 1, 3 "));
    }
}
