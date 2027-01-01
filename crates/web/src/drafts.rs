//! New files that aren't saved yet (server: drafts.rs). "New" makes a draft and opens it at once; the text
//! and drawing editors keep the work in it as the person goes on (the other kinds do so in their own tab,
//! `/edit`), Save asks for a name and a place, and "Unsaved" lists the drafts with work in them.

use crate::app::{Dialog, FileflopApp, Place};
use crate::lang::{t, tf};
use crate::model::{self, Entry};
use crate::net::{self, Body};
use crate::theme::{display, font};
use crate::widgets::*;
use eframe::egui::{self, Align, Layout, RichText, ScrollArea, Ui};
use fileflop_shared::api::{DraftItem, DraftSaved, DraftWhere, SaveConflict};
use std::path::PathBuf;

/// How long the person pauses before their work is kept.
const PAUSE: f64 = 1.5;

/// The drafts as last heard.
#[derive(Default)]
pub struct Drafts {
    pub list: Vec<DraftItem>,
    asked: bool,
}

impl Drafts {
    /// The list is asked for again at the next frame.
    pub fn stale(&mut self) {
        self.asked = false;
    }
}

/// What an editor of the page knows of the draft it shows.
pub struct InDraft {
    pub id: String,
    pub ext: String,
    /// There is work in it: closing asks, and it stays under "Unsaved".
    pub ever: bool,
    keeping: bool,
    /// Why the work couldn't be kept.
    pub not_kept: Option<String>,
    /// When the person last did something.
    touched: f64,
}

impl InDraft {
    fn new(id: &str, ext: &str, ever: bool) -> InDraft {
        InDraft { id: id.into(), ext: ext.into(), ever, keeping: false, not_kept: None, touched: 0.0 }
    }

    /// The few words the editor's bar says about it.
    pub fn state(&self, unkept: bool) -> String {
        match &self.not_kept {
            Some(why) => tf("Not kept: {reason}", &[("reason", why)]),
            None if self.ever && !unkept => t("Kept as unsaved").into(),
            None => t("Not saved yet").into(),
        }
    }
}

/// The box that asks where a draft goes and what it is called.
pub struct SaveBox {
    id: String,
    ext: String,
    name: String,
    info: Option<DraftWhere>,
    root: String,
    dir: String,
    /// The folder asked for last, and its folders once they are here.
    asked: Option<(String, String)>,
    folders: Option<Vec<Entry>>,
    error: Option<String>,
    /// The name field takes the keys again (a refused save: Enter had let go of it).
    refocus: bool,
    saving: bool,
    /// The editor closes once it is saved.
    then_close: bool,
}

/// "Document", "Text", …
fn kind_word(ext: &str) -> &'static str {
    match ext {
        "docx" => t("Document"),
        "xlsx" => t("Spreadsheet"),
        "pptx" => t("Presentation"),
        "pdf" => "PDF",
        "excalidraw" => t("Drawing"),
        _ => t("Text"),
    }
}

/// What an unsaved file is called in its editor's bar.
fn untitled(ext: &str) -> String {
    format!("{}.{ext}", t("Untitled"))
}

fn place_name(name: &str) -> String {
    if name == "My files" {
        t("My files").into()
    } else {
        name.into()
    }
}

/// The server's sentence out of a refused save.
fn said(e: String) -> String {
    serde_json::from_str::<SaveConflict>(&e).map(|c| c.text).unwrap_or(e)
}

impl FileflopApp {
    /// The address of the editor tab for a new file or a draft, opened on the person's own click.
    fn draft_tab(&mut self, ext: &str, query: &[(&str, &str)]) {
        let css = |c: egui::Color32| format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b());
        let tab = net::WaitTab::open(t("Opening…"), &css(self.pal.bg), &css(self.pal.text));
        if tab.is_some_and(|tab| tab.go(&net::url("/edit", query))) {
            let folder = self.state.as_ref().and_then(|s| s.editors.iter().find(|e| e.found && e.endings.iter().any(|x| x == ext))).map(|e| e.folder.clone());
            if let Some(folder) = folder {
                net::editor_opened(&folder);
            }
        } else {
            self.oops(t("Your browser didn't let a new tab open. Allow pop-ups for this page, and try again."));
        }
    }

    /// A new file of this kind, open at once in its editor; its name and place are asked when it is saved.
    pub fn start_new(&mut self, ext: &'static str, in_editor: bool) {
        if let Err(e) = self.check_writable() {
            self.oops(e);
            return;
        }
        // (A collection is no folder to save into: home is.)
        if self.shown_collection().is_some() {
            self.go(Place::Files(self.home.clone()));
        }
        let root = self.root_id();
        let dir = self.current_dir().to_string_lossy().to_string();
        let query = [("new", ext), ("root", root.as_str()), ("dir", dir.as_str())];
        if in_editor {
            return self.draft_tab(ext, &query);
        }
        let url = net::url("/api/draft/new", &[("ext", ext), ("root", &root), ("dir", &dir)]);
        self.send_raw("POST", url, Body::Empty, move |app, r| match r.map(|b| serde_json::from_slice::<DraftItem>(&b)) {
            // (Unless the person is busy with something else by now.)
            Ok(Ok(d)) if app.text_editor.is_none() && app.draw_editor.is_none() && app.dialog.is_none() => app.open_draft_editor(&d.id, ext, false),
            Ok(Ok(_)) => {}
            Ok(Err(_)) => app.oops(t("The server's answer couldn't be read.")),
            Err(e) => app.oops(e),
        });
    }

    /// A draft in the page's own editor (text or drawing). `worked`: there is work in it already.
    fn open_draft_editor(&mut self, id: &str, ext: &str, worked: bool) {
        let name = untitled(ext);
        let path = format!("/{name}");
        let entry = Entry { path: PathBuf::from(&path), kind: model::kind_of(&name, false), name, is_dir: false, size: 0, modified: 0 };
        let draft = InDraft::new(id, ext, worked);
        // (No folder of its own: nobody else has it open, and no list is about it.)
        let path = format!("draft:{id}");
        if fileflop_shared::api::is_drawing(&entry.name) {
            self.draw_draft(entry, path, draft);
        } else {
            self.text_draft(entry, path, draft);
        }
    }

    fn open_draft(&mut self, d: &DraftItem) {
        match d.ext.as_str() {
            "docx" | "xlsx" | "pptx" | "pdf" => self.draft_tab(&d.ext, &[("draft", &d.id), ("changed", "1")]),
            ext => self.open_draft_editor(&d.id, ext, true),
        }
    }

    fn load_drafts(&mut self) {
        self.drafts.asked = true;
        self.get("/api/draft/list".to_string(), |app, r: Result<Vec<DraftItem>, String>| {
            if let Ok(list) = r {
                app.drafts.list = list;
            }
        });
    }

    /// The draft in the editor that is open, and whether it holds work that isn't kept yet.
    fn in_draft(&mut self) -> Option<(&mut InDraft, bool)> {
        if let Some(ed) = self.text_editor.as_mut() {
            let unkept = ed.changed();
            return ed.draft.as_mut().map(|d| (d, unkept));
        }
        let ed = self.draw_editor.as_mut()?;
        let unkept = ed.changed();
        ed.draft.as_mut().map(|d| (d, unkept))
    }

    /// Every frame: the list is heard, and the work in an editor is kept when the person pauses.
    pub(crate) fn draft_tick(&mut self, ctx: &egui::Context) {
        if self.user.is_none() {
            self.drafts = Drafts::default();
            return;
        }
        if !self.drafts.asked {
            self.load_drafts();
        }
        let (now, busy) = ctx.input(|i| (i.time, !i.events.is_empty() || i.pointer.any_down()));
        let Some((d, unkept)) = self.in_draft() else { return };
        if busy {
            d.touched = now;
        }
        net::unsaved_asks(unkept);
        if !unkept || d.keeping {
            return;
        }
        // (A refused keeping is tried again, but not at every pause.)
        let pause = if d.not_kept.is_some() { 10.0 } else { PAUSE };
        if now - d.touched < pause {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(pause - (now - d.touched) + 0.05));
            return;
        }
        d.touched = now;
        self.keep_draft(false);
    }

    /// Sends the work of the editor to its draft; `then_close`: the editor closes once it is there.
    fn keep_draft(&mut self, then_close: bool) {
        let (id, text, sent) = if let Some(ed) = self.text_editor.as_mut() {
            let Some(d) = ed.draft.as_mut() else { return };
            d.keeping = true;
            (d.id.clone(), ed.to_save(), Some(ed.text.clone()))
        } else {
            let Some(ed) = self.draw_editor.as_mut() else { return };
            let (Some(d), Some(drawing)) = (ed.draft.as_mut(), ed.drawing.as_mut()) else { return };
            d.keeping = true;
            (d.id.clone(), drawing.save(), None)
        };
        let url = net::url("/api/draft/put", &[("id", &id)]);
        self.send_raw("POST", url, Body::Json(text), move |app, r| {
            let ok = r.is_ok();
            if app.in_draft().is_none_or(|(d, _)| d.id != id) {
                return;
            }
            if ok {
                if let (Some(ed), Some(sent)) = (app.text_editor.as_mut(), sent) {
                    ed.saved = sent;
                } else if let Some(d) = app.draw_editor.as_mut().and_then(|ed| ed.drawing.as_mut()) {
                    d.saved();
                }
            }
            if let Some((d, _)) = app.in_draft() {
                d.keeping = false;
                d.ever |= ok;
                d.not_kept = r.err();
            }
            if ok {
                app.drafts.stale();
                if then_close {
                    app.close_draft_editor();
                    app.toast(t("Kept under Unsaved"));
                }
            }
        });
    }

    /// Closing an editor with a draft: asks when there is work in it, else the empty draft goes silently.
    pub(crate) fn close_draft(&mut self) {
        let Some((d, unkept)) = self.in_draft() else { return };
        if d.ever || unkept {
            self.ask(Dialog::CloseDraft);
        } else {
            let id = d.id.clone();
            self.close_draft_editor();
            self.drop_draft(&id);
        }
    }

    fn close_draft_editor(&mut self) {
        self.text_editor = None;
        self.draw_editor = None;
        net::unsaved_asks(false);
        self.drafts.stale();
    }

    fn drop_draft(&mut self, id: &str) {
        self.drafts.list.retain(|d| d.id != id);
        self.send_raw("POST", net::url("/api/draft/drop", &[("id", id)]), Body::Empty, |app, _| app.drafts.stale());
    }

    /// The Save of an editor that shows a draft.
    pub(crate) fn save_draft_as(&mut self, then_close: bool) {
        let Some((d, _)) = self.in_draft() else { return };
        let (id, ext) = (d.id.clone(), d.ext.clone());
        self.ask_where(id, ext, then_close);
    }

    fn ask_where(&mut self, id: String, ext: String, then_close: bool) {
        let url = net::url("/api/draft/info", &[("id", &id)]);
        let name = untitled(&ext);
        let wanted = id.clone();
        self.ask(Dialog::SaveDraft(Box::new(SaveBox { id, ext, name, info: None, root: String::new(), dir: "/".into(), asked: None, folders: None, error: None, refocus: false, saving: false, then_close })));
        self.get(url, move |app, r: Result<DraftWhere, String>| {
            let Some(Dialog::SaveDraft(b)) = app.dialog.as_mut() else { return };
            if b.id != wanted {
                return;
            }
            match r {
                Ok(w) => {
                    b.root = w.root.clone();
                    b.dir = w.dir.clone();
                    b.info = Some(w);
                }
                Err(e) => b.error = Some(e),
            }
        });
    }

    fn do_save_draft(&mut self, b: &mut SaveBox) {
        if b.saving || b.info.is_none() {
            return;
        }
        if let Err(e) = crate::app::finished_name(&b.name, &format!(".{}", b.ext)) {
            b.error = Some(e);
            b.refocus = true;
            return;
        }
        b.saving = true;
        b.error = None;
        // (What the editor holds now, when it is this draft it shows; else what was kept.)
        let sent = self.text_editor.as_ref().filter(|ed| ed.draft.as_ref().is_some_and(|d| d.id == b.id)).map(|ed| (ed.to_save(), Some(ed.text.clone()))).or_else(|| {
            let ed = self.draw_editor.as_mut().filter(|ed| ed.draft.as_ref().is_some_and(|d| d.id == b.id))?;
            Some((ed.drawing.as_mut()?.save(), None))
        });
        let (body, shown, with_body) = match sent {
            Some((text, shown)) => (Body::Json(text), shown, "1"),
            None => (Body::Empty, None, "0"),
        };
        let url = net::url("/api/draft/save", &[("id", &b.id), ("root", &b.root), ("dir", &b.dir), ("name", &b.name), ("body", with_body)]);
        let (id, then_close) = (b.id.clone(), b.then_close);
        self.send_raw("POST", url, body, move |app, r| {
            let r = r.and_then(|bytes| serde_json::from_slice::<DraftSaved>(&bytes).map_err(|_| t("The server's answer couldn't be read.").to_string()));
            match r {
                Ok(s) => {
                    if matches!(app.dialog, Some(Dialog::SaveDraft(ref b)) if b.id == id) {
                        app.dialog = None;
                    }
                    app.draft_saved(&id, s, shown, then_close);
                }
                Err(e) => {
                    if let Some(Dialog::SaveDraft(b)) = app.dialog.as_mut().filter(|d| matches!(d, Dialog::SaveDraft(b) if b.id == id)) {
                        b.saving = false;
                        b.error = Some(said(e));
                        b.refocus = true;
                    }
                }
            }
        });
    }

    /// The draft is a file now: an editor that shows it goes on as that file's.
    fn draft_saved(&mut self, id: &str, s: DraftSaved, shown: Option<String>, then_close: bool) {
        let entry = |size: usize| Entry { path: PathBuf::from(&s.path), kind: model::kind_of(&s.name, false), name: s.name.clone(), is_dir: false, size: size as u64, modified: 0 };
        let mine = |d: &Option<InDraft>| d.as_ref().is_some_and(|d| d.id == id);
        if let Some(ed) = self.text_editor.as_mut().filter(|ed| mine(&ed.draft)) {
            ed.saved = shown.unwrap_or_default();
            ed.entry = entry(ed.saved.len());
            ed.become_file(&s);
        } else if let Some(ed) = self.draw_editor.as_mut().filter(|ed| mine(&ed.draft)) {
            if let Some(d) = ed.drawing.as_mut() {
                d.saved();
            }
            ed.entry = entry(0);
            ed.root = s.root.clone();
            ed.path = s.path.clone();
            ed.stamp = s.stamp.clone();
            ed.saved_once = true;
            ed.draft = None;
        }
        if then_close {
            self.close_draft_editor();
        } else {
            net::unsaved_asks(false);
        }
        self.drafts.list.retain(|d| d.id != id);
        self.drafts.stale();
        self.toast(tf("Saved \"{name}\"", &[("name", &s.name)]));
        self.reload();
    }

    /// The box of `Dialog::SaveDraft`; false: it closes.
    pub(crate) fn save_box(&mut self, ui: &mut Ui, b: &mut SaveBox, first: bool, enter: bool) -> bool {
        let pal = self.pal;
        ui.label(RichText::new(t("Save as a file")).font(display(18.0)).color(pal.text));
        let edit = egui::TextEdit::singleline(&mut b.name).id_salt("draft-name").desired_width(f32::INFINITY).font(font(14.5)).margin(egui::Margin::symmetric(10, 8));
        let r = ui.add(edit);
        if first {
            r.request_focus();
            let stem = b.name.strip_suffix(&format!(".{}", b.ext)).unwrap_or(&b.name).chars().count();
            let mut state = egui::text_edit::TextEditState::load(ui.ctx(), r.id).unwrap_or_default();
            use egui::text::{CCursor, CCursorRange};
            state.cursor.set_char_range(Some(CCursorRange { primary: CCursor::new(stem), secondary: CCursor::new(0), h_pos: None }));
            state.store(ui.ctx(), r.id);
        }
        if std::mem::take(&mut b.refocus) {
            r.request_focus();
        }
        let mut go = enter;
        if let Some(info) = &b.info {
            if info.moved && b.root == info.root && b.dir == info.dir {
                ui.label(RichText::new(t("The folder you started in can't take it any more.")).font(font(12.5)).color(pal.subtle));
            }
            let here = info.places.iter().find(|p| p.id == b.root).map(|p| place_name(&p.name)).unwrap_or_default();
            ui.add_space(4.0);
            egui::ComboBox::from_id_salt("draft-place").selected_text(here).width(ui.available_width() - 8.0).show_ui(ui, |ui| {
                for p in &info.places {
                    if ui.selectable_label(p.id == b.root, place_name(&p.name)).clicked() && p.id != b.root {
                        b.root = p.id.clone();
                        b.dir = "/".into();
                        b.error = None;
                    }
                }
            });
            ui.horizontal(|ui| {
                let up = ui.add_enabled_ui(b.dir != "/", |ui| soft_button(ui, t("Up one folder"), None, &pal, false)).inner;
                if up.clicked() && b.dir != "/" {
                    b.dir = PathBuf::from(&b.dir).parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|| "/".into());
                }
                ui.add(egui::Label::new(RichText::new(&b.dir).font(font(12.5)).color(pal.subtle)).truncate());
            });
            let want = (b.root.clone(), b.dir.clone());
            if b.asked.as_ref() != Some(&want) {
                b.asked = Some(want.clone());
                b.folders = None;
                let url = net::url("/api/list", &[("root", &want.0), ("path", &want.1)]);
                self.get(url, move |app, r: Result<Vec<Entry>, String>| {
                    let Some(Dialog::SaveDraft(b)) = app.dialog.as_mut() else { return };
                    if b.asked.as_ref() != Some(&want) {
                        return;
                    }
                    match r {
                        Ok(list) => b.folders = Some(list.into_iter().filter(|e| e.is_dir).collect()),
                        Err(e) => b.error = Some(e),
                    }
                });
            }
            ScrollArea::vertical().id_salt("draft-folders").max_height(150.0).auto_shrink([false, true]).show(ui, |ui| match &b.folders {
                None => {
                    ui.spinner();
                }
                Some(list) if list.is_empty() => {
                    ui.label(RichText::new(t("No folders here")).font(font(12.5)).color(pal.faint));
                }
                Some(list) => {
                    let mut into = None;
                    for e in list {
                        if soft_button(ui, &e.name, None, &pal, false).clicked() {
                            into = Some(e.path.to_string_lossy().to_string());
                        }
                    }
                    if let Some(dir) = into {
                        b.dir = dir;
                        b.error = None;
                    }
                }
            });
        } else if b.error.is_none() {
            ui.spinner();
        }
        if let Some(e) = &b.error {
            ui.label(RichText::new(e).font(font(12.5)).color(pal.danger));
        }
        ui.add_space(12.0);
        let mut keep = true;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            go |= primary_button(ui, if b.saving { t("Saving…") } else { t("Save") }, None, None).clicked();
            keep = !soft_button(ui, t("Cancel"), None, &pal, false).clicked();
        });
        if go && keep {
            self.do_save_draft(b);
        }
        keep
    }

    /// The box of `Dialog::CloseDraft`; false: it closes.
    pub(crate) fn close_draft_box(&mut self, ui: &mut Ui) -> bool {
        let pal = self.pal;
        let may_save = self.may().upload;
        ui.label(RichText::new(t("Close this new file?")).font(display(18.0)).color(pal.text));
        ui.add(egui::Label::new(RichText::new(t("It isn't saved as a file yet. Kept as unsaved, you find it again under \"Unsaved\" for 30 days.")).font(font(13.5)).color(pal.subtle)).wrap());
        ui.add_space(12.0);
        let mut answer = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
            if may_save && primary_button(ui, t("Save"), None, None).clicked() {
                answer = Some("save");
            }
            if soft_button(ui, t("Keep as unsaved"), None, &pal, false).clicked() {
                answer = Some("keep");
            }
            if soft_button(ui, t("Throw away"), None, &pal, true).clicked() {
                answer = Some("drop");
            }
            if soft_button(ui, t("Cancel"), None, &pal, false).clicked() {
                answer = Some("cancel");
            }
        });
        match answer {
            None => return true,
            Some("save") => self.save_draft_as(true),
            Some("keep") => match self.in_draft().map(|(_, unkept)| unkept) {
                Some(true) => self.keep_draft(true),
                _ => {
                    self.close_draft_editor();
                    self.toast(t("Kept under Unsaved"));
                }
            },
            Some("drop") => {
                if let Some(id) = self.in_draft().map(|(d, _)| d.id.clone()) {
                    self.close_draft_editor();
                    self.drop_draft(&id);
                }
            }
            _ => {}
        }
        false
    }

    /// The box of `Dialog::Drafts`: everything unsaved. `sure`: the one about to be thrown away.
    pub(crate) fn drafts_box(&mut self, ui: &mut Ui, sure: &mut Option<String>) -> bool {
        let pal = self.pal;
        ui.label(RichText::new(t("Unsaved")).font(display(18.0)).color(pal.text));
        ui.add(egui::Label::new(RichText::new(t("New files you haven't saved yet. They are kept for 30 days.")).font(font(13.0)).color(pal.subtle)).wrap());
        ui.add_space(6.0);
        let may = self.may().upload;
        let list = self.drafts.list.clone();
        let (mut open, mut save, mut throw) = (None, None, None);
        ScrollArea::vertical().id_salt("drafts").max_height((ui.ctx().content_rect().height() - 220.0).max(120.0)).auto_shrink([false, true]).show(ui, |ui| {
            if list.is_empty() {
                ui.label(RichText::new(t("Nothing is unsaved.")).font(font(13.0)).color(pal.faint));
            }
            for d in &list {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(kind_word(&d.ext)).font(font(14.0)).color(pal.text));
                    ui.label(RichText::new(format!("{} · {}", model::human_time(d.changed_at), model::human_size(d.size))).font(font(12.0)).color(pal.subtle));
                });
                ui.horizontal_wrapped(|ui| {
                    if soft_button(ui, t("Open"), None, &pal, false).clicked() {
                        open = Some(d.clone());
                    }
                    if may && soft_button(ui, t("Save to…"), None, &pal, false).clicked() {
                        save = Some(d.clone());
                    }
                    let asked = sure.as_deref() == Some(d.id.as_str());
                    if soft_button(ui, if asked { t("Yes, throw it away") } else { t("Throw away") }, None, &pal, true).clicked() {
                        if asked {
                            throw = Some(d.id.clone());
                        } else {
                            *sure = Some(d.id.clone());
                        }
                    }
                });
                ui.add_space(4.0);
            }
        });
        ui.add_space(8.0);
        let mut keep = true;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            keep = !soft_button(ui, t("Close"), None, &pal, false).clicked();
        });
        if let Some(id) = throw {
            self.drop_draft(&id);
        }
        if let Some(d) = open {
            self.open_draft(&d);
            return false;
        }
        if let Some(d) = save {
            self.ask_where(d.id, d.ext, false);
            return false;
        }
        keep
    }
}
