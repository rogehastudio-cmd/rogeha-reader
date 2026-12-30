//! Recovery copies: unsaved changes survive the reader being ended (a crash, Task Manager, a
//! power cut).
//!
//! While the open PDF has unsaved changes, a copy of it as it is now is written to the data
//! folder (`recovery\`), at most every few seconds, next to a small note naming the original
//! file and the reader that wrote it. The copy is removed when the changes are saved, undone,
//! or thrown away on purpose ("Don't save"). At the next start, a copy whose reader is no
//! longer running is offered: it is opened as "<name> (recovered).pdf" next to the original,
//! which is left as it is.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rogeha_core::Request;
use serde_json::{Value, json};

use super::ReaderApp;

/// How often the copy is brought up to date while changes keep coming.
const INTERVAL: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct Recovery {
    /// The document and the state of it that the last copy was written for.
    written: Option<(PathBuf, u64)>,
    last: Option<Instant>,
    /// Copies left by an earlier run were looked for.
    offered: bool,
}

fn folder() -> PathBuf {
    super::app_data_dir().join("recovery")
}

/// The copy and its note for a document, named after its path.
fn files(document: &Path) -> (PathBuf, PathBuf) {
    let name = document.to_string_lossy().to_lowercase();
    let key = name.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3));
    let dir = folder();
    (dir.join(format!("{key:016x}.pdf")), dir.join(format!("{key:016x}.json")))
}

/// Is the reader with this process number still running?
#[cfg(windows)]
fn running(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    // SAFETY: the handle is checked and closed.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut code = 0u32;
        let alive = GetExitCodeProcess(handle, &mut code) != 0 && code == STILL_ACTIVE as u32;
        CloseHandle(handle);
        alive
    }
}

#[cfg(unix)]
fn running(pid: u32) -> bool {
    // Signal 0 only asks whether the process exists. EPERM: it exists but is someone else's.
    let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
    // SAFETY: kill with signal 0 sends nothing; it only checks the process number.
    pid > 0 && (unsafe { libc::kill(pid, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
}

#[cfg(not(any(windows, unix)))]
fn running(_pid: u32) -> bool {
    false
}

/// "Statement.pdf" -> "Statement (recovered).pdf" next to it, or "(recovered 2)" and so on.
fn recovered_name(original: &Path) -> PathBuf {
    let stem = original.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Document".into());
    let folder = original.parent().filter(|f| f.is_dir()).map(Path::to_path_buf).unwrap_or_else(std::env::temp_dir);
    (1..1000)
        .map(|n| folder.join(if n == 1 { format!("{stem} (recovered).pdf") } else { format!("{stem} (recovered {n}).pdf") }))
        .find(|p| !p.exists())
        .unwrap_or_else(|| folder.join(format!("{stem} (recovered).pdf")))
}

pub(crate) fn forget(document: &Path) {
    let (copy, note) = files(document);
    let _ = std::fs::remove_file(copy);
    let _ = std::fs::remove_file(note);
}

/// Prepare a recovery note for `document` and return the path where `Request::WriteCopy` should write.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn prepare_copy(document: &Path) -> Option<PathBuf> {
    let (copy, note) = files(document);
    std::fs::create_dir_all(folder()).ok()?;
    let about = json!({ "document": document.to_string_lossy(), "pid": std::process::id() });
    let _ = super::write_file_safely(&note, about.to_string().as_bytes());
    Some(copy)
}

/// Orphaned recovery copies left by readers that are no longer running: `(original, copy, target)`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn orphaned_copies() -> Vec<(PathBuf, PathBuf, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(folder()) else { return Vec::new() };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let note = entry.path();
        if !note.extension().is_some_and(|x| x == "json") {
            continue;
        }
        let about = std::fs::read_to_string(&note).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
        let copy = note.with_extension("pdf");
        let (Some(document), pid) = (
            about.as_ref().and_then(|v| v["document"].as_str()).map(PathBuf::from),
            about.as_ref().and_then(|v| v["pid"].as_u64()).unwrap_or(0) as u32,
        ) else {
            let _ = std::fs::remove_file(&note);
            continue;
        };
        if pid != std::process::id() && running(pid) {
            continue;
        }
        if !copy.exists() {
            let _ = std::fs::remove_file(&note);
            continue;
        }
        let target = recovered_name(&document);
        out.push((document, copy, target));
    }
    out
}

impl ReaderApp {
    /// Once a frame: offer what an earlier run left, and keep the copy of the open document
    /// up to date.
    pub(super) fn recovery_tick(&mut self, ctx: &egui::Context) {
        if !std::mem::replace(&mut self.recovery.offered, true) && self.dev_steps.is_empty() && self.dev.screenshot.is_none() {
            self.offer_recovered();
        }
        let Some(doc) = &self.doc else { return };
        if !doc.is_pdf {
            return;
        }
        if !doc.dirty {
            // Saved or undone: the copy is not needed any more.
            if let Some((path, _)) = self.recovery.written.take() {
                forget(&path);
            }
            return;
        }
        let state = (doc.path.clone(), doc.generation);
        if self.recovery.written.as_ref() == Some(&state) {
            return;
        }
        if let Some(wait) = self.recovery.last.and_then(|t| INTERVAL.checked_sub(t.elapsed())) {
            ctx.request_repaint_after(wait);
            return;
        }
        let (copy, note) = files(&doc.path);
        if std::fs::create_dir_all(folder()).is_err() {
            return;
        }
        let about = json!({ "document": doc.path.to_string_lossy(), "pid": std::process::id() });
        let _ = super::write_file_safely(&note, about.to_string().as_bytes());
        self.worker.send(Request::WriteCopy { target: copy });
        self.recovery.written = Some(state);
        self.recovery.last = Some(Instant::now());
    }

    /// The changes in the open document are thrown away on purpose, or were saved.
    pub(super) fn recovery_forget(&mut self) {
        if let Some((path, _)) = self.recovery.written.take() {
            forget(&path);
        }
    }

    /// Copies left by a reader that was ended with unsaved changes: offer each one.
    fn offer_recovered(&mut self) {
        let Ok(entries) = std::fs::read_dir(folder()) else { return };
        let notes: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
        for note in notes {
            let about = std::fs::read_to_string(&note).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
            let copy = note.with_extension("pdf");
            let (Some(document), pid) = (
                about.as_ref().and_then(|v| v["document"].as_str()).map(PathBuf::from),
                about.as_ref().and_then(|v| v["pid"].as_u64()).unwrap_or(0) as u32,
            ) else {
                let _ = std::fs::remove_file(&note);
                continue;
            };
            if pid != std::process::id() && running(pid) {
                continue; // another reader is working on it right now
            }
            if !copy.exists() {
                let _ = std::fs::remove_file(&note);
                continue;
            }
            let name = document.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let target = recovered_name(&document);
            let answer = rfd::MessageDialog::new()
                .set_title("Recover unsaved changes?")
                .set_level(rfd::MessageLevel::Info)
                .set_description(format!(
                    "Rogeha Reader was ended while \u{201c}{name}\u{201d} had unsaved changes. A copy with those changes was kept.\n\n\
                     Yes opens it as \u{201c}{}\u{201d} next to the original, which stays as it is. No throws the changes away.",
                    target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
                ))
                .set_buttons(rfd::MessageButtons::YesNo)
                .show();
            if matches!(answer, rfd::MessageDialogResult::Yes) {
                match std::fs::copy(&copy, &target) {
                    Ok(_) => {
                        forget(&document);
                        self.request_open(target);
                        return; // one at a time: the next is offered at the next start
                    }
                    Err(e) => self.error(format!("Could not write {}: {e}. The recovered changes are kept for next time.", target.display())),
                }
            } else {
                forget(&document);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recovered_copy_is_named_after_the_original() {
        let dir = std::env::temp_dir().join(format!("rogeha-recovery-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let original = dir.join("Statement.pdf");
        assert_eq!(recovered_name(&original), dir.join("Statement (recovered).pdf"));
        std::fs::write(dir.join("Statement (recovered).pdf"), b"x").unwrap();
        assert_eq!(recovered_name(&original), dir.join("Statement (recovered 2).pdf"));
        assert_ne!(files(&original), files(&dir.join("Other.pdf")));
        assert_eq!(files(&original), files(&dir.join("STATEMENT.PDF")), "Windows paths ignore case");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
