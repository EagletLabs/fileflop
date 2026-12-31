//! The drawing editor of Excalidraw RS, for Fileflop's page. See `UPSTREAM.md` for where it comes from.
//!
//! The page makes a [`Drawing`] from the text of a `.excalidraw` file, shows it over all of its window each
//! frame, and does what comes back in [`Out`]: saving, closing, choosing a picture, reading the clipboard,
//! keeping a download. The editor itself reads and writes nothing and reaches nothing.

// (Kept close to where it comes from, so an update is a small difference: some of it isn't used here.)
#![allow(dead_code, unused_imports)]

mod app;
mod canvas;
mod chart;
mod chart_window;
mod color;
mod commands;
mod convert;
mod crop;
mod editor;
mod elbow;
mod embed;
mod export;
mod fill;
mod find;
mod flowchart;
mod fonts;
mod freehand;
mod geom;
mod hyperlink;
mod icons;
mod keys;
mod lang;
mod limits;
mod minimap;
mod model;
mod note;
mod numbers;
mod pick;
mod pie;
mod present;
mod raster;
mod recognize;
mod rough;
mod shape;
mod sheets;
mod side;
mod snapping;
mod text;
mod trail;
mod typing;
mod ui;

#[cfg(test)]
mod tests;

pub use app::{Bar, Out};

use egui::{Color32, Context, CornerRadius, FontFamily, Stroke, Ui};
use std::sync::Arc;

/// The text of a drawing with nothing on it, as a new file holds it.
pub const EMPTY: &str = r##"{
  "type": "excalidraw",
  "version": 2,
  "source": "fileflop",
  "elements": [],
  "appState": {
    "viewBackgroundColor": "#ffffff"
  },
  "files": {}
}
"##;

/// The page's colours, for the editor's panels and buttons.
#[derive(Clone, Copy, PartialEq)]
pub struct Colors {
    pub dark: bool,
    pub panel: Color32,
    pub text: Color32,
    pub subtle: Color32,
    pub hover: Color32,
    pub border: Color32,
    pub accent: Color32,
}

/// Why the text of a file can't be edited as a drawing.
#[derive(Debug)]
pub struct NotOpened(pub String);

/// An open drawing.
pub struct Drawing {
    app: app::App,
    /// What the save that's under way writes.
    writing: Option<(editor::Snapshot, String)>,
    fonts_asked: bool,
    /// Some of the file isn't understood here: saving would lose it, so it can only be looked at.
    partial: bool,
}

/// Elements of the file that are to be shown, whatever their kind.
fn elements_in(text: &str) -> usize {
    let v: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_default();
    v["elements"].as_array().map_or(0, |all| all.iter().filter(|e| e["isDeleted"] != true).count())
}

/// Whether a picture that is shown has an entry in the file that can't be read, and so wouldn't be saved.
fn pictures_lost(text: &str, scene: &model::Scene) -> bool {
    let v: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_default();
    scene.elements.iter().filter_map(|e| e.file_id.as_deref()).any(|id| v["files"].get(id).is_some() && !scene.files.contains_key(id))
}

impl Drawing {
    /// `text` is the file's; an empty one is a new drawing. `may_edit`: else it can only be looked at.
    pub fn open(text: &str, may_edit: bool) -> Result<Drawing, NotOpened> {
        let text = if text.trim().is_empty() { EMPTY } else { text };
        let scene = model::Scene::parse(text).map_err(NotOpened)?;
        if let Err(over) = limits::check(&scene) {
            return Err(NotOpened(format!("{} {}", lang::plain("app.not_drawn", "This drawing has more than the editor can draw, so it isn't opened."), over.said())));
        }
        let found = elements_in(text);
        let lost_picture = pictures_lost(text, &scene);
        let app = app::App::with_scene(scene, may_edit);
        // (Two elements of one id, or a kind this editor doesn't know, would be gone from the file.)
        let partial = app.ed.elements().len() < found || lost_picture;
        let mut drawing = Drawing { app, writing: None, fonts_asked: false, partial };
        if partial {
            drawing.app.may_edit = false;
            drawing.app.view = true;
        }
        Ok(drawing)
    }

    /// Whether parts of the file aren't understood here, so it is only looked at.
    pub fn is_partial(&self) -> bool {
        self.partial
    }

    pub fn may_edit(&self) -> bool {
        self.app.may_edit
    }

    /// Whether there are changes that aren't saved.
    pub fn is_changed(&self) -> bool {
        self.app.may_edit && (self.app.ed.is_dirty() || self.app.canvas.editing.is_some() && self.app.ed.can_undo())
    }

    /// The file as it is to be saved now. Call [`Drawing::saved`] once it is.
    pub fn save(&mut self) -> String {
        self.app.canvas.finish(&mut self.app.ed);
        self.app.ed.commit();
        self.writing = Some(self.app.ed.snapshot_for_save());
        self.app.ed.scene.to_file()
    }

    /// What [`Drawing::save`] gave has arrived. What was changed since still counts as not saved.
    pub fn saved(&mut self) {
        if let Some(w) = self.writing.take() {
            self.app.ed.mark_saved_as(w);
        }
    }

    pub fn set_bar(&mut self, bar: Bar) {
        self.app.bar = bar;
    }

    /// `code` is one of the page's languages: "en", "nl", "de", "fr", "es".
    pub fn set_language(code: &str) {
        lang::set(match code {
            "nl" => "nl-NL",
            "de" => "de-DE",
            "fr" => "fr-FR",
            "es" => "es-ES",
            _ => "en",
        });
    }

    /// A short message at the bottom.
    pub fn say(&mut self, ctx: &Context, message: &str) {
        self.app.say(ctx, message.to_string());
    }

    /// Text the page read from the clipboard.
    pub fn paste(&mut self, text: &str, plain: bool) {
        self.app.paste(text, plain);
    }

    /// A picture the page chose or caught.
    pub fn insert_picture(&mut self, ctx: &Context, mime: &str, bytes: &[u8]) {
        self.app.insert_picture(ctx, mime, bytes);
    }

    /// Whether a question of the editor's is open, or words are being written: Esc is for that.
    pub fn is_busy(&self) -> bool {
        self.app.dialog.is_some() || self.app.canvas.editing.is_some() || self.app.canvas.busy()
    }

    /// Draws the editor over the whole window, `ui` being its central panel, and says what the page is to do.
    pub fn show(&mut self, ui: &mut Ui, colors: Colors) -> Vec<Out> {
        let ctx = ui.ctx().clone();
        // The drawing's fonts are there from the next frame on; nothing may ask for them before that.
        if !add_fonts(&ctx, &mut self.fonts_asked) {
            ui.spinner();
            ctx.request_repaint();
            return vec![];
        }
        let before = ctx.global_style();
        let keys_zoom = ctx.options(|o| o.zoom_with_keyboard);
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        apply(&ctx, &colors);
        ui.set_style(ctx.global_style());

        let app = &mut self.app;
        app.prefs.dark = colors.dark;
        // a small window has the tools over the canvas, where they take less of its width
        app.prefs.toolbar = if ctx.content_rect().width() < 720.0 { app::Toolbar::Top } else { app::Toolbar::Left };
        // While the page asks something, the drawing hears no key, text or click.
        let held = app.bar.blocked.then(|| ctx.input_mut(|i| {
            let all = i.events.clone();
            i.events.retain(|e| matches!(e, egui::Event::WindowFocused(_) | egui::Event::PointerMoved(_) | egui::Event::PointerGone));
            all
        }));
        if app.dialog.is_none() {
            app.keyboard(&ctx);
            app.guard(&ctx);
            if !ctx.input(|i| i.modifiers.command) {
                app.end_flowchart();
            }
        }
        app.show_canvas(ui);
        app.show_panels(&ctx);
        // whatever changed since the last quiet moment is one step to undo
        if !ctx.input(|i| i.pointer.any_down()) && !app.canvas.busy() {
            app.ed.commit();
            app.guard(&ctx);
        }
        // the page's question is drawn after this, and is to hear them
        if let Some(all) = held {
            ctx.input_mut(|i| i.events = all);
        }
        ctx.set_global_style(before);
        ctx.options_mut(|o| o.zoom_with_keyboard = keys_zoom);
        std::mem::take(&mut app.out)
    }
}

pub use text::{give as give_font, missing as missing_fonts, FILES as FONT_FILES};

/// Adds the drawing fonts beside the page's own, once. Says whether they can be used now.
fn add_fonts(ctx: &Context, asked: &mut bool) -> bool {
    let name = |id: i64| FontFamily::Name(id.to_string().into());
    if ctx.fonts(|f| text::FONTS.iter().all(|(id, _)| f.definitions().families.contains_key(&name(*id)))) {
        return true;
    }
    if std::mem::replace(asked, true) {
        return false;
    }
    let mut all = ctx.fonts(|f| f.definitions().clone());
    let mut fallback = all.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    all.font_data.insert("draw-emoji".into(), Arc::new(egui::FontData::from_static(text::emoji())));
    fallback.push("draw-emoji".into());
    for (id, _) in text::FONTS {
        let mut names = vec![];
        for (i, (bytes, _)) in text::family_files(id).into_iter().enumerate() {
            let name = format!("draw-{id}-{i}");
            all.font_data.insert(name.clone(), Arc::new(egui::FontData::from_static(bytes)));
            names.push(name);
        }
        names.extend(fallback.clone());
        all.families.insert(name(id), names);
    }
    ctx.set_fonts(all);
    false
}

/// The editor's look in the page's colours.
fn apply(ctx: &Context, c: &Colors) {
    ui::ACCENT.set(c.accent);
    let theme = if c.dark { egui::Theme::Dark } else { egui::Theme::Light };
    let mut style = (*ctx.style_of(theme)).clone();
    let mut v = if c.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    v.panel_fill = c.panel;
    v.window_fill = c.panel;
    v.window_stroke = Stroke::new(1.0, c.border);
    v.window_corner_radius = CornerRadius::same(8);
    v.menu_corner_radius = CornerRadius::same(8);
    v.override_text_color = Some(c.text);
    v.selection.bg_fill = c.accent.gamma_multiply(0.35);
    v.selection.stroke = Stroke::new(1.0, c.accent);
    v.text_edit_bg_color = Some(c.subtle);
    v.widgets.inactive.weak_bg_fill = c.subtle;
    v.widgets.inactive.bg_fill = c.subtle;
    v.widgets.hovered.weak_bg_fill = c.hover;
    v.widgets.hovered.bg_fill = c.hover;
    v.widgets.hovered.bg_stroke = Stroke::NONE;
    v.widgets.active.weak_bg_fill = c.hover;
    v.widgets.active.bg_fill = c.hover;
    v.widgets.open.weak_bg_fill = c.hover;
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = CornerRadius::same(6);
        w.expansion = 0.0;
    }
    style.visuals = v;
    ctx.set_global_style(style);
}
