//! What the Mac app remembers between launches: the recent files (File > Open Recent) with the page and
//! zoom each was left at, and the windows open when the app quit. They are kept in the same `state.json`
//! as the reader's other windows use (in the reader's data folder, or `ROGEHA_DATA_DIR`), in the same
//! form, so the egui window (`--egui`) and the Mac app share their recent files.
//!
//! The file is read again before each write and only the Mac app's own keys are changed; recent files
//! another reader wrote in the meantime are kept, after this one's.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::layout::{MAX_ZOOM, MIN_ZOOM};

/// As many recent files as the Windows reader keeps.
const MAX_RECENT: usize = 20;
/// The windows open at quit, for the next launch.
const WINDOWS_KEY: &str = "mac_windows";

/// A document and where the reader was in it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Place {
    pub path: PathBuf,
    /// The page at the top of the window (from 0).
    pub page: usize,
    /// The zoom set by the person, or `None` for fitted to the width.
    pub zoom: Option<f64>,
}

impl Place {
    fn to_json(&self) -> Value {
        json!({
            "path": self.path.to_string_lossy(),
            "page": self.page,
            "zoom": self.zoom.unwrap_or(1.0),
            "fit": if self.zoom.is_some() { "custom" } else { "width" },
            "view": "single",
        })
    }

    /// Reads a place as either reader wrote it. The egui window's "fit to page" has no Mac
    /// counterpart yet and opens fitted to the width.
    fn from_json(v: &Value) -> Option<Self> {
        let zoom = v.get("zoom").and_then(Value::as_f64).unwrap_or(1.0).clamp(MIN_ZOOM, MAX_ZOOM);
        Some(Self {
            path: PathBuf::from(v.get("path")?.as_str()?),
            page: v.get("page").and_then(Value::as_u64).unwrap_or(0) as usize,
            zoom: (v.get("fit").and_then(Value::as_str) == Some("custom")).then_some(zoom),
        })
    }
}

fn state_file() -> PathBuf {
    crate::app::app_data_dir().join("state.json")
}

fn read() -> Map<String, Value> {
    std::fs::read_to_string(state_file())
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| match v {
            Value::Object(map) => Some(map),
            _ => None,
        })
        .unwrap_or_default()
}

/// Changes the file with `change`, keeping every key it does not touch.
fn update(change: impl FnOnce(&mut Map<String, Value>)) {
    let mut state = read();
    change(&mut state);
    let dir = crate::app::app_data_dir();
    if std::fs::create_dir_all(&dir).is_ok() {
        let text = serde_json::to_string_pretty(&Value::Object(state)).unwrap_or_default();
        let _ = crate::app::write_file_safely(&state_file(), text.as_bytes());
    }
}

fn recent_in(state: &Map<String, Value>) -> Vec<Place> {
    state.get("recent").and_then(Value::as_array).map(|list| list.iter().filter_map(Place::from_json).collect()).unwrap_or_default()
}

/// The recent files, most recent first.
pub(super) fn recent() -> Vec<Place> {
    recent_in(&read())
}

/// Whether two paths name the same file: the same text, or the same file once links are followed (on a
/// Mac `/tmp` is `/private/tmp`, and the reader opens files by their real path).
fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// Where the reader was in `path` when it was last open.
pub(super) fn place_of(path: &Path) -> Option<Place> {
    recent().into_iter().find(|p| same_file(&p.path, path))
}

/// `place` at the top of `list`, without its older entry, the list cut to its length.
fn with_place(mut list: Vec<Place>, place: Place) -> Vec<Place> {
    list.retain(|p| !same_file(&p.path, &place.path));
    list.insert(0, place);
    list.truncate(MAX_RECENT);
    list
}

/// Puts a document at the top of the recent files, with the place it is at.
pub(super) fn remember(place: Place) {
    update(|state| {
        let list = with_place(recent_in(state), place);
        state.insert("recent".into(), list.iter().map(Place::to_json).collect());
    });
}

/// File > Open Recent > Clear Menu.
pub(super) fn clear_recent() {
    update(|state| {
        state.insert("recent".into(), json!([]));
    });
}

/// The windows open when the app quit, in order.
pub(super) fn open_windows() -> Vec<PathBuf> {
    read()
        .get(WINDOWS_KEY)
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(Value::as_str).map(PathBuf::from).collect())
        .unwrap_or_default()
}

/// The app is quitting: each window's place, and which windows were open.
pub(super) fn quitting(places: Vec<Place>) {
    update(|state| {
        let mut list = recent_in(state);
        // The first window ends up at the top.
        for place in places.iter().rev() {
            list = with_place(list, place.clone());
        }
        state.insert("recent".into(), list.iter().map(Place::to_json).collect());
        state.insert(WINDOWS_KEY.into(), places.iter().map(|p| Value::from(p.path.to_string_lossy())).collect());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(name: &str, page: usize) -> Place {
        Place { path: PathBuf::from(format!("/docs/{name}.pdf")), page, zoom: None }
    }

    #[test]
    fn a_place_reads_back_as_written() {
        for p in [place("a", 3), Place { zoom: Some(1.5), ..place("b", 0) }] {
            assert_eq!(Place::from_json(&p.to_json()), Some(p));
        }
    }

    #[test]
    fn places_the_egui_window_wrote_are_read() {
        let page_fit = json!({ "path": "/docs/c.pdf", "page": 4, "zoom": 0.8, "fit": "page", "view": "spread" });
        assert_eq!(Place::from_json(&page_fit), Some(place("c", 4)));
        let custom = json!({ "path": "/docs/d.pdf", "zoom": 9.0, "fit": "custom" });
        assert_eq!(Place::from_json(&custom).and_then(|p| p.zoom), Some(MAX_ZOOM));
        assert_eq!(Place::from_json(&json!({ "page": 1 })), None);
    }

    #[test]
    fn a_file_reached_through_a_link_is_the_same_file() {
        let dir = std::env::temp_dir().join(format!("rogeha-places-{}", std::process::id()));
        let real = dir.join("real");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("a.pdf"), b"%PDF").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&real, dir.join("link")).unwrap();
            let linked = Place { path: dir.join("link/a.pdf"), page: 3, zoom: None };
            assert!(same_file(&linked.path, &real.join("a.pdf")));
            let list = with_place(vec![linked], Place { path: real.join("a.pdf"), page: 5, zoom: None });
            assert_eq!(list.len(), 1);
            assert_eq!(list[0].page, 5);
        }
        assert!(!same_file(&real.join("a.pdf"), &real.join("b.pdf")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_latest_place_goes_to_the_top_once() {
        let list = vec![place("a", 1), place("b", 2), place("c", 3)];
        let list = with_place(list, place("b", 9));
        assert_eq!(list, vec![place("b", 9), place("a", 1), place("c", 3)]);
        let long: Vec<Place> = (0..MAX_RECENT).map(|i| place(&i.to_string(), 0)).collect();
        let long = with_place(long, place("new", 0));
        assert_eq!(long.len(), MAX_RECENT);
        assert_eq!(long[0], place("new", 0));
    }
}
