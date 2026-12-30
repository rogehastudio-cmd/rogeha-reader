//! Rogeha Reader's toolbar on macOS: the exact Windows button order, Rogeha Studio bordered
//! controls (`RADIUS_SM = 5px`, `steel_500` active fill), `icons.rs` vector strokes, wrapping
//! layout, and `Recent` / `View` / `Tools` popup menus.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSBezierPath, NSControlStateValueOff, NSControlStateValueOn, NSEvent, NSFontAttributeName,
    NSForegroundColorAttributeName, NSMenu, NSMenuItem, NSMutableParagraphStyle, NSLineBreakMode,
    NSParagraphStyleAttributeName, NSRectFill, NSStringDrawing, NSTextAlignment, NSTextField,
    NSTrackingArea, NSTrackingAreaOptions, NSView,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSDictionary, NSObject, NSObjectProtocol, NSString};

use super::document::{self, Document, ViewMode, with};
use super::{ns, places, studio};
use crate::icons::Icon;
use crate::theme;

const PAD_X: f64 = 8.0;
const PAD_Y: f64 = 6.0;
const ROW_H: f64 = 26.0;
const ROW_GAP: f64 = 6.0;
const BTN_H: f64 = 26.0;
const ICON_BTN_W: f64 = 32.0;
const CHEVRON_BTN_W: f64 = 22.0;
const MENU_BTN_PAD_L: f64 = 10.0;
const MENU_BTN_PAD_R: f64 = 6.0;
const ICON_SIZE: f64 = 20.0;
const CHEV_SIZE: f64 = 14.0;
const ITEM_GAP: f64 = 4.0;
const SEP_SPACE: f64 = 10.0;
const ZOOM_W: f64 = 44.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Open,
    RecentMenu,
    Save,
    SaveAs,
    Print,
    ZoomOut,
    ZoomIn,
    FitWidth,
    FitPage,
    ViewMenu,
    Undo,
    Redo,
    RotateLeft,
    RotateRight,
    Pages,
    Outline,
    Sign,
    Comments,
    ToolsMenu,
    Find,
    Assistant,
    Features,
    About,
}

enum Kind {
    Icon(Icon),
    Chevron,
    Menu(&'static str),
}

pub(super) struct BtnIvars {
    doc_id: usize,
    action: Action,
    kind: Kind,
    selected: Cell<bool>,
    enabled: Cell<bool>,
    hovered: Cell<bool>,
    pressed: Cell<bool>,
    badge: RefCell<String>,
    tracking: RefCell<Option<Retained<NSTrackingArea>>>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "RogehaToolbarButton"]
    #[ivars = BtnIvars]
    pub(super) struct ToolbarButton;

    unsafe impl NSObjectProtocol for ToolbarButton {}

    impl ToolbarButton {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking_areas(&self) {
            let old = self.ivars().tracking.borrow_mut().take();
            if let Some(area) = old {
                self.removeTrackingArea(&area);
            }
            let opts = NSTrackingAreaOptions::MouseEnteredAndExited
                | NSTrackingAreaOptions::ActiveAlways
                | NSTrackingAreaOptions::InVisibleRect;
            let area = unsafe {
                NSTrackingArea::initWithRect_options_owner_userInfo(
                    NSTrackingArea::alloc(),
                    self.bounds(),
                    opts,
                    Some(self),
                    None,
                )
            };
            self.addTrackingArea(&area);
            *self.ivars().tracking.borrow_mut() = Some(area);
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.ivars().hovered.set(true);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.ivars().hovered.set(false);
            self.ivars().pressed.set(false);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            if !self.ivars().enabled.get() {
                return;
            }
            self.ivars().pressed.set(true);
            self.setNeedsDisplay(true);
            match self.ivars().action {
                Action::RecentMenu | Action::ViewMenu | Action::ToolsMenu => {
                    self.ivars().pressed.set(false);
                    self.setNeedsDisplay(true);
                    trigger_action(self.ivars().doc_id, self.ivars().action, self);
                }
                _ => {}
            }
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            let was_pressed = self.ivars().pressed.replace(false);
            self.setNeedsDisplay(true);
            if !was_pressed || !self.ivars().enabled.get() {
                return;
            }
            let pt = self.convertPoint_fromView(event.locationInWindow(), None);
            let b = self.bounds();
            let inside = pt.x >= 0.0 && pt.y >= 0.0 && pt.x <= b.size.width && pt.y <= b.size.height;
            if inside && !matches!(self.ivars().action, Action::RecentMenu | Action::ViewMenu | Action::ToolsMenu) {
                trigger_action(self.ivars().doc_id, self.ivars().action, self);
            }
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: CGRect) {
            draw_button(self);
        }
    }
);

impl ToolbarButton {
    fn new(mtm: MainThreadMarker, doc_id: usize, action: Action, kind: Kind, tip: &str) -> Retained<Self> {
        let width = match kind {
            Kind::Icon(_) => ICON_BTN_W,
            Kind::Chevron => CHEVRON_BTN_W,
            Kind::Menu(label) => {
                let text_w = measure_text(label, &studio::sans(13.0));
                (MENU_BTN_PAD_L + text_w + 4.0 + CHEV_SIZE + MENU_BTN_PAD_R).ceil()
            }
        };
        let frame = CGRect {
            origin: CGPoint::ZERO,
            size: CGSize { width, height: BTN_H },
        };
        let this = Self::alloc(mtm).set_ivars(BtnIvars {
            doc_id,
            action,
            kind,
            selected: Cell::new(false),
            enabled: Cell::new(true),
            hovered: Cell::new(false),
            pressed: Cell::new(false),
            badge: RefCell::new(String::new()),
            tracking: RefCell::new(None),
        });
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        view.setToolTip(Some(&ns(tip)));
        view
    }

    fn set_state(&self, enabled: bool, selected: bool) {
        let changed = self.ivars().enabled.get() != enabled || self.ivars().selected.get() != selected;
        self.ivars().enabled.set(enabled);
        self.ivars().selected.set(selected);
        if changed {
            self.setNeedsDisplay(true);
        }
    }

    fn set_badge(&self, text: &str) {
        let mut badge = self.ivars().badge.borrow_mut();
        if *badge == text {
            return;
        }
        *badge = text.to_owned();
        let extra = if text.is_empty() { 0.0 } else { measure_text(text, &studio::sans(13.0)) + 6.0 };
        let mut frame = self.frame();
        frame.size.width = ICON_BTN_W + extra;
        self.setFrameSize(frame.size);
        self.setNeedsDisplay(true);
    }
}

fn measure_text(text: &str, font: &objc2_app_kit::NSFont) -> f64 {
    let font_obj: &AnyObject = font;
    unsafe {
        let attrs = NSDictionary::<NSString, AnyObject>::from_slices(&[NSFontAttributeName], &[font_obj]);
        ns(text).sizeWithAttributes(Some(&attrs)).width
    }
}

fn draw_button(btn: &ToolbarButton) {
    let t = studio::tokens(Some(btn));
    let enabled = btn.ivars().enabled.get();
    let selected = btn.ivars().selected.get();
    let active_hover = enabled && (btn.ivars().hovered.get() || btn.ivars().pressed.get());
    let bounds = btn.bounds();
    // Inset 0.5pt so the 1pt border stays crisp on Retina and 1x displays alike.
    let rect = CGRect {
        origin: CGPoint { x: 0.5, y: 0.5 },
        size: CGSize {
            width: (bounds.size.width - 1.0).max(1.0),
            height: (bounds.size.height - 1.0).max(1.0),
        },
    };
    let fill = if selected {
        studio::color(t.steel_500)
    } else if active_hover {
        studio::color(t.steel_100)
    } else {
        studio::color(t.surface)
    };
    let stroke = if selected {
        studio::color(t.steel_500)
    } else if active_hover {
        studio::color(t.border_strong)
    } else if !enabled {
        studio::color(t.border).colorWithAlphaComponent(0.45)
    } else {
        studio::color(t.border)
    };
    let ink = if !enabled {
        studio::color(t.ink).colorWithAlphaComponent(0.4)
    } else if selected {
        studio::color(t.on_steel)
    } else {
        studio::color(t.ink)
    };

    let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
        rect,
        theme::RADIUS_SM as f64,
        theme::RADIUS_SM as f64,
    );
    fill.setFill();
    path.fill();
    path.setLineWidth(1.0);
    stroke.setStroke();
    path.stroke();

    let mid_y = bounds.size.height / 2.0;
    match btn.ivars().kind {
        Kind::Icon(icon) => {
            studio::draw_icon(icon, CGPoint { x: ICON_BTN_W / 2.0, y: mid_y }, ICON_SIZE, &ink);
            let badge = btn.ivars().badge.borrow();
            if !badge.is_empty() {
                draw_label(&badge, &studio::sans(13.0), &ink, CGPoint { x: ICON_BTN_W - 2.0, y: mid_y });
            }
        }
        Kind::Chevron => {
            studio::draw_chevron(CGPoint { x: bounds.size.width / 2.0, y: mid_y }, CHEV_SIZE, &ink);
        }
        Kind::Menu(label) => {
            draw_label(label, &studio::sans(13.0), &ink, CGPoint { x: MENU_BTN_PAD_L, y: mid_y });
            studio::draw_chevron(
                CGPoint {
                    x: bounds.size.width - MENU_BTN_PAD_R - CHEV_SIZE / 2.0,
                    y: mid_y,
                },
                CHEV_SIZE,
                &ink,
            );
        }
    }
}

fn draw_label(text: &str, font: &objc2_app_kit::NSFont, colour: &objc2_app_kit::NSColor, left_mid: CGPoint) {
    let style = NSMutableParagraphStyle::new();
    style.setLineBreakMode(NSLineBreakMode::ByClipping);
    let font_obj: &AnyObject = font;
    let colour_obj: &AnyObject = colour;
    let style_obj: &AnyObject = &style;
    unsafe {
        let attrs = NSDictionary::<NSString, AnyObject>::from_slices(
            &[NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName],
            &[font_obj, colour_obj, style_obj],
        );
        let s = ns(text);
        let sz = s.sizeWithAttributes(Some(&attrs));
        let rect = CGRect {
            origin: CGPoint {
                x: left_mid.x,
                y: (left_mid.y - sz.height / 2.0).round(),
            },
            size: CGSize { width: sz.width + 2.0, height: sz.height },
        };
        s.drawInRect_withAttributes(rect, Some(&attrs));
    }
}

// ----- Container view (draws background, separators, and bottom border) -----

pub(super) struct StripIvars {
    seps: RefCell<Vec<CGRect>>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "RogehaToolbarView"]
    #[ivars = StripIvars]
    pub(super) struct ToolbarView;

    unsafe impl NSObjectProtocol for ToolbarView {}

    impl ToolbarView {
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
            let bounds = self.bounds();
            studio::color(t.surface).setFill();
            NSRectFill(bounds);

            studio::color(t.border_subtle).setFill();
            for sep in self.ivars().seps.borrow().iter() {
                NSRectFill(*sep);
            }
            // Bottom hairline separating the toolbar from the document area.
            NSRectFill(CGRect {
                origin: CGPoint { x: 0.0, y: bounds.size.height - 1.0 },
                size: CGSize { width: bounds.size.width, height: 1.0 },
            });
        }
    }
);

impl ToolbarView {
    fn new(mtm: MainThreadMarker, width: f64) -> Retained<Self> {
        let frame = CGRect {
            origin: CGPoint::ZERO,
            size: CGSize { width, height: 38.0 },
        };
        let this = Self::alloc(mtm).set_ivars(StripIvars {
            seps: RefCell::new(Vec::new()),
        });
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

enum Slot {
    Btn(Retained<ToolbarButton>),
    Label(Retained<NSTextField>),
    Sep,
}

pub(super) struct Toolbar {
    pub(super) view: Retained<ToolbarView>,
    slots: Vec<Slot>,
    open: Retained<ToolbarButton>,
    recent: Retained<ToolbarButton>,
    save: Retained<ToolbarButton>,
    save_as: Retained<ToolbarButton>,
    print: Retained<ToolbarButton>,
    zoom_out: Retained<ToolbarButton>,
    zoom_label: Retained<NSTextField>,
    zoom_in: Retained<ToolbarButton>,
    fit_width: Retained<ToolbarButton>,
    fit_page: Retained<ToolbarButton>,
    view_menu: Retained<ToolbarButton>,
    undo: Retained<ToolbarButton>,
    redo: Retained<ToolbarButton>,
    rotate_left: Retained<ToolbarButton>,
    rotate_right: Retained<ToolbarButton>,
    pages: Retained<ToolbarButton>,
    outline: Retained<ToolbarButton>,
    sign: Retained<ToolbarButton>,
    comments: Retained<ToolbarButton>,
    tools_menu: Retained<ToolbarButton>,
    find: Retained<ToolbarButton>,
    assistant: Retained<ToolbarButton>,
    features: Retained<ToolbarButton>,
    about: Retained<ToolbarButton>,
}

pub(super) fn build(mtm: MainThreadMarker, doc_id: usize, width: f64) -> Toolbar {
    let view = ToolbarView::new(mtm, width);
    let btn = |action, kind, tip| ToolbarButton::new(mtm, doc_id, action, kind, tip);

    let open = btn(Action::Open, Kind::Icon(Icon::Open), "Open a file (\u{2318}O)");
    let recent = btn(Action::RecentMenu, Kind::Chevron, "Recent files");
    let save = btn(Action::Save, Kind::Icon(Icon::Save), "Save changes into the file (\u{2318}S)");
    let save_as = btn(Action::SaveAs, Kind::Icon(Icon::SaveAs), "Save a copy under a new name (\u{21e7}\u{2318}S)");
    let print = btn(Action::Print, Kind::Icon(Icon::Print), "Print (\u{2318}P)");

    let zoom_out = btn(Action::ZoomOut, Kind::Icon(Icon::ZoomOut), "Zoom out (\u{2318}-)");
    let zoom_label = NSTextField::labelWithString(&ns("100%"), mtm);
    zoom_label.setFont(Some(&studio::sans(13.0)));
    zoom_label.setAlignment(NSTextAlignment::Center);
    zoom_label.setToolTip(Some(&ns("Zoom")));
    zoom_label.setFrameSize(CGSize { width: ZOOM_W, height: 18.0 });
    let zoom_in = btn(Action::ZoomIn, Kind::Icon(Icon::ZoomIn), "Zoom in (\u{2318}=)");
    let fit_width = btn(Action::FitWidth, Kind::Icon(Icon::FitWidth), "Fit width (\u{2318}9)");
    let fit_page = btn(Action::FitPage, Kind::Icon(Icon::FitPage), "Fit whole page (\u{2318}0)");
    let view_menu = btn(Action::ViewMenu, Kind::Menu("View"), "Page layout and full screen");

    let undo = btn(Action::Undo, Kind::Icon(Icon::Undo), "Undo the last change (\u{2318}Z)");
    let redo = btn(Action::Redo, Kind::Icon(Icon::Redo), "Redo (\u{21e7}\u{2318}Z)");

    let rotate_left = btn(Action::RotateLeft, Kind::Icon(Icon::RotateLeft), "Rotate this page left (\u{2318}L)");
    let rotate_right = btn(Action::RotateRight, Kind::Icon(Icon::RotateRight), "Rotate this page right (\u{2318}R)");
    let pages = btn(Action::Pages, Kind::Icon(Icon::Pages), "Pages: thumbnails, reorder, rotate, delete, add PDFs");
    let outline = btn(Action::Outline, Kind::Icon(Icon::Outline), "Outline: the document's table of contents");

    let sign = btn(Action::Sign, Kind::Icon(Icon::Sign), "Sign: add your signature, or sign with a certificate");
    let comments = btn(Action::Comments, Kind::Icon(Icon::Comments), "Comments: list, add a note");

    let tools_menu = btn(Action::ToolsMenu, Kind::Menu("Tools"), "Tools for the whole document");

    let find = btn(Action::Find, Kind::Icon(Icon::Find), "Find in the document (\u{2318}F)");
    let assistant = btn(Action::Assistant, Kind::Icon(Icon::Assistant), "AI assistant (\u{2325}\u{2318}A)");
    let features = btn(
        Action::Features,
        Kind::Icon(Icon::Features),
        "Feature overview: what Rogeha Reader can do (opens rogehastudio.com)",
    );
    let about = btn(Action::About, Kind::Icon(Icon::About), "About Rogeha Reader");

    let slots = vec![
        Slot::Btn(open.clone()),
        Slot::Btn(recent.clone()),
        Slot::Btn(save.clone()),
        Slot::Btn(save_as.clone()),
        Slot::Btn(print.clone()),
        Slot::Sep,
        Slot::Btn(zoom_out.clone()),
        Slot::Label(zoom_label.clone()),
        Slot::Btn(zoom_in.clone()),
        Slot::Btn(fit_width.clone()),
        Slot::Btn(fit_page.clone()),
        Slot::Btn(view_menu.clone()),
        Slot::Sep,
        Slot::Btn(undo.clone()),
        Slot::Btn(redo.clone()),
        Slot::Sep,
        Slot::Btn(rotate_left.clone()),
        Slot::Btn(rotate_right.clone()),
        Slot::Btn(pages.clone()),
        Slot::Btn(outline.clone()),
        Slot::Sep,
        Slot::Btn(sign.clone()),
        Slot::Btn(comments.clone()),
        Slot::Sep,
        Slot::Btn(tools_menu.clone()),
        Slot::Sep,
        Slot::Btn(find.clone()),
        Slot::Btn(assistant.clone()),
        Slot::Btn(features.clone()),
        Slot::Btn(about.clone()),
    ];

    for slot in &slots {
        match slot {
            Slot::Btn(b) => view.addSubview(b),
            Slot::Label(l) => view.addSubview(l),
            Slot::Sep => {}
        }
    }

    let tb = Toolbar {
        view,
        slots,
        open,
        recent,
        save,
        save_as,
        print,
        zoom_out,
        zoom_label,
        zoom_in,
        fit_width,
        fit_page,
        view_menu,
        undo,
        redo,
        rotate_left,
        rotate_right,
        pages,
        outline,
        sign,
        comments,
        tools_menu,
        find,
        assistant,
        features,
        about,
    };
    layout(&tb, width);
    tb
}

/// Lays out toolbar controls in wrapped rows like `ui.horizontal_wrapped`, returning the total height.
pub(super) fn layout(tb: &Toolbar, width: f64) -> f64 {
    let max_x = (width - PAD_X).max(PAD_X + 64.0);
    let mut x = PAD_X;
    let mut y = PAD_Y;
    let mut seps = Vec::new();
    let mut row_start = true;

    for slot in &tb.slots {
        match slot {
            Slot::Sep => {
                if !row_start && x + SEP_SPACE + 32.0 <= max_x {
                    seps.push(CGRect {
                        origin: CGPoint { x: x + (SEP_SPACE - 1.0) / 2.0 - 2.0, y: y + 3.0 },
                        size: CGSize { width: 1.0, height: ROW_H - 6.0 },
                    });
                    x += SEP_SPACE - ITEM_GAP;
                }
            }
            Slot::Btn(b) => {
                let w = b.frame().size.width;
                if !row_start && x + w > max_x {
                    x = PAD_X;
                    y += ROW_H + ROW_GAP;
                }
                b.setFrameOrigin(CGPoint { x, y });
                x += w + ITEM_GAP;
                row_start = false;
            }
            Slot::Label(l) => {
                let w = ZOOM_W;
                if !row_start && x + w > max_x {
                    x = PAD_X;
                    y += ROW_H + ROW_GAP;
                }
                let h = l.frame().size.height;
                l.setFrameOrigin(CGPoint { x, y: y + (ROW_H - h) / 2.0 });
                x += w + ITEM_GAP;
                row_start = false;
            }
        }
    }

    let total_h = y + ROW_H + PAD_Y + 1.0;
    *tb.view.ivars().seps.borrow_mut() = seps;
    tb.view.setNeedsDisplay(true);
    total_h
}

pub(super) fn sync(d: &Document) {
    let tb = &d.toolbar;
    let has_doc = d.info.is_some();
    let is_pdf = d.info.as_ref().is_some_and(|i| i.is_pdf);
    let dirty = d.info.as_ref().is_some_and(|i| i.dirty);
    let can_undo = d.info.as_ref().is_some_and(|i| i.can_undo);
    let can_redo = d.info.as_ref().is_some_and(|i| i.can_redo);

    let has_recent = places::recent().iter().any(|p| p.path.exists());
    tb.open.set_state(true, false);
    tb.recent.set_state(has_recent, false);
    tb.save.set_state(dirty, false);
    tb.save_as.set_state(is_pdf, false);
    tb.print.set_state(has_doc, false);

    let zoom_pct = (d.layout.zoom * 100.0).round() as usize;
    tb.zoom_label.setStringValue(&ns(&format!("{zoom_pct}%")));
    let t = studio::tokens(Some(&tb.view));
    tb.zoom_label.setTextColor(Some(&studio::color(if has_doc { t.ink } else { t.ink_disabled })));
    tb.zoom_out.set_state(has_doc, false);
    tb.zoom_in.set_state(has_doc, false);
    tb.fit_width.set_state(has_doc, d.is_fit_width());
    tb.fit_page.set_state(has_doc, d.is_fit_page());
    tb.view_menu.set_state(has_doc, false);

    tb.undo.set_state(can_undo, false);
    tb.redo.set_state(can_redo, false);

    tb.rotate_left.set_state(is_pdf, false);
    tb.rotate_right.set_state(is_pdf, false);

    let sidebar_open = !d.sidebar.item.isCollapsed();
    let mode = d.sidebar.mode;
    tb.pages.set_state(has_doc, sidebar_open && mode == super::sidebar::Mode::Thumbnails);
    tb.outline.set_state(has_doc, sidebar_open && mode == super::sidebar::Mode::Contents);

    tb.sign.set_state(is_pdf, super::sign::is_active(d));
    let badge = match d.comments.list.len() {
        0 => String::new(),
        n => n.to_string(),
    };
    tb.comments.set_badge(&badge);
    tb.comments.set_state(has_doc, sidebar_open && mode == super::sidebar::Mode::Comments);

    tb.tools_menu.set_state(true, false);

    let find_open = !d.find.bar.isHidden();
    tb.find.set_state(has_doc, find_open);
    tb.assistant.set_state(has_doc, super::assistant::is_open(d.id));
    tb.features.set_state(true, false);
    tb.about.set_state(true, super::about::is_open());

    let new_h = layout(tb, tb.view.frame().size.width);
    if (new_h - tb.view.frame().size.height).abs() > 0.5 {
        document::relayout_chrome(d.id);
    }
}

// ----- Toolbar action dispatch -----

fn trigger_action(doc_id: usize, action: Action, sender: &ToolbarButton) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    match action {
        Action::Open => super::choose_and_open(),
        Action::RecentMenu => pop_recent_menu(mtm, doc_id, sender),
        Action::Save => {
            super::forms::finish(doc_id, true);
            super::edit::save(doc_id, super::edit::AfterSave::Nothing);
        }
        Action::SaveAs => {
            super::forms::finish(doc_id, true);
            super::edit::save_as(doc_id);
        }
        Action::Print => super::print::show(doc_id),
        Action::ZoomOut => document::step_zoom_doc(doc_id, false),
        Action::ZoomIn => document::step_zoom_doc(doc_id, true),
        Action::FitWidth => document::fit_width_doc(doc_id),
        Action::FitPage => document::fit_page_doc(doc_id),
        Action::ViewMenu => pop_view_menu(mtm, doc_id, sender),
        Action::Undo => super::edit::undo(doc_id, false),
        Action::Redo => super::edit::undo(doc_id, true),
        Action::RotateLeft => super::pages::rotate(doc_id, -90),
        Action::RotateRight => super::pages::rotate(doc_id, 90),
        Action::Pages => super::sidebar::toggle_mode(doc_id, super::sidebar::Mode::Thumbnails),
        Action::Outline => super::sidebar::toggle_mode(doc_id, super::sidebar::Mode::Contents),
        Action::Sign => super::sign::show_sheet(doc_id),
        Action::Comments => super::sidebar::toggle_mode(doc_id, super::sidebar::Mode::Comments),
        Action::ToolsMenu => pop_tools_menu(mtm, doc_id, sender),
        Action::Find => super::find::toggle(doc_id),
        Action::Assistant => {
            super::assistant::toggle(doc_id);
            with(doc_id, |d| sync(d));
        }
        Action::Features => super::about::open_url(crate::app::about::FEATURES_URL),
        Action::About => {
            super::about::show(mtm);
            with(doc_id, |d| sync(d));
        }
    }
}

// ----- Popup menus (Recent, View, Tools) -----

thread_local! {
    static MENU_RECENT: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
    static MENU_DOC: Cell<usize> = const { Cell::new(0) };
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "RogehaToolbarMenuTarget"]
    struct ToolbarMenuTarget;

    unsafe impl NSObjectProtocol for ToolbarMenuTarget {}

    impl ToolbarMenuTarget {
        #[unsafe(method(pickRecent:))]
        fn pick_recent(&self, sender: Option<&AnyObject>) {
            let idx = sender.and_then(|s| s.downcast_ref::<NSMenuItem>()).map(|i| i.tag());
            let path = idx.and_then(|i| MENU_RECENT.with(|r| r.borrow().get(usize::try_from(i).ok()?).cloned()));
            if let Some(path) = path {
                document::open(self.mtm(), path);
            }
        }

        #[unsafe(method(pickView:))]
        fn pick_view(&self, sender: Option<&AnyObject>) {
            let id = MENU_DOC.with(|c| c.get());
            let tag = sender.and_then(|s| s.downcast_ref::<NSMenuItem>()).map(|i| i.tag()).unwrap_or(0);
            match tag {
                1 => document::set_view_mode(id, ViewMode::Single),
                2 => document::set_view_mode(id, ViewMode::Spread),
                3 => document::set_view_mode(id, ViewMode::SpreadCover),
                4 => document::toggle_dark_pages_doc(id),
                5 => document::go_back_doc(id),
                6 => document::go_forward_doc(id),
                7 => {
                    if let Some(w) = with(id, |d| d.window.clone()) {
                        w.toggleFullScreen(None);
                    }
                }
                _ => {}
            }
        }

        #[unsafe(method(pickTools:))]
        fn pick_tools(&self, sender: Option<&AnyObject>) {
            let id = MENU_DOC.with(|c| c.get());
            let tag = sender.and_then(|s| s.downcast_ref::<NSMenuItem>()).map(|i| i.tag()).unwrap_or(0);
            match tag {
                1 => super::tools::show_ocr(id),
                2 => super::tools::show_compress(id),
                3 => super::redact::show(id),
                4 => super::edit::mark(id, rogeha_core::MarkupKind::Highlight),
                5 => super::edit::mark(id, rogeha_core::MarkupKind::Underline),
                6 => super::edit::mark(id, rogeha_core::MarkupKind::StrikeOut),
                7 => super::comments::toggle_note_tool(id),
                8 => super::comments::comment_on_selection(id),
                9 => super::dsign::show_sign_sheet(id),
                10 => super::dsign::show_list(id),
                11 => {
                    let lang = document::translate_language(id);
                    super::assistant::translate_page(id, &lang);
                    with(id, |d| sync(d));
                }
                t if t >= 100 => {
                    if let Some(lang) = crate::app::TRANSLATE_LANGUAGES.get((t - 100) as usize) {
                        document::set_translate_language(id, lang);
                    }
                }
                _ => {}
            }
        }
    }
);

thread_local! {
    static MENU_TARGET: RefCell<Option<Retained<ToolbarMenuTarget>>> = const { RefCell::new(None) };
}

fn menu_target(mtm: MainThreadMarker) -> Retained<ToolbarMenuTarget> {
    MENU_TARGET.with(|cell| {
        if let Some(t) = cell.borrow().as_ref() {
            return t.clone();
        }
        let created: Retained<ToolbarMenuTarget> = unsafe { msg_send![ToolbarMenuTarget::alloc(mtm), init] };
        *cell.borrow_mut() = Some(created.clone());
        created
    })
}

fn add_item(
    mtm: MainThreadMarker,
    menu: &NSMenu,
    title: &str,
    target: &ToolbarMenuTarget,
    action: Sel,
    tag: isize,
    enabled: bool,
    checked: bool,
) {
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &ns(title),
            if enabled { Some(action) } else { None },
            &ns(""),
        )
    };
    let obj: &AnyObject = target;
    unsafe { item.setTarget(Some(obj)) };
    item.setTag(tag);
    item.setEnabled(enabled);
    item.setState(if checked { NSControlStateValueOn } else { NSControlStateValueOff });
    menu.addItem(&item);
}

fn popup(menu: &NSMenu, btn: &ToolbarButton) {
    let pt = CGPoint { x: 0.0, y: btn.bounds().size.height + 2.0 };
    let _ = menu.popUpMenuPositioningItem_atLocation_inView(None, pt, Some(btn));
}

fn pop_recent_menu(mtm: MainThreadMarker, _doc_id: usize, btn: &ToolbarButton) {
    let paths: Vec<PathBuf> = places::recent().into_iter().map(|p| p.path).filter(|p| p.exists()).take(12).collect();
    if paths.is_empty() {
        return;
    }
    let titles = super::recent_titles(&paths);
    MENU_RECENT.with(|r| *r.borrow_mut() = paths);
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    let target = menu_target(mtm);
    for (i, title) in titles.into_iter().enumerate() {
        add_item(mtm, &menu, &title, &target, sel!(pickRecent:), i as isize, true, false);
    }
    popup(&menu, btn);
}

fn pop_view_menu(mtm: MainThreadMarker, doc_id: usize, btn: &ToolbarButton) {
    let Some((mode, dark_pages, can_back, can_fwd, fullscreen)) = with(doc_id, |d| {
        (
            d.view_mode,
            d.dark_pages,
            !d.nav_back.is_empty(),
            !d.nav_forward.is_empty(),
            d.window.styleMask().contains(objc2_app_kit::NSWindowStyleMask::FullScreen),
        )
    }) else {
        return;
    };
    MENU_DOC.with(|c| c.set(doc_id));
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    let target = menu_target(mtm);
    let act = sel!(pickView:);

    add_item(mtm, &menu, "One page", &target, act, 1, true, mode == ViewMode::Single);
    add_item(mtm, &menu, "Two pages (1-2, 3-4, \u{2026})", &target, act, 2, true, mode == ViewMode::Spread);
    add_item(
        mtm,
        &menu,
        "Two pages, cover alone (1, 2-3, 4-5, \u{2026})",
        &target,
        act,
        3,
        true,
        mode == ViewMode::SpreadCover,
    );
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_item(mtm, &menu, "Dark pages\t\u{2325}\u{2318}D", &target, act, 4, true, dark_pages);
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_item(mtm, &menu, "Back\t\u{2318}[", &target, act, 5, can_back, false);
    add_item(mtm, &menu, "Forward\t\u{2318}]", &target, act, 6, can_fwd, false);
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_item(
        mtm,
        &menu,
        if fullscreen { "Leave full screen" } else { "Full screen\t\u{2303}\u{2318}F" },
        &target,
        act,
        7,
        true,
        fullscreen,
    );
    popup(&menu, btn);
}

fn pop_tools_menu(mtm: MainThreadMarker, doc_id: usize, btn: &ToolbarButton) {
    let is_pdf = super::edit::is_pdf(doc_id);
    let has_doc = with(doc_id, |d| d.info.is_some()).unwrap_or(false);
    let can_mark = super::edit::can_mark(doc_id);
    let note_on = super::comments::note_tool_on(doc_id);
    let language = document::translate_language(doc_id);

    MENU_DOC.with(|c| c.set(doc_id));
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    let target = menu_target(mtm);
    let act = sel!(pickTools:);

    add_item(mtm, &menu, "Recognize text (OCR)\u{2026}", &target, act, 1, is_pdf, false);
    add_item(mtm, &menu, "Compress PDF\u{2026}", &target, act, 2, is_pdf, false);
    add_item(mtm, &menu, "Black out (redact)\u{2026}", &target, act, 3, is_pdf, false);
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_item(mtm, &menu, "Highlight Text", &target, act, 4, can_mark, false);
    add_item(mtm, &menu, "Underline Text", &target, act, 5, can_mark, false);
    add_item(mtm, &menu, "Strike Through Text", &target, act, 6, can_mark, false);
    add_item(mtm, &menu, "Add Note", &target, act, 7, is_pdf, note_on);
    add_item(mtm, &menu, "Comment on Selected Text", &target, act, 8, can_mark, false);
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_item(mtm, &menu, "Sign with Certificate\u{2026}", &target, act, 9, is_pdf, false);
    add_item(mtm, &menu, "Signatures\u{2026}", &target, act, 10, is_pdf, false);
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_item(
        mtm,
        &menu,
        &format!("Translate this page into {language}"),
        &target,
        act,
        11,
        has_doc,
        false,
    );
    let sub = NSMenu::initWithTitle(NSMenu::alloc(mtm), &ns("Translate into"));
    sub.setAutoenablesItems(false);
    for (i, name) in crate::app::TRANSLATE_LANGUAGES.iter().enumerate() {
        add_item(mtm, &sub, name, &target, act, 100 + i as isize, true, *name == language);
    }
    let holder = NSMenuItem::new(mtm);
    holder.setTitle(&ns("Translate into"));
    holder.setSubmenu(Some(&sub));
    menu.addItem(&holder);

    popup(&menu, btn);
}
