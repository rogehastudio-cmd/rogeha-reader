# Rogeha Reader: architecture

How the reader is built and why. This document describes the code as it is; keep it true with every
build (see "Keeping this document current" at the end).

Last updated for version 1.1.123 (31 December 2026). The version in the Microsoft Store is 1.1.47
(published 1 December 2026); `package/store-listing.md` keeps the list of Store versions.

## In one paragraph

Rogeha Reader is a Windows desktop program written in Rust. The MuPDF library opens, draws, edits and
saves documents. The window is drawn by egui on the processor and handed to Windows as a plain picture,
with no browser engine and no graphics driver. The window never touches a document: a second thread
owns MuPDF and the two exchange messages. Work that can fail badly (compressing, text recognition) and
work that needs network code (the assistant) run in processes of their own.

## The parts

```
rogeha-reader.exe  (crates/app)                       rogeha-agent.exe  (crates/agent)
┌──────────────────────────────────────────────┐      ┌───────────────────────────────┐
│ GUI thread                                   │      │ The assistant                 │
│   runner.rs    window, event loop, frame     │ JSON │   Claude or OpenAI-compatible │
│   app.rs       toolbar, panels, page layout  │◄────►│   HTTP, TLS, the model loop   │
│   app/*.rs     one file per feature          │lines │   no access to files          │
│        │ Request ▲ Event   (channels)        │      └───────────────────────────────┘
│        ▼         │                           │
│ Document thread  (crates/core, worker.rs)    │      rogeha-reader.exe --compress …
│   Engine       the only owner of MuPDF       │      rogeha-reader.exe --subset-fonts …
│   engine.rs, annotations.rs, forms.rs, …     │      rogeha-reader.exe --ocr …
└──────────────────────────────────────────────┘      (the same program as a helper process)
```

| Crate | Builds | Job |
| --- | --- | --- |
| `crates/core` (`rogeha-core`) | a library | Everything about documents, with no GUI: the engine, the worker thread, and the page operations |
| `crates/app` (`rogeha-reader`) | `rogeha-reader.exe` | The window, and the helper modes of the same program |
| `crates/agent` (`rogeha-agent`) | `rogeha-agent.exe` | The assistant, started only when its panel is opened |
| `crates/setup` (`rogeha-setup`) | `rogeha-reader-setup.exe` | An installer that carries the other two; for internal testing only (see "Installing") |

The workspace builds the first three by default. The installer is built on request, after them, because
it embeds their program files.

## The document engine (`crates/core`)

| File | What it does |
| --- | --- |
| `engine.rs` | `Engine`: open (with a password if needed), page sizes, render a page, text, search, outline, links, rotate, delete, move, insert, save, undo and redo. Synchronous; lives on the document thread |
| `worker.rs` | The document thread. Owns the `Engine` and turns `Request`s from the window into `Event`s back |
| `annotations.rs` | Comments and markup as standard PDF annotations; text selection |
| `forms.rs` | Filling in forms (AcroForm): text fields, checkboxes, radio buttons, dropdowns |
| `signature.rs` | A drawn, typed or photographed signature stamped onto a page |
| `dsig.rs` | Digital signatures: signing with a PKCS#12 certificate, and verifying. Pure Rust (rsa, p256, p384, p521, sha1, p12-keystore) |
| `compress.rs` | Making PDFs smaller (see "Compression" below) |
| `redact.rs` | Blacking out areas for good (see "Blacking out" below) |
| `ocr.rs` | Text recognition with Tesseract, adding an invisible text layer |
| `fonts.rs` | Fonts installed in Windows, for documents that do not carry their own |
| `inuse.rs` | Which other programs have a file open (Windows' Restart Manager), asked before a save replaces it |

**MuPDF** comes through the `mupdf` crate (mupdf-rs 0.8, MuPDF 1.27), which builds the library from
source. Where its safe wrapper lacks something, the raw functions of `mupdf-sys` are used: the undo
journal, the image rewriter, font trimming, and making a font from mapped memory. Those places read the
raw pointer out of the wrapper's one-field structs, with a compile-time check that the struct still has
that size.

**File types.** The reader opens PDF, EPUB, FictionBook (FB2), MOBI, comic archives (CBZ), XPS and
OpenXPS. Editing, comments, forms, signing, blacking out, compressing and text recognition are for PDF
only; the other kinds are read-only.

**Undo and redo** use MuPDF's own journal. Every change goes through `Engine::edit`, which opens one
journal operation around it, so one user action is one undo step, and a change that fails is rolled back.
The history starts over when the document is saved, because saving reopens the file.

**Saving** writes the new file next to the old one (`<name>.rr-saving`), lets go of the open file, puts
the new one in its place and reopens it. Windows cannot replace a file another program holds open (a
second reader window, for example), so before letting go the engine asks Windows' Restart Manager which
programs have it open. If one does, the save stops with a plain message and the document in the window is
untouched: still unsaved, with its undo history. If the swap still fails (this reader's own other tab
holds the file), the reader carries on from the written copy, moved to the temporary folder: the changes
stay, still unsaved, but the undo history is lost. A failed save never loses a change.

Before the window leaves a document with unsaved changes (opening another one, switching tabs, closing
the tab or the window) it asks "Save them?". Before it saves changes into a digitally signed document
it says what that means and asks again (see "Digital signatures").

**Recovery copies** (`app/recovery.rs`). While a PDF has unsaved changes, the window has the document
thread write a copy of it as it is now (`Engine::write_copy`, which leaves the document, its undo history
and its file alone) to `recovery\` in the data folder, at most every ten seconds, with a small note naming
the original and the reader's process. The copy is removed when the changes are saved or undone, or
thrown away with "Don't save". At the next start, a copy whose reader is no longer running is offered: it
is opened as "<name> (recovered).pdf" next to the original, which stays as it is.

**Digital signatures** (`dsig.rs`). Signing uses SHA-256 and covers the whole file. Checking says, for
each signature, whether what was signed is unchanged, whether the certificate is self-made (anyone can
make one with any name), and whether something was added after signing; then it compares the file as it
was signed with the file now and names what was added (pages, changes to what a page shows, comments or
markup, form entries, a further signature; a turned or re-cut page counts as a change to what it shows). The status bar then says "Signed, then changed" in the
warning colour. A change inside the signed part makes the signature "not valid". Checking handles RSA
keys and elliptic-curve keys on the curves P-256, P-384 and P-521 (ECDSA), with SHA-1, SHA-256, SHA-384
or SHA-512; other keys, such as Ed25519, are shown as "cannot be checked in this version", with the
signer's name. Signing is done with RSA certificates only. Compressing or blacking out writes
the file anew, so the copy's signature no longer checks out; both windows say so for a signed document.

**Damaged files.** The engine reads the outline through MuPDF itself rather than the safe wrapper's
`outlines()`, which ends the process on an entry without a title; such an entry shows as "(no title)".

**Fonts.** When a document names a font it does not carry, MuPDF asks the reader. `fonts.rs` answers
from the registry's list of installed fonts on Windows and from `/System/Library/Fonts`, `/Library/Fonts`
and `~/Library/Fonts` on macOS (by family and style), plus script fallbacks for Chinese, Japanese, Korean,
Arabic, Hebrew, Indic scripts and symbols. Font files are mapped into memory (`MapViewOfFile` on Windows,
`mmap` on macOS), not read, so a 20 MB font costs almost nothing. On Linux MuPDF falls back to its
built-in fonts.

## The two threads

MuPDF documents must stay on one thread, and drawing a page can take a noticeable time. So:

- **The document thread** (`worker.rs`) owns the `Engine`. Nothing else calls MuPDF.
- **The GUI thread** sends a `Request` (`Open`, `Want` these pages, `Rotate`, `AddNote`, `Save`, …) and
  gets `Event`s back (`Doc`, `Page`, `Rendered` for thumbnails, `SearchResults`, `Saved`, `Error`, …).

The window asks for the pages on screen plus one ahead. A page arrives as red-green-blue bytes, exactly
as MuPDF drew it, and the window is repainted. A slow page delays that page, never the scroll. Requests
carry a generation number, so answers for a document that has since changed or closed are dropped.

For work that needs the engine but has no message of its own (printing), the window sends a closure with
`Request::WithEngine`.

## The window (`crates/app`)

**Drawn on the processor.** `runner.rs` runs the event loop (winit), lets egui lay out the UI, and draws
the frame in two layers into the window's own buffer (softbuffer):

1. the pages, copied straight from the page store into the frame;
2. the UI on top, by a software rasteriser for egui.

No graphics driver is loaded: on Windows a driver alone adds 60 to 100 MB to a program. The rasteriser's
cache is switched off, because it is a second picture of the whole window and drawing the reader's small
UI afresh takes the same time (about 6 ms a frame). Frames are drawn only when something changes.

**Where memory goes** (`app/pagestore.rs`). Rendered pages are most of what the reader holds.

- A page is kept as three bytes per dot and widened to the window's four while it is copied to the screen.
- Only pages on screen are kept as plain dots. The page read ahead and pages just passed are kept packed
  (LZ4) and unpacked when they scroll into view.

**One file per feature** under `app/`:

| File | Feature |
| --- | --- |
| `session.rs` | Tabs, recent files with the place in each, the password prompt, dark pages, translation |
| `navigate.rs` | Outline panel, clickable links, Back and Forward |
| `pages_panel.rs` | Thumbnails; reorder, rotate, delete, add PDFs |
| `comments.rs` | Selecting text, markup, notes, the Comments panel |
| `forms.rs` | Typing into fields on the page |
| `sign.rs`, `dsign.rs` | Signing by hand; signing with a certificate and checking signatures |
| `print.rs`, `printwin.rs` | Printing, and the Print window with its preview (see below) |
| `compress.rs`, `ocr.rs` | The Compress and Recognise text windows; both start a helper process |
| `stopper.rs` | Cancel for those helpers (see "Helper processes") |
| `redact.rs` | The Black out window: marking boxes by dragging, by text, or on every page |
| `assistant.rs` | The assistant panel; runs the tools the assistant asks for |
| `about.rs` | About, and the address of the Feature overview page (opened by the toolbar button only) |
| `recovery.rs` | Recovery copies of documents with unsaved changes (see "Saving") |
| `log.rs` | `log.txt` in the data folder: the version at each start and the error messages shown, with the time |

`icons.rs` draws the toolbar icons as vectors, `theme.rs` holds the Rogeha Studio design system's
colours and type, and `install.rs` registers the reader with Windows (see "Installing").

**Screen readers.** The window describes itself to screen readers (Narrator, NVDA) through AccessKit,
switched on in egui-winit; the description is only built once a screen reader asks for it. Toolbar
buttons, which show only an icon, tell it their names (`icons.rs`). Each page on screen is a document
element named "Page 2 of 5" that Tab reaches; while a screen reader is listening it holds the page's text
as one element per line, placed over the line (`Engine::page_lines`, asked for only then and kept per
document version), so the screen reader reads the page and moves through it line by line
(`navigate.rs`, `page_for_screen_readers`).

**Links in documents.** Only web and mail links are opened. Links to programs, files and network shares,
and launch actions, are refused.

**Tabs are light.** Only the tab in front holds its document. Switching tabs reopens the file at the
remembered page and zoom.

**One window per start.** Every start of the reader is its own window and its own process: a document
opened from File Explorer while a reader is open gets a new window, not a tab in the open one. This is
on purpose (decided 15 November 2026): separate windows can stand side by side, keep their search and
the assistant's conversation, and do not ask about unsaved changes in another document. Tabs are for
documents opened from inside the reader (Open, recent files, dropped files). Version 1.0.33 handed
documents to the open reader instead; that was taken back in 1.0.34.

## The macOS app (`crates/app/src/mac`)

The Mac app is being written the way Rogeha Capture's was: the document engine and the assistant are
shared, and the window around them is the Mac's own, in AppKit through `objc2`. On a Mac, `main.rs`
starts `mac::run` instead of the egui window; `--egui` starts the egui window there too, which has every
feature until the Mac app has them.

- `mac/studio.rs`: Rogeha Studio design tokens (`theme::tokens(dark)`), CoreText registration of the
  bundled IBM Plex font files (`IBMPlexSans`, `IBMPlexSans-SemiBold`, `IBMPlexMono`), and AppKit
  `NSBezierPath` rendering of `crate::icons::stroke_icon` so Windows and macOS draw identical vector
  icons and colour palettes across Light and Dark appearance.
- `mac/toolbar.rs`: top wrapped toolbar replicating the Windows toolbar order and controls (`Open`,
  `Recent ⌄`, `Save`, `Save As`, `Print`, `Zoom Out`, `%`, `Zoom In`, `Fit Width`, `Fit Page`,
  `View ⌄`, `Undo`, `Redo`, `Rotate Left/Right`, `Pages`, `Outline`, `Sign`, `Comments [N]`,
  `Tools ⌄`, `Find`, `Assistant`, `Features`, `About`) with `RADIUS_SM` bordered controls and
  `steel_500` active state.
- `mac/statusbar.rs`: 28 pt bottom status bar (`Page [ N ] of M | PDF`, `Unsaved changes`, clickable
  signature summary, and right-aligned form hint or transient status message).
- `mac/about.rs`: Rogeha Studio About window using the bundled cover banner SVG (`BANNER_LIGHT` /
  `BANNER_DARK`), rounded app icon, `version_text()`, clickable support/source/legal links, and `OK`.
- `mac/mod.rs`: the application, its delegate and the menu bar (app menu with About opening `mac/about.rs`,
  Hide and Quit; File with Open… ⌘O, Open Recent, Close ⌘W, Save ⌘S and Save As… ⇧⌘S; Edit with Undo ⌘Z,
  Redo ⇧⌘Z, Copy and Select All for the pages too, Delete for the chosen comment, Find… ⌘F, Find Next ⌘G
  and Find Previous ⇧⌘G; Tools with Highlight Text ⌃⌘H, Underline Text ⌃⌘U, Strike Through Text, Add Note ⌃⌘N,
  Comment on Selected Text and Sign…; View with Show Sidebar ⌃⌘S, Thumbnails ⌥⌘2, Table of Contents ⌥⌘3,
  Comments ⌥⌘4, Actual Size ⌘0, Zoom to Width ⌘9, Zoom to Fit Page ⌥⌘0, Zoom In ⌘= and Zoom Out ⌘−,
  Two Pages ⌘2 and Dark Pages ⌥⌘D; Go with Back ⌘[, Forward ⌘], Previous/Next ⌥⌘↑/↓ and First/Last ⌘↑/↓;
  Window). Menu items have
  no target, so their actions go up the responder chain: the window's delegate has the window's commands
  (so they work also with the focus in the find field or the sidebar), Show Sidebar toggles the split
  sidebar, and the application delegate has Open… and Open Recent. Open Recent is filled each
  time it opens (the delegate is its menu's delegate): the recent files that still exist, two of the same
  name with their folders, and Clear Menu. When the app quits, each window's place and the list of open
  windows are written (`applicationWillTerminate:`, as no window closes one by one then). At the next
  launch those windows come back when the person keeps windows at quit (System Settings > Desktop & Dock,
  the `NSQuitAlwaysKeepsWindows` default), as in Preview. Quitting with unsaved changes asks about each
  such window first (`applicationShouldTerminate:`) and, for those to be saved, answers "later" and quits
  once the document threads report them saved (or stays open if one fails). Files opened from Finder arrive at the delegate
  (`application:openURLs:`), sometimes only after the app has finished starting. The open panel is shown
  only when AppKit says the app started without a file (`applicationOpenUntitledFile:`, also on a click
  on the Dock icon with no window open), as in Preview. Closing the last window leaves the app running, as Mac apps do.
- `mac/document.rs`: one window per document, each with its own document thread (`rogeha_core::Worker`).
  The thread wakes the main thread through the main dispatch queue. The window's root view arranges the
  Rogeha Studio toolbar at the top, an `NSSplitViewController` (the sidebar item on the left, the page
  area in the middle, and the docked Assistant panel on the right) in the middle, and the status bar at the bottom. The window's delegate is also the
  table of contents' data source, the find field's delegate, and the Assistant transcript's `NSTextViewDelegate` (handling `[p. N]` citation links). All document windows share one tabbing identifier, so they become tabs of one window
  when the person prefers tabs (System Settings > Desktop & Dock) or uses Window > Merge All Windows,
  whose items AppKit adds itself. The pages scroll in an
  `NSScrollView` over the `canvas` ground; its document view draws only the pages in the area AppKit asks for, and asks the
  thread for the pages on screen at the screen's own scale (Retina: two pixels per point). A page whose
  picture at the new scale is not ready shows its last one, stretched; pictures of pages more than two
  pages away from the window are let go. Supports single-page, paired spreads (`1-2, 3-4`), cover-alone
  spreads (`1, 2-3`), Fit Width, Fit Page, and link Back/Forward history. The page at the top updates
  the window's subtitle and status bar. The
  pages are laid out again whenever the scroll view's clip view changes size (a new window size, or a
  classic scroll bar appearing when a mouse is connected), so Zoom to Width always fits the room left. Keys: arrows and
  Page Up/Down scroll, Space a screen, Home/End and left/right go by page. A trackpad pinch zooms around
  the pointer. A password-protected file asks for its password in an alert. The thread gets one list of
  wanted pictures (`Request::Want`): the pages on screen first, then the sidebar's thumbnails in view.
- `mac/sidebar.rs`: the sidebar on the opaque `surface` ground with a SemiBold panel heading (`Outline`,
  `Pages`, or `Comments (N)`), matching the Windows side panels without invented tabs. Thumbnails (`Pages`
  panel) include the Rotate Left/Right, Delete, Add PDF…, Move up/down, and Select all controls above the
  page column; the page at the top of the window (or selected thumbnails) gets a `steel_500` outline. Table
  of contents: an `NSOutlineView` of the document's outline (headings nested
  by level, expanded when there are at most 40); choosing a heading goes to its page. Table of Contents
  is greyed out for a document without one. The headings are kept outside the document, so the outline
  view can ask for them while the document is busy. The sidebar's state (hidden, thumbnails, contents or comments)
  carries to the next window and is kept in the user defaults (`Sidebar`) for the next launch; scripted
  runs (`ROGEHA_DATA_DIR` set) do not save it.
- `mac/find.rs`: the find bar (⌘F) above the pages: a search field, previous and next arrows, "3 of 12"
  and Done. Return searches with the same `Request::Search` as the Windows find bar, then steps to the
  next place (with Shift, the previous); Escape or Done closes the bar. Every place found is tinted on
  its page and the current one gets the find colour (multiplied, so the letters stay readable); a place
  out of view is scrolled to a third of the way down, as on Windows. A change to the document drops the
  places found.
- `mac/edit.rs`: changing a document. A drag over a page selects its text (`Request::SelectText`, the
  latest answer kept, drawn in the selection colour); a click clears it; Copy puts the text on the
  pasteboard; Select All selects the page at the top. Highlight, Underline and Strike Through mark the
  selection (`Request::AddMarkup`, author: the Mac user's full name, in that author's comment colour,
  `rogeha_core::author_color`, as on Windows; only PDFs). A click (the mouse up without a drag) goes to
  `mac/comments.rs`. Undo and Redo go to
  the document thread's history, through the document window's own small `NSWindow` subclass
  (`DocumentWindow` in `mac/document.rs`), because NSWindow answers them itself, from its empty undo
  manager, before the window's delegate is asked. Save writes into the file, Save As… to a new one that the window then
  shows. The close button shows the edited dot while there are unsaved changes, and closing asks
  "Do you want to save the changes…?" in a sheet on the window, with Save, Cancel and Don't Save (⌘D),
  as Mac apps do (quitting asks the same in a dialog per window). Only the Don't Save button throws the
  changes away; a question ended any other way keeps them.
- `mac/comments.rs`: the document's comments (annotations). The list is asked for once
  (`Request::ListAnnotations`) and the document thread sends it again after every change. View >
  Comments shows it in the sidebar, a row per comment (page, kind, author with their colour, the first
  words). A click on a row, or on a comment on the page (the topmost one; marked text counts by its
  lines), outlines it in the accent colour and opens an `NSPopover` beside it with its text, Delete and
  Done (⌘Return). Whatever closes the popover keeps the text (`EditAnnotation`), as Preview's notes do;
  the text is taken before the popover is told to close, because it says it has closed only after its
  animation. Tools > Add Note makes the next click on a page (cross-hair cursor, Escape cancels) open a
  popover for a new note, added (`AddNote`) only if something was written; Comment on Selected Text
  saves a highlight that carries the comment. Edit > Delete, ⌫ and the popover's Delete remove the
  chosen comment (`DeleteAnnotation`). The window's delegate is the popovers' delegate and takes their
  buttons.
- `mac/forms.rs`: filling in forms, as in Preview. The fields are asked for once (`Request::ListFields`)
  and come again after every change; those that can be filled are tinted light blue on the page. A click
  on a field comes before the comments (as on Windows), and a drag that starts in one selects no text.
  A text field is typed in place: an `NSTextField` (`NSSecureTextField` for a password field) laid
  exactly over it, paper white with black letters sized to the field, moved with the page when the zoom
  or window changes. Return finishes (a new line in a field of several lines), Tab and ⇧Tab go to the
  next or previous text field, Escape throws the typing away; a click elsewhere, Save, closing the
  window or the field ending by itself keeps it (`SetField`, only if it changed). The window's delegate
  gets the field's key commands before the find field's (`control:textView:doCommandBySelector:`) and
  its end (`controlTextDidEndEditing:`). While a field is typed in, Undo undoes the typing (the window's
  own undo manager), not the document. A checkbox switches and a radio button is chosen (`SetChecked`);
  a dropdown or list shows its choices in a menu under it with the current one ticked (`formChoice:`).
- `mac/sign.rs`: signing by hand (Tools > Sign…), as Preview does. A sheet on the window offers three
  ways to make the signature: Draw (a white pad that takes the trackpad or the mouse, strokes kept in
  pad points and turned into the same `SignatureArt::Strokes` as on Windows), Type (a name, drawn in
  the signature typeface) and Picture (a photo or scan; the open panel starts in the document's folder
  and the paper around the ink is taken away by `rogeha_core::load_signature_image`), each in blue or
  black ink. "Remember this signature on this Mac" keeps it with the Windows reader's saved signatures
  (`app::sign`'s store in the data folder, so both share them); the saved ones are shown under the pad
  on white and a click uses one, Remove forgets it. Place on Page closes the sheet; the next click on a
  page puts the signature there (cross-hair cursor), where it can be dragged and resized by its corner
  handle, kept inside the page. A small panel under it has Apply Signature (Return) and Cancel
  (Escape); Apply stamps it with `Request::StampSignature`, so it is one step in Undo. This is a
  picture of a signature, not a digital signature with a certificate; the sheet says so.
- `mac/dsign.rs`: digital (certificate) signatures. When a PDF opens, the window asks the document
  thread to check any signatures (`Request::ListSignatures`) and shows a short summary in the window's
  subtitle beside the page number ("Signed by …", "2 signatures", "Signed, then changed", or "Signature
  problem …"). `Tools > Signatures…` opens a sheet listing every signature in plain language (status,
  what was added after signing, self-signed note, signing time, reason and place). `Tools > Sign with
  Certificate…` opens a sheet to sign with a `.p12` / `.pfx` file (`Request::SignDocument`, checking the
  password before asking where to save and clearing it once sent) or to create a new self-signed `.p12`
  identity (`Identity::create_self_signed` on a background thread). Saving changes into a digitally
  signed document warns first and asks whether to continue.
- `mac/pages.rs`: page operations and combining PDFs. In the thumbnails sidebar (`mac/sidebar.rs`), a
  click selects a page and goes to it, ⌘-click toggles a page in the selection, ⇧-click selects a range,
  ⌘A selects all pages, and dragging thumbnails reorders them with an accent insertion bar (`Request::Reorder`).
  The Tools menu adds Rotate Left (⌘L), Rotate Right (⌘R), Move Page Up (⌥⌘[), Move Page Down (⌥⌘]),
  Delete Page… (also ⌫ / Edit > Delete when thumbnails have focus, with confirmation) and Insert Pages
  from File… (`Request::InsertPdfs`, inserting after the last selected page or at the end). Every change
  goes through the document thread so it is one Undo step.
- `mac/redact.rs`: Black out (redact) mode (`Tools > Black Out (Redact)…`). Opens a floating utility
  panel attached to the document window so the user can drag boxes over pages (or apply the same box to
  every page), click a box to remove it, or mark a text everywhere (`Request::FindAll`). Saving runs
  `Request::Redact` to write a new copy, switches the window to that copy, and shows the verification
  report in an alert.
- `mac/tools.rs`: Compress PDF (`Tools > Compress PDF…`) and Recognize Text / OCR (`Tools > Recognize
  Text (OCR)…`) sheets. Both reuse the Windows reader's helper-process runners (`--compress`, `--ocr`),
  `Stopper` cancellation, and SHA-256-verified Tesseract language downloads, with live page-by-page OCR
  progress and an option to open the resulting copy.
- `mac/print.rs`: native macOS printing (`File > Print…`, ⌘P) through `NSPrintOperation` and `NSPrintInfo`.
  A paginated `PrintView` reports the page count (`knowsPageRange:`, `rectForPage:`) and renders each page
  on demand via the document thread (`Engine::render_for_print` at up to 300 dpi for printing, 144 dpi for
  the Print sheet's live preview), fitting and auto-rotating landscape pages onto the paper's imageable area.
- `mac/assistant.rs`: the AI assistant (`Tools > Assistant`, ⌥⌘A). Docks as an `NSSplitViewItem` right
  panel in the document window (`320` pt default width), starts `rogeha-agent` lazily on first open
  (`AgentHost`), streams answers into an `NSTextView` transcript with clickable `[p. N]` page citations
  (`rogeha-page://`), offers bottom quick actions (`Summarize`, `Explain this page`, `Translate page ⌄`
  using `app::assistant::TRANSLATE_TO`) and the inline Rogeha Studio Settings card (Claude/OpenAI radio
  choice, `CLAUDE_MODELS` & thoroughness dropdowns, 4 OpenAI/Local quick presets, Keychain API key field,
  `steel_500` primary `Save settings` button, conditional `Remove key`), and runs all 11 document tools
  with an explicit `NSAlert` approval prompt before every document-changing action.
- `mac/places.rs`: the recent files with the page and zoom each was left at, and the windows open at
  quit. They are kept in the reader's `state.json` (in the data folder, or `ROGEHA_DATA_DIR`) in the same
  form as the egui window keeps its recent files, so both share them; the file is read again before each
  write and only the Mac app's keys (`recent`, `mac_windows`) are changed. A document reopens at its
  page and zoom (a zoom set by hand, or fitted to the width) and goes to the top of the list when it
  opens and when its window closes.
- `mac/layout.rs`: where the pages go (one centred column, 16 points around it and 12 between pages),
  where the sidebar's thumbnails go (fitted to the sidebar's width, at most half size, with room for the
  page numbers), the zoom that fits the widest page to the window, the zoom steps (25 % to 400 %), and anchors that keep
  a spot of a page in place when the zoom or the window's width changes. No AppKit, so it is tested
  anywhere.
- `tools/bundle-mac.sh` and `tools/make-mac-icon.sh` build `artifacts/Rogeha Reader.app` with `AppIcon.icns`
  (generated from `package/store-logos/RogehaReader-2160.png`), `Info.plist` document types (so Finder
  offers it under Open With), the bundled `rogeha-agent` helper, and `codesign --verify --deep --strict`.
  Defaults to ad hoc signing for local testing; supports `--sandbox` (`package/macos/RogehaReader.entitlements`
  and `package/macos/RogehaAgent.entitlements`), `--sign` / `SIGN_IDENTITY` (hardened runtime + timestamp
  for notarization), and `--dmg` (compressed disk image with an Applications symlink).

Notarization and Mac App Store submission with the owner's Apple Developer certificate remain for distribution.

## Printing

A page goes to the printer as a picture, drawn by MuPDF at up to 300 dpi, so what comes out is what the
reader shows, comments and signatures included. To keep print jobs small, `print.rs` cuts the picture
along its white space (between columns, lines and words) and sends only the pieces with ink: 16 grey
levels for text, 256 for grey photos, colour only where there is colour. Cuts never run through ink,
so no seam can show in letters. Windows only (GDI). The Print window reaches the printer only through
`print::sys`, which is the GDI code (`print::win`) on Windows; on other systems `sys` finds no printers
and says printing is not available yet, so the rest of the reader builds and runs there.

**The Print window** (`printwin.rs`) is the reader's own, not Windows' print dialog. On the left: the
printer (from Windows' list, the default one first, with "Ready", "Offline" or the jobs waiting), the pages
(all, the current one, or a list such as `1-3, 7`), copies and collating, the size (real size with large
pages shrunk, fit to the paper, or real size cut at the edges), colour or black and white, two-sided when
the printer can, and whether comments and markup are printed; filled-in forms and placed signatures always
are (`Engine::render_for_print` draws a page's content, form fields and, when asked, its annotations).
"Printer settings…" opens the driver's own window for paper, tray and quality; its choices are kept for
the job. On the right: each chosen page on its sheet, drawn from the paper and printable area the printer
reports, placed and turned exactly as it will print (the same `placement` as the printing), in grey for
black and white. The choices go into the printer's settings (DEVMODE) before the job starts; copies the
driver cannot make are made by the reader.

## Compression

`compress.rs` builds a smaller copy in steps, each writing a new temporary file:

1. Re-encode pictures above the setting's resolution (MuPDF's image rewriter). Black-and-white pictures
   stay exact.
2. Compare every page with the original, by everything it draws except picture dots. A page whose text
   or drawings changed gets its original content back.
3. Take out what no reader shows: metadata copies on pictures and pages, a design program's private
   data, thumbnails, and at the two smallest settings the print shop's colour profile (never from PDF/A).
4. Trim embedded fonts to the glyphs in use, in a helper process, and keep the result only if every page
   then renders exactly as before. Never in forms.
5. Write the final file tidily.

Where pictures are a small part of the file, the gentler settings and "pictures left alone" are tried
as well and the smallest result is kept, so a stronger setting never gives a larger file. The settings
are 300, 200, 144 and 96 dpi.

## Blacking out

For documents sent as proof of something, such as a bank statement as proof of address, with the rest
blacked out. A black box drawn on a page hides nothing: the text under it can still be copied. So the
engine (`core/redact.rs`) uses MuPDF's redaction. For each marked area it:

1. Deletes comments, links and form fields that overlap it (a comment could quote what is hidden). Links
   are taken out of the page's `/Annots` list by hand, because MuPDF keeps them apart from annotations.
2. Adds a redaction annotation and applies it: text under the area is removed (the visible text and a
   scan's invisible text layer), picture dots under it are blacked out in the picture itself, drawings
   inside it are removed, and a black box is painted.
3. Drops the page's thumbnail, which would still show the old page.

A text given to "Mark everywhere" is followed through the whole file, not only the visible page
(`Engine::redact_for_sending`):

- It is searched for with every layer switched on (in memory only, with MuPDF's `pdf_enable_layer`) and
  with a word broken over two lines by a hyphen joined, and blacked out wherever it is found.
- Comments and links that mention it are deleted wherever they are; form fields that hold it are deleted
  (a shown field gets a box where it was), and removed from the form's field list.
- Bookmarks are deleted, and document properties that mention it.
Text is compared by its letters and digits only, so "CH93 0076" also matches "ch930076" in a web address.

Every copy also leaves out what a reader never shows on a page: document scripts, private application
data (`/PieceInfo`), the metadata block, and the tags for screen readers with their alternative and
replacement texts.

The worker then writes the result to a new file, in one request, so nothing is written if the blacking
out fails (and the document in the window goes back to how it was if the save fails). Content was
removed, so the save rewrites the whole file and leaves nothing of the old bytes. Then the written copy is
searched for every marked text, on the pages and in every object of the file but pictures
(`Engine::find_left`); if one is still found, the window says where and not to send the copy. The window
refuses the original's own name, and the tab then shows the new copy. The window (`app/redact.rs`) marks
areas by dragging a box, by a text (every place it appears, also on hidden layers), or the same box on
every page, for a statement's list of payments.

## Helper processes

Three jobs run in a process of their own, which is the reader started again with a different first
argument:

| Argument | Job | Why not in the window's process |
| --- | --- | --- |
| `--compress <in> <out> <setting>` | Compression | MuPDF ends the process on some damaged files |
| `--subset-fonts <in> <out>` | Font trimming, started by the compressor | The same; a font it cannot handle then costs the saving, not the compression |
| `--ocr <in> <out> <language> <data folder>` | Text recognition | The same, and it is slow |

A helper prints one line of JSON with its result. If it ends without one, the window reports that the
file could not be processed, removes the compressor's working copies (`<name>.pdf.rr-1` to `.rr-5`)
and keeps running. Working copies older than a day that a helper or a save left in the folders of
recent files are removed at the next start.

While a compression or a text recognition runs, its window has a **Cancel** button. The thread that waits
for the helper keeps it in a `Stopper` (`stopper.rs`); Cancel ends the process, and the window removes
the half-written copy and the working copies and says that nothing was written. There is no time limit:
a large scan may take minutes, and the person decides. A language download is not a helper and runs to
its end. The script step `cancel=<seconds>` presses Cancel that long after the work started.

## The assistant (`crates/agent`)

A separate program, so that no network code is loaded while reading. The reader starts it when the
assistant panel is opened and talks to it in JSON, one object per line, over the program's input and
output.

- **Providers:** Anthropic's Claude (default), or any OpenAI-compatible service, which can be one on the
  user's own computer.
- **The assistant has no access to files.** It sees the document only through tools, and the *reader*
  runs every tool: `get_document_info`, `get_pages`, `search`, `go_to_page`, `rotate_pages`,
  `delete_pages`, `add_note`, `highlight_text`, `place_signature`, `get_form_fields`, `fill_form_field`.
  Changes made this way are ordinary edits that undo takes back.
- **The user allows every change.** A document can carry text written to the assistant, so a stranger's
  PDF could otherwise make it change the document. Before `rotate_pages`, `delete_pages`, `add_note`,
  `highlight_text`, `place_signature` or `fill_form_field` runs, the panel shows what the assistant wants
  to do and the question that was asked, with "Allow", "Allow all for this question" and "Don't allow".
  Deleting pages and placing a signature ask every time, even after "Allow all". Reading tools
  (`get_document_info`, `get_pages`, `search`, `go_to_page`, `get_form_fields`) do not ask.
- **The key** is kept in the Windows credential store, never in a file. An OpenAI-compatible key belongs to
  its address: one saved for one service is not sent to another the user switches to (OpenAI's own
  address keeps the name used before, so a key saved there is still found).
- **Translation** is an ordinary question to the assistant ("Translate the page I am looking at into …").

## What is stored, and where

| What | Where |
| --- | --- |
| Recent files, open tabs, dark pages, translation language | `state.json` in the reader's data folder |
| Saved signatures | `signatures.json` and picture files (named after their content) in the same folder |
| Text recognition language data | `tessdata` in the same folder, downloaded on request |
| Assistant settings (provider, model) | `assistant.json` in the same folder |
| Copies of documents with unsaved changes | `recovery` in the same folder, while there are such changes |
| What went wrong | `log.txt` in the same folder, under half a megabyte; no document content |
| The assistant's key | Windows Credential Manager |

Several readers can run on one data folder. Every settings file is written next to itself first and then
put in place, so it is never half written. Before writing `state.json` a reader reads it again and keeps
the recent files another reader added; saving or forgetting a signature changes the list as it is in the
file at that moment, and a lock file (`signatures.lock`, taken over after ten seconds) keeps two readers
from changing it at the same moment.

`ROGEHA_DATA_DIR` points the reader at another data folder; the scripted checks use it so the user's own
settings are neither shown nor changed.

## When the reader goes online

Only when the user starts it:

- the assistant, including translation (the text of the pages a question needs goes to the chosen service);
- the one-time download of language data for text recognition: the Tesseract project's "fast" data,
  release 4.1.0, from GitHub, fetched with Windows' own `curl` (started by its full path in the Windows
  folder) and checked against its SHA-256 before it is used;
- the Feature overview button, and the Source code and Legal notice links in About, which open a page in
  the browser.

The links to rogehastudio.com end in a tag, so the website's own visitor count can tell pages opened from
the reader apart from other visits: Feature overview with `?from=app`, and the Legal notice in About,
which all the studio's apps share, with `?from=app-rogeha-reader`. The reader
itself sends nothing: the tag is part of the address the browser opens, and only when the user clicks.

## Installing

The reader is offered to people **only through the Microsoft Store** (decided 1 December 2026). The
Store signs the package, installs the Visual C++ runtime with it and updates it, so the reader needs no
code signing of its own, no built-in C runtime and no update check. No program file is published
anywhere else.

- **The Microsoft Store package** (`tools/package.ps1`, `package/AppxManifest.xml`): an MSIX with the
  reader and the assistant. The manifest declares the file types and the Visual C++ runtime dependency.
  From a package, the reader writes nothing to the registry.
  Its pictures (`package/make_assets.py`, all drawn from the one icon) carry Windows' resource
  qualifiers: the small logo at every scale and target size, also "unplated" so the taskbar shows the
  full tile rather than a smaller one on a plate. `makepri` indexes them into `resources.pri`. The
  Store logos for Partner Center (`package/store-logos`) are the rounded tile filling the square, as
  for the studio's other apps.
  `tools/package.ps1 -Sign` builds the test copy instead: "Rogeha Reader (test)", its own package name
  (`RogehaStudio.RogehaReaderTest`), so it installs beside the Store app, signed with a test
  certificate, and with its own pictures (`package/Assets-test`): the same icon with orange strata
  where the Store app's are blue, so the two are told apart at a glance.
  The same goes for any copy that is not the Store app, such as one started from `target
elease`: the
  reader asks Windows for its package (`install::is_store_app`, true only for `RogehaStudio.RogehaReader`)
  and otherwise shows the orange window icon (`assets/icon-64-test.rgba`, from
  `assets/rogeha-reader-icon-test.svg`) and "Rogeha Reader (test)" in its title. The program file's own
  icon stays blue, since the same file goes into the Store package.
- **The installer** (`crates/setup`), internal only: copies the two programs into
  `%LOCALAPPDATA%\Programs\Rogeha Reader` for the current user and has the reader register itself
  (`install.rs`): "Open with" for its file types, an entry under Installed apps, a Start menu shortcut.
  It is kept for testing on a computer without the Store; it is not signed and needs the Visual C++
  runtime.

Windows does not let a program make itself the default viewer; the reader opens the Default apps page.

## Versions

`MAJOR.MINOR.BUILD`. Major and minor come from `Cargo.toml`. The build number is the number of commits
in the repository, worked out by `crates/app/build.rs`, so every committed change has a higher number.
About shows it with the commit's short id.

The reader was 1.0 up to build 42 and is 1.1 from build 43 (16 November 2026). The build number keeps
counting across minor versions, so 1.1 starts at 1.1.43, not 1.1.0.

**Licences.** The reader and MuPDF (by Artifex Software) are under the GNU Affero General Public
License, version 3 or later; Tesseract, used for text recognition, under the Apache License 2.0. About
names them.

## Checking it

- **Automated tests:** `cargo test --release`. `docs/TEST-REPORT.md` has the current results.
- **Scripted runs:** the reader can drive itself. `--script "page=3;find=text;…"` runs steps,
  `--screenshot file.ppm` saves the window and exits (the assistant's change questions are answered with
  `assistantanswer=allow|all|deny` before asking, or `answer=…` to press a button on a waiting one), `--size 1440x810` sets the window, `--zoom 2`
  draws everything twice as large as the screen's own scaling (so a 100 % screen gives the same picture as
  a 200 % one), `--bench` prints time to first page and memory. The Store screenshots are made this way.
  When the file cannot be opened, the remaining steps are dropped (noted in `log.txt`) and the screenshot
  shows the message. `print=<file>` prints through "Microsoft Print to PDF"; when Windows manages the
  default printer it then makes that one the default, a few seconds after the job, so a scripted check
  that prints sets the previous default back afterwards.
- **Developer tools** in `crates/core/examples`: `render` (a page to a picture), `svg2rgba`, and others.
- **Measuring:** `ROGEHA_FRAME_STATS=1` prints each frame's drawing time; `ROGEHA_PRINT_STATS=1` prints
  how much data a print job sent.

## Known limits

- Windows only so far. The engine and the window are portable and build and test on macOS and Linux
  (since 1.1.65); printing, installed fonts and installation are written for Windows. The macOS app is
  being ported the way Rogeha Capture was (see "The macOS app"); so far it opens documents, also from
  Finder, scrolls and zooms through them, has the sidebar (thumbnails, table of contents) and Find, recent files with their places, tabs, text
  selection with Copy, highlight/underline/strike through, notes and comments with their list, filling in forms, signing by hand, digital (certificate) signatures and verification, page operations (rotate, reorder, delete, insert PDFs), Black out (redact), Compress PDF, Recognize Text (OCR), native macOS printing (⌘P), the AI assistant (⌥⌘A), Two Pages (`⌘2`), Dark Pages (`⌥⌘D`), clickable links, crash-recovery copies, macOS system fonts, Undo and Save. Shortcut hints in the egui window read "Cmd" on a Mac (`app::keys`).
- Emoji are drawn in black and white.
- Printing sends pictures, not text and lines, so a page that is one large colour photo is a large job.
- Tabs reopen their file when switched to; search results and the assistant's conversation do not
  survive a tab switch.
- The undo history starts over on save.
- Blacking out does not change files attached to the PDF; the check of the written copy reports a marked
  text found in one. Bookmarks and properties are looked at only for texts given to "Mark everywhere".

More detail on these, with numbers, is in `PLAN.md` under "Known gaps".

## Keeping this document current

With every build that changes how the reader is put together (a new part, a new helper, a different way
of storing or drawing something, a new place it goes online), change the section that describes it and
the version in the line at the top. A build that only fixes behaviour inside one part needs no change
here beyond that line. `docs/TEST-REPORT.md` is regenerated for every build.
