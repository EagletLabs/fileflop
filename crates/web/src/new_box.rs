//! "New": what can be made in the folder shown. One table of the kinds of file, drawn as a box of icons in the
//! side list (and under the top bar's "+" while that list is away), and as rows in a folder's menu.

use crate::app::{Action, Dialog, FileflopApp};
use crate::icons::{self, Icon};
use crate::lang::{look, t, tf, tl};
use crate::model::{self, Kind};
use crate::theme::{self, display, font, Pal};
use crate::widgets::*;
use eframe::egui::{self, Align2, Color32, CornerRadius, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui};

/// A kind of file that can be made.
pub struct NewKind {
    /// The word under its icon.
    word: &'static str,
    /// Its line in a menu, which is also its icon's tip.
    row: &'static str,
    pub ending: &'static str,
    /// Changed in one of the editors: offered only where that editor is.
    in_editor: bool,
}

const TEXT: NewKind = NewKind { word: tl("Text"), row: tl("New text file"), ending: ".txt", in_editor: false };
const MARKDOWN: NewKind = NewKind { word: "", row: tl("New Markdown file"), ending: ".md", in_editor: false };
const DOCUMENT: NewKind = NewKind { word: tl("Document"), row: tl("New document"), ending: ".docx", in_editor: true };
const SPREADSHEET: NewKind = NewKind { word: tl("Spreadsheet"), row: tl("New spreadsheet"), ending: ".xlsx", in_editor: true };
const PRESENTATION: NewKind = NewKind { word: tl("Presentation"), row: tl("New presentation"), ending: ".pptx", in_editor: true };
const PDF: NewKind = NewKind { word: "PDF", row: tl("New PDF"), ending: ".pdf", in_editor: true };
const DRAWING: NewKind = NewKind { word: tl("Drawing"), row: tl("New drawing"), ending: ".excalidraw", in_editor: false };

/// The icons of the box, three to a line.
const TILES: [NewKind; 6] = [DOCUMENT, SPREADSHEET, PRESENTATION, PDF, TEXT, DRAWING];
/// The same kinds in a menu, with Markdown beside text.
const ROWS: [NewKind; 7] = [TEXT, MARKDOWN, DOCUMENT, SPREADSHEET, PRESENTATION, PDF, DRAWING];

const TILE_HEIGHT: f32 = 56.0;
const LOW_TILE_HEIGHT: f32 = 34.0;
/// The width of its popups.
const MENU_WIDTH: f32 = 214.0;

impl FileflopApp {
    /// Why nothing of this kind can be made in the folder shown, or None when it can.
    fn new_refused(&self, kind: &NewKind) -> Option<&'static str> {
        if !self.writable() {
            Some(t("You can look, not change"))
        } else if !self.may().upload {
            Some(t("You may not add files"))
        } else if kind.in_editor && !self.editor_there(kind.ending) {
            Some(t("Editing this kind in the browser is off here"))
        } else {
            None
        }
    }

    pub(crate) fn editor_there(&self, ending: &str) -> bool {
        let ext = ending.trim_start_matches('.');
        self.features().editing && self.state.as_ref().is_some_and(|s| s.editors.iter().any(|e| e.found && e.endings.iter().any(|x| x == ext)))
    }

    /// A new file of this kind, open at once (drafts.rs).
    fn begin_new(&mut self, kind: &NewKind) {
        // (Held on, it would open one tab after another, or write lines into the editor that has just opened.)
        crate::pages::spend_enter(&self.ctx);
        key_spent(&self.ctx);
        self.start_new(kind.ending.trim_start_matches('.'), kind.in_editor);
    }

    /// Asks for a new folder's name: every "New folder" of the box, its popup and a folder's menu.
    pub fn ask_new_folder(&mut self) {
        key_spent(&self.ctx);
        self.dialog = Some(Dialog::NewFolder { name: t("New folder").into() });
    }

    /// Opens a box with a name to type, asked for by a button: Enter on the button doesn't answer it too.
    pub fn ask(&mut self, dialog: Dialog) {
        key_spent(&self.ctx);
        self.dialog = Some(dialog);
    }

    /// The box in the side list, and (`in_menu`) under the top bar's "+", where what is under its "⋯" is listed
    /// below the icons instead. `low`: a window of little height, where the icons are in one row, without words.
    pub fn new_box(&mut self, ui: &mut Ui, in_menu: bool, low: bool) {
        let pal = self.pal;
        let (writable, may) = (self.writable(), self.may());
        let add = writable && may.upload;
        // (A popup is as wide as it is told to be: without this its rows stretch it.)
        if in_menu {
            ui.set_width(MENU_WIDTH);
        }
        let width = if in_menu { MENU_WIDTH } else { ui.available_width() };
        let mut focused = false;
        egui::Frame::new()
            .fill(if in_menu { Color32::TRANSPARENT } else { pal.raised })
            .stroke(Stroke::new(1.0, if in_menu { Color32::TRANSPARENT } else { pal.border }))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(egui::Margin::same(6))
            .show(ui, |ui| {
                ui.set_width(width - 14.0);
                ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
                ui.horizontal(|ui| {
                    ui.set_height(28.0);
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(t("New")).font(display(15.5)).color(pal.text));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !writable {
                            let (r, resp) = ui.allocate_exact_size(egui::vec2(28.0, 28.0), Sense::hover());
                            icons::draw(ui.painter(), r.shrink(7.0), Icon::Lock, pal.subtle);
                            resp.on_hover_text(t("You can look, not change"));
                        } else if !in_menu {
                            // Pushed to the right, and made from the left, so Tab goes through them as they are read.
                            let shown = [add, add, may.upload || may.pad].iter().filter(|on| **on).count() as f32;
                            ui.allocate_ui_with_layout(egui::vec2(shown * 30.0 - 2.0, 28.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                if add {
                                    if small_button(ui, Icon::FolderPlus, t("New folder"), &pal, &mut focused).clicked() {
                                        self.ask_new_folder();
                                    }
                                    if small_button(ui, Icon::Upload, t("Add files…"), &pal, &mut focused).clicked() {
                                        self.actions.push(Action::AddFiles);
                                    }
                                }
                                if may.upload || may.pad {
                                    let more = small_button(ui, Icon::More, t("More"), &pal, &mut focused);
                                    egui::Popup::menu(&more).show(|ui| {
                                        ui.set_width(MENU_WIDTH);
                                        self.new_more(ui);
                                    });
                                }
                            });
                        }
                    });
                });
                let across = if low { TILES.len() } else { 3 };
                let each = (ui.available_width() - 2.0 * (across - 1) as f32) / across as f32;
                for line in TILES.chunks(across) {
                    ui.horizontal(|ui| {
                        for kind in line {
                            let refused = self.new_refused(kind);
                            let resp = tile(ui, kind, each, refused, low, &pal);
                            focused |= resp.has_focus();
                            if refused.is_none() && resp.clicked() {
                                self.begin_new(kind);
                                if in_menu {
                                    ui.close();
                                }
                            }
                        }
                    });
                }
                let unsaved = self.drafts.list.len();
                if unsaved > 0 {
                    let words = tf("Unsaved ({count})", &[("count", &unsaved.to_string())]);
                    let r = ui.add_sized([ui.available_width(), 26.0], egui::Button::new(egui::RichText::new(words).font(font(12.5)).color(pal.text)).frame(false));
                    focused |= r.has_focus();
                    if r.has_focus() {
                        ui.painter().rect_stroke(r.rect, CornerRadius::same(8), Stroke::new(1.5, pal.accent), StrokeKind::Inside);
                    }
                    if r.on_hover_text(t("New files you haven't saved yet")).clicked() {
                        self.ask(Dialog::Drafts { sure: None });
                        if in_menu {
                            ui.close();
                        }
                    }
                }
                if !writable && !low {
                    ui.vertical_centered(|ui| ui.label(egui::RichText::new(t("You can look, not change")).font(font(12.0)).color(pal.subtle)));
                }
            });
        // (Enter and Space on a button here are the button's, not the chosen file's: see `keys`.)
        self.new_focused |= focused;
        if in_menu && writable {
            ui.spacing_mut().item_spacing.y = 1.0;
            menu_line(ui, &pal);
            if may.upload {
                if menu_row(ui, Icon::FolderPlus, t("New folder"), &pal, false) {
                    self.ask_new_folder();
                }
                if menu_row(ui, Icon::Upload, t("Add files…"), &pal, false) {
                    self.actions.push(Action::AddFiles);
                }
            }
            self.new_more(ui);
        }
    }

    /// What has no icon of its own: a folder from the computer, a Markdown file, a pad.
    fn new_more(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        let may = self.may();
        ui.spacing_mut().item_spacing.y = 1.0;
        if may.upload {
            if self.features().folder_uploads && menu_row(ui, Icon::Folder, t("Add a folder…"), &pal, false) {
                self.choose_folder_upload();
            }
            if menu_row(ui, Icon::File, t("New Markdown file"), &pal, false) {
                self.begin_new(&MARKDOWN);
            }
        }
        if may.pad && menu_row(ui, Icon::Pencil, t("New pad"), &pal, false) {
            self.pad_new("", "");
        }
    }

    /// The kinds as lines of a folder's menu.
    pub fn new_rows(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        for kind in &ROWS {
            match self.new_refused(kind) {
                None => {
                    if menu_row(ui, Icon::File, look(kind.row), &pal, false) {
                        self.begin_new(kind);
                    }
                }
                Some(why) => menu_row_off(ui, Icon::File, look(kind.row), why, &pal),
            }
        }
    }
}

/// The key that pressed a button is used up by it: Enter would else also answer the box the button opens.
fn key_spent(ctx: &egui::Context) {
    ctx.input_mut(|i| {
        i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
        i.consume_key(egui::Modifiers::NONE, egui::Key::Space);
        i.events.retain(|e| !matches!(e, egui::Event::Text(t) if t == " "));
    });
}

/// A button of the box's title line.
fn small_button(ui: &mut Ui, icon: Icon, tip: &str, pal: &Pal, focused: &mut bool) -> Response {
    let resp = icon_button_sized(ui, icon, tip, pal, false, true, 28.0);
    if resp.has_focus() {
        ui.painter().rect_stroke(resp.rect, CornerRadius::same(8), Stroke::new(1.5, pal.accent), StrokeKind::Inside);
        *focused = true;
    }
    resp
}

/// One icon with its word. `refused`: faint, not to be pressed, and the tip says why.
fn tile(ui: &mut Ui, kind: &NewKind, width: f32, refused: Option<&str>, low: bool, pal: &Pal) -> Response {
    let height = if low { LOW_TILE_HEIGHT } else { TILE_HEIGHT };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, height), if refused.is_none() { Sense::click() } else { Sense::hover() });
    let on = refused.is_none();
    let word = look(kind.word);
    let label = look(kind.row);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, on, label));
    let p = ui.painter();
    if on && (resp.hovered() || resp.has_focus()) {
        p.rect_filled(rect, CornerRadius::same(9), pal.hover);
    }
    if resp.has_focus() {
        p.rect_stroke(rect, CornerRadius::same(9), Stroke::new(1.5, pal.accent), StrokeKind::Inside);
    }
    let color = if on { theme::kind_color(model::kind_of(&format!("a{}", kind.ending), false)) } else { pal.faint.gamma_multiply(0.6) };
    let color = if on && kind.ending == ".excalidraw" { theme::kind_color(Kind::Audio) } else { color };
    let picture = if low { Rect::from_center_size(rect.center(), egui::vec2(24.5, 28.0)) } else { Rect::from_center_size(Pos2::new(rect.center().x, rect.min.y + 21.0), egui::vec2(28.0, 32.0)) };
    glyph(p, picture, kind.ending, color);
    if low {
        return with_tip(resp, refused, label);
    }
    // (A long word is drawn smaller, then cut.)
    let mut size = 11.0;
    while size > 9.5 && text_width(p, word, font(size)) > width - 2.0 {
        size -= 0.5;
    }
    let g = elided(p, word, font(size), if on { pal.text } else { pal.faint }, width - 2.0);
    p.galley(Pos2::new(rect.center().x - g.size().x / 2.0, rect.max.y - 10.0 - g.size().y / 2.0), g, pal.text);
    with_tip(resp, refused, label)
}

/// An icon's tip: what it makes, or why it can't.
fn with_tip(resp: Response, refused: Option<&str>, label: &str) -> Response {
    match refused {
        None => resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(label),
        Some(why) => resp.on_hover_text(why),
    }
}

/// A kind's own picture, drawn on a 28×32 grid: a sheet (a slide, for a presentation) with a sign of what it
/// holds.
fn glyph(p: &egui::Painter, rect: Rect, ending: &str, color: Color32) {
    let s = rect.height() / 32.0;
    let pt = |x: f32, y: f32| Pos2::new(rect.min.x + x * s, rect.min.y + y * s);
    let stroke = Stroke::new(1.6, color);
    let soft = color.gamma_multiply(0.16);
    let line = |a: (f32, f32), b: (f32, f32)| {
        p.line_segment([pt(a.0, a.1), pt(b.0, b.1)], stroke);
    };
    let band = |word: &str| {
        let r = Rect::from_min_max(pt(1.0, 16.0), pt(23.0, 26.0));
        p.rect_filled(r, CornerRadius::same(2), color);
        p.text(r.center(), Align2::CENTER_CENTER, word, font(8.0 * s), Color32::WHITE);
    };
    if ending == ".pptx" {
        // A screen on its stand, with columns.
        p.rect(Rect::from_min_max(pt(1.0, 4.0), pt(27.0, 23.0)), CornerRadius::same(3), soft, stroke, StrokeKind::Middle);
        for (x, top) in [(7.0, 16.0), (14.0, 9.0), (21.0, 13.0)] {
            p.rect_filled(Rect::from_min_max(pt(x - 2.0, top), pt(x + 2.0, 19.0)), CornerRadius::same(1), color);
        }
        line((14.0, 23.0), (14.0, 28.0));
        line((9.0, 29.0), (19.0, 29.0));
        return;
    }
    let sheet = vec![pt(4.0, 2.0), pt(17.0, 2.0), pt(24.0, 9.0), pt(24.0, 30.0), pt(4.0, 30.0)];
    p.add(Shape::convex_polygon(sheet, soft, stroke));
    p.add(Shape::line(vec![pt(17.0, 2.0), pt(17.0, 9.0), pt(24.0, 9.0)], stroke));
    match ending {
        ".docx" => {
            for (y, to) in [(14.0, 20.0), (19.0, 20.0), (24.0, 15.0)] {
                line((8.0, y), (to, y));
            }
        }
        ".xlsx" => {
            p.rect_stroke(Rect::from_min_max(pt(8.0, 13.0), pt(20.0, 25.0)), CornerRadius::ZERO, stroke, StrokeKind::Middle);
            line((8.0, 17.0), (20.0, 17.0));
            line((8.0, 21.0), (20.0, 21.0));
            line((13.0, 13.0), (13.0, 25.0));
        }
        ".pdf" => band("PDF"),
        ".txt" => band("TXT"),
        // A drawing: a square, a circle and a stroke of the hand.
        _ => {
            p.rect_stroke(Rect::from_min_max(pt(8.0, 12.0), pt(15.0, 19.0)), CornerRadius::same(1), stroke, StrokeKind::Middle);
            p.circle_stroke(pt(17.5, 21.5), 3.8 * s, stroke);
            p.add(Shape::line(vec![pt(8.0, 26.0), pt(10.0, 23.5), pt(12.0, 26.0), pt(14.0, 23.5)], stroke));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_that_pressed_a_button_is_gone_for_the_box_it_opens() {
        let ctx = egui::Context::default();
        for key in [egui::Key::Enter, egui::Key::Space] {
            let event = egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
            let input = egui::RawInput { events: vec![event, egui::Event::Text(" ".into())], ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                assert!(ui.input(|i| i.key_pressed(key)));
                key_spent(ui.ctx());
                assert!(!ui.input(|i| i.key_pressed(key) || i.events.iter().any(|e| matches!(e, egui::Event::Text(_)))));
            });
            out.textures_delta.clear();
        }
    }

    #[test]
    fn every_kind_keeps_its_ending() {
        for kind in &ROWS {
            assert!(fileflop_shared::api::DRAFT_ENDINGS.contains(&kind.ending.trim_start_matches('.')), "{}", kind.ending);
            let typed = crate::app::new_file_name("plan", kind.ending);
            assert_eq!(typed, format!("plan{}", kind.ending));
        }
        for tile in &TILES {
            assert!(ROWS.iter().any(|r| r.ending == tile.ending && r.row == tile.row), "{}", tile.ending);
        }
    }
}
