//! Toolbar icons, drawn as vectors in the style of the Rogeha Studio icon set: single-ink
//! outlines on a 24-unit grid, 1.75-unit strokes, round caps and joins.
//!
//! `Find` and `About` are the design system's own `search` and `info-circle` icons, copied
//! point for point. The system has no icons for the other actions, so those are drawn here
//! to the same rules. Every button carries a tooltip with the action's name, and tells screen
//! readers that name.

use std::f32::consts::PI;

use egui::{Color32, Pos2, Response, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, Role, WidgetInfo};

#[derive(Clone, Copy)]
pub enum Icon {
    Open,
    Save,
    SaveAs,
    Print,
    Undo,
    Redo,
    Outline,
    ZoomOut,
    ZoomIn,
    FitWidth,
    FitPage,
    RotateLeft,
    RotateRight,
    Pages,
    Sign,
    Comments,
    Find,
    Assistant,
    Features,
    About,
}

/// Size of the drawn icon in points (the 24-unit grid scaled to 20).
const ICON: f32 = 20.0;
const BUTTON: Vec2 = Vec2::new(32.0, 26.0);

/// A toolbar button showing an icon. `selected` draws it as the active choice.
/// What a screen reader says for an icon.
fn name(icon: Icon) -> &'static str {
    match icon {
        Icon::Open => "Open",
        Icon::Save => "Save",
        Icon::SaveAs => "Save as",
        Icon::Print => "Print",
        Icon::Undo => "Undo",
        Icon::Redo => "Redo",
        Icon::Outline => "Outline",
        Icon::ZoomOut => "Zoom out",
        Icon::ZoomIn => "Zoom in",
        Icon::FitWidth => "Fit width",
        Icon::FitPage => "Fit page",
        Icon::RotateLeft => "Rotate left",
        Icon::RotateRight => "Rotate right",
        Icon::Pages => "Pages",
        Icon::Sign => "Sign",
        Icon::Comments => "Comments",
        Icon::Find => "Find",
        Icon::Assistant => "Assistant",
        Icon::Features => "Feature overview",
        Icon::About => "About",
    }
}

pub fn icon_button(ui: &mut Ui, icon: Icon, selected: bool, enabled: bool) -> Response {
    icon_button_with_text(ui, icon, "", selected, enabled)
}

/// An icon button with a short text after the icon (for example a count).
pub fn icon_button_with_text(ui: &mut Ui, icon: Icon, text: &str, selected: bool, enabled: bool) -> Response {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let galley = (!text.is_empty()).then(|| ui.painter().layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER));
    let extra = galley.as_ref().map_or(0.0, |g| g.size().x + 6.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(BUTTON + Vec2::new(extra, 0.0), sense);
    if ui.is_rect_visible(rect) {
        let visuals = ui.style().interact_selectable(&response, selected);
        let ink = if !enabled {
            ui.visuals().widgets.noninteractive.fg_stroke.color.gamma_multiply(0.4)
        } else if selected {
            ui.visuals().selection.stroke.color
        } else {
            visuals.fg_stroke.color
        };
        let fill = if selected { ui.visuals().selection.bg_fill } else { visuals.weak_bg_fill };
        ui.painter().rect(rect, visuals.corner_radius, fill, visuals.bg_stroke, StrokeKind::Inside);
        let icon_centre = Pos2::new(rect.left() + BUTTON.x / 2.0, rect.center().y);
        draw(ui, icon, icon_centre, ink);
        if let Some(galley) = galley {
            let pos = Pos2::new(rect.left() + BUTTON.x - 2.0, rect.center().y - galley.size().y / 2.0);
            ui.painter().galley(pos, galley, ink);
        }
    }
    let label = if text.is_empty() { name(icon).to_owned() } else { format!("{} {text}", name(icon)) };
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, selected, &label));
    response
}

/// A button that opens a menu: its label followed by the design system's down chevron,
/// which is what marks a menu. Returns the response to attach the menu to.
pub fn menu_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, Color32::PLACEHOLDER);
    let width = 10.0 + galley.size().x + 4.0 + 14.0 + 6.0;
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, BUTTON.y), sense);
    if ui.is_rect_visible(rect) {
        let visuals = ui.style().interact(&response);
        let ink = if enabled { visuals.fg_stroke.color } else { ui.visuals().widgets.noninteractive.fg_stroke.color.gamma_multiply(0.4) };
        ui.painter().rect(rect, visuals.corner_radius, visuals.weak_bg_fill, visuals.bg_stroke, StrokeKind::Inside);
        ui.painter().galley(Pos2::new(rect.left() + 10.0, rect.center().y - galley.size().y / 2.0), galley, ink);
        // `chevron-down.svg`: M6 9 l6 6 l6 -6, here at 14 of its 24 units.
        let unit = 14.0 / 24.0;
        let centre = Pos2::new(rect.right() - 6.0 - 7.0, rect.center().y);
        let at = |x: f32, y: f32| centre + Vec2::new(x - 12.0, y - 12.0) * unit;
        ui.painter().add(Shape::line(vec![at(6.0, 9.0), at(12.0, 15.0), at(18.0, 9.0)], Stroke::new(1.75 * unit.max(0.8), ink)));
    }
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    response
}

/// Vector drawing sink on the 24-unit icon grid, shared by egui and AppKit so Windows and macOS
/// draw the exact same Rogeha Studio icons.
pub trait IconCanvas {
    fn polyline(&mut self, points: &[(f32, f32)], closed: bool);
    fn circle(&mut self, x: f32, y: f32, r: f32);
    fn dot(&mut self, x: f32, y: f32, r: f32);
}

/// The design system's `chevron-down.svg` on the 24-unit grid.
pub const CHEVRON_DOWN: [(f32, f32); 3] = [(6.0, 9.0), (12.0, 15.0), (18.0, 9.0)];

struct EguiCanvas<'a> {
    painter: &'a egui::Painter,
    centre: Pos2,
    unit: f32,
    stroke: Stroke,
    ink: Color32,
}

impl EguiCanvas<'_> {
    fn at(&self, x: f32, y: f32) -> Pos2 {
        self.centre + Vec2::new(x - 12.0, y - 12.0) * self.unit
    }
}

impl IconCanvas for EguiCanvas<'_> {
    fn polyline(&mut self, points: &[(f32, f32)], closed: bool) {
        let pts: Vec<Pos2> = points.iter().map(|&(x, y)| self.at(x, y)).collect();
        if closed {
            self.painter.add(Shape::closed_line(pts, self.stroke));
        } else {
            self.painter.add(Shape::line(pts, self.stroke));
        }
    }

    fn circle(&mut self, x: f32, y: f32, r: f32) {
        self.painter.circle_stroke(self.at(x, y), r * self.unit, self.stroke);
    }

    fn dot(&mut self, x: f32, y: f32, r: f32) {
        self.painter.circle_filled(self.at(x, y), r * self.unit, self.ink);
    }
}

fn draw(ui: &Ui, icon: Icon, centre: Pos2, ink: Color32) {
    let unit = ICON / 24.0;
    let stroke = Stroke::new(1.75 * unit, ink);
    let mut canvas = EguiCanvas { painter: ui.painter(), centre, unit, stroke, ink };
    stroke_icon(icon, &mut canvas);
}

/// Emits the icon's strokes on the 24-unit grid into `canvas`.
pub fn stroke_icon(icon: Icon, canvas: &mut impl IconCanvas) {
    let magnifier = |canvas: &mut dyn IconCanvas| {
        canvas.circle(10.5, 10.5, 6.5);
        canvas.polyline(&[(15.4, 15.4), (21.0, 21.0)], false);
    };

    match icon {
        Icon::Open => {
            // A folder.
            canvas.polyline(&[(3.0, 6.0), (9.0, 6.0), (11.5, 9.0), (21.0, 9.0), (21.0, 19.0), (3.0, 19.0)], true);
        }
        Icon::Save => {
            // A disk: outline, label slot at the top, shutter at the bottom.
            canvas.polyline(&[(4.0, 4.0), (16.5, 4.0), (20.0, 7.5), (20.0, 20.0), (4.0, 20.0)], true);
            canvas.polyline(&[(8.0, 4.0), (8.0, 9.0), (15.0, 9.0), (15.0, 4.0)], false);
            canvas.polyline(&[(8.0, 20.0), (8.0, 14.0), (16.0, 14.0), (16.0, 20.0)], false);
        }
        Icon::SaveAs => {
            // The disk with its corner opened for a plus: "save another copy".
            canvas.polyline(&[(12.5, 20.0), (4.0, 20.0), (4.0, 4.0), (16.5, 4.0), (20.0, 7.5), (20.0, 12.5)], false);
            canvas.polyline(&[(8.0, 4.0), (8.0, 9.0), (15.0, 9.0), (15.0, 4.0)], false);
            canvas.polyline(&[(18.0, 15.0), (18.0, 21.0)], false);
            canvas.polyline(&[(15.0, 18.0), (21.0, 18.0)], false);
        }
        Icon::Undo | Icon::Redo => {
            // A straight arrow that comes back out of a U-turn: pointing left for undo,
            // right for redo. (The rotate icons are circles; these are deliberately not.)
            let flip = |x: f32| if matches!(icon, Icon::Redo) { 24.0 - x } else { x };
            canvas.polyline(&[(flip(8.5), 4.5), (flip(4.0), 9.0), (flip(8.5), 13.5)], false);
            let mut path = vec![(flip(4.0), 9.0), (flip(14.5), 9.0)];
            // Half a circle of radius 5 around (14.5, 14), from its top round to its bottom.
            path.extend((1..=12).map(|i| {
                let angle = -PI / 2.0 + PI * i as f32 / 12.0;
                (flip(14.5 + 5.0 * angle.cos()), 14.0 + 5.0 * angle.sin())
            }));
            path.push((flip(9.5), 19.0));
            canvas.polyline(&path, false);
        }
        Icon::Print => {
            // A printer: paper going in at the top, the body, the printed sheet coming out.
            canvas.polyline(&[(7.0, 8.0), (7.0, 3.5), (17.0, 3.5), (17.0, 8.0)], false);
            canvas.polyline(&[(7.0, 17.0), (3.5, 17.0), (3.5, 8.0), (20.5, 8.0), (20.5, 17.0), (17.0, 17.0)], false);
            canvas.polyline(&[(7.0, 13.5), (17.0, 13.5), (17.0, 20.5), (7.0, 20.5)], true);
        }
        Icon::Outline => {
            // A table of contents: three entries, the lower two indented.
            canvas.polyline(&[(4.0, 6.0), (20.0, 6.0)], false);
            canvas.polyline(&[(8.0, 12.0), (20.0, 12.0)], false);
            canvas.polyline(&[(8.0, 18.0), (20.0, 18.0)], false);
            canvas.dot(4.3, 12.0, 0.9);
            canvas.dot(4.3, 18.0, 0.9);
        }
        Icon::ZoomOut => {
            magnifier(canvas);
            canvas.polyline(&[(7.5, 10.5), (13.5, 10.5)], false);
        }
        Icon::ZoomIn => {
            magnifier(canvas);
            canvas.polyline(&[(7.5, 10.5), (13.5, 10.5)], false);
            canvas.polyline(&[(10.5, 7.5), (10.5, 13.5)], false);
        }
        Icon::FitWidth => {
            // Two walls with a double-headed arrow between them.
            canvas.polyline(&[(3.0, 5.0), (3.0, 19.0)], false);
            canvas.polyline(&[(21.0, 5.0), (21.0, 19.0)], false);
            canvas.polyline(&[(6.5, 12.0), (17.5, 12.0)], false);
            canvas.polyline(&[(9.5, 9.0), (6.5, 12.0), (9.5, 15.0)], false);
            canvas.polyline(&[(14.5, 9.0), (17.5, 12.0), (14.5, 15.0)], false);
        }
        Icon::FitPage => {
            // A page held by four frame corners.
            canvas.polyline(&[(8.0, 6.5), (16.0, 6.5), (16.0, 17.5), (8.0, 17.5)], true);
            canvas.polyline(&[(3.0, 7.0), (3.0, 3.0), (7.0, 3.0)], false);
            canvas.polyline(&[(17.0, 3.0), (21.0, 3.0), (21.0, 7.0)], false);
            canvas.polyline(&[(21.0, 17.0), (21.0, 21.0), (17.0, 21.0)], false);
            canvas.polyline(&[(7.0, 21.0), (3.0, 21.0), (3.0, 17.0)], false);
        }
        Icon::RotateLeft | Icon::RotateRight => {
            // Three quarters of a circle with an arrow head at the open end.
            let mirror = if matches!(icon, Icon::RotateLeft) { -1.0 } else { 1.0 };
            let radius = 7.0;
            let arc: Vec<(f32, f32)> = (0..=30)
                .map(|i| {
                    // Clockwise for "right" (screen y points down): from the right side round
                    // the bottom and the left up to the top, where the arrow head sits.
                    let angle = (i as f32 / 30.0) * 1.5 * PI;
                    (12.0 + mirror * radius * angle.cos(), 13.0 + radius * angle.sin())
                })
                .collect();
            canvas.polyline(&arc, false);
            // The arc ends at the top; the arrow head there points along the turn.
            let (x, y) = (12.0, 6.0);
            canvas.polyline(&[(x - mirror * 3.5, y - 3.5), (x + mirror * 0.5, y), (x - mirror * 3.5, y + 3.5)], false);
        }
        Icon::Pages => {
            // Two sheets, one behind the other.
            canvas.polyline(&[(4.5, 7.5), (15.5, 7.5), (15.5, 21.0), (4.5, 21.0)], true);
            canvas.polyline(&[(8.5, 7.5), (8.5, 3.0), (19.5, 3.0), (19.5, 16.5), (15.5, 16.5)], false);
        }
        Icon::Sign => {
            // A pen and the line to sign on.
            canvas.polyline(&[(15.0, 3.5), (19.5, 8.0), (9.0, 18.5), (4.0, 19.0), (4.5, 14.0)], true);
            canvas.polyline(&[(12.5, 6.0), (17.0, 10.5)], false);
            canvas.polyline(&[(13.0, 21.0), (21.0, 21.0)], false);
        }
        Icon::Comments => {
            // A speech bubble.
            canvas.polyline(&[(4.0, 4.5), (20.0, 4.5), (20.0, 16.0), (12.0, 16.0), (7.5, 20.5), (7.5, 16.0), (4.0, 16.0)], true);
        }
        Icon::Find => {
            magnifier(canvas);
        }
        Icon::Assistant => {
            // Two four-point stars: the usual mark for an AI assistant.
            canvas.polyline(&[(10.0, 4.0), (12.0, 11.0), (19.0, 13.0), (12.0, 15.0), (10.0, 22.0), (8.0, 15.0), (1.0, 13.0), (8.0, 11.0)], true);
            canvas.polyline(&[(19.0, 2.0), (20.0, 4.5), (22.5, 5.5), (20.0, 6.5), (19.0, 9.0), (18.0, 6.5), (15.5, 5.5), (18.0, 4.5)], true);
        }
        Icon::Features => {
            // Four cards, as on the feature overview page.
            canvas.polyline(&[(3.5, 3.5), (10.5, 3.5), (10.5, 10.5), (3.5, 10.5)], true);
            canvas.polyline(&[(13.5, 3.5), (20.5, 3.5), (20.5, 10.5), (13.5, 10.5)], true);
            canvas.polyline(&[(3.5, 13.5), (10.5, 13.5), (10.5, 20.5), (3.5, 20.5)], true);
            canvas.polyline(&[(13.5, 13.5), (20.5, 13.5), (20.5, 20.5), (13.5, 20.5)], true);
        }
        Icon::About => {
            // The design system's `info-circle.svg`.
            canvas.circle(12.0, 12.0, 9.0);
            canvas.polyline(&[(12.0, 11.2), (12.0, 16.6)], false);
            canvas.dot(12.0, 7.8, 0.9);
        }
    }
}
