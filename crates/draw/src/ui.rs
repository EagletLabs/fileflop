//! Toolbar, property panel, menus and dialogs.

use crate::side::PANEL;
use crate::app::{App, Dialog, Out, Tool, Toolbar};
use crate::color;
use crate::editor::{Align, ArrowType, Ids, Order, arrow_type, stroke_width};
use crate::fonts;
use crate::icons;
use crate::keys::Action;
use crate::lang::{self, fill_plain, is_rtl, lines, plain, t};
use crate::model::{Element, Kind, Roundness};
use crate::note;
use crate::text;
use egui::{Align2, Color32, Context, CornerRadius, Frame, Margin, Rect, RichText, Sense, Stroke, Ui, Vec2, vec2};
use std::sync::Arc;

thread_local! {
    /// The page's own accent colour, which its themes choose.
    pub static ACCENT: std::cell::Cell<Color32> = const { std::cell::Cell::new(Color32::from_rgb(0x69, 0x65, 0xdb)) };
}

pub fn accent(_dark: bool) -> Color32 {
    ACCENT.get()
}

/// The name a drawing font is registered under.
pub fn font_family(id: i64) -> egui::FontFamily {
    let known = text::FONTS.iter().any(|f| f.0 == id);
    egui::FontFamily::Name(if known { id.to_string() } else { "5".into() }.into())
}

/// What a text in this font is written in. One with a name is handed to egui when it's first needed,
/// and is there from the next frame on.
pub fn text_font(ctx: &Context, id: i64) -> egui::FontFamily {
    let Some((bytes, index)) = fonts::data(id) else { return font_family(id) };
    let name = format!("own {:p} {index}", bytes.as_ptr());
    let family = egui::FontFamily::Name(name.clone().into());
    let mut all = ctx.fonts(|f| f.definitions().clone());
    if all.families.contains_key(&family) {
        return family;
    }
    let mut font = egui::FontData::from_static(bytes);
    font.index = index;
    all.font_data.insert(name.clone(), Arc::new(font));
    let others = all.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default();
    all.families.insert(family, std::iter::once(name).chain(others).collect());
    ctx.set_fonts(all);
    ctx.request_repaint();
    font_family(id)
}

pub fn island(ui: &Ui) -> Frame {
    let shadow = egui::Shadow { offset: [0, 2], blur: 10, spread: 0, color: Color32::from_black_alpha(28) };
    Frame::new()
        .fill(ui.visuals().panel_fill)
        .stroke(ui.visuals().window_stroke)
        .corner_radius(8)
        .inner_margin(Margin::same(4))
        .shadow(shadow)
}

/// A square button with an icon. `hint` is the little number in its corner.
pub fn icon_button(ui: &mut Ui, icon: &str, label: &str, on: bool, enabled: bool, size: f32, hint: &str) -> egui::Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (r, resp) = ui.allocate_exact_size(vec2(size, size), sense);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, enabled, on, label));
    let v = ui.visuals();
    if on {
        ui.painter().rect_filled(r, 6.0, v.widgets.active.bg_fill);
    } else if resp.hovered() && enabled {
        ui.painter().rect_filled(r, 6.0, v.widgets.inactive.bg_fill);
    }
    if resp.has_focus() {
        ui.painter().rect_stroke(r, 6.0, v.selection.stroke, egui::StrokeKind::Inside);
    }
    let mut color = v.text_color();
    if on {
        color = accent(v.dark_mode);
    }
    if !enabled {
        color = color.gamma_multiply(0.3);
    }
    let inner = Rect::from_center_size(r.center(), vec2(size, size) * 0.55);
    icons::paint(ui.painter(), inner, icon, color, 1.3);
    if !hint.is_empty() {
        let at = r.right_bottom() - vec2(3.0, 1.0);
        ui.painter().text(at, Align2::RIGHT_BOTTOM, hint, egui::FontId::proportional(9.0), color.gamma_multiply(0.55));
    }
    resp.on_hover_text(label)
}

pub struct ToolInfo {
    pub tool: Tool,
    icon: &'static str,
    /// The original's text, and ours in English.
    pub name: (&'static str, &'static str),
}

impl ToolInfo {
    pub fn name(&self) -> &'static str {
        t(self.name.0, self.name.1)
    }
}

/// Every tool, in the order of the toolbar.
pub const TOOLS: [ToolInfo; 17] = {
    const fn tool(tool: Tool, icon: &'static str, key: &'static str, name: &'static str) -> ToolInfo {
        ToolInfo { tool, icon, name: (key, name) }
    }
    [
        tool(Tool::Hand, icons::HAND, "toolBar.hand", "Hand (panning tool)"),
        tool(Tool::Select, icons::SELECT, "toolBar.selection", "Selection"),
        tool(Tool::Lasso, icons::LASSO, "toolBar.lasso", "Lasso selection"),
        tool(Tool::Rectangle, icons::RECTANGLE, "toolBar.rectangle", "Rectangle"),
        tool(Tool::Diamond, icons::DIAMOND, "toolBar.diamond", "Diamond"),
        tool(Tool::Ellipse, icons::ELLIPSE, "toolBar.ellipse", "Ellipse"),
        tool(Tool::Arrow, icons::ARROW, "toolBar.arrow", "Arrow"),
        tool(Tool::Line, icons::LINE, "toolBar.line", "Line"),
        tool(Tool::Draw, icons::PENCIL, "toolBar.freedraw", "Draw"),
        tool(Tool::Sketch, icons::SKETCH, "toolBar.autoshape", "Draw to shape"),
        tool(Tool::Text, icons::TEXT, "toolBar.text", "Text"),
        tool(Tool::Note, icons::NOTE, "toolBar.stickynote", "Sticky note"),
        tool(Tool::Image, icons::IMAGE, "toolBar.image", "Insert image"),
        tool(Tool::Frame, icons::FRAME, "toolBar.frame", "Frame tool"),
        tool(Tool::Fill, icons::BUCKET, "toolBar.bucketfill", "Bucket fill"),
        tool(Tool::Eraser, icons::ERASER, "toolBar.eraser", "Eraser"),
        tool(Tool::Laser, icons::LASER, "toolBar.laser", "Laser pointer"),
    ]
};

/// How high the menu bar is.
pub const BAR: f32 = 44.0;
/// Where the canvas starts to be free.
pub const TOP: f32 = BAR;
/// How large the pictures of choices are.
pub const CARD: Vec2 = vec2(150.0, 84.0);
/// The colour of what went wrong.
pub const BAD: Color32 = Color32::from_rgb(0xe0, 0x31, 0x31);
/// The same on something dark.
pub const BAD_IN_DARK: Color32 = Color32::from_rgb(0xff, 0xa8, 0xa5);

/// A name with its shortcut behind it.
pub fn with_keys(name: &str, keys: &str) -> String {
    if keys.is_empty() { name.into() } else { format!("{name} ({keys})") }
}

/// The bucket always has a colour.
const PAINT_PICKS: [&str; 5] = ["#ffffff", "#ffc9c9", "#b2f2bb", "#a5d8ff", "#ffec99"];

const HEADS: [(&str, &str, &str); 15] = [
    ("", "labels.arrowhead_none", "None"),
    ("arrow", "labels.arrowhead_arrow", "Arrow"),
    ("triangle", "labels.arrowhead_triangle", "Triangle"),
    ("triangle_outline", "labels.arrowhead_triangle_outline", "Triangle (outline)"),
    ("circle", "labels.arrowhead_circle", "Circle"),
    ("circle_outline", "labels.arrowhead_circle_outline", "Circle (outline)"),
    ("diamond", "labels.arrowhead_diamond", "Diamond"),
    ("diamond_outline", "labels.arrowhead_diamond_outline", "Diamond (outline)"),
    ("bar", "labels.arrowhead_bar", "Bar"),
    ("cardinality_one", "labels.arrowhead_cardinality_one", "One"),
    ("cardinality_many", "labels.arrowhead_cardinality_many", "Many"),
    ("cardinality_one_or_many", "labels.arrowhead_cardinality_one_or_many", "One or many"),
    ("cardinality_exactly_one", "labels.arrowhead_cardinality_exactly_one", "Exactly one"),
    ("cardinality_zero_or_one", "labels.arrowhead_cardinality_zero_or_one", "Zero or one"),
    ("cardinality_zero_or_many", "labels.arrowhead_cardinality_zero_or_many", "Zero or many"),
];

/// What can be done right now, with keys that are shown in boxes.
struct Hint {
    /// Has a character from a private range, starting at [`KEY`], where each key goes.
    text: String,
    keys: Vec<String>,
}

const KEY: u32 = 0xe000;

impl Hint {
    fn new(text: &str, keys: &[(&str, &str)]) -> Self {
        // as on a web page, a line only ends where there's no room
        let mut text = text.replace('\n', " ");
        for (i, (name, _)) in keys.iter().enumerate() {
            let c = char::from_u32(KEY + i as u32).expect("a private character").to_string();
            text = text.replace(&format!("{{{{{name}}}}}"), &c).replace(&format!("{{{name}}}"), &c);
        }
        // as they're called on the user's keyboard
        let named = |k: &str| match k {
            "Ctrl" if cfg!(target_os = "macos") => plain("keys.cmd", "Cmd").to_string(),
            "Alt" if cfg!(target_os = "macos") => plain("keys.option", "Option").into(),
            "Ctrl" => plain("keys.ctrl", "Ctrl").into(),
            "Shift" => plain("keys.shift", "Shift").into(),
            "Alt" => plain("keys.alt", "Alt").into(),
            "Enter" => plain("keys.enter", "Enter").into(),
            "Escape" => plain("keys.escape", "Esc").into(),
            k => k.into(),
        };
        let keys = keys.iter().map(|(_, k)| k.split(" + ").map(named).collect::<Vec<_>>().join(" + ")).collect();
        Hint { text, keys }
    }

    /// Both, one after the other.
    fn and(mut self, other: Option<Hint>) -> Self {
        let Some(other) = other else { return self };
        let (first, n) = (self.text.trim_end().trim_end_matches('.').to_string(), self.keys.len() as u32);
        let moved = |c: char| if other.key(c).is_some() { char::from_u32(c as u32 + n).unwrap_or(c) } else { c };
        self.text = format!("{first}, {}", other.text.chars().map(moved).collect::<String>());
        self.keys.extend(other.keys);
        self
    }

    fn key(&self, c: char) -> Option<&String> {
        self.keys.get((c as u32).checked_sub(KEY)? as usize)
    }

    /// The hint in one piece, to be read aloud.
    fn spoken(&self) -> String {
        self.text.chars().map(|c| self.key(c).cloned().unwrap_or(c.into())).collect()
    }

    /// The pieces of a line, and whether they are keys.
    fn pieces(&self, ui: &Ui, line: &str, color: Color32) -> Vec<(Arc<egui::Galley>, bool)> {
        let lay = |s: String, font| ui.painter().layout_no_wrap(s, font, color);
        let mut out = vec![];
        let mut words = String::new();
        for c in line.chars() {
            if let Some(k) = self.key(c) {
                out.push((lay(std::mem::take(&mut words), egui::FontId::proportional(12.0)), false));
                out.push((lay(crate::lang::visual(k), egui::FontId::monospace(10.0)), true));
            } else {
                words.push(c);
            }
        }
        out.push((lay(words, egui::FontId::proportional(12.0)), false));
        out
    }

    /// Centred, in as many lines as it takes.
    fn show(&self, ui: &mut Ui, width: f32) {
        // the space in a key's box, and beside it
        const PAD: f32 = 4.0;
        const GAP: f32 = 1.0;
        const LINE: f32 = 20.0;
        let color = Color32::from_gray(if ui.visuals().dark_mode { 0x7a } else { 0xb8 });
        let wide = |pieces: &[(Arc<egui::Galley>, bool)]| -> f32 {
            pieces.iter().map(|(g, key)| g.size().x + if *key { 2.0 * (PAD + GAP) } else { 0.0 }).sum()
        };
        let lines = crate::lang::lines(&self.text, |s| wide(&self.pieces(ui, s, color)) <= width);
        let lines: Vec<_> = lines.lines().map(|l| self.pieces(ui, l, color)).collect();
        let size = vec2(lines.iter().map(|l| wide(l)).fold(0.0, f32::max), LINE * lines.len() as f32);
        let (r, resp) = ui.allocate_exact_size(size, Sense::hover());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, self.spoken()));
        for (i, line) in lines.into_iter().enumerate() {
            let mut x = r.center().x - wide(&line) / 2.0;
            let y = r.top() + (i as f32 + 0.5) * LINE;
            for (g, key) in line {
                let size = g.size();
                let mut at = egui::pos2(x, y - size.y / 2.0);
                x += size.x;
                if key {
                    at.x += PAD + GAP;
                    x += 2.0 * (PAD + GAP);
                    let frame = Rect::from_min_size(at, size).expand2(vec2(PAD, 2.0));
                    ui.painter().rect_stroke(frame, 4.0, Stroke::new(1.0, color), egui::StrokeKind::Inside);
                }
                ui.painter().galley(at, g, color);
            }
        }
    }
}

impl App {
    pub fn show_panels(&mut self, ctx: &Context) {
        let area = |id: &str, align: Align2, x: f32, y: f32| {
            egui::Area::new(egui::Id::unique(id)).anchor(align, vec2(x, y)).constrain(true)
        };
        let screen = ctx.content_rect();
        area("menu", Align2::LEFT_TOP, 0.0, 0.0).show(ctx, |ui| {
            Frame::new().fill(ui.visuals().panel_fill).inner_margin(Margin::symmetric(6, 3)).show(ui, |ui| {
                ui.set_width(screen.width() - 12.0);
                ui.spacing_mut().interact_size.y = BAR - 6.0;
                self.menu_bar(ui);
            });
            let line = ui.visuals().window_stroke;
            ui.painter().hline(screen.x_range(), BAR, line);
        });
        let height = screen.height() - BAR;
        let (rows, columns) = self.toolbar_size(height);
        let zen = self.prefs.zen;
        let place = self.prefs.toolbar;
        // how much of each side the toolbar takes, unless there's nothing that's for changing the drawing
        let wide = |side: Toolbar| if self.view || place != side { 0.0 } else { columns as f32 * 34.0 + 6.0 };
        let (left, tools_right) = (wide(Toolbar::Left), wide(Toolbar::Right));
        // between the toolbar and the other side of the window
        let free = Rect::from_x_y_ranges(left..=screen.right() - tools_right, BAR..=screen.bottom());
        let at_left = self.side_at_left();
        let start = if at_left { free.left() } else { free.right() - PANEL };
        self.side_rect = Rect::from_x_y_ranges(start..=start + PANEL, TOP..=screen.bottom());
        self.close_loose_side(ctx);
        let side = self.shown_side();
        let taken = if side.is_some() { PANEL } else { 0.0 };
        self.canvas.left = left + if at_left { taken } else { 0.0 };
        self.canvas.top = if zen { BAR } else { TOP };
        self.canvas.right = tools_right + if at_left { 0.0 } else { taken };
        if self.view || place != Toolbar::Top {
            self.canvas.bar = 0.0;
        }
        if !self.view && place != Toolbar::Top {
            let align = if place == Toolbar::Left { Align2::LEFT_TOP } else { Align2::RIGHT_TOP };
            area("tools", align, 0.0, BAR).show(ctx, |ui| {
                let fill = if zen { Color32::TRANSPARENT } else { ui.visuals().panel_fill };
                Frame::new().fill(fill).inner_margin(Margin::same(4)).show(ui, |ui| {
                    ui.set_min_size(vec2(left.max(tools_right) - 8.0, height - 8.0));
                    self.toolbar(ui, rows, columns);
                });
                if !zen {
                    let line = ui.visuals().window_stroke;
                    ui.painter().vline(if place == Toolbar::Left { free.left() } else { free.right() }, BAR..=screen.bottom(), line);
                }
            });
        }
        // not pinned, it lies over the rest, and nothing moves for it
        let loose = self.side_is_loose();
        let (left, right) = if loose { (left, tools_right) } else { (self.canvas.left, self.canvas.right) };
        if let Some(side) = side {
            let shown = area("side", Align2::LEFT_TOP, start, TOP).show(ctx, |ui| self.side_panel(ui, side));
            if loose {
                ctx.move_to_top(shown.response.layer_id);
            }
        }
        let mut bar = Rect::NOTHING;
        if !self.view && place == Toolbar::Top {
            let top = self.canvas.top + 12.0;
            bar = area("tools over", Align2::CENTER_TOP, -right / 2.0, top).show(ctx, |ui| {
                let frame = if zen { Frame::new().inner_margin(Margin::same(4)) } else { island(ui) };
                frame.show(ui, |ui| self.tool_rows(ui, screen.width() - right - 24.0));
            }).response.rect;
            self.canvas.bar = bar.height() + 12.0;
        }
        let drawing = (self.tool.kind().is_some() && self.tool != Tool::Frame) || matches!(self.tool, Tool::Sketch | Tool::Fill);
        let wanted = drawing || !self.ed.selected.is_empty() || self.canvas.editing.is_some();
        let properties = wanted && self.dialog.is_none() && !zen && !self.view && !loose;
        self.properties_shown = properties;
        self.show_numbers(ctx);
        if let Some(hint) = self.hint().filter(|_| self.dialog.is_none() && !self.prefs.hide_hints && !self.view) {
            // between the toolbar and the properties, in the middle of what a panel leaves
            let panel = if at_left { left } else { 0.0 };
            let width = screen.width() - right - panel - 2.0 * (left - panel + 8.0).max(if properties || self.numbers.open { 232.0 } else { 8.0 });
            if width > 150.0 {
                area("hint", Align2::CENTER_TOP, (panel - right) / 2.0, TOP + self.canvas.bar + 12.0).interactable(false).show(ctx, |ui| hint.show(ui, width));
            }
        }
        // these are at the toolbar's side
        let (corner, x) = if at_left { (Align2::RIGHT_BOTTOM, -12.0 - right) } else { (Align2::LEFT_BOTTOM, left + 12.0) };
        let mut below = area("view", corner, x, -12.0).show(ctx, |ui| self.view_bar(ui)).response.rect;
        if self.shows_minimap() {
            let up = below.height() + 24.0;
            below = area("minimap", corner, x, -up).show(ctx, |ui| self.show_minimap(ui)).response.rect;
        }
        if zen {
            let (corner, x) = if at_left { (Align2::LEFT_BOTTOM, 12.0) } else { (Align2::RIGHT_BOTTOM, -12.0) };
            area("exit zen", corner, x, -12.0).show(ctx, |ui| {
                let b = egui::Button::new(RichText::new(t("buttons.exitZenMode", "Exit zen mode")).size(12.0));
                if ui.add(b.min_size(vec2(0.0, 30.0))).clicked() {
                    self.act(ctx, Action::Zen);
                }
            });
        }

        if properties {
            let (mut align, mut x, mut y) = (Align2::RIGHT_TOP, -12.0 - right, TOP + 12.0);
            let mut height = screen.height() - TOP - 52.0;
            if place != Toolbar::Left {
                (align, x) = (Align2::LEFT_TOP, 12.0 + left);
            }
            if place == Toolbar::Top {
                // above what's at the bottom there
                if bar.left() < 236.0 {
                    y = bar.bottom() + 12.0;
                }
                height = below.top() - 12.0 - y - 26.0;
            }
            let height = height.max(120.0);
            area("properties", align, x, y).show(ctx, |ui| {
                island(ui).inner_margin(12).show(ui, |ui| {
                    ui.set_width(188.0);
                    egui::ScrollArea::vertical().max_height(height).min_scrolled_height(height).show(ui, |ui| {
                        ui.set_width(180.0);
                        self.properties(ui);
                    });
                });
            });
        }
        self.show_link_box(ctx);
        self.show_switcher(ctx);
        self.show_toast(ctx);
        self.show_dialog(ctx);
    }

    fn shown_tools(&self) -> Vec<&'static ToolInfo> {
        static ALL: [ToolInfo; TOOLS.len()] = TOOLS;
        ALL.iter().filter(|t| !self.prefs.hidden_tools.contains(&t.tool)).collect()
    }

    /// The rows and columns the ticked tools and the lock take.
    fn toolbar_size(&self, height: f32) -> (usize, usize) {
        let n = self.shown_tools().len() + 1;
        let rows = (((height - 6.0) / 34.0) as usize).clamp(1, n);
        (rows, n.div_ceil(rows))
    }

    /// The ticked tools, in as many columns as the height asks for.
    fn toolbar(&mut self, ui: &mut Ui, rows: usize, columns: usize) {
        let tools = self.shown_tools();
        ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
        ui.horizontal_top(|ui| {
            for column in 0..columns {
                ui.vertical(|ui| {
                    for i in (column * rows..(column + 1) * rows).take_while(|i| *i <= tools.len()) {
                        self.toolbar_button(ui, &tools, i);
                    }
                });
            }
        });
    }

    /// The same next to each other, in as many rows as the width asks for.
    fn tool_rows(&mut self, ui: &mut Ui, width: f32) {
        let tools = self.shown_tools();
        let n = tools.len() + 1;
        let most = (((width - 8.0) / 34.0) as usize).clamp(1, n);
        let columns = n.div_ceil(n.div_ceil(most));
        ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
        ui.vertical(|ui| {
            for row in (0..n).step_by(columns) {
                ui.horizontal(|ui| {
                    for i in row..(row + columns).min(n) {
                        self.toolbar_button(ui, &tools, i);
                    }
                });
            }
        });
    }

    /// The first one is the lock.
    fn toolbar_button(&mut self, ui: &mut Ui, tools: &[&'static ToolInfo], i: usize) {
        if i == 0 {
            let lock = if self.keep_tool { icons::LOCK } else { icons::UNLOCK };
            let label = with_keys(t("toolBar.lock", "Keep selected tool active after drawing"), &self.keys(Action::KeepTool));
            if icon_button(ui, lock, &label, self.keep_tool, true, 32.0, "").clicked() {
                self.keep_tool = !self.keep_tool;
            }
            return;
        }
        let info = tools[i - 1];
        let keys = self.keys(Action::Tool(info.tool));
        let corner = if keys.chars().count() == 1 { &keys } else { "" };
        let second = self.prefs.keys.second(Action::Tool(info.tool)).filter(|_| !keys.is_empty());
        let both = second.map(|s| format!("{keys} {} {}", plain("helpDialog.or", "or"), s.label()));
        let label = with_keys(info.name(), both.as_ref().unwrap_or(&keys));
        let on = self.tool == info.tool;
        if icon_button(ui, info.icon, &label, on, true, 32.0, corner).clicked() {
            // the selection tool again is the lasso
            let lasso = info.tool == Tool::Select && self.tool == Tool::Select;
            self.set_tool(if lasso { Tool::Lasso } else { info.tool });
        }
    }

    /// The shortcut the user has for something. Empty if there's none.
    pub fn keys(&self, action: Action) -> String {
        self.prefs.keys.label(action)
    }

    /// What can be done with the tool or the selection at hand.
    fn hint(&self) -> Option<Hint> {
        use crate::canvas::Gesture;
        let one = |key: &str, en: &'static str, k: &str| Some(Hint::new(plain(key, en), &[("shortcut", k)]));
        let none = |key: &str, en: &'static str| Some(Hint::new(plain(key, en), &[]));
        let two = |key: &str, en: &'static str, a: &str, b: &str| Some(Hint::new(plain(key, en), &[("shortcut_1", a), ("shortcut_2", b)]));
        if self.canvas.editing.is_some() {
            return two("hints.text_editing", "Press {{shortcut_1}} or {{shortcut_2}} to finish editing", "Escape", "Ctrl + Enter");
        }
        if self.cropping().is_some() {
            let en = "Click outside the image or press {{shortcut_1}} or {{shortcut_2}} to finish cropping";
            return two("hints.leaveCropEditor", en, "Enter", "Escape");
        }
        if self.shown_side() == Some(crate::side::Side::Find) {
            return one("hints.dismissSearch", "{{shortcut}} to dismiss search", "Escape");
        }
        if self.line_editing().is_some() && !self.canvas.busy() {
            return two(
                "hints.lineEditor_nothingSelected",
                "Select a point to edit (hold {{shortcut_1}} to select multiple),\nor hold {{shortcut_2}} and click to add new points",
                "Shift",
                "Alt",
            );
        }
        let drawing = match &self.canvas.gesture {
            Gesture::Points { .. } => {
                let en = "Click on last point or press {{shortcut_1}} or {{shortcut_2}} to finish";
                return two("hints.linearElementMulti", en, "Escape", "Enter");
            }
            Gesture::Create { id, .. } | Gesture::Point { id, .. } => self.ed.get(id),
            Gesture::Resize { .. } => {
                let en = "You can constrain proportions by holding {{shortcut_1}} while resizing,\nhold {{shortcut_2}} to resize from the center";
                return two("hints.resize", en, "Shift", "Alt");
            }
            Gesture::Rotate { .. } => {
                return one("hints.rotate", "You can constrain angles by holding {{shortcut}} while rotating", "Shift");
            }
            Gesture::Marquee { start, end, .. } if start != end && self.ed.selected.is_empty() => {
                return one("hints.deepBoxSelect", "Hold {{shortcut}} to deep select, and to prevent dragging", "Ctrl");
            }
            Gesture::Move { moved: true, .. } if self.prefs.grid => {
                return one("hints.disableSnapping", "Hold {{shortcut}} to disable snapping", "Ctrl");
            }
            _ => None,
        };
        if drawing.is_some_and(|e| e.kind == Kind::Arrow) {
            let en = "Hold {{shortcut_1}} to disable binding, or {{shortcut_2}} to bind at a fixed point";
            return two("hints.arrowBindModifiers", en, "Ctrl", "Alt");
        }
        let flowchart = |e: &Element| {
            let hint = || one("hints.createFlowchart", "{{shortcut}} to create a flowchart", "Ctrl + ↑↓");
            crate::flowchart::is_node(e).then(hint).flatten()
        };
        if self.tool == Tool::Select && self.on_arrow_end() {
            return none("hints.toggleArrowhead", "Double-click to toggle the arrowhead");
        }
        let edit_text = || one("hints.text_selected", "Double-click or press {{shortcut}} to edit text", "Enter");
        let edit_points = || one("hints.lineEditor_line_info", "Double-click or press {{shortcut}} to edit points", "Enter");
        match self.tool {
            Tool::Arrow if self.keys(Action::Tool(Tool::Arrow)).is_empty() => {
                none("hints.linearElement", "Click to start multiple points, drag for single line")
            }
            Tool::Arrow => {
                let en = "Click to start multiple points, drag for single line. Press {{shortcut}} again to change arrow type.";
                one("hints.arrowTool", en, &self.keys(Action::Tool(Tool::Arrow)))
            }
            Tool::Line => none("hints.linearElement", "Click to start multiple points, drag for single line"),
            Tool::Draw => none("hints.freeDraw", "Click and drag, release when you're finished"),
            Tool::Text => none("hints.text", "Tip: you can also add text by double-clicking anywhere with the selection tool"),
            Tool::Note => none("hints.stickynote", "Click to place a note, or drag to size it"),
            Tool::Embed => none("hints.embeddable", "Click-drag to create a website embed"),
            Tool::Sketch => none("hints.autoshape", "Draw rectangles, circles, diamonds, lines and arrows"),
            Tool::Fill if self.keys(Action::Tool(Tool::Fill)).is_empty() => None,
            Tool::Fill => one("app.fill_hint", "Click in an enclosed area to fill it. Press {shortcut} again to change the colour.", &self.keys(Action::Tool(Tool::Fill))),
            Tool::Eraser => one("hints.eraserRevert", "Hold {{shortcut}} to revert the elements marked for deletion", "Alt"),
            Tool::Lasso => none("app.lasso_hint", "Draw around the elements to select"),
            Tool::Select if self.ed.elements().is_empty() => None,
            Tool::Select => match &self.ed.selection()[..] {
                [] => {
                    let en = "To move canvas, hold {{shortcut_1}} or {{shortcut_2}} while dragging, or use the hand tool";
                    two("hints.canvasPanning", en, plain("keys.mmb", "Scroll wheel"), plain("keys.spacebar", "Space"))
                }
                [e] if e.is_text() => edit_text(),
                [e] if e.is_embed() => {
                    one("app.embed_hint", "Double-click to open the web page, press {shortcut} to change its address", "Enter")
                },
                [e] if e.kind == Kind::Line => edit_points(),
                [e] if e.kind == Kind::Image => {
                    one("hints.enterCropEditor", "Double click the image or press {{shortcut}} to crop the image", "Enter")
                }
                [e] if e.is_elbow() => None,
                [e] if e.kind == Kind::Arrow => {
                    let en = "Hold {{shortcut_1}} and Double-click or press {{shortcut_2}} to edit points";
                    two("hints.lineEditor_info", en, "Ctrl", "Ctrl + Enter")
                }
                [e] if e.bound_text_id().is_some() => edit_text().map(|h| h.and(flowchart(e))),
                [e] if e.can_hold_text() => {
                    one("hints.bindTextToElement", "{{shortcut}} to add text", "Enter").map(|h| h.and(flowchart(e)))
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// Fileflop's way back and the file's name, the menus, and at the right Save.
    fn menu_bar(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let bar = self.bar.clone();
        let tight = ctx.content_rect().width() < 640.0;
        // ticking tools leaves the menu open
        let open = egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        egui::MenuBar::new().ui(ui, |ui| {
            if let Some((logo, name, back)) = &bar.home {
                let image = egui::Image::new((*logo, vec2(22.0, 22.0)));
                let mark = if tight { egui::Button::image(image) } else { egui::Button::image_and_text(image, crate::lang::visual(name).to_string()) };
                let mark = ui.add(mark.frame(false).min_size(vec2(30.0, 30.0)));
                mark.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, back));
                if mark.on_hover_text(back).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    self.out.push(Out::Home);
                }
                ui.add_space(4.0);
            }
            if icon_button(ui, icons::ARROW_BACK, &bar.close, false, true, 30.0, "").clicked() {
                self.out.push(Out::Close);
            }
            ui.menu_button(t("buttons.edit", "Edit"), |ui| self.edit_menu(ui));
            egui::containers::menu::MenuButton::new(t("helpDialog.tools", "Tools")).config(open).ui(ui, |ui| self.tools_menu(ui));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if bar.may_save {
                    let on = (self.ed.is_dirty() || bar.unnamed) && !bar.saving;
                    if ui.add_enabled(on, egui::Button::new(&bar.save).min_size(vec2(64.0, 30.0))).clicked() {
                        self.out.push(Out::Save);
                    }
                }
                // (A narrow window keeps what matters: a problem, or that nothing can be saved. Cut short there, so
                // the name keeps room; the whole of it shows on hovering.)
                if !bar.state.is_empty() && (!tight || bar.state_bad || !bar.may_save) {
                    let color = if bar.state_bad { BAD } else { ui.visuals().weak_text_color() };
                    let text = RichText::new(&bar.state).size(12.0).color(color);
                    let most = if tight { ui.available_width() * 0.55 } else { ui.available_width() };
                    ui.scope(|ui| {
                        ui.set_max_width(most);
                        ui.add(egui::Label::new(text).truncate()).on_hover_text(&bar.state);
                    });
                }
                if !bar.others.is_empty() && !tight {
                    ui.add(egui::Label::new(RichText::new(&bar.others).size(12.0).weak()).truncate()).on_hover_text(&bar.others);
                }
                let star = if self.ed.is_dirty() { "*" } else { "" };
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(format!("{}{star}", crate::lang::visual(&bar.name))).truncate()).on_hover_text(&bar.name);
                });
            });
        });
    }

    fn edit_menu(&mut self, ui: &mut Ui) {
        use Action::*;
        self.top_width(ui, &[Undo, Redo, Find, ClearCanvas, Grid, Snap, Binding, Midpoints, Zen, View, Minimap, Numbers, Palette]);
        let changes = !self.view;
        ui.add_enabled_ui(self.ed.can_undo() && changes, |ui| {
            if top_item(ui, t("buttons.undo", "Undo"), &self.keys(Action::Undo)) {
                self.undo();
            }
        });
        ui.add_enabled_ui(self.ed.can_redo() && changes, |ui| {
            if top_item(ui, t("buttons.redo", "Redo"), &self.keys(Action::Redo)) {
                self.redo();
            }
        });
        ui.separator();
        ui.add_enabled_ui(changes, |ui| {
            if top_item(ui, Action::ClearCanvas.name(), &self.keys(Action::ClearCanvas)) {
                self.act(ui.ctx(), Action::ClearCanvas);
            }
        });
        if top_item(ui, Action::Find.name(), &self.keys(Action::Find)) {
            self.act(ui.ctx(), Action::Find);
        }
        for (_, a) in &SWITCHES {
            // it's what the tick is for
            let name = if *a == Action::Grid { t("labels.toggleGrid", "Show grid") } else { a.name() };
            // someone who may only look can't leave the view mode
            let works = if *a == Action::View { self.may_edit } else { changes || a.works_in_view_mode() };
            ui.add_enabled_ui(works, |ui| {
                if switch_item(ui, name, &self.keys(*a), self.is_on(*a)) {
                    let ctx = ui.ctx().clone();
                    self.act(&ctx, *a);
                }
            });
        }
        ui.separator();
        if top_item(ui, Action::Palette.name(), &self.keys(Action::Palette)) {
            self.act(ui.ctx(), Action::Palette);
        }
        for (label, action) in [(&self.bar.save_picture[0].clone(), false), (&self.bar.save_picture[1].clone(), true)] {
            if top_item(ui, label, "") {
                self.save_picture(action);
            }
        }
    }

    /// The fonts to choose from. Gives the one that's chosen.
    fn font_choice(&mut self, ui: &mut Ui, now: i64) -> Option<i64> {
        let name = fonts::name(now).map_or_else(|| t("app.other", "Other").to_string(), |n| lang::visual(&n));
        let mut picked = None;
        egui::ComboBox::from_id_salt("fonts").selected_text(name).width(170.0).show_ui(ui, |ui| {
            for (id, name) in text::FONTS {
                if ui.selectable_label(id == now, egui::RichText::new(name).family(font_family(id))).clicked() {
                    picked = Some(id);
                }
            }
        });
        picked
    }

    /// Makes the menu wide enough for these.
    fn top_width(&self, ui: &mut Ui, all: &[Action]) {
        let keys: Vec<_> = all.iter().map(|a| (a.name(), self.keys(*a))).collect();
        // the names start further to the left in the other menus
        ui.set_width(menu_width(ui, keys.iter().map(|(name, keys)| (*name, &**keys))).max(250.0) - 10.0);
    }

    /// Which tools the toolbar shows. The others keep their shortcuts.
    fn tools_menu(&mut self, ui: &mut Ui) {
        ui.set_width(250.0);
        ui.spacing_mut().item_spacing.y = 0.0;
        for info in &TOOLS {
            let shown = !self.prefs.hidden_tools.contains(&info.tool);
            if tool_item(ui, info.icon, info.name(), &self.keys(Action::Tool(info.tool)), shown) {
                if shown {
                    self.prefs.hidden_tools.push(info.tool);
                } else {
                    self.prefs.hidden_tools.retain(|t| *t != info.tool);
                }
                self.save_preferences();
            }
        }
        ui.separator();
        ui.add_enabled_ui(!self.view, |ui| {
            if top_item(ui, Action::InsertChart.name(), &self.keys(Action::InsertChart)) {
                self.act(ui.ctx(), Action::InsertChart);
            }
        });
    }

    fn view_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let zen = self.prefs.zen;
            let zoom = if zen { Frame::new().inner_margin(Margin::same(4)) } else { island(ui) };
            zoom.show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let out = with_keys(t("buttons.zoomOut", "Zoom out"), &self.keys(Action::ZoomOut));
                if icon_button(ui, icons::MINUS, &out, false, true, 30.0, "").clicked() {
                    self.canvas.zoom_step(-1);
                }
                let zoom = format!("{:.0}%", self.canvas.zoom * 100.0);
                let b = egui::Button::new(RichText::new(zoom).size(12.0)).frame(false).min_size(vec2(44.0, 30.0));
                if ui.add(b).on_hover_text(with_keys(t("buttons.resetZoom", "Reset zoom"), &self.keys(Action::ResetZoom))).clicked() {
                    self.canvas.zoom_to(1.0);
                }
                let closer = with_keys(t("buttons.zoomIn", "Zoom in"), &self.keys(Action::ZoomIn));
                if icon_button(ui, icons::PLUS, &closer, false, true, 30.0, "").clicked() {
                    self.canvas.zoom_step(1);
                }
                let map = with_keys(Action::Minimap.name(), &self.keys(Action::Minimap));
                let shown = !zen && self.fits_minimap();
                if shown && icon_button(ui, icons::MAP, &map, self.prefs.minimap, true, 30.0, "").clicked() {
                    self.switch(|p| &mut p.minimap);
                }
            });
            if zen || self.view {
                return;
            }
            island(ui).show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let undo = with_keys(t("buttons.undo", "Undo"), &self.keys(Action::Undo));
                if icon_button(ui, icons::UNDO, &undo, false, self.ed.can_undo(), 30.0, "").clicked() {
                    self.undo();
                }
                let redo = with_keys(t("buttons.redo", "Redo"), &self.keys(Action::Redo));
                if icon_button(ui, icons::REDO, &redo, false, self.ed.can_redo(), 30.0, "").clicked() {
                    self.redo();
                }
            });
        });
    }

    // ------------------------------------------------------------ properties

    /// The elements whose properties are shown: the selection with labels.
    fn subjects(&self) -> Vec<Arc<Element>> {
        match &self.canvas.editing {
            Some(t) => self.ed.elements_of(&self.edited(&t.id)),
            None => self.ed.elements_of(&self.ed.with_labels(&self.ed.selected)),
        }
    }

    /// The text being edited, together with the sticky note it's on.
    fn edited(&self, text: &str) -> Ids {
        let note = self.ed.get(text).and_then(|t| t.container_id.as_ref()).and_then(|c| self.ed.get(c));
        let note = note.filter(|c| c.kind == Kind::StickyNote).map(|c| c.id.clone());
        note.into_iter().chain([text.to_string()]).collect()
    }

    fn change(&mut self, f: impl Fn(&mut Element)) {
        match self.canvas.editing.as_ref().map(|t| self.edited(&t.id)) {
            Some(ids) => self.ed.restyle_these(ids, f),
            None => self.ed.restyle(f),
        }
    }

    /// Each text by a part of its own size.
    pub fn scale_text(&mut self, by: f64) {
        let scaled = |size: f64| (size * by).round().max(1.0);
        if self.subjects().iter().all(|e| !e.is_text()) {
            self.ed.style.font_size = scaled(self.ed.style.font_size);
        }
        self.change(|e| {
            if e.is_text() {
                e.set_font_size(scaled(e.base_size()));
            }
        });
    }

    /// For what's selected or written in, and for what's drawn next.
    pub fn set_color(&mut self, stroke: bool, c: &str) {
        use Kind::*;
        let els = self.subjects();
        let any = |kinds: &[Kind]| if els.is_empty() { self.tool.kind().is_some_and(|k| kinds.contains(&k)) } else { els.iter().any(|e| kinds.contains(&e.kind)) };
        let notes = any(&[StickyNote]);
        let filled = any(&[Rectangle, Diamond, Ellipse, Line, Freedraw]) || els.iter().any(|e| matches!(e.kind, Other(_)));
        // a sticky note's colours stay with sticky notes
        let style = &mut self.ed.style;
        let set = match stroke {
            true if notes => &mut style.note_ink,
            true => &mut style.stroke,
            false if notes && !filled => &mut style.note_background,
            false => &mut style.background,
        };
        *set = c.into();
        self.change(|e| match e.kind {
            Image | Frame => {}
            _ if stroke => e.stroke_color = c.into(),
            Text | Arrow => {}
            _ => e.background_color = c.into(),
        });
    }

    fn properties(&mut self, ui: &mut Ui) {
        let picked = egui::Id::unique("pick");
        if let Some(stroke) = ui.data_mut(|d| d.remove_temp::<bool>(picked)) {
            self.start_picking(stroke);
        }
        use Kind::*;
        let els = self.subjects();
        let creating = els.is_empty();
        let tool = match self.tool {
            // stands for all the shapes it can become
            Tool::Sketch => Some(Rectangle),
            // what it leaves is a line without a stroke
            Tool::Fill => Some(Line),
            t => t.kind(),
        };
        let paint = creating && self.tool == Tool::Fill;
        // does any element, or the one about to be drawn, have this property?
        let has = |f: &dyn Fn(&Kind) -> bool| {
            if creating { tool.as_ref().is_some_and(f) } else { els.iter().any(|e| f(&e.kind)) }
        };
        let strokes = !paint && has(&|k| !matches!(k, Image | Frame));
        let filled = has(&|k| matches!(k, Rectangle | Diamond | Ellipse | Line | Freedraw | Other(_)));
        let notes = has(&|k| *k == StickyNote);
        let outlined = !paint && has(&|k| matches!(k, Rectangle | Diamond | Ellipse | Line | Arrow | Other(_)));
        let widths = outlined || has(&|k| *k == Freedraw);
        let sketch = creating && self.tool == Tool::Sketch;
        let edges = !paint && !sketch && has(&|k| matches!(k, Rectangle | Diamond | Line | Image | StickyNote | Other(_)));
        let arrows = has(&|k| *k == Arrow);
        let texts = has(&|k| matches!(k, Text | StickyNote)) && (creating || els.iter().any(|e| e.is_text()));
        let pens = has(&|k| *k == Freedraw);

        let s = self.ed.style.clone();
        let first = |f: &dyn Fn(&Element) -> bool| els.iter().find(|e| f(e)).cloned();
        ui.spacing_mut().item_spacing = vec2(4.0, 6.0);

        if strokes {
            heading(ui, t("labels.stroke", "Stroke"));
            let new = if notes { &s.note_ink } else { &s.stroke };
            let now = first(&|e| e.kind != Image).map_or(new.clone(), |e| e.stroke_color.clone());
            if let Some(c) = color_row(ui, "stroke", &color::STROKE_PICKS, &now, self.prefs.dark) {
                self.set_color(true, &c);
            }
        }
        if filled || notes {
            heading(ui, t("labels.background", "Background"));
            let shape = first(&|e| !e.is_text() && e.kind != Arrow);
            let new = if notes { s.note_background.clone() } else if paint { self.paint() } else { s.background.clone() };
            let now = shape.as_ref().map_or(new, |e| e.background_color.clone());
            let picks = match (notes && !filled, paint) {
                (true, _) => note::BACKGROUND_PICKS,
                (_, true) => PAINT_PICKS,
                _ => color::BACKGROUND_PICKS,
            };
            if let Some(c) = color_row(ui, "background", &picks, &now, self.prefs.dark) {
                self.set_color(false, &c);
            }
            if filled && !color::is_transparent(&now) {
                heading(ui, t("labels.fill", "Fill"));
                let now = shape.map_or(s.fill_style, |e| e.fill_style.clone());
                let choice = choices(
                    ui,
                    &now.as_str(),
                    &[
                        ("hachure", icons::FILL_HACHURE, t("labels.hachure", "Hachure")),
                        ("cross-hatch", icons::FILL_CROSS, t("labels.crossHatch", "Cross-hatch")),
                        ("zigzag", icons::FILL_ZIGZAG, t("labels.zigzag", "Zigzag")),
                        ("solid", icons::FILL_SOLID, t("labels.solid", "Solid")),
                    ],
                );
                if let Some(v) = choice {
                    self.ed.style.fill_style = v.into();
                    self.change(|e| e.fill_style = v.into());
                }
            }
        }
        if widths {
            heading(ui, t("labels.strokeWidth", "Stroke width"));
            let now = first(&|e| !e.is_text())
                .map_or(s.width, |e| (0..3).find(|i| stroke_width(&e.kind, *i) == e.stroke_width).unwrap_or(9));
            ui.horizontal(|ui| {
                let names = [t("labels.thin", "Thin"), t("labels.bold", "Medium"), t("labels.extraBold", "Bold")];
                for (i, label) in names.iter().enumerate() {
                    let resp = icon_button(ui, "", label, now == i, true, 30.0, "");
                    let c = resp.rect.center();
                    let stroke = Stroke::new([1.2, 2.5, 4.5][i], ui.visuals().text_color());
                    ui.painter().line_segment([c - vec2(8.0, 0.0), c + vec2(8.0, 0.0)], stroke);
                    if resp.clicked() {
                        self.ed.style.width = i;
                        self.change(|e| {
                            if !matches!(e.kind, Text | Image | Frame) {
                                e.stroke_width = stroke_width(&e.kind, i)
                            }
                        });
                    }
                }
            });
        }
        if pens {
            let now = first(&|e| e.kind == Freedraw).map_or(s.pressure, |e| {
                e.stroke_options.as_ref().is_none_or(|o| o.variability != "constant")
            });
            let mut on = now;
            if ui.checkbox(&mut on, t("labels.pressure", "Vary width while drawing")).changed() {
                self.ed.style.pressure = on;
                self.change(|e| {
                    if e.kind == Freedraw {
                        let o = e.stroke_options.get_or_insert(crate::model::StrokeOptions {
                            variability: String::new(),
                            streamline: 0.5,
                        });
                        o.variability = if on { "variable" } else { "constant" }.into();
                    }
                });
            }
        }
        if outlined {
            heading(ui, t("labels.strokeStyle", "Stroke style"));
            let line = first(&|e| !e.is_text() && e.kind != Freedraw);
            let now = line.map_or(s.stroke_style.clone(), |e| e.stroke_style.clone());
            let choice = choices(
                ui,
                &now.as_str(),
                &[("solid", icons::LINE, t("labels.strokeStyle_solid", "Solid line")), ("dashed", icons::DASHED, t("labels.strokeStyle_dashed", "Dashed")), ("dotted", icons::DOTTED, t("labels.strokeStyle_dotted", "Dotted"))],
            );
            if let Some(v) = choice {
                self.ed.style.stroke_style = v.into();
                self.change(|e| e.stroke_style = v.into());
            }
        }
        if outlined || notes {
            heading(ui, t("labels.sloppiness", "Sloppiness"));
            let line = first(&|e| !e.is_text() && e.kind != Freedraw);
            let now = line.map_or(s.roughness, |e| e.roughness);
            let choice = choices(
                ui,
                &now,
                &[(0.0, icons::ROUGH_0, t("labels.architect", "Architect")), (1.0, icons::ROUGH_1, t("labels.artist", "Artist")), (2.0, icons::ROUGH_2, t("labels.cartoonist", "Cartoonist"))],
            );
            if let Some(v) = choice {
                self.ed.style.roughness = v;
                self.change(|e| e.roughness = v);
            }
        }
        if edges {
            heading(ui, t("labels.edges", "Edges"));
            let now = first(&|e| matches!(e.kind, Rectangle | Diamond | Line | Image | StickyNote | Other(_)))
                .map_or(s.round, |e| e.roundness.is_some());
            let (choice, close) = ui.horizontal(|ui| {
                let choice = choices(
                    ui,
                    &now,
                    &[(false, icons::EDGE_SHARP, t("labels.sharp", "Sharp edges")), (true, icons::EDGE_ROUND, t("labels.round", "Round edges"))],
                );
                let close = self.ed.can_close_lines() && {
                    let closed = self.ed.lines_closed();
                    icon_button(ui, icons::POLYGON, closing_label(&self.ed), closed, true, 30.0, "").clicked()
                };
                (choice, close)
            }).inner;
            if close {
                self.ed.toggle_closed();
            }
            if let Some(v) = choice {
                self.ed.style.round = v;
                self.change(|e| {
                    let kind = match e.kind {
                        Rectangle | Image | Other(_) => 3,
                        Diamond | Line | StickyNote => 2,
                        _ => return,
                    };
                    e.roundness = v.then_some(Roundness { kind, value: None });
                });
            }
        }
        if arrows {
            heading(ui, t("labels.arrowtypes", "Arrow type"));
            let arrow = first(&|e| e.kind == Arrow);
            let now = arrow.as_ref().map_or(s.arrow, |e| arrow_type(e));
            let choice = choices(
                ui,
                &now,
                &[
                    (ArrowType::Sharp, icons::ARROW_SHARP, t("labels.arrowtype_sharp", "Sharp arrow")),
                    (ArrowType::Round, icons::ARROW_ROUND, t("labels.arrowtype_round", "Curved arrow")),
                    (ArrowType::Elbow, icons::ARROW_ELBOW, t("labels.arrowtype_elbowed", "Elbow arrow")),
                ],
            );
            if let Some(v) = choice {
                self.set_arrows(v);
            }
            heading(ui, t("labels.arrowheads", "Arrowheads"));
            for start in [true, false] {
                let now = match &arrow {
                    Some(e) if start => e.start_arrowhead.clone(),
                    Some(e) => e.end_arrowhead.clone(),
                    None if start => s.start_head.clone(),
                    None => s.end_head.clone(),
                };
                let now = now.unwrap_or_default();
                let shown = HEADS.iter().find(|h| h.0 == now).map_or(now.as_str(), |h| t(h.1, h.2));
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
                    let side = if start { icons::ARROW_BACK } else { icons::ARROW };
                    icons::paint(ui.painter(), r.shrink(1.0), side, ui.visuals().text_color(), 1.3);
                    egui::ComboBox::from_id_salt(("head", start)).selected_text(shown).width(146.0).show_ui(ui, |ui| {
                        for (id, key, en) in HEADS {
                            if ui.selectable_label(id == now, t(key, en)).clicked() {
                                let v = (!id.is_empty()).then(|| id.to_string());
                                if start {
                                    self.ed.style.start_head = v.clone();
                                } else {
                                    self.ed.style.end_head = v.clone();
                                }
                                self.change(|e| {
                                    if e.kind == Arrow {
                                        *if start { &mut e.start_arrowhead } else { &mut e.end_arrowhead } = v.clone();
                                    }
                                });
                            }
                        }
                    });
                });
            }
        }
        if texts {
            self.text_properties(ui, first(&|e| e.is_text()));
        }

        if !sketch {
            heading(ui, t("labels.opacity", "Opacity"));
            let mut opacity = els.first().map_or(s.opacity, |e| e.opacity);
            ui.spacing_mut().slider_width = 130.0;
            if ui.add(egui::Slider::new(&mut opacity, 0.0..=100.0).step_by(10.0)).changed() {
                self.ed.style.opacity = opacity;
                self.change(|e| e.opacity = opacity);
            }
        }
        if !self.ed.selected.is_empty() {
            self.arrange(ui);
        }
    }

    fn text_properties(&mut self, ui: &mut Ui, now: Option<Arc<Element>>) {
        let s = self.ed.style.clone();
        heading(ui, t("labels.fontFamily", "Font"));
        let font = now.as_ref().map_or(s.font, |e| e.font());
        if let Some(id) = self.font_choice(ui, font) {
            self.ed.style.font = id;
            self.change(|e| {
                if e.is_text() {
                    e.font_family = Some(fonts::value(id));
                    e.line_height = Some(text::default_line_height(id));
                }
            });
        }
        heading(ui, t("labels.fontSize", "Font size"));
        let mut size = now.as_ref().map_or(s.font_size, |e| e.base_size());
        ui.horizontal(|ui| {
            let mut picked = None;
            for (label, v) in [("S", 16.0), ("M", 20.0), ("L", 28.0), ("XL", 36.0)] {
                let b = egui::Button::new(label).selected((size - v).abs() < 0.01).min_size(vec2(26.0, 26.0));
                if ui.add(b).clicked() {
                    picked = Some(v);
                }
            }
            if ui.add(egui::DragValue::new(&mut size).range(1.0..=999.0).speed(0.5).max_decimals(1)).changed() {
                picked = Some(size);
            }
            if let Some(v) = picked {
                self.ed.style.font_size = v;
                self.change(|e| {
                    if e.is_text() {
                        e.set_font_size(v)
                    }
                });
            }
        });
        heading(ui, t("labels.textAlign", "Text align"));
        let align = now.as_ref().and_then(|e| e.text_align.clone()).unwrap_or(s.align);
        let choice = choices(
            ui,
            &align.as_str(),
            &[("left", icons::LEFT, t("labels.left", "Align text left")), ("center", icons::CENTER, t("labels.center", "Centre text")), ("right", icons::RIGHT, t("labels.right", "Align text right"))],
        );
        if let Some(v) = choice {
            self.ed.style.align = v.into();
            self.change(|e| {
                if e.is_text() {
                    e.text_align = Some(v.into())
                }
            });
        }
        if now.as_ref().is_some_and(|e| e.container_id.is_some()) {
            let now = self.subjects().iter().find_map(|e| e.vertical_align.clone()).unwrap_or_default();
            let choice = choices(
                ui,
                &now.as_str(),
                &[("top", icons::ALIGN_TOP, t("labels.alignTop", "Text at the top")), ("middle", icons::ALIGN_CENTER_Y, t("labels.centerVertically", "Text in the middle")), ("bottom", icons::ALIGN_BOTTOM, t("labels.alignBottom", "Text at the bottom"))],
            );
            if let Some(v) = choice {
                self.change(|e| {
                    if e.is_text() {
                        e.vertical_align = Some(v.into())
                    }
                });
            }
        }
        heading(ui, t("app.text_direction", "Text direction"));
        // that of texts nothing was chosen for is that of their first letter
        let rtl = now.map_or(s.rtl, |e| e.direction().unwrap_or_else(|| text::starts_rtl(e.source_text())));
        let choice = choices(
            ui,
            &rtl,
            &[(false, icons::LEFT_TO_RIGHT, t("app.left_to_right", "Left to right")), (true, icons::RIGHT_TO_LEFT, t("app.right_to_left", "Right to left"))],
        );
        if let Some(rtl) = choice {
            // it starts at the side it's read from
            let side = if rtl { "right" } else { "left" };
            self.ed.style.rtl = rtl;
            if self.ed.style.align != "center" {
                self.ed.style.align = side.into();
            }
            self.change(|e| {
                if e.is_text() {
                    e.set_direction(rtl);
                    if e.text_align.as_deref() != Some("center") {
                        e.text_align = Some(side.into());
                    }
                }
            });
        }
    }

    fn arrange(&mut self, ui: &mut Ui) {
        heading(ui, t("labels.layers", "Layers"));
        let order = actions(
            ui,
            &[
                (Order::Back, icons::TO_BACK, with_keys(t("labels.sendToBack", "Send to back"), &self.keys(Action::Order(Order::Back)))),
                (Order::Backward, icons::BACKWARD, with_keys(t("labels.sendBackward", "Send backward"), &self.keys(Action::Order(Order::Backward)))),
                (Order::Forward, icons::FORWARD, with_keys(t("labels.bringForward", "Bring forward"), &self.keys(Action::Order(Order::Forward)))),
                (Order::Front, icons::TO_FRONT, with_keys(t("labels.bringToFront", "Bring to front"), &self.keys(Action::Order(Order::Front)))),
            ],
        );
        if let Some(o) = order {
            self.ed.reorder(o);
        }
        let several = self.ed.selected.len() > 1;
        if several {
            heading(ui, t("labels.align", "Align"));
            let a = actions(
                ui,
                &[
                    (Align::Left, icons::ALIGN_LEFT, t("labels.alignLeft", "Align left")),
                    (Align::CenterX, icons::ALIGN_CENTER_X, t("labels.centerHorizontally", "Center horizontally")),
                    (Align::Right, icons::ALIGN_RIGHT, t("labels.alignRight", "Align right")),
                ],
            )
            .or(actions(
                ui,
                &[
                    (Align::Top, icons::ALIGN_TOP, t("labels.alignTop", "Align top")),
                    (Align::CenterY, icons::ALIGN_CENTER_Y, t("labels.centerVertically", "Center vertically")),
                    (Align::Bottom, icons::ALIGN_BOTTOM, t("labels.alignBottom", "Align bottom")),
                ],
            ));
            if let Some(a) = a {
                self.ed.align(a);
            }
            if self.ed.selected.len() > 2 {
                let d = actions(
                    ui,
                    &[(true, icons::DISTRIBUTE_X, t("labels.distributeHorizontally", "Distribute horizontally")), (false, icons::DISTRIBUTE_Y, t("labels.distributeVertically", "Distribute vertically"))],
                );
                if let Some(h) = d {
                    self.ed.distribute(h);
                }
            }
        }
        heading(ui, t("labels.actions", "Actions"));
        let mut list = vec![(0, icons::DUPLICATE, with_keys(t("labels.duplicateSelection", "Duplicate"), &self.keys(Action::Duplicate))), (1, icons::DELETE, with_keys(t("labels.delete", "Delete"), "Del"))];
        if several {
            list.push((2, icons::GROUP, with_keys(t("labels.group", "Group"), &self.keys(Action::Group))));
        }
        if self.ed.selection().iter().any(|e| !e.group_ids.is_empty()) {
            list.push((3, icons::UNGROUP, with_keys(t("labels.ungroup", "Ungroup"), &self.keys(Action::Ungroup))));
        }
        let one = self.single();
        if let Some(e) = &one {
            let name = if e.is_embed() { link_label(e) } else { t("labels.link.label", "Link") };
            list.push((4, icons::LINK, with_keys(name, &self.keys(Action::Link))));
        }
        if let Some(e) = one.as_ref().filter(|_| self.can_edit_line()) {
            list.push((5, icons::EDIT_LINE, with_keys(line_label(e), &self.keys(Action::EditLine))));
        }
        if self.single_image().is_some() {
            list.push((6, icons::CROP, with_keys(t("helpDialog.cropStart", "Crop image"), "Enter")));
        }
        // those that are on: it has a link, or its points are shown
        let on = [(4, one.as_ref().is_some_and(|e| has_link(e))), (5, self.line_editing().is_some()), (6, self.cropping().is_some())];
        let chosen = ui.horizontal_wrapped(|ui| {
            let mut out = None;
            for (v, icon, label) in &list {
                if icon_button(ui, icon, label, on.contains(&(*v, true)), true, 30.0, "").clicked() {
                    out = Some(*v);
                }
            }
            out
        });
        match chosen.inner {
            Some(0) => self.ed.duplicate([10.0, 10.0]),
            Some(1) => self.ed.delete_selected(),
            Some(2) => self.ed.group_selected(),
            Some(3) => self.ed.ungroup(),
            Some(4) => self.write_link(),
            Some(5) => self.toggle_line_editing(),
            Some(6) if self.cropping().is_some() => self.canvas.cropping = None,
            Some(6) => self.start_cropping(),
            _ => {}
        }
        if !self.ed.selected.is_empty() {
            heading(ui, t("stats.elementProperties", "Shape properties"));
            self.shape_numbers(ui, 88.0);
        }
    }

    pub fn context_menu(&mut self, ui: &mut Ui) {
        if self.ed.selected.is_empty() {
            return self.canvas_menu(ui);
        }
        let entries = self.selection_entries();
        if let Some(what) = self.show_entries(ui, &entries) {
            let ctx = ui.ctx().clone();
            self.choose(&ctx, what);
        }
    }

    /// What can be done with the selection, in groups that a line goes between.
    pub fn selection_entries(&self) -> Vec<Vec<Entry>> {
        let ed = &self.ed;
        let selection = ed.selection();
        let one = if let [e] = &selection[..] { Some(e) } else { None };
        let act = |icon, a: Action| Entry::new(icon, a.name(), self.keys(a), Do::Act(a));
        let entry = |icon, label, what| Entry::new(icon, label, String::new(), what);
        let copy = Entry::new(icons::COPY, t("labels.copy", "Copy"), lang::keys("Ctrl+C"), Do::Copy);
        let mut pictures = vec![act(icons::PNG, Action::CopyPng), act(icons::SVG, Action::CopySvg)];
        if self.selected_text().is_some() {
            pictures.push(entry(icons::COPY, t("labels.copyText", "Copy to clipboard as text"), Do::CopyText));
        }
        if self.view {
            return vec![vec![copy], pictures];
        }
        let edit = vec![
            Entry::new(icons::CUT, t("labels.cut", "Cut"), lang::keys("Ctrl+X"), Do::Cut),
            copy,
            Entry::new(icons::PASTE, t("labels.paste", "Paste"), lang::keys("Ctrl+V"), Do::Paste),
        ];
        let mut frames = vec![];
        if one.is_some_and(|e| e.kind == Kind::Frame) {
            frames.push(entry(icons::FRAME, t("labels.selectAllElementsInFrame", "Select all elements in frame"), Do::SelectInside));
            frames.push(entry(icons::FRAME, t("labels.removeAllElementsFromFrame", "Remove all elements from frame"), Do::EmptyFrame));
        }
        if !selection.iter().any(|e| e.kind == Kind::Frame) {
            frames.push(match ed.frame_to_remove() {
                Some(_) => entry(icons::FRAME, t("labels.removeFrame", "Remove frame"), Do::RemoveFrame),
                None => entry(icons::FRAME, t("labels.wrapSelectionInFrame", "Wrap selection in frame"), Do::WrapInFrame),
            });
        }
        let styles = vec![act(icons::PAINT, Action::CopyStyle), act(icons::PAINT, Action::PasteStyle)];
        let mut together = vec![];
        if ed.can_group() {
            together.push(act(icons::GROUP, Action::Group));
        }
        if one.is_some_and(|e| e.is_text() && e.container_id.is_none() && e.auto_resize == Some(false)) {
            together.push(entry(icons::AUTO_SIZE, t("labels.autoResize", "Enable text auto-resizing"), Do::AutoSize));
        }
        if !ed.labelled().is_empty() {
            together.push(entry(icons::UNBIND, t("labels.unbindText", "Unbind text"), Do::UnbindText));
        }
        if ed.text_and_shape().is_some() {
            together.push(entry(icons::IN_CONTAINER, t("labels.bindText", "Bind text to the container"), Do::BindText));
        }
        if !ed.free_texts().is_empty() {
            let label = t("labels.createContainerFromText", "Wrap text in a container");
            together.push(entry(icons::IN_CONTAINER, label, Do::WrapText));
        }
        if selection.iter().any(|e| !e.group_ids.is_empty()) {
            together.push(act(icons::UNGROUP, Action::Ungroup));
        }
        let mut line = vec![];
        if let Some(e) = one.filter(|e| e.is_linear() && !e.is_elbow() && self.line_editing().is_none()) {
            let label = line_label(e);
            line.push(Entry::new(icons::EDIT_LINE, label, self.keys(Action::EditLine), Do::Act(Action::EditLine)));
        }
        if ed.can_close_lines() {
            line.push(entry(icons::POLYGON, closing_label(ed), Do::ToggleClosed));
        }
        if self.single_image().is_some() {
            line.push(Entry::new(icons::CROP, t("helpDialog.cropStart", "Crop image"), "Enter".into(), Do::Crop));
        }
        if self.whole_ellipse().is_some() {
            line.push(entry(icons::PIE, t("labels.convertToPieSlice", "Convert to pie slice"), Do::Slice));
        }
        let mut link = vec![];
        if selection.iter().any(|e| has_link(e)) {
            link.push(entry(icons::OPEN_LINK, t("app.open_link", "Open link"), Do::OpenLink));
        }
        if let Some(e) = one.filter(|e| !e.is_embed()) {
            link.push(Entry::new(icons::LINK, link_label(e), self.keys(Action::Link), Do::Act(Action::Link)));
        }
        let lock = if selection.iter().any(|e| e.locked) {
            entry(icons::UNLOCK, t("labels.elementLock.unlock", "Unlock"), Do::Unlock)
        } else {
            let keys = self.keys(Action::Lock);
            Entry::new(icons::LOCK, t("labels.elementLock.lock", "Lock"), keys, Do::Act(Action::Lock))
        };
        vec![
            edit,
            frames,
            pictures,
            styles,
            together,
            vec![entry(icons::ARRANGE, t("labels.arrange", "Arrange"), Do::Arrange)],
            line,
            link,
            vec![act(icons::COPY_PLUS, Action::Duplicate), lock],
            vec![Entry::new(icons::DELETE, t("labels.delete", "Delete"), "Del".into(), Do::Delete)],
        ]
    }

    /// The entries of the menu that opens beside "Arrange".
    pub fn arrange_entries(&self) -> Vec<Vec<Entry>> {
        let act = |icon, a: Action| Entry::new(icon, a.name(), self.keys(a), Do::Act(a));
        let entry = |icon, label, what| Entry::new(icon, label, String::new(), what);
        let mut all = vec![vec![
            act(icons::BACKWARD, Action::Order(Order::Backward)),
            act(icons::FORWARD, Action::Order(Order::Forward)),
            act(icons::TO_BACK, Action::Order(Order::Back)),
            act(icons::TO_FRONT, Action::Order(Order::Front)),
        ]];
        if self.ed.can_align() {
            all.push(vec![
                act(icons::ALIGN_LEFT, Action::Align(Align::Left)),
                entry(icons::ALIGN_CENTER_X, t("labels.centerHorizontally", "Center horizontally"), Do::Align(Align::CenterX)),
                act(icons::ALIGN_RIGHT, Action::Align(Align::Right)),
            ]);
            all.push(vec![
                act(icons::ALIGN_TOP, Action::Align(Align::Top)),
                entry(icons::ALIGN_CENTER_Y, t("labels.centerVertically", "Center vertically"), Do::Align(Align::CenterY)),
                act(icons::ALIGN_BOTTOM, Action::Align(Align::Bottom)),
            ]);
        }
        if self.ed.can_distribute() {
            all.push(vec![
                entry(icons::DISTRIBUTE_X, t("labels.distributeHorizontally", "Distribute horizontally"), Do::Act(Action::Distribute(true))),
                entry(icons::DISTRIBUTE_Y, t("labels.distributeVertically", "Distribute vertically"), Do::Act(Action::Distribute(false))),
            ]);
        }
        all.push(vec![act(icons::FLIP_X, Action::FlipX), act(icons::FLIP_Y, Action::FlipY)]);
        all
    }

    fn show_entries(&self, ui: &mut Ui, groups: &[Vec<Entry>]) -> Option<Do> {
        ui.set_width(menu_width(ui, groups.iter().flatten().map(|e| (&e.label[..], &e.keys[..]))));
        ui.spacing_mut().item_spacing.y = 1.0;
        // in a low window it scrolls, below the title bar
        let height = ui.ctx().content_rect().height() - 56.0;
        ui.set_max_height(height);
        egui::ScrollArea::vertical().max_height(height).show(ui, |ui| self.entry_rows(ui, groups)).inner
    }

    fn entry_rows(&self, ui: &mut Ui, groups: &[Vec<Entry>]) -> Option<Do> {
        let mut chosen = None;
        for (n, group) in groups.iter().filter(|g| !g.is_empty()).enumerate() {
            if n > 0 {
                ui.separator();
            }
            for e in group {
                if e.what == Do::Arrange {
                    let inner = sub_menu(ui, e.icon, &e.label, |ui| {
                        self.show_entries(ui, &self.arrange_entries())
                    });
                    chosen = chosen.or(inner.flatten());
                    continue;
                }
                let red = if ui.visuals().dark_mode { BAD_IN_DARK } else { BAD };
                if icon_row(ui, e.icon, &e.label, &e.keys, None, (e.what == Do::Delete).then_some(red)) {
                    chosen = Some(e.what);
                }
            }
        }
        chosen
    }

    pub fn choose(&mut self, ctx: &Context, what: Do) {
        let selection = self.ed.selection();
        let Some(first) = selection.first() else { return };
        match what {
            Do::Act(a) => self.act(ctx, a),
            Do::Cut => self.cut(ctx),
            Do::Copy => self.copy(ctx),
            Do::Paste => self.paste_from_clipboard(false),
            Do::CopyText => {
                if let Some(s) = self.selected_text() {
                    ctx.copy_text(s);
                }
            }
            Do::WrapInFrame => self.ed.wrap_in_frame(),
            Do::RemoveFrame => self.ed.remove_frame(),
            Do::SelectInside => self.ed.select_inside(&first.id),
            Do::EmptyFrame => self.ed.empty_frame(&first.id),
            Do::AutoSize => self.ed.auto_size(&first.id),
            Do::UnbindText => self.ed.unbind_texts(),
            Do::BindText => self.ed.bind_text(),
            Do::WrapText => self.ed.wrap_texts(),
            Do::Arrange => {}
            Do::Align(a) => self.ed.align(a),
            Do::OpenLink => {
                if let Some(e) = selection.iter().find(|e| has_link(e)) {
                    self.open_link(e.link.as_deref().unwrap_or_default());
                }
            }
            Do::Unlock => {
                let ids = self.ed.selected.clone();
                self.ed.set_locked(&ids, false);
            }
            Do::Delete => self.ed.delete_selected(),
            Do::ToggleClosed => self.ed.toggle_closed(),
            Do::Slice => self.slice_ellipse(),
            Do::Crop => self.start_cropping(),
        }
    }

    /// The selected texts, those in shapes too.
    fn selected_text(&self) -> Option<String> {
        let all = self.ed.elements_of(&self.ed.with_labels(&self.ed.selected));
        let texts: Vec<&str> = all.iter().filter(|e| e.is_text()).map(|e| e.shown_text()).collect();
        (!texts.is_empty()).then(|| texts.join("\n\n"))
    }

    /// The menu of the canvas itself.
    fn canvas_menu(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let shown = [Action::PastePlain, Action::InsertChart, Action::CopyPng, Action::CopySvg].into_iter().chain(SWITCHES.map(|s| s.1));
        let shown: Vec<_> = shown.map(|a| (a.name(), self.keys(a))).collect();
        ui.set_width(menu_width(ui, shown.iter().map(|(n, k)| (*n, &k[..]))));
        ui.spacing_mut().item_spacing.y = 1.0;
        if !self.view {
            if icon_item(ui, icons::PASTE, t("labels.paste", "Paste"), &lang::keys("Ctrl+V"), None) {
                self.paste_from_clipboard(false);
            }
            if icon_item(ui, icons::PASTE, Action::PastePlain.name(), &self.keys(Action::PastePlain), None) {
                self.paste_from_clipboard(true);
            }
            if icon_item(ui, icons::CHART, Action::InsertChart.name(), &self.keys(Action::InsertChart), None) {
                self.act(&ctx, Action::InsertChart);
            }
            ui.separator();
        }
        ui.add_enabled_ui(!self.ed.elements().is_empty(), |ui| {
            for (icon, a) in [(icons::PNG, Action::CopyPng), (icons::SVG, Action::CopySvg)] {
                if icon_item(ui, icon, a.name(), &self.keys(a), None) {
                    self.act(&ctx, a);
                }
            }
        });
        ui.separator();
        if !self.view {
            let all = Action::SelectAll;
            if icon_item(ui, icons::SELECT_ALL, all.name(), &self.keys(all), None) {
                self.act(&ctx, all);
            }
            if let Some(id) = self.locked_at_pointer()
                && icon_item(ui, icons::UNLOCK, t("labels.elementLock.unlock", "Unlock"), "", None)
            {
                self.ed.set_locked(&[id].into(), false);
            }
            if self.ed.elements().iter().any(|e| e.locked)
                && icon_item(ui, icons::UNLOCK, t("labels.elementLock.unlockAll", "Unlock everything"), "", None)
            {
                let ids = self.ed.elements().iter().filter(|e| e.locked).map(|e| e.id.clone()).collect();
                self.ed.set_locked(&ids, false);
            }
            ui.separator();
        }
        let view = self.view;
        for (icon, a) in SWITCHES.into_iter().filter(|(_, a)| !view || a.works_in_view_mode()) {
            let name = if a == Action::Grid { t("labels.toggleGrid", "Toggle grid") } else { a.name() };
            if icon_item(ui, icon, name, &self.keys(a), Some(self.is_on(a))) {
                self.act(&ctx, a);
            }
        }
    }

    // --------------------------------------------------------------- dialogs

    fn show_toast(&mut self, ctx: &Context) {
        let Some((message, until)) = &self.toast else { return };
        let left = until - ctx.input(|i| i.time);
        if left <= 0.0 {
            self.toast = None;
            return;
        }
        egui::Area::new(egui::Id::unique("toast"))
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -24.0))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .show(ctx, |ui| {
                island(ui).inner_margin(10).show(ui, |ui| ui.add(egui::Label::new(message).extend()));
            });
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
    }

    fn show_dialog(&mut self, ctx: &Context) {
        let Some(mut dialog) = self.dialog.take() else { return };
        let mut keep = true;
        let modal = egui::Modal::new(egui::Id::unique("dialog"));
        let margin = 20;
        let frame = Frame::window(&ctx.global_style()).inner_margin(margin);
        let modal = modal.frame(frame).show(ctx, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            match &mut dialog {
                Dialog::ClearCanvas => {
                    ui.set_width(320.0);
                    ui.heading(t("clearCanvasDialog.title", "Clear canvas"));
                    paragraph(ui, "alerts.clearReset", "This will clear the whole canvas. You can undo it.");
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button(t("buttons.clear", "Clear")).clicked() {
                            keep = false;
                            let all = self.ed.elements().iter().map(|e| e.id.clone()).collect();
                            self.ed.delete(&all);
                        }
                        if ui.button(t("buttons.cancel", "Cancel")).clicked() {
                            keep = false;
                        }
                    });
                }
                Dialog::Chart(p) => keep &= self.chart_dialog(ui, p),
                Dialog::InsertChart => keep &= self.charts_window(ui),
                Dialog::Commands(c) => keep &= self.commands_dialog(ui, c),
            }
        });
        if !modal.should_close() && keep && self.dialog.is_none() {
            self.dialog = Some(dialog);
        }
        self.run_command(ctx);
    }
}

fn heading(ui: &mut Ui, s: &str) {
    ui.add_space(2.0);
    ui.label(RichText::new(s).size(12.0));
}

/// A menu entry with its shortcut.
/// What's only on or off, in the order it's in the menus.
const SWITCHES: [(&str, Action); 8] = [
    (icons::GRID, Action::Grid),
    (icons::MAGNET, Action::Snap),
    (icons::BINDING, Action::Binding),
    (icons::MIDPOINT, Action::Midpoints),
    (icons::CUP, Action::Zen),
    (icons::EYE, Action::View),
    (icons::MAP, Action::Minimap),
    (icons::NUMBERS, Action::Numbers),
];

/// What an entry of the menu of the selection does.
#[derive(Clone, Copy, PartialEq)]
pub enum Do {
    Act(Action),
    Cut,
    Copy,
    Paste,
    CopyText,
    WrapInFrame,
    RemoveFrame,
    SelectInside,
    EmptyFrame,
    AutoSize,
    UnbindText,
    BindText,
    WrapText,
    /// Opens a menu of its own.
    Arrange,
    Align(Align),
    /// Horizontally or not.
    OpenLink,
    Unlock,
    Delete,
    ToggleClosed,
    Slice,
    Crop,
}

pub struct Entry {
    icon: &'static str,
    pub label: String,
    keys: String,
    pub what: Do,
}

impl Entry {
    fn new(icon: &'static str, label: &str, keys: String, what: Do) -> Self {
        Entry { icon, label: label.into(), keys, what }
    }
}

/// Room for the longest entry with its shortcut.
fn menu_width<'a>(ui: &Ui, entries: impl Iterator<Item = (&'a str, &'a str)>) -> f32 {
    let wide = |s: &str, size: f32| {
        ui.painter().layout_no_wrap(s.into(), egui::FontId::proportional(size), Color32::BLACK).size().x
    };
    entries.map(|(label, keys)| 34.0 + wide(label, 13.0) + 24.0 + wide(keys, 11.0) + 32.0).fold(250.0, f32::max).ceil()
}

/// An entry that opens another menu beside it.
fn sub_menu<R>(ui: &mut Ui, icon: &str, label: &str, content: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 27.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    let behind = ui.painter().add(egui::Shape::Noop);
    let v = ui.visuals().clone();
    let square = |x: f32, size: f32| Rect::from_center_size(egui::pos2(x, r.center().y), vec2(size, size));
    icons::paint(ui.painter(), square(r.left() + 16.0, 17.0), icon, v.text_color(), 1.2);
    icons::paint(ui.painter(), square(r.right() - 14.0, 14.0), icons::CHEVRON, v.text_color(), 1.3);
    let font = egui::FontId::proportional(13.0);
    ui.painter().text(r.left_center() + vec2(34.0, 0.0), Align2::LEFT_CENTER, label, font, v.text_color());
    let inner = egui::containers::menu::SubMenu::new().show(ui, &resp, content);
    if inner.is_some() || resp.hovered() || resp.has_focus() {
        ui.painter().set(behind, egui::Shape::rect_filled(r, 6.0, v.widgets.inactive.bg_fill));
    }
    inner.map(|i| i.inner)
}

/// An entry with an icon in front. Those that are on or off say which, with a tick at the end.
fn icon_item(ui: &mut Ui, icon: &str, label: &str, keys: &str, on: Option<bool>) -> bool {
    icon_row(ui, icon, label, keys, on, None)
}

fn icon_row(ui: &mut Ui, icon: &str, label: &str, keys: &str, on: Option<bool>, ink: Option<Color32>) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 27.0), Sense::click());
    let enabled = ui.is_enabled();
    resp.widget_info(|| match on {
        Some(on) => egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, on, label),
        None => egui::WidgetInfo::labeled(egui::Role::Button, enabled, label),
    });
    let v = ui.visuals();
    if resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(r, 6.0, v.widgets.inactive.bg_fill);
    }
    let square = |x: f32, size: f32| Rect::from_center_size(egui::pos2(x, r.center().y), vec2(size, size));
    let ink = ink.unwrap_or(v.text_color());
    icons::paint(ui.painter(), square(r.left() + 16.0, 17.0), icon, ink, 1.2);
    if on == Some(true) {
        icons::paint(ui.painter(), square(r.right() - 14.0, 16.0), icons::TICK, v.text_color(), 1.3);
    }
    let font = egui::FontId::proportional(13.0);
    ui.painter().text(r.left_center() + vec2(34.0, 0.0), Align2::LEFT_CENTER, label, font, ink);
    let font = egui::FontId::proportional(11.0);
    ui.painter().text(r.right_center() - vec2(32.0, 0.0), Align2::RIGHT_CENTER, keys, font, v.weak_text_color());
    if resp.clicked() {
        ui.close();
    }
    resp.clicked()
}

pub fn item(ui: &mut Ui, label: &str, keys: &str) -> bool {
    entry(ui, label, keys).clicked()
}

/// One that takes something away.
pub fn danger_item(ui: &mut Ui, label: &str) -> bool {
    ui.scope(|ui| {
        ui.visuals_mut().override_text_color = Some(BAD);
        item(ui, label, "")
    })
    .inner
}

fn entry(ui: &mut Ui, label: &str, keys: &str) -> egui::Response {
    let mut b = egui::Button::new(label);
    if !keys.is_empty() {
        b = b.shortcut_text(RichText::new(keys).size(11.0).weak());
    }
    let resp = ui.add(b.min_size(vec2(ui.available_width(), 26.0)));
    if resp.clicked() {
        ui.close();
    }
    resp
}

/// An entry of a menu at the top. They all have room for a tick in front, so they look alike.
fn top_row(ui: &mut Ui, icon: &str, label: &str, keys: &str, on: bool) -> egui::Response {
    let size = vec2(ui.available_width(), if icon.is_empty() { 26.0 } else { 27.0 });
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    let v = ui.visuals();
    if resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(r, 6.0, v.widgets.inactive.bg_fill);
    }
    let square = |x: f32, size: f32| Rect::from_center_size(r.left_center() + vec2(x, 0.0), vec2(size, size));
    if on {
        icons::paint(ui.painter(), square(8.0, 16.0), icons::TICK, accent(v.dark_mode), 1.8);
    }
    let mut start = 20.0;
    if !icon.is_empty() {
        icons::paint(ui.painter(), square(start + 8.5, 17.0), icon, v.text_color(), 1.3);
        start += 25.0;
    }
    let font = egui::FontId::proportional(13.0);
    ui.painter().text(r.left_center() + vec2(start, 0.0), Align2::LEFT_CENTER, label, font, v.text_color());
    let font = egui::FontId::proportional(11.0);
    ui.painter().text(r.right_center() - vec2(8.0, 0.0), Align2::RIGHT_CENTER, keys, font, v.weak_text_color());
    resp
}

fn top_entry(ui: &mut Ui, label: &str, keys: &str) -> egui::Response {
    let resp = top_row(ui, "", label, keys, false);
    let enabled = ui.is_enabled();
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, format!("{label} {keys}").trim_end()));
    if resp.clicked() {
        ui.close();
    }
    resp
}

fn top_item(ui: &mut Ui, label: &str, keys: &str) -> bool {
    top_entry(ui, label, keys).clicked()
}

/// One that's on or off.
fn switch_item(ui: &mut Ui, label: &str, keys: &str, on: bool) -> bool {
    let resp = top_row(ui, "", label, keys, on);
    let enabled = ui.is_enabled();
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, on, label));
    if resp.clicked() {
        ui.close();
    }
    resp.clicked()
}

/// A tool, with a tick if the toolbar has it. The menu stays open.
fn tool_item(ui: &mut Ui, icon: &str, label: &str, keys: &str, on: bool) -> bool {
    let resp = top_row(ui, icon, label, keys, on);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, label));
    resp.clicked()
}

/// The button for what's most likely wanted.
pub fn first_button(ui: &mut Ui, text: &str, size: Vec2) -> egui::Response {
    let dark = ui.visuals().dark_mode;
    let ink = if dark { Color32::from_rgb(0x12, 0x12, 0x12) } else { Color32::WHITE };
    ui.add_sized(size, egui::Button::new(RichText::new(text).color(ink)).fill(accent(dark)))
}

/// A name that's being typed in the place where it's shown.
pub struct Naming {
    /// What it's for.
    pub id: String,
    text: String,
    pub fresh: bool,
}

impl Naming {
    pub fn new(id: String, text: String) -> Self {
        Naming { id, text, fresh: true }
    }

    /// Shows the field. Once that's over, gives the new name, or nothing if it was given up.
    pub fn show(&mut self, ui: &mut Ui, r: Rect, size: f32) -> Option<Option<String>> {
        let font = egui::FontId::proportional(size);
        let edit = egui::TextEdit::singleline(&mut self.text).font(font).margin(Margin::symmetric(4, 2));
        let out = ui.put(r, edit);
        if std::mem::take(&mut self.fresh) {
            out.request_focus();
            let end = egui::text::CCursor::new(self.text.chars().count());
            let mut state = egui::text_edit::TextEditState::load(ui.ctx(), out.id).unwrap_or_default();
            state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), end)));
            state.store(ui.ctx(), out.id);
        } else if !out.has_focus() {
            let given_up = ui.input(|i| i.key_pressed(egui::Key::Escape));
            return Some((!given_up).then(|| self.text.trim().to_string()));
        }
        None
    }
}

/// A text that may take several lines.
pub fn paragraph(ui: &mut Ui, key: &str, english: &'static str) {
    wrapped(ui, plain(key, english), |t| t);
}

/// A text as it's read, with some style, on as many lines as it needs.
pub fn wrapped(ui: &mut Ui, text: &str, style: impl Fn(RichText) -> RichText) {
    if !is_rtl() {
        ui.label(style(RichText::new(text)));
        return;
    }
    let width = ui.available_width();
    let font = egui::TextStyle::Body.resolve(ui.style());
    let fits = |s: &str| ui.painter().layout_no_wrap(s.into(), font.clone(), Color32::BLACK).size().x <= width;
    let s = lines(text, fits);
    ui.add(egui::Label::new(style(RichText::new(s))).halign(egui::Align::Max));
}

/// Buttons of which one is on. Returns the one clicked.
fn choices<T: PartialEq + Copy>(ui: &mut Ui, now: &T, list: &[(T, &str, &str)]) -> Option<T> {
    ui.horizontal(|ui| {
        let mut out = None;
        for (v, icon, label) in list {
            if icon_button(ui, icon, label, v == now, true, 30.0, "").clicked() {
                out = Some(*v);
            }
        }
        out
    })
    .inner
}

/// A box to search with. When something is in it, it can be cleared at its end.
pub fn search_box(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> egui::Response {
    let edit = egui::TextEdit::singleline(text).hint_text(hint).margin(egui::Margin::symmetric(8, 5));
    let edit = ui.add_sized(vec2(width, 28.0), edit);
    if !text.is_empty() {
        let at = Rect::from_center_size(edit.rect.right_center() - vec2(14.0, 0.0), vec2(20.0, 20.0));
        let mut over = ui.new_child(egui::UiBuilder::new().max_rect(at));
        if icon_button(&mut over, icons::CLOSE, t("library.search.clearSearch", "Clear search"), false, true, 20.0, "").clicked() {
            text.clear();
        }
    }
    edit
}

fn has_link(e: &Element) -> bool {
    e.link.as_deref().is_some_and(|l| !l.trim().is_empty())
}

fn link_label(e: &Element) -> &'static str {
    match (e.is_embed(), has_link(e)) {
        (true, _) => t("labels.link.editEmbed", "Edit web address…"),
        (_, true) => t("labels.link.edit", "Edit link"),
        _ => t("labels.link.create", "Add link"),
    }
}

fn line_label(e: &Element) -> &'static str {
    if e.kind == Kind::Arrow { t("labels.lineEditor.editArrow", "Edit arrow") } else { t("labels.lineEditor.edit", "Edit line") }
}

fn closing_label(ed: &crate::editor::Editor) -> &'static str {
    if ed.lines_closed() {
        t("labels.polygon.breakPolygon", "Break polygon")
    } else {
        t("labels.polygon.convertToPolygon", "Convert to polygon")
    }
}

fn actions<T: Copy, S: AsRef<str>>(ui: &mut Ui, list: &[(T, &str, S)]) -> Option<T> {
    ui.horizontal(|ui| {
        let mut out = None;
        for (v, icon, label) in list {
            if icon_button(ui, icon, label.as_ref(), false, true, 30.0, "").clicked() {
                out = Some(*v);
            }
        }
        out
    })
    .inner
}

pub fn checkerboard(p: &egui::Painter, r: Rect, dark: bool) {
    let (a, b) = if dark { (40, 50) } else { (245, 232) };
    p.rect_filled(r, 0.0, Color32::from_gray(a));
    let n = 10.0;
    for y in 0..(r.height() / n).ceil() as i32 {
        for x in 0..(r.width() / n).ceil() as i32 {
            if (x + y) % 2 == 0 {
                let c = Rect::from_min_size(r.min + vec2(x as f32 * n, y as f32 * n), vec2(n, n));
                p.rect_filled(c.intersect(r), 0.0, Color32::from_gray(b));
            }
        }
    }
}

fn swatch(ui: &mut Ui, css: &str, on: bool, dark: bool, size: f32, label: &str) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::ColorWell, true, on, label));
    let c = color::resolve(css, dark);
    let inner = r.shrink(2.0);
    if c.3 == 0 {
        checkerboard(ui.painter(), inner, ui.visuals().dark_mode);
    } else {
        ui.painter().rect_filled(inner, 4.0, Color32::from_rgba_unmultiplied(c.0, c.1, c.2, c.3));
    }
    let edge = ui.visuals().text_color().gamma_multiply(0.2);
    ui.painter().rect_stroke(inner, 4.0, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    if on || resp.hovered() || resp.has_focus() {
        let k = if on { 1.0 } else { 0.4 };
        let s = Stroke::new(1.5, accent(ui.visuals().dark_mode).gamma_multiply(k));
        ui.painter().rect_stroke(r, 5.0, s, egui::StrokeKind::Inside);
    }
    resp.on_hover_text(css)
}

/// Quick picks, and the current colour, which opens the full palette.
pub fn color_row(ui: &mut Ui, id: &str, picks: &[&str; 5], now: &str, dark: bool) -> Option<String> {
    let mut out = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for c in picks {
            if swatch(ui, c, *c == now, dark, 26.0, &format!("{id} {c}")).clicked() {
                out = Some(c.to_string());
            }
        }
        ui.separator();
        if let Some(c) = palette(ui, id, now, dark, true) {
            out = Some(c);
        }
    });
    out
}

/// Whether a shortcut is to open this.
pub(crate) fn style_asked_for(ui: &Ui, what: &str) -> bool {
    let id = egui::Id::unique("open style");
    let asked = ui.data(|d| d.get_temp::<&'static str>(id)) == Some(what);
    if asked {
        ui.data_mut(|d| d.remove::<&'static str>(id));
    }
    asked
}

/// The current colour, which opens the full palette. `clear` is whether there may be none.
pub fn palette(ui: &mut Ui, id: &str, now: &str, dark: bool, clear: bool) -> Option<String> {
    let mut out = None;
    let more = swatch(ui, now, false, dark, 26.0, &format!("{id} palette"));
    let popup = ui.scope_id().with((id, "palette"));
    if style_asked_for(ui, id) {
        egui::Popup::toggle_id(ui.ctx(), popup);
    }
    egui::Popup::menu(&more)
        .id(popup)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.spacing_mut().item_spacing = vec2(3.0, 3.0);
            ui.horizontal(|ui| {
                for c in ["transparent", "#ffffff", "#1e1e1e"].into_iter().skip(usize::from(!clear)) {
                    if swatch(ui, c, c == now, dark, 24.0, c).clicked() {
                        out = Some(c.into());
                    }
                }
                if matches!(id, "stroke" | "background") {
                    ui.separator();
                    let name = t("labels.eyeDropper", "Pick color from canvas");
                    if icon_button(ui, icons::DROPPER, name, false, true, 24.0, "").clicked() {
                        ui.data_mut(|d| d.insert_temp(egui::Id::unique("pick"), id == "stroke"));
                        ui.close();
                    }
                }
            });
            for shade in 0..5 {
                ui.horizontal(|ui| {
                    for (_, shades) in color::PALETTE {
                        let c = shades[shade];
                        if swatch(ui, c, c == now, dark, 24.0, c).clicked() {
                            out = Some(c.into());
                        }
                    }
                });
            }
            ui.horizontal(|ui| {
                ui.label(t("colorPicker.hexCode", "Hex"));
                let key = ui.scope_id().with("hex");
                let mut s = ui.data(|d| d.get_temp::<String>(key)).unwrap_or_else(|| now.to_string());
                let edit = ui.add(egui::TextEdit::singleline(&mut s).desired_width(110.0));
                if edit.changed() {
                    let t = s.trim().trim_start_matches('#').to_string();
                    // wait for a complete colour
                    let hex = matches!(t.len(), 3 | 6 | 8) && t.bytes().all(|b| b.is_ascii_hexdigit());
                    if hex {
                        out = Some(format!("#{t}"));
                    } else if color::parse(s.trim()).is_some() && !s.starts_with('#') {
                        out = Some(s.trim().to_string());
                    }
                }
                if edit.has_focus() || edit.changed() {
                    ui.data_mut(|d| d.insert_temp(key, s));
                } else {
                    ui.data_mut(|d| d.remove::<String>(key));
                }
            });
        });
    out
}

/// A picture of a choice, with its name below, and what it does if that isn't clear by itself.
/// Returns whether it was clicked.
pub fn picture_choice(ui: &mut Ui, on: bool, name: &str, about: &str, picture: impl FnOnce(&egui::Painter, Rect)) -> bool {
    ui.vertical(|ui| {
        ui.set_width(CARD.x);
        ui.spacing_mut().item_spacing.y = 4.0;
        let (r, card) = ui.allocate_exact_size(CARD, Sense::CLICK);
        let v = ui.visuals();
        let edge = if on || card.hovered() { accent(v.dark_mode) } else { v.window_stroke.color };
        ui.painter().rect(r, 10.0, v.extreme_bg_color, Stroke::new(if on { 1.5 } else { 1.0 }, edge), egui::StrokeKind::Inside);
        picture(&ui.painter().with_clip_rect(r), r);
        let radio = ui.radio(on, name);
        if !about.is_empty() {
            ui.horizontal_top(|ui| {
                ui.add_space(20.0);
                ui.vertical(|ui| wrapped(ui, about, |t| t.size(12.0).weak()));
            });
        }
        card.clicked() || radio.clicked()
    })
    .inner
}
