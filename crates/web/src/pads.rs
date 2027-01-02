//! The Scratchpad: pads of plain text that are kept by themselves and show in every open browser at
//! once, with their history. How a pad stays in step with the server is in `fileflop_shared::pad`.

use crate::app::{Dialog, FileflopApp, Place};
use crate::icons::{self, Icon};
use crate::lang::{t, tf, tn};
use crate::model;
use crate::net;
use crate::theme::{display, font, mono};
use crate::widgets::*;
use eframe::egui::{self, Align, Align2, CornerRadius, Frame, Layout, Margin, Pos2, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui};
use fileflop_shared::api::{OpResult, RootInfo, RootKind};
use fileflop_shared::pad::*;
use fileflop_shared::pad_undo::{Made, PadUndo};
use std::path::{Path, PathBuf};
use web_time::{Duration, Instant};

const LIST_WIDTH: f32 = 250.0;
/// From this width the Markdown preview is beside the text; below it, instead of it.
const BOTH_FROM: f32 = 620.0;
const HISTORY_WIDTH: f32 = 250.0;
/// A history that is shown is asked for again this long after the last time, when others changed the pad.
const HISTORY_AGAIN: Duration = Duration::from_secs(5);
/// Below this width a narrow pad has two top lines.
const STACK_UNDER: f32 = 520.0;
/// The line under the text: undo and redo, and the count of words.
const FOOT: f32 = 32.0;
/// An edit the server didn't confirm within this time is asked after.
const ASK_AFTER: Duration = Duration::from_secs(4);
/// And asked again when no answer came within this time.
const ASK_AGAIN: Duration = Duration::from_secs(10);

/// The text of an earlier version, as the server sends it.
#[derive(serde::Deserialize)]
struct Text {
    text: String,
}

#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) struct PadHit {
    area: Rect,
    layer: egui::LayerId,
    origin: Pos2,
    galley: std::sync::Arc<egui::Galley>,
}

/// The browser may ask permission long after the pointer has moved.
#[cfg(any(test, target_arch = "wasm32"))]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen::prelude::wasm_bindgen)]
pub struct PadClick {
    pad: String,
    mark: u64,
    at: usize,
    /// The letter the pointer is on; None in empty space.
    on: Option<usize>,
}

/// Why a right-click in a pad hasn't put text there, as start.js sees it.
#[cfg(any(test, target_arch = "wasm32"))]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen::prelude::wasm_bindgen)]
#[derive(Clone, Copy)]
pub enum PasteTrouble {
    /// The browser is asking: its question or its Paste button can be easy to miss.
    Waiting,
    /// The person (or whoever manages the browser) has refused the clipboard.
    Blocked,
    /// The browser gives pages no way to read it (no https, or an old browser).
    Unavailable,
}

/// How far the pointer may move with the button down and still be a click (egui's own distance).
const SLIP: f32 = 6.0;

/// The letter under a point of the text (counted in characters), if there is one there.
#[cfg(any(test, target_arch = "wasm32"))]
fn letter_at(galley: &egui::Galley, point: egui::Vec2) -> Option<usize> {
    let mut first = 0;
    for row in &galley.rows {
        if point.y >= row.min_y() && point.y < row.max_y() {
            let x = point.x - row.pos.x;
            return row.glyphs.iter().position(|g| x >= g.pos.x && x < g.max_x()).map(|i| first + i);
        }
        first += row.glyphs.len() + usize::from(row.ends_with_newline);
    }
    None
}

/// The selection that was last copied by being selected: a right-click inside it, with that same text on
/// the clipboard, changes nothing (pasting it into its own middle would only double it).
#[cfg_attr(not(any(test, target_arch = "wasm32")), allow(dead_code))]
struct Copied {
    pad: String,
    mark: u64,
    range: std::ops::Range<usize>,
    /// The words selected.
    text: String,
}

impl Copied {
    /// Whether a right-click there is on the highlight. Between its ends the place in the text says so; at an
    /// end, only a letter under the pointer does (empty space counts as the nearest place in the text too).
    #[cfg(any(test, target_arch = "wasm32"))]
    fn under(&self, at: usize, on: Option<usize>) -> bool {
        let start = self.range.start;
        // (Line breaks at the end of the selection have no letters to click on.)
        let end = start + self.text.trim_end_matches('\n').chars().count();
        start < at && at < end || (at == start || at == end) && on.is_some_and(|i| self.range.contains(&i))
    }

    /// Follows edits made elsewhere, as the highlight does. None: the words selected changed.
    fn moved(self, ops: &[OperationSeq], text: &str) -> Option<Copied> {
        let follow = |i| ops.iter().fold(i, |i, op| moved(op, i));
        // (By the last letter, so that words put right after the selection don't count as part of it.)
        let (start, end) = (follow(self.range.start), follow(self.range.end - 1) + 1);
        let same = end >= start && text.chars().skip(start).take(end - start).eq(self.text.chars());
        same.then(|| Copied { mark: mark_of(text), range: start..end, ..self })
    }
}

#[derive(Default)]
pub struct PadsState {
    #[cfg_attr(not(any(test, target_arch = "wasm32")), allow(dead_code))]
    copied: Option<Copied>,
    /// Where in the text the button being held went down (from the text's own corner, which scrolls), and
    /// whether that press selected something by itself (a second or third one, or with Shift).
    pressed_at: Option<egui::Vec2>,
    press_selected: bool,
    /// The press being held comes from a finger: selecting by touch copies nothing.
    touching: bool,
    /// For pads left open before on this page: their text's mark and what could be taken back.
    steps: std::collections::HashMap<String, (u64, PadUndo)>,
    #[cfg(any(test, target_arch = "wasm32"))]
    pub(crate) hit: Option<PadHit>,
    /// What was last said about a paste, to take it away again.
    #[cfg(any(test, target_arch = "wasm32"))]
    paste_said: Option<String>,
    pub list: Vec<PadInfo>,
    pub loaded: bool,
    pub open: Option<OpenPad>,
    /// The pad that is being fetched.
    opening: Option<String>,
    /// In a narrow window: the list is shown instead of the pad.
    show_list: bool,
    /// The pads removed in the last month, and whether their list is shown instead of the pads.
    removed: Vec<PadInfo>,
    show_removed: bool,
    /// Words the list is filtered by, and what the server found for them (pad_find.rs).
    pub(crate) filter: String,
    pub(crate) find: crate::pad_find::PadFind,
    /// The pad is being drawn beside the files (the split view): its top line is the short one.
    split_now: bool,
    /// The pads were asked for from the split view (once).
    asked: bool,
    /// Where the person was before the Scratchpad took the whole view: the split view goes back there.
    pub(crate) from: Option<Place>,
    /// The folder the files view showed last: its place's id and the path there. A copy of a pad goes there.
    shown: Option<(String, PathBuf)>,
}

/// The split view: the strip of pads at its right, and how narrow and wide the pad may be.
const STRIP_WIDTH: f32 = 44.0;
pub const SPLIT_LEAST: f32 = 430.0;
/// What the files keep beside the pad.
pub const SPLIT_LEAVES: f32 = 380.0;

/// The right-click menu of a pad: its colour. The number chosen (0: none), if one was.
fn pad_colour_menu(ui: &mut Ui, now: u8, pal: &crate::theme::Pal) -> Option<u8> {
    let mut chosen = None;
    ui.set_width(196.0);
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        ui.label(RichText::new(t("Colour")).font(font(12.0)).color(pal.faint));
    });
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.add_space(6.0);
        for (i, (name, _)) in crate::theme::PAD_COLORS.iter().enumerate() {
            let n = i as u8 + 1;
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), Sense::click());
            let c = crate::theme::pad_color(n).unwrap_or(pal.raised);
            ui.painter().circle_filled(rect.center(), if resp.hovered() { 10.0 } else { 9.0 }, c);
            if now == n {
                ui.painter().circle_stroke(rect.center(), 12.0, Stroke::new(1.5, pal.text));
            }
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(crate::lang::look(name)).clicked() {
                chosen = Some(n);
            }
        }
    });
    ui.add_space(2.0);
    if now != 0 && menu_row(ui, Icon::Close, t("No colour"), pal, false) {
        chosen = Some(0);
    }
    if chosen.is_some() {
        ui.close();
    }
    chosen
}

/// A choice from the menu of how the text is shown.
#[derive(Clone, Copy)]
enum View {
    Wrap(bool),
    Preview(bool),
    Size(u8),
}

/// The name the server gives a pad made without one.
const NEW_TITLE: &str = "Untitled pad";

/// Looking for words in the open pad.
#[derive(Default)]
struct Find {
    open: bool,
    query: String,
    /// Where each find starts, in characters; `len` characters long.
    hits: Vec<usize>,
    len: usize,
    /// The find that is shown.
    at: usize,
    /// What `hits` was made from: the words and a mark of the text.
    made_from: (String, u64),
    focus: bool,
    /// The editor goes to the find that is shown.
    go: bool,
    /// Asked for in the top line, done where the text is: the next find (1) or the one before (-1); stop looking.
    step: i32,
    close: bool,
}

/// Where `query` is in `text`, in characters, whatever the capitals. No finds inside each other.
fn find_all(text: &str, query: &str) -> Vec<usize> {
    let low = |c: char| c.to_lowercase().next().unwrap_or(c);
    let q: Vec<char> = query.chars().map(low).collect();
    let mut hits = Vec::new();
    if q.is_empty() {
        return hits;
    }
    let t: Vec<char> = text.chars().map(low).collect();
    let mut i = 0;
    while i + q.len() <= t.len() && hits.len() < MOST_FINDS {
        if t[i] == q[0] && t[i..i + q.len()] == q[..] {
            hits.push(i);
            i += q.len();
        } else {
            i += 1;
        }
    }
    hits
}

/// More finds than this aren't counted.
const MOST_FINDS: usize = 10_000;

/// For each line of `old`: isn't it anywhere in `now`?
fn lines_not_in(old: &str, now: &str) -> Vec<bool> {
    let have: std::collections::HashSet<&str> = now.lines().collect();
    old.split_inclusive('\n').map(|l| !have.contains(l.trim_end_matches(['\n', '\r']))).collect()
}

/// The boxes of the check lines of a text ("- [ ] milk", "  * [x] eggs"): where each "[" is, in characters,
/// and whether it is ticked. Not in a fenced block of code, where Markdown doesn't see them either.
fn check_boxes(text: &str) -> Vec<(usize, bool)> {
    let mut boxes = Vec::new();
    let (mut at, mut fence): (usize, Option<&str>) = (0, None);
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches(['\n', '\r']);
        let lead = body.len() - body.trim_start_matches([' ', '\t']).len();
        let rest = &body[lead..];
        // A fence opens with three ` or ~ (indented less than four) and closes with the same.
        let fence_mark = ["```", "~~~"].into_iter().find(|m| rest.starts_with(m) && lead < 4);
        match (fence, fence_mark) {
            (None, Some(m)) => fence = Some(m),
            (Some(open), Some(m)) if open == m && rest.trim_end().chars().all(|c| c == m.chars().next().unwrap_or('`')) => fence = None,
            (None, None) => {
                let b = rest.as_bytes();
                let boxed = b.len() >= 5 && matches!(b[0], b'-' | b'*' | b'+') && b[1] == b' ' && b[2] == b'[' && matches!(b[3], b' ' | b'x' | b'X') && b[4] == b']' && (b.len() == 5 || matches!(b[5], b' ' | b'\t'));
                if boxed {
                    boxes.push((at + body[..lead].chars().count() + 2, b[3] != b' '));
                }
            }
            _ => {}
        }
        at += line.chars().count();
    }
    boxes
}

/// `text` with the box whose "[" is at character `at` ticked, or unticked when it was: exactly the one
/// character inside it changes. None when there is no box there (the text changed meanwhile).
fn toggle_box(text: &str, at: usize) -> Option<String> {
    let mut chars = text.char_indices().skip(at);
    let (_, open) = chars.next()?;
    let (inside, mark) = chars.next()?;
    let (_, close) = chars.next()?;
    let new = match (open, mark, close) {
        ('[', ' ', ']') => 'x',
        ('[', 'x' | 'X', ']') => ' ',
        _ => return None,
    };
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..inside]);
    out.push(new);
    out.push_str(&text[inside + 1..]);
    Some(out)
}

/// How many words a text has, and how many characters (line breaks not counted).
fn counts(text: &str) -> (usize, usize) {
    (text.split_whitespace().count(), text.chars().filter(|c| !matches!(c, '\n' | '\r')).count())
}

/// "128 words · 742 characters".
fn counts_words(words: usize, chars: usize) -> String {
    tf("{words} · {characters}", &[("words", &tn(words, "1 word", "{n} words")), ("characters", &tn(chars, "1 character", "{n} characters"))])
}

/// Which pad of the list (`ids`, as shown) comes `step` places from the one open now (`now`): the first
/// when none is open, and no further than either end.
fn step_in(ids: &[String], now: Option<&str>, step: i32) -> Option<usize> {
    if ids.is_empty() {
        return None;
    }
    match now.and_then(|id| ids.iter().position(|i| i == id)) {
        Some(at) => Some((at as i64 + step as i64).clamp(0, ids.len() as i64 - 1) as usize),
        None => Some(0),
    }
}

/// The keys of the Scratchpad, as said on the page: a new pad, and the pad above or below. (Alt with a letter
/// types a character on a Mac, and Ctrl+N and Ctrl+Tab are the browser's: so Alt with Enter and the arrows.)
fn keys_said(ctx: &egui::Context) -> (&'static str, &'static str) {
    if ctx.os() == egui::os::OperatingSystem::Mac {
        ("Option+Return", t("Option+Up and Option+Down"))
    } else {
        ("Alt+Enter", t("Alt+Up and Alt+Down"))
    }
}

/// Who had changed a version, in a few words. `me`: the person looking.
fn who_changed(by: Option<&PadAuthor>, me: &str) -> String {
    match by {
        None => t("Not known").to_string(),
        Some(b) if b.user == me && b.agent.is_empty() => t("You").to_string(),
        Some(b) if b.user == me => tf("Agent {agent}", &[("agent", &b.agent)]),
        // (A person who was removed has no name any more.)
        Some(b) if b.name.is_empty() && b.agent.is_empty() => t("Someone who was removed").to_string(),
        Some(b) if b.name.is_empty() => tf("{name}, agent {agent}", &[("name", &t("Someone who was removed")), ("agent", &b.agent)]),
        Some(b) if b.agent.is_empty() => b.name.clone(),
        Some(b) => tf("{name}, agent {agent}", &[("name", &b.name), ("agent", &b.agent)]),
    }
}

fn mark_of(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

pub struct OpenPad {
    pub client: PadClient,
    /// What was done here and can be taken back (pad_undo.rs).
    steps: PadUndo,
    /// The cursor is to be scrolled to (after a step was taken back or done again).
    show_cursor: bool,
    /// Where the cursor was when the mouse was last left alone, if the text had it: a click on a button or
    /// a box takes it away (or moves it) before the click is known, and it is given back.
    had_cursor: Option<Option<egui::text::CCursorRange>>,
    history_asked: Option<Instant>,
    /// Others changed the pad since the history that is shown was asked for.
    history_stale: bool,
    /// Whose it is and who may do what (pad_share.rs), as the list says.
    pub info: PadInfo,
    /// What the editor holds.
    editor: String,
    title: String,
    kept_title: String,
    /// When the edit that is on its way was sent.
    sent_at: Option<Instant>,
    /// "What did I miss?" is being asked.
    /// Since when the server is being asked what this page missed.
    asking: Option<Instant>,
    problem: Option<String>,
    history_open: bool,
    history: Option<Vec<PadVersion>>,
    /// An earlier version that is being looked at.
    looking: Option<(PadVersion, String)>,
    /// For each line of that version: it isn't in the pad as it is now.
    looking_marks: Vec<bool>,
    find: Find,
    /// Edits from elsewhere the cursor still has to follow.
    cursor_moves: Vec<OperationSeq>,
    /// The text takes the cursor at the next frame.
    focus: bool,
    /// The title takes the cursor at the next frame: a pad opens with the cursor in its name.
    focus_title: bool,
    /// A newly created pad can also have a suggested file name or copy title.
    select_title: bool,
    /// The text read as Markdown for the preview, and the mark of the text it was read from.
    preview: Option<(u64, Vec<crate::markdown::Block>)>,
    /// The boxes of the check lines (`check_boxes`), and the mark of the text they were found in.
    boxes: Option<(u64, Vec<(usize, bool)>)>,
    /// The words and characters of the text (`counts`), and the mark of the text they were counted in.
    counted: Option<(u64, (usize, usize))>,
}

impl OpenPad {
    fn new(open: &PadOpen, created: bool) -> OpenPad {
        OpenPad {
            client: PadClient::new(open, &net::page_name()),
            steps: PadUndo::default(),
            show_cursor: false,
            had_cursor: None,
            history_asked: None,
            history_stale: false,
            info: open.info.clone(),
            editor: open.text.clone(),
            title: open.info.title.clone(),
            kept_title: open.info.title.clone(),
            sent_at: None,
            asking: None,
            problem: None,
            history_open: false,
            history: None,
            looking: None,
            looking_marks: Vec::new(),
            find: Find::default(),
            cursor_moves: Vec::new(),
            focus: false,
            focus_title: true,
            select_title: created || open.info.title == NEW_TITLE,
            preview: None,
            boxes: None,
            counted: None,
        }
    }

    fn id(&self) -> &str {
        &self.client.pad
    }

    /// An earlier version is shown instead of the text.
    pub fn looking_back(&self) -> bool {
        self.looking.is_some()
    }

    /// The editor's text changed by something done on this page: it goes to the server, and can be
    /// taken back.
    fn edited(&mut self, made: Made, when: f64, cursor: Option<usize>) {
        self.steps.did_at(&self.client.text, &self.editor, cursor, made, when);
        self.client.typed(&self.editor);
    }

    /// Takes the last step back (`undo`), or does it again. `focus`: the text keeps or takes the cursor.
    fn take_step(&mut self, ctx: &egui::Context, undo: bool, focus: bool) {
        let step = if undo { self.steps.undo(&self.editor, MOST_TEXT) } else { self.steps.redo(&self.editor, MOST_TEXT) };
        let Some((text, at)) = step else { return };
        self.editor = text;
        self.client.typed(&self.editor);
        let id = egui::Id::unique(("pad-editor", self.id()));
        let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(at))));
        state.store(ctx, id);
        self.focus |= focus;
        self.show_cursor = true;
    }

    /// An edit the server took.
    fn took(&mut self, edit: &PadEdit) -> Took {
        let took = self.client.server(edit);
        match &took {
            Took::Theirs(op) => {
                self.steps.theirs(op);
                self.editor = self.client.text.clone();
                self.cursor_moves.push(op.clone());
            }
            Took::Mine => {
                self.sent_at = None;
                self.problem = None;
            }
            Took::Old | Took::Gap => {}
        }
        took
    }
}

impl FileflopApp {
    fn pad_is(&self, id: &str) -> bool {
        self.pads.open.as_ref().map(|p| p.id() == id).unwrap_or(false)
    }

    /// Arriving at the Scratchpad: the list, and the pad used last.
    pub fn pads_arrived(&mut self) {
        self.pads_load();
    }

    pub fn pads_load(&mut self) {
        self.get("/api/pads/removed".into(), |app, r: Result<Vec<PadInfo>, String>| {
            if let Ok(list) = r {
                app.pads.show_removed &= !list.is_empty();
                app.pads.removed = list;
            }
        });
        self.get("/api/pads".into(), |app, r: Result<Vec<PadInfo>, String>| match r {
            Ok(list) => {
                app.pads.list = list;
                app.pads.loaded = true;
                // A pad that was removed elsewhere closes here.
                if let Some(id) = app.pads.open.as_ref().map(|p| p.id().to_string()) {
                    match app.pads.list.iter().find(|p| p.id == id) {
                        None => {
                            let info = app.pads.open.as_ref().map(|p| p.info.clone()).unwrap_or_default();
                            app.pad_lost(&info);
                        }
                        Some(info) => {
                            let title = info.title.clone();
                            let listed = info.clone();
                            if let Some(p) = &mut app.pads.open {
                                p.info = listed;
                                if p.title == p.kept_title {
                                    p.title = title.clone();
                                }
                                p.kept_title = title;
                            }
                        }
                    }
                }
                if app.pads.open.is_none() && app.pads.opening.is_none() && app.place == Place::Pads {
                    if let Some(first) = app.pads.list.first().map(|p| p.id.clone()) {
                        app.pad_open(&first);
                    }
                }
            }
            Err(e) => app.oops(e),
        });
    }

    pub fn pad_open(&mut self, id: &str) {
        self.pad_fetch(id, false);
    }

    fn pad_fetch(&mut self, id: &str, created: bool) {
        if self.pad_is(id) {
            self.pads.show_list = false;
            return;
        }
        self.pads.opening = Some(id.to_string());
        let wanted = id.to_string();
        self.get(net::url("/api/pad", &[("pad", id)]), move |app, r: Result<PadOpen, String>| {
            if app.pads.opening.as_deref() != Some(wanted.as_str()) {
                return;
            }
            app.pads.opening = None;
            match r {
                Ok(open) => {
                    // What was done in a pad left meanwhile can still be taken back, while its text is as it was.
                    if let Some(old) = app.pads.open.take() {
                        app.pads.steps.insert(old.id().to_string(), (mark_of(&old.editor), old.steps));
                    }
                    let mut pad = OpenPad::new(&open, created);
                    if let Some((mark, steps)) = app.pads.steps.remove(&open.info.id) {
                        if mark == mark_of(&open.text) {
                            pad.steps = steps;
                        }
                    }
                    app.pads.open = Some(pad);
                    app.pads.show_list = false;
                }
                Err(e) => {
                    app.oops(e);
                    app.pads_load();
                }
            }
        });
    }

    /// Opens the pad `step` places below the open one in the list as it is shown (above, when negative).
    fn pad_step(&mut self, step: i32) {
        let shown: Vec<String> = self.pads_shown().into_iter().map(|p| p.id).collect();
        // (While one is still being fetched, from that one: several presses go on as far.)
        let now = self.pads.opening.clone().or_else(|| self.pads.open.as_ref().map(|p| p.id().to_string()));
        if let Some(at) = step_in(&shown, now.as_deref(), step) {
            let id = shown[at].clone();
            self.pad_open(&id);
        }
    }

    /// Makes a pad and opens it in the Scratchpad.
    pub fn pad_new(&mut self, title: &str, text: &str) {
        if !self.may().pad {
            return self.oops(t("You may not use the Scratchpad. Ask an admin."));
        }
        self.post("/api/pad/new", &PadNew { title: title.to_string(), text: text.to_string() }, |app, r: Result<PadInfo, String>| match r {
            Ok(info) => {
                app.go(Place::Pads);
                app.pad_fetch(&info.id, true);
                app.pads_load();
            }
            Err(e) => app.oops(e),
        });
    }

    /// A new pad with a copy of a text file's text.
    pub fn pad_from_file(&mut self, path: &std::path::Path) {
        if !self.may().pad {
            return self.oops(t("You may not use the Scratchpad. Ask an admin."));
        }
        let body = PadFile { pad: String::new(), root: self.root_id(), path: path.to_string_lossy().to_string(), name: String::new() };
        self.post("/api/pad/from-file", &body, |app, r: Result<PadInfo, String>| match r {
            Ok(info) => {
                app.go(Place::Pads);
                app.pad_fetch(&info.id, true);
                app.pads_load();
            }
            Err(e) => app.oops(e),
        });
    }

    /// A copy of the open pad as a file in the folder that was shown last (`pad_copy_target`).
    pub fn do_pad_to_file(&mut self, name: &str) -> Result<(), String> {
        let name = crate::app::finished_name(name, ".md")?;
        let Some(pad) = self.pads.open.as_ref().map(|p| p.id().to_string()) else { return Ok(()) };
        let Some((root, dir, _)) = self.pad_copy_target() else { return Err(t("You can look here, but not change anything.").into()) };
        let body = PadFile { pad: pad.clone(), root: root.id.clone(), path: dir.to_string_lossy().to_string(), name: name.clone() };
        self.post("/api/pad/to-file", &body, move |app, r: Result<OpResult, String>| app.pad_to_file_answered(&pad, &root.id, &dir, name, r));
        Ok(())
    }

    fn pad_to_file_answered(&mut self, pad: &str, root: &str, dir: &Path, name: String, r: Result<OpResult, String>) {
        match r {
            Ok(done) => {
                self.toast(done.text);
                // The folder's list has a new file in it.
                self.reload();
            }
            // The folder shown last was renamed or deleted meanwhile: forgotten, and asked again, with the name
            // that was typed and the box naming where the copy goes now.
            Err(e) if e == fileflop_shared::api::GONE && dir != self.home && self.pads.shown.as_ref().is_some_and(|(r, d)| r == root && d == dir) => {
                self.pad_folder_forget();
                let why = t("That folder isn't there any more.");
                // (Only over the same pad with nothing else being asked; otherwise it is just said.)
                if self.dialog.is_none() && self.pads.open.as_ref().is_some_and(|p| p.id() == pad) {
                    self.dialog = Some(Dialog::PadToFile { name });
                    self.ctx.memory_mut(|m| m.data.insert_temp(egui::Id::unique("dialog-error"), why.to_string()));
                } else {
                    self.oops(why.to_string());
                }
            }
            Err(e) => self.oops(e),
        }
    }

    /// Where a copy of a pad goes, with the name the box shows for it: the folder the files view showed last
    /// when the person may write there, otherwise the top of their own files. Someone without those gets the top
    /// of the chosen place, or of the first one they may write in. None: they may write nowhere.
    pub(crate) fn pad_copy_target(&self) -> Option<(RootInfo, PathBuf, String)> {
        let last = self.pads.shown.as_ref().and_then(|(id, dir)| self.roots.iter().find(|r| &r.id == id && r.writable).map(|r| (r, dir.clone())));
        let top = || {
            let own = self.roots.iter().find(|r| r.kind == RootKind::Home && r.writable);
            let chosen = self.roots.get(self.root).filter(|r| r.writable);
            own.or(chosen).or_else(|| self.roots.iter().find(|r| r.writable)).map(|r| (r, self.home.clone()))
        };
        let (root, dir) = last.or_else(top)?;
        let shown = match dir.file_name() {
            Some(n) if dir != self.home => n.to_string_lossy().to_string(),
            _ => crate::app::root_title(root),
        };
        Some((root.clone(), dir, shown))
    }

    /// The files view shows `dir` of the chosen place. Kept for this tab too, so a reload doesn't lose it.
    pub(crate) fn pad_folder_shown(&mut self, dir: &Path) {
        let (Some(user), Some(root)) = (&self.user, self.roots.get(self.root)) else { return };
        let now = Some((root.id.clone(), dir.to_path_buf()));
        if self.pads.shown != now {
            tab::keep(&serde_json::to_string(&(&user.id, &root.id, dir)).unwrap_or_default());
            self.pads.shown = now;
        }
    }

    /// After signing in or a reload: what this tab kept, if it was kept for the same person.
    pub(crate) fn pad_folder_recall(&mut self) {
        let Some(user) = &self.user else { return };
        let kept: Option<(String, String, PathBuf)> = serde_json::from_str(&tab::kept()).ok();
        // (What someone else left in this tab is taken away.)
        if kept.as_ref().is_some_and(|k| k.0 != user.id) {
            tab::keep("");
        }
        self.pads.shown = kept.filter(|k| k.0 == user.id).map(|k| (k.1, k.2));
    }

    pub(crate) fn pad_folder_forget(&mut self) {
        self.pads.shown = None;
        tab::keep("");
    }

    pub fn pad_remove(&mut self, id: &str) {
        let id = id.to_string();
        self.post("/api/pad/remove", &PadRef { pad: id.clone(), version: String::new() }, move |app, r: Result<(), String>| {
            match r {
                Ok(()) => {
                    if app.pad_is(&id) {
                        app.pads.open = None;
                    }
                    app.toast(t("Removed the pad. It stays under \"Removed pads\" for 30 days."));
                }
                Err(e) => app.oops(e),
            }
            app.pads_load();
        });
    }

    /// Puts a removed pad back in the list and opens it.
    fn pad_bring_back(&mut self, name: &str) {
        self.post("/api/pad/bring-back", &PadRef { pad: name.to_string(), version: String::new() }, |app, r: Result<PadInfo, String>| {
            match r {
                Ok(info) => {
                    app.pads.show_removed = false;
                    app.pads.show_list = false;
                    app.pad_open(&info.id);
                    app.toast(tf("\"{title}\" is back, with its history.", &[("title", &info.title)]));
                }
                Err(e) => app.oops(e),
            }
            app.pads_load();
        });
    }

    /// Pins a pad to the top of the list, or takes the pin away. The list shows it at once.
    fn pad_pin(&mut self, id: &str, pinned: bool) {
        if let Some(p) = self.pads.list.iter_mut().find(|p| p.id == id) {
            p.pinned = pinned;
        }
        sort_pads(&mut self.pads.list);
        self.post("/api/pad/pin", &PadPin { pad: id.to_string(), pinned }, |app, r: Result<PadInfo, String>| {
            if let Err(e) = r {
                app.oops(e);
            }
            app.pads_load();
        });
    }

    fn pad_rename(&mut self) {
        let Some(p) = &mut self.pads.open else { return };
        if p.title.trim() == p.kept_title || p.title.trim().is_empty() {
            p.title = p.kept_title.clone();
            return;
        }
        let body = PadRename { pad: p.id().to_string(), title: p.title.clone() };
        self.post("/api/pad/rename", &body, |app, r: Result<PadInfo, String>| match r {
            Ok(info) => {
                if let Some(p) = app.pads.open.as_mut().filter(|p| p.id() == info.id) {
                    p.title = info.title.clone();
                    p.kept_title = info.title.clone();
                }
                app.pads_load();
            }
            Err(e) => app.oops(e),
        });
    }

    // ───────────────────────── staying in step ─────────────────────────

    /// News of an edit, from the connection the server keeps open.
    pub fn pad_news(&mut self, edit: PadEdit) {
        let Some(p) = self.pads.open.as_mut().filter(|p| p.id() == edit.pad) else { return };
        let took = p.took(&edit);
        // The history that is shown follows what others do (`pad_pump` asks again, not too often).
        p.history_stale |= p.history_open && matches!(took, Took::Theirs(_));
        if took == Took::Gap {
            self.pad_ask();
        }
    }

    /// Asks the server what this page missed (the news was away, or an edit wasn't confirmed).
    pub fn pad_ask(&mut self) {
        let Some(p) = self.pads.open.as_mut() else { return };
        // (An answer that stays away, on a connection that died, doesn't keep it from asking again.)
        if p.asking.is_some_and(|t| t.elapsed() < ASK_AGAIN) {
            return;
        }
        p.asking = Some(Instant::now());
        let (id, epoch, revision) = (p.id().to_string(), p.client.epoch.clone(), p.client.revision.to_string());
        let wanted = id.clone();
        self.get(net::url("/api/pad/since", &[("pad", &id), ("epoch", &epoch), ("revision", &revision)]), move |app, r: Result<PadSince, String>| {
            let Some(p) = app.pads.open.as_mut().filter(|p| p.id() == wanted) else { return };
            p.asking = None;
            match r {
                Ok(PadSince::Edits(edits)) => {
                    for e in &edits {
                        p.took(e);
                    }
                }
                Ok(PadSince::Anew(open)) => {
                    // After a restart of the server what wasn't confirmed is typed again on top; a page
                    // that only fell far behind takes what the server has.
                    let restarted = open.epoch != p.client.epoch;
                    let was = p.client.text.clone();
                    p.client.anew(&open, restarted);
                    // (What came in between isn't known edit by edit: old steps can't be fitted to it.)
                    if p.client.text != was {
                        p.steps.clear();
                    }
                    p.editor = p.client.text.clone();
                    p.sent_at = None;
                }
                Err(e) if e == GONE => {
                    let info = p.info.clone();
                    app.pad_lost(&info);
                    app.pads_load();
                    return;
                }
                Err(e) => {
                    p.problem = Some(e);
                    return;
                }
            }
            // An edit the server never got goes again (it takes the same edit only once).
            if let Some(send) = p.client.again() {
                app.pad_send(send);
            }
        });
    }

    fn pad_send(&mut self, send: PadSend) {
        if let Some(p) = &mut self.pads.open {
            p.sent_at = Some(Instant::now());
        }
        let wanted = send.pad.clone();
        self.post("/api/pad/edit", &send, move |app, r: Result<usize, String>| {
            let news_open = app.news_open();
            let Some(p) = app.pads.open.as_mut().filter(|p| p.id() == wanted) else { return };
            match r {
                // (That it was taken is heard on the news; without the news it is asked for.)
                Ok(_) if !news_open => app.pad_ask(),
                Ok(_) => {}
                Err(e) if e == BEHIND => app.pad_ask(),
                Err(e) if e == GONE => {
                    let info = p.info.clone();
                    app.pad_lost(&info);
                    app.pads_load();
                }
                // Made read only meanwhile: what was typed last isn't kept; the pad opens again as it is.
                Err(e) if e == READ_ONLY => {
                    app.pads.open = None;
                    app.oops(t("You can only read this pad now. What you typed last wasn't kept."));
                    app.pad_open(&wanted);
                    app.pads_load();
                }
                Err(e) => p.problem = Some(e),
            }
        });
    }

    /// Every frame: sends what was typed, and asks after an edit that stays unconfirmed.
    pub fn pad_pump(&mut self, ctx: &egui::Context) {
        let Some(p) = self.pads.open.as_mut() else { return };
        if self.user.is_none() {
            self.pads = PadsState::default();
            return;
        }
        if p.history_stale && p.history_open {
            let left = p.history_asked.map_or(Duration::ZERO, |t| HISTORY_AGAIN.saturating_sub(t.elapsed()));
            if left.is_zero() {
                self.pad_history();
                return;
            }
            ctx.request_repaint_after(left);
        }
        if let Some(send) = p.client.to_send() {
            self.pad_send(send);
            return;
        }
        if !p.client.in_step() {
            ctx.request_repaint_after(Duration::from_millis(500));
            if p.sent_at.map(|t| t.elapsed() > ASK_AFTER).unwrap_or(false) {
                p.sent_at = Some(Instant::now());
                self.pad_ask();
            }
        }
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    pub(crate) fn pad_click(&self, css: Pos2) -> Option<PadClick> {
        let hit = self.pads.hit.as_ref()?;
        let p = self.pads.open.as_ref()?;
        let pos = css / self.ctx.zoom_factor();
        if self.dialog.is_some() || egui::Popup::is_any_open(&self.ctx) || self.ctx.layer_id_at(pos) != Some(hit.layer)
            || !hit.area.contains(pos) || p.info.read_only || p.looking.is_some() {
            return None;
        }
        let at = hit.galley.cursor_from_pos(pos - hit.origin).index.0;
        let on = letter_at(&hit.galley, pos - hit.origin);
        Some(PadClick { pad: p.id().to_owned(), mark: mark_of(hit.galley.text()), at, on })
    }

    /// The keys that paste in this browser whatever it thinks of the right-click.
    #[cfg(any(test, target_arch = "wasm32"))]
    fn paste_keys(&self) -> &'static str {
        if self.ctx.os() == egui::os::OperatingSystem::Mac { "Cmd+V" } else { "Ctrl+V" }
    }

    /// Whether what was typed in the open pad is still to reach the server.
    #[cfg(any(test, target_arch = "wasm32"))]
    pub(crate) fn pad_unsaved(&self) -> bool {
        self.pads.open.as_ref().is_some_and(|p| !p.client.in_step())
    }

    /// Takes away what was last said about pasting: there is one such message at a time.
    #[cfg(any(test, target_arch = "wasm32"))]
    fn paste_unsay(&mut self) {
        if let Some(old) = self.pads.paste_said.take() {
            self.toasts.retain(|s| s.text != old);
        }
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    fn paste_say(&mut self, text: String) {
        self.paste_unsay();
        self.pads.paste_said = Some(text.clone());
        self.toast(text);
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    pub(crate) fn pad_trouble(&mut self, why: PasteTrouble) {
        let keys: &[(&str, &dyn std::fmt::Display)] = &[("keys", &self.paste_keys())];
        self.paste_say(match why {
            PasteTrouble::Waiting => t("To paste, allow the clipboard or press the Paste button your browser shows.").to_string(),
            PasteTrouble::Blocked => tf("The browser blocks the clipboard. Allow it beside the address, or press {keys}.", keys),
            PasteTrouble::Unavailable => tf("This browser can't paste with a right-click here. Press {keys}.", keys),
        });
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    pub(crate) fn pad_paste(&mut self, click: PadClick, text: Option<String>) {
        // (The read has ended: "allow the clipboard" has had its use.)
        self.paste_unsay();
        let Some(text) = text else {
            self.paste_say(tf("No text pasted. Press {keys} to paste.", &[("keys", &self.paste_keys())]));
            return;
        };
        if text.is_empty() {
            self.paste_say(t("The clipboard has no text. Copy something first.").to_string());
            return;
        }
        #[cfg(target_arch = "wasm32")]
        if self.pads.hit.is_none() {
            self.paste_say(t("The pad changed. Click again to paste.").to_string());
            return;
        }
        let Some(p) = self.pads.open.as_mut().filter(|p| p.id() == click.pad && !p.info.read_only
            && p.looking.is_none() && self.dialog.is_none() && mark_of(&p.editor) == click.mark) else {
            self.paste_say(t("The pad changed. Click again to paste.").to_string());
            return;
        };
        let text = text.replace("\r\n", "\n");
        // A right-click inside what selecting it has just copied: the text stays, and stays selected.
        if let Some(c) = self.pads.copied.as_ref().filter(|c| self.settings.pads_copy_select && c.pad == click.pad
            && c.mark == click.mark && c.under(click.at, click.on) && c.text == text) {
            let id = egui::Id::unique(("pad-editor", p.id()));
            let mut state = egui::TextEdit::load_state(&self.ctx, id).unwrap_or_default();
            let at = |i: usize| egui::text::CCursor::new(i);
            state.cursor.set_char_range(Some(egui::text::CCursorRange::two(at(c.range.start), at(c.range.end))));
            state.store(&self.ctx, id);
            p.focus = true;
            return;
        }
        if p.editor.len() + text.len() > MOST_TEXT {
            self.oops(tf("a pad holds at most {kb} KB", &[("kb", &(MOST_TEXT / 1024))]));
            return;
        }
        let id = egui::Id::unique(("pad-editor", p.id()));
        let mut state = egui::TextEdit::load_state(&self.ctx, id).unwrap_or_default();
        let byte = p.editor.char_indices().nth(click.at).map_or(p.editor.len(), |(b, _)| b);
        p.editor.insert_str(byte, &text);
        p.edited(Made::Whole, self.ctx.input(|i| i.time), None);
        let end = egui::text::CCursor::new(click.at + text.chars().count());
        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
        state.store(&self.ctx, id);
        p.focus = true;
    }

    /// Puts a line into the open pad at the cursor (on a line of its own), as if typed there: the place of
    /// a file put into the pad (pad_paste.rs). False when that pad isn't open now or can't take it.
    pub fn pad_insert_line(&mut self, pad: &str, line: &str) -> bool {
        let ctx = self.ctx.clone();
        let Some(p) = self.pads.open.as_mut().filter(|p| p.id() == pad && !p.info.read_only && p.looking.is_none()) else { return false };
        let id = egui::Id::unique(("pad-editor", pad));
        let state = egui::TextEdit::load_state(&ctx, id);
        let chars: Vec<char> = p.editor.chars().collect();
        let at = state.as_ref().and_then(|s| s.cursor.char_range()).map(|r| r.primary.index.0.max(r.secondary.index.0)).unwrap_or(chars.len()).min(chars.len());
        let before = if at > 0 && chars[at - 1] != '\n' { "\n" } else { "" };
        let after = if chars.get(at) == Some(&'\n') { "" } else { "\n" };
        let byte = p.editor.char_indices().nth(at).map(|(b, _)| b).unwrap_or(p.editor.len());
        let mut text = p.editor.clone();
        text.insert_str(byte, &format!("{before}{line}{after}"));
        if text.len() > MOST_TEXT {
            return false;
        }
        p.editor = text;
        p.edited(Made::Whole, ctx.input(|i| i.time), None);
        // The cursor goes to the end of the line put in.
        let end = egui::text::CCursor::new(at + before.len() + line.chars().count());
        let mut state = state.unwrap_or_default();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
        egui::TextEdit::store_state(&ctx, id, state);
        p.focus = true;
        true
    }

    // ───────────────────────── history ─────────────────────────

    fn pad_history(&mut self) {
        let Some(p) = &self.pads.open else { return };
        let id = p.id().to_string();
        if let Some(p) = &mut self.pads.open {
            p.history_asked = Some(Instant::now());
            p.history_stale = false;
        }
        self.get(net::url("/api/pad/versions", &[("pad", &id)]), move |app, r: Result<Vec<PadVersion>, String>| {
            let Some(p) = app.pads.open.as_mut().filter(|p| p.id() == id) else { return };
            match r {
                Ok(v) => p.history = Some(v),
                Err(e) => app.oops(e),
            }
        });
    }

    fn pad_look(&mut self, version: PadVersion) {
        let Some(p) = &self.pads.open else { return };
        let id = p.id().to_string();
        self.get(net::url("/api/pad/version", &[("pad", &id), ("version", &version.id)]), move |app, r: Result<Text, String>| {
            let Some(p) = app.pads.open.as_mut().filter(|p| p.id() == id) else { return };
            match r {
                Ok(t) => {
                    p.looking_marks = lines_not_in(&t.text, &p.editor);
                    p.looking = Some((version, t.text));
                }
                Err(e) => app.oops(e),
            }
        });
    }

    fn pad_restore(&mut self, version: &str) {
        let Some(p) = &self.pads.open else { return };
        let id = p.id().to_string();
        self.post("/api/pad/restore", &PadRef { pad: id.clone(), version: version.to_string() }, move |app, r: Result<(), String>| match r {
            Ok(()) => {
                if let Some(p) = app.pads.open.as_mut().filter(|p| p.id() == id) {
                    p.looking = None;
                }
                app.toast(t("Brought that version back. What was there is kept in the history."));
                app.pad_ask();
                app.pad_history();
            }
            Err(e) => app.oops(e),
        });
    }

    // ───────────────────────── the screen ─────────────────────────

    /// The big button at the top of the side list.
    pub fn pads_button(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        let active = self.place == Place::Pads;
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 44.0), Sense::click());
        let fill = if active { pal.accent_soft } else if resp.hovered() { pal.hover } else { pal.raised };
        ui.painter().rect(rect, CornerRadius::same(10), fill, Stroke::new(1.0, if active { pal.accent } else { pal.border }), StrokeKind::Inside);
        icons::draw(ui.painter(), Rect::from_min_size(Pos2::new(rect.min.x + 13.0, rect.center().y - 10.0), egui::vec2(20.0, 20.0)), Icon::Pencil, pal.accent);
        ui.painter().text(Pos2::new(rect.min.x + 44.0, rect.center().y), Align2::LEFT_CENTER, crate::lang::t("Scratchpad"), display(15.5), pal.text);
        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(crate::lang::t("Pads of plain text, kept by themselves, live in all your browsers"));
        resp.context_menu(|ui| {
            ui.set_width(230.0);
            self.hide_menu_row(ui, fileflop_shared::start::PADS);
        });
        if resp.clicked() {
            self.actions.push(crate::app::Action::Go(Place::Pads));
        }
    }

    pub fn pads_page(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        // The keys, taken before any field sees them: a new pad, and the pad above or below in the list.
        if self.dialog.is_none() && self.may().pad {
            let (new, step) = ui.input_mut(|i| {
                // (With Shift held too, the keys are left to the text.)
                if i.modifiers.shift {
                    return (false, 0);
                }
                let new = i.consume_key(egui::Modifiers::ALT, egui::Key::Enter);
                let step = if i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowDown) {
                    1
                } else if i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowUp) {
                    -1
                } else {
                    0
                };
                (new, step)
            });
            if new {
                self.pad_new("", "");
            }
            if step != 0 {
                self.pad_step(step);
            }
        }
        let new_tip = tf("New pad ({keys})", &[("keys", &keys_said(ui.ctx()).0)]);
        if self.pads.loaded && self.pads.list.is_empty() && self.pads.removed.is_empty() && self.pads.open.is_none() {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() * 0.28).max(20.0));
                let (r, _) = ui.allocate_exact_size(egui::vec2(44.0, 44.0), Sense::hover());
                icons::draw(ui.painter(), r, Icon::Pencil, pal.accent);
                ui.add_space(8.0);
                ui.label(RichText::new(t("No pads yet")).font(display(20.0)).color(pal.text));
                ui.label(RichText::new(t("A pad is a page of plain text. What you type is kept by itself,\nshows at once in every browser you have open, and keeps its history.")).font(font(13.5)).color(pal.subtle));
                ui.add_space(12.0);
                if primary_button(ui, t("New pad"), Some(Icon::Plus), None).on_hover_text(&new_tip).clicked() {
                    self.pad_new("", "");
                }
            });
            return;
        }
        let narrow = self.narrow;
        let list_only = narrow && (self.pads.show_list || self.pads.open.is_none());
        let full = ui.available_rect_before_wrap();
        // The list of pads is at the right, so the text starts where the eye already is (beside the side
        // list), and it folds away to leave the whole width to the pad. With no pad open it is always there.
        let wanted = self.settings.pads_list || self.pads.open.is_none() && self.pads.opening.is_none();
        let list_width = if list_only { full.width() } else if narrow || !wanted { 0.0 } else { LIST_WIDTH };
        if list_width > 0.0 {
            let rect = Rect::from_min_max(Pos2::new(full.max.x - list_width, full.min.y), full.max);
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| self.pads_list(ui));
        }
        // The pad's left edge can be pulled to the right: the files come back beside it (the split view).
        if !narrow && self.dialog.is_none() {
            let edge = Rect::from_min_max(Pos2::new(full.min.x - 14.0, full.min.y), Pos2::new(full.min.x - 1.0, full.max.y - 14.0));
            if let Some(x) = self.pad_edge(ui, edge, t("Pull to the right: your files beside the pad")) {
                if x > full.min.x + 60.0 {
                    self.settings.pads_split_width = full.max.x + 18.0 - x;
                    self.pad_to_split();
                }
            }
        }
        if !list_only {
            let right = full.max.x - if list_width > 0.0 { list_width + 14.0 } else { 0.0 };
            let rect = Rect::from_min_max(full.min, Pos2::new(right, full.max.y - 14.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                Frame::new().fill(pal.card).stroke(Stroke::new(1.0, pal.border)).corner_radius(CornerRadius::same(14)).inner_margin(Margin::same(14)).show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    self.pad_view(ui);
                });
            });
        }
        ui.allocate_rect(full, Sense::hover());
    }

    /// The edge between the files and the pad, to pull: a grip that shows under the pointer. Where the
    /// pointer is while it is pulled.
    fn pad_edge(&mut self, ui: &mut Ui, edge: Rect, tip: &str) -> Option<f32> {
        let pal = self.pal;
        let resp = ui.interact(edge, egui::Id::unique("pad-edge"), Sense::drag()).on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        let lit = resp.hovered() || resp.dragged();
        let grip = Rect::from_center_size(edge.center(), egui::vec2(4.0, if lit { 64.0 } else { 36.0 }));
        ui.painter().rect_filled(grip, CornerRadius::same(2), if lit { pal.accent } else { pal.border });
        if resp.drag_stopped() {
            self.save_settings();
        }
        let at = resp.interact_pointer_pos().filter(|_| resp.dragged()).map(|p| p.x);
        resp.on_hover_text(tip);
        at
    }

    /// The Scratchpad beside the files, from now on.
    fn pad_to_split(&mut self) {
        self.settings.pads_split = true;
        self.save_settings();
        let to = self.pads.from.take().unwrap_or_else(|| Place::Files(self.home.clone()));
        self.actions.push(crate::app::Action::Go(to));
    }

    /// The split view is shown now: asked for, room for it, and a place that has files beside it.
    pub fn pad_split_wanted(&self) -> bool {
        self.settings.pads_split && !self.narrow && self.may().pad && !matches!(self.place, Place::Pads | Place::Settings | Place::Panel)
    }

    /// The Scratchpad beside the files: the open pad, and at its right a strip with one mark for every pad.
    pub fn pads_split(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        if !self.pads.loaded && !std::mem::replace(&mut self.pads.asked, true) {
            self.pads_load();
        }
        if self.pads.loaded && self.pads.open.is_none() && self.pads.opening.is_none() {
            if let Some(first) = self.pads.list.first().map(|p| p.id.clone()) {
                self.pad_open(&first);
            }
        }
        let full = ui.available_rect_before_wrap();
        // The edge to pull: wider or narrower.
        let edge = Rect::from_min_max(Pos2::new(full.min.x - 13.0, full.min.y), Pos2::new(full.min.x - 1.0, full.max.y));
        if let Some(x) = self.pad_edge(ui, edge, t("Pull: more room for the pad, or for your files")) {
            self.settings.pads_split_width = full.max.x + 18.0 - x + 7.0;
        }
        let strip = Rect::from_min_max(Pos2::new(full.max.x - STRIP_WIDTH, full.min.y), full.max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(strip), |ui| self.pads_strip(ui));
        let rect = Rect::from_min_max(full.min, Pos2::new(strip.min.x - 8.0, full.max.y));
        self.pads.split_now = true;
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            Frame::new().fill(pal.card).stroke(Stroke::new(1.0, pal.border)).corner_radius(CornerRadius::same(14)).inner_margin(Margin::same(14)).show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                self.pad_view(ui);
            });
        });
        self.pads.split_now = false;
        ui.allocate_rect(full, Sense::hover());
    }

    /// Every pad as one small mark in its colour, with the first letter of its title.
    fn pads_strip(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        let open = self.pads.open.as_ref().map(|p| p.id().to_string());
        let (mut chosen, mut new) = (None, false);
        let mut colour = None;
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.add_space(4.0);
            new = icon_button(ui, Icon::Plus, &tf("New pad ({keys})", &[("keys", &keys_said(ui.ctx()).0)]), &pal, false, true).clicked();
            ScrollArea::vertical().id_salt("pads-strip").auto_shrink([false, false]).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    for pad in &self.pads.list {
                        let active = open.as_deref() == Some(pad.id.as_str());
                        let (rect, resp) = ui.allocate_exact_size(egui::vec2(34.0, 34.0), Sense::click());
                        let own = self.settings.pad_colors.get(&pad.id).and_then(|n| crate::theme::pad_color(*n));
                        let fill = own.unwrap_or(if resp.hovered() { pal.hover } else { pal.raised });
                        let p = ui.painter();
                        p.rect(rect.shrink(2.0), CornerRadius::same(9), fill, Stroke::new(1.0, if own.is_some() { fill } else { pal.border }), StrokeKind::Inside);
                        if active {
                            p.rect_stroke(rect, CornerRadius::same(11), Stroke::new(2.0, pal.accent), StrokeKind::Inside);
                        }
                        let letter = pad.title.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "·".into());
                        // (On a colour: white or dark, whichever reads.)
                        let ink = match own {
                            Some(c) if (c.r() as u32 * 30 + c.g() as u32 * 59 + c.b() as u32 * 11) / 100 > 165 => egui::Color32::from_rgb(30, 30, 34),
                            Some(_) => egui::Color32::WHITE,
                            None => pal.text,
                        };
                        p.text(rect.center(), Align2::CENTER_CENTER, letter, font(13.5), ink);
                        if pad.pinned {
                            p.circle_filled(rect.right_top() + egui::vec2(-4.0, 4.0), 3.0, pal.accent);
                        }
                        resp.context_menu(|ui| {
                            if let Some(n) = pad_colour_menu(ui, self.settings.pad_colors.get(&pad.id).copied().unwrap_or(0), &pal) {
                                colour = Some((pad.id.clone(), n));
                            }
                        });
                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(&pad.title).clicked() {
                            chosen = Some(pad.id.clone());
                        }
                    }
                });
            });
        });
        if new {
            self.pad_new("", "");
        }
        if let Some((id, n)) = colour {
            self.pad_colour(&id, n);
        }
        if let Some(id) = chosen {
            self.pad_open(&id);
        }
    }

    /// Gives a pad a colour (0: none). It is the person's own choice, also for a pad someone shared.
    fn pad_colour(&mut self, id: &str, n: u8) {
        if n == 0 {
            self.settings.pad_colors.remove(id);
        } else {
            self.settings.pad_colors.insert(id.to_string(), n);
        }
        // (Colours of pads that are gone don't pile up.)
        if self.pads.loaded {
            let (list, removed) = (&self.pads.list, &self.pads.removed);
            self.settings.pad_colors.retain(|k, _| list.iter().chain(removed.iter()).any(|p| &p.id == k));
        }
        self.save_settings();
    }

    /// The pads removed in the last month, each with "Bring back".
    fn pads_removed(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        if soft_button(ui, t("Back to the pads"), Some(Icon::Left), &pal, false).clicked() {
            self.pads.show_removed = false;
        }
        ui.add_space(10.0);
        caption(ui, t("Removed pads"), &pal);
        ui.add_space(4.0);
        ui.label(RichText::new(t("A removed pad stays here for 30 days, with its history. Then it is gone for good.")).font(font(12.0)).color(pal.faint));
        ui.add_space(8.0);
        let mut back = None;
        ScrollArea::vertical().id_salt("pads-removed").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            for pad in &self.pads.removed {
                Frame::new().fill(pal.card).stroke(Stroke::new(1.0, pal.border)).corner_radius(CornerRadius::same(11)).inner_margin(Margin::symmetric(12, 9)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 3.0;
                    let width = ui.available_width();
                    for (text, f, ink) in [(pad.title.as_str(), font(14.5), pal.text), (pad.preview.lines().next().unwrap_or(""), font(12.5), pal.subtle)] {
                        let g = elided(ui.painter(), text, f, ink, width);
                        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, g.size().y), Sense::hover());
                        ui.painter().galley(rect.min, g, ink);
                    }
                    ui.label(RichText::new(tf("Removed {when} · {size}", &[("when", &model::human_time(pad.changed).to_lowercase()), ("size", &model::human_size(pad.size))])).font(font(11.5)).color(pal.faint));
                    ui.add_space(3.0);
                    if soft_button(ui, t("Bring back"), Some(Icon::Restore), &pal, false).clicked() {
                        back = Some(pad.id.clone());
                    }
                });
            }
        });
        if let Some(name) = back {
            self.pad_bring_back(&name);
        }
    }

    fn pads_list(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        let narrow = self.narrow;
        if self.pads.show_removed {
            return self.pads_removed(ui);
        }
        // A quiet head: the page's one loud button is "New" in the side list.
        let mut new = false;
        // (On the line of the pad's title.)
        ui.add_space(9.0);
        ui.horizontal(|ui| {
            ui.add_space(2.0);
            let (new_key, step_keys) = keys_said(ui.ctx());
            ui.label(RichText::new(t("Pads")).font(display(15.0)).color(pal.text)).on_hover_text(tf("{keys} open the pad above or below.", &[("keys", &step_keys)]));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                new = icon_button(ui, Icon::Plus, &tf("New pad ({keys})", &[("keys", &new_key)]), &pal, false, true).clicked();
            });
        });
        if new {
            self.pad_new("", "");
        }
        ui.add_space(4.0);
        // A field to find a pad (none with a single pad).
        if self.pads.list.len() > 1 {
            ui.add_space(2.0);
            ui.add(egui::TextEdit::singleline(&mut self.pads.filter).font(font(13.5)).desired_width(f32::INFINITY).margin(Margin::symmetric(8, 5)).hint_text(t("Find in all pads")));
            ui.add_space(8.0);
        } else if self.pads.loaded {
            self.pads.filter.clear();
        }
        self.pad_find_tick(ui.ctx());
        let open = self.pads.open.as_ref().map(|p| p.id().to_string());
        // The open pad's card shows what is in the editor now, not what the list said when it was read.
        if let Some(p) = &self.pads.open {
            if let Some(card) = self.pads.list.iter_mut().find(|c| c.id == p.id()) {
                if card.size != p.editor.len() as u64 {
                    card.size = p.editor.len() as u64;
                    card.preview = p.editor.lines().find(|l| !l.trim().is_empty()).unwrap_or("").chars().take(200).collect();
                    card.changed = model::now();
                }
            }
        }
        let mut chosen = None;
        let mut pin = None;
        let mut colour = None;
        let (mut share, mut remove) = (None, None);
        let may_share = self.may().share;
        let pads = self.pads_shown();
        // Room below the pads for the way to the removed ones.
        let foot = if self.pads.removed.is_empty() { 0.0 } else { 56.0 };
        ScrollArea::vertical().id_salt("pads").auto_shrink([false, false]).max_height((ui.available_height() - foot).max(60.0)).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            for pad in &pads {
                let active = open.as_deref() == Some(pad.id.as_str());
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 78.0), Sense::click());
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                // The pin at the top right: shown on a pinned pad, and on the others while the pointer is over them.
                let pin_rect = Rect::from_min_size(Pos2::new(rect.max.x - 32.0, rect.min.y + 5.0), egui::vec2(26.0, 26.0));
                // (Only one's own pad: someone else's, shared, keeps the place its owner gave it.)
                let own = pad.from.is_empty();
                let pin_resp = ui.interact(pin_rect, egui::Id::unique(("pad-pin", &pad.id)), if own { Sense::click() } else { Sense::hover() });
                // Beside it, on one's own pad: remove it, and share it (for who may share).
                let small = |n: f32| Rect::from_min_size(Pos2::new(pin_rect.min.x - n * 28.0, pin_rect.min.y), pin_rect.size());
                let side = |ui: &mut Ui, rect: Rect, what: &str, on: bool| ui.interact(rect, egui::Id::unique((what, &pad.id)), if on { Sense::click() } else { Sense::hover() });
                let bin_resp = side(ui, small(1.0), "pad-bin", own);
                let share_resp = side(ui, small(2.0), "pad-share", own && may_share);
                let over = resp.hovered() || pin_resp.hovered() || bin_resp.hovered() || share_resp.hovered();
                let p = ui.painter();
                let fill = if active { pal.accent_soft } else if over { pal.hover } else { pal.card };
                p.rect(rect, CornerRadius::same(11), fill, Stroke::new(1.0, if active { pal.accent } else { pal.border }), StrokeKind::Inside);
                // (A narrow window may have no pointer to hover with: the pin is always there.)
                let tools = own && (over || narrow);
                if tools {
                    for (r, icon, on) in [(&bin_resp, Icon::Trash, true), (&share_resp, Icon::People, may_share)] {
                        if !on {
                            continue;
                        }
                        if r.hovered() {
                            p.rect_filled(r.rect, CornerRadius::same(7), if active { pal.card } else { pal.raised });
                        }
                        let ink = if !r.hovered() { pal.faint } else if icon == Icon::Trash { pal.danger } else { pal.text };
                        icons::draw(p, r.rect.shrink(5.0), icon, ink);
                    }
                }
                if own && (pad.pinned || over || narrow) {
                    if pin_resp.hovered() {
                        p.rect_filled(pin_rect, CornerRadius::same(7), if active { pal.card } else { pal.raised });
                    }
                    let ink = if pad.pinned { pal.accent } else if pin_resp.hovered() { pal.text } else { pal.faint };
                    icons::draw(p, pin_rect.shrink(5.0), Icon::Pin, ink);
                }
                if own && pin_resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(if pad.pinned { t("Unpin: back among the others") } else { t("Pin to the top of the list") }).clicked() {
                    pin = Some((pad.id.clone(), !pad.pinned));
                }
                if own && bin_resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(t("Remove this pad…")).clicked() {
                    remove = Some((pad.id.clone(), pad.title.clone()));
                }
                if own && may_share && share_resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(t("Share with people…")).clicked() {
                    share = Some(pad.clone());
                }
                // Its colour, as a bar along the left edge.
                if let Some(c) = self.settings.pad_colors.get(&pad.id).and_then(|n| crate::theme::pad_color(*n)) {
                    p.rect_filled(Rect::from_min_max(Pos2::new(rect.min.x + 3.0, rect.min.y + 10.0), Pos2::new(rect.min.x + 7.0, rect.max.y - 10.0)), CornerRadius::same(2), c);
                }
                resp.context_menu(|ui| {
                    if let Some(n) = pad_colour_menu(ui, self.settings.pad_colors.get(&pad.id).copied().unwrap_or(0), &pal) {
                        colour = Some((pad.id.clone(), n));
                    }
                });
                let width = rect.width() - 24.0;
                // (The title gives way to the buttons while they show.)
                let beside = if tools { 24.0 + if may_share { 56.0 } else { 28.0 } } else { 24.0 };
                let g = elided(p, &pad.title, font(14.5), pal.text, width - beside);
                p.galley(rect.min + egui::vec2(12.0, 9.0), g, pal.text);
                let y = rect.min.y + 31.0;
                if let Some(line) = self.pad_found_line(pad).or_else(|| pad.preview.lines().next().map(String::from)) {
                    let g = elided(p, &line, font(12.5), pal.subtle, width);
                    p.galley(Pos2::new(rect.min.x + 12.0, y), g, pal.subtle);
                }
                let when = format!("{} · {}", model::human_time(pad.changed), model::human_size(pad.size));
                let when = p.text(Pos2::new(rect.min.x + 12.0, rect.max.y - 15.0), Align2::LEFT_CENTER, when, font(11.5), pal.faint);
                crate::pad_share::draw_card_note(p, rect, when.max.x, pad, &pal);
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    chosen = Some(pad.id.clone());
                }
            }
            if let Some(words) = self.pad_find_note(pads.is_empty()) {
                ui.add_space(6.0);
                ui.add(egui::Label::new(RichText::new(words).font(font(13.0)).color(pal.subtle)).wrap());
            }
        });
        if let Some((id, on)) = pin {
            self.pad_pin(&id, on);
        }
        if let Some((id, n)) = colour {
            self.pad_colour(&id, n);
        }
        if let Some((pad, title)) = remove {
            self.dialog = Some(Dialog::PadRemove { pad, title });
        }
        if let Some(info) = share {
            self.pad_ask_share_of(info);
        }
        if foot > 0.0 {
            ui.add_space(6.0);
            let n = self.pads.removed.len();
            if soft_button(ui, &tf("Removed pads ({n})", &[("n", &n)]), Some(Icon::Trash), &pal, false).on_hover_text(t("Pads you removed in the last 30 days. They can be brought back.")).clicked() {
                self.pads.show_removed = true;
            }
        }
        if let Some(id) = chosen {
            self.pad_open(&id);
        }
    }

    fn pad_view(&mut self, ui: &mut Ui) {
        let me = self.user.as_ref().map(|u| u.id.clone()).unwrap_or_default();
        let may_upload = self.may().upload;
        let may_share = self.may().share;
        let pal = self.pal;
        // (Beside the files there is as little room as in a narrow window: the short top line.)
        let split = self.pads.split_now;
        let narrow = self.narrow || split;
        let can_split = !self.narrow && !split;
        // Too little room for one top line (beside the files, or on a phone): what is done with the pad gets
        // a line of its own above the title. (One line would push the text off the screen's left edge.)
        let stacked = split || (narrow && ui.available_width() < STACK_UNDER);
        let (mut to_split, mut to_full, mut hide) = (false, false, false);
        let may_download = self.may().download;
        let mut download = false;
        let list_shown = self.settings.pads_list;
        // How the text is shown: wrapped or not, and how big (the menu in the top line).
        let wrap = self.settings.pads_wrap;
        let size_choice = self.settings.pads_size;
        let size = fileflop_shared::meta::pad_text_size(size_choice);
        let preview = self.settings.pads_preview;
        let mut view: Option<View> = None;
        let (mut fold, mut new) = (false, false);
        let Some(pad) = self.pads.open.as_mut() else {
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new(if self.pads.opening.is_some() || !self.pads.loaded { t("Opening…") } else { t("Choose a pad from the list, or make a new one.") }).font(font(14.0)).color(pal.subtle));
            });
            return;
        };
        let (mut rename, mut history, mut to_file, mut remove, mut back) = (false, false, false, false, false);
        // A pad someone shared: only its owner renames, removes, shares it or sees its history (pad_share.rs).
        let info = pad.info.clone();
        let (owner, read_only) = (info.from.is_empty(), info.read_only);
        let (mut share, mut quit) = (false, false);
        let mut copied = false;
        if !owner {
            pad.focus_title = false;
        }
        // Ctrl+F (Cmd+F on a Mac) puts the cursor in the find field of the top line; Esc ends the looking.
        // (Beside the files the keys are the files'.)
        if !split && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
            pad.find.focus = true;
        }
        if stacked {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.label(RichText::new(t("Scratchpad")).font(font(12.5)).color(pal.faint));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if split {
                        hide = icon_button(ui, Icon::Close, t("Close the Scratchpad here (the button in the side list opens it)"), &pal, false, true).clicked();
                        to_full = icon_button(ui, Icon::Open, t("The whole view for the Scratchpad"), &pal, false, true).clicked();
                        ui.add_space(6.0);
                    }
                    if owner {
                        remove = icon_button(ui, Icon::Trash, t("Remove this pad"), &pal, false, true).clicked();
                        share = may_share && icon_button(ui, Icon::People, t("Share with people…"), &pal, !info.shared_with.is_empty(), true).clicked();
                    } else {
                        quit = icon_button(ui, Icon::Exit, t("Leave: take it out of your list"), &pal, false, true).clicked();
                    }
                    to_file = may_upload && icon_button(ui, Icon::Move, t("Save a copy in your files…"), &pal, false, true).clicked();
                    download = may_download && icon_button(ui, Icon::Download, t("Download this pad as a file"), &pal, false, true).clicked();
                    if owner {
                        history = icon_button(ui, Icon::Clock, if pad.history_open { t("Hide the history") } else { t("Show the history") }, &pal, pad.history_open, true).clicked();
                    }
                });
            });
        }
        // The top line: the title, looking for words, what can be done with the pad, and a save that failed.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if narrow && !split && icon_button(ui, Icon::Left, t("All pads"), &pal, false, true).clicked() {
                back = true;
            }
            let buttons = if stacked {
                // (The eye and the copy; the rest is in the line above.)
                2.0 * 36.0 + 48.0
            } else {
                (if can_split { 40.0 } else { 0.0 }) + (if owner && may_share { 5.0 } else if owner { 4.0 } else { 3.0 } + if may_download { 1.0 } else { 0.0 }) * 36.0 + 8.0 + if narrow { 40.0 } else if list_shown { 46.0 + 96.0 } else { 86.0 + 96.0 }
            };
            // Only said when it goes wrong: a pad keeps itself, and "Saving…" at every letter only flickered.
            let state = pad.problem.as_ref().map(|e| tf("Not saved: {reason}", &[("reason", e)]));
            let state_width = if state.is_none() { 0.0 } else if narrow { 60.0 } else { 220.0 };
            // Looking for words: a small field in this line, with the count and the arrows once something is typed.
            let finding = !pad.find.query.is_empty();
            // (It gives way to the title where the line is short.)
            let find_field = if narrow { 96.0 } else { (ui.available_width() - buttons - state_width - 22.0 - 200.0).clamp(140.0, 230.0) };
            let find_width = find_field + 22.0 + if !finding { 0.0 } else if narrow { 76.0 } else { 176.0 };
            let title_width = (ui.available_width() - buttons - state_width - find_width).max(80.0);
            let fixed_title = pad.title.clone();
            let mut fixed_title = fixed_title.as_str();
            let title_text: &mut dyn egui::TextBuffer = if owner { &mut pad.title } else { &mut fixed_title };
            let r = ui.add(egui::TextEdit::singleline(title_text).font(display(18.0)).frame(Frame::NONE).desired_width(title_width).char_limit(MOST_TITLE).hint_text(t("Title")));
            if std::mem::take(&mut pad.focus_title) {
                r.request_focus();
                // A name nobody chose yet is selected, so typing takes its place.
                if pad.select_title {
                    select_name(&r, &pad.title);
                }
            }
            rename = r.lost_focus();
            // Enter in the title goes on to the text.
            if rename && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                pad.focus = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if can_split {
                    to_split = icon_button(ui, Icon::Columns, t("Beside your files: the pad stays while you browse"), &pal, false, true).clicked();
                    ui.add_space(2.0);
                }
                if !narrow {
                    // The list of pads folds away; while it is away, a new pad is made from here.
                    fold = icon_button(ui, Icon::List, if list_shown { t("Hide the list of pads") } else { t("Show the list of pads") }, &pal, list_shown, true).clicked();
                    if !list_shown {
                        new = icon_button(ui, Icon::Plus, &tf("New pad ({keys})", &[("keys", &keys_said(ui.ctx()).0)]), &pal, false, true).clicked();
                    }
                    ui.add_space(6.0);
                }
                // The whole text to the clipboard: the one thing a pad is most used for, so it has its word on it.
                let copy_now = if narrow {
                    icon_button(ui, Icon::Copy, t("Copy the text"), &pal, false, true)
                } else {
                    soft_button(ui, t("Copy"), Some(Icon::Copy), &pal, false).on_hover_text("Copy the whole text of this pad")
                };
                if copy_now.clicked() {
                    ui.ctx().copy_text(pad.editor.clone());
                    copied = true;
                }
                if !stacked {
                    if owner {
                        remove = icon_button(ui, Icon::Trash, t("Remove this pad"), &pal, false, true).clicked();
                        share = may_share && icon_button(ui, Icon::People, t("Share with people…"), &pal, !info.shared_with.is_empty(), true).clicked();
                    } else {
                        quit = icon_button(ui, Icon::Exit, t("Leave: take it out of your list"), &pal, false, true).clicked();
                    }
                    to_file = may_upload && icon_button(ui, Icon::Move, t("Save a copy in your files…"), &pal, false, true).clicked();
                    download = may_download && icon_button(ui, Icon::Download, t("Download this pad as a file"), &pal, false, true).clicked();
                    if owner {
                        history = icon_button(ui, Icon::Clock, if pad.history_open { t("Hide the history") } else { t("Show the history") }, &pal, pad.history_open, true).clicked();
                    }
                }
                // How the text is shown, in one small menu.
                // (Lit while the preview shows, which in a narrow space is in place of the text.)
                let b = icon_button(ui, Icon::Eye, t("How the text is shown"), &pal, preview, true);
                egui::Popup::menu(&b).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                    ui.set_width(220.0);
                    ui.spacing_mut().item_spacing.y = 1.0;
                    if crate::views::menu_toggle(ui, wrap, t("Wrap long lines"), &pal) {
                        view = Some(View::Wrap(!wrap));
                    }
                    if crate::views::menu_toggle(ui, preview, t("Preview as Markdown"), &pal) {
                        view = Some(View::Preview(!preview));
                    }
                    menu_line(ui, &pal);
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        ui.label(RichText::new(t("Text size")).font(font(12.0)).color(pal.faint));
                    });
                    ui.add_space(2.0);
                    for (n, label) in [(0u8, t("Small")), (1, t("Normal")), (2, t("Large"))] {
                        if menu_choice(ui, size_choice == n, label, &pal) {
                            view = Some(View::Size(n));
                        }
                    }
                });
                ui.add_space(6.0);
                // (From the right: the field, which stays where it is; then the arrows and the count beside it.)
                let find = &mut pad.find;
                let can = pad.looking.is_none();
                let find_id = egui::Id::unique("pad-find");
                let r = ui.add_enabled(can, egui::TextEdit::singleline(&mut find.query).id(find_id).font(font(13.5)).desired_width(find_field).margin(egui::Margin::symmetric(10, 7)).hint_text(t("Find in this pad")));
                let r = r.on_hover_text(t("Find in this pad (Ctrl+F). Enter: the next one. Esc: stop looking."));
                if std::mem::take(&mut find.focus) && can {
                    r.request_focus();
                    // The words from last time are selected, so typing takes their place.
                    let mut state = egui::TextEdit::load_state(ui.ctx(), find_id).unwrap_or_default();
                    let at = |i: usize| egui::text::CCursor::new(i);
                    state.cursor.set_char_range(Some(egui::text::CCursorRange::two(at(0), at(find.query.chars().count()))));
                    egui::TextEdit::store_state(ui.ctx(), find_id, state);
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    find.step = if ui.input(|i| i.modifiers.shift) { -1 } else { 1 };
                    r.request_focus();
                }
                if r.changed() {
                    find.at = 0;
                    find.go = true;
                }
                if finding && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    find.close = true;
                }
                if finding {
                    let some = !find.hits.is_empty();
                    if icon_button(ui, Icon::Down, t("The next one (Enter)"), &pal, false, some).clicked() {
                        find.step = 1;
                    }
                    if icon_button(ui, Icon::Up, t("The one before (Shift+Enter)"), &pal, false, some).clicked() {
                        find.step = -1;
                    }
                    if !narrow {
                        let count = if find.hits.is_empty() {
                            t("Not in this pad").to_string()
                        } else if find.hits.len() >= MOST_FINDS {
                            tf("{n} of {most} or more", &[("n", &(find.at + 1)), ("most", &MOST_FINDS)])
                        } else {
                            tf("{n} of {all}", &[("n", &(find.at + 1)), ("all", &find.hits.len())])
                        };
                        ui.label(RichText::new(count).font(font(12.5)).color(pal.subtle));
                        ui.add_space(2.0);
                    }
                }
                find.open = !find.query.is_empty();
                ui.add_space(4.0);
                if let Some(state) = &state {
                    let g = elided(ui.painter(), state, font(12.5), pal.danger, ui.available_width().max(20.0));
                    let (rect, resp) = ui.allocate_exact_size(g.size(), Sense::hover());
                    ui.painter().galley(rect.min, g, pal.danger);
                    resp.on_hover_text(t("Fileflop keeps trying. What you typed stays on this page meanwhile."));
                }
            });
        });
        // A shared pad: from whom, or with whom (the owner's opens the share dialog).
        if crate::pad_share::shared_line(ui, &info, &pal) && may_share {
            share = true;
        }
        ui.add_space(6.0);
        let (line, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
        ui.painter().rect_filled(line, 0.0, pal.border);
        ui.add_space(8.0);

        let mut look = None;
        let (mut bring_back, mut copy, mut leave) = (false, false, false);
        let body = ui.available_rect_before_wrap();
        // (Where the history takes the whole width, a version that is looked at takes its place.)
        let history_width = if !pad.history_open || (narrow && pad.looking.is_some()) { 0.0 } else if narrow { body.width() } else { HISTORY_WIDTH };
        let text_rect = Rect::from_min_max(body.min, Pos2::new(body.max.x - if history_width > 0.0 { history_width + 12.0 } else { 0.0 }, body.max.y));
        // A quiet line under the text with its count of words (always there, so nothing moves when it changes).
        let foot = (pad.looking.is_none() && text_rect.width() > 60.0).then(|| Rect::from_min_max(Pos2::new(text_rect.min.x, text_rect.max.y - FOOT), text_rect.max));
        let text_rect = if foot.is_some() { Rect::from_min_max(text_rect.min, Pos2::new(text_rect.max.x, text_rect.max.y - FOOT - 4.0)) } else { text_rect };
        // What is selected in the text: its words and characters.
        let mut selected: Option<(usize, usize)> = None;
        // The Markdown preview: on the right half, or in place of the text when there is no room for both.
        let preview_on = preview && pad.looking.is_none() && text_rect.width() > 60.0;
        let both = preview_on && text_rect.width() >= BOTH_FROM;
        let (edit_rect, preview_rect) = if both {
            let middle = text_rect.center().x;
            (Rect::from_min_max(text_rect.min, Pos2::new(middle - 12.0, text_rect.max.y)), Some(Rect::from_min_max(Pos2::new(middle + 12.0, text_rect.min.y), text_rect.max)))
        } else if preview_on {
            (Rect::NOTHING, Some(text_rect))
        } else {
            (text_rect, None)
        };
        if !ui.input(|i| i.pointer.any_down() || i.pointer.any_released()) {
            let id = egui::Id::unique(("pad-editor", pad.client.pad.as_str()));
            let range = || egui::TextEdit::load_state(ui.ctx(), id).and_then(|s| s.cursor.char_range());
            pad.had_cursor = ui.memory(|m| m.has_focus(id)).then(range);
        }
        // A box of a check line that was clicked (in the text or in the preview): where its "[" is, in characters.
        let mut tick: Option<usize> = None;
        if let Some(rect) = preview_rect {
            let mark = mark_of(&pad.editor);
            if pad.preview.as_ref().map(|(m, _)| *m) != Some(mark) {
                pad.preview = Some((mark, crate::markdown::parse(&pad.editor)));
            }
            let blocks = pad.preview.as_ref().map(|(_, b)| b.as_slice()).unwrap_or_default();
            let mut ticked = None;
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                ScrollArea::vertical().id_salt("pad-preview").auto_shrink([false, false]).show(ui, |ui| {
                    if blocks.is_empty() {
                        ui.label(RichText::new(t("Nothing to show yet: the pad is empty.")).font(font(13.5)).color(pal.faint));
                    }
                    crate::markdown::show(ui, blocks, &mut crate::markdown::Look { pal, pictures: &mut |_: &str| crate::markdown::Pic::No, ticked: Some(&mut ticked) });
                });
            });
            // (The preview says where in bytes; the text is counted in characters.)
            if let Some(byte) = ticked.filter(|b| pad.editor.is_char_boundary(*b)) {
                tick = Some(pad.editor[..byte].chars().count());
            }
            if both {
                ui.painter().vline(text_rect.center().x, text_rect.y_range(), Stroke::new(1.0, pal.border));
            }
        }
        if edit_rect.width() > 60.0 {
            ui.scope_builder(egui::UiBuilder::new().max_rect(edit_rect), |ui| {
                if let Some((version, text)) = &pad.looking {
                    // An earlier version: look only.
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let marked = pad.looking_marks.iter().filter(|m| **m).count();
                        let differs = match marked {
                            0 => t("Every line of it is in the pad now.").to_string(),
                            1 => t("The marked line isn't in the pad now.").to_string(),
                            n => tf("The {n} marked lines aren't in the pad now.", &[("n", &n)]),
                        };
                        ui.label(RichText::new(tf("As it was {when}. Look only. {differs}", &[("when", &model::full_time(version.at)), ("differs", &differs)])).font(font(13.0)).color(pal.subtle));
                        bring_back = soft_button(ui, t("Bring this back"), Some(Icon::Restore), &pal, false).clicked();
                        copy = soft_button(ui, t("Copy to a new pad"), Some(Icon::Copy), &pal, false).clicked();
                        leave = soft_button(ui, t("Back to the pad"), None, &pal, false).clicked();
                    });
                    ui.add_space(6.0);
                    ScrollArea::vertical().id_salt("pad-version").auto_shrink([false, false]).show(ui, |ui| {
                        let mut job = egui::text::LayoutJob::default();
                        job.wrap.max_width = ui.available_width();
                        for (i, line) in text.split_inclusive('\n').enumerate() {
                            let background = if pad.looking_marks.get(i) == Some(&true) { pal.accent_soft } else { egui::Color32::TRANSPARENT };
                            job.append(line, 0.0, egui::TextFormat { font_id: mono(13.5), color: pal.text, background, ..Default::default() });
                        }
                        // (Look only: the words can be selected and copied.)
                        ui.add(egui::Label::new(job).selectable(true));
                    });
                    return;
                }
                let id = egui::Id::unique(("pad-editor", pad.client.pad.as_str()));
                if pad.find.open {
                    let find = &mut pad.find;
                    let (step, close) = (std::mem::take(&mut find.step), std::mem::take(&mut find.close));
                    // The finds are made anew when the words or the text changed.
                    let made_from = (find.query.clone(), mark_of(&pad.editor));
                    if find.made_from != made_from {
                        find.hits = find_all(&pad.editor, &find.query);
                        find.len = find.query.chars().count();
                        find.at = find.at.min(find.hits.len().saturating_sub(1));
                        find.made_from = made_from;
                    }
                    if step != 0 && !find.hits.is_empty() {
                        let n = find.hits.len() as i32;
                        find.at = ((find.at as i32 + step).rem_euclid(n)) as usize;
                        find.go = true;
                    }
                    if close {
                        find.open = false;
                        find.query.clear();
                        pad.focus = true;
                        // The cursor stays at what was found.
                        if let (Some(start), Some(mut state)) = (find.hits.get(find.at), egui::TextEdit::load_state(ui.ctx(), id)) {
                            let at = |i: usize| egui::text::CCursor::new(i);
                            state.cursor.set_char_range(Some(egui::text::CCursorRange::two(at(*start), at(*start + find.len))));
                            egui::TextEdit::store_state(ui.ctx(), id, state);
                        }
                    }
                }
                // The cursor follows what was typed elsewhere.
                if !pad.cursor_moves.is_empty() {
                    if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
                        if let Some(mut range) = state.cursor.char_range() {
                            for op in &pad.cursor_moves {
                                range.primary.index = egui::text::CharIndex(moved(op, range.primary.index.0));
                                range.secondary.index = egui::text::CharIndex(moved(op, range.secondary.index.0));
                            }
                            state.cursor.set_char_range(Some(range));
                            egui::TextEdit::store_state(ui.ctx(), id, state);
                        }
                    }
                    if let Some(c) = self.pads.copied.take() {
                        self.pads.copied = if c.pad == pad.client.pad { c.moved(&pad.cursor_moves, &pad.editor) } else { Some(c) };
                    }
                    pad.cursor_moves.clear();
                }
                // Undo and redo, before the text area sees the keys (its own would put back a whole old
                // text, over what came from elsewhere).
                if !read_only && ui.memory(|m| m.has_focus(id)) {
                    let (redo, undo) = ui.input_mut(|i| {
                        // (The one with Shift first: Cmd+Z would match it too.)
                        let redo = i.count_and_consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Z) + i.count_and_consume_key(egui::Modifiers::COMMAND, egui::Key::Y);
                        (redo, i.count_and_consume_key(egui::Modifiers::COMMAND, egui::Key::Z))
                    });
                    for _ in 0..undo {
                        pad.take_step(ui.ctx(), true, false);
                    }
                    for _ in 0..redo {
                        pad.take_step(ui.ctx(), false, false);
                    }
                }
                // Room on the left for the line numbers: as wide as the highest one.
                let lines = pad.editor.bytes().filter(|b| *b == b'\n').count() + 1;
                let digits = lines.to_string().len().max(2) as f32;
                let number_font = mono((size - 1.5).max(11.0));
                let gutter = digits * number_font.size * 0.62 + 16.0;
                let scroll = if wrap { ScrollArea::vertical() } else { ScrollArea::both() };
                let text_left = ui.max_rect().min.x;
                scroll.id_salt("pad-text").auto_shrink([false, false]).show(ui, |ui| {
                    let rows = ((ui.available_height() / (size * 1.34)) as usize).max(6);
                    // (The numbers stay at the left edge of the pad when the text scrolls sideways.)
                    let left = text_left;
                    // (Shared to read only: the text can be selected and copied, not changed.)
                    let fixed = read_only.then(|| std::mem::take(&mut pad.editor));
                    let mut fixed_text = fixed.as_deref().unwrap_or("");
                    let text: &mut dyn egui::TextBuffer = if fixed.is_some() { &mut fixed_text } else { &mut pad.editor };
                    let out = ui
                        .horizontal_top(|ui| {
                            ui.add_space(gutter);
                            let mut layouter = |ui: &Ui, buf: &dyn egui::TextBuffer, width: f32| {
                                let mut job = egui::text::LayoutJob::simple(buf.as_str().to_string(), mono(size), pal.text, if wrap { width } else { f32::INFINITY });
                                job.keep_trailing_whitespace = true;
                                ui.fonts_mut(|f| f.layout_job(job))
                            };
                            egui::TextEdit::multiline(text)
                                .id(id)
                                .font(mono(size))
                                .frame(Frame::NONE)
                                .desired_width(f32::INFINITY)
                                .desired_rows(rows)
                                .lock_focus(true)
                                .layouter(&mut layouter)
                                .hint_text(t("Type here. It is kept by itself."))
                                .show(ui)
                        })
                        .inner;
                    if let Some(t) = fixed {
                        pad.editor = t;
                    }
                    follow_selection(ui, &out, !wrap, gutter);
                    let r = &out.response;
                    #[cfg(any(test, target_arch = "wasm32"))]
                    if !read_only && r.enabled() {
                        let mut area = r.interact_rect.intersect(edit_rect);
                        area.min.x = area.min.x.max(left + gutter);
                        self.pads.hit = Some(PadHit { area, layer: r.layer_id, origin: out.galley_pos, galley: out.galley.clone() });
                    }
                    // Selecting with the mouse copies, when the person chose that (My settings). Keys and fingers don't.
                    let (pressed, released, keys, touch) = ui.input(|i| (
                        i.pointer.primary_pressed(),
                        i.pointer.primary_released(),
                        // (The keys that copy leave the selection what it was, and so do Shift, Ctrl, Alt and Cmd
                        // themselves, which the browser reports as keys before the letter.)
                        i.events.iter().any(|e| matches!(e, egui::Event::Key { key, pressed: true, modifiers, .. }
                            if !(modifiers.command && matches!(key, egui::Key::C | egui::Key::Insert))
                                && !matches!(key, egui::Key::ShiftLeft | egui::Key::ShiftRight | egui::Key::ControlLeft | egui::Key::ControlRight
                                    | egui::Key::AltLeft | egui::Key::AltRight | egui::Key::SuperLeft | egui::Key::SuperRight))),
                        i.any_touches() || i.events.iter().any(|e| matches!(e, egui::Event::Touch { .. })),
                    ));
                    if pressed {
                        self.pads.pressed_at = ui.input(|i| i.pointer.press_origin()).map(|p| p - out.galley_pos);
                        // (What the press did is in the stored state; `out` has the selection from before it.)
                        self.pads.press_selected = r.is_pointer_button_down_on() && egui::TextEdit::load_state(ui.ctx(), id).and_then(|s| s.cursor.char_range()).is_some_and(|c| !c.is_empty());
                        self.pads.touching = false;
                    }
                    self.pads.touching |= touch;
                    if pressed || keys {
                        self.pads.copied = None;
                    }
                    // A plain click copies nothing, also one that slips a few points and selects a letter by accident,
                    // however long the button was held. So a plain drag counts from farther than that, over the
                    // text: what scrolled under a still mouse counts too.
                    let far = || self.pads.pressed_at.zip(ui.input(|i| i.pointer.interact_pos())).is_none_or(|(a, b)| (a - (b - out.galley_pos)).length() > SLIP);
                    // A press on the text that selected by itself (a second or third one, or with Shift) always counts:
                    // egui calls it a click, a drag or, when held long with nothing drawn meanwhile, neither.
                    let meant = r.double_clicked() || r.triple_clicked() || self.pads.press_selected
                        || r.drag_stopped_by(egui::PointerButton::Primary) && far();
                    if self.settings.pads_copy_select && released && !self.pads.touching && meant {
                        if let Some(range) = out.cursor_range.filter(|c| !c.is_empty()) {
                            let span = range.as_sorted_char_range();
                            let range = span.start.0..span.end.0;
                            let part: String = pad.editor.chars().skip(range.start).take(range.len()).collect();
                            ui.ctx().copy_text(part.clone());
                            self.pads.copied = Some(Copied { pad: pad.id().to_owned(), mark: mark_of(&pad.editor), range, text: part });
                        }
                    }
                    // (A cursor range is only given while the text has the cursor.)
                    if let Some(range) = out.cursor_range.filter(|c| !c.is_empty()) {
                        let span = range.as_sorted_char_range();
                        let part: String = pad.editor.chars().skip(span.start.0).take(span.end.0 - span.start.0).collect();
                        selected = Some(counts(&part));
                    }
                    if pad.focus {
                        pad.focus = false;
                        r.request_focus();
                    }
                    if std::mem::take(&mut pad.show_cursor) {
                        if let Some(range) = egui::TextEdit::load_state(ui.ctx(), id).and_then(|s| s.cursor.char_range()) {
                            let at = out.galley.pos_from_cursor(range.primary).translate(out.galley_pos.to_vec2());
                            ui.scroll_to_rect(at.expand2(egui::vec2(20.0, 20.0)), None);
                        }
                    }
                    if r.changed() && !read_only {
                        if pad.editor.len() > MOST_TEXT {
                            // More than a pad holds: what was typed last isn't taken.
                            pad.editor = pad.client.text.clone();
                            pad.problem = Some(tf("a pad holds at most {kb} KB", &[("kb", &(MOST_TEXT / 1024))]));
                        } else {
                            let (now, whole) = ui.input(|i| (i.time, i.events.iter().any(|e| matches!(e, egui::Event::Paste(_) | egui::Event::Cut))));
                            pad.edited(if whole { Made::Whole } else { Made::Keys }, now, out.cursor_range.map(|c| c.primary.index.0));
                        }
                    }
                    // Beside the rows that can be seen: the number of each line (a line that goes on over
                    // several rows has it on its first), and a mark on what was found.
                    let find = &mut pad.find;
                    let finds = find.open && !find.hits.is_empty();
                    let clip = ui.clip_rect();
                    let p = ui.painter();
                    if !wrap {
                        // What scrolled sideways under the numbers is covered.
                        p.rect_filled(Rect::from_min_max(Pos2::new(left, clip.top()), Pos2::new(left + gutter - 3.0, clip.bottom())), 0.0, pal.card);
                    }
                    let (mut line, mut starts, mut chars) = (1usize, true, 0usize);
                    for row in &out.galley.rows {
                        let top = out.galley_pos.y + row.pos.y;
                        let height = row.row.size.y;
                        if top > clip.bottom() {
                            break;
                        }
                        let n = row.row.glyphs.len();
                        if top + height >= clip.top() {
                            if starts {
                                p.text(Pos2::new(left + gutter - 12.0, top + height / 2.0), Align2::RIGHT_CENTER, line.to_string(), number_font.clone(), pal.faint);
                            }
                            if finds {
                                let from = find.hits.partition_point(|h| h + find.len <= chars);
                                for (i, start) in find.hits.iter().enumerate().skip(from).take_while(|(_, h)| **h < chars + n.max(1)) {
                                    let a = start.saturating_sub(chars);
                                    let b = (start + find.len).min(chars + n) - chars;
                                    let x = |c: usize| out.galley_pos.x + row.pos.x + row.row.x_offset(egui::text::CharIndex(c));
                                    let rect = Rect::from_min_max(Pos2::new(x(a), top), Pos2::new(x(b).max(x(a) + 2.0), top + height));
                                    let ink = if i == find.at { pal.accent.gamma_multiply(0.55) } else { pal.accent.gamma_multiply(0.22) };
                                    p.rect_filled(rect.expand2(egui::vec2(1.0, 0.0)), CornerRadius::same(3), ink);
                                }
                            }
                        }
                        chars += n + row.ends_with_newline as usize;
                        if row.ends_with_newline {
                            line += 1;
                        }
                        starts = row.ends_with_newline;
                    }
                    // The box of each check line, over its "[ ]" or "[x]": a click ticks or unticks it.
                    let mark = mark_of(&pad.editor);
                    if pad.boxes.as_ref().map(|(m, _)| *m) != Some(mark) {
                        pad.boxes = Some((mark, check_boxes(&pad.editor)));
                    }
                    let laid_out = out.galley.text().len() == pad.editor.len();
                    for (at, done) in pad.boxes.as_ref().map(|(_, b)| b.as_slice()).unwrap_or_default().iter().copied().filter(|_| laid_out) {
                        let a = out.galley.pos_from_cursor(egui::text::CCursor::new(at));
                        let b = out.galley.pos_from_cursor(egui::text::CCursor::new(at + 3));
                        if (a.min.y - b.min.y).abs() > 1.0 {
                            continue;
                        }
                        let rect = Rect::from_min_max(a.min, Pos2::new(b.min.x, a.max.y)).translate(out.galley_pos.to_vec2());
                        if rect.bottom() < clip.top() || rect.top() > clip.bottom() || rect.left() < left + gutter - 2.0 {
                            continue;
                        }
                        let hit = ui.interact(rect, egui::Id::unique(("pad-box", pad.client.pad.as_str(), at)), Sense::click());
                        let p = ui.painter();
                        p.rect_filled(rect.expand2(egui::vec2(1.0, 0.0)), 0.0, pal.card);
                        let side = (size + 0.5).min(rect.height() - 2.0);
                        crate::markdown::check_box(p, Rect::from_center_size(rect.center(), egui::vec2(side, side)), done, hit.hovered(), &pal);
                        if hit.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(if done { t("Untick") } else { t("Tick") }).clicked() {
                            tick = Some(at);
                        }
                    }
                    // Going to the find that is shown.
                    if find.go {
                        find.go = false;
                        if let Some(start) = find.hits.get(find.at) {
                            let at = out.galley.pos_from_cursor(egui::text::CCursor::new(*start)).translate(out.galley_pos.to_vec2());
                            ui.scroll_to_rect(at.expand2(egui::vec2(0.0, 60.0)), None);
                        }
                    }
                });
            });
        }
        // A box ticked or unticked: an edit like typing, so it reaches the server, the history and other browsers.
        if let Some(new) = tick.filter(|_| !read_only).and_then(|at| toggle_box(&pad.editor, at)) {
            pad.editor = new;
            pad.edited(Made::Whole, ui.input(|i| i.time), None);
            // (A box is ticked in place: the cursor stays where it was.)
            if let Some(range) = pad.had_cursor {
                let id = egui::Id::unique(("pad-editor", pad.client.pad.as_str()));
                let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                state.cursor.set_char_range(range);
                state.store(ui.ctx(), id);
                pad.focus = true;
            }
            ui.ctx().request_repaint();
        }
        if let Some(foot) = foot {
            let mark = mark_of(&pad.editor);
            if pad.counted.map(|(m, _)| m) != Some(mark) {
                pad.counted = Some((mark, counts(&pad.editor)));
            }
            let words = match (selected, pad.counted) {
                (Some((w, c)), _) => tf("Selected: {counts}", &[("counts", &counts_words(w, c))]),
                // (An empty pad says nothing.)
                (None, Some((_, (_, 0)))) => String::new(),
                (None, Some((_, (w, c)))) => counts_words(w, c),
                (None, None) => String::new(),
            };
            // Undo and redo, where a finger finds them too (a phone has no keys for them).
            let mut left = foot.width();
            if !read_only {
                let mac = ui.ctx().os() == egui::os::OperatingSystem::Mac;
                let (undo_keys, redo_keys) = if mac { ("Cmd+Z", "Cmd+Shift+Z") } else { ("Ctrl+Z", "Ctrl+Shift+Z") };
                let (can_undo, can_redo) = (pad.steps.can_undo(), pad.steps.can_redo());
                let (mut undo, mut redo) = (false, false);
                ui.scope_builder(egui::UiBuilder::new().max_rect(foot), |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        undo = icon_button(ui, Icon::Undo, &tf("Undo ({keys})", &[("keys", &undo_keys)]), &pal, false, can_undo).clicked();
                        redo = icon_button(ui, Icon::Redo, &tf("Redo ({keys})", &[("keys", &redo_keys)]), &pal, false, can_redo).clicked();
                    });
                });
                if undo || redo {
                    // (The text gets the cursor back if it had it; on a phone the keyboard doesn't come up otherwise.)
                    pad.take_step(ui.ctx(), undo, false);
                    pad.focus |= pad.had_cursor.is_some();
                    ui.ctx().request_repaint();
                }
                left -= 90.0;
            }
            let g = elided(ui.painter(), &words, font(11.5), pal.faint, left.max(10.0));
            ui.painter().galley(Pos2::new(foot.max.x - g.size().x, foot.center().y - g.size().y / 2.0), g, pal.faint);
        }
        if history_width > 0.0 {
            let rect = Rect::from_min_max(Pos2::new(body.max.x - history_width, body.min.y), body.max);
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                caption(ui, t("History"), &pal);
                ui.add_space(4.0);
                ui.label(RichText::new(t("A version is kept a few minutes after you stop typing, and before much is taken out or someone else takes over. All of the last day stay, then one an hour for a month, then one a day.")).font(font(12.0)).color(pal.faint));
                ui.add_space(8.0);
                match &pad.history {
                    None => {
                        ui.label(RichText::new(t("Reading…")).font(font(13.0)).color(pal.subtle));
                    }
                    Some(v) if v.is_empty() => {
                        ui.label(RichText::new(t("No versions yet. The first is kept a few minutes after you stop typing.")).font(font(13.0)).color(pal.subtle));
                    }
                    Some(versions) => {
                        let shown = pad.looking.as_ref().map(|(v, _)| v.id.clone());
                        ScrollArea::vertical().id_salt("pad-history").auto_shrink([false, false]).show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            for v in versions {
                                let active = shown.as_deref() == Some(v.id.as_str());
                                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 44.0), Sense::click());
                                let p = ui.painter();
                                if active {
                                    p.rect_filled(rect, CornerRadius::same(9), pal.accent_soft);
                                } else if resp.hovered() {
                                    p.rect_filled(rect, CornerRadius::same(9), pal.hover);
                                }
                                p.text(rect.min + egui::vec2(10.0, 14.0), Align2::LEFT_CENTER, model::full_time(v.at), font(13.5), pal.text);
                                let lines = tn(v.lines, "1 line", "{n} lines");
                                // (Kept because someone else was about to change it: that is what one looks for.)
                                let about = match v.before.as_ref().filter(|b| b.user != me || !b.agent.is_empty()) {
                                    Some(b) => format!("{} · {lines}", tf("Before a change by {who}", &[("who", &who_changed(Some(b), &me))])),
                                    None => format!("{} · {lines} · {}", who_changed(v.by.as_ref(), &me), model::human_size(v.size)),
                                };
                                let g = elided(p, &about, font(11.5), pal.faint, rect.width() - 20.0);
                                p.galley(rect.min + egui::vec2(10.0, 31.0 - g.size().y / 2.0), g, pal.faint);
                                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                    look = Some(v.clone());
                                }
                            }
                        });
                    }
                }
            });
        }
        ui.allocate_rect(body, Sense::hover());

        // What was asked for above, now that the pad is no longer borrowed.
        let (id, title, looking) = (pad.id().to_string(), pad.kept_title.clone(), pad.looking.clone());
        if history {
            pad.history_open = !pad.history_open;
            if !pad.history_open {
                pad.looking = None;
            }
        }
        if leave {
            pad.looking = None;
            pad.focus = true;
        }
        let opened = history && pad.history_open;
        if back {
            self.pads.show_list = true;
        }
        // Straight to the computer: the text as it is on the page now, never by way of "My files".
        if download {
            if let Some(pad) = &self.pads.open {
                let name: String = pad.title.trim().chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '-' } else { c }).collect();
                let name = if name.is_empty() { "pad".to_string() } else { name };
                let name = if std::path::Path::new(&name).extension().is_some_and(|e| e == "md" || e == "txt") { name } else { format!("{name}.md") };
                crate::net::download_text(&name, &pad.editor);
                self.toast(tf("Downloading \"{name}\"", &[("name", &name)]));
            }
        }
        if to_split {
            self.pad_to_split();
        }
        if hide || to_full {
            self.settings.pads_split = false;
            self.save_settings();
        }
        if to_full {
            self.actions.push(crate::app::Action::Go(Place::Pads));
        }
        if fold {
            self.settings.pads_list = !list_shown;
            self.save_settings();
        }
        match view {
            Some(View::Wrap(on)) => self.settings.pads_wrap = on,
            Some(View::Size(n)) => self.settings.pads_size = n,
            Some(View::Preview(on)) => self.settings.pads_preview = on,
            None => {}
        }
        if view.is_some() {
            self.save_settings();
        }
        if new {
            self.pad_new("", "");
        }
        if rename {
            self.pad_rename();
        }
        if opened {
            self.pad_history();
        }
        if let Some(v) = look {
            self.pad_look(v);
        }
        if let Some((version, text)) = looking {
            if bring_back {
                self.pad_restore(&version.id);
            }
            if copy {
                self.pad_new(&tf("{title} (copy)", &[("title", &title)]), &text);
            }
        }
        if to_file {
            let name: String = title.chars().map(|c| if matches!(c, '/' | '\\' | ':') { '-' } else { c }).collect();
            self.dialog = Some(Dialog::PadToFile { name: crate::app::new_file_name(&format!("{name}.md"), ".md") });
        }
        if share {
            self.pad_ask_share();
        }
        if copied {
            self.toast(t("Copied the pad's text."));
        }
        if quit {
            self.pad_leave(&id, &title);
        }
        if remove {
            self.dialog = Some(Dialog::PadRemove { pad: id, title });
        }
    }
}

/// What one browser tab keeps over a reload (its `sessionStorage`).
#[cfg(target_arch = "wasm32")]
mod tab {
    use wasm_bindgen::{JsCast, JsValue};

    const KEY: &str = "fileflop-shown-folder";

    fn call(name: &str, args: &[&str]) -> Option<JsValue> {
        let w = web_sys::window()?;
        let s = js_sys::Reflect::get(&w, &JsValue::from_str("sessionStorage")).ok().filter(|s| !s.is_null() && !s.is_undefined())?;
        let f = js_sys::Reflect::get(&s, &JsValue::from_str(name)).ok()?.dyn_into::<js_sys::Function>().ok()?;
        match args {
            [a] => f.call1(&s, &JsValue::from_str(a)).ok(),
            [a, b] => f.call2(&s, &JsValue::from_str(a), &JsValue::from_str(b)).ok(),
            _ => None,
        }
    }

    pub fn kept() -> String {
        call("getItem", &[KEY]).and_then(|v| v.as_string()).unwrap_or_default()
    }

    pub fn keep(value: &str) {
        if value.is_empty() {
            call("removeItem", &[KEY]);
        } else {
            call("setItem", &[KEY, value]);
        }
    }
}

/// Outside the browser (tests): kept in memory, apart for each thread.
#[cfg(not(target_arch = "wasm32"))]
mod tab {
    use std::cell::RefCell;

    thread_local!(static KEPT: RefCell<String> = const { RefCell::new(String::new()) });

    pub fn kept() -> String {
        KEPT.with(|k| k.borrow().clone())
    }

    pub fn keep(value: &str) {
        KEPT.with(|k| *k.borrow_mut() = value.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_by_someone_who_was_removed_says_so() {
        let by = |user: &str, agent: &str, name: &str| PadAuthor { user: user.into(), agent: agent.into(), name: name.into() };
        assert_eq!(who_changed(Some(&by("u2", "", "")), "u1"), "Someone who was removed");
        assert_eq!(who_changed(Some(&by("u2", "Helper", "")), "u1"), "Someone who was removed, agent Helper");
        assert_eq!(who_changed(Some(&by("u2", "", "Riley")), "u1"), "Riley");
    }

    /// alice with her own files, a section she may write in and a folder she may only look at, a pad open.
    fn with_places() -> FileflopApp {
        use fileflop_shared::api::Me;
        let mut app = FileflopApp::new(&egui::Context::default());
        app.user = Some(Me { maintainer: false, audit_log: false, id: "u1".into(), name: "alice".into(), display: "Alice".into(), admin: false, has_password: true, linked: false, directory: false });
        let root = |id: &str, name: &str, kind, writable| RootInfo { id: id.into(), name: name.into(), kind, writable, owner: String::new(), away: String::new() };
        app.roots = vec![root("home-u1", "My files", RootKind::Home, true), root("team", "Team", RootKind::Section, true), root("seen", "Papers", RootKind::Shared, false)];
        app.root = 0;
        tab::keep("");
        app
    }

    fn target(app: &FileflopApp) -> (String, String, String) {
        let (root, dir, shown) = app.pad_copy_target().unwrap();
        (root.id, dir.to_string_lossy().to_string(), shown)
    }

    fn at(root: &str, dir: &str, shown: &str) -> (String, String, String) {
        (root.into(), dir.into(), shown.into())
    }

    fn show(app: &mut FileflopApp, root: usize, dir: &str) {
        app.root = root;
        app.measure_take_list(PathBuf::from(dir), Vec::new());
    }

    #[test]
    fn a_pad_copy_goes_into_the_folder_shown_last() {
        let mut app = with_places();
        assert_eq!(target(&app), at("home-u1", "/", "My files"), "nothing shown yet");
        show(&mut app, 0, "/Projects/test");
        app.place = Place::Pads;
        assert_eq!(target(&app), at("home-u1", "/Projects/test", "test"));
        show(&mut app, 0, "/");
        assert_eq!(target(&app), at("home-u1", "/", "My files"));
        show(&mut app, 1, "/");
        assert_eq!(target(&app), at("team", "/", "Team"));
        // Another place chosen since, with no folder of it shown.
        app.root = 0;
        app.place = Place::Trash;
        assert_eq!(target(&app), at("team", "/", "Team"));
    }

    #[test]
    fn a_pad_copy_goes_to_my_files_when_the_folder_shown_last_cannot_take_it() {
        let mut app = with_places();
        show(&mut app, 2, "/2026");
        assert_eq!(target(&app), at("home-u1", "/", "My files"), "only looking");
        show(&mut app, 1, "/plans");
        assert_eq!(target(&app), at("team", "/plans", "plans"));
        app.roots.remove(1);
        app.root = 0;
        assert_eq!(target(&app), at("home-u1", "/", "My files"), "taken away");
        app.roots[0].writable = false;
        assert!(app.pad_copy_target().is_none());
    }

    #[test]
    fn without_own_files_a_pad_copy_goes_where_one_may_write() {
        let mut app = with_places();
        app.roots.remove(0);
        // Nothing shown yet, as in a new tab opened on a pad.
        assert_eq!(target(&app), at("team", "/", "Team"));
        // A view-only folder chosen and shown last.
        show(&mut app, 1, "/2026");
        assert_eq!(target(&app), at("team", "/", "Team"));
        // The chosen place before the first one.
        app.roots.push(RootInfo { id: "other".into(), name: "Other".into(), kind: RootKind::Section, writable: true, owner: String::new(), away: String::new() });
        app.root = 2;
        assert_eq!(target(&app), at("other", "/", "Other"));
    }

    #[test]
    fn a_folder_that_is_gone_is_forgotten_and_asked_again() {
        let asked = |app: &mut FileflopApp, pad: &str, said: &str| {
            let dir = PathBuf::from("/ren");
            app.pad_to_file_answered(pad, "home-u1", &dir, "Plan.md".into(), Err(said.into()));
        };
        let ready = || {
            let mut app = with_places();
            let mut open = PadOpen { text: "x".into(), ..Default::default() };
            open.info.id = "note".into();
            app.pads.open = Some(OpenPad::new(&open, false));
            show(&mut app, 0, "/ren");
            app
        };
        let mut app = ready();
        asked(&mut app, "note", fileflop_shared::api::GONE);
        assert!(matches!(&app.dialog, Some(Dialog::PadToFile { name }) if name == "Plan.md"), "the typed name is kept");
        assert_eq!(target(&app), at("home-u1", "/", "My files"));
        assert_eq!(tab::kept(), "");
        // Another pad opened since: only said.
        let mut app = ready();
        asked(&mut app, "other", fileflop_shared::api::GONE);
        assert!(app.dialog.is_none());
        assert_eq!(app.toasts.last().unwrap().text, "That folder isn't there any more.");
        // Any other trouble forgets nothing.
        let mut app = ready();
        asked(&mut app, "note", "There isn't enough room.");
        assert!(app.dialog.is_none());
        assert_eq!(target(&app), at("home-u1", "/ren", "ren"));
    }

    #[test]
    fn the_folder_shown_last_outlives_a_reload_but_not_the_person() {
        let mut app = with_places();
        show(&mut app, 1, "/plans");
        let reloaded = |id: &str| {
            let kept = tab::kept();
            let mut new = with_places();
            tab::keep(&kept);
            new.user.as_mut().unwrap().id = id.into();
            new.pad_folder_recall();
            new
        };
        assert_eq!(target(&reloaded("u1")), at("team", "/plans", "plans"));
        assert_eq!(target(&reloaded("u2")), at("home-u1", "/", "My files"));
        assert_eq!(tab::kept(), "", "another person's folder doesn't stay in the tab");
        show(&mut app, 1, "/plans");
        app.signed_out();
        assert_eq!(tab::kept(), "");
    }

    #[test]
    fn paste_at_click_is_one_undoable_pad_edit() {
        let ctx = egui::Context::default();
        let mut app = FileflopApp::new(&ctx);
        let mut open = PadOpen { text: "é🐟z".into(), ..Default::default() };
        open.info.id = "note".into();
        app.pads.open = Some(OpenPad::new(&open, false));
        let click = || PadClick { pad: "note".into(), mark: mark_of(&open.text), at: 2, on: None };
        app.pad_paste(click(), Some("ä\r\nb".into()));
        let p = app.pads.open.as_mut().unwrap();
        assert_eq!(p.editor, "é🐟ä\nbz");
        assert_eq!(p.client.to_send().unwrap().op.apply(&open.text).unwrap(), p.editor);
        let state = egui::TextEdit::load_state(&ctx, egui::Id::unique(("pad-editor", "note"))).unwrap();
        assert_eq!(state.cursor.char_range().unwrap().primary.index.0, 5);
        p.take_step(&ctx, true, false);
        assert_eq!(p.editor, open.text);
        p.take_step(&ctx, false, false);
        assert_eq!(p.editor, "é🐟ä\nbz");
        // A second answer to the old click must not overwrite an intervening edit.
        app.pad_paste(click(), Some("late".into()));
        assert_eq!(app.pads.open.unwrap().editor, "é🐟ä\nbz");
    }

    #[test]
    fn a_right_click_that_cannot_paste_says_so() {
        let ctx = egui::Context::default();
        ctx.set_os(egui::os::OperatingSystem::Nix);
        let mut app = FileflopApp::new(&ctx);
        for why in [PasteTrouble::Waiting, PasteTrouble::Blocked, PasteTrouble::Unavailable] {
            app.pad_trouble(why);
        }
        app.pad_paste(PadClick { pad: "note".into(), mark: 0, at: 0, on: None }, None);
        let said: Vec<&str> = app.toasts.iter().map(|s| s.text.as_str()).collect();
        // One at a time, the last.
        assert_eq!(said, ["No text pasted. Press Ctrl+V to paste."]);
        app.pad_paste(PadClick { pad: "note".into(), mark: 0, at: 0, on: None }, Some(String::new()));
        let said: Vec<&str> = app.toasts.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(said, ["The clipboard has no text. Copy something first."]);
    }

    #[test]
    fn a_paste_that_worked_takes_the_question_away() {
        let mut app = FileflopApp::new(&egui::Context::default());
        let mut open = PadOpen { text: "x".into(), ..Default::default() };
        open.info.id = "note".into();
        app.pads.open = Some(OpenPad::new(&open, false));
        app.toast("something else");
        app.pad_trouble(PasteTrouble::Waiting);
        assert!(!app.pad_unsaved());
        app.pad_paste(PadClick { pad: "note".into(), mark: mark_of("x"), at: 1, on: None }, Some("y".into()));
        assert_eq!(app.toasts.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), ["something else"]);
        assert!(app.pad_unsaved(), "not yet at the server");
    }

    #[test]
    fn paste_rechecks_access_and_size() {
        let mut app = FileflopApp::new(&egui::Context::default());
        let mut open = PadOpen { text: "x".into(), ..Default::default() };
        open.info.read_only = true;
        app.pads.open = Some(OpenPad::new(&open, false));
        let click = || PadClick { pad: open.info.id.clone(), mark: mark_of(&open.text), at: 0, on: None };
        app.pad_paste(click(), Some("no".into()));
        app.pads.open.as_mut().unwrap().info.read_only = false;
        app.pad_paste(click(), Some("a".repeat(MOST_TEXT)));
        app.pad_paste(click(), None);
        let mut p = app.pads.open.unwrap();
        assert_eq!(p.editor, "x");
        assert!(p.client.to_send().is_none());
    }

    /// A pad of two lines, drawn, with the setting as given; and a clock for the events.
    struct Page {
        ctx: egui::Context,
        app: FileflopApp,
        now: f64,
    }

    impl Page {
        fn new(setting: bool, read_only: bool) -> Page {
            let ctx = egui::Context::default();
            let mut app = FileflopApp::new(&ctx);
            app.place = Place::Pads;
            app.settings.pads_copy_select = setting;
            let mut open = PadOpen { text: "alpha beta\ngamma delta".into(), ..Default::default() };
            open.info.id = "note".into();
            open.info.read_only = read_only;
            app.pads.open = Some(OpenPad::new(&open, false));
            app.pads.loaded = true;
            let mut page = Page { ctx, app, now: 0.0 };
            page.frame(vec![]);
            page.frame(vec![]);
            page
        }

        /// One frame with these events; what it put on the clipboard.
        fn frame(&mut self, mut events: Vec<egui::Event>) -> Vec<String> {
            self.now += 0.05;
            let modifiers = events.iter().find_map(|e| match e {
                egui::Event::PointerButton { modifiers, .. } | egui::Event::Key { modifiers, .. } => Some(*modifiers),
                _ => None,
            });
            events.insert(0, egui::Event::ModifiersChanged(modifiers.unwrap_or_default()));
            let input = egui::RawInput { time: Some(self.now), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1200.0, 800.0))), events, ..Default::default() };
            let app = &mut self.app;
            let mut out = self.ctx.run_ui(input, |ui| app.pads_page(ui));
            out.textures_delta.clear();
            out.platform_output.commands.into_iter().filter_map(|c| match c {
                egui::OutputCommand::CopyText(text) => Some(text),
                _ => None,
            }).collect()
        }

        /// A point in the text: so far right of its start, on this line.
        fn at(&self, x: f32, line: usize) -> Pos2 {
            let rect = self.ctx.read_response(egui::Id::unique(("pad-editor", "note"))).unwrap().rect;
            rect.min + egui::vec2(x, 10.0 + 18.0 * line as f32)
        }

        /// How wide a letter of the text is.
        fn letter(&self) -> f32 {
            self.app.pads.hit.as_ref().unwrap().galley.rows[0].glyphs[0].advance_width
        }

        fn right_click(&mut self, pos: Pos2) {
            let none = egui::Modifiers::NONE;
            self.frame(vec![egui::Event::PointerMoved(pos), Self::button(pos, true, egui::PointerButton::Secondary, none)]);
            assert!(self.frame(vec![Self::button(pos, false, egui::PointerButton::Secondary, none)]).is_empty());
        }

        fn button(pos: Pos2, pressed: bool, button: egui::PointerButton, modifiers: egui::Modifiers) -> egui::Event {
            egui::Event::PointerButton { pos, button, pressed, modifiers }
        }

        fn press(&mut self, pos: Pos2, modifiers: egui::Modifiers) -> Vec<String> {
            self.frame(vec![egui::Event::PointerMoved(pos), Self::button(pos, true, egui::PointerButton::Primary, modifiers)])
        }

        fn release(&mut self, pos: Pos2, modifiers: egui::Modifiers) -> Vec<String> {
            self.frame(vec![Self::button(pos, false, egui::PointerButton::Primary, modifiers)])
        }

        fn click(&mut self, pos: Pos2, modifiers: egui::Modifiers) -> Vec<String> {
            let mut copied = self.press(pos, modifiers);
            copied.extend(self.release(pos, modifiers));
            copied
        }

        fn drag(&mut self, from: Pos2, to: Pos2) -> Vec<String> {
            let mut copied = self.press(from, egui::Modifiers::NONE);
            copied.extend(self.frame(vec![egui::Event::PointerMoved(to)]));
            copied.extend(self.release(to, egui::Modifiers::NONE));
            copied
        }

        /// Long enough that the next click counts as a first one.
        fn rest(&mut self) {
            self.now += 5.0;
        }
    }

    #[test]
    fn selecting_with_the_mouse_copies_when_chosen() {
        let none = egui::Modifiers::NONE;
        for read_only in [false, true] {
            let mut page = Page::new(true, read_only);
            // A click selects nothing and leaves the clipboard alone.
            assert!(page.click(page.at(12.0, 0), none).is_empty());
            page.rest();
            assert_eq!(page.drag(page.at(0.0, 0), page.at(600.0, 0)), ["alpha beta"], "a drag");
            page.rest();
            assert!(page.click(page.at(12.0, 1), none).is_empty());
            // The second click picks the word, the third the line.
            assert_eq!(page.click(page.at(12.0, 1), none), ["gamma"], "a double click");
            assert_eq!(page.click(page.at(12.0, 1), none).len(), 1, "a triple click");
            page.rest();
            page.click(page.at(0.0, 0), none);
            page.rest();
            assert_eq!(page.click(page.at(600.0, 0), egui::Modifiers::SHIFT), ["alpha beta"], "Shift + click");
        }
    }

    #[test]
    fn nothing_is_copied_when_off_or_without_the_mouse() {
        let mut page = Page::new(false, false);
        assert!(page.drag(page.at(0.0, 0), page.at(600.0, 0)).is_empty(), "off");
        let mut page = Page::new(true, false);
        page.click(page.at(12.0, 0), egui::Modifiers::NONE);
        page.rest();
        let key = |key, modifiers| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
        assert!(page.frame(vec![key(egui::Key::ArrowRight, egui::Modifiers::SHIFT)]).is_empty(), "Shift + arrow");
        assert!(page.frame(vec![key(egui::Key::A, egui::Modifiers::COMMAND)]).is_empty(), "select all");
        // A finger: the browser's pointer events, then its touch.
        let mut page = Page::new(true, false);
        let (from, to) = (page.at(0.0, 0), page.at(600.0, 0));
        let touch = |phase, pos| egui::Event::Touch { device_id: egui::TouchDeviceId(0), id: egui::TouchId(1), phase, pos, force: None };
        page.press(from, egui::Modifiers::NONE);
        page.frame(vec![touch(egui::TouchPhase::Start, from)]);
        page.frame(vec![egui::Event::PointerMoved(to), touch(egui::TouchPhase::Move, to)]);
        assert!(page.release(to, egui::Modifiers::NONE).is_empty(), "touch");
        page.frame(vec![touch(egui::TouchPhase::End, to)]);
        page.rest();
        assert_eq!(page.drag(from, to), ["alpha beta"], "and the mouse again afterwards");
    }

    #[test]
    fn a_right_click_inside_what_was_just_copied_changes_nothing() {
        let mut page = Page::new(true, false);
        let (from, to) = (page.at(0.0, 0), page.at(600.0, 0));
        assert_eq!(page.drag(from, to), ["alpha beta"]);
        page.rest();
        // The right press puts the cursor there; the browser's menu event then asks for the paste.
        let inside = page.at(20.0, 0);
        page.frame(vec![egui::Event::PointerMoved(inside), Page::button(inside, true, egui::PointerButton::Secondary, egui::Modifiers::NONE)]);
        assert!(page.frame(vec![Page::button(inside, false, egui::PointerButton::Secondary, egui::Modifiers::NONE)]).is_empty());
        let mark = mark_of("alpha beta\ngamma delta");
        page.app.pad_paste(PadClick { pad: "note".into(), mark, at: 2, on: Some(2) }, Some("alpha beta".into()));
        assert_eq!(page.app.pads.open.as_ref().unwrap().editor, "alpha beta\ngamma delta");
        assert!(!page.app.pad_unsaved(), "no edit, so no undo step");
        let state = egui::TextEdit::load_state(&page.ctx, egui::Id::unique(("pad-editor", "note"))).unwrap();
        assert_eq!(state.cursor.char_range().unwrap().as_sorted_char_range(), egui::text::CharIndex(0)..egui::text::CharIndex(10), "still selected");
        // Something else on the clipboard is pasted where clicked, as before.
        page.app.pad_paste(PadClick { pad: "note".into(), mark, at: 2, on: Some(2) }, Some("X".into()));
        assert_eq!(page.app.pads.open.as_ref().unwrap().editor, "alXpha beta\ngamma delta");
        // After another press, the same words go in where clicked: this is no longer that selection.
        let mut page = Page::new(true, false);
        page.drag(page.at(0.0, 0), page.at(600.0, 0));
        page.rest();
        page.click(page.at(12.0, 1), egui::Modifiers::NONE);
        page.app.pad_paste(PadClick { pad: "note".into(), mark, at: 2, on: Some(2) }, Some("alpha beta".into()));
        assert_eq!(page.app.pads.open.as_ref().unwrap().editor, "alalpha betapha beta\ngamma delta");
    }

    /// Selects by dragging, then right-clicks at a place of the pad as the page does, with the copied words
    /// on the clipboard. The text afterwards.
    fn right_click_after_drag(from: (f32, usize), to: (f32, usize), click: (f32, usize)) -> String {
        let mut page = Page::new(true, false);
        let copied = page.drag(page.at(from.0, from.1), page.at(to.0, to.1)).remove(0);
        page.rest();
        let pos = page.at(click.0, click.1);
        page.right_click(pos);
        let click = page.app.pad_click(pos).unwrap();
        page.app.pad_paste(click, Some(copied));
        page.app.pads.open.as_ref().unwrap().editor.clone()
    }

    #[test]
    fn a_right_click_at_the_ends_of_the_highlight_goes_by_where_the_mouse_is() {
        let all = "alpha beta\ngamma delta";
        let after = "alpha beta\ngamma deltagamma delta";
        let width = Page::new(true, false).letter();
        // The second line, the pad's last, is selected.
        let line = |click| right_click_after_drag((0.0, 1), (600.0, 1), click);
        assert_eq!(line((width * 10.75, 1)), all, "the right half of the last letter");
        assert_eq!(line((width * 0.25, 1)), all, "the left half of the first letter");
        assert_eq!(line((600.0, 1)), after, "past the last letter");
        assert_eq!(line((20.0, 12)), after, "below the last row");
        // A word in the middle of a line: half a letter before it is not on it.
        let word = |click| right_click_after_drag((width * 6.0, 0), (width * 10.0, 0), (click, 0));
        assert_eq!(word(width * 6.25), all);
        assert_eq!(word(width * 5.75), "alpha betabeta\ngamma delta");
        // From the first line on into the second: empty space after the second is not on it.
        assert_eq!(right_click_after_drag((0.0, 0), (600.0, 1), (600.0, 1)), "alpha beta\ngamma deltaalpha beta\ngamma delta");
    }

    /// Someone else's edit, as the server hands it on.
    fn theirs(page: &mut Page, new: &str) {
        let open = page.app.pads.open.as_mut().unwrap();
        let old: Vec<char> = open.editor.chars().collect();
        let chars: Vec<char> = new.chars().collect();
        let head = old.iter().zip(&chars).take_while(|(a, b)| a == b).count();
        let tail = old[head..].iter().rev().zip(chars[head..].iter().rev()).take_while(|(a, b)| a == b).count();
        let mut op = OperationSeq::default();
        op.retain(head as u64);
        op.delete((old.len() - head - tail) as u64);
        op.insert(&chars[head..chars.len() - tail].iter().collect::<String>());
        op.retain(tail as u64);
        open.editor = new.into();
        open.cursor_moves.push(op);
        page.frame(vec![]);
    }

    #[test]
    fn the_copied_selection_follows_what_others_write() {
        // "beta" is selected, someone else writes, then a right-click on it, wherever it is now.
        let run = |new: &str, at: usize| {
            let mut page = Page::new(true, false);
            let width = page.letter();
            assert_eq!(page.drag(page.at(width * 6.0, 0), page.at(width * 10.0, 0)), ["beta"]);
            theirs(&mut page, new);
            page.app.pad_paste(PadClick { pad: "note".into(), mark: mark_of(new), at: at + 2, on: Some(at + 2) }, Some("beta".into()));
            page.app.pads.open.as_ref().unwrap().editor.clone()
        };
        for (new, at) in [("alpha beta\ngamma delta more", 6), ("so alpha beta\ngamma delta", 9), ("alpha betas\ngamma delta", 6)] {
            assert_eq!(run(new, at), new);
        }
        // The words inside changed: forgotten, so the clipboard goes in where clicked.
        assert_eq!(run("alpha beXta\ngamma delta", 6), "alpha bebetaXta\ngamma delta");
    }

    #[test]
    fn a_changed_text_that_did_not_say_how_forgets_the_selection() {
        let mut page = Page::new(true, false);
        page.drag(page.at(0.0, 0), page.at(600.0, 0));
        let new = "alpha beta\ngamma";
        page.app.pads.open.as_mut().unwrap().editor = new.into();
        page.app.pad_paste(PadClick { pad: "note".into(), mark: mark_of(new), at: 2, on: Some(2) }, Some("alpha beta".into()));
        assert_eq!(page.app.pads.open.as_ref().unwrap().editor, "alalpha betapha beta\ngamma");
    }

    #[test]
    fn a_key_forgets_the_selection_but_the_copy_keys_do_not() {
        let key = |key, modifiers| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
        let (command, none) = (egui::Modifiers::COMMAND, egui::Modifiers::NONE);
        for (event, kept) in [(key(egui::Key::C, command), true), (key(egui::Key::Insert, command), true), (key(egui::Key::ArrowRight, none), false)] {
            let mut page = Page::new(true, false);
            page.drag(page.at(0.0, 0), page.at(600.0, 0));
            // The browser says the Cmd or Ctrl key itself first.
            page.frame(vec![key(egui::Key::SuperLeft, command)]);
            page.frame(vec![event]);
            page.app.pad_paste(PadClick { pad: "note".into(), mark: mark_of("alpha beta\ngamma delta"), at: 2, on: Some(2) }, Some("alpha beta".into()));
            assert_eq!(page.app.pads.open.as_ref().unwrap().editor == "alpha beta\ngamma delta", kept);
        }
    }

    #[test]
    fn a_click_that_slips_copies_nothing_and_a_short_drag_does() {
        let mut page = Page::new(true, false);
        let width = page.letter();
        for slip in [3.0, 4.0, 5.9] {
            // From just before the middle of a letter to past it.
            let from = page.at(width * 2.5 - 1.0, 0);
            assert!(page.drag(from, from + egui::vec2(slip, 0.0)).is_empty(), "{slip}");
            page.rest();
            // Held for a second, which egui takes for a drag.
            page.press(from, egui::Modifiers::NONE);
            page.now += 1.0;
            let to = from + egui::vec2(slip, 0.0);
            assert!(page.frame(vec![egui::Event::PointerMoved(to)]).is_empty());
            assert!(page.release(to, egui::Modifiers::NONE).is_empty(), "held, {slip}");
            page.rest();
        }
        assert_eq!(page.drag(page.at(width * 2.0, 0), page.at(width * 4.0, 0)), ["ph"]);
    }

    #[test]
    fn a_held_button_still_copies_what_scrolling_or_the_press_selected() {
        let none = egui::Modifiers::NONE;
        // The mouse stays still while the wheel moves the text under it.
        let mut page = Page::new(true, false);
        page.app.pads.open.as_mut().unwrap().editor = "a line of words\n".repeat(200);
        page.frame(vec![]);
        page.frame(vec![]);
        let at = page.at(20.0, 3);
        page.press(at, none);
        page.now += 1.0;
        for _ in 0..20 {
            page.frame(vec![egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, -20.0), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: none }]);
        }
        assert!(page.release(at, none)[0].lines().count() > 3, "scrolled");
        // A second or a Shift press selects by itself: held long and slipped a little, it still copies.
        let mut page = Page::new(true, false);
        let at = page.at(12.0, 1);
        page.click(at, none);
        page.press(at, none);
        page.now += 1.0;
        let to = at + egui::vec2(3.0, 0.0);
        page.frame(vec![egui::Event::PointerMoved(to)]);
        assert_eq!(page.release(to, none), ["gamma"], "double press");
        page.rest();
        page.click(page.at(0.0, 0), none);
        page.rest();
        let at = page.at(600.0, 0);
        page.press(at, egui::Modifiers::SHIFT);
        page.now += 1.0;
        page.frame(vec![egui::Event::ModifiersChanged(egui::Modifiers::SHIFT)]);
        assert_eq!(page.release(at, egui::Modifiers::SHIFT), ["alpha beta"], "Shift press");
    }

    #[test]
    fn an_unhurried_double_or_triple_click_copies() {
        let none = egui::Modifiers::NONE;
        // The releases are too far apart for egui to call it a double click; the word is selected all the same.
        let mut page = Page::new(true, false);
        let at = page.at(12.0, 1);
        page.click(at, none);
        page.press(at, none);
        page.now += 0.4;
        assert_eq!(page.release(at, none), ["gamma"], "double");
        page.rest();
        page.click(at, none);
        page.click(at, none);
        page.press(at, none);
        page.now += 0.4;
        assert_eq!(page.release(at, none), ["gamma delta"], "triple");
        // Held for a second with nothing drawn meanwhile: egui calls that neither a click nor a drag.
        page.rest();
        page.click(at, none);
        page.click(at, none);
        page.press(at, none);
        page.now += 1.0;
        assert_eq!(page.release(at, none), ["gamma delta"], "held");
        // A press beside the text, with words still selected, copies nothing.
        let beside = at + egui::vec2(0.0, -80.0);
        assert!(page.click(beside, none).is_empty(), "beside the text");
    }

    #[test]
    fn a_generated_pad_title_is_selected_on_creation() {
        let mut open = PadOpen::default();
        open.info.title = "Report (copy)".into();
        assert!(OpenPad::new(&open, true).select_title);
        assert!(!OpenPad::new(&open, false).select_title);
        open.info.title = NEW_TITLE.into();
        assert!(OpenPad::new(&open, false).select_title);
    }

    #[test]
    fn finds_are_counted_in_characters_whatever_the_capitals() {
        assert_eq!(find_all("één Eén ÉÉN twee", "één"), vec![0, 8]);
        assert_eq!(find_all("aaaa", "aa"), vec![0, 2]);
        assert_eq!(find_all("café\nCAFÉ au lait", "fé"), vec![2, 7]);
        assert!(find_all("abc", "").is_empty() && find_all("abc", "abcd").is_empty() && find_all("", "a").is_empty());
    }

    #[test]
    fn check_lines_have_boxes() {
        let text = "- [ ] milk\n- [x] eggs\n  * [X] nested é\n+ [ ]\n-[ ] no space\n- [ ]no space after\n- [y] not a box\ntext - [ ] not at the start\n\t- [ ] tab\n";
        let boxes = check_boxes(text);
        let chars: Vec<char> = text.chars().collect();
        let at: Vec<String> = boxes.iter().map(|(a, _)| chars[*a..*a + 3].iter().collect()).collect();
        assert_eq!(at, ["[ ]", "[x]", "[X]", "[ ]", "[ ]"]);
        assert_eq!(boxes.iter().map(|b| b.1).collect::<Vec<_>>(), [false, true, true, false, false]);
        // Counted in characters: what comes after "é" is where it is.
        let text = "é - x\n- [ ] après\n- [ ] b";
        assert_eq!(check_boxes(text), vec![(8, false), (20, false)]);
        // Not inside a fenced block of code; after it again. A fence of the other kind doesn't close it.
        let text = "```\n- [ ] code\n~~~\n- [ ] still code\n```\n- [x] after\r\n~~~md\n- [ ] x\n~~~\n";
        assert_eq!(check_boxes(text).len(), 1);
        assert_eq!(check_boxes(""), vec![]);
    }

    #[test]
    fn a_box_toggles_exactly_its_one_character() {
        let text = "- [ ] milk\n- [x] eggs é\n- [X] tea";
        assert_eq!(toggle_box(text, 2).unwrap(), "- [x] milk\n- [x] eggs é\n- [X] tea");
        assert_eq!(toggle_box(text, 13).unwrap(), "- [ ] milk\n- [ ] eggs é\n- [X] tea");
        assert_eq!(toggle_box(text, 26).unwrap(), "- [ ] milk\n- [x] eggs é\n- [ ] tea");
        // Twice is as before.
        assert_eq!(toggle_box(&toggle_box(text, 2).unwrap(), 2).unwrap(), text);
        // Not a box there (the text moved on meanwhile), or past the end: nothing changes.
        for at in [0, 1, 3, 9, 25, 27, 100] {
            assert_eq!(toggle_box(text, at), None, "{at}");
        }
        // Each box found can be toggled, and only that one changes.
        for (at, done) in check_boxes(text) {
            let new = toggle_box(text, at).unwrap();
            assert_eq!(new.chars().count(), text.chars().count());
            let changed: Vec<usize> = text.chars().zip(new.chars()).enumerate().filter(|(_, (a, b))| a != b).map(|(i, _)| i).collect();
            assert_eq!(changed, vec![at + 1]);
            assert_eq!(check_boxes(&new).iter().find(|b| b.0 == at).map(|b| b.1), Some(!done));
        }
    }

    #[test]
    fn words_and_characters_are_counted() {
        assert_eq!(counts(""), (0, 0));
        assert_eq!(counts("one"), (1, 3));
        assert_eq!(counts("  two  words\n"), (2, 12), "spaces count as characters, the line break doesn't");
        assert_eq!(counts("é ü\r\n- [ ] milk\tand  eggs"), (8, 23));
        assert_eq!(counts_words(1, 1), "1 word · 1 character");
        assert_eq!(counts_words(128, 742), "128 words · 742 characters");
        assert_eq!(counts_words(0, 0), "0 words · 0 characters");
    }

    #[test]
    fn the_next_pad_is_the_one_below_and_stops_at_the_ends() {
        let ids: Vec<String> = ["a", "b", "c"].iter().map(|s| s.to_string()).collect();
        assert_eq!(step_in(&ids, Some("a"), 1), Some(1));
        assert_eq!(step_in(&ids, Some("b"), -1), Some(0));
        assert_eq!(step_in(&ids, Some("c"), 1), Some(2), "the last stays the last");
        assert_eq!(step_in(&ids, Some("a"), -1), Some(0), "the first stays the first");
        assert_eq!(step_in(&ids, None, 1), Some(0), "none open: the first");
        assert_eq!(step_in(&ids, Some("gone"), -1), Some(0), "the open one isn't shown (filtered out): the first");
        assert_eq!(step_in(&[], Some("a"), 1), None);
    }

    #[test]
    fn lines_that_left_the_pad_are_marked() {
        assert_eq!(lines_not_in("milk\neggs\nbread", "eggs\nbread\ntea\n"), vec![true, false, false]);
        assert_eq!(lines_not_in("a\r\nb\n", "a\nb"), vec![false, false]);
        assert!(lines_not_in("", "x").is_empty());
    }
}
