//! The Print window: the printer and what to print on the left, a preview of each page on its
//! sheet of paper on the right. The printing itself is in `print.rs`; this window only collects
//! the choices and shows what they will do.

use std::sync::mpsc::{self, Receiver};

use egui::{Color32, Rect, RichText, Stroke, StrokeKind, Vec2};
use rogeha_core::{PageImage, Request};

use super::ReaderApp;
use super::print::sys::{self, Abilities, Paper, Settings, Sides};
use super::print::{Fit, Options, document_name, parse_pages, placement, to_gray, with_copies};

/// Which pages to print.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Range {
    All,
    Current,
    List,
}

/// What a preview picture shows: the page, with or without comments, in colour or grey, of
/// which version of the document.
#[derive(Debug, Clone, Copy, PartialEq)]
struct PreviewKey {
    page: usize,
    comments: bool,
    gray: bool,
    generation: u64,
}

pub(super) struct PrintUi {
    pub open: bool,
    printers: Vec<String>,
    printer: String,
    settings: Option<Settings>,
    abilities: Abilities,
    paper: Option<Paper>,
    status: Option<String>,
    range: Range,
    list: String,
    copies: usize,
    collate: bool,
    fit: Fit,
    colour: bool,
    sides: Sides,
    comments: bool,
    /// Which of the chosen pages the preview shows.
    shown: usize,
    preview: Option<(PreviewKey, egui::TextureHandle)>,
    asked: Option<(PreviewKey, Receiver<Option<PageImage>>)>,
}

impl Default for PrintUi {
    fn default() -> Self {
        Self {
            open: false,
            printers: Vec::new(),
            printer: String::new(),
            settings: None,
            abilities: Abilities::default(),
            paper: None,
            status: None,
            range: Range::All,
            list: String::new(),
            copies: 1,
            collate: true,
            fit: Fit::Shrink,
            colour: true,
            sides: Sides::One,
            comments: true,
            shown: 0,
            preview: None,
            asked: None,
        }
    }
}

/// A4 in points, for the preview when the printer does not say its paper size.
const A4: (f32, f32) = (595.0, 842.0);

impl PrintUi {
    /// Read the printers again; keep the one chosen before if it is still there.
    fn refresh(&mut self) {
        let (printers, default) = sys::printers();
        self.printers = printers;
        let keep = self.printers.contains(&self.printer);
        if !keep {
            let pick = default.filter(|d| self.printers.contains(d)).or_else(|| self.printers.first().cloned());
            self.choose(pick.unwrap_or_default());
        } else {
            self.status = sys::status(&self.printer);
        }
    }

    fn choose(&mut self, printer: String) {
        self.printer = printer;
        self.settings = sys::settings(&self.printer);
        self.status = sys::status(&self.printer);
        self.read_printer();
    }

    /// What the printer can do and its paper, for the current settings.
    fn read_printer(&mut self) {
        match &self.settings {
            Some(settings) => {
                self.abilities = sys::abilities(&self.printer, settings);
                self.paper = sys::paper(&self.printer, settings);
            }
            None => {
                self.abilities = Abilities::default();
                self.paper = None;
            }
        }
        if !self.abilities.two_sided {
            self.sides = Sides::One;
        }
    }

    /// The pages chosen, 0-based, or what is wrong with the list.
    fn pages(&self, count: usize, current: usize) -> Result<Vec<usize>, String> {
        match self.range {
            Range::All => Ok((0..count).collect()),
            Range::Current => Ok(vec![current.min(count.saturating_sub(1))]),
            Range::List => parse_pages(&self.list, count),
        }
    }

    fn gray(&self) -> bool {
        !self.colour || !self.abilities.colour
    }
}

impl ReaderApp {
    /// Open the Print window (the toolbar's Print button and Ctrl+P).
    pub(super) fn open_print_window(&mut self) {
        if self.doc.is_none() {
            return;
        }
        if self.print_busy {
            self.info("Still printing the previous job");
            return;
        }
        self.printing.refresh();
        self.printing.shown = 0;
        self.printing.open = true;
    }

    pub(super) fn print_window(&mut self, ctx: &egui::Context) {
        if !self.printing.open {
            return;
        }
        let Some(doc) = &self.doc else {
            self.printing.open = false;
            return;
        };
        let count = doc.page_sizes.len();
        let generation = doc.generation;
        let sizes = doc.page_sizes.clone();
        let name = document_name(doc);
        let chosen = self.printing.pages(count, self.current_page);
        let (mut open, mut print, mut driver) = (true, false, false);
        let mut chosen_printer = None;
        egui::Window::new("Print")
            .id(egui::Id::unique("print-window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos(self.layer.clip.min + Vec2::new(40.0, 30.0))
            .show(ctx, |ui| {
                let p = &mut self.printing;
                ui.horizontal_top(|ui| {
                    // The choices.
                    ui.vertical(|ui| {
                        ui.set_width(330.0);
                        egui::Grid::new("print-choices").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                            ui.label("Printer");
                            ui.vertical(|ui| {
                                egui::ComboBox::from_id_salt("printer")
                                    .width(230.0)
                                    .selected_text(if p.printer.is_empty() { "No printer found" } else { p.printer.as_str() })
                                    .show_ui(ui, |ui| {
                                        for name in &p.printers {
                                            if ui.selectable_label(*name == p.printer, name).clicked() && *name != p.printer {
                                                chosen_printer = Some(name.clone());
                                            }
                                        }
                                    });
                                if let Some(status) = &p.status {
                                    ui.label(RichText::new(status).weak().small());
                                }
                            });
                            ui.end_row();

                            ui.label("Pages");
                            ui.vertical(|ui| {
                                ui.radio_value(&mut p.range, Range::All, format!("All ({count})"));
                                ui.radio_value(&mut p.range, Range::Current, format!("Current page ({})", self.current_page + 1));
                                ui.horizontal(|ui| {
                                    ui.radio_value(&mut p.range, Range::List, "");
                                    let edit = ui.add(egui::TextEdit::singleline(&mut p.list).desired_width(150.0).hint_text("1-3, 7"));
                                    if edit.gained_focus() || edit.changed() {
                                        p.range = Range::List;
                                    }
                                });
                                if let (Range::List, Err(why)) = (p.range, &chosen) {
                                    if !p.list.trim().is_empty() {
                                        ui.colored_label(ui.visuals().error_fg_color, why);
                                    }
                                }
                            });
                            ui.end_row();

                            ui.label("Copies");
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut p.copies).range(1..=999));
                                ui.add_enabled(p.copies > 1, egui::Checkbox::new(&mut p.collate, "Collate"))
                                    .on_hover_text("Each copy complete before the next: 1 2 3, 1 2 3");
                            });
                            ui.end_row();

                            ui.label("Size");
                            egui::ComboBox::from_id_salt("print-fit")
                                .width(230.0)
                                .selected_text(match p.fit {
                                    Fit::Shrink => "Real size, shrink large pages",
                                    Fit::Fill => "Fit to the paper",
                                    Fit::Actual => "Real size",
                                })
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut p.fit, Fit::Shrink, "Real size, shrink large pages");
                                    ui.selectable_value(&mut p.fit, Fit::Fill, "Fit to the paper");
                                    ui.selectable_value(&mut p.fit, Fit::Actual, "Real size");
                                });
                            ui.end_row();

                            ui.label("Colour");
                            if p.abilities.colour {
                                egui::ComboBox::from_id_salt("print-colour")
                                    .width(230.0)
                                    .selected_text(if p.colour { "Colour" } else { "Black and white" })
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(&mut p.colour, true, "Colour");
                                        ui.selectable_value(&mut p.colour, false, "Black and white");
                                    });
                            } else {
                                ui.label(RichText::new("Black and white (this printer has no colour)").weak());
                            }
                            ui.end_row();

                            if p.abilities.two_sided {
                                ui.label("Two-sided");
                                egui::ComboBox::from_id_salt("print-sides")
                                    .width(230.0)
                                    .selected_text(match p.sides {
                                        Sides::One => "Off",
                                        Sides::LongEdge => "Flip on the long edge",
                                        Sides::ShortEdge => "Flip on the short edge",
                                    })
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(&mut p.sides, Sides::One, "Off");
                                        ui.selectable_value(&mut p.sides, Sides::LongEdge, "Flip on the long edge");
                                        ui.selectable_value(&mut p.sides, Sides::ShortEdge, "Flip on the short edge");
                                    });
                                ui.end_row();
                            }

                            ui.label("");
                            ui.checkbox(&mut p.comments, "Print comments and markup")
                                .on_hover_text("Notes, highlights and other markup. Filled-in forms and placed signatures are always printed.");
                            ui.end_row();
                        });
                        ui.add_space(6.0);
                        if ui
                            .add_enabled(p.settings.is_some(), egui::Button::new("Printer settings…"))
                            .on_hover_text("The printer's own settings: paper, tray, quality")
                            .clicked()
                        {
                            driver = true;
                        }
                    });
                    ui.add_space(16.0);
                    // The preview.
                    ui.vertical(|ui| {
                        ui.set_width(300.0);
                        let pages = chosen.as_deref().unwrap_or(&[]);
                        p.shown = p.shown.min(pages.len().saturating_sub(1));
                        let paper = p.paper;
                        let (paper_w, paper_h) = paper.map_or(A4, |pp| (pp.width as f32, pp.height as f32));
                        let box_size = Vec2::new(300.0, 400.0);
                        let k = (box_size.x / paper_w).min(box_size.y / paper_h);
                        let (rect, _) = ui.allocate_exact_size(box_size, egui::Sense::hover());
                        let sheet = Rect::from_center_size(rect.center(), Vec2::new(paper_w * k, paper_h * k));
                        let painter = ui.painter_at(rect);
                        painter.rect_filled(sheet, 0.0, Color32::WHITE);
                        painter.rect_stroke(sheet, 0.0, Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color), StrokeKind::Outside);
                        if let Some(&page) = pages.get(p.shown) {
                            let gray = p.gray();
                            let key = PreviewKey { page, comments: p.comments, gray, generation };
                            // The printable part of the paper, and where the page lands in it.
                            let (ax, ay, aw, ah, dpi) = match paper {
                                Some(pp) => (pp.area.0, pp.area.1, pp.area.2, pp.area.3, pp.dpi as f32),
                                None => (0, 0, A4.0 as i32, A4.1 as i32, 72.0),
                            };
                            let (turn, (x, y, w, h)) = placement(sizes[page], (aw, ah), dpi, p.fit);
                            let at = |dx: i32, dy: i32| sheet.min + Vec2::new((ax + dx) as f32 * k, (ay + dy) as f32 * k);
                            let place = Rect::from_min_max(at(x, y), at(x + w, y + h));
                            match &p.preview {
                                Some((shown, texture)) if *shown == key => {
                                    let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                                    let clip = painter.with_clip_rect(sheet);
                                    if turn {
                                        // A quarter turn clockwise, as the printer gets it: the
                                        // picture's top-left corner lands at the top right.
                                        let mut mesh = egui::Mesh::with_texture(texture.id());
                                        let corners = [
                                            (place.left_top(), egui::pos2(0.0, 1.0)),
                                            (place.right_top(), egui::pos2(0.0, 0.0)),
                                            (place.right_bottom(), egui::pos2(1.0, 0.0)),
                                            (place.left_bottom(), egui::pos2(1.0, 1.0)),
                                        ];
                                        for (pos, uv) in corners {
                                            mesh.vertices.push(egui::epaint::Vertex { pos, uv, color: Color32::WHITE });
                                        }
                                        mesh.indices.extend([0, 1, 2, 0, 2, 3]);
                                        clip.add(mesh);
                                    } else {
                                        clip.image(texture.id(), place, uv, Color32::WHITE);
                                    }
                                }
                                _ => {
                                    painter.text(sheet.center(), egui::Align2::CENTER_CENTER, "…", egui::FontId::proportional(18.0), Color32::GRAY);
                                    if p.asked.as_ref().is_none_or(|(asked, _)| *asked != key) {
                                        let (tx, rx) = mpsc::channel();
                                        let repaint = ctx.clone();
                                        let (pw, ph) = sizes[page];
                                        let scale = 600.0 / pw.max(ph);
                                        let comments = p.comments;
                                        self.worker.send(Request::WithEngine(Box::new(move |engine| {
                                            let _ = tx.send(engine.render_for_print(page, scale, comments).ok());
                                            repaint.request_repaint();
                                            Ok(String::new())
                                        })));
                                        p.asked = Some((key, rx));
                                    }
                                }
                            }
                            if let Some((key, rx)) = &p.asked {
                                if let Ok(image) = rx.try_recv() {
                                    if let Some(mut image) = image {
                                        if key.gray {
                                            to_gray(&mut image);
                                        }
                                        let pixels: Vec<Color32> = image
                                            .pixels
                                            .iter()
                                            .map(|px| Color32::from_rgb((px >> 16) as u8, (px >> 8) as u8, *px as u8))
                                            .collect();
                                        let picture = egui::ColorImage { size: [image.width, image.height], source_size: Vec2::new(image.width as f32, image.height as f32), pixels };
                                        let texture = ctx.load_texture("print-preview", picture, egui::TextureOptions::LINEAR);
                                        p.preview = Some((*key, texture));
                                    }
                                    p.asked = None;
                                }
                            }
                        }
                        ui.horizontal(|ui| {
                            ui.add_space(70.0);
                            if ui.add_enabled(p.shown > 0, egui::Button::new("‹")).clicked() {
                                p.shown -= 1;
                            }
                            match pages.get(p.shown) {
                                Some(page) if pages.len() > 1 => ui.label(format!("Page {} ({} of {})", page + 1, p.shown + 1, pages.len())),
                                Some(page) => ui.label(format!("Page {}", page + 1)),
                                None => ui.label("No pages"),
                            };
                            if ui.add_enabled(p.shown + 1 < pages.len(), egui::Button::new("›")).clicked() {
                                p.shown += 1;
                            }
                        });
                        let sheets_per_copy = if p.sides == Sides::One { pages.len() } else { pages.len().div_ceil(2) };
                        let sheets = sheets_per_copy * p.copies;
                        ui.label(RichText::new(match sheets {
                            1 => "1 sheet of paper".to_owned(),
                            n => format!("{n} sheets of paper"),
                        }).weak().small());
                    });
                });
                ui.separator();
                let row = Vec2::new(ui.available_width(), ui.spacing().interact_size.y + 4.0);
                ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let ready = chosen.is_ok() && !p.printer.is_empty();
                    if ui.add_enabled(ready, egui::Button::new(RichText::new("Print").strong())).clicked() {
                        print = true;
                    }
                    if ui.button("Cancel").clicked() {
                        p.open = false;
                    }
                });
            });
        if let Some(printer) = chosen_printer {
            self.printing.choose(printer);
            self.printing.preview = None;
        }
        if driver {
            if let Some(settings) = &self.printing.settings {
                if let Some(changed) = sys::driver_window(&self.printing.printer, settings) {
                    self.printing.settings = Some(changed);
                    self.printing.read_printer();
                }
            }
        }
        if !open {
            self.printing.open = false;
        }
        if print {
            if let Ok(pages) = chosen {
                self.start_print(pages, &name, None);
            }
        }
    }

    /// Send the job: to the chosen printer, or (scripted checks) into a file through `printer`.
    pub(super) fn start_print(&mut self, pages: Vec<usize>, name: &str, to_file: Option<(&str, std::path::PathBuf)>) {
        let p = &self.printing;
        let printer = to_file.as_ref().map_or(p.printer.clone(), |(printer, _)| (*printer).to_owned());
        let settings = match to_file {
            Some(_) => sys::settings(&printer),
            None => p.settings.clone(),
        };
        let Some(settings) = settings else {
            self.error(format!("The printer \u{201c}{printer}\u{201d} could not be opened"));
            return;
        };
        // Asked of the printer the job goes to, which is not the window's for a scripted check.
        let gray = !p.colour || !sys::abilities(&printer, &settings).colour;
        let Some((hdc, driver_copies)) = sys::open(&printer, &settings, p.copies, p.collate, p.sides, !gray) else {
            self.error(format!("The printer \u{201c}{printer}\u{201d} could not be opened"));
            return;
        };
        let pages = if driver_copies { pages } else { with_copies(&pages, p.copies, p.collate) };
        let options = Options { pages, fit: p.fit, comments: p.comments, gray };
        let name = name.to_owned();
        let output = to_file.map(|(_, path)| path);
        self.print_busy = true;
        self.printing.open = false;
        self.info("Printing…");
        self.worker.send(Request::WithEngine(Box::new(move |engine| sys::run(engine, hdc, &options, &name, output.as_deref()))));
    }

    /// Scripted checks: set a choice in the Print window (`printpages=1-2`, `printfit=fill`,
    /// `printgray`, `printnocomments`).
    pub(super) fn dev_print_choice(&mut self, name: &str, arg: &str) {
        let p = &mut self.printing;
        match name {
            "printpages" => {
                p.range = Range::List;
                p.list = arg.to_owned();
            }
            "printfit" => {
                p.fit = match arg {
                    "fill" => Fit::Fill,
                    "actual" => Fit::Actual,
                    _ => Fit::Shrink,
                }
            }
            "printgray" => p.colour = false,
            "printnocomments" => p.comments = false,
            _ => {}
        }
    }

    /// Scripted check: print with the window's choices to a file through "Microsoft Print to PDF".
    pub(super) fn dev_print(&mut self, output: &str) {
        let Some(doc) = &self.doc else { return };
        let (name, count) = (document_name(doc), doc.page_sizes.len());
        match self.printing.pages(count, self.current_page) {
            Ok(pages) => self.start_print(pages, &name, Some(("Microsoft Print to PDF", std::path::PathBuf::from(output)))),
            Err(e) => self.error(e),
        }
    }

    /// For scripted checks: is a preview still being drawn?
    pub(super) fn print_preview_busy(&self) -> bool {
        self.printing.open && self.printing.asked.is_some()
    }
}
