//! The AI assistant right side panel (`Tools > Assistant`, ⌥⌘A), matching the Windows reader's
//! docked panel layout, inline Rogeha Studio Settings card, model/thoroughness dropdowns,
//! OpenAI/Local quick presets, clickable `[p. N]` page citations, and bottom quick actions.

use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertSecondButtonReturn, NSApplication,
    NSAutoresizingMaskOptions, NSBezierPath, NSButton, NSControlStateValueOff,
    NSControlStateValueOn, NSEvent, NSFontAttributeName, NSForegroundColorAttributeName,
    NSLineBreakMode, NSLinkAttributeName, NSMenu, NSMenuItem,
    NSPopUpButton, NSRectFill, NSScrollView, NSSecureTextField, NSSplitViewItem,
    NSStringDrawing, NSTextField, NSTextView, NSView, NSViewController,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{
    NSDictionary, NSMutableAttributedString, NSObjectProtocol, NSRange, NSString, NSURL,
};
use rogeha_core::{FieldKind, HitQuad, Request};
use serde_json::{Value, json};

use super::comments;
use super::document::{self, Document, WindowDelegate, file_name, with};
use super::find::rect;
use super::{ns, studio};
use crate::agent_host::AgentHost;
use crate::app::assistant::{CLAUDE_MODELS, TRANSLATE_TO, citations};
use crate::theme;

const WIDTH: f64 = 320.0;
const PRESETS: [(&str, &str); 4] = [
    ("OpenAI", "https://api.openai.com/v1"),
    ("OpenRouter", "https://openrouter.ai/api/v1"),
    ("Ollama (local)", "http://localhost:11434/v1"),
    ("LM Studio (local)", "http://localhost:1234/v1"),
];
const EFFORTS: [&str; 3] = ["low", "medium", "high"];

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
    pub(super) item: Option<Retained<NSSplitViewItem>>,
    pane: Option<Pane>,
    host: Option<AgentHost>,
    start_error: Option<String>,
    status: String,
    log: Vec<Entry>,
    busy: bool,
    pending: Option<(String, Pending)>,
    pending_prompt: Option<String>,
    question: String,
    allow_all: bool,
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
            item: None,
            pane: None,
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
            model: CLAUDE_MODELS[0].0.into(),
            base_url: String::new(),
            effort: "medium".into(),
            has_key: false,
        }
    }
}

// ----- Custom Rogeha Studio AppKit views -----

pub(super) struct RootIvars {
    id: usize,
    sep_y: Cell<f64>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "RogehaAssistantPane"]
    #[ivars = RootIvars]
    struct AssistantRoot;

    unsafe impl NSObjectProtocol for AssistantRoot {}

    impl AssistantRoot {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(layout))]
        fn layout_subviews(&self) {
            let _: () = unsafe { msg_send![super(self), layout] };
            let id = self.ivars().id;
            with(id, |d| layout_pane(d));
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            let id = self.ivars().id;
            with(id, |d| {
                refresh_ui(d);
                self.setNeedsDisplay(true);
            });
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: CGRect) {
            let t = studio::tokens(Some(self));
            let b = self.bounds();
            studio::color(t.surface).setFill();
            NSRectFill(b);

            studio::color(t.border_subtle).setFill();
            // Left border dividing the assistant from the document viewport.
            NSRectFill(CGRect {
                origin: CGPoint::ZERO,
                size: CGSize { width: 1.0, height: b.size.height },
            });
            // Separator below header + settings card.
            let y = self.ivars().sep_y.get();
            if y > 0.0 {
                NSRectFill(CGRect {
                    origin: CGPoint { x: 10.0, y },
                    size: CGSize { width: (b.size.width - 20.0).max(0.0), height: 1.0 },
                });
            }
        }
    }
);

pub(super) struct CardIvars;

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "RogehaAssistantSettingsCard"]
    #[ivars = CardIvars]
    struct SettingsCard;

    unsafe impl NSObjectProtocol for SettingsCard {}

    impl SettingsCard {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: CGRect) {
            let t = studio::tokens(Some(self));
            let b = self.bounds();
            let r = CGRect {
                origin: CGPoint { x: 0.5, y: 0.5 },
                size: CGSize { width: (b.size.width - 1.0).max(1.0), height: (b.size.height - 1.0).max(1.0) },
            };
            let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                r,
                theme::RADIUS_MD as f64,
                theme::RADIUS_MD as f64,
            );
            studio::color(t.surface_raised).setFill();
            path.fill();
            path.setLineWidth(1.0);
            studio::color(t.border_subtle).setStroke();
            path.stroke();
        }
    }
);

pub(super) struct ActionBtnIvars {
    primary: bool,
    selected: Cell<bool>,
    hovered: Cell<bool>,
    enabled: Cell<bool>,
    title: RefCell<String>,
    target_ptr: usize,
    action: objc2::runtime::Sel,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "RogehaAssistantButton"]
    #[ivars = ActionBtnIvars]
    struct StudioActionButton;

    unsafe impl NSObjectProtocol for StudioActionButton {}

    impl StudioActionButton {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            if !self.ivars().enabled.get() {
                return;
            }
            self.ivars().hovered.set(true);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            let was = self.ivars().hovered.replace(false);
            self.setNeedsDisplay(true);
            if !was || !self.ivars().enabled.get() {
                return;
            }
            let pt = self.convertPoint_fromView(event.locationInWindow(), None);
            let b = self.bounds();
            if pt.x >= 0.0 && pt.y >= 0.0 && pt.x <= b.size.width && pt.y <= b.size.height {
                let target = self.ivars().target_ptr as *const AnyObject;
                if !target.is_null() {
                    let obj: &AnyObject = unsafe { &*target };
                    let sender: &AnyObject = self;
                    let _: () = unsafe { msg_send![obj, performSelector: self.ivars().action, withObject: sender] };
                }
            }
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: CGRect) {
            let t = studio::tokens(Some(self));
            let enabled = self.ivars().enabled.get();
            let active = self.ivars().primary || self.ivars().selected.get();
            let b = self.bounds();
            let r = CGRect {
                origin: CGPoint { x: 0.5, y: 0.5 },
                size: CGSize { width: (b.size.width - 1.0).max(1.0), height: (b.size.height - 1.0).max(1.0) },
            };
            let fill = if active {
                studio::color(t.steel_500)
            } else if self.ivars().hovered.get() && enabled {
                studio::color(t.steel_100)
            } else {
                studio::color(t.surface)
            };
            let stroke = if active {
                studio::color(t.steel_500)
            } else {
                studio::color(t.border)
            };
            let ink = if !enabled {
                studio::color(t.ink).colorWithAlphaComponent(0.4)
            } else if active {
                studio::color(t.on_steel)
            } else {
                studio::color(t.ink)
            };
            let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                r,
                theme::RADIUS_SM as f64,
                theme::RADIUS_SM as f64,
            );
            if !enabled && active {
                fill.colorWithAlphaComponent(0.45).setFill();
            } else {
                fill.setFill();
            }
            path.fill();
            path.setLineWidth(1.0);
            if !enabled {
                stroke.colorWithAlphaComponent(0.4).setStroke();
            } else {
                stroke.setStroke();
            }
            path.stroke();

            let font = studio::sans(12.5);
            let font_obj: &AnyObject = &font;
            let ink_obj: &AnyObject = &ink;
            unsafe {
                let attrs = NSDictionary::<NSString, AnyObject>::from_slices(
                    &[NSFontAttributeName, NSForegroundColorAttributeName],
                    &[font_obj, ink_obj],
                );
                let s = ns(&self.ivars().title.borrow());
                let sz = s.sizeWithAttributes(Some(&attrs));
                s.drawAtPoint_withAttributes(
                    CGPoint {
                        x: ((b.size.width - sz.width) / 2.0).max(4.0),
                        y: ((b.size.height - sz.height) / 2.0).round(),
                    },
                    Some(&attrs),
                );
            }
        }
    }
);

impl StudioActionButton {
    fn new(
        mtm: MainThreadMarker,
        title: &str,
        primary: bool,
        delegate: &WindowDelegate,
        action: objc2::runtime::Sel,
    ) -> Retained<Self> {
        let font = studio::sans(12.5);
        let font_obj: &AnyObject = &font;
        let w = unsafe {
            let attrs = NSDictionary::<NSString, AnyObject>::from_slices(&[NSFontAttributeName], &[font_obj]);
            ns(title).sizeWithAttributes(Some(&attrs)).width.ceil() + 18.0
        };
        let frame = CGRect {
            origin: CGPoint::ZERO,
            size: CGSize { width: w.max(52.0), height: 24.0 },
        };
        let target: &AnyObject = delegate;
        let this = Self::alloc(mtm).set_ivars(ActionBtnIvars {
            primary,
            selected: Cell::new(false),
            hovered: Cell::new(false),
            enabled: Cell::new(true),
            title: RefCell::new(title.to_owned()),
            target_ptr: (target as *const AnyObject) as usize,
            action,
        });
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    fn set_title(&self, title: &str) {
        let mut t = self.ivars().title.borrow_mut();
        if *t != title {
            *t = title.to_owned();
            self.setNeedsDisplay(true);
        }
    }

    fn set_enabled(&self, on: bool) {
        if self.ivars().enabled.replace(on) != on {
            self.setNeedsDisplay(true);
        }
    }

    fn set_selected(&self, on: bool) {
        if self.ivars().selected.replace(on) != on {
            self.setNeedsDisplay(true);
        }
    }
}

struct Pane {
    _controller: Retained<NSViewController>,
    root: Retained<AssistantRoot>,
    heading_lbl: Retained<NSTextField>,
    new_chat_btn: Retained<StudioActionButton>,
    settings_btn: Retained<StudioActionButton>,
    status_lbl: Retained<NSTextField>,
    // Inline settings card
    settings_card: Retained<SettingsCard>,
    radio_claude: Retained<NSButton>,
    radio_openai: Retained<NSButton>,
    // Claude section
    claude_model_lbl: Retained<NSTextField>,
    claude_model_popup: Retained<NSPopUpButton>,
    effort_lbl: Retained<NSTextField>,
    effort_popup: Retained<NSPopUpButton>,
    claude_note: Retained<NSTextField>,
    // OpenAI / Local section
    url_lbl: Retained<NSTextField>,
    url_field: Retained<NSTextField>,
    preset_btns: Vec<Retained<NSButton>>,
    openai_model_lbl: Retained<NSTextField>,
    openai_model_field: Retained<NSTextField>,
    openai_note: Retained<NSTextField>,
    // Shared settings footer
    key_lbl: Retained<NSTextField>,
    key_field: Retained<NSSecureTextField>,
    key_note: Retained<NSTextField>,
    save_btn: Retained<StudioActionButton>,
    remove_key_btn: Retained<StudioActionButton>,
    // Chat scroll & input
    scroll: Retained<NSScrollView>,
    transcript: Retained<NSTextView>,
    sum_btn: Retained<StudioActionButton>,
    explain_btn: Retained<StudioActionButton>,
    translate_btn: Retained<StudioActionButton>,
    input: Retained<NSTextField>,
    send_btn: Retained<StudioActionButton>,
    hint_lbl: Retained<NSTextField>,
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

#[cfg(test)]
fn format_transcript(log: &[Entry], start_error: Option<&str>) -> String {
    if let Some(err) = start_error {
        return format!("Error: {err}");
    }
    if log.is_empty() {
        return "Ask a question about the document, or ask for something to be done: \"rotate all landscape pages\", \"highlight every mention of the deadline\", \"fill in my name\".".into();
    }
    let mut out = String::new();
    for entry in log {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        match entry {
            Entry::User(t) => {
                out.push_str("You\n");
                out.push_str(t);
            }
            Entry::Assistant(t) => {
                out.push_str("Assistant\n");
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

// ----- Split item lifecycle -----

pub(super) fn build(mtm: MainThreadMarker, id: usize, delegate: &WindowDelegate, height: f64) -> Assistant {
    let frame = CGRect {
        origin: CGPoint::ZERO,
        size: CGSize { width: WIDTH, height },
    };
    let root: Retained<AssistantRoot> = unsafe {
        let this = AssistantRoot::alloc(mtm).set_ivars(RootIvars { id, sep_y: Cell::new(60.0) });
        msg_send![super(this), initWithFrame: frame]
    };
    let target: &AnyObject = delegate;

    let heading_lbl = NSTextField::labelWithString(&ns("Assistant"), mtm);
    heading_lbl.setFont(Some(&studio::semibold(19.0)));
    root.addSubview(&heading_lbl);

    let new_chat_btn = StudioActionButton::new(mtm, "New chat", false, delegate, sel!(assistantNewChat:));
    let settings_btn = StudioActionButton::new(mtm, "Settings", false, delegate, sel!(assistantToggleSettings:));
    root.addSubview(&new_chat_btn);
    root.addSubview(&settings_btn);

    let status_lbl = NSTextField::wrappingLabelWithString(&ns(""), mtm);
    status_lbl.setFont(Some(&studio::sans(12.0)));
    status_lbl.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    root.addSubview(&status_lbl);

    // Inline Settings Card
    let settings_card: Retained<SettingsCard> = unsafe {
        let this = SettingsCard::alloc(mtm).set_ivars(CardIvars);
        msg_send![super(this), initWithFrame: rect(10.0, 62.0, WIDTH - 20.0, 220.0)]
    };
    settings_card.setHidden(true);

    let radio_claude = unsafe {
        NSButton::radioButtonWithTitle_target_action(&ns("Claude (Anthropic)"), Some(target), Some(sel!(assistantProviderChanged:)), mtm)
    };
    radio_claude.setTag(0);
    radio_claude.setFont(Some(&studio::sans(12.5)));
    radio_claude.setState(NSControlStateValueOn);
    settings_card.addSubview(&radio_claude);

    let radio_openai = unsafe {
        NSButton::radioButtonWithTitle_target_action(&ns("OpenAI-compatible or local"), Some(target), Some(sel!(assistantProviderChanged:)), mtm)
    };
    radio_openai.setTag(1);
    radio_openai.setFont(Some(&studio::sans(12.5)));
    settings_card.addSubview(&radio_openai);

    // Claude controls
    let claude_model_lbl = NSTextField::labelWithString(&ns("Model:"), mtm);
    claude_model_lbl.setFont(Some(&studio::sans(12.5)));
    settings_card.addSubview(&claude_model_lbl);

    let claude_model_popup = NSPopUpButton::initWithFrame_pullsDown(
        NSPopUpButton::alloc(mtm),
        rect(0.0, 0.0, 180.0, 24.0),
        false,
    );
    claude_model_popup.setFont(Some(&studio::sans(12.0)));
    for (_, label) in CLAUDE_MODELS {
        claude_model_popup.addItemWithTitle(&ns(label));
    }
    settings_card.addSubview(&claude_model_popup);

    let effort_lbl = NSTextField::labelWithString(&ns("Thoroughness:"), mtm);
    effort_lbl.setFont(Some(&studio::sans(12.5)));
    settings_card.addSubview(&effort_lbl);

    let effort_popup = NSPopUpButton::initWithFrame_pullsDown(
        NSPopUpButton::alloc(mtm),
        rect(0.0, 0.0, 120.0, 24.0),
        false,
    );
    effort_popup.setFont(Some(&studio::sans(12.0)));
    for eff in EFFORTS {
        effort_popup.addItemWithTitle(&ns(eff));
    }
    effort_popup.selectItemAtIndex(1);
    settings_card.addSubview(&effort_popup);

    let claude_note = NSTextField::wrappingLabelWithString(
        &ns("You need your own API key from console.anthropic.com. Usage is billed to your Anthropic account."),
        mtm,
    );
    claude_note.setFont(Some(&studio::sans(11.5)));
    claude_note.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    settings_card.addSubview(&claude_note);

    // OpenAI / Local controls
    let url_lbl = NSTextField::labelWithString(&ns("Address:"), mtm);
    url_lbl.setFont(Some(&studio::sans(12.5)));
    settings_card.addSubview(&url_lbl);

    let url_field = NSTextField::initWithFrame(NSTextField::alloc(mtm), rect(0.0, 0.0, 180.0, 22.0));
    url_field.setFont(Some(&studio::sans(12.0)));
    url_field.setPlaceholderString(Some(&ns("https://api.openai.com/v1")));
    settings_card.addSubview(&url_field);

    let mut preset_btns = Vec::new();
    for (idx, (label, _)) in PRESETS.iter().enumerate() {
        let b = unsafe { NSButton::buttonWithTitle_target_action(&ns(label), Some(target), Some(sel!(assistantPreset:)), mtm) };
        b.setTag(idx as isize);
        b.setFont(Some(&studio::sans(11.5)));
        b.sizeToFit();
        settings_card.addSubview(&b);
        preset_btns.push(b);
    }

    let openai_model_lbl = NSTextField::labelWithString(&ns("Model:"), mtm);
    openai_model_lbl.setFont(Some(&studio::sans(12.5)));
    settings_card.addSubview(&openai_model_lbl);

    let openai_model_field = NSTextField::initWithFrame(NSTextField::alloc(mtm), rect(0.0, 0.0, 180.0, 22.0));
    openai_model_field.setFont(Some(&studio::sans(12.0)));
    openai_model_field.setPlaceholderString(Some(&ns("the model's name at that provider")));
    settings_card.addSubview(&openai_model_field);

    let openai_note = NSTextField::wrappingLabelWithString(
        &ns("The model must support tool (function) calling. Local servers usually need no key."),
        mtm,
    );
    openai_note.setFont(Some(&studio::sans(11.5)));
    openai_note.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    settings_card.addSubview(&openai_note);

    // API key + save/remove
    let key_lbl = NSTextField::labelWithString(&ns("API key:"), mtm);
    key_lbl.setFont(Some(&studio::sans(12.5)));
    settings_card.addSubview(&key_lbl);

    let key_field = NSSecureTextField::initWithFrame(NSSecureTextField::alloc(mtm), rect(0.0, 0.0, 180.0, 22.0));
    key_field.setFont(Some(&studio::sans(12.0)));
    key_field.setPlaceholderString(Some(&ns("paste your key")));
    settings_card.addSubview(&key_field);

    let key_note = NSTextField::wrappingLabelWithString(
        &ns("The key is kept in the macOS Keychain, never in a file."),
        mtm,
    );
    key_note.setFont(Some(&studio::sans(11.5)));
    key_note.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    settings_card.addSubview(&key_note);

    let save_btn = StudioActionButton::new(mtm, "Save settings", true, delegate, sel!(assistantSaveSettings:));
    let remove_key_btn = StudioActionButton::new(mtm, "Remove key", false, delegate, sel!(assistantRemoveKey:));
    remove_key_btn.setHidden(true);
    settings_card.addSubview(&save_btn);
    settings_card.addSubview(&remove_key_btn);
    root.addSubview(&settings_card);

    // Transcript scroll view
    let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), rect(10.0, 66.0, WIDTH - 20.0, 200.0));
    scroll.setHasVerticalScroller(true);
    scroll.setAutohidesScrollers(true);
    scroll.setDrawsBackground(false);
    let transcript = NSTextView::initWithFrame(NSTextView::alloc(mtm), rect(0.0, 0.0, WIDTH - 20.0, 200.0));
    transcript.setEditable(false);
    transcript.setSelectable(true);
    transcript.setDrawsBackground(false);
    transcript.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    transcript.setDelegate(Some(ProtocolObject::from_ref(delegate)));
    scroll.setDocumentView(Some(&transcript));
    root.addSubview(&scroll);

    // Bottom quick-action buttons + input
    let sum_btn = StudioActionButton::new(mtm, "Summarize", false, delegate, sel!(assistantSummarize:));
    let explain_btn = StudioActionButton::new(mtm, "Explain this page", false, delegate, sel!(assistantExplain:));
    let translate_btn = StudioActionButton::new(mtm, "Translate page \u{25be}", false, delegate, sel!(assistantTranslateMenu:));
    root.addSubview(&sum_btn);
    root.addSubview(&explain_btn);
    root.addSubview(&translate_btn);

    let input = NSTextField::initWithFrame(NSTextField::alloc(mtm), rect(10.0, 0.0, WIDTH - 80.0, 26.0));
    input.setFont(Some(&studio::sans(12.5)));
    input.setPlaceholderString(Some(&ns("Ask about this document, or tell me what to do with it")));
    unsafe {
        input.setTarget(Some(target));
        input.setAction(Some(sel!(assistantSend:)));
    }
    root.addSubview(&input);

    let send_btn = StudioActionButton::new(mtm, "Send", false, delegate, sel!(assistantSendOrStop:));
    root.addSubview(&send_btn);

    let hint_lbl = NSTextField::wrappingLabelWithString(
        &ns("Pages the assistant reads are sent to the provider you chose."),
        mtm,
    );
    hint_lbl.setFont(Some(&studio::sans(11.5)));
    hint_lbl.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    root.addSubview(&hint_lbl);

    let controller = NSViewController::new(mtm);
    controller.setView(&root);
    let item = NSSplitViewItem::splitViewItemWithViewController(&controller);
    item.setCanCollapse(true);
    item.setCollapsed(true);
    item.setMinimumThickness(290.0);
    item.setMaximumThickness(460.0);

    let pane = Pane {
        _controller: controller,
        root,
        heading_lbl,
        new_chat_btn,
        settings_btn,
        status_lbl,
        settings_card,
        radio_claude,
        radio_openai,
        claude_model_lbl,
        claude_model_popup,
        effort_lbl,
        effort_popup,
        claude_note,
        url_lbl,
        url_field,
        preset_btns,
        openai_model_lbl,
        openai_model_field,
        openai_note,
        key_lbl,
        key_field,
        key_note,
        save_btn,
        remove_key_btn,
        scroll,
        transcript,
        sum_btn,
        explain_btn,
        translate_btn,
        input,
        send_btn,
        hint_lbl,
    };

    Assistant {
        item: Some(item),
        pane: Some(pane),
        ..Assistant::default()
    }
}

pub(super) fn detach(a: &Assistant) {
    if let Some(p) = &a.pane {
        unsafe {
            p.input.setTarget(None);
            p.transcript.setDelegate(None);
            p.radio_claude.setTarget(None);
            p.radio_openai.setTarget(None);
            for b in &p.preset_btns {
                b.setTarget(None);
            }
        }
    }
}

pub(super) fn is_open(d: &Document) -> bool {
    d.assistant.item.as_ref().is_some_and(|i| !i.isCollapsed())
}

pub(super) fn toggle(id: usize) {
    let open_now = with(id, |d| is_open(d)).unwrap_or(false);
    if open_now {
        close(id);
    } else {
        show(id);
    }
}

pub(super) fn show(id: usize) {
    with(id, |d| {
        if let Some(item) = &d.assistant.item {
            item.setCollapsed(false);
        }
        ensure_started(d, id);
        refresh_ui(d);
        super::toolbar::sync(d);
    });
}

pub(super) fn close(id: usize) {
    with(id, |d| {
        if let Some(item) = &d.assistant.item {
            item.setCollapsed(true);
        }
        super::toolbar::sync(d);
    });
}

pub(super) fn closing(id: usize) {
    with(id, |d| {
        detach(&d.assistant);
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

fn layout_pane(d: &Document) {
    let Some(p) = &d.assistant.pane else { return };
    let bounds = p.root.bounds();
    let w = bounds.size.width;
    let h = bounds.size.height;
    if w < 60.0 || h < 120.0 {
        return;
    }
    let pad = 10.0;
    let inner_w = (w - 2.0 * pad).max(40.0);

    // Header: Assistant | New chat | Settings
    p.heading_lbl.sizeToFit();
    let hh = p.heading_lbl.frame().size.height.max(24.0);
    p.heading_lbl.setFrameOrigin(CGPoint { x: pad, y: 10.0 });
    let sw = p.settings_btn.frame().size.width;
    let nw = p.new_chat_btn.frame().size.width;
    p.settings_btn.setFrameOrigin(CGPoint { x: w - pad - sw, y: 10.0 });
    p.new_chat_btn.setFrameOrigin(CGPoint { x: w - pad - sw - 6.0 - nw, y: 10.0 });

    let mut top_y = 10.0 + hh + 4.0;
    let sh = note_h(&p.status_lbl, inner_w).max(16.0);
    p.status_lbl.setFrame(rect(pad, top_y, inner_w, sh));
    top_y += sh + 6.0;

    // Optional inline Settings Card
    if d.assistant.showing_settings {
        let cw = inner_w;
        let cp = 10.0;
        let note_w = (cw - 2.0 * cp).max(60.0);
        let field_x = 96.0;
        let field_w = (cw - field_x - cp).max(80.0);
        let mut cy = 10.0;

        p.radio_claude.sizeToFit();
        let rw1 = p.radio_claude.frame().size.width;
        p.radio_claude.setFrameOrigin(CGPoint { x: cp, y: cy });
        p.radio_openai.sizeToFit();
        let rw2 = p.radio_openai.frame().size.width;
        if cp + rw1 + 10.0 + rw2 <= cw - cp {
            p.radio_openai.setFrameOrigin(CGPoint { x: cp + rw1 + 10.0, y: cy });
            cy += 24.0;
        } else {
            cy += 22.0;
            p.radio_openai.setFrameOrigin(CGPoint { x: cp, y: cy });
            cy += 24.0;
        }

        if d.assistant.provider == "anthropic" {
            p.claude_model_lbl.setFrame(rect(cp, cy + 3.0, 84.0, 18.0));
            p.claude_model_popup.setFrame(rect(field_x, cy, field_w, 24.0));
            cy += 28.0;

            p.effort_lbl.setFrame(rect(cp, cy + 3.0, 84.0, 18.0));
            p.effort_popup.setFrame(rect(field_x, cy, field_w.min(120.0), 24.0));
            cy += 28.0;

            let nh = note_h(&p.claude_note, note_w);
            p.claude_note.setFrame(rect(cp, cy, note_w, nh));
            cy += nh + 8.0;
        } else {
            p.url_lbl.setFrame(rect(cp, cy + 2.0, 84.0, 18.0));
            p.url_field.setFrame(rect(field_x, cy, field_w, 22.0));
            cy += 26.0;

            let mut px = cp;
            for b in &p.preset_btns {
                let bw = b.frame().size.width;
                if px > cp && px + bw > cw - cp {
                    px = cp;
                    cy += 24.0;
                }
                b.setFrameOrigin(CGPoint { x: px, y: cy });
                px += bw + 4.0;
            }
            cy += 26.0;

            p.openai_model_lbl.setFrame(rect(cp, cy + 2.0, 84.0, 18.0));
            p.openai_model_field.setFrame(rect(field_x, cy, field_w, 22.0));
            cy += 28.0;

            let nh = note_h(&p.openai_note, note_w);
            p.openai_note.setFrame(rect(cp, cy, note_w, nh));
            cy += nh + 8.0;
        }

        p.key_lbl.setFrame(rect(cp, cy + 2.0, 84.0, 18.0));
        p.key_field.setFrame(rect(field_x, cy, field_w, 22.0));
        cy += 26.0;

        let kh = note_h(&p.key_note, note_w);
        p.key_note.setFrame(rect(cp, cy, note_w, kh));
        cy += kh + 8.0;

        p.save_btn.setFrameOrigin(CGPoint { x: cp, y: cy });
        p.remove_key_btn.setFrameOrigin(CGPoint {
            x: cp + p.save_btn.frame().size.width + 8.0,
            y: cy,
        });
        cy += 34.0;

        p.settings_card.setFrame(rect(pad, top_y, cw, cy));
        top_y += cy + 8.0;
    }

    p.root.ivars().sep_y.set(top_y);
    top_y += 6.0;

    // Bottom quick actions + input
    let hint_h = note_h(&p.hint_lbl, inner_w).max(28.0);
    let hint_y = h - pad - hint_h;
    p.hint_lbl.setFrame(rect(pad, hint_y, inner_w, hint_h));

    let send_w = p.send_btn.frame().size.width.max(54.0);
    let input_y = hint_y - 30.0;
    p.input.setFrame(rect(pad, input_y, (inner_w - send_w - 6.0).max(60.0), 24.0));
    p.send_btn.setFrameOrigin(CGPoint { x: w - pad - send_w, y: input_y });

    let mut qx = pad;
    let mut qy = input_y - 32.0;
    let q_btns = [&p.sum_btn, &p.explain_btn, &p.translate_btn];
    // Measure total rows cleanly from bottom up so chips wrap when narrow.
    let mut rows = 1usize;
    let mut rx = pad;
    for b in q_btns {
        let bw = b.frame().size.width;
        if rx > pad && rx + bw > w - pad {
            rows += 1;
            rx = pad;
        }
        rx += bw + 6.0;
    }
    qy -= (rows.saturating_sub(1) as f64) * 28.0;
    let chips_top = qy;
    for b in q_btns {
        let bw = b.frame().size.width;
        if qx > pad && qx + bw > w - pad {
            qx = pad;
            qy += 28.0;
        }
        b.setFrameOrigin(CGPoint { x: qx, y: qy });
        qx += bw + 6.0;
    }

    let scroll_h = (chips_top - 8.0 - top_y).max(40.0);
    p.scroll.setFrame(rect(pad, top_y, inner_w, scroll_h));
    p.root.setNeedsDisplay(true);
}

fn note_h(lbl: &NSTextField, width: f64) -> f64 {
    lbl.sizeThatFits(CGSize { width: width.max(40.0), height: 400.0 }).height.ceil()
}

pub(super) fn refresh_ui(d: &Document) {
    let Some(p) = &d.assistant.pane else { return };
    let t = studio::tokens(Some(&p.root));
    p.heading_lbl.setTextColor(Some(&studio::color(t.ink)));
    p.new_chat_btn.set_enabled(!d.assistant.busy && !d.assistant.log.is_empty());
    p.settings_btn.set_selected(d.assistant.showing_settings);

    if let Some(err) = &d.assistant.start_error {
        p.status_lbl.setStringValue(&ns(err));
        p.status_lbl.setTextColor(Some(&studio::color(t.danger_700)));
    } else {
        p.status_lbl.setStringValue(&ns(&d.assistant.status));
        p.status_lbl.setTextColor(Some(&studio::color(t.ink_muted)));
    }

    p.settings_card.setHidden(!d.assistant.showing_settings);
    let claude = d.assistant.provider == "anthropic";
    p.radio_claude.setState(if claude { NSControlStateValueOn } else { NSControlStateValueOff });
    p.radio_openai.setState(if claude { NSControlStateValueOff } else { NSControlStateValueOn });
    p.claude_model_lbl.setHidden(!claude);
    p.claude_model_popup.setHidden(!claude);
    p.effort_lbl.setHidden(!claude);
    p.effort_popup.setHidden(!claude);
    p.claude_note.setHidden(!claude);
    p.url_lbl.setHidden(claude);
    p.url_field.setHidden(claude);
    for b in &p.preset_btns {
        b.setHidden(claude);
    }
    p.openai_model_lbl.setHidden(claude);
    p.openai_model_field.setHidden(claude);
    p.openai_note.setHidden(claude);

    for lbl in [
        &p.claude_model_lbl,
        &p.effort_lbl,
        &p.url_lbl,
        &p.openai_model_lbl,
        &p.key_lbl,
    ] {
        lbl.setTextColor(Some(&studio::color(t.ink)));
    }
    for note in [&p.claude_note, &p.openai_note, &p.key_note, &p.hint_lbl] {
        note.setTextColor(Some(&studio::color(t.ink_muted)));
    }

    p.key_field.setPlaceholderString(Some(&ns(if d.assistant.has_key {
        "a key is saved; type to replace it"
    } else {
        "paste your key"
    })));
    p.save_btn.set_enabled(!d.assistant.busy);
    p.remove_key_btn.setHidden(!d.assistant.has_key);
    p.remove_key_btn.set_enabled(!d.assistant.busy);

    render_transcript(d, p);

    let ready = !d.assistant.busy && d.assistant.host.is_some() && d.info.is_some();
    p.sum_btn.set_enabled(ready);
    p.explain_btn.set_enabled(ready);
    p.translate_btn.set_enabled(ready);
    p.input.setEnabled(!d.assistant.busy && d.assistant.host.is_some());
    p.send_btn.set_title(if d.assistant.busy { "Stop" } else { "Send" });
    p.send_btn.set_enabled(d.assistant.host.is_some());

    layout_pane(d);
    p.settings_card.setNeedsDisplay(true);
}

fn render_transcript(d: &Document, p: &Pane) {
    let t = studio::tokens(Some(&p.root));
    let out = NSMutableAttributedString::new();

    let append = |text: &str, font: &objc2_app_kit::NSFont, colour: &objc2_app_kit::NSColor, link: Option<usize>| {
        let font_obj: &AnyObject = font;
        let col_obj: &AnyObject = colour;
        let piece = if let Some(page) = link {
            let url = NSURL::URLWithString(&ns(&format!("rogeha-page://{}", page + 1)));
            if let Some(url) = url {
                let url_obj: &AnyObject = &url;
                unsafe {
                    let attrs = NSDictionary::<NSString, AnyObject>::from_slices(
                        &[NSFontAttributeName, NSForegroundColorAttributeName, NSLinkAttributeName],
                        &[font_obj, col_obj, url_obj],
                    );
                    attributed_piece(text, &attrs)
                }
            } else {
                unsafe {
                    let attrs = NSDictionary::<NSString, AnyObject>::from_slices(
                        &[NSFontAttributeName, NSForegroundColorAttributeName],
                        &[font_obj, col_obj],
                    );
                    attributed_piece(text, &attrs)
                }
            }
        } else {
            unsafe {
                let attrs = NSDictionary::<NSString, AnyObject>::from_slices(
                    &[NSFontAttributeName, NSForegroundColorAttributeName],
                    &[font_obj, col_obj],
                );
                attributed_piece(text, &attrs)
            }
        };
        out.appendAttributedString(&piece);
    };

    let ink = studio::color(t.ink);
    let muted = studio::color(t.ink_muted);
    let link_col = studio::color(t.steel_500);
    let err_col = studio::color(t.danger_700);
    let body = studio::sans(13.0);
    let small = studio::sans(12.0);
    let small_b = studio::semibold(12.0);

    if d.assistant.start_error.is_none() && d.assistant.log.is_empty() {
        append(
            "Ask a question about the document, or ask for something to be done: \"rotate all landscape pages\", \"highlight every mention of the deadline\", \"fill in my name\".",
            &body,
            &muted,
            None,
        );
    } else {
        for (idx, entry) in d.assistant.log.iter().enumerate() {
            if idx > 0 {
                append("\n\n", &body, &ink, None);
            }
            match entry {
                Entry::User(text) => {
                    append("You\n", &small_b, &muted, None);
                    append(text, &body, &ink, None);
                }
                Entry::Assistant(text) => {
                    append("Assistant\n", &small_b, &muted, None);
                    for (p_idx, para) in text.split('\n').filter(|s| !s.trim().is_empty()).enumerate() {
                        if p_idx > 0 {
                            append("\n", &body, &ink, None);
                        }
                        for (piece, page) in citations(para) {
                            match page {
                                Some(pg) => append(&format!("[{piece}]"), &body, &link_col, Some(pg)),
                                None => append(&piece, &body, &ink, None),
                            }
                        }
                    }
                }
                Entry::Activity(text) => {
                    append(&format!("\u{00b7} {text}"), &small, &muted, None);
                }
                Entry::Problem(text) => {
                    append(text, &body, &err_col, None);
                }
            }
        }
    }

    if let Some(storage) = unsafe { p.transcript.textStorage() } {
        storage.setAttributedString(&out);
    }
    let len = out.length();
    p.transcript.scrollRangeToVisible(NSRange { location: len, length: 0 });
}

unsafe fn attributed_piece(
    text: &str,
    attrs: &NSDictionary<NSString, AnyObject>,
) -> Retained<objc2_foundation::NSAttributedString> {
    unsafe {
        objc2_foundation::NSAttributedString::initWithString_attributes(
            objc2_foundation::NSAttributedString::alloc(),
            &ns(text),
            Some(attrs),
        )
    }
}

fn sync_settings_fields(d: &Document) {
    let Some(p) = &d.assistant.pane else { return };
    if let Some(idx) = CLAUDE_MODELS.iter().position(|(id, _)| *id == d.assistant.model) {
        p.claude_model_popup.selectItemAtIndex(idx as isize);
    }
    p.openai_model_field.setStringValue(&ns(&d.assistant.model));
    p.url_field.setStringValue(&ns(&d.assistant.base_url));
    let eff = EFFORTS.iter().position(|e| *e == d.assistant.effort).unwrap_or(1);
    p.effort_popup.selectItemAtIndex(eff as isize);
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
        alert.addButtonWithTitle(&ns("Allow all for this question"));
    }
    alert.addButtonWithTitle(&ns("Don\u{2019}t allow"));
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
                        "The user has no saved signature yet. Ask them to create one with Tools > Sign\u{2026} (with \"Remember this signature\" ticked).",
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
    if let Some((call_id, Pending::Edit(ok))) = d.assistant.pending.take() {
        match outcome {
            Ok(()) => tool_result(d, &call_id, ok, false),
            Err(e) => tool_result(d, &call_id, e, true),
        }
    }
}

// ----- UI actions -----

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

pub(super) fn show_translate_menu(id: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let Some((btn, lang)) = with(id, |d| {
        let p = d.assistant.pane.as_ref()?;
        Some((p.translate_btn.clone(), d.translate_to.clone()))
    })
    .flatten() else {
        return;
    };
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    for (idx, name) in TRANSLATE_TO.iter().enumerate() {
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &ns(name),
                Some(sel!(assistantTranslateLang:)),
                &ns(""),
            )
        };
        if let Some(del) = document::delegate(id) {
            let obj: &AnyObject = &del;
            unsafe { item.setTarget(Some(obj)) };
        }
        item.setTag(idx as isize);
        item.setState(if *name == lang { NSControlStateValueOn } else { NSControlStateValueOff });
        menu.addItem(&item);
    }
    let pt = CGPoint { x: 0.0, y: btn.bounds().size.height + 2.0 };
    let _ = menu.popUpMenuPositioningItem_atLocation_inView(None, pt, Some(&btn));
}

pub(super) fn translate_lang(id: usize, tag: isize) {
    if let Some(lang) = TRANSLATE_TO.get(tag.max(0) as usize) {
        translate_page(id, lang);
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
        let p = d.assistant.pane.as_ref()?;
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

pub(super) fn provider_changed(id: usize, tag: isize) {
    with(id, |d| {
        d.assistant.provider = if tag == 0 { "anthropic" } else { "openai" }.into();
        refresh_ui(d);
    });
}

pub(super) fn preset_chosen(id: usize, tag: isize) {
    if let Some((_, url)) = PRESETS.get(tag.max(0) as usize) {
        with(id, |d| {
            d.assistant.base_url = (*url).to_owned();
            if let Some(p) = &d.assistant.pane {
                p.url_field.setStringValue(&ns(url));
            }
        });
    }
}

pub(super) fn citation_clicked(id: usize, link: &AnyObject) -> bool {
    let s = if let Some(u) = link.downcast_ref::<NSURL>() {
        u.absoluteString().map(|s| s.to_string()).unwrap_or_default()
    } else if let Some(s) = link.downcast_ref::<NSString>() {
        s.to_string()
    } else {
        return false;
    };
    let Some(rest) = s.strip_prefix("rogeha-page://") else {
        return false;
    };
    let Ok(page1) = rest.parse::<usize>() else {
        return false;
    };
    if page1 == 0 {
        return false;
    }
    let dest = page1 - 1;
    let from = with(id, |d| {
        let cur = d.shown.unwrap_or(0);
        if dest != cur {
            d.nav_back.push(cur);
            d.nav_forward.clear();
            super::toolbar::sync(d);
            Some(cur + 1)
        } else {
            None
        }
    })
    .flatten();
    document::go_to_page(id, dest);
    if let Some(from) = from {
        super::statusbar::set_message(id, format!("\u{2318}[ goes back to page {from}"), false);
    }
    true
}

pub(super) fn save_settings(id: usize, remove_key: bool) {
    with(id, |d| {
        if d.assistant.busy {
            return;
        }
        let (provider, model, base_url, effort, key) = {
            let Some(p) = &d.assistant.pane else { return };
            let provider = d.assistant.provider.clone();
            let model = if provider == "anthropic" {
                let idx = p.claude_model_popup.indexOfSelectedItem().max(0) as usize;
                CLAUDE_MODELS.get(idx).map_or(d.assistant.model.clone(), |(id, _)| (*id).to_owned())
            } else {
                p.openai_model_field.stringValue().to_string().trim().to_owned()
            };
            let base_url = p.url_field.stringValue().to_string().trim().to_owned();
            let eff_idx = p.effort_popup.indexOfSelectedItem().max(0) as usize;
            let effort = EFFORTS.get(eff_idx).copied().unwrap_or("medium").to_owned();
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
        assert!(text.contains("You\nHello"));
        assert!(text.contains("\u{00b7} Reading page 1"));
        assert!(text.contains("Assistant\nHi there."));
    }
}
