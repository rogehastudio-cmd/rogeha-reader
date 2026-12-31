# Rogeha Reader: test report

What was tested for this build, and what was not. The automated part is written by
`python tools/test_report.py`, which runs the tests; run it for every build. The part on scripted runs
and checks by hand is kept by people: change it when such a check is done or a known gap closes.

| | |
| --- | --- |
| Version tested | 1.1.124 (commit `b17eb29`, plus changes not yet committed) |
| Date | 1 January 2027 |
| Command | `cargo test --release` |
| Result | **All 140 automated tests passed** |

The version above is the build the tests ran on. Committing this report adds one to the build number.

## Automated tests

| Group | Tests | Passed | Failed |
| --- | --- | --- | --- |
| unittests src/main.rs (target/release/build/rogeha-agent/eb3d00fc5bde036b/out/rogeha_agent-eb3d00fc5bde036b) | 3 | 3 | 0 |
| unittests src/lib.rs (target/release/build/rogeha-core/2bd3960a960d2fc4/out/rogeha_core-2bd3960a960d2fc4) | 8 | 8 | 0 |
| tests/damaged.rs (target/release/build/rogeha-core/4b8bce154fb4c024/out/damaged-4b8bce154fb4c024) | 1 | 1 | 0 |
| tests/ec_signatures.rs (target/release/build/rogeha-core/23bef2e1d43790aa/out/ec_signatures-23bef2e1d43790aa) | 4 | 4 | 0 |
| Engine, on real documents | 30 | 30 | 0 |
| unittests src/main.rs (target/release/build/rogeha-reader/b71d3e8817086a36/out/rogeha_reader-b71d3e8817086a36) | 94 | 94 | 0 |
| **All** | **140** | **140** | **0** |

### unittests src/main.rs (target/release/build/rogeha-agent/eb3d00fc5bde036b/out/rogeha_agent-eb3d00fc5bde036b)

.

| Test | Result |
| --- | --- |
| A saved key belongs to its address | passed |
| Definitions are well formed | passed |
| Inputs are checked | passed |

### unittests src/lib.rs (target/release/build/rogeha-core/2bd3960a960d2fc4/out/rogeha_core-2bd3960a960d2fc4)

.

| Test | Result |
| --- | --- |
| Pdf dates | passed |
| An ecdsa signature matches only its key and message | passed |
| Der round trips | passed |
| Times | passed |
| Pdf font names are taken apart | passed |
| Registry entries are split into faces | passed |
| The closest installed face is tried first | passed |
| The standard fonts stay built in | passed |

### tests/damaged.rs (target/release/build/rogeha-core/4b8bce154fb4c024/out/damaged-4b8bce154fb4c024)

.

| Test | Result |
| --- | --- |
| An outline entry without a title is read not fatal | passed |

### tests/ec_signatures.rs (target/release/build/rogeha-core/23bef2e1d43790aa/out/ec_signatures-23bef2e1d43790aa)

.

| Test | Result |
| --- | --- |
| A changed byte breaks an elliptic curve signature | passed |
| A comment added later keeps an elliptic curve signature intact | passed |
| Elliptic curve signatures are checked | passed |
| Other curves are named as not checkable with their signer | passed |

### Engine, on real documents

Opens, edits, saves and reopens PDFs made for the test (crates/core/tests/page_ops.rs).

| Test | Result |
| --- | --- |
| A page reads line by line for screen readers | passed |
| A protected pdf opens only with its password and stays protected | passed |
| An archive copy keeps its colour profile | passed |
| Bad input is an error not a crash | passed |
| Blacking out a text takes it out of the whole file | passed |
| Changes can be undone and redone | passed |
| Comments are saved as standard annotations | passed |
| Comments need a pdf | passed |
| Compressing a scan shrinks it and keeps it readable | passed |
| Compressing takes out what no reader shows | passed |
| Delete and move pages | passed |
| Digital signatures sign and verify | passed |
| Drawn and typed signatures are stamped into the page | passed |
| Each person gets their own comment colour | passed |
| Forms can be filled and saved | passed |
| Merge pdfs | passed |
| Ocr adds a text layer that matches the picture | passed |
| Ocr refuses bad requests before touching anything | passed |
| Opens and renders | passed |
| Outline and links lead to pages | passed |
| Picture signatures keep their transparency | passed |
| Printing can leave out comments but keeps the page | passed |
| Reading pages and highlighting by text | passed |
| Redaction takes the content out instead of covering it | passed |
| Rotation is saved into the file | passed |
| Save as leaves the original alone | passed |
| Several pages move together | passed |
| Signatures come out upright on rotated pages | passed |
| The strongest setting reduces pictures the others leave | passed |
| Trimming fonts leaves every page looking the same | passed |

### unittests src/main.rs (target/release/build/rogeha-reader/b71d3e8817086a36/out/rogeha_reader-b71d3e8817086a36)

.

| Test | Result |
| --- | --- |
| Website links say they come from the app | passed |
| Citations become links | passed |
| Every language offered has a fingerprint | passed |
| A dot is read as red green blue | passed |
| Packing and unpacking gives the same page back | passed |
| A quarter turn moves the top left corner to the top right | passed |
| Black and white keeps lightness | passed |
| Blank paper is not sent | passed |
| Colour and photos get more bits | passed |
| Copies made by the reader come in the chosen order | passed |
| Only the part with ink is sent | passed |
| Page lists are read as people write them | passed |
| Pages are placed on the paper as chosen | passed |
| Rows are packed and padded to four bytes | passed |
| Stretches closer than the gap count as one | passed |
| White rows and wide white gaps cut the page | passed |
| A recovered copy is named after the original | passed |
| A text hit is marked a little larger than its letters | passed |
| The copy is named after the original | passed |
| A place survives being written and read | passed |
| Dark pages flip lightness and keep hue | passed |
| Boxes stay on the page and keep their shape | passed |
| Saved signatures survive a restart | passed |
| A cancel before the start ends the helper at once | passed |
| Cancel ends a running helper | passed |
| Shortcuts are written the way the system names them | passed |
| Spreads pair pages the way a magazine does | passed |
| Only the store package counts as the store app | passed |
| Format context includes document page and selection | passed |
| Page list validates bounds and converts to zero based | passed |
| Search summary groups matches by page | passed |
| Transcript renders entries in order | passed |
| A click finds the topmost comment on its page | passed |
| A long comment is cut to one short paragraph | passed |
| The list has a row per comment | passed |
| Only web and mail links are allowed | passed |
| Paging stops at the first and last page | passed |
| Card lines explain added content and details | passed |
| Create certificate requires name and matching passwords | passed |
| Default signed name appends signed suffix | passed |
| Subtitle combines page number and signature state | passed |
| Two intact signatures count as signed when the latest covers the file | passed |
| A point on a zoomed page is found in page points and kept on the page | passed |
| Only the dont save button throws changes away | passed |
| A place found is marked where it is on the zoomed page | passed |
| Next and previous go round the ends | passed |
| The count reads naturally | passed |
| The first place is the one on or after the current page | passed |
| A click finds the topmost field that can be filled | passed |
| Tab goes through the text fields only | passed |
| Typed letters fit the field | passed |
| A column wider than the window widens the view | passed |
| An anchor stays on the same spot of its page after a zoom | passed |
| Fit width fills the window inside the padding | passed |
| Pages fitted to the width are never wider than the window | passed |
| Pages stack in one centred column | passed |
| The page at a height and the pages in a band | passed |
| Thumbnails fit the sidebar and leave room for page numbers | passed |
| Two page layout pairs pages and picks left or right on click | passed |
| Zoom steps go to the next round value | passed |
| Click select supports plain command and shift | passed |
| Delete description uses singular and plural | passed |
| Drop target splits each thumbnail at its middle | passed |
| Reorder helpers compute new positions and detect noops | passed |
| Target pages uses selection or falls back to current page | passed |
| A file reached through a link is the same file | passed |
| A place reads back as written | passed |
| Places the egui window wrote are read | passed |
| The latest place goes to the top once | passed |
| Fit page centers portrait and rotates landscape on portrait paper | passed |
| Page rect stacks sheets vertically | passed |
| Render scale caps huge pages to pixel budget | passed |
| Count summary describes boxes and terms | passed |
| Hit area expands quad by one point | passed |
| Ordered and contains handle any drag direction | passed |
| Redacted name adds suffix | passed |
| Report message warns loudly when marked text remains | passed |
| A list that starts deep still has its top | passed |
| Headings nest under the last heading one level up | passed |
| The saved sidebar reads back as it was saved | passed |
| A box is moved back onto the page | passed |
| A new box is centred where clicked and stays on the page | passed |
| A press on the corner resizes and inside moves | passed |
| Drawn strokes fit their own box | passed |
| Previews keep their shape | passed |
| Resizing keeps the shape and the page | passed |
| Saved signatures are shown on white | passed |
| Recent files of the same name show their folders | passed |
| Compress summary reports savings and cancellation | passed |
| Ocr done summary reports pages and words | passed |
| Ocr language spec joins selected codes | passed |
| Suggested names keep the stem | passed |
| Blending keeps white white and hits the endpoints | passed |
| Appkit defaults on the command line are not files | passed |

<!-- by hand: start -->
## Checked by scripted runs

The reader can drive itself (`--script`, `--screenshot`, `--bench`; see `docs/ARCHITECTURE.md`, "Checking
it"). These runs were looked at by eye or compared by a script. They are not repeated for every build:
each line says which build it was done on.

| What | How | Build | Result |
| --- | --- | --- | --- |
| The eight Store screenshots: outline, two-page view with the Pages panel, comments, a filled form with a signature, the assistant, dark pages, Find, About | Script steps, picture looked at | 1.0.27 | As expected |
| Installed fonts: a PDF without embedded fonts (Latin, Chinese, Japanese, Korean) and an EPUB in twelve scripts with symbols and emoji | Rendered with and without the fix, looked at | 1.0.24 | All scripts shown; emoji in black and white |
| Printing: three documents through "Microsoft Print to PDF" | Output rendered at full and reduced size, compared with the old output | 1.0.24 | Pages look right; jobs 2 to 6 times smaller |
| The window picture after the memory changes | Screenshot compared dot for dot with the build before | 1.0.25 | Identical in light mode; 8 dots differ by one step with dark pages |
| Compression: five PDFs from daily use at every setting | Sizes compared; results opened and rendered | 1.0.29 | A stronger setting never gives a larger file |
| Compression: a nine-page file of certificates already at 150 dpi | All four settings; one page looked at, at 96 dpi | 1.0.30 | 22 to 24% smaller, 45% at 96 dpi; text readable, softer when zoomed |
| The Microsoft Store package | Signed test package installed, started, removed | 1.0.26 | Installs and starts; Windows offers it for PDF and EPUB at once |
| The website page and privacy policy | Opened in a browser from a local copy; light theme at phone width by the website session | 1.0.27 | No sideways scrolling, all pictures load |
| The About box without its Feature overview link (the toolbar button stays) | Script step `about`, picture looked at | 1.0.35 | Only "Source code" and "Legal notice" left in that row |
| Store screenshot 8 retaken on a 100 % screen with `--size 2880x1620 --zoom 2` | Compared by eye with the old one, taken at 200 % | 1.0.36 | Same size (2880 x 1620) and layout; only the link and the version differ |
| Black out: a made-up two-page bank statement; the payments marked with one box on every page and the account number by text, then saved as a copy | Script steps `redact`, `redactevery`, `redactbox`, `redactfind`, `redactsave`; both pictures looked at; the copy's text read with PyMuPDF | 1.0.38 | Payments, amounts and account number gone from the copy's text on both pages; name, address and dates kept; no annotations left; original unchanged |
| Black out on a scan without text: the same statement as one JPEG picture per page, payments and account number boxed | Script steps; the pictures inside the copy read with PyMuPDF and compared with the original's | 1.0.38 | In the copy the boxed parts of each picture are blank, the address in the same picture is kept, and a black box is drawn over them |
| Version number 1.1 | `rogeha-reader.exe --version` from the build | 1.1.43 | Shows 1.1 with the build number (1.1.42 plus the uncommitted change before the commit) |
| The 1.1 Store package | Built with `tools/package.ps1` from this commit; the reader in it asked for its version | 1.1.44 | See the pull request for the size and checksum |
| The website links with `?from=app` (Feature overview) and `?from=app-rogeha-reader` (Legal notice) | Both addresses opened from this computer | 1.1.47 | Both answer with the page (200) |
| The Store package 1.1.47 | Built with `tools/package.ps1` from this commit; identity and version read from the package; the reader in it asked for its version | 1.1.47 | See the pull request for the size and checksum |
| Full-tile icons: new Store logos and the small logo with every scale, target size and unplated variant | Pictures compared with the old ones and Rogeha Sidenote's; a signed test package built, its resources.pri dumped (14 unplated sizes indexed) and installed over the test copy | 1.1.48 | Installs; the Store logos now fill the square like Sidenote's. How Start and the taskbar show it was not looked at |
| Audit fix 1, a failed save: a form filled and saved with the assistant panel open, and with it closed | Script steps `ai`, `fill`, `save`; the saved file read with PyMuPDF | 1.1.51 | Saved both times; the new test `a_failed_save_keeps_the_changes` covers a file held open by another program and by this one |
| Audit fix 2, Black out: the audit's `statement.pdf` (hidden layer, hyphenated name, sticky note, link, visible and hidden form field, tags, script, private page data, bookmarks, properties, metadata block), "Mark everywhere" for the IBAN and the name | Script steps `redact`, `redactfind` (twice), `redactsave`; the copy checked with the audit's `inspect_pdf.py`; page 2 looked at | 1.1.51 | "Raw sweep of file bytes: nothing", no page text with either; the address stays; bookmarks, properties and metadata gone; the reader's message lists what it took out |
| Audit fix 3, the assistant: the audit's stand-in service answering a plain "Summarise this document" with a field fill, a note, a page turn, a signature and a page deletion | Script steps `ask`, `assistantanswer=deny/all`, `answer=allow/all/deny`; the file read with PyMuPDF; the panel looked at | 1.1.51 | Nothing changes until a change is allowed in the panel; "Don't allow" refuses only that change; "Allow all" lets the rest of that answer through but deleting pages still asks |
| Audit fix 4, signed then changed: the audit's `signed-edit.pdf` and `tamper-added.pdf` | `sigcheck` example | 1.1.52 | "changes to what page 1 shows", and "a page" plus that for the added page; the status bar shows "Signed, then changed" in the warning colour (the rule is in the code; not looked at on screen) |
| Audit fix 5, recovery copy: a form entry, then the process ended as in a crash, then the reader started again | Script step `fill`, `Stop-Process`; the offer answered with Enter; files read with PyMuPDF | 1.1.52 | The offer appears; "form (recovered).pdf" holds the entry, the original is unchanged, the recovery folder is empty afterwards. After a normal save no recovery copy is left |
| Audit fix 6, two readers on one data folder: B opens a second file, then A is closed with its window's close | `state.json` read after each | 1.1.52 | Both files listed; A's own file first |
| Audit fix 7, working copies: old `.pdf.rr-1`, `.rr-2` and `.rr-saving` files, a fresh `.rr-3` and a `.txt.rr-1` in a recent file's folder | Two starts of the reader | 1.1.52 | The old PDF working copies are gone; the fresh one and the text file stay |
| Audit fix 8, screen readers: the window with a document open | Windows UI Automation, listing the window's elements | 1.1.52 | 34 elements (was: none besides the title): every toolbar button by name, the zoom, the page box |
| The test copy's orange icon: `make_assets.py` run again, the test package built with `package.ps1 -Sign` and installed over "Rogeha Reader (test)" 1.1.47 | The Store pictures compared with the committed ones; the two icons side by side; the installed program asked for its version | 1.1.53 | The Store pictures are unchanged; the test pictures are the same book on orange; the test copy reports 1.1.52 (a902c81) beside the Store app's 1.1.47. How Start and the taskbar show it was not looked at |
| Language data from the fixed release 4.1.0, checked by its SHA-256 | Script step `ocrdownload` into a scratch folder | 1.1.52 | `eng.traineddata` downloaded through `C:\Windows\System32\curl.exe` and accepted; the eight fingerprints were taken from that release |
| The audit's 17 damaged PDFs (cut short, random bytes, flipped bytes, a page tree pointing at itself, a 2-billion-point page, deep nesting, a drawing that draws itself), each with `find=Zebrafink;outline;page=2` | Started from PowerShell and waited for, 60 s limit; screenshots looked at | 1.1.54 | Before: four runs never finished (a file that could not be opened left the script waiting) and `flipped-4.pdf` ended the reader every time, in the outline. After: all 17 finish with a screenshot; the files that cannot be opened show their message; `flipped-4.pdf` opens, finds the name and shows its untitled outline entry as "(no title)" |
| Compress and Black out on the audit's signed `signed.pdf` | Script steps `compress`, `redact`, `redactbox`, `redactsave`; both copies checked with `sigcheck`; the windows looked at | 1.1.54 | Both copies are written anew, so their signature no longer checks ("byte range does not fit"); the original stays intact. Both windows now say so beforehand when the document is signed |
| "Signed, then changed" on screen: `tamper-added.pdf` beside the untouched `signed.pdf` | Screenshots of the status bar | 1.1.54 | "Signed, then changed" in the warning colour; "Signed by Test Signer (self-made)" for the untouched one |
| Elliptic-curve certificates: P-256, P-384 and Ed25519 test certificates made with OpenSSL | Signing with each by the script step `dsign`; the same keys used by pyHanko to sign, and those files checked with `sigcheck` | 1.1.54 | The reader does not sign with them ("Only RSA certificates are supported in this version"). A file someone else signed with them shows "cannot be checked in this version"; the signer's name is now shown with it (it was empty) |
| Black out on a picture two pages share: a box over part of it on page 1 only | Script steps; both pages rendered and compared with the original; the picture inside the copy read | 1.1.54 | Page 1 gets its own cut copy (the boxed pixels are blank in it); page 2 is identical to the original, dot for dot |
| Black out on a scan with recognised text (the audit's `scan-ocr.pdf`): a box over the IBAN line and "Mark everywhere" for the name | Script steps; the copy's text read and checked with `inspect_pdf.py` | 1.1.54 | The name is gone from the whole file; the IBAN is gone where it was boxed and stays where it is printed a second time lower down, outside the box |
| Memory at the highest zoom (800 %): the audit's 221 MB scanned file, pages 1 to 8, in a 3800 x 2000 window drawn as on a 200 % screen | Peak working set of the process | 1.1.54 | 218 MB at 800 %, 217 MB at Fit page; a small scan 133 MB |
| Two readers remembering signatures at the same moment | The test `saved_signatures_survive_a_restart` now races two writers, 20 rounds | 1.1.54 | Before the lock file, the test failed in the first round; with it, all six signatures are kept every round |
| Cancel: compressing the 221 MB scanned file, and recognising text in a made-up 30-page scan without text, each cancelled after 2 or 3 seconds | Script steps `compress` / `ocr`, then `cancel=2` / `cancel=3`; the helper process watched; the folder listed; the window looked at | 1.1.55 | Both helpers were running and were ended; no copy and no working copies left; the window says "Cancelled. No copy was written; the original is unchanged." Without `cancel`, both still finish (31 words recognised on `scan.pdf`) |
| By mouse (desktop control): the assistant's panel, with the audit's stand-in asking for a note and a saved signature | Allow, then Allow for the signature; then the same question again with Don't allow twice; the page looked at | 1.1.56 | Allow adds the note and places "Test Signer" at the bottom right; the signature question has no "Allow all". Don't allow leaves the page as it was and the panel says "You did not allow it…" for each |
| By mouse: Black out on the audit's made-up statement, two boxes dragged, one clicked away and dragged again, "Black out and save as…" through the Windows save dialog | The copy's text read with PyMuPDF | 1.1.56 | Before the fix, a quick drag started the box about 40 points to the right of where the button went down (egui notices a drag only once the pointer has moved); now it starts there. Clicking a box removes it. The dialog offers "statement (redacted)" in the document's folder; in the copy the boxed IBAN line and address are gone, the unboxed header stays |
| By mouse: the "Save changes to a signed document?" question on a copy of the audit's `signed.pdf`, after turning the page | Rotate button, Ctrl+S, No; Ctrl+S, Yes; the file's fingerprint and `sigcheck` | 1.1.57 | The question says what saving means. No leaves the file unchanged (same SHA-256) and the changes unsaved; Yes saves, the status bar turns to "Signed, then changed", the signature stays intact. `sigcheck` then named nothing as added: a turned page was not counted. Now it is ("changes to what page 1 shows"), with a test |
| By mouse: Cancel in Compress (the 221 MB scan) and in Recognise text (a 30-page scan without text, at "Reading page 2 of 30") | Tools menu, the Windows save dialog, Cancel; the folder and the helper process | 1.1.57 | Both stop at once with "Cancelled. No copy was written; the original is unchanged."; no copy or working copy left; no helper running |
| By mouse: selecting a line with a quick drag; drawing a signature, placing it, dragging it elsewhere, applying it | Looked at | 1.1.57 | The selection starts at the first letter and offers Highlight, Underline, Strike out, Copy, Translate. The drawn line starts where the pen went down; the box follows the drag exactly; "Signature added. Save the document to keep it." |
| By mouse: the audit's `links.pdf`; a second tab opened with Ctrl+T; Ctrl+Tab | Hovered and clicked; tabs looked at | 1.1.57 | Hover shows the address. The link to `calc.exe` is refused ("This kind of link is not opened: …"); the web link hands the address to Windows and the browser comes forward (its page was not seen: the browser is outside what the check could look at). The mail link was not clicked. Ctrl+T opens a file in a new tab, asking first about unsaved changes in the current one; Ctrl+Tab switches both ways |
| By mouse: page 2's thumbnail dragged above page 1 in the Pages panel; the 40-page scan scrolled with the wheel, 10, 30 and 60 notches | Looked at | 1.1.57 | The pages swap and the tab shows unsaved changes. While scrolling, every page shown was drawn; no blank page seen |
| Elliptic-curve signatures in the reader: a file signed by pyHanko with a P-384 key | Script step `signatures`, screenshot | 1.1.58 | "Signed by EC Test p384-sha384", "The document has not been changed since it was signed"; the status bar names the signer |
| A copy started from the build folder | Started with a document; the window title read; the screen looked at | 1.1.61 | Title "colour.pdf - Rogeha Reader (test)"; the orange icon in the title bar and on the taskbar. The Store app's blue icon and name come from the package check, covered by a test; seen only once a Store build is installed |
| Narrator on the made-up statement in a test copy: Tab through the toolbar; Shift+Tab onto the page; the Down arrow three times; Ctrl+P and Tab in the Print window | Narrator running, the owner listening; Windows UI Automation's tree read | 1.1.63 | Toolbar buttons are read with their name, whether they are on or off, what they open and their shortcut. Before: the page was an unnamed element with no text, so the document could not be read. Now the page is "Page 1 of 2" and Narrator reads it line by line with the Down arrow (heard by the owner); the lines are placed over the text on screen. The Print window's controls are read clearly |
| Printing on a real printer, through the Windows print dialog | By the owner, with the Store app | 1.1.47 | Printed, through Windows' old print dialog, which the new Print window (below) replaces |
| The Print window: opened on the made-up statement and on a test file with an A5 colour page and a landscape page | Script steps `printwindow`, `printpages`, `printfit`, `printgray`, `printnocomments`, `print=` through "Microsoft Print to PDF"; screenshots; the printed PDFs read with PyMuPDF | 1.1.59 | The Brother printer is chosen by default and shows "Ready"; two-sided is offered. All pages give 2 pages; page 2 alone without comments gives 1 page with the note left out and the rest the same; black and white has no coloured dot, colour has; "Fit to the paper" enlarges the A5 page; the landscape page is turned on portrait paper in the preview and the print alike |
| The Print window on the Brother MFC-L8690CDW: the two-page colour test file | By the owner, through the new window | 1.1.60 | Printed fine |
| Shared code on a system other than Windows (first step of the macOS port) | `cargo check --all-targets`, `cargo clippy` and `cargo test --release` on Linux in a cloud session, standing in for macOS; the Windows build was not run in this session | 1.1.65 | Builds; all 75 tests pass |
| The shared code on a Mac (macOS port, step 1) | `cargo build --release` and `cargo test --release` on the Mac mini (Apple silicon, rustc 1.100.1) | 1.1.65 | Builds in about a minute with no warnings; all 75 tests pass (failed_save has no tests that run on macOS) |
| The Mac app's window code (macOS port, step 2) | `cargo check` and `cargo clippy` for aarch64-apple-darwin in a cloud session, against a stand-in for the engine; the paging and fitting tests run only on a Mac | 1.1.67 | No errors or warnings. The app itself was not run in this session |
| The Mac app on the Mac mini (macOS port, step 2) | Full clone built with `cargo build --release` and tested with `cargo test --release`; started on a one-page PDF from a shell and its window captured | 1.1.67 | Builds in 54 s with no warnings; all 77 tests pass. The window “test.pdf – Page 1 of 1” shows the page sharp and correct. Started from a shell, the app opened behind the front app, so its menu bar was not seen |
| The Mac app, step 3 (scrolling, zoom, Finder) on the Mac mini | Full clone built and tested; `tools/bundle-mac.sh`; a 6-page PDF opened with `open -a` (the Finder path); window captured | 1.1.70 | Builds in 55 s, no warnings; all 80 tests pass, the 7 Mac tests with them. The app came to the front; “rr-test.pdf – Page 1 of 6”, page 1 fills the width, the scroll bar fits 6 pages; menus Rogeha Reader, File, Edit, View, Go, Window. A horizontal scroll bar showed at Zoom to Width (see the next rows). Scrolling and pinch were not tried: no keys or gestures could be sent |
| Zoom to Width with a mouse connected (classic scroll bars), first fix | The same run again on the Mac mini | 1.1.71 | Builds, tests pass; the horizontal scroll bar was still there, a few points of overflow. A fit within half a point now counts as fitting (new layout test) |
| Zoom to Width with classic scroll bars, second fix; opening from Finder at launch | The same run again on the Mac mini | 1.1.72 | Tests pass (37 in the reader); the horizontal scroll bar was still there. The first `open -a` showed an empty open panel instead of the file (Finder's file came after the app had finished starting); a second `open -a` opened it. Both are changed in 1.1.73: the pages are fitted again when the clip view changes size, and the open panel waits for AppKit's word that no file came |
| The Mac app, step 3, final check on the Mac mini | Full clone built and tested; `tools/bundle-mac.sh`; three cold launches with `open -a` on a 6-page PDF; one cold launch without a file, twice; window captured | 1.1.73 | Builds in 60 s, no warnings; tests pass. All three launches opened the document in front, no open panel. Zoom to Width: no horizontal scroll bar, even margins beside the vertical one. Without a file the open panel came after about 2 s; on a first try started 1 s after quitting, none had come within 3 s |
| The Mac app, step 4 (sidebar, Find), type-checked for macOS | `cargo clippy --target aarch64-apple-darwin` on a scratch crate that includes `src/mac` with a stand-in for the document engine | 1.1.77 | No errors, no warnings |
| The Mac app, step 4, on the Mac mini | Full clone built and tested; `tools/bundle-mac.sh`; a 12-page PDF with a two-level outline opened cold with `open -a`, with `-Sidebar Thumbnails`, with `-Sidebar TableOfContents` and with nothing; windows captured at 3 and 7 s; the user defaults read afterwards | 1.1.77 | No warnings; all tests pass, the 15 new Mac ones included. Thumbnails: page numbers under them, page 1 marked, the pages still fit their width. Table of contents: three chapters with their sections, expanded. No sidebar without the option. Nothing logged, no crash; scripted runs saved no sidebar setting. Found: `-Sidebar` and its value were each opened as a document (two empty windows for the first seconds); fixed in 1.1.78, which skips `-Name value` arguments on a Mac |
| The Mac app, step 4, the argument fix | The same run on the Mac mini, launched cold with `-Sidebar TableOfContents` | 1.1.78 | No warnings; all tests pass (46 in the reader). One window only, the document's, with the table of contents shown at 3 s; nothing logged; no sidebar setting saved |
| The Mac app, step 5 (recent files, places, tabs), on the Mac mini | Full clone built and tested; `tools/bundle-mac.sh`; a `state.json` written with a place (page 7, 150 %) for the 12-page test PDF; cold launches with the file, with no file and `-NSQuitAlwaysKeepsWindows YES`, and with two files and `-AppleWindowTabbingMode always`; quit with a quit Apple event; `state.json` read after each | 1.1.81 | No warnings; all tests pass (50 in the reader). Quitting wrote each window's page and zoom and the open windows; with windows kept they came back at page 7 and 150 % without an open panel; two files opened as two tabs of one window. Nothing logged, no crash, no defaults saved. Found: a place saved under `/tmp/…` was not found for the same file opened as `/private/tmp/…` (the reader opens files by their real path), so it opened at page 1 and the list held the file twice; fixed in 1.1.82, which compares files with links followed |
| The Mac app, step 5, the link fix | The same run on the Mac mini, the place saved under `/tmp/…` | 1.1.82 | No warnings; all tests pass (51 in the reader). Opened at page 7 and 150 %; after quitting, one entry for the file, at its real path |
| `mac::places` and `mac::layout` on Linux | Their tests in a scratch crate that includes the two files | 1.1.82 | 12 passed, among them a file reached through a link counting as the same file |
| The Mac app, step 6a (select, copy, mark, undo, save), type-checked for macOS | `cargo clippy --target aarch64-apple-darwin` on the scratch crate with `src/mac` | 1.1.85 to 1.1.87 | No errors, no warnings |
| The Mac app, step 6a, on the Mac mini | Full clone built and tested; `tools/bundle-mac.sh`; a copy of the 12-page test PDF opened with `open -a`; then driven by hand through computer use (drags on the page, the menu bar, the window's close button), in the background | 1.1.85 | No warnings; all tests pass (52 in the reader). A drag selected text across two lines in the selection colour; Tools > Highlight Text marked it yellow. Found: Edit > Undo and Redo stayed grey after a change, because NSWindow answers them itself before its delegate; fixed in 1.1.86 with a window subclass. Closing the window with changes showed no question that could be seen and saved the file (two `%%EOF`, the marks in it); the question is a sheet on the window from 1.1.87, and only Don't Save throws changes away |
| The Mac app, step 6a, the Undo fix | The same, on 1.1.86 | 1.1.86 | No warnings. Underline Text and Strike Through Text marked their selections in red; Undo took the underline away and Redo brought it back |
| The Mac app, step 6a, the save question | The same, on 1.1.87: a highlight, then the close button | 1.1.87 | No warnings; all 99 tests pass (53 in the reader). The sheet "Do you want to save the changes made to the document “edit-test.pdf”?" with Save, Don't Save and Cancel came down from the title bar. Cancel kept the window and its change; Save saved and closed it; File > Open Recent showed the file and opened it with the highlight in it. Nothing logged |
| The Mac app, step 6b (comments), type-checked for macOS | `cargo clippy --target aarch64-apple-darwin` on the scratch crate with `src/mac` | 1.1.90, 1.1.91 | No errors, no warnings |
| The Mac app, step 6b, on the Mac mini | Full clone built and tested; `tools/bundle-mac.sh`; a copy of the 12-page test PDF opened with `-Sidebar Comments`; driven by hand through computer use in the background | 1.1.90 | No warnings; all 102 tests pass (56 in the reader). The empty list explains how to add comments. A highlight showed in the list with its colour and was outlined on the page; Edit > Delete took it away and Undo brought it back. Found: Tools > Add Note and a click on the page showed no popover, because a transient popover closes when its app is not the active one; changed in 1.1.91 to close only with a click in its window. The row's first line wrapped and hid the author; now one line ending in "…" |
| The Mac app, step 6b, the popover fix | The same, on 1.1.91 | 1.1.91 | No warnings; all 102 tests pass. Add Note, a click on the page: the popover "New note, page 1" opened beside the spot; text typed and Done added the note (listed with the author, outlined). A click on the note opened it with Delete; changed text was kept when a click elsewhere on the page closed the popover, and the chosen comment was let go. Comment on Selected Text saved a highlight carrying the comment. A click on a row opened its comment; Delete in the popover removed it. File > Save: the file then held the highlight with its comment and no note (one incremental save). Nothing from the reader in the system log |
| The Mac app, step 6c (forms), type-checked for macOS | `cargo clippy --target aarch64-apple-darwin` on the scratch crate with `src/mac` | 1.1.94 | No errors, no warnings |
| The Mac app, step 6c, on the Mac mini | Full clone built and tested; `tools/bundle-mac.sh`; a one-page test form (two text fields, a text box of several lines, a checkbox, two radio buttons, a dropdown, a read-only field) made by a small script and opened with `open -a`; driven by hand through computer use in the background | 1.1.94 | No warnings; all 105 tests pass (59 in the reader). The fields that can be filled were tinted blue, the read-only one not. A click on Name opened a field in place; typing "Ada Lövelace" and Tab kept it and went on to Email, then to Notes, where Return started a second line. A click elsewhere kept the notes. The checkbox ticked, Blue was chosen, and the dropdown showed its three choices in a menu under the field; Austria was stored as its value "AT", which is what the page then shows. New text in Email thrown away with Escape; a click on the read-only field did nothing. Edit > Undo took the country back and Redo brought it again. File > Save: the file (one incremental save) held every value, with the line break, `/V /Yes`, `/V /blue`, the read-only field unchanged, and new appearances. Nothing from the reader in the system log |
| The Mac app, step 6d (signing by hand), type-checked for macOS | `cargo clippy --target aarch64-apple-darwin` on the scratch crate with `src/mac` | 1.1.97 to 1.1.100 | No errors, no warnings |
| The Mac app, step 6d, on the Mac mini | Full clone built and tested; `tools/bundle-mac.sh`; the one-page test form opened with `open -a`; driven by hand through computer use in the background | 1.1.97 | No warnings; all tests pass. Tools > Sign… showed the sheet with Draw, Type and Picture. Type "A. Lovelace" previewed in the signature typeface; Place on Page, a click on the page, a drag moved it and the corner handle resized it, kept inside the page. Found: the Apply Signature and Cancel buttons under the signature were in the accessibility tree but not drawn; from 1.1.98 they sit on a small panel of their own |
| The Mac app, step 6d, the buttons fix | The same, on 1.1.98 | 1.1.98 | No warnings. The panel with Apply Signature and Cancel showed under the signature; Escape cancelled placing. Typed in black ink, placed and applied with Return; Edit > Undo took it away and Redo brought it back; File > Save. The saved file (3693 bytes, one incremental save) drawn to a picture shows "A. Lovelace" where it was put. The sheet then listed the two remembered signatures, newest first; one used from the list, one removed with Remove. Found: the saved signatures were blue ink on a dark button, hard to see, and Choose Picture… opened in the Documents folder; from 1.1.99 they are on white and the panel starts in the document's folder. Nothing from the reader in the system log |
| The Mac app, step 6d, picture mode | The same, on 1.1.99 | 1.1.99 | No warnings; all 112 tests pass (66 in the reader). The saved signature showed on white. Picture: Choose Picture… opened in the document's folder with only pictures choosable; a picture of a page was taken, its paper removed, placed and applied, without being remembered |
| The Mac app, step 6e (digital signatures and verification) | `cargo test --release`, `cargo clippy --release -p rogeha-reader` (no warnings in `mac/dsign.rs`), and `tools/bundle-mac.sh` on the Mac mini | 1.1.102 | No warnings; all 117 tests pass (71 in the reader, including 5 new Mac digital-signature unit tests); `Rogeha Reader.app` (19 MB) built and signed ad hoc |
| The Mac app, page operations and combining PDFs | `cargo test --release`, `cargo clippy --release -p rogeha-reader` (no warnings in `mac/pages.rs` or `mac/sidebar.rs`), and `tools/bundle-mac.sh` on the Mac mini | 1.1.102 | No warnings; all 117 tests pass (71 in the reader, including 5 new Mac page-operations unit tests); `Rogeha Reader.app` (19 MB) built and signed ad hoc |
| The Mac app, document tools (Black out, Compress PDF, OCR) | `cargo test --release` and `tools/bundle-mac.sh` on the Mac mini | 1.1.102 | No compiler warnings; all 121 tests pass (75 in the reader, including 9 new Mac tests for redact, compress and OCR); `Rogeha Reader.app` (19 MB) built and signed ad hoc |
| The Mac app, native printing (`File > Print…`, ⌘P) | `cargo test --release`, `cargo clippy --release -p rogeha-reader` (no warnings in `mac/print.rs`), and `tools/bundle-mac.sh` on the Mac mini | 1.1.102 | No warnings; all 115 tests pass (69 in the reader, including 3 new Mac printing unit tests); `Rogeha Reader.app` (19 MB) built and signed ad hoc |
| The Mac app, AI Assistant (`Tools > Assistant`, ⌥⌘A) | `cargo test --release`, `cargo clippy --release -p rogeha-reader` (no warnings in `mac/assistant.rs`), and `tools/bundle-mac.sh` on the Mac mini | 1.1.102 | No warnings; all 116 tests pass (70 in the reader, including 4 new Mac assistant unit tests); `Rogeha Reader.app` (19 MB) built and signed ad hoc |
| The Mac app, reading & polish (Two Pages, Dark Pages, clickable links, recovery copies, macOS system fonts) | `cargo test --release` and `tools/bundle-mac.sh` on the Mac mini | 1.1.102 | No compiler warnings; all 114 tests pass (68 in the reader, including new two-page layout and link-safety tests); `Rogeha Reader.app` (19 MB) built and signed ad hoc |
| The Mac app, packaging (`.icns` icon, sandbox entitlements, hardened-runtime signing, `.dmg`) | `tools/bundle-mac.sh --sandbox --dmg`, `codesign --verify --deep --strict`, `codesign -d --entitlements -`, and `cargo test --release` on the Mac mini | 1.1.102 | `AppIcon.icns` (109 KB) generated and bundled; sandbox entitlements verified; `codesign --verify --deep --strict` passed; `Rogeha-Reader-1.1.101.dmg` (11 MB) created; all 112 tests pass |
| The Mac app, Rogeha Studio UI & toolbar parity (toolbar, status bar, About, Fit Page, spread modes, Outline/Pages/Comments panels) | `cargo test --release` (zero warnings), `tools/bundle-mac.sh --dmg`, and live window `screencapture` on `rogeha-reader-tour.pdf` with `-Sidebar TableOfContents` on the Mac mini | 1.1.123 | All 140 automated tests pass with zero warnings; `Rogeha Reader.app` (20 MB) and `.dmg` (11 MB) built; real window screenshot shows wrapped Rogeha Studio toolbar, Outline sidebar, PDF canvas, and bottom status bar with form hint |
| The Mac app, docked Rogeha Studio Assistant panel & Settings card | `cargo test --release` (zero warnings), `tools/bundle-mac.sh --dmg`, and live window `screencapture` on `rogeha-reader-tour.pdf` with Tools > Assistant and both Claude and OpenAI/Local Settings cards open (test API keys in env; Mac mini) | 1.1.124 | All 140 automated tests pass with zero warnings; `Rogeha Reader.app` (20 MB) and `.dmg` (11 MB) built; real window screenshots show docked right Assistant split pane (`320` pt), inline Rogeha Studio Settings card (Claude model & thoroughness dropdowns, OpenAI/Local presets, primary `Save settings` & conditional `Remove key`), unwrapped notes, bottom quick actions (`Summarize`, `Explain this page`, `Translate page ⌄`), and input/Send bar |

## Measurements

On a laptop with a 2880 x 1800 screen at 200%, window 2200 x 1640 dots.

| What | Value | Build |
| --- | --- | --- |
| Time to the first page (14-page paper, datasheet, colour flyer) | about 110, 155, 240 ms | 1.0.25 |
| Memory, empty window | 21 MB | 1.0.25 |
| Memory, one document open, one page on screen | 39 to 44 MB | 1.0.25 |
| Time to draw a frame | about 6 ms (slowest in a ten-page run: 24 ms) | 1.0.25 |
| Print job, 14-page paper | 74 MB of picture data (460 MB as whole pictures) | 1.0.24 |
| Store package | 11 MB | 1.0.30 |

## Not checked

Things no test covers and nobody has tried by hand. Each is a risk until someone does.

- The assistant and translation against a live AI service (only against a local stand-in).
- A mail link clicked (the same code as a web link, which was clicked). A web or mail link is handed to Windows at
  once, without a question; only its address shows on hover.
- Black out on a real bank statement (the audit's made-up one and a made-up scan were checked).
- NVDA (Narrator was checked), and a screen reader on a scanned page without recognised text (it has no text to read).
- The "Save changes to a signed document?" question on screen (it is skipped in scripted runs).
- Which key the assistant sends after a change of address was read in the code, not run: the saved Windows
  credentials were not touched.
- How smooth scrolling feels (pages were seen drawn while scrolling, but frame times were not measured).
- Text recognition (OCR) from the Store package.
- The reader's icon in Explorer and the Start menu, and the Default apps page.
- "Make default viewer" from the Store package.
- macOS: the Mac app (1.1.102) opens documents, scrolls and zooms through them (including Two Pages `⌘2` and
  Dark Pages `⌥⌘D`), follows internal and web/mail links, keeps crash-recovery copies, uses installed macOS
  system fonts (`crates/core/src/fonts.rs`), has the sidebar and Find, keeps
  recent files with their places, opens documents as tabs, selects text, marks it, has notes and comments
  with their list, fills in forms, signs by hand, checks and creates digital (certificate) signatures, organises pages (rotate, reorder, delete, insert PDFs), has Black out (redact), Compress PDF and Recognize Text (OCR), prints through macOS's native Print sheet (`⌘P`), has the AI Assistant (`⌥⌘A`) talking to `rogeha-agent`, undoes
  and saves. Not tried there by hand: the keys that scroll, a trackpad pinch, clicks on thumbnails and headings,
  Find with its marks on the pages, Copy (the computer-use tools leave the pasteboard alone), Save As…,
  Don't Save in the closing sheet, quitting with unsaved changes, Escape and ⌫ for comments, and the
  comments list with VoiceOver (it is drawn, not a table, so VoiceOver does not read it yet). For forms:
  a password field, a list box, ⇧Tab, Undo while typing in a field, a field typed in while the zoom
  changes, and forms with VoiceOver. For signing: drawing on the pad (the computer-use tools cannot drag
  inside a sheet), a signature on the second of two pages, and the sheet with VoiceOver (from 1.1.100 the saved
  signatures' picture buttons carry names for it, "Saved signature 1" and so on). For digital signatures:
  the Signatures sheet, Sign with Certificate sheet, creating a self-signed `.p12`, and the signed-document
  save warning on screen. For page operations:
  dragging thumbnails to reorder, ⌘/⇧-click multi-select, Rotate Left/Right, Move Page Up/Down, Delete Page,
  and Insert Pages from File on screen. For Black out, Compress PDF
  and OCR: dragging/removing redaction boxes, Mark everywhere, compressing a scan with Cancel, and downloading
  OCR language data + recognizing a scan on screen. For printing: opening
  the macOS Print sheet, Save as PDF, and printing on a physical printer. For the assistant:
  opening the panel, saving an API key in Keychain, streaming a live reply, and answering a tool approval alert
  on screen. For reading & polish:
  toggling Two Pages and Dark Pages, clicking internal/external links, recovering a copy after a forced quit,
  and rendering CJK/non-embedded fonts on screen. Linux builds
  and passes the tests (1.1.65) but has no app of its own.

## Known problems in this build

- Blacking out does not change attached files. The search of the written copy reports a marked text found in
  one (as "a place inside the file"), so the person is warned before sending it. Bookmarks and properties go
  only when they mention a text given to "Mark everywhere"; a box dragged by hand does not look at them.
- The reader signs only with RSA certificates, and does not check Ed25519 signatures (P-256, P-384 and P-521 are
  checked).
- In a compressed file, the transparency mask of a reduced picture stays at its full size.
<!-- by hand: end -->
