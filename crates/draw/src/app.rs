//! The editor's state and what its shortcuts and clipboard do. Taken from Excalidraw RS's `app.rs` (see
//! `UPSTREAM.md`) without what needs a desktop: tabs, files, windows, libraries, slides, AI and updates.
//! What the page has to do for it (choose a picture, save, download, read the clipboard) goes out as `Out`.

use crate::limits;
use crate::canvas::{Canvas, Gesture};
use crate::chart::Pasted;
use crate::chart_window::ChartWindow;
use crate::color;
use crate::commands::{Commands, Run};
use crate::convert::Switcher;
use crate::editor::{ArrowType, Editor, set_arrow_type};
use crate::export::{self, Settings as ExportSettings};
use crate::find::Find;
use crate::flowchart::Way;
use crate::geom::*;
use crate::hyperlink::LinkBox;
use crate::keys::{Action, Combo, Keys};
use crate::lang::{self, t};
use crate::minimap::Minimap;
use crate::model::*;
use crate::numbers::Numbers;
use crate::pick::Picking;
use crate::raster;
use crate::shape;
use crate::side::Side;
use crate::text;
use egui::{Context, Key, Modifiers};
use serde::{Deserialize, Serialize};
use std::sync::Arc;


/// Something only the page around the editor can do.
pub enum Out {
    Save,
    Close,
    /// The logo: close and go to where the file is.
    Home,
    /// Choose a picture; it comes back with `insert_picture`.
    PickImage,
    /// Read the clipboard; its text comes back with `paste`.
    Paste { plain: bool },
    /// Keep these bytes as a file of the person's own computer.
    Download { name: String, mime: &'static str, bytes: Vec<u8> },
}

pub enum Dialog {
    ClearCanvas,
    /// What to make of a table that was pasted.
    Chart(Pasted),
    /// Makes a chart from numbers that are typed.
    InsertChart,
    Commands(Commands),
}

/// What the bar at the top says, as the page knows it.
#[derive(Default, Clone)]
pub struct Bar {
    /// Who the drawing is in: the logo, the name beside it, and what the button says to a screen reader.
    pub home: Option<(egui::TextureId, String, String)>,
    pub name: String,
    /// "Saving…", "Not saved", "Can view" or a refusal.
    pub state: String,
    pub state_bad: bool,
    /// Who else has it open.
    pub others: String,
    /// The page is asking something: no key or click is for the drawing.
    pub blocked: bool,
    pub may_save: bool,
    /// Save does something also when nothing changed (a new file without a name yet).
    pub unnamed: bool,
    pub saving: bool,
    pub save: String,
    pub close: String,
    pub save_picture: [String; 2],
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub dark: bool,
    pub grid: bool,
    /// Line up what's moved, sized and drawn with what's around it.
    pub snap: bool,
    /// Don't attach arrows to shapes.
    pub no_binding: bool,
    /// Don't draw them to the middles of sides.
    pub no_midpoints: bool,
    /// Leave out all but the tools.
    pub zen: bool,
    pub minimap: bool,
    /// Tools the toolbar leaves out.
    pub hidden_tools: Vec<Tool>,
    /// Leave out the instructions above the canvas.
    pub hide_hints: bool,
    /// Where the toolbar is.
    pub toolbar: Toolbar,
    /// Start with drawing tools staying active.
    pub keep_tool: bool,
    /// Whether the selection box and the lasso also take what they only touch.
    pub select_touched: bool,
    /// After how many seconds the laser's line is gone, unless it's as at first.
    pub laser_time: Option<f64>,
    /// And its colour.
    pub laser_color: Option<String>,
    /// Whether the panel at the side stays when there's a click outside of it.
    pub side_pinned: bool,
    /// The shortcuts that were changed.
    pub keys: Keys,
    /// The fonts that are first in the list, as drawings have them.
    pub favorite_fonts: Vec<serde_json::Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tool {
    Hand,
    Select,
    Rectangle,
    Diamond,
    Ellipse,
    Arrow,
    Line,
    Draw,
    Text,
    Image,
    Eraser,
    Frame,
    Note,
    Embed,
    /// Turns a freehand stroke into the shape it looks like.
    Sketch,
    Laser,
    /// The bucket.
    Fill,
    Lasso,
    /// Text to diagram. It asks for the text right away.
    Diagram,
}

impl Tool {
    /// The kind of element it draws by dragging a box or a line.
    pub fn kind(self) -> Option<Kind> {
        Some(match self {
            Tool::Rectangle => Kind::Rectangle,
            Tool::Diamond => Kind::Diamond,
            Tool::Ellipse => Kind::Ellipse,
            Tool::Arrow => Kind::Arrow,
            Tool::Line => Kind::Line,
            Tool::Draw => Kind::Freedraw,
            Tool::Text => Kind::Text,
            Tool::Frame => Kind::Frame,
            Tool::Note => Kind::StickyNote,
            Tool::Embed => Kind::Other("embeddable".into()),
            _ => return None,
        })
    }
}

/// Where the toolbar is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Toolbar {
    #[default]
    Left,
    Right,
    /// A bar over the canvas, as in the original.
    Top,
}

impl Preferences {
    pub fn laser_time(&self) -> f64 {
        self.laser_time.filter(|t| t.is_finite()).map_or(1.0, |t| t.clamp(0.5, 10.0))
    }

    pub fn laser_color(&self) -> &str {
        self.laser_color.as_deref().filter(|c| color::parse(c).is_some()).unwrap_or("#ff0000")
    }
}


pub struct App {
    pub ed: Editor,
    pub tool: Tool,
    /// The one before the hand or the eraser.
    previous: Tool,
    /// Keep the tool after drawing instead of going back to selecting.
    pub keep_tool: bool,
    pub canvas: Canvas,
    pub prefs: Preferences,
    /// The drawing can only be looked at.
    pub view: bool,
    /// Whether the person may change it at all: a viewer can't leave view mode.
    pub may_edit: bool,
    pub minimap: Minimap,
    pub dialog: Option<Dialog>,
    pub toast: Option<(String, f64)>,
    pub(crate) style_source: Option<(Arc<Element>, Option<Arc<Element>>)>,
    pub charts: ChartWindow,
    /// Where the buttons are that open and close the panel at the side.
    pub side_button: egui::Rect,
    /// Where that panel is, or would be.
    pub side_rect: egui::Rect,
    /// What's shown of the selected element's link.
    pub link_box: Option<LinkBox>,
    /// The types the selection can become, below it.
    pub switcher: Option<Switcher>,
    /// While a colour is picked from the canvas.
    pub picking: Option<Picking>,
    pub find: Find,
    pub numbers: Numbers,
    /// Names of what the command palette did last.
    pub recent_commands: Vec<String>,
    /// What was chosen there now.
    pub run_next: Option<Run>,
    /// Whether the panel with colours and fonts is there.
    pub properties_shown: bool,
    pub bar: Bar,
    pub out: Vec<Out>,
    /// The elements as they were when last found to be within what can be drawn.
    checked: Vec<Arc<Element>>,
    /// What a paste was too much of, to be said.
    refused: Option<limits::Over>,
}

impl App {
    pub fn with_scene(scene: Scene, may_edit: bool) -> Self {
        // what's there is shown in view, wherever it is
        let mut canvas = Canvas::default();
        if !scene.elements.is_empty() {
            canvas.fit_when_shown();
        }
        let checked = scene.elements.clone();
        App {
            checked,
            refused: None,
            ed: Editor::new(scene),
            tool: Tool::Select,
            previous: Tool::Select,
            keep_tool: false,
            canvas,
            prefs: Preferences::default(),
            view: !may_edit,
            may_edit,
            minimap: Minimap::default(),
            dialog: None,
            toast: None,
            style_source: None,
            charts: ChartWindow::default(),
            side_button: egui::Rect::NOTHING,
            side_rect: egui::Rect::NOTHING,
            link_box: None,
            switcher: None,
            picking: None,
            find: Find::default(),
            numbers: Numbers::default(),
            recent_commands: vec![],
            run_next: None,
            properties_shown: false,
            bar: Bar::default(),
            out: vec![],
        }
    }

    /// Takes back a change that left more than can be drawn (a paste, a number typed in), and says why.
    pub fn guard(&mut self, ctx: &Context) {
        if let Some(over) = self.refused.take() {
            self.say(ctx, over.said());
        }
        let now = self.ed.elements();
        if now.len() == self.checked.len() && now.iter().zip(&self.checked).all(|(a, b)| Arc::ptr_eq(a, b)) {
            return;
        }
        match limits::check(&self.ed.scene) {
            Ok(()) => self.checked = self.ed.elements().to_vec(),
            Err(over) => {
                self.canvas.cancel(&mut self.ed);
                self.ed.commit();
                self.ed.undo();
                self.checked = self.ed.elements().to_vec();
                self.say(ctx, over.said());
            }
        }
    }

    /// Whether a text from outside is too long to be measured and drawn.
    fn too_long(&mut self, s: &str) -> bool {
        let long = s.len() > limits::TEXT;
        if long {
            self.refused = Some(limits::Over::Text);
        }
        long
    }

    pub fn document_name(&self) -> String {
        self.bar.name.trim_end_matches(".excalidraw").to_string()
    }

    /// Nothing is kept: a person's choices last as long as the page.
    pub fn save_preferences(&self) {}

    pub fn say(&mut self, ctx: &Context, message: impl Into<String>) {
        self.toast = Some((message.into(), ctx.input(|i| i.time) + 4.0));
    }

    pub fn save(&mut self) {
        self.canvas.finish(&mut self.ed);
        self.ed.commit();
        if self.may_edit {
            self.out.push(Out::Save);
        }
    }

    /// The drawing, or what's selected of it, as a picture to keep.
    pub fn save_picture(&mut self, svg: bool) {
        self.canvas.finish(&mut self.ed);
        self.ed.commit();
        let (scene, s) = self.copy_scope();
        let bytes = match svg {
            true => export::svg(&scene.elements, &scene.files, scene.background(), &s, None).map(String::into_bytes),
            false => export::png(&scene.elements, &scene.files, scene.background(), &s),
        };
        match bytes {
            Ok(bytes) => {
                let (ending, mime) = if svg { ("svg", "image/svg+xml") } else { ("png", "image/png") };
                let name = format!("{}.{ending}", self.document_name());
                self.out.push(Out::Download { name, mime, bytes });
            }
            Err(e) => self.toast = Some((lang::visual(&e), self.canvas.time + 4.0)),
        }
    }

    /// What's selected, or else everything.
    fn copy_scope(&self) -> (Scene, ExportSettings) {
        let scene = if self.ed.selected.is_empty() { self.ed.scene.clone() } else { self.ed.selection_scene() };
        (scene, ExportSettings { dark: self.prefs.dark, ..Default::default() })
    }

    pub fn paste_from_clipboard(&mut self, plain: bool) {
        self.out.push(Out::Paste { plain });
    }

    /// Text that the page read from the clipboard.
    pub fn paste(&mut self, s: &str, plain: bool) {
        if self.view || s.is_empty() {
            return;
        }
        if plain {
            self.paste_plain(s, self.canvas.paste_position());
        } else {
            self.paste_text(s);
        }
    }

    /// A picture from the page: chosen, pasted or dropped.
    pub fn insert_picture(&mut self, ctx: &Context, mime: &str, bytes: &[u8]) {
        if !self.view {
            let at = self.canvas.paste_position();
            self.insert_image(ctx, mime, bytes, at);
        }
    }


    pub fn copy(&mut self, ctx: &Context) {
        if !self.ed.selected.is_empty() {
            ctx.copy_text(self.ed.selection_scene().to_clipboard());
        }
    }

    pub fn cut(&mut self, ctx: &Context) {
        self.copy(ctx);
        self.ed.delete_selected();
    }

    pub fn paste_text(&mut self, s: &str) {
        let at = self.canvas.paste_position();
        if let Ok(scene) = Scene::parse(s) {
            match limits::check(&scene) {
                Ok(()) => self.ed.paste(&scene, at),
                Err(over) => self.refused = Some(over),
            }
        } else if !self.too_long(s) && !self.offer_chart(s) {
            self.paste_plain(s, at);
        }
        self.tool = Tool::Select;
    }

    /// Pastes a text as one, whatever is in it.
    pub fn paste_plain(&mut self, s: &str, at: Pt) {
        if !s.trim().is_empty() && !self.too_long(s) {
            let mut e = self.ed.new_element(Kind::Text, at);
            let (font, size, lh) = (e.font(), e.size(), e.line_height());
            let s = s.trim_end().replace('\r', "");
            let (w, h) = text::measure(font, size, lh, &s);
            if w > 800.0 {
                e.auto_resize = Some(false);
                e.width = 800.0;
            }
            [e.x, e.y] = [at[0] - w.min(800.0) / 2.0, at[1] - h / 2.0];
            let id = self.ed.add(e);
            self.ed.edit(&id, |e| e.text_align = Some("left".into()));
            self.ed.set_text(&id, &s);
            self.ed.selected = [id].into();
        }
        self.tool = Tool::Select;
    }

    fn paste_image(&mut self, ctx: &Context, img: &egui::ColorImage) {
        let [w, h] = img.resolution();
        let raw: Vec<u8> = img.pixels().iter().flat_map(|p| p.to_srgba_unmultiplied()).collect();
        let mut png = std::io::Cursor::new(vec![]);
        let ok = image::RgbaImage::from_raw(w as u32, h as u32, raw)
            .is_some_and(|i| i.write_to(&mut png, image::ImageFormat::Png).is_ok());
        if ok {
            let at = self.canvas.paste_position();
            self.insert_image(ctx, "image/png", png.get_ref(), at);
        }
    }

    fn insert_image(&mut self, ctx: &Context, mime: &str, bytes: &[u8], at: Pt) {
        let file = FileData::from_bytes(mime, bytes);
        let files = Files::from([(file.id.clone(), Arc::new(file.clone()))]);
        // before anything is decoded
        let mut all = self.ed.scene.files.clone();
        all.extend(files.clone());
        let shown = self.ed.elements().iter().filter_map(|e| e.file_id.as_deref()).chain([file.id.as_str()]);
        if let Err(over) = limits::pictures(shown, &all) {
            return self.say(ctx, over.said());
        }
        match self.canvas.images.get(&file.id, &files) {
            Some(p) => {
                let size = (p.width() as f64, p.height() as f64);
                let max = self.canvas.view_bounds().width().min(self.canvas.view_bounds().height()) * 0.6;
                self.ed.add_image(file, size, at, max.max(50.0));
                self.tool = Tool::Select;
            }
            None => self.say(ctx, t("app.bad_image", "That image can't be read")),
        }
    }

    /// Only what's selected, or everything.
    pub fn scope_of(&self, selection: bool) -> Scene {
        if selection && !self.ed.selected.is_empty() { self.ed.selection_scene() } else { self.ed.scene.clone() }
    }

    pub fn copy_svg(&mut self, ctx: &Context) {
        let (scene, s) = self.copy_scope();
        match svg_of(&scene, &s) {
            Ok(svg) => {
                ctx.copy_text(svg);
                self.dialog = None;
                self.say(ctx, t("toast.copyToClipboard", "Copied to the clipboard as SVG"));
            }
            Err(e) => self.say(ctx, lang::visual(&e)),
        }
    }

    pub fn copy_png(&mut self, ctx: &Context) {
        let (scene, s) = self.copy_scope();
        match export::pixmap(&scene.elements, &scene.files, scene.background(), &s) {
            Ok(p) => {
                let size = [p.width() as usize, p.height() as usize];
                ctx.copy_image(egui::ColorImage::from_rgba_premultiplied(size, p.data()));
                self.dialog = None;
                self.say(ctx, t("toast.copyToClipboard", "Copied to the clipboard as an image"));
            }
            Err(e) => self.say(ctx, lang::visual(&e)),
        }
    }

    pub fn set_tool(&mut self, tool: Tool) {
        self.canvas.finish(&mut self.ed);
        if tool == Tool::Image {
            self.out.push(Out::PickImage);
            self.tool = Tool::Select;
            return;
        }
        // picking the hand or the eraser again goes back
        let toggles = matches!(tool, Tool::Hand | Tool::Eraser);
        if toggles && self.tool == tool {
            return self.back();
        }
        if tool != Tool::Select {
            self.ed.selected.clear();
            self.ed.open_group = None;
        }
        if toggles {
            self.previous = self.tool;
        }
        self.tool = tool;
    }

    /// From the hand or the eraser to the tool before it.
    fn back(&mut self) {
        self.tool = std::mem::replace(&mut self.previous, Tool::Select);
    }

    /// The bucket's colour.
    pub fn paint(&self) -> String {
        let c = &self.ed.style.background;
        if color::is_transparent(c) { color::BACKGROUND_PICKS[2].into() } else { c.clone() }
    }

    /// Goes on to the next arrow type, for arrows still to be drawn.
    fn cycle_arrows(&mut self) {
        // the last one may still be selected
        self.set_tool(Tool::Arrow);
        self.ed.style.arrow = match self.ed.style.arrow {
            ArrowType::Sharp => ArrowType::Round,
            ArrowType::Round => ArrowType::Elbow,
            ArrowType::Elbow => ArrowType::Sharp,
        };
    }

    fn cycle_paint(&mut self) {
        let picks = &color::BACKGROUND_PICKS[1..];
        let now = self.paint();
        let next = picks.iter().position(|c| *c == now).map_or(0, |i| (i + 1) % picks.len());
        self.ed.style.background = picks[next].into();
    }


    pub fn toggle_dark(&mut self) {
        self.prefs.dark = !self.prefs.dark;
        self.save_preferences();
    }

    pub fn toggle_grid(&mut self) {
        self.prefs.grid = !self.prefs.grid;
        self.prefs.snap = false;
        self.save_preferences();
    }

    /// It's one or the other.
    pub fn toggle_snap(&mut self) {
        self.prefs.snap = !self.prefs.snap;
        self.prefs.grid = false;
        self.save_preferences();
    }

    /// Turns one of the preferences around.
    pub fn switch(&mut self, which: impl Fn(&mut Preferences) -> &mut bool) {
        let on = which(&mut self.prefs);
        *on = !*on;
        self.save_preferences();
    }

    /// Whether something that's only on or off is on.
    pub fn is_on(&self, a: Action) -> bool {
        match a {
            Action::Grid => self.prefs.grid,
            Action::Snap => self.prefs.snap,
            Action::Binding => !self.prefs.no_binding,
            Action::Midpoints => !self.prefs.no_midpoints,
            Action::Zen => self.prefs.zen,
            Action::View => self.view,
            Action::Minimap => self.prefs.minimap,
            Action::Numbers => self.numbers.open,
            _ => false,
        }
    }

    pub fn copy_style(&mut self) {
        if let Some(e) = self.ed.selection().first() {
            let label = e.bound_text_id().and_then(|t| self.ed.get(t)).cloned();
            self.style_source = Some((e.clone(), label));
        }
    }

    pub fn paste_style(&mut self) {
        if let Some((e, label)) = self.style_source.clone() {
            self.ed.paste_style(&e, label.as_deref());
        }
    }

    pub fn fit(&mut self, selection: bool) {
        let bounds = if selection && !self.ed.selected.is_empty() {
            self.ed.bounds_of(&self.ed.selected)
        } else {
            let all = self.ed.elements().iter().fold(Bounds::EMPTY, |b, e| b.union(shape::scene_bounds(e)));
            (!all.is_empty()).then_some(all)
        };
        if let Some(b) = bounds {
            self.canvas.fit(b);
        }
    }

    fn shortcut(&mut self, ctx: &Context, key: Key, physical: Option<Key>, m: Modifiers) {
        let way = Way::of(key);
        if self.canvas.flow.is_some() && way.is_none() {
            if key == Key::Escape {
                self.canvas.cancel(&mut self.ed);
                return;
            }
            self.end_flowchart();
        }
        if key == Key::Escape && self.stop_picking() {
            return;
        }
        if let Some(a) = self.prefs.keys.find(key, physical, m) {
            return self.act(ctx, a);
        }
        if self.view {
            if key == Key::Escape {
                self.tool = Tool::Select;
            }
            return;
        }
        // these are always the same
        let shift = m.shift;
        if let Some(way) = way.filter(|_| !shift && self.canvas.flow.is_some() == self.canvas.busy()) {
            if m.command && !m.alt {
                return self.grow_flowchart(way);
            }
            if m.alt && !m.command && self.walk_flowchart(way) {
                return;
            }
        }
        if self.switcher.is_some() && matches!(key, Key::Escape | Key::Enter) && !m.command && !m.alt {
            self.switcher = None;
            return;
        }
        if matches!(key, Key::Escape | Key::Enter) && !m.command && !m.alt && !self.canvas.busy() {
            if self.cropping().is_some() {
                self.canvas.cropping = None;
                return;
            }
            if key == Key::Enter && self.single_image().is_some() {
                return self.start_cropping();
            }
        }
        if key == Key::Tab && !m.command && !m.alt && !self.canvas.busy() && self.tool == Tool::Select {
            // it's not for going from button to button then
            if self.switch_shape(shift) {
                ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            }
            return;
        }
        if m.command || m.alt && shift {
            return;
        }
        let step = if self.prefs.grid { crate::canvas::GRID } else if shift { 5.0 } else { 1.0 };
        match key {
            Key::Delete | Key::Backspace => {
                if !self.delete_points() {
                    self.ed.delete_selected();
                    self.tool = Tool::Select;
                }
            }
            Key::ArrowLeft => self.ed.nudge([-step, 0.0]),
            Key::ArrowRight => self.ed.nudge([step, 0.0]),
            Key::ArrowUp => self.ed.nudge([0.0, -step]),
            Key::ArrowDown => self.ed.nudge([0.0, step]),
            Key::Escape => {
                if matches!(self.canvas.gesture, Gesture::Points { .. }) {
                    self.finish_points();
                } else if self.line_editing().is_some() && !self.canvas.busy() {
                    self.canvas.line = None;
                } else if (self.side_is_loose() || self.shown_side() == Some(Side::Find)) && !self.canvas.busy() && !egui::Popup::is_any_open(ctx) {
                    self.open_side(None);
                } else if matches!(self.tool, Tool::Hand | Tool::Eraser) {
                    self.canvas.cancel(&mut self.ed);
                    self.back();
                } else if !self.canvas.cancel(&mut self.ed) && !self.ed.leave_group() {
                    self.ed.selected.clear();
                    self.tool = Tool::Select;
                }
            }
            Key::Enter => {
                if matches!(self.canvas.gesture, Gesture::Points { .. }) {
                    self.finish_points();
                } else if self.ed.selected.len() == 1 {
                    let id = self.ed.selected.iter().next().expect("one").clone();
                    match self.ed.get(&id).cloned() {
                        Some(e) if e.kind == Kind::Line => {
                            if self.line_editing().is_some() {
                                self.canvas.line = None;
                            } else {
                                self.edit_line(&id);
                            }
                        }
                        _ => self.canvas.retype(&mut self.ed, &id),
                    }
                }
            }
            _ => {}
        }
    }

    /// Does what a shortcut is for.
    pub fn act(&mut self, ctx: &Context, action: Action) {
        if self.view && !action.works_in_view_mode() {
            return;
        }
        self.keep_link();
        self.stop_picking();
        let placing = matches!(self.canvas.gesture, Gesture::Points { .. });
        match action {
            // the line comes first
            Action::Tool(_) | Action::KeepTool if placing => {}
            // the same tool again
            Action::Tool(Tool::Arrow) if self.tool == Tool::Arrow && !self.canvas.busy() => self.cycle_arrows(),
            Action::Tool(Tool::Fill) if self.tool == Tool::Fill => self.cycle_paint(),
            Action::Tool(t) => self.set_tool(t),
            Action::KeepTool => self.keep_tool = !self.keep_tool,
            Action::ZoomIn => self.canvas.zoom_step(1),
            Action::ZoomOut => self.canvas.zoom_step(-1),
            Action::ResetZoom => self.canvas.zoom_to(1.0),
            Action::Fit => self.fit(false),
            Action::FitSelection => self.fit(true),
            Action::Grid => self.toggle_grid(),
            Action::Snap => self.toggle_snap(),
            Action::Binding => self.switch(|p| &mut p.no_binding),
            Action::Midpoints => self.switch(|p| &mut p.no_midpoints),
            Action::Zen => self.switch(|p| &mut p.zen),
            Action::View if self.may_edit => self.toggle_view(),
            Action::View => {}
            Action::Minimap => self.switch(|p| &mut p.minimap),
            Action::CopyPng => self.copy_png(ctx),
            Action::CopySvg => self.copy_svg(ctx),
            Action::Dark => self.toggle_dark(),
            Action::Save | Action::SaveAs => self.save(),
            Action::Close => self.out.push(Out::Close),
            // one drawing at a time, and the page's own settings
            Action::Preferences | Action::Shortcuts | Action::New | Action::Open | Action::NextTab | Action::PreviousTab => {}
            Action::Export => self.save_picture(false),
            Action::Present | Action::Slides | Action::Library => {}
            Action::Find if self.prefs.zen => {}
            Action::Find => self.open_find(),
            Action::InsertChart => self.open_charts(),
            Action::Numbers => self.numbers.open = !self.numbers.open,
            Action::Palette => self.open_commands(),
            Action::Page(x, y) => {
                let size = self.canvas.rect.size() / self.canvas.zoom as f32;
                self.canvas.move_by([x as f64 * size.x as f64, y as f64 * size.y as f64]);
            }
            Action::Colors(stroke) => self.open_style(ctx, if stroke { "stroke" } else { "background" }),
            Action::Fonts => self.open_style(ctx, "font"),
            Action::PastePlain => self.paste_from_clipboard(true),
            Action::SmallerText => self.scale_text(1.0 / 1.1),
            Action::BiggerText => self.scale_text(1.1),
            Action::Wrap => self.ed.toggle_wrap(),
            Action::AutoSize => {
                let writing = self.canvas.editing.as_ref().map(|t| t.id.clone());
                self.ed.toggle_auto_size(writing.as_deref());
            }
            Action::Distribute(across) => self.ed.distribute(across),
            Action::Pick(stroke) => self.start_picking(stroke),
            Action::Undo => self.undo(),
            Action::Redo => self.redo(),
            Action::SelectAll => {
                self.set_tool(Tool::Select);
                self.ed.select_all();
            }
            Action::ClearCanvas => {
                self.canvas.finish(&mut self.ed);
                self.ed.commit();
                self.dialog = Some(Dialog::ClearCanvas);
            }
            Action::CopyStyle => self.copy_style(),
            Action::PasteStyle => self.paste_style(),
            Action::Duplicate => self.ed.duplicate([10.0, 10.0]),
            Action::Group => self.ed.group_selected(),
            Action::Ungroup => self.ed.ungroup(),
            Action::Link => self.write_link(),
            Action::EditLine => self.toggle_line_editing(),
            Action::Order(o) => self.ed.reorder(o),
            Action::Align(a) => self.ed.align(a),
            Action::FlipX => self.ed.flip(true),
            Action::FlipY => self.ed.flip(false),
            Action::Lock => {
                let ids = self.ed.selected.clone();
                self.ed.set_locked(&ids, true);
            }
        }
    }

    /// Opens colours or fonts, if they're there to choose from.
    fn open_style(&mut self, ctx: &Context, what: &'static str) {
        if self.properties_shown && !self.canvas.busy() {
            ctx.data_mut(|d| d.insert_temp(egui::Id::unique("open style"), what));
        }
    }

    pub fn undo(&mut self) {
        if !self.canvas.cancel(&mut self.ed) {
            self.ed.undo();
        }
    }

    pub fn redo(&mut self) {
        if !self.canvas.busy() {
            self.ed.redo();
        }
    }

    /// Goes back to selecting after something was drawn.
    /// Completes a line placed point by point. It's selected even if the tool is kept.
    pub fn finish_points(&mut self) {
        self.canvas.finish(&mut self.ed);
        let line = self.ed.selected.clone();
        self.tool_done();
        self.ed.selected = line;
    }

    pub fn tool_done(&mut self) {
        let stays = matches!(
            self.tool,
            Tool::Draw | Tool::Eraser | Tool::Hand | Tool::Sketch | Tool::Laser | Tool::Fill | Tool::Lasso
        );
        if self.tool != Tool::Select && (self.keep_tool || stays) {
            self.ed.selected.clear();
        } else {
            self.tool = Tool::Select;
        }
    }

    pub(crate) fn keyboard(&mut self, ctx: &Context) {
        let events = ctx.input(|i| i.events.clone());
        let typing = ctx.egui_wants_keyboard_input() || self.canvas.editing.is_some() || self.writes_link();
        if typing {
            // it's for links, and in a text it'd delete the rest of the line
            let k = |e: &egui::Event| matches!(e, egui::Event::Key { key: Key::K, modifiers: m, .. } if m.command);
            ctx.input_mut(|i| i.events.retain(|e| !k(e)));
        }
        for e in events {
            if let egui::Event::Key { key, physical_key, pressed: true, modifiers: m, .. } = &e
                && typing
                && let Some(a) = self.prefs.keys.find(*key, *physical_key, *m)
                && a.works_while_typing()
                && self.prefs.keys.get(a).is_some_and(Combo::is_free_while_typing)
            {
                self.act(ctx, a);
                continue;
            }
            if let egui::Event::Key { key, physical_key, pressed: true, modifiers: m, .. } = &e
                && self.canvas.editing.is_some()
                && self.dialog.is_none()
                && let Some(a) = self.prefs.keys.find(*key, *physical_key, *m).filter(|a| a.changes_text())
                && (m.command || m.alt)
            {
                self.act(ctx, a);
                continue;
            }
            if typing {
                continue;
            }
            match e {
                egui::Event::Copy => self.copy(ctx),
                egui::Event::Cut | egui::Event::Paste(_) | egui::Event::PasteImage(_) if self.view => {}
                egui::Event::Cut => self.cut(ctx),
                egui::Event::Paste(s) => {
                    let m = ctx.input(|i| i.modifiers);
                    if m.shift && self.prefs.keys.find(Key::V, None, m) == Some(Action::PastePlain) {
                        self.paste_plain(&s, self.canvas.paste_position());
                        self.tool = Tool::Select;
                    } else {
                        self.paste_text(&s);
                    }
                }
                egui::Event::PasteImage(i) => self.paste_image(ctx, &i),
                // it only closes the menu or the colours then
                egui::Event::Key { key: Key::Escape, .. } if egui::Popup::is_any_open(ctx) => {}
                egui::Event::Key { key, physical_key, pressed: true, modifiers, .. } => {
                    self.shortcut(ctx, key, physical_key, modifiers)
                }
                _ => {}
            }
        }
    }

    pub fn set_arrows(&mut self, t: ArrowType) {
        self.ed.style.arrow = t;
        self.ed.restyle(|e| {
            if e.kind == Kind::Arrow {
                set_arrow_type(e, t);
            }
        });
        // the new form has to start and stop at the shapes again
        for id in self.ed.selected.clone() {
            self.ed.update_arrow(&id);
        }
    }
}

fn svg_of(scene: &Scene, s: &ExportSettings) -> Result<String, String> {
    let drawing = s.drawing.then(|| scene.to_file());
    export::svg(&scene.elements, &scene.files, scene.background(), s, drawing.as_deref())
}

/// Files can come from anywhere: only ever open web pages.
pub fn is_web(link: &str) -> bool {
    link.starts_with("https://") || link.starts_with("http://")
}

/// The computer that a web address leads to, without the port. A name with other signs than
/// these isn't one.
pub fn web_host(link: &str) -> Option<&str> {
    let host = link.split_once("://")?.1.split(['/', '?', '#']).next()?.rsplit('@').next()?;
    let name = if host.starts_with('[') { host.split_inclusive(']').next()? } else { host.split(':').next()? };
    let fits = |c: char| c.is_alphanumeric() || "-._[:]%".contains(c) || !c.is_ascii() && !c.is_whitespace() && !c.is_control();
    Some(name).filter(|n| !n.is_empty() && n.chars().all(fits))
}

/// A web address as typed, completed. Anything else gives nothing.
pub fn web_address(s: &str) -> Option<String> {
    let s = s.trim();
    let full = match s.split_once("://") {
        Some((way, rest)) => format!("{}://{rest}", way.to_ascii_lowercase()),
        None => format!("https://{s}"),
    };
    let name = web_host(&full)?;
    let known = name == "localhost" || (name.contains('.') && !name.starts_with('.') && !name.ends_with('.'));
    (is_web(&full) && known && !full.contains(char::is_whitespace)).then_some(full)
}

/// Keeps the raster module's context in one place.
pub fn context<'a>(ed: &'a Editor, images: &'a raster::Images, dark: bool) -> raster::Context<'a> {
    raster::Context { dark, canvas: ed.scene.background(), files: &ed.scene.files, images }
}
