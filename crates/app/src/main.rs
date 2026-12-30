// No console window on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
// `objc2::define_class!` on `WindowDelegate` expands many menu/control actions.
#![recursion_limit = "256"]

mod agent_host;
mod app;
mod icons;
mod install;
#[cfg(target_os = "macos")]
mod mac;
mod runner;
mod theme;

use std::path::PathBuf;
use std::time::Instant;

fn main() {
    let started = Instant::now();

    // Helper mode: `rogeha-reader --compress <in.pdf> <out.pdf> <preset>`.
    // The reader starts itself this way so a damaged file can only stop the helper.
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if args.get(1).is_some_and(|a| a == "--version") {
        println!("Rogeha Reader {}", app::version_text());
        return;
    }
    // Install-related modes: --register, --unregister, --uninstall (see install.rs).
    if let Some(code) = install::command_line(&args[1.min(args.len())..]) {
        std::process::exit(code);
    }
    if args.get(1).is_some_and(|a| a == "--compress") {
        std::process::exit(compress_helper(&args[2..]));
    }
    // Helper mode of the compressor itself: `rogeha-reader --subset-fonts <in.pdf> <out.pdf>`.
    if args.get(1).is_some_and(|a| a == "--subset-fonts") {
        let done = match &args[2..] {
            [input, output] => rogeha_core::subset_fonts(input.as_ref(), output.as_ref()).is_ok(),
            _ => false,
        };
        std::process::exit(if done { 0 } else { 1 });
    }
    // Helper mode: `rogeha-reader --ocr <in.pdf> <out.pdf> <language> <language data folder>`.
    if args.get(1).is_some_and(|a| a == "--ocr") {
        std::process::exit(ocr_helper(&args[2..]));
    }

    let mut file: Option<PathBuf> = None;
    // Every file named, for the Mac app (one window each); the shared window opens the first.
    let mut files: Vec<PathBuf> = Vec::new();
    // `--egui`: the shared window on a Mac too, which has every feature until the Mac app has them.
    let mut egui_window = !cfg!(target_os = "macos");
    let mut bench = false;
    let mut size = [1100.0, 820.0];
    let mut dev = app::DevOptions::default();
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--egui" {
            egui_window = true;
        } else if arg == "--bench" {
            bench = true;
        } else if arg == "--screenshot" {
            // Developer option: save the window contents as a PPM image, then exit.
            dev.screenshot = args.next().map(PathBuf::from);
        } else if arg == "--size" {
            // Developer option: the window's size in points, as WIDTHxHEIGHT (for screenshots).
            let given = args.next().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            if let Some((w, h)) = given.split_once('x') {
                if let (Ok(w), Ok(h)) = (w.parse::<f32>(), h.parse::<f32>()) {
                    size = [w, h];
                }
            }
        } else if arg == "--zoom" {
            // Developer option: draw everything this many times larger than the screen's own scaling.
            // `--size 2880x1620 --zoom 2` on a 100 % screen gives the picture `--size 1440x810` gives at 200 %.
            dev.zoom = args.next().and_then(|s| s.to_string_lossy().parse::<f32>().ok()).filter(|z| *z > 0.0);
        } else if arg == "--script" {
            // Developer option: actions to run before the screenshot, e.g. "page=3;rotate;find=text;ai".
            dev.script = args.next().map(|s| s.to_string_lossy().into_owned());
        } else if cfg!(target_os = "macos") && mac_option(&arg) {
            // A user default given as `-Name value` (AppKit reads these itself, e.g. `-Sidebar
            // TableOfContents`), or the process serial number older macOS adds: not a file.
            if !arg.to_string_lossy().starts_with("-psn_") {
                args.next();
            }
        } else {
            files.push(PathBuf::from(&arg));
            if file.is_none() {
                file = Some(PathBuf::from(arg));
            }
        }
    }

    #[cfg(target_os = "macos")]
    if !egui_window {
        mac::run(files);
        return;
    }
    let _ = (egui_window, files);

    let viewport = egui::ViewportBuilder::default()
        .with_title(install::app_name())
        .with_inner_size(size)
        .with_min_inner_size([420.0, 300.0])
        .with_drag_and_drop(true)
        // 64 x 64 RGBA, made from assets/rogeha-reader-icon.svg (the test copy's from
        // rogeha-reader-icon-test.svg, orange) with
        // `cargo run --release -p rogeha-core --example svg2rgba`.
        .with_icon(egui::IconData {
            rgba: if install::is_store_app() {
                include_bytes!("../assets/icon-64.rgba").to_vec()
            } else {
                include_bytes!("../assets/icon-64-test.rgba").to_vec()
            },
            width: 64,
            height: 64,
        });

    let result = runner::run(viewport, move |ctx| {
        app::ReaderApp::new(ctx, file, started, bench, dev)
    });
    if let Err(message) = result {
        rfd::MessageDialog::new()
            .set_title("Rogeha Reader")
            .set_description(format!("Rogeha Reader could not start:
{message}"))
            .show();
        std::process::exit(1);
    }
}

/// Runs one compression and reports the result as a JSON line on stdout.
fn compress_helper(args: &[std::ffi::OsString]) -> i32 {
    let result = match args {
        [input, output, preset] => {
            match rogeha_core::Preset::from_id(&preset.to_string_lossy()) {
                // This program is also the helper that trims fonts (--subset-fonts above).
                Some(preset) => rogeha_core::compress_pdf_with(input.as_ref(), output.as_ref(), preset, std::env::current_exe().ok().as_deref()),
                None => Err("Unknown preset (use high, balanced, small or tiny)".to_owned()),
            }
        }
        _ => Err("Usage: rogeha-reader --compress <in.pdf> <out.pdf> <high|balanced|small|tiny>".to_owned()),
    };
    match result {
        Ok(stats) => {
            println!(
                "{}",
                serde_json::json!({
                    "ok": true,
                    "before": stats.bytes_before,
                    "after": stats.bytes_after,
                    "pages": stats.pages,
                    "pages_restored": stats.pages_restored,
                    "images_untouched": stats.images_untouched,
                    "picture_bytes": stats.picture_bytes,
                    "picture_dpi": stats.picture_dpi,
                })
            );
            0
        }
        Err(message) => {
            println!("{}", serde_json::json!({ "ok": false, "error": message }));
            1
        }
    }
}

/// Runs OCR on one file. Prints a JSON line per page for progress, then the result.
fn ocr_helper(args: &[std::ffi::OsString]) -> i32 {
    use std::io::Write;
    let [input, output, language, data_dir] = args else {
        println!("{}", serde_json::json!({ "ok": false, "error": "Usage: rogeha-reader --ocr <in.pdf> <out.pdf> <language> <data folder>" }));
        return 1;
    };
    let result = rogeha_core::ocr_pdf(
        input.as_ref(),
        output.as_ref(),
        &language.to_string_lossy(),
        data_dir.as_ref(),
        |done, total| {
            println!("{}", serde_json::json!({ "page": done, "of": total }));
            let _ = std::io::stdout().flush();
        },
    );
    match result {
        Ok(stats) => {
            println!(
                "{}",
                serde_json::json!({
                    "ok": true,
                    "pages": stats.pages,
                    "recognised": stats.pages_recognised,
                    "with_text": stats.pages_with_text,
                    "words": stats.words,
                })
            );
            0
        }
        Err(message) => {
            println!("{}", serde_json::json!({ "ok": false, "error": message }));
            1
        }
    }
}

/// On a Mac, an argument of one dash and a name (`-Sidebar`) is AppKit's: a user default whose value
/// follows it. A file named like that can still be opened as `./-Sidebar`.
fn mac_option(arg: &std::ffi::OsStr) -> bool {
    let arg = arg.to_string_lossy();
    arg.len() > 1 && arg.starts_with('-') && !arg.starts_with("--")
}

#[cfg(test)]
mod tests {
    use super::mac_option;

    #[test]
    fn appkit_defaults_on_the_command_line_are_not_files() {
        assert!(mac_option("-Sidebar".as_ref()));
        assert!(mac_option("-psn_0_12345".as_ref()));
        assert!(!mac_option("--egui".as_ref()));
        assert!(!mac_option("-".as_ref()));
        assert!(!mac_option("book.pdf".as_ref()));
        assert!(!mac_option("./-Sidebar".as_ref()));
    }
}
