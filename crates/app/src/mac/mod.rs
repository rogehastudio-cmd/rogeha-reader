//! The macOS app, written in AppKit (through `objc2`) the way Rogeha Capture's Mac app is: a menu bar
//! with the usual Mac shortcuts, and one window per document. The document engine (`rogeha_core`) is the
//! same as on Windows; only the window around it is the Mac's own.
//!
//! The Mac app is built in steps (see `docs/ARCHITECTURE.md`, "The macOS app"). So far: open documents
//! from Finder, the File menu or the command line, scroll and zoom through them, the sidebar with
//! thumbnails and the table of contents, and Find. Editing and printing come in the next
//! steps. Until then `--egui` starts the reader's shared egui window instead, which has every feature
//! but is not a Mac app.

mod about;
mod assistant;
mod comments;
mod document;
mod dsign;
mod edit;
mod find;
mod forms;
mod layout;
mod pages;
mod places;
mod print;
mod redact;
mod sidebar;
mod sign;
mod statusbar;
mod studio;
mod toolbar;
mod tools;

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate,
    NSApplicationTerminateReply, NSEventModifierFlags, NSMenu, NSMenuDelegate, NSMenuItem, NSModalResponseOK,
    NSOpenPanel,
};
use objc2_foundation::{NSArray, NSNotification, NSObject, NSObjectProtocol, NSString, NSURL, NSUserDefaults};

pub(crate) use crate::install::app_name;

/// The kinds of file the reader opens, by extension (as in the Windows file associations).
pub(crate) const EXTENSIONS: [&str; 9] = ["pdf", "epub", "xps", "oxps", "cbz", "fb2", "mobi", "svg", "txt"];

fn ns(text: &str) -> Retained<NSString> {
    NSString::from_str(text)
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and Delegate implements no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "RogehaReaderAppDelegate"]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        /// A Mac app stays open with no window; the File menu opens the next document.
        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn should_terminate_after_last_window_closed(&self, _app: &NSApplication) -> bool {
            false
        }

        /// Files opened from Finder (double-click, Open With, dropped on the Dock icon), at start or later.
        #[unsafe(method(application:openURLs:))]
        fn open_urls(&self, _app: &NSApplication, urls: &NSArray<NSURL>) {
            for url in urls.iter() {
                if let Some(path) = url_path(&url) {
                    document::open(self.mtm(), path);
                }
            }
        }

        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish_launching(&self, _notification: &NSNotification) {
            // To the front, also when started from a terminal (which keeps the focus otherwise).
            #[allow(deprecated)]
            NSApplication::sharedApplication(self.mtm()).activateIgnoringOtherApps(true);
            offer_recovered(self.mtm());
            reopen_windows(self.mtm());
        }

        /// Quitting closes no window one by one: each document's place, and which were open, are
        /// written here.
        /// Quitting asks about each window with unsaved changes, as closing it would, and waits for the
        /// saves asked for.
        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _app: &NSApplication) -> NSApplicationTerminateReply {
            should_terminate()
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn will_terminate(&self, _notification: &NSNotification) {
            places::quitting(document::all_places());
        }

        /// AppKit asks this only when the app started without a file to open (Finder's files can arrive
        /// after the app has finished starting), and when the Dock icon is clicked with no window open.
        #[unsafe(method(applicationShouldOpenUntitledFile:))]
        fn should_open_untitled(&self, _app: &NSApplication) -> bool {
            true
        }

        /// No file came: show the open panel, as Preview does. Files from the command line are opened
        /// before AppKit asks, so they count.
        #[unsafe(method(applicationOpenUntitledFile:))]
        fn open_untitled(&self, _app: &NSApplication) -> bool {
            // After the launch has finished, not inside it: the panel runs its own event loop.
            dispatch2::DispatchQueue::main().exec_async(|| {
                if !document::any_open() {
                    choose_and_open();
                }
            });
            true
        }
    }

    /// File > Open Recent, filled each time it opens.
    unsafe impl NSMenuDelegate for Delegate {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            fill_recent(self.mtm(), menu);
        }
    }

    impl Delegate {
        #[unsafe(method(openRecent:))]
        fn open_recent(&self, sender: Option<&AnyObject>) {
            let index = sender.and_then(|s| s.downcast_ref::<NSMenuItem>()).map(|item| item.tag());
            let path = index.and_then(|i| RECENT.with(|r| r.borrow().get(usize::try_from(i).ok()?).cloned()));
            if let Some(path) = path {
                document::open(self.mtm(), path);
            }
        }

        #[unsafe(method(clearRecent:))]
        fn clear_recent(&self, _sender: Option<&AnyObject>) {
            places::clear_recent();
        }

        /// File > Open… (⌘O). The delegate is the last stop of the responder chain, so this works
        /// with or without a document window in front.
        #[unsafe(method(openDocument:))]
        fn open_document(&self, _sender: Option<&AnyObject>) {
            choose_and_open();
        }

        #[unsafe(method(showAboutWindow:))]
        fn show_about_window(&self, _sender: Option<&AnyObject>) {
            about::show(self.mtm());
            document::sync_all_toolbars();
        }
    }
);

impl Delegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: plain NSObject initialisation.
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}

thread_local! {
    /// Saves still under way before the app may quit.
    static SAVES_BEFORE_QUIT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn should_terminate() -> NSApplicationTerminateReply {
    let mut to_save = Vec::new();
    for (id, name, window) in document::dirty_documents() {
        window.makeKeyAndOrderFront(None);
        match edit::ask_save(&name) {
            edit::Choice::Cancel => return NSApplicationTerminateReply::TerminateCancel,
            edit::Choice::DontSave => document::forget_recovery(id),
            edit::Choice::Save => to_save.push(id),
        }
    }
    if to_save.is_empty() {
        return NSApplicationTerminateReply::TerminateNow;
    }
    SAVES_BEFORE_QUIT.with(|n| n.set(to_save.len()));
    for id in to_save {
        edit::save(id, edit::AfterSave::Quit);
    }
    NSApplicationTerminateReply::TerminateLater
}

/// A save asked for by quitting finished (or failed, which stops the quit).
pub(crate) fn save_done(ok: bool) {
    let left = SAVES_BEFORE_QUIT.with(|n| n.get());
    if left == 0 {
        return;
    }
    let left = if ok { left - 1 } else { 0 };
    SAVES_BEFORE_QUIT.with(|n| n.set(left));
    if let Some(mtm) = MainThreadMarker::new().filter(|_| left == 0) {
        NSApplication::sharedApplication(mtm).replyToApplicationShouldTerminate(ok);
    }
}

/// As many files as File > Open Recent shows.
const RECENT_IN_MENU: usize = 15;

thread_local! {
    /// The files in File > Open Recent, by their items' tags.
    static RECENT: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
}

/// Fills File > Open Recent with the recent files that still exist, then Clear Menu.
fn fill_recent(mtm: MainThreadMarker, menu: &NSMenu) {
    menu.removeAllItems();
    let paths: Vec<PathBuf> = places::recent().into_iter().map(|p| p.path).filter(|p| p.exists()).take(RECENT_IN_MENU).collect();
    let titles = recent_titles(&paths);
    for (i, (path, title)) in paths.iter().zip(titles).enumerate() {
        // SAFETY: no target: the action goes up the responder chain to the application delegate.
        let item = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &ns(&title), Some(sel!(openRecent:)), &ns("")) };
        item.setTag(i as isize);
        item.setToolTip(Some(&ns(&path.to_string_lossy())));
        menu.addItem(&item);
    }
    if !paths.is_empty() {
        menu.addItem(&NSMenuItem::separatorItem(mtm));
    }
    // With no action the item is greyed out, as Clear Menu is in an empty Open Recent.
    let action = (!paths.is_empty()).then_some(sel!(clearRecent:));
    // SAFETY: as above.
    let clear = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &ns("Clear Menu"), action, &ns("")) };
    menu.addItem(&clear);
    RECENT.with(|r| *r.borrow_mut() = paths);
}

/// The file names for Open Recent; two files of the same name also show their folders, as Finder's
/// own recent items do.
pub(super) fn recent_titles(paths: &[PathBuf]) -> Vec<String> {
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string_lossy().into_owned());
    paths
        .iter()
        .map(|p| {
            let same = paths.iter().filter(|q| name(q) == name(p)).count() > 1;
            let folder = p.parent().and_then(Path::file_name).map(|f| f.to_string_lossy().into_owned());
            match folder {
                Some(folder) if same => format!("{} \u{2014} {folder}", name(p)),
                _ => name(p),
            }
        })
        .collect()
}

/// Offers any recovery copies left behind by an earlier crash or forced quit.
fn offer_recovered(mtm: MainThreadMarker) {
    if std::env::var_os("ROGEHA_DATA_DIR").is_some() {
        return;
    }
    for (original, copy, target) in crate::app::orphaned_copies() {
        let name = original.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let target_name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&ns("Recover unsaved changes?"));
        alert.setInformativeText(&ns(&format!(
            "Rogeha Reader ended while \u{201c}{name}\u{201d} had unsaved changes. A copy with those changes was kept.\n\n\
             Recover opens it as \u{201c}{target_name}\u{201d} next to the original, which stays unchanged."
        )));
        alert.addButtonWithTitle(&ns("Recover"));
        alert.addButtonWithTitle(&ns("Discard"));
        if alert.runModal() == NSAlertFirstButtonReturn {
            if std::fs::copy(&copy, &target).is_ok() {
                crate::app::forget_recovery(&original);
                document::open(mtm, target);
            }
        } else {
            crate::app::forget_recovery(&original);
        }
    }
}

/// The windows open when the app last quit come back, as in Preview, when the person keeps windows
/// (System Settings > Desktop & Dock > "Close windows when quitting an application" off).
fn reopen_windows(mtm: MainThreadMarker) {
    if !NSUserDefaults::standardUserDefaults().boolForKey(&ns("NSQuitAlwaysKeepsWindows")) {
        return;
    }
    for path in places::open_windows().into_iter().filter(|p| p.exists()) {
        document::open(mtm, path);
    }
}

/// Shows the open panel and opens what was chosen, each file in its own window.
pub(super) fn choose_and_open() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseDirectories(false);
    panel.setAllowsMultipleSelection(true);
    let types: Vec<Retained<NSString>> = EXTENSIONS.iter().map(|e| ns(e)).collect();
    // File name extensions, as the older (still supported) call takes them; the newer one wants
    // Uniform Type Identifiers, which EPUB and the comic formats do not all have.
    #[allow(deprecated)]
    panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&types)));
    NSApplication::sharedApplication(mtm).activate();
    if panel.runModal() == NSModalResponseOK {
        for url in panel.URLs().iter() {
            if let Some(path) = url_path(&url) {
                document::open(mtm, path);
            }
        }
    }
}

fn url_path(url: &NSURL) -> Option<PathBuf> {
    url.path().map(|p| PathBuf::from(p.to_string()))
}

/// A message in a sheet-less alert (for errors that belong to no window).
pub(crate) fn message(title: &str, text: &str) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&ns(title));
    alert.setInformativeText(&ns(text));
    NSApplication::sharedApplication(mtm).activate();
    alert.runModal();
}

/// One menu entry: title, action (sent to the first responder that implements it), key, modifiers.
type MenuEntry = (&'static str, Option<objc2::runtime::Sel>, &'static str, NSEventModifierFlags);

fn main_menu(mtm: MainThreadMarker, delegate: &Delegate) -> (Retained<NSMenu>, Retained<NSMenu>) {
    let bar = NSMenu::new(mtm);
    let cmd = NSEventModifierFlags::Command;
    let opt_cmd = NSEventModifierFlags::Command | NSEventModifierFlags::Option;
    let ctrl_cmd = NSEventModifierFlags::Command | NSEventModifierFlags::Control;
    let shift_cmd = NSEventModifierFlags::Command | NSEventModifierFlags::Shift;
    let name = app_name();
    let about = format!("About {name}");
    let hide = format!("Hide {name}");
    let quit = format!("Quit {name}");
    // Arrow keys as menu keys: the characters AppKit uses for them.
    let (up, down) = ("\u{F700}", "\u{F701}");
    let menus: [(&str, Vec<MenuEntry>); 7] = [
        (name, vec![
            (leak(about), Some(sel!(showAboutWindow:)), "", cmd),
            ("-", None, "", cmd),
            (leak(hide), Some(sel!(hide:)), "h", cmd),
            ("Hide Others", Some(sel!(hideOtherApplications:)), "h", opt_cmd),
            ("Show All", Some(sel!(unhideAllApplications:)), "", cmd),
            ("-", None, "", cmd),
            (leak(quit), Some(sel!(terminate:)), "q", cmd),
        ]),
        ("File", vec![
            ("Open…", Some(sel!(openDocument:)), "o", cmd),
            ("-", None, "", cmd),
            ("Close", Some(sel!(performClose:)), "w", cmd),
            ("Save", Some(sel!(saveDocument:)), "s", cmd),
            ("Save As\u{2026}", Some(sel!(saveDocumentAs:)), "s", shift_cmd),
            ("-", None, "", cmd),
            ("Print\u{2026}", Some(sel!(printDocument:)), "p", cmd),
        ]),
        // Copy and Select All also work on the pages (the text of the page at the top); Cut and Paste
        // only in text boxes (the find field, the password question).
        ("Edit", vec![
            ("Undo", Some(sel!(undo:)), "z", cmd),
            ("Redo", Some(sel!(redo:)), "z", shift_cmd),
            ("-", None, "", cmd),
            ("Cut", Some(sel!(cut:)), "x", cmd),
            ("Copy", Some(sel!(copy:)), "c", cmd),
            ("Paste", Some(sel!(paste:)), "v", cmd),
            ("Delete", Some(sel!(delete:)), "", cmd),
            ("Select All", Some(sel!(selectAll:)), "a", cmd),
            ("-", None, "", cmd),
            ("Find…", Some(sel!(showFindBar:)), "f", cmd),
            ("Find Next", Some(sel!(findNextMatch:)), "g", cmd),
            ("Find Previous", Some(sel!(findPreviousMatch:)), "g", shift_cmd),
        ]),
        // Show Sidebar is the split view controller's own: it also names itself Hide Sidebar.
        ("View", vec![
            ("Show Sidebar", Some(sel!(toggleSidebar:)), "s", ctrl_cmd),
            ("Thumbnails", Some(sel!(showThumbnails:)), "2", opt_cmd),
            ("Table of Contents", Some(sel!(showContents:)), "3", opt_cmd),
            ("Comments", Some(sel!(showComments:)), "4", opt_cmd),
            ("-", None, "", cmd),
            ("Actual Size", Some(sel!(zoomToActualSize:)), "0", cmd),
            ("Zoom to Width", Some(sel!(zoomToFit:)), "9", cmd),
            ("Zoom to Fit Page", Some(sel!(zoomToFitPage:)), "0", opt_cmd),
            ("Zoom In", Some(sel!(zoomIn:)), "=", cmd),
            ("Zoom Out", Some(sel!(zoomOut:)), "-", cmd),
            ("-", None, "", cmd),
            ("Two Pages", Some(sel!(toggleTwoPages:)), "2", cmd),
            ("Dark Pages", Some(sel!(toggleDarkPages:)), "d", opt_cmd),
        ]),
        ("Go", vec![
            ("Back", Some(sel!(goBack:)), "[", cmd),
            ("Forward", Some(sel!(goForward:)), "]", cmd),
            ("-", None, "", cmd),
            ("Previous Page", Some(sel!(previousPage:)), up, opt_cmd),
            ("Next Page", Some(sel!(nextPage:)), down, opt_cmd),
            ("-", None, "", cmd),
            ("First Page", Some(sel!(firstPage:)), up, cmd),
            ("Last Page", Some(sel!(lastPage:)), down, cmd),
        ]),
        // Marks for the selected text and notes, as in Preview's Tools > Annotate. Only PDFs keep them.
        ("Tools", vec![
            ("Highlight Text", Some(sel!(highlightText:)), "h", ctrl_cmd),
            ("Underline Text", Some(sel!(underlineText:)), "u", ctrl_cmd),
            ("Strike Through Text", Some(sel!(strikeThroughText:)), "", cmd),
            ("-", None, "", cmd),
            ("Add Note", Some(sel!(addNote:)), "n", ctrl_cmd),
            ("Comment on Selected Text", Some(sel!(commentOnSelectedText:)), "", cmd),
            ("-", None, "", cmd),
            ("Sign\u{2026}", Some(sel!(showSignSheet:)), "", cmd),
            ("Sign with Certificate\u{2026}", Some(sel!(showCertSignSheet:)), "", cmd),
            ("Signatures\u{2026}", Some(sel!(showSignaturesSheet:)), "", cmd),
            ("-", None, "", cmd),
            ("Rotate Left", Some(sel!(rotatePagesLeft:)), "l", cmd),
            ("Rotate Right", Some(sel!(rotatePagesRight:)), "r", cmd),
            ("Move Page Up", Some(sel!(movePagesUp:)), "[", opt_cmd),
            ("Move Page Down", Some(sel!(movePagesDown:)), "]", opt_cmd),
            ("Delete Page\u{2026}", Some(sel!(deletePages:)), "", cmd),
            ("Insert Pages from File\u{2026}", Some(sel!(insertPdfs:)), "", cmd),
            ("-", None, "", cmd),
            ("Black Out (Redact)\u{2026}", Some(sel!(showRedactPanel:)), "", cmd),
            ("Compress PDF\u{2026}", Some(sel!(showCompressSheet:)), "", cmd),
            ("Recognize Text (OCR)\u{2026}", Some(sel!(showOcrSheet:)), "", cmd),
            ("-", None, "", cmd),
            ("Assistant", Some(sel!(toggleAssistant:)), "a", opt_cmd),
        ]),
        ("Window", vec![
            ("Minimize", Some(sel!(performMiniaturize:)), "m", cmd),
            ("Zoom", Some(sel!(performZoom:)), "", cmd),
            ("-", None, "", cmd),
            ("Bring All to Front", Some(sel!(arrangeInFront:)), "", cmd),
        ]),
    ];
    let mut window_menu = None;
    for (title, items) in menus {
        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &ns(title));
        let file = title == "File";
        for (name, action, key, modifiers) in items {
            if name == "-" {
                menu.addItem(&NSMenuItem::separatorItem(mtm));
                continue;
            }
            // SAFETY: no target: the action goes to the first responder that implements it.
            let item = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &ns(name), action, &ns(key)) };
            item.setKeyEquivalentModifierMask(modifiers);
            menu.addItem(&item);
            if file && action == Some(sel!(openDocument:)) {
                menu.addItem(&open_recent_item(mtm, delegate));
            }
        }
        let holder = NSMenuItem::new(mtm);
        holder.setSubmenu(Some(&menu));
        bar.addItem(&holder);
        if title == "Window" {
            window_menu = Some(menu);
        }
    }
    (bar, window_menu.expect("the Window menu is in the list"))
}

/// File > Open Recent: a submenu that the application delegate fills each time it opens.
fn open_recent_item(mtm: MainThreadMarker, delegate: &Delegate) -> Retained<NSMenuItem> {
    let recent = NSMenu::initWithTitle(NSMenu::alloc(mtm), &ns("Open Recent"));
    recent.setDelegate(Some(ProtocolObject::from_ref(delegate)));
    let holder = NSMenuItem::new(mtm);
    holder.setTitle(&ns("Open Recent"));
    holder.setSubmenu(Some(&recent));
    holder
}

/// Menu titles built at run time live as long as the app, which has one menu bar.
fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

/// Runs the Mac app until it quits. `files` come from the command line.
pub fn run(files: Vec<PathBuf>) {
    let mtm = MainThreadMarker::new().expect("the app starts on the main thread");
    studio::register_fonts();
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    let delegate = Delegate::new(mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    let (menu, window_menu) = main_menu(mtm, &delegate);
    app.setMainMenu(Some(&menu));
    app.setWindowsMenu(Some(&window_menu));
    for file in files {
        document::open(mtm, file);
    }
    app.run();
    drop(delegate);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_files_of_the_same_name_show_their_folders() {
        let paths = [PathBuf::from("/a/Report.pdf"), PathBuf::from("/b/Report.pdf"), PathBuf::from("/a/Book.epub")];
        assert_eq!(recent_titles(&paths), ["Report.pdf \u{2014} a", "Report.pdf \u{2014} b", "Book.epub"]);
    }
}
