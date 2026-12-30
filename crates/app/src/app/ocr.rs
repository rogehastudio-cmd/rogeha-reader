//! "Recognize text (OCR)" dialog. Like compression, the work runs in a helper process (this
//! program started with `--ocr`), which reports progress page by page.
//!
//! Language data is not shipped with the app. It is downloaded once per language, on request,
//! into the user's app data folder, and OCR then works offline.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};

use super::ReaderApp;
use super::stopper::Stopper;

/// (Tesseract code, name shown). The "fast" models from the Tesseract project, a few MB each.
pub(crate) const LANGUAGES: [(&str, &str); 8] = [
    ("eng", "English"),
    ("deu", "German"),
    ("fra", "French"),
    ("ita", "Italian"),
    ("spa", "Spanish"),
    ("por", "Portuguese"),
    ("nld", "Dutch"),
    ("pol", "Polish"),
];
/// A fixed release of the Tesseract project's "fast" language data, never the moving `main`
/// branch, so every file can be checked against the fingerprint below.
const DATA_URL: &str = "https://github.com/tesseract-ocr/tessdata_fast/raw/4.1.0";

/// SHA-256 of each language file in that release. A download that does not match is thrown
/// away, so a changed or damaged file is never used.
const FINGERPRINTS: [(&str, &str); 8] = [
    ("eng", "7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2"),
    ("deu", "19d219bbb6672c869d20a9636c6816a81eb9a71796cb93ebe0cb1530e2cdb22d"),
    ("fra", "ced037562e8c80c13122dece28dd477d399af80911a28791a66a63ac1e3445ca"),
    ("ita", "b8f89e1e785118dac4d51ae042c029a64edb5c3ee42ef73027a6d412748d8827"),
    ("spa", "6f2e04d02774a18f01bed44b1111f2cd7f3ba7ac9dc4373cd3f898a40ea6b464"),
    ("por", "c4932b937207a9514b7514d518b931a99938c02a28a5a5a553f8599ed58b7deb"),
    ("nld", "ced0e5e046a84c908a6aa7accbef9a232c4a5d9a8276691b81c6ee64d02963f6"),
    ("pol", "c4476cdbc0e33d898d32345122b7be1cbf85ace15f920f06c7714756e1ef79b2"),
];

/// Windows' own `curl`, by its full path, so a `curl.exe` placed in the current folder or
/// earlier on the PATH is never started instead.
fn curl() -> PathBuf {
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        let system = PathBuf::from(root).join("System32").join("curl.exe");
        if system.is_file() {
            return system;
        }
    }
    PathBuf::from("curl")
}

pub(crate) enum Msg {
    Progress(usize, usize),
    Done { recognised: u64, with_text: u64, words: u64, output: PathBuf },
    Failed(String),
    /// Cancel was pressed; nothing was written.
    Cancelled,
    Downloaded(Result<(), String>),
}

pub(super) struct OcrUi {
    pub open: bool,
    chosen: [bool; LANGUAGES.len()],
    running: Option<Receiver<Msg>>,
    stopper: Stopper,
    downloading: bool,
    progress: (usize, usize),
    outcome: Option<Msg>,
}

impl Default for OcrUi {
    fn default() -> Self {
        let mut chosen = [false; LANGUAGES.len()];
        chosen[0] = true;
        Self { open: false, chosen, running: None, stopper: Stopper::default(), downloading: false, progress: (0, 0), outcome: None }
    }
}

/// Where language data lives. `ROGEHA_TESSDATA` overrides it (for people who already have
/// Tesseract language files somewhere).
fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("ROGEHA_TESSDATA") {
        return PathBuf::from(dir);
    }
    super::app_data_dir().join("tessdata")
}

pub(crate) fn installed(code: &str) -> bool {
    data_dir().join(format!("{code}.traineddata")).is_file()
}

fn quiet(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// Fetch language files with the system's `curl` (part of Windows 10+, macOS and most Linux
/// systems), so the reader itself carries no networking code.
pub(crate) fn download(codes: Vec<&'static str>) -> Result<(), String> {
    let dir = data_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    for code in codes {
        let target = dir.join(format!("{code}.traineddata"));
        let partial = dir.join(format!("{code}.traineddata.part"));
        crate::agent_host::keep_files_out_of_helpers();
        let status = quiet(
            Command::new(curl())
                .args(["--location", "--fail", "--silent", "--show-error", "--output"])
                .arg(&partial)
                .arg(format!("{DATA_URL}/{code}.traineddata"))
                .stdin(Stdio::null()),
        )
        .status();
        let ok = matches!(status, Ok(s) if s.success())
            && std::fs::metadata(&partial).is_ok_and(|m| m.len() > 100_000);
        if !ok {
            let _ = std::fs::remove_file(&partial);
            return Err(format!(
                "Could not download the language data. Check your internet connection, or put {code}.traineddata into {}",
                dir.display()
            ));
        }
        let expected = FINGERPRINTS.iter().find(|(c, _)| *c == code).map(|(_, f)| *f);
        let actual = std::fs::read(&partial).map(|bytes| rogeha_core::sha256_hex(&bytes)).unwrap_or_default();
        if expected != Some(actual.as_str()) {
            let _ = std::fs::remove_file(&partial);
            return Err(format!(
                "The downloaded language data for {code} is not the expected file, so it was not used. Try again later, or put {code}.traineddata into {}",
                dir.display()
            ));
        }
        std::fs::rename(&partial, &target).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod fingerprint_tests {
    use super::*;

    #[test]
    fn every_language_offered_has_a_fingerprint() {
        for (code, _) in LANGUAGES {
            assert!(FINGERPRINTS.iter().any(|(c, f)| *c == code && f.len() == 64), "{code}");
        }
        // The hash itself, on a known value.
        assert_eq!(rogeha_core::sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}

pub(crate) fn run_helper(input: PathBuf, output: PathBuf, language: String, stopper: &Stopper, tx: &Sender<Msg>, wake: &dyn Fn()) -> Msg {
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => return Msg::Failed(e.to_string()),
    };
    let mut cmd = Command::new(exe);
    cmd.arg("--ocr").arg(&input).arg(&output).arg(&language).arg(data_dir());
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    crate::agent_host::keep_files_out_of_helpers();
    let stdout = match stopper.start(quiet(&mut cmd)) {
        Ok(out) => out,
        Err(e) => return Msg::Failed(format!("Could not start text recognition: {e}")),
    };
    let mut last = None;
    {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
            if let (Some(page), Some(of)) = (v["page"].as_u64(), v["of"].as_u64()) {
                let _ = tx.send(Msg::Progress(page as usize, of as usize));
                wake();
            } else {
                last = Some(v);
            }
        }
    }
    stopper.finish();
    if stopper.cancelled() {
        let _ = std::fs::remove_file(&output);
        return Msg::Cancelled;
    }
    match last {
        Some(v) if v["ok"].as_bool() == Some(true) => Msg::Done {
            recognised: v["recognised"].as_u64().unwrap_or(0),
            with_text: v["with_text"].as_u64().unwrap_or(0),
            words: v["words"].as_u64().unwrap_or(0),
            output,
        },
        Some(v) => Msg::Failed(v["error"].as_str().unwrap_or("Text recognition failed").to_owned()),
        None => {
            // The helper stopped without an answer: MuPDF gave up on the file.
            let _ = std::fs::remove_file(&output);
            Msg::Failed("The text in this file could not be recognized (it may be damaged).".into())
        }
    }
}

impl ReaderApp {
    fn ocr_language(&self) -> String {
        LANGUAGES
            .iter()
            .zip(self.ocr.chosen)
            .filter(|(_, on)| *on)
            .map(|((code, _), _)| *code)
            .collect::<Vec<_>>()
            .join("+")
    }

    pub(super) fn start_ocr(&mut self, ctx: &egui::Context, output: Option<PathBuf>) {
        let Some(doc) = &self.doc else { return };
        let input = doc.path.clone();
        let output = match output {
            Some(o) => o,
            None => {
                let stem = input.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let mut dialog = rfd::FileDialog::new()
                    .set_title("Save the searchable copy as")
                    .add_filter("PDF", &["pdf"])
                    .set_file_name(format!("{stem}-searchable.pdf"));
                if let Some(dir) = input.parent() {
                    dialog = dialog.set_directory(dir);
                }
                match dialog.save_file() {
                    Some(o) => o,
                    None => return,
                }
            }
        };
        if output == input {
            self.ocr.outcome = Some(Msg::Failed("Choose a different name: the original file is always kept.".into()));
            return;
        }
        let language = self.ocr_language();
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let stopper = Stopper::default();
        self.ocr.stopper = stopper.clone();
        std::thread::spawn(move || {
            let wake = || ctx.request_repaint();
            let result = run_helper(input, output, language, &stopper, &tx, &wake);
            let _ = tx.send(result);
            wake();
        });
        self.ocr.outcome = None;
        self.ocr.progress = (0, 0);
        self.ocr.running = Some(rx);
    }

    fn start_download(&mut self, ctx: &egui::Context, codes: Vec<&'static str>) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Downloaded(download(codes)));
            ctx.request_repaint();
        });
        self.ocr.outcome = None;
        self.ocr.downloading = true;
        self.ocr.running = Some(rx);
    }

    pub(super) fn ocr_window(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.ocr.running {
            let mut finished = false;
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    Msg::Progress(done, total) => self.ocr.progress = (done, total),
                    Msg::Downloaded(Ok(())) => finished = true,
                    Msg::Downloaded(Err(e)) => {
                        self.ocr.outcome = Some(Msg::Failed(e));
                        finished = true;
                    }
                    other => {
                        self.ocr.outcome = Some(other);
                        finished = true;
                    }
                }
            }
            if finished {
                self.ocr.running = None;
                self.ocr.downloading = false;
            }
        }
        if !self.ocr.open {
            return;
        }
        let dirty = self.is_dirty();
        let is_pdf = self.can_edit();
        let busy = self.ocr.running.is_some();
        let mut open = true;
        let (mut start, mut fetch) = (false, false);
        let mut open_result = None;
        egui::Window::new("Recognize text (OCR)")
            .id(egui::Id::unique("ocr-window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos(self.layer.clip.min + egui::Vec2::new(40.0, 30.0))
            .show(ctx, |ui| {
                ui.set_width(400.0);
                ui.label("Reads the text in scanned pages so you can search, select and copy it. The pages look exactly the same; the text is added as an invisible layer. You get a new file; the original is not changed.");
                ui.add_space(6.0);
                ui.label("Language of the document:");
                ui.add_enabled_ui(!busy, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for (i, (_, name)) in LANGUAGES.iter().enumerate() {
                            ui.checkbox(&mut self.ocr.chosen[i], *name);
                        }
                    });
                });
                let missing: Vec<&str> = LANGUAGES
                    .iter()
                    .zip(self.ocr.chosen)
                    .filter(|((code, _), on)| *on && !installed(code))
                    .map(|((_, name), _)| *name)
                    .collect();
                let any_chosen = self.ocr.chosen.iter().any(|c| *c);
                ui.add_space(8.0);
                if !is_pdf {
                    ui.label("Text recognition works on PDF files.");
                } else if dirty {
                    ui.label("Save your changes first, then recognize the text.");
                } else if busy && self.ocr.downloading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Downloading language data…");
                    });
                } else if busy {
                    let (done, total) = self.ocr.progress;
                    ui.horizontal(|ui| {
                        ui.spinner();
                        if total > 0 {
                            ui.label(format!("Reading page {} of {total}…", (done + 1).min(total)));
                        } else {
                            ui.label("Starting…");
                        }
                    });
                    if ui.button("Cancel").clicked() {
                        self.ocr.stopper.cancel();
                    }
                } else if !any_chosen {
                    ui.label("Choose at least one language.");
                } else if !missing.is_empty() {
                    ui.label(format!(
                        "Language data for {} is needed once (a few MB, from the Tesseract project on github.com). After that, text recognition works offline.",
                        missing.join(" and ")
                    ));
                    if ui.button("Download language data").clicked() {
                        fetch = true;
                    }
                } else if ui.button("Recognize text and save a copy…").clicked() {
                    start = true;
                }
                match &self.ocr.outcome {
                    Some(Msg::Done { recognised, with_text, words, output }) => {
                        ui.separator();
                        if *recognised > 0 {
                            ui.label(egui::RichText::new(format!("Recognized {words} words on {recognised} page(s).")).strong());
                        } else {
                            ui.label(egui::RichText::new("No pages needed text recognition.").strong());
                        }
                        if *with_text > 0 {
                            ui.label(format!("{with_text} page(s) already had text and were left as they are."));
                        }
                        ui.label(egui::RichText::new(output.display().to_string()).weak().small());
                        if ui.button("Open the searchable file").clicked() {
                            open_result = Some(output.clone());
                        }
                    }
                    Some(Msg::Failed(message)) => {
                        ui.separator();
                        ui.colored_label(ui.visuals().error_fg_color, message);
                    }
                    Some(Msg::Cancelled) => {
                        ui.separator();
                        ui.label("Cancelled. No copy was written; the original is unchanged.");
                    }
                    _ => {}
                }
            });
        if fetch {
            self.ocr_download_missing(ctx);
        }
        if start {
            self.start_ocr(ctx, None);
        }
        if let Some(path) = open_result {
            self.ocr.open = false;
            self.request_open(path);
        } else if !open {
            self.ocr.open = false;
        }
    }

    /// Download the data of every chosen language that is not installed yet.
    pub(super) fn ocr_download_missing(&mut self, ctx: &egui::Context) {
        let codes = LANGUAGES
            .iter()
            .zip(self.ocr.chosen)
            .filter(|((code, _), on)| *on && !installed(code))
            .map(|((code, _), _)| *code)
            .collect();
        self.start_download(ctx, codes);
    }

    /// For scripted checks: is OCR (or a language download) still running?
    pub(super) fn ocr_busy(&self) -> bool {
        self.ocr.running.is_some()
    }

    /// End text recognition that is running (the window's Cancel button, and the script step
    /// `cancel`). A language download is not a helper and runs to its end.
    pub(super) fn cancel_ocr(&self) {
        if self.ocr.running.is_some() && !self.ocr.downloading {
            self.ocr.stopper.cancel();
        }
    }
}
