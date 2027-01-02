//! The page's drawing editor for `.excalidraw` files: the editor of `crates/draw` over the whole window, the file
//! opened and saved through the same requests as a text file (the server checks who may, and refuses a file that
//! changed since it was opened; overwriting it then asks first, as closing with changes that aren't saved does).
//! Someone who may not save can look, pan and zoom, but not change.

use crate::app::{FileflopApp, Place};
use crate::icons::Icon;
use crate::lang::{t, tf};
use crate::model::{self, Entry};
use crate::net;
use crate::theme::{self, display, font};
use crate::widgets::*;
use eframe::egui::{self, Align, CornerRadius, Layout, Margin, RichText, Stroke, Ui};
use fileflop_draw::{Bar, Colors, Drawing, Out};
use fileflop_shared::api::{is_drawing, SaveConflict, TextSave, TextSaved, TextToEdit, DRAWING_EDIT_MOST};

/// A question the drawing editor is asking.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// Closing with changes that aren't saved.
    Close,
    /// Saving over a file that changed since it was opened.
    Overwrite,
    /// Reading the file again, losing the changes.
    Reload,
    /// The save was refused: someone else's came first.
    Conflict,
}

thread_local! {
    /// The drawing fonts being fetched now.
    static FONTS_COMING: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The drawing fonts aren't built into the page: the server has them beside it, and they're fetched when the first
/// drawing is opened.
fn fetch_fonts(ctx: &egui::Context) {
    if FONTS_COMING.get() > 0 {
        return;
    }
    for name in fileflop_draw::missing_fonts() {
        FONTS_COMING.set(FONTS_COMING.get() + 1);
        let ctx = ctx.clone();
        net::spawn(async move {
            if let Ok((200, _, bytes)) = net::fetch_picture(&format!("/{name}")).await {
                fileflop_draw::give_font(name, bytes);
            }
            FONTS_COMING.set(FONTS_COMING.get() - 1);
            ctx.request_repaint();
        });
    }
}

pub struct DrawEditor {
    pub entry: Entry,
    /// A new file not saved yet (drafts.rs).
    pub draft: Option<crate::drafts::InDraft>,
    /// The place and path the server knows the file by.
    pub root: String,
    pub path: String,
    pub loading: bool,
    /// Why it couldn't be opened.
    pub failed: Option<String>,
    pub drawing: Option<Drawing>,
    /// What the server sent, until the fonts have come too.
    file: Option<TextToEdit>,
    pub stamp: String,
    pub may_save: bool,
    pub saving: bool,
    /// Saved at least once: the preview behind it is read again when it closes.
    pub saved_once: bool,
    /// The last save was refused.
    pub conflict: Option<SaveConflict>,
    pub ask: Option<Ask>,
    /// The last thing that went wrong, shown in the bar.
    pub problem: Option<String>,
}

impl DrawEditor {
    pub fn changed(&self) -> bool {
        self.drawing.as_ref().is_some_and(Drawing::is_changed)
    }
}

impl FileflopApp {
    /// Whether a look at this file is its drawing editor (which only shows it to someone who may not save).
    pub fn draws(&self, e: &Entry) -> bool {
        !e.is_dir
            && is_drawing(&e.name)
            && !matches!(self.place, Place::Trash | Place::Remote | Place::Shared)
            && !self.real_place_of(&e.path).is_some_and(|(root, _)| root.starts_with(fileflop_shared::collections::ROOT_MARK))
    }

    pub fn open_drawing(&mut self, e: &Entry) {
        if e.size > DRAWING_EDIT_MOST {
            self.oops(tf("\"{name}\" is too big to edit here: at most {size}. You can still look at it and download it.", &[("name", &e.name), ("size", &model::human_size(DRAWING_EDIT_MOST))]));
            return;
        }
        let (root, path) = self.real_place_of(&e.path).unwrap_or_else(|| (self.root_id(), e.path.to_string_lossy().to_string()));
        self.draw_with(e.clone(), root, path, None);
    }

    /// The editor on a draft (drafts.rs).
    pub(crate) fn draw_draft(&mut self, entry: Entry, path: String, draft: crate::drafts::InDraft) {
        self.draw_with(entry, String::new(), path, Some(draft));
    }

    fn draw_with(&mut self, entry: Entry, root: String, path: String, draft: Option<crate::drafts::InDraft>) {
        self.draw_editor = Some(DrawEditor {
            entry,
            draft,
            root,
            path,
            loading: true,
            failed: None,
            drawing: None,
            file: None,
            stamp: String::new(),
            may_save: false,
            saving: false,
            saved_once: false,
            conflict: None,
            ask: None,
            problem: None,
        });
        self.drawing_load();
    }

    /// Reads the file (again) from the server.
    fn drawing_load(&mut self) {
        let Some(ed) = self.draw_editor.as_mut() else { return };
        ed.loading = true;
        let (root, path) = (ed.root.clone(), ed.path.clone());
        if let Some(id) = ed.draft.as_ref().map(|d| d.id.clone()) {
            let url = net::url("/api/draft/file", &[("id", &id)]);
            self.send_raw("GET", url, net::Body::Empty, move |app, r| {
                let Some(ed) = app.draw_editor.as_mut().filter(|ed| ed.path == path) else { return };
                match r {
                    Ok(bytes) => ed.file = Some(TextToEdit { text: String::from_utf8_lossy(&bytes).to_string(), stamp: String::new(), may_save: true, why: String::new() }),
                    Err(e) => {
                        ed.loading = false;
                        ed.failed = Some(e);
                    }
                }
            });
            fetch_fonts(&self.ctx);
            return;
        }
        self.get(net::url("/api/text/open", &[("root", &root), ("path", &path)]), move |app, r: Result<TextToEdit, String>| {
            let Some(ed) = app.draw_editor.as_mut().filter(|ed| ed.path == path && ed.root == root) else { return };
            match r {
                Ok(file) => ed.file = Some(file),
                Err(e) => {
                    ed.loading = false;
                    ed.drawing = None;
                    ed.failed = Some(e);
                }
            }
        });
        fetch_fonts(&self.ctx);
    }

    /// Makes the drawing once the file and the fonts are both here.
    fn drawing_arrived(&mut self) {
        let Some(ed) = self.draw_editor.as_mut() else { return };
        if ed.file.is_none() {
            return;
        }
        // (Why it can't be opened is said in the person's language.)
        Drawing::set_language(fileflop_shared::words::lang());
        let ready = fileflop_draw::missing_fonts().is_empty();
        if !ready && FONTS_COMING.get() > 0 {
            return;
        }
        let Some(file) = ed.file.take() else { return };
        ed.loading = false;
        let opened = if ready { Drawing::open(&file.text, file.may_save).map_err(|e| e.0) } else { Err(t("The drawing fonts couldn't be loaded. Close and try again.").to_string()) };
        match opened {
            Ok(d) => {
                ed.may_save = d.may_edit();
                ed.stamp = file.stamp;
                ed.problem = d.is_partial().then(|| t("Parts of this drawing aren't understood here, so it can only be looked at.").to_string());
                ed.drawing = Some(d);
                ed.conflict = None;
                ed.failed = None;
            }
            Err(e) => {
                ed.drawing = None;
                ed.failed = Some(e);
            }
        }
    }

    fn drawing_save(&mut self, overwrite: bool) {
        let Some(ed) = self.draw_editor.as_mut() else { return };
        if ed.saving || !ed.may_save || ed.loading {
            return;
        }
        if ed.draft.is_some() {
            return self.save_draft_as(false);
        }
        let Some(drawing) = ed.drawing.as_mut() else { return };
        let text = drawing.save();
        ed.saving = true;
        ed.problem = None;
        let body = TextSave { root: ed.root.clone(), path: ed.path.clone(), text, stamp: ed.stamp.clone(), overwrite };
        let path = ed.path.clone();
        self.post("/api/text/save", &body, move |app, r: Result<TextSaved, String>| {
            let Some(ed) = app.draw_editor.as_mut().filter(|ed| ed.path == path) else { return };
            ed.saving = false;
            match r {
                Ok(s) => {
                    ed.stamp = s.stamp;
                    if let Some(d) = ed.drawing.as_mut() {
                        d.saved();
                    }
                    ed.saved_once = true;
                    ed.conflict = None;
                    // (Closing was waiting for this save.)
                    if ed.ask == Some(Ask::Close) && !ed.changed() {
                        ed.ask = None;
                        app.drawing_closed();
                    }
                    app.reload();
                }
                Err(e) => {
                    if ed.ask == Some(Ask::Close) {
                        ed.ask = None;
                    }
                    match serde_json::from_str::<SaveConflict>(&e) {
                        Ok(c) => {
                            ed.conflict = Some(c);
                            ed.ask = Some(Ask::Conflict);
                        }
                        Err(_) => ed.problem = Some(e),
                    }
                }
            }
        });
    }

    /// Closing: asks first when there are changes that aren't saved.
    pub fn close_drawing(&mut self) {
        let Some(ed) = self.draw_editor.as_mut() else { return };
        if ed.draft.is_some() && ed.failed.is_none() {
            return self.close_draft();
        }
        if ed.changed() {
            ed.ask = Some(Ask::Close);
        } else {
            self.drawing_closed();
        }
    }

    /// The editor is gone; the preview behind it shows the file as it is now.
    fn drawing_closed(&mut self) {
        let Some(ed) = self.draw_editor.take() else { return };
        net::unsaved_asks(false);
        if ed.saved_once {
            if let Some(v) = self.viewer.as_ref().filter(|v| v.entry.path == ed.entry.path) {
                let e = v.entry.clone();
                self.open_viewer(e);
            }
        }
    }

    /// A picture chosen, pasted or dropped, into the drawing.
    pub fn drawing_picture(&mut self, mime: &str, bytes: &[u8]) {
        let ctx = self.ctx.clone();
        let Some(ed) = self.draw_editor.as_mut() else { return };
        // (The picture goes into the file, as base64, which is a third bigger.)
        if bytes.len() as u64 > DRAWING_EDIT_MOST / 2 {
            ed.problem = Some(tf("That picture is too big for a drawing: at most {size}.", &[("size", &model::human_size(DRAWING_EDIT_MOST / 2))]));
        } else if let Some(d) = ed.drawing.as_mut() {
            d.insert_picture(&ctx, mime, bytes);
        }
        ctx.request_repaint();
    }

    pub fn draw_editor_ui(&mut self, ui: &mut Ui) {
        self.drawing_arrived();
        let pal = self.pal;
        let ctx = ui.ctx().clone();
        let others = self.draw_editor.as_ref().map(|ed| (ed.root.clone(), ed.path.clone())).and_then(|(root, path)| crate::opens::editing_too(&self.others_in(&root, &path)));
        let Some(mut ed) = self.draw_editor.take() else { return };
        net::unsaved_asks(ed.changed());
        let drafted = ed.draft.as_ref().map(|d| (d.state(ed.changed()), d.not_kept.is_some()));
        let asked_elsewhere = self.dialog.is_some();

        let changed = ed.changed();
        let (state, bad) = match (&ed.problem, &ed.conflict) {
            (Some(p), _) => (p.clone(), true),
            (None, Some(c)) => (c.text.clone(), true),
            _ if ed.saving => (t("Saving…").to_string(), false),
            _ if drafted.is_some() => drafted.clone().unwrap_or_default(),
            _ if changed => (t("Not saved").to_string(), false),
            _ if !ed.may_save && !ed.loading && ed.failed.is_none() => (t("Can view").to_string(), false),
            _ => (String::new(), false),
        };
        let site = self.site_looks().name.clone();
        let back = t("Back to Fileflop").replace("Fileflop", &site);
        let home = (self.logo.id(), site, back);
        let mut outs = vec![];
        let mut go_home = false;
        if let Some(d) = ed.drawing.as_mut() {
            Drawing::set_language(fileflop_shared::words::lang());
            d.set_bar(Bar {
                home: Some(home),
                name: ed.entry.name.clone(),
                state,
                state_bad: bad,
                others: others.unwrap_or_default(),
                blocked: ed.ask.is_some() || asked_elsewhere,
                may_save: ed.may_save,
                unnamed: ed.draft.is_some(),
                saving: ed.saving,
                save: t("Save").to_string(),
                close: t("Close").to_string(),
                save_picture: [t("Save as PNG picture").to_string(), t("Save as SVG picture").to_string()],
            });
            let colors = Colors { dark: pal.dark, panel: pal.card, text: pal.text, subtle: pal.raised, hover: pal.hover, border: pal.border, accent: pal.accent };
            outs = d.show(ui, colors);
        }
        let (mut close, mut reload, mut overwrite) = (false, false, false);
        if ed.drawing.is_none() {
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                if icon_button(ui, Icon::Left, t("Close"), &pal, false, true).clicked() {
                    close = true;
                }
                ui.label(RichText::new(&ed.entry.name).font(font(16.0)).color(pal.text));
            });
            ui.add_space(24.0);
            ui.vertical_centered(|ui| match &ed.failed {
                None => {
                    ui.spinner();
                }
                Some(why) => {
                    ui.label(RichText::new(t("This drawing can't be opened")).font(display(18.0)).color(pal.text));
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(why).font(font(13.5)).color(pal.subtle)).wrap());
                }
            });
        }

        let mut answer: Option<&str> = None;
        if let Some(ask) = ed.ask {
            let refused = ed.conflict.as_ref().map_or("", |c| c.text.as_str());
            answer = drawing_question(&ctx, ask, &ed.entry.name, refused, ed.may_save, &pal);
        }
        if let Some(a) = answer {
            // (Saving before closing keeps the question until the save is done.)
            if a != "save" {
                ed.ask = match a {
                    "ask-overwrite" => Some(Ask::Overwrite),
                    "ask-reload" => Some(Ask::Reload),
                    _ => None,
                };
            }
        }
        self.draw_editor = Some(ed);
        match answer {
            Some("save") => self.drawing_save(false),
            Some("overwrite") => overwrite = true,
            Some("reload") => reload = true,
            Some("drop") => self.drawing_closed(),
            _ => {}
        }
        if overwrite {
            self.drawing_save(true);
        }
        if reload {
            self.drawing_load();
        }
        for out in outs {
            match out {
                Out::Save => self.drawing_save(false),
                Out::Close => close = true,
                Out::Home => go_home = true,
                Out::PickImage => {
                    let later = self.later();
                    net::pick_picture(move |mime, bytes| later(Box::new(move |app: &mut FileflopApp| app.drawing_picture(&mime, &bytes))));
                }
                Out::Paste { plain } => {
                    let later = self.later();
                    net::read_clipboard(move |text| {
                        later(Box::new(move |app: &mut FileflopApp| {
                            let ctx = app.ctx.clone();
                            let Some(d) = app.draw_editor.as_mut().and_then(|ed| ed.drawing.as_mut()) else { return };
                            match text {
                                Some(text) => d.paste(&text, plain),
                                None => d.say(&ctx, t("The browser didn't let the page read the clipboard. Press Ctrl+V instead.")),
                            }
                            ctx.request_repaint();
                        }))
                    });
                }
                Out::Download { name, mime, bytes } => net::download_bytes(&name, mime, &bytes),
            }
        }
        if close {
            self.close_drawing();
        }
        if go_home {
            let file = self.draw_editor.as_ref().filter(|ed| ed.draft.is_none()).map(|ed| (ed.root.clone(), ed.entry.clone()));
            match file {
                Some((root, entry)) => self.editor_home(&root, entry.path.parent().unwrap_or(std::path::Path::new("/")), &entry.name),
                None => self.close_drawing(),
            }
        }
    }
}

/// The question in the middle of the window, and what was answered.
fn drawing_question(ctx: &egui::Context, ask: Ask, name: &str, refused: &str, may_save: bool, pal: &theme::Pal) -> Option<&'static str> {
    let frame = egui::Frame::new().fill(pal.raised).stroke(Stroke::new(1.0, pal.border)).corner_radius(CornerRadius::same(16)).inner_margin(Margin::same(22));
    let (title, body) = match ask {
        Ask::Conflict => (t("Not saved").to_string(), refused.to_string()),
        Ask::Close => (t("Close without saving?").to_string(), tf("Your changes to \"{name}\" aren't saved yet.", &[("name", &name)])),
        Ask::Overwrite => (tf("Overwrite \"{name}\"?", &[("name", &name)]), t("Someone changed it since you opened it. Your drawing takes its place; what is there now goes to the trash.").to_string()),
        Ask::Reload => (tf("Reload \"{name}\"?", &[("name", &name)]), t("The file is opened again as it is now. Your changes that aren't saved are lost.").to_string()),
    };
    let mut answer = None;
    let modal = egui::Modal::new(egui::Id::unique("draw-question")).frame(frame).backdrop_color(egui::Color32::from_black_alpha(if pal.dark { 150 } else { 90 })).show(ctx, |ui| {
        ui.set_width((ctx.content_rect().width() - 84.0).clamp(240.0, 400.0));
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.label(RichText::new(title).font(display(18.0)).color(pal.text));
        ui.add(egui::Label::new(RichText::new(body).font(font(13.5)).color(pal.subtle)).wrap());
        ui.add_space(12.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            match ask {
                Ask::Close => {
                    if may_save && primary_button(ui, t("Save"), None, None).clicked() {
                        answer = Some("save");
                    }
                    if soft_button(ui, t("Close without saving"), None, pal, true).clicked() {
                        answer = Some("drop");
                    }
                }
                Ask::Overwrite => {
                    if soft_button(ui, t("Overwrite"), None, pal, true).clicked() {
                        answer = Some("overwrite");
                    }
                }
                Ask::Conflict => {
                    if soft_button(ui, t("Overwrite"), None, pal, true).clicked() {
                        answer = Some("ask-overwrite");
                    }
                    if soft_button(ui, t("Reload"), None, pal, false).clicked() {
                        answer = Some("ask-reload");
                    }
                }
                Ask::Reload => {
                    if soft_button(ui, t("Reload"), None, pal, true).clicked() {
                        answer = Some("reload");
                    }
                }
            }
            if soft_button(ui, t("Cancel"), None, pal, false).clicked() {
                answer = Some("cancel");
            }
        });
    });
    if modal.should_close() && answer.is_none() {
        answer = Some("cancel");
    }
    answer
}
