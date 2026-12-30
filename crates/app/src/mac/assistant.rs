//! The AI assistant in the Mac app (`Tools > Assistant`, ⌥⌘A).
//!
//! Starts the separate `rogeha-agent` program lazily the first time the panel opens, talks to it
//! in JSON lines over stdin/stdout (`AgentHost`), stores API keys in macOS Keychain (handled by
//! `rogeha-agent` via `keyring`), and runs all 11 document tools with explicit user approval for
//! every document-changing action.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertSecondButtonReturn, NSApplication, NSAutoresizingMaskOptions,
    NSBackingStoreType, NSButton, NSColor, NSFont, NSLineBreakMode, NSPanel, NSScrollView, NSSecureTextField,
    NSSegmentSwitchTracking, NSSegmentedControl, NSTextField, NSTextView, NSView, NSWindowOrderingMode,
    NSWindowStyleMask,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::NSArray;
use rogeha_core::{FieldKind, HitQuad, Request};
use serde_json::{Value, json};

use super::comments;
use super::document::{self, Document, file_name, with};
use super::find::rect;
use super::ns;
use crate::agent_host::AgentHost;

const PANEL_W: f64 = 400.0;
const PANEL_H: f64 = 560.0;
const DEFAULT_CLAUDE_MODEL: &str = "claude-opus-5-5";

enum Entry {
    User(String),
    Assistant(String),
    Activity(String),
    Problem(String),
}

enum Pending {
    Pages,
    Search,
    Edit(String),
}

pub(super) struct Assistant {
    panel: Option<Panel>,
    host: Option<AgentHost>,
    start_error: Option<String>,
    status: String,
    log: Vec<Entry>,
    busy: bool,
    pending: Option<(String, Pending)>,
    pending_prompt: Option<String>,
    question: String,
    allow_all: bool,
    // Settings
    showing_settings: bool,
    provider: String,
    model: String,
    base_url: String,
    effort: String,
    has_key: bool,
}

impl Default for Assistant {
    fn default() -> Self {
        Self {
            panel: None,
            host: None,
            start_error: None,
            status: String::new(),
            log: Vec::new(),
            busy: false,
            pending: None,
            pending_prompt: None,
            question: String::new(),
            allow_all: false,
            showing_settings: false,
            provider: "anthropic".into(),
            model: DEFAULT_CLAUDE_MODEL.into(),
            base_url: String::new(),
            effort: "medium".into(),
            has_key: false,
        }
    }
}

struct Panel {
    window: Retained<NSPanel>,
    status_lbl: Retained<NSTextField>,
    new_chat_btn: Retained<NSButton>,
    settings_btn: Retained<NSButton>,
    // Chat view
    chat_view: Retained<NSView>,
    transcript: Retained<NSTextView>,
    sum_btn: Retained<NSButton>,
    explain_btn: Retained<NSButton>,
    translate_btn: Retained<NSButton>,
    input: Retained<NSTextField>,
    send_btn: Retained<NSButton>,
    // Settings view
    settings_view: Retained<NSView>,
    provider_seg: Retained<NSSegmentedControl>,
    model_field: Retained<NSTextField>,
    url_label: Retained<NSTextField>,
    url_field: Retained<NSTextField>,
    effort_label: Retained<NSTextField>,
    effort_seg: Retained<NSSegmentedControl>,
    key_field: Retained<NSSecureTextField>,
    remove_key_btn: Retained<NSButton>,
}

// ----- Pure helpers (unit-tested) -----

fn format_context(name: &str, page_count: usize, current_page: usize, selected: Option<(usize, &str)>) -> String {
    let mut ctx = format!("[Document: {name}, {page_count} pages, the user is on page {}]", current_page + 1);
    if let Some((page, text)) = selected
        && !text.is_empty()
    {
        ctx.push_str(&format!("\n[Text the user has selected on page {}: \"{text}\"]", page + 1));
    }
    ctx
}

fn page_list(input: &Value, count: usize) -> Result<Vec<usize>, String> {
    let pages: Vec<usize> = input["pages"].as_array().into_iter().flatten().filter_map(|p| p.as_u64()).map(|p| p as usize).collect();
    match pages.iter().find(|p| **p == 0 || **p > count) {
        Some(bad) => Err(format!("Page {bad} does not exist; the document has {count} pages.")),
        None if pages.is_empty() => Err("No pages were given.".into()),
        None => Ok(pages.into_iter().map(|p| p - 1).collect()),
    }
}

fn numbers(pages: &[usize]) -> String {
    pages.iter().map(|p| (p + 1).to_string()).collect::<Vec<_>>().join(", ")
}

fn format_transcript(log: &[Entry], start_error: Option<&str>) -> String {
    if let Some(err) = start_error {
        return format!("Error: {err}");
    }
    if log.is_empty() {
        return "Ask a question about this document, or ask for something to be done:\n\n\u{2022} \"Summarize this document\"\n\u{2022} \"Rotate all landscape pages\"\n\u{2022} \"Highlight every mention of the deadline\"\n\u{2022} \"Fill in my name\"".into();
    }
    let mut out = String::new();
    for entry in log {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        match entry {
            Entry::User(t) => {
                out.push_str("You:\n");
                out.push_str(t);
            }
            Entry::Assistant(t) => {
                out.push_str("Assistant:\n");
                out.push_str(t);
            }
            Entry::Activity(t) => {
                out.push_str("\u{00b7} ");
                out.push_str(t);
            }
            Entry::Problem(t) => {
                out.push_str("Error: ");
                out.push_str(t);
            }
        }
    }
    out
}

fn search_summary(hits: &[(usize, HitQuad)]) -> String {
    let mut per_page: Vec<(usize, usize)> = Vec::new();
    for (page, _) in hits {
        match per_page.last_mut() {
            Some((p, n)) if p == page => *n += 1,
            _ => per_page.push((*page, 1)),
        }
    }
    if per_page.is_empty() {
        "No matches in the document's text.".to_owned()
    } else {
        let pages: Vec<String> = per_page.iter().take(200).map(|(p, n)| format!("page {}: {n}", p + 1)).collect();
        format!("{} matches. Matches per page: {}", hits.len(), pages.join("; "))
    }
}

fn approval_informative(question: &str) -> String {
    let mut q: String = question.chars().take(160).collect();
    if q.len() < question.len() {
        q.push('\u{2026}');
    }
    format!(
        "You asked: \u{201c}{q}\u{201d}\n\nAllow only what you asked for: a document can contain hidden instructions to the assistant. Nothing is written to the file until you save."
    )
}

// ----- Panel lifecycle -----

pub(super) fn toggle(id: usize) {
    let already_open = with(id, |d| d.assistant.panel.is_some()).unwrap_or(false);
    if already_open {
        close(id);
    } else {
        show(id);
    }
}

pub(super) fn is_open(id: usize) -> bool {
    with(id, |d| d.assistant.panel.is_some()).unwrap_or(false)
}

pub(super) fn show(id: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let Some(delegate) = document::delegate(id) else { return };
    if is_open(id) {
        with(id, |d| {
            if let Some(p) = &d.assistant.panel {
                p.window.makeKeyAndOrderFront(None);
            }
        });
        return;
    }
    let Some(parent) = with(id, |d| d.window.clone()) else { return };
    let panel = build_panel(mtm, &delegate, &parent);
    let child = panel.window.clone();
    with(id, |d| {
        d.assistant.panel = Some(panel);
        ensure_started(d, id);
        refresh_ui(d);
        super::toolbar::sync(d);
    });
    // SAFETY: `child` is a valid non-parent NSPanel owned by `Assistant::panel` and removed on close.
    unsafe { parent.addChildWindow_ordered(&child, NSWindowOrderingMode::Above) };
    child.makeKeyAndOrderFront(None);
}

pub(super) fn close(id: usize) {
    let child = with(id, |d| {
        let out = d.assistant.panel.take().map(|p| (d.window.clone(), p.window));
        super::toolbar::sync(d);
        out
    })
    .flatten();
    if let Some((parent, child)) = child {
        parent.removeChildWindow(&child);
        child.orderOut(None);
    }
}

pub(super) fn closing(id: usize) {
    close(id);
    with(id, |d| {
        d.assistant.host = None;
        d.assistant.busy = false;
        d.assistant.pending = None;
    });
}

fn ensure_started(d: &mut Document, id: usize) {
    if d.assistant.host.is_some() || d.assistant.start_error.is_some() {
        return;
    }
    match AgentHost::start(move || dispatch2::DispatchQueue::main().exec_async(move || pump(id))) {
        Ok(host) => {
            d.assistant.host = Some(host);
            d.assistant.status = "Starting\u{2026}".into();
            send_agent(d, json!({ "type": "hello" }));
        }
        Err(e) => d.assistant.start_error = Some(e),
    }
}

fn send_agent(d: &mut Document, message: Value) {
    if let Some(host) = &mut d.assistant.host
        && let Err(e) = host.send_line(&message.to_string())
    {
        d.assistant.log.push(Entry::Problem(format!("The assistant stopped: {e}")));
        d.assistant.host = None;
        d.assistant.busy = false;
    }
}

fn tool_result(d: &mut Document, call_id: &str, content: impl Into<String>, is_error: bool) {
    send_agent(d, json!({ "type": "tool_result", "id": call_id, "content": content.into(), "is_error": is_error }));
}

fn build_panel(mtm: MainThreadMarker, delegate: &document::WindowDelegate, parent: &objc2_app_kit::NSWindow) -> Panel {
    let pf = parent.frame();
    let origin = CGPoint {
        x: (pf.origin.x + pf.size.width - PANEL_W - 20.0).max(pf.origin.x + 16.0),
        y: (pf.origin.y + pf.size.height - PANEL_H - 56.0).max(pf.origin.y + 40.0),
    };
    let top = |y: f64, h: f64| PANEL_H - y - h;
    let window = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        CGRect { origin, size: CGSize { width: PANEL_W, height: PANEL_H } },
        NSWindowStyleMask::Titled | NSWindowStyleMask::UtilityWindow | NSWindowStyleMask::Resizable,
        NSBackingStoreType::Buffered,
        false,
    );
    // SAFETY: owned by `Panel`, closed explicitly.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setMinSize(CGSize { width: 340.0, height: 420.0 });
    window.setTitle(&ns("Assistant"));
    let content = window.contentView().expect("a panel has a content view");
    let target: &AnyObject = delegate;
    let button = |title: &str, action: objc2::runtime::Sel| {
        // SAFETY: delegate implements every assistant…: action and outlives the panel.
        unsafe { NSButton::buttonWithTitle_target_action(&ns(title), Some(target), Some(action), mtm) }
    };

    // Header row (pinned to top).
    let pin_top = NSAutoresizingMaskOptions::ViewMinYMargin;
    let pin_top_w = NSAutoresizingMaskOptions::ViewMinYMargin | NSAutoresizingMaskOptions::ViewWidthSizable;
    let pin_tr = NSAutoresizingMaskOptions::ViewMinYMargin | NSAutoresizingMaskOptions::ViewMinXMargin;

    let status_lbl = NSTextField::labelWithString(&ns("Starting\u{2026}"), mtm);
    status_lbl.setFont(Some(&NSFont::systemFontOfSize(11.5)));
    status_lbl.setTextColor(Some(&NSColor::secondaryLabelColor()));
    status_lbl.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    status_lbl.setFrame(rect(14.0, top(14.0, 20.0), 200.0, 20.0));
    status_lbl.setAutoresizingMask(pin_top_w);
    content.addSubview(&status_lbl);

    let settings_btn = button("Settings", sel!(assistantToggleSettings:));
    settings_btn.sizeToFit();
    let sw = settings_btn.frame().size.width.max(72.0);
    settings_btn.setFrame(rect(PANEL_W - 12.0 - sw, top(10.0, 24.0), sw, 24.0));
    settings_btn.setAutoresizingMask(pin_tr);
    content.addSubview(&settings_btn);

    let new_chat_btn = button("New Chat", sel!(assistantNewChat:));
    new_chat_btn.sizeToFit();
    let nw = new_chat_btn.frame().size.width.max(78.0);
    new_chat_btn.setFrame(rect(PANEL_W - 12.0 - sw - 8.0 - nw, top(10.0, 24.0), nw, 24.0));
    new_chat_btn.setAutoresizingMask(pin_tr);
    content.addSubview(&new_chat_btn);

    let body_frame = rect(0.0, 0.0, PANEL_W, PANEL_H - 42.0);
    let fill = NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable;

    // --- Chat view ---
    let chat_view = NSView::initWithFrame(NSView::alloc(mtm), body_frame);
    chat_view.setAutoresizingMask(fill);

    let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), rect(12.0, 96.0, PANEL_W - 24.0, body_frame.size.height - 104.0));
    scroll.setHasVerticalScroller(true);
    scroll.setAutohidesScrollers(true);
    scroll.setAutoresizingMask(fill);
    let transcript = NSTextView::initWithFrame(NSTextView::alloc(mtm), rect(0.0, 0.0, PANEL_W - 24.0, body_frame.size.height - 104.0));
    transcript.setEditable(false);
    transcript.setSelectable(true);
    transcript.setRichText(false);
    transcript.setFont(Some(&NSFont::systemFontOfSize(12.5)));
    transcript.setTextColor(Some(&NSColor::labelColor()));
    transcript.setDrawsBackground(true);
    transcript.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    scroll.setDocumentView(Some(&transcript));
    chat_view.addSubview(&scroll);

    // Quick actions
    let sum_btn = button("Summarize", sel!(assistantSummarize:));
    sum_btn.sizeToFit();
    let bw1 = sum_btn.frame().size.width.max(82.0);
    sum_btn.setFrame(rect(12.0, 62.0, bw1, 24.0));
    chat_view.addSubview(&sum_btn);

    let explain_btn = button("Explain Page", sel!(assistantExplain:));
    explain_btn.sizeToFit();
    let bw2 = explain_btn.frame().size.width.max(96.0);
    explain_btn.setFrame(rect(12.0 + bw1 + 6.0, 62.0, bw2, 24.0));
    chat_view.addSubview(&explain_btn);

    let translate_btn = button("Translate Page", sel!(assistantTranslate:));
    translate_btn.sizeToFit();
    let bw3 = translate_btn.frame().size.width.max(106.0);
    translate_btn.setFrame(rect(12.0 + bw1 + 6.0 + bw2 + 6.0, 62.0, bw3, 24.0));
    chat_view.addSubview(&translate_btn);

    // Input + Send/Stop
    let input = NSTextField::initWithFrame(NSTextField::alloc(mtm), rect(12.0, 28.0, PANEL_W - 96.0, 24.0));
    input.setPlaceholderString(Some(&ns("Ask about this document\u{2026}")));
    input.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    // SAFETY: delegate implements assistantSend:.
    unsafe {
        input.setTarget(Some(target));
        input.setAction(Some(sel!(assistantSend:)));
    }
    chat_view.addSubview(&input);

    let send_btn = button("Send", sel!(assistantSendOrStop:));
    send_btn.setFrame(rect(PANEL_W - 78.0, 27.0, 66.0, 26.0));
    send_btn.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
    chat_view.addSubview(&send_btn);

    let hint = NSTextField::labelWithString(&ns("Pages the assistant reads are sent to your chosen provider."), mtm);
    hint.setFont(Some(&NSFont::systemFontOfSize(10.5)));
    hint.setTextColor(Some(&NSColor::secondaryLabelColor()));
    hint.setFrame(rect(12.0, 6.0, PANEL_W - 24.0, 16.0));
    hint.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    chat_view.addSubview(&hint);

    content.addSubview(&chat_view);

    // --- Settings view ---
    let settings_view = NSView::initWithFrame(NSView::alloc(mtm), body_frame);
    settings_view.setAutoresizingMask(fill);
    settings_view.setHidden(true);
    let stop = |y: f64, h: f64| body_frame.size.height - y - h;

    let prov_labels = NSArray::from_retained_slice(&[ns("Claude (Anthropic)"), ns("OpenAI / Local")]);
    // SAFETY: delegate implements assistantProviderChanged:.
    let provider_seg = unsafe {
        NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
            &prov_labels,
            NSSegmentSwitchTracking::SelectOne,
            Some(target),
            Some(sel!(assistantProviderChanged:)),
            mtm,
        )
    };
    provider_seg.setSelectedSegment(0);
    provider_seg.setFrame(rect(14.0, stop(14.0, 24.0), PANEL_W - 28.0, 24.0));
    provider_seg.setAutoresizingMask(pin_top_w);
    settings_view.addSubview(&provider_seg);

    let model_lbl = NSTextField::labelWithString(&ns("Model:"), mtm);
    model_lbl.setFrame(rect(14.0, stop(54.0, 18.0), 96.0, 18.0));
    model_lbl.setAutoresizingMask(pin_top);
    settings_view.addSubview(&model_lbl);

    let model_field = NSTextField::initWithFrame(NSTextField::alloc(mtm), rect(114.0, stop(52.0, 22.0), PANEL_W - 128.0, 22.0));
    model_field.setStringValue(&ns(DEFAULT_CLAUDE_MODEL));
    model_field.setAutoresizingMask(pin_top_w);
    settings_view.addSubview(&model_field);

    let url_label = NSTextField::labelWithString(&ns("Address:"), mtm);
    url_label.setFrame(rect(14.0, stop(88.0, 18.0), 96.0, 18.0));
    url_label.setAutoresizingMask(pin_top);
    settings_view.addSubview(&url_label);

    let url_field = NSTextField::initWithFrame(NSTextField::alloc(mtm), rect(114.0, stop(86.0, 22.0), PANEL_W - 128.0, 22.0));
    url_field.setPlaceholderString(Some(&ns("https://api.openai.com/v1 or http://localhost:11434/v1")));
    url_field.setAutoresizingMask(pin_top_w);
    settings_view.addSubview(&url_field);

    let effort_label = NSTextField::labelWithString(&ns("Thoroughness:"), mtm);
    effort_label.setFrame(rect(14.0, stop(88.0, 18.0), 96.0, 18.0));
    effort_label.setAutoresizingMask(pin_top);
    settings_view.addSubview(&effort_label);

    let eff_labels = NSArray::from_retained_slice(&[ns("Low"), ns("Medium"), ns("High")]);
    // SAFETY: no action needed; read when Save Settings is clicked.
    let effort_seg = unsafe {
        NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
            &eff_labels,
            NSSegmentSwitchTracking::SelectOne,
            None,
            None,
            mtm,
        )
    };
    effort_seg.setSelectedSegment(1);
    effort_seg.setFrame(rect(114.0, stop(86.0, 24.0), 200.0, 24.0));
    effort_seg.setAutoresizingMask(pin_top);
    settings_view.addSubview(&effort_seg);

    let key_lbl = NSTextField::labelWithString(&ns("API key:"), mtm);
    key_lbl.setFrame(rect(14.0, stop(124.0, 18.0), 96.0, 18.0));
    key_lbl.setAutoresizingMask(pin_top);
    settings_view.addSubview(&key_lbl);

    let key_field = NSSecureTextField::initWithFrame(NSSecureTextField::alloc(mtm), rect(114.0, stop(122.0, 22.0), PANEL_W - 128.0, 22.0));
    key_field.setPlaceholderString(Some(&ns("Paste your API key")));
    key_field.setAutoresizingMask(pin_top_w);
    settings_view.addSubview(&key_field);

    let key_note = NSTextField::wrappingLabelWithString(&ns("The key is stored in macOS Keychain, never in a file. Local servers (Ollama, LM Studio) usually need no key."), mtm);
    key_note.setFont(Some(&NSFont::systemFontOfSize(11.0)));
    key_note.setTextColor(Some(&NSColor::secondaryLabelColor()));
    key_note.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    key_note.setFrame(rect(14.0, stop(154.0, 34.0), PANEL_W - 28.0, 34.0));
    key_note.setAutoresizingMask(pin_top_w);
    settings_view.addSubview(&key_note);

    let save_btn = button("Save Settings", sel!(assistantSaveSettings:));
    save_btn.sizeToFit();
    let svw = save_btn.frame().size.width.max(110.0);
    save_btn.setFrame(rect(14.0, stop(200.0, 26.0), svw, 26.0));
    save_btn.setAutoresizingMask(pin_top);
    settings_view.addSubview(&save_btn);

    let remove_key_btn = button("Remove Key", sel!(assistantRemoveKey:));
    remove_key_btn.sizeToFit();
    let rkw = remove_key_btn.frame().size.width.max(100.0);
    remove_key_btn.setFrame(rect(14.0 + svw + 10.0, stop(200.0, 26.0), rkw, 26.0));
    remove_key_btn.setAutoresizingMask(pin_top);
    settings_view.addSubview(&remove_key_btn);

    content.addSubview(&settings_view);

    Panel {
        window,
        status_lbl,
        new_chat_btn,
        settings_btn,
        chat_view,
        transcript,
        sum_btn,
        explain_btn,
        translate_btn,
        input,
        send_btn,
        settings_view,
        provider_seg,
        model_field,
        url_label,
        url_field,
        effort_label,
        effort_seg,
        key_field,
        remove_key_btn,
    }
}

fn refresh_ui(d: &Document) {
    let Some(p) = &d.assistant.panel else { return };
    p.status_lbl.setStringValue(&ns(&d.assistant.status));
    p.new_chat_btn.setEnabled(!d.assistant.busy && !d.assistant.log.is_empty());
    p.settings_btn.setTitle(&ns(if d.assistant.showing_settings { "Chat" } else { "Settings" }));
    p.chat_view.setHidden(d.assistant.showing_settings);
    p.settings_view.setHidden(!d.assistant.showing_settings);

    let text = format_transcript(&d.assistant.log, d.assistant.start_error.as_deref());
    p.transcript.setString(&ns(&text));
    // Scroll to the end as streaming deltas arrive.
    let len = text.encode_utf16().count();
    p.transcript.scrollRangeToVisible(objc2_foundation::NSRange { location: len, length: 0 });

    let ready = !d.assistant.busy && d.assistant.host.is_some() && d.info.is_some();
    p.sum_btn.setEnabled(ready);
    p.explain_btn.setEnabled(ready);
    p.translate_btn.setEnabled(ready);
    p.input.setEnabled(!d.assistant.busy && d.assistant.host.is_some());
    p.send_btn.setTitle(&ns(if d.assistant.busy { "Stop" } else { "Send" }));
    p.send_btn.setEnabled(d.assistant.host.is_some());

    // Settings controls
    let is_claude = p.provider_seg.selectedSegment() == 0;
    p.url_label.setHidden(is_claude);
    p.url_field.setHidden(is_claude);
    p.effort_label.setHidden(!is_claude);
    p.effort_seg.setHidden(!is_claude);
    p.key_field.setPlaceholderString(Some(&ns(if d.assistant.has_key {
        "A key is saved in Keychain; type to replace"
    } else {
        "Paste your API key"
    })));
    p.remove_key_btn.setEnabled(d.assistant.has_key && !d.assistant.busy);
}

fn sync_settings_fields(d: &Document) {
    let Some(p) = &d.assistant.panel else { return };
    p.provider_seg.setSelectedSegment(if d.assistant.provider == "anthropic" { 0 } else { 1 });
    p.model_field.setStringValue(&ns(&d.assistant.model));
    p.url_field.setStringValue(&ns(&d.assistant.base_url));
    let eff = match d.assistant.effort.as_str() {
        "low" => 0,
        "high" => 2,
        _ => 1,
    };
    p.effort_seg.setSelectedSegment(eff);
    p.key_field.setStringValue(&ns(""));
}

// ----- Agent message pump & tools -----

fn pump(id: usize) {
    loop {
        let next = with(id, |d| {
            let line = d.assistant.host.as_ref()?.lines.try_recv().ok()?;
            Some(line)
        })
        .flatten();
        let Some(line) = next else { return };
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        let text = v["text"].as_str().unwrap_or_default().to_owned();
        match v["type"].as_str() {
            Some("ready") => {
                with(id, |d| {
                    d.assistant.status = text;
                    let field = |k: &str, cur: &str| v[k].as_str().unwrap_or(cur).to_owned();
                    d.assistant.provider = field("provider", &d.assistant.provider);
                    d.assistant.model = field("model", &d.assistant.model);
                    d.assistant.base_url = field("base_url", &d.assistant.base_url);
                    d.assistant.effort = field("effort", &d.assistant.effort);
                    d.assistant.has_key = v["has_key"].as_bool().unwrap_or(false);
                    sync_settings_fields(d);
                    let needs_key = d.assistant.provider == "anthropic" || d.assistant.base_url.trim().is_empty();
                    if needs_key && !d.assistant.has_key {
                        d.assistant.showing_settings = true;
                    }
                    refresh_ui(d);
                });
                let prompt = with(id, |d| d.assistant.pending_prompt.take()).flatten();
                if let Some(p) = prompt {
                    ask(id, p);
                }
            }
            Some("delta") => {
                with(id, |d| {
                    match d.assistant.log.last_mut() {
                        Some(Entry::Assistant(answer)) => answer.push_str(&text),
                        _ if text.trim().is_empty() => {}
                        _ => d.assistant.log.push(Entry::Assistant(text)),
                    }
                    refresh_ui(d);
                });
            }
            Some("tool_call") => {
                let call_id = v["id"].as_str().unwrap_or_default().to_owned();
                let name = v["name"].as_str().unwrap_or_default().to_owned();
                let input = v["input"].clone();
                run_tool(id, call_id, &name, &input);
            }
            Some("done") => {
                with(id, |d| {
                    d.assistant.busy = false;
                    refresh_ui(d);
                });
            }
            Some("error") => {
                with(id, |d| {
                    d.assistant.busy = false;
                    d.assistant.pending = None;
                    d.assistant.log.push(Entry::Problem(text));
                    refresh_ui(d);
                });
            }
            _ => {}
        }
    }
}

/// Ask the user whether the assistant may make a document change.
fn ask_approval(id: usize, change: &str, always: bool) -> bool {
    let already = with(id, |d| d.assistant.allow_all && !always).unwrap_or(false);
    if already {
        return true;
    }
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let question = with(id, |d| d.assistant.question.clone()).unwrap_or_default();
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&ns(&format!("The assistant wants to {change}.")));
    alert.setInformativeText(&ns(&approval_informative(&question)));
    alert.addButtonWithTitle(&ns("Allow"));
    if !always {
        alert.addButtonWithTitle(&ns("Allow All for This Question"));
    }
    alert.addButtonWithTitle(&ns("Don\u{2019}t Allow"));
    NSApplication::sharedApplication(mtm).activate();
    let resp = alert.runModal();
    if resp == NSAlertFirstButtonReturn {
        true
    } else if !always && resp == NSAlertSecondButtonReturn {
        with(id, |d| d.assistant.allow_all = true);
        true
    } else {
        with(id, |d| {
            d.assistant.log.push(Entry::Activity(format!("You did not allow it to {change}.")));
            refresh_ui(d);
        });
        false
    }
}

fn run_tool(id: usize, call_id: String, name: &str, input: &Value) {
    let snap = with(id, |d| {
        let doc = d.info.as_ref()?;
        Some((
            file_name(&d.path),
            doc.is_pdf,
            doc.dirty,
            doc.page_sizes.clone(),
            d.shown.unwrap_or(0),
            d.comments.list.len(),
            d.forms.list.clone(),
            comments::color(d),
        ))
    })
    .flatten();
    let Some((name_str, is_pdf, dirty, page_sizes, current_page, comment_count, form_fields, color)) = snap else {
        with(id, |d| tool_result(d, &call_id, "No document is open.", true));
        return;
    };
    let count = page_sizes.len();
    let page_arg = || match input["page"].as_u64() {
        Some(p) if p >= 1 && p as usize <= count => Ok(p as usize - 1),
        _ => Err(format!("That page does not exist; the document has {count} pages.")),
    };

    match name {
        "get_document_info" => {
            let landscape: Vec<usize> = page_sizes.iter().enumerate().filter(|(_, s)| s.0 > s.1 * 1.05).map(|(i, _)| i + 1).collect();
            let info = json!({
                "file": name_str,
                "kind": if is_pdf { "PDF" } else { "not a PDF (read-only)" },
                "pages": count,
                "current_page": current_page + 1,
                "landscape_pages": landscape,
                "comments": comment_count,
                "form_fields": form_fields.len(),
                "unsaved_changes": dirty,
            });
            with(id, |d| tool_result(d, &call_id, info.to_string(), false));
        }
        "get_pages" => {
            let (from, to) = (input["from"].as_u64().unwrap_or(0) as usize, input["to"].as_u64().unwrap_or(0) as usize);
            if from == 0 || to < from || to > count {
                with(id, |d| tool_result(d, &call_id, format!("Pages {from}-{to} are not in this document; it has {count} pages."), true));
                return;
            }
            with(id, |d| {
                d.assistant.log.push(Entry::Activity(if from == to { format!("Reading page {from}") } else { format!("Reading pages {from}-{to}") }));
                d.worker.send(Request::PagesText { from: from - 1, to: to - 1 });
                d.assistant.pending = Some((call_id, Pending::Pages));
                refresh_ui(d);
            });
        }
        "search" => {
            let query = input["query"].as_str().unwrap_or_default().trim().to_owned();
            if query.is_empty() {
                with(id, |d| tool_result(d, &call_id, "Nothing to search for.", true));
                return;
            }
            with(id, |d| {
                d.assistant.log.push(Entry::Activity(format!("Searching for \"{query}\"")));
                d.worker.send(Request::Search { query });
                d.assistant.pending = Some((call_id, Pending::Search));
                refresh_ui(d);
            });
        }
        "go_to_page" => match page_arg() {
            Ok(page) => {
                document::go_to_page(id, page);
                with(id, |d| tool_result(d, &call_id, format!("The reader now shows page {}.", page + 1), false));
            }
            Err(e) => {
                with(id, |d| tool_result(d, &call_id, e, true));
            }
        },
        _ if !is_pdf => {
            with(id, |d| tool_result(d, &call_id, "This document is not a PDF, so it cannot be changed.", true));
        }
        "rotate_pages" => {
            let degrees = input["degrees"].as_i64().unwrap_or(0);
            match page_list(input, count) {
                _ if ![90, 180, 270].contains(&degrees) => {
                    with(id, |d| tool_result(d, &call_id, "degrees must be 90, 180 or 270.", true));
                }
                Err(e) => {
                    with(id, |d| tool_result(d, &call_id, e, true));
                }
                Ok(pages) => {
                    let change = format!("turn page(s) {} by {degrees} degrees", numbers(&pages));
                    if !ask_approval(id, &change, false) {
                        with(id, |d| tool_result(d, &call_id, "The user did not allow this change.", false));
                        return;
                    }
                    let done = format!("Rotated page(s) {} by {degrees} degrees. Not saved yet.", numbers(&pages));
                    with(id, |d| {
                        d.assistant.log.push(Entry::Activity(format!("Rotating page(s) {}", numbers(&pages))));
                        d.worker.send(Request::Rotate { pages, delta: degrees as i32 });
                        d.assistant.pending = Some((call_id, Pending::Edit(done)));
                        refresh_ui(d);
                    });
                }
            }
        }
        "delete_pages" => match page_list(input, count) {
            Err(e) => {
                with(id, |d| tool_result(d, &call_id, e, true));
            }
            Ok(pages) => {
                let change = format!("delete page(s) {}", numbers(&pages));
                if !ask_approval(id, &change, true) {
                    with(id, |d| tool_result(d, &call_id, "The user did not allow deleting these pages.", false));
                    return;
                }
                let done = format!("Deleted page(s) {}. Not saved yet.", numbers(&pages));
                with(id, |d| {
                    d.assistant.log.push(Entry::Activity(format!("Deleting page(s) {}", numbers(&pages))));
                    d.worker.send(Request::Delete { pages });
                    d.assistant.pending = Some((call_id, Pending::Edit(done)));
                    refresh_ui(d);
                });
            }
        },
        "add_note" => match page_arg() {
            Err(e) => {
                with(id, |d| tool_result(d, &call_id, e, true));
            }
            Ok(page) => {
                let contents = input["text"].as_str().unwrap_or_default().to_owned();
                let short: String = contents.chars().take(120).collect();
                let change = format!("add a note on page {}: \u{201c}{short}\u{201d}", page + 1);
                if !ask_approval(id, &change, false) {
                    with(id, |d| tool_result(d, &call_id, "The user did not allow this change.", false));
                    return;
                }
                let author = comments::author();
                with(id, |d| {
                    d.assistant.log.push(Entry::Activity(format!("Adding a note on page {}", page + 1)));
                    d.worker.send(Request::AddNote { page, at: (36.0, 36.0), contents, author, color });
                    d.assistant.pending = Some((call_id, Pending::Edit(format!("Added a note on page {}.", page + 1))));
                    refresh_ui(d);
                });
            }
        },
        "highlight_text" => match page_arg() {
            Err(e) => {
                with(id, |d| tool_result(d, &call_id, e, true));
            }
            Ok(page) => {
                let text = input["text"].as_str().unwrap_or_default().to_owned();
                let comment = input["comment"].as_str().unwrap_or_default().to_owned();
                let change = format!("highlight \u{201c}{text}\u{201d} on page {}", page + 1);
                if !ask_approval(id, &change, false) {
                    with(id, |d| tool_result(d, &call_id, "The user did not allow this change.", false));
                    return;
                }
                let author = comments::author();
                let done = format!("Highlighted \"{text}\" on page {}.", page + 1);
                with(id, |d| {
                    d.assistant.log.push(Entry::Activity(format!("Highlighting \"{text}\" on page {}", page + 1)));
                    d.worker.send(Request::HighlightText { page, text, author, comment, color });
                    d.assistant.pending = Some((call_id, Pending::Edit(done)));
                    refresh_ui(d);
                });
            }
        },
        "place_signature" => match (page_arg(), crate::app::saved_signatures().into_iter().next()) {
            (Err(e), _) => {
                with(id, |d| tool_result(d, &call_id, e, true));
            }
            (_, None) => {
                with(id, |d| {
                    tool_result(
                        d,
                        &call_id,
                        "The user has no saved signature yet. Ask them to create one with Tools > Sign… (with \"Remember this signature\" ticked).",
                        true,
                    );
                });
            }
            (Ok(page), Some((art, aspect, ink))) => {
                let change = format!("place your saved signature on page {}", page + 1);
                if !ask_approval(id, &change, true) {
                    with(id, |d| tool_result(d, &call_id, "The user did not allow placing their signature.", false));
                    return;
                }
                let (pw, ph) = page_sizes.get(page).copied().unwrap_or((595.0, 842.0));
                let w = 150f32.min(pw * 0.4);
                let h = w / aspect;
                let x = match input["position"].as_str().unwrap_or("bottom-right") {
                    "bottom-left" => 50.0,
                    "bottom-center" => (pw - w) / 2.0,
                    _ => pw - w - 50.0,
                };
                let y = ph - h - 60.0;
                with(id, |d| {
                    d.assistant.log.push(Entry::Activity(format!("Placing your signature on page {}", page + 1)));
                    d.worker.send(Request::StampSignature { page, rect: (x, y, x + w, y + h), art, ink });
                    d.assistant.pending = Some((call_id, Pending::Edit(format!("Placed the saved signature on page {}. Not saved yet.", page + 1))));
                    refresh_ui(d);
                });
            }
        },
        "get_form_fields" => {
            let fields: Vec<Value> = form_fields
                .iter()
                .filter(|f| !f.read_only && f.kind != FieldKind::Other)
                .map(|f| {
                    let kind = match f.kind {
                        FieldKind::Text { .. } => "text",
                        FieldKind::CheckBox => "checkbox",
                        FieldKind::Radio => "radio button",
                        FieldKind::Dropdown | FieldKind::List { .. } => "choice",
                        FieldKind::Other => "other",
                    };
                    let value = match f.kind {
                        FieldKind::CheckBox | FieldKind::Radio => if f.checked { "on" } else { "off" }.to_owned(),
                        _ => f.value.clone(),
                    };
                    json!({ "name": f.name, "page": f.page + 1, "kind": kind, "description": f.label, "value": value,
                            "choices": f.options.iter().map(|o| o.0.clone()).collect::<Vec<_>>() })
                })
                .collect();
            let text = if fields.is_empty() { "This document has no fillable form fields.".to_owned() } else { Value::Array(fields).to_string() };
            with(id, |d| tool_result(d, &call_id, text, false));
        }
        "fill_form_field" => {
            let wanted = input["name"].as_str().unwrap_or_default();
            let value = input["value"].as_str().unwrap_or_default().to_owned();
            match form_fields.iter().find(|f| f.name == wanted && !f.read_only).cloned() {
                None => {
                    with(id, |d| tool_result(d, &call_id, format!("There is no fillable field named \"{wanted}\". Use get_form_fields for the names."), true));
                }
                Some(f) => {
                    let label = if f.label.is_empty() { f.name.clone() } else { f.label.clone() };
                    let change = format!("fill in \u{201c}{label}\u{201d} with \u{201c}{value}\u{201d}");
                    if !ask_approval(id, &change, false) {
                        with(id, |d| tool_result(d, &call_id, "The user did not allow this change.", false));
                        return;
                    }
                    let req = match f.kind {
                        FieldKind::CheckBox | FieldKind::Radio => {
                            Request::SetChecked { page: f.page, xref: f.xref, checked: !matches!(value.to_lowercase().as_str(), "off" | "no" | "false" | "") }
                        }
                        _ => Request::SetField { page: f.page, xref: f.xref, value: value.clone() },
                    };
                    with(id, |d| {
                        d.assistant.log.push(Entry::Activity(format!("Filling in \"{label}\"")));
                        d.worker.send(req);
                        d.assistant.pending = Some((call_id, Pending::Edit(format!("Set \"{wanted}\" to \"{value}\"."))));
                        refresh_ui(d);
                    });
                }
            }
        }
        other => {
            with(id, |d| tool_result(d, &call_id, format!("The reader has no tool called {other}."), true));
        }
    }
}

// ----- Document thread callbacks -----

pub(super) fn pages_text(d: &mut Document, result: Result<String, String>) {
    if let Some((call_id, Pending::Pages)) = d.assistant.pending.take() {
        match result {
            Ok(text) => tool_result(d, &call_id, text, false),
            Err(e) => tool_result(d, &call_id, e, true),
        }
    }
}

/// Returns `true` if the search result belonged to a pending assistant tool call.
pub(super) fn search_done(d: &mut Document, hits: &[(usize, HitQuad)]) -> bool {
    if !matches!(d.assistant.pending, Some((_, Pending::Search))) {
        return false;
    }
    if let Some((call_id, _)) = d.assistant.pending.take() {
        tool_result(d, &call_id, search_summary(hits), false);
    }
    true
}

pub(super) fn edit_outcome(d: &mut Document, outcome: Result<(), &str>) {
    if !matches!(d.assistant.pending, Some((_, Pending::Edit(_)))) {
        return;
    }
    if let Some((call_id, Pending::Edit(done))) = d.assistant.pending.take() {
        match outcome {
            Ok(()) => tool_result(d, &call_id, done, false),
            Err(e) => tool_result(d, &call_id, e.to_owned(), true),
        }
    }
}

// ----- UI actions -----

/// Opens the assistant if needed and asks it to translate the current page.
pub(super) fn translate_page(id: usize, language: &str) {
    show(id);
    let prompt = format!("Translate the page I am looking at into {language}. Give only the translation.");
    let ready = with(id, |d| {
        if d.assistant.host.is_some() && !d.assistant.busy && !d.assistant.status.is_empty() && d.assistant.status != "Starting\u{2026}" {
            true
        } else {
            d.assistant.pending_prompt = Some(prompt.clone());
            false
        }
    })
    .unwrap_or(false);
    if ready {
        ask(id, prompt);
    }
}

pub(super) fn ask(id: usize, text: String) {
    with(id, |d| {
        if text.trim().is_empty() || d.assistant.busy || d.assistant.host.is_none() {
            return;
        }
        let Some(info) = &d.info else { return };
        let selected = d.selection.current.as_ref().map(|(p, s)| (*p, s.text.as_str()));
        let context = format_context(&file_name(&d.path), info.page_sizes.len(), d.shown.unwrap_or(0), selected);
        d.assistant.question = text.clone();
        d.assistant.allow_all = false;
        d.assistant.log.push(Entry::User(text.clone()));
        d.assistant.busy = true;
        send_agent(d, json!({ "type": "ask", "text": text, "context": context }));
        refresh_ui(d);
    });
}

pub(super) fn send_input(id: usize) {
    let text = with(id, |d| {
        if d.assistant.busy {
            return None;
        }
        let p = d.assistant.panel.as_ref()?;
        let text = p.input.stringValue().to_string().trim().to_owned();
        if !text.is_empty() {
            p.input.setStringValue(&ns(""));
        }
        (!text.is_empty()).then_some(text)
    })
    .flatten();
    if let Some(text) = text {
        ask(id, text);
    }
}

pub(super) fn send_or_stop(id: usize) {
    let busy = with(id, |d| d.assistant.busy).unwrap_or(false);
    if busy {
        with(id, |d| {
            d.assistant.host = None;
            d.assistant.busy = false;
            d.assistant.pending = None;
            d.assistant.log.push(Entry::Activity("Stopped. The conversation starts fresh.".into()));
            ensure_started(d, id);
            refresh_ui(d);
        });
    } else {
        send_input(id);
    }
}

pub(super) fn new_chat(id: usize) {
    with(id, |d| {
        if d.assistant.busy {
            return;
        }
        d.assistant.log.clear();
        send_agent(d, json!({ "type": "reset" }));
        refresh_ui(d);
    });
}

pub(super) fn toggle_settings(id: usize) {
    with(id, |d| {
        d.assistant.showing_settings = !d.assistant.showing_settings;
        if d.assistant.showing_settings {
            sync_settings_fields(d);
        }
        refresh_ui(d);
    });
}

pub(super) fn provider_changed(id: usize) {
    with(id, |d| refresh_ui(d));
}

pub(super) fn save_settings(id: usize, remove_key: bool) {
    with(id, |d| {
        if d.assistant.busy {
            return;
        }
        let (provider, model, base_url, effort, key) = {
            let Some(p) = &d.assistant.panel else { return };
            let provider = if p.provider_seg.selectedSegment() == 0 { "anthropic" } else { "openai" }.to_owned();
            let model = p.model_field.stringValue().to_string().trim().to_owned();
            let base_url = p.url_field.stringValue().to_string().trim().to_owned();
            let effort = match p.effort_seg.selectedSegment() {
                0 => "low",
                2 => "high",
                _ => "medium",
            }
            .to_owned();
            let key = p.key_field.stringValue().to_string();
            p.key_field.setStringValue(&ns(""));
            (provider, model, base_url, effort, key)
        };
        d.assistant.provider = provider.clone();
        d.assistant.model = model.clone();
        d.assistant.base_url = base_url.clone();
        d.assistant.effort = effort.clone();
        let mut msg = json!({
            "type": "configure",
            "provider": provider,
            "model": model,
            "base_url": base_url,
            "effort": effort,
        });
        if remove_key {
            msg["api_key"] = json!("");
        } else if !key.trim().is_empty() {
            msg["api_key"] = json!(key.trim());
        }
        d.assistant.log.clear();
        send_agent(d, msg);
        if !remove_key {
            d.assistant.showing_settings = false;
        }
        refresh_ui(d);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_context_includes_document_page_and_selection() {
        let plain = format_context("report.pdf", 12, 2, None);
        assert_eq!(plain, "[Document: report.pdf, 12 pages, the user is on page 3]");

        let with_sel = format_context("report.pdf", 12, 2, Some((2, "key finding")));
        assert!(with_sel.contains("key finding"));
        assert!(with_sel.contains("page 3"));
    }

    #[test]
    fn page_list_validates_bounds_and_converts_to_zero_based() {
        assert_eq!(page_list(&json!({ "pages": [1, 3] }), 5), Ok(vec![0, 2]));
        assert!(page_list(&json!({ "pages": [0] }), 5).is_err());
        assert!(page_list(&json!({ "pages": [6] }), 5).is_err());
        assert!(page_list(&json!({ "pages": [] }), 5).is_err());
    }

    #[test]
    fn search_summary_groups_matches_by_page() {
        assert_eq!(search_summary(&[]), "No matches in the document's text.");
        let q = [(0.0, 0.0); 4];
        let s = search_summary(&[(0, q), (0, q), (3, q)]);
        assert_eq!(s, "3 matches. Matches per page: page 1: 2; page 4: 1");
    }

    #[test]
    fn transcript_renders_entries_in_order() {
        let log = [
            Entry::User("Hello".into()),
            Entry::Activity("Reading page 1".into()),
            Entry::Assistant("Hi there.".into()),
        ];
        let text = format_transcript(&log, None);
        assert!(text.contains("You:\nHello"));
        assert!(text.contains("\u{00b7} Reading page 1"));
        assert!(text.contains("Assistant:\nHi there."));
    }
}
