//! The Scratchpad: each person's pads of plain text, typed in live from several browsers, with history.
//!
//! A pad lives in `<data>/pads/<person's id>/<pad's id>/`: `pad.json` (its title and dates), `text.txt`,
//! and `history/<when>_<lines>.txt` (earlier states), beside each who had changed it (`.by`, or `.agent`
//! when a program with a key had: those go first when the history is full). Not among the person's files: nothing else changes
//! a pad under an open editor. Ids are made here and checked on every request. Here a pad is named by its
//! owner and its id; who else may reach it (a pad shared with them) is decided before, in pad_share.rs.
//!
//! While a pad is open it is held in memory (a "session"): every edit is fitted over the edits that came
//! in since the revision it was made on (the method rustpad uses, see THIRD-PARTY.md), then told to all
//! who have it open in order. The text is written a moment after typing stops, and when the server is
//! stopped (stop.rs).

use crate::store;
use fileflop_shared::pad::{diff, sort_pads, Operation, OperationSeq, PadAuthor, PadEdit, PadInfo, PadOpen, PadSend, PadSince, PadVersion, MOST_TEXT, MOST_TITLE};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Pads one person may have.
const MOST_PADS: usize = 200;
/// Edits kept in memory per open pad, for pages that fell behind; a page further behind starts anew.
const KEPT_EDITS: usize = 2000;
/// The text is written this long after typing stopped, and at least this often while it goes on.
const SAVE_AFTER: Duration = Duration::from_secs(2);
const SAVE_AT_LEAST: Duration = Duration::from_secs(30);
/// A version is kept this long after typing stopped, and at least this often while it goes on.
const VERSION_AFTER: Duration = Duration::from_secs(180);
const VERSION_AT_LEAST: Duration = Duration::from_secs(600);
/// A pad nobody touched for this long leaves the memory (it stays on disk).
const FORGET_AFTER: Duration = Duration::from_secs(900);
/// History: everything for a day, then one an hour for a month, then one a day; and at most this much.
const DAY: u64 = 24 * 3600;
const MONTH: u64 = 30 * DAY;
const MOST_HISTORY: u64 = 20 * 1024 * 1024;
const MOST_VERSIONS: usize = 500;
/// Before an edit that takes away this many characters (or half of the text, from HALF_FROM on), and
/// before one that leaves the pad empty, what was there is kept as a version.
const BIG_REMOVAL: usize = 200;
const HALF_FROM: usize = 40;
/// Where another wrote since the last version, less is enough of what someone else typed: this many
/// characters in one edit, or twice as many added up over several. A typo put right stays under it, and what
/// one takes out of their own typing doesn't count. For a program with a key one character a person typed is
/// enough: it makes no typos, and a word it takes out can turn a sentence around. So can one it puts into a
/// line a person typed, which counts the same.
const OTHERS_REMOVAL: usize = 10;
/// When another takes over the typing, what was there is kept, at most this often. (What is taken out of
/// others' typing has rules of its own, above.)
const HANDOVER_AT_MOST: Duration = Duration::from_secs(60);
/// A removed pad is kept this long in `removed/`.
const REMOVED_KEPT: u64 = 30 * DAY;

/// Why something about a pad wasn't done.
#[derive(Debug, PartialEq)]
pub enum No {
    /// The pad isn't there (or isn't this person's).
    Gone,
    /// The page is behind (or the server was restarted): it should ask where things stand.
    Behind,
    /// Said to the person as it is.
    Refused(String),
    /// The person may reach the pad, but not do this with it (it is shared with them).
    Forbidden(&'static str),
}

fn refused(e: impl ToString) -> No {
    No::Refused(e.to_string())
}

#[derive(Default, Serialize, Deserialize)]
struct Kept {
    title: String,
    created: u64,
    changed: u64,
    /// Kept at the top of the list (pads kept before there were pins have none).
    #[serde(default)]
    pinned: bool,
    /// Who changed the text last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    by: Option<PadAuthor>,
}

/// Beside a version: who had changed that text, and when.
#[derive(Serialize, Deserialize)]
struct Who {
    by: Option<PadAuthor>,
    changed: u64,
    /// Who was about to change it, when that is why it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    before: Option<PadAuthor>,
    /// How many characters people typed into it since the version before (not known: kept as if many).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    typed: Option<u64>,
    /// How many characters that people typed the changes after it took out.
    #[serde(default)]
    taken: u64,
}

/// What was written up to a version that is being kept.
#[derive(Clone, Copy)]
struct Written {
    /// A person wrote since the version before.
    person: bool,
    /// How much people typed since then.
    typed: u64,
    /// How much of what people typed was taken out since then: after the version before.
    taken_since: u64,
    /// How much of it is about to be taken out of the one that is kept now.
    taking: u64,
}

/// What was written since the last version.
#[derive(Default)]
struct Since {
    /// Everyone who wrote.
    writers: Vec<PadAuthor>,
    /// How many characters people (not programs with a key) typed.
    typed: u64,
    /// How many characters that people typed were taken out.
    taken: u64,
    /// The text was read from disk: a person may have had a hand in it.
    loaded: bool,
}

impl Since {
    /// A text read from disk: whoever wrote it last, and all of it counted as a person's (what came
    /// before that isn't known).
    fn loaded(by: Option<&PadAuthor>, text: &str) -> Since {
        Since { writers: by.into_iter().cloned().collect(), typed: text.chars().count() as u64, taken: 0, loaded: true }
    }

    fn written(&self, taking: u64) -> Written {
        Written { person: self.a_person(), typed: self.typed, taken_since: self.taken, taking }
    }

    fn wrote(&mut self, who: &PadAuthor, inserted: usize, lost: u64) {
        self.taken += lost;
        if !self.writers.contains(who) {
            self.writers.push(who.clone());
        }
        if who.agent.is_empty() {
            self.typed += inserted as u64;
        }
    }

    fn a_person(&self) -> bool {
        self.loaded || self.writers.iter().any(|w| w.agent.is_empty())
    }
}

/// A text held from before one writer began taking things out, as it would be without their removals, to be
/// kept once they add up. Two kinds: their run of erasing (more taken out than they typed; bit by bit it
/// can take out as much as one big edit), and what they take out of others' typing, whatever they type.
#[derive(Clone)]
struct Erasing {
    /// The text from where it began, with what others typed since put in.
    held: String,
    /// From `held` to the pad's text.
    since: OperationSeq,
    by: Option<PadAuthor>,
    changed: u64,
    person: bool,
    typed: u64,
    /// A run: characters taken out, less those typed. Of others' typing: characters of it taken out.
    net: i64,
    /// Of those taken out, how many a person had typed.
    lost: u64,
    /// `held` is a version and has all it is there for: nothing typed into it since.
    kept: bool,
    /// Whether its writer typed anything since it began: `held` doesn't have that.
    added: bool,
}

impl Erasing {
    /// Another's edit: what they typed goes into the held text too, so that taking it out bit by bit loses
    /// nothing of it; what they took out stays held. `None`: it can't be fitted, and this is given up.
    fn took_in(mut self, op: &OperationSeq, text: &str) -> Option<Erasing> {
        let (mut put, mut out) = (OperationSeq::default(), OperationSeq::default());
        for o in op.ops() {
            match o {
                Operation::Retain(n) => {
                    put.retain(*n);
                    out.retain(*n);
                }
                Operation::Delete(n) => {
                    put.retain(*n);
                    out.delete(*n);
                }
                Operation::Insert(s) => {
                    put.insert(s);
                    out.retain(s.chars().count() as u64);
                }
            }
        }
        let (back_then, put_held) = self.since.invert(&self.held).transform(&put).ok()?;
        let with = put.apply(text).ok()?;
        self.held = put_held.apply(&self.held).ok()?;
        self.since = back_then.invert(&with).compose(&out).ok()?;
        Some(self)
    }
}

struct Session {
    dir: PathBuf,
    title: String,
    created: u64,
    changed: u64,
    pinned: bool,
    text: String,
    /// For each character of `text`, who typed it: a place in `authors` from 1, or 0 for a text read from
    /// disk (not known who: taken for a person, and for someone else than whoever takes it out).
    typed_by: Vec<u16>,
    authors: Vec<PadAuthor>,
    by: Option<PadAuthor>,
    /// When a version was last cut because another took over.
    handover: Option<Instant>,
    since: Since,
    /// By writer, and whether it is the one about others' typing.
    erasing: Vec<((PadAuthor, bool), Erasing)>,
    revision: usize,
    epoch: String,
    /// The latest edits; the last one made `revision`.
    edits: VecDeque<PadEdit>,
    /// The last edit taken from each page: (its count, the revision it became, when).
    seen: HashMap<String, (u64, usize, Instant)>,
    unsaved_since: Option<Instant>,
    unversioned_since: Option<Instant>,
    last_edit: Instant,
    used: Instant,
}

#[derive(Default)]
pub struct Pads {
    open: Mutex<HashMap<(String, String), Session>>,
    changed: std::sync::Condvar,
    /// Held while a pad's files are written, so two writes never cross.
    disk: Mutex<()>,
}

fn safe(id: &str) -> bool {
    (4..=40).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric())
}

/// The folder of one person's pads.
fn person_dir(user: &str) -> Result<PathBuf, No> {
    if !safe(user) {
        return Err(No::Gone);
    }
    Ok(store::pads_dir().join(user))
}

fn pad_dir(user: &str, pad: &str) -> Result<PathBuf, No> {
    if !safe(pad) || pad == "removed" {
        return Err(No::Gone);
    }
    Ok(person_dir(user)?.join(pad))
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    // (Pads are kept sealed when the server has a key: sealed.rs, "what Fileflop keeps itself".)
    let bytes = crate::sealed::own_bytes(path, bytes)?;
    let tmp = path.with_extension("new");
    std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

fn write_pad(dir: &Path, kept: &Kept, text: &str) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    write(&dir.join("text.txt"), text.as_bytes())?;
    write(&dir.join("pad.json"), serde_json::to_string_pretty(kept).map_err(|e| e.to_string())?.as_bytes())
}

fn read_kept(dir: &Path) -> Option<Kept> {
    serde_json::from_str(&crate::sealed::own_text(&dir.join("pad.json"))?).ok()
}

/// A title as it is kept: one line, not too long, never empty.
fn clean_title(title: &str) -> String {
    let t: String = title.chars().filter(|c| !c.is_control()).take(MOST_TITLE).collect();
    let t = t.trim();
    if t.is_empty() {
        "Untitled pad".to_string()
    } else {
        t.to_string()
    }
}

fn preview(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).take(3).collect();
    lines.join("\n").chars().take(220).collect()
}

fn info(id: &str, title: &str, changed: u64, text: &str, pinned: bool) -> PadInfo {
    PadInfo { id: id.to_string(), title: title.to_string(), changed, size: text.len() as u64, preview: preview(text), pinned, ..Default::default() }
}

// ───────────────────────── history ─────────────────────────

/// A version on disk.
struct Version {
    at: u64,
    lines: u64,
    size: u64,
    path: PathBuf,
    /// Written by a program with a key (its note is `<name>.agent`).
    agent: bool,
}

impl Version {
    fn note(&self) -> PathBuf {
        self.path.with_extension(if self.agent { "agent" } else { "by" })
    }
}

/// The versions kept in a pad's folder, oldest first.
fn kept_versions(dir: &Path) -> Vec<Version> {
    let mut v = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir.join("history")) else { return v };
    let all: Vec<PathBuf> = rd.flatten().map(|item| item.path()).collect();
    let agents: std::collections::HashSet<&Path> = all.iter().filter(|p| p.extension().is_some_and(|e| e == "agent")).map(PathBuf::as_path).collect();
    for path in &all {
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { continue };
        if path.extension().and_then(|e| e.to_str()) != Some("txt") {
            continue;
        }
        let Some((at, lines)) = stem.split_once('_') else { continue };
        let (Ok(at), Ok(lines)) = (at.parse::<u64>(), lines.parse::<u64>()) else { continue };
        let size = crate::sealed::own_len(path);
        v.push(Version { at, lines, size, agent: agents.contains(path.with_extension("agent").as_path()), path: path.clone() });
    }
    v.sort_by_key(|v| v.at);
    v
}

/// What `thin` goes by.
#[derive(Clone, Copy)]
pub struct Thinned {
    pub at: u64,
    pub size: u64,
    /// Nothing but programs with a key wrote it since the version before.
    pub agent: bool,
}

/// Which versions go, so history doesn't grow without end. `versions`: oldest first. Everything of the
/// last day stays; then, for a person's and an agent's apart, the newest of each hour for a month and
/// then the newest of each day. When all that is still more than `most` bytes or `MOST_VERSIONS`:
/// agents' versions go first, the oldest first; then, of the hours that hold several of a person's, the
/// one worth least (`worth`, asked only now: see keep_version), one an hour staying; then the oldest. So
/// an agent writing again and again can't push out what a person wrote. The newest always stays.
pub fn thin(versions: &[Thinned], now: u64, most: u64, worth: impl Fn(u64) -> u64) -> Vec<u64> {
    let slot = |t: u64| {
        let age = now.saturating_sub(t);
        if age <= DAY { None } else if age <= MONTH { Some(t / 3600) } else { Some(t / DAY + u64::MAX / 2) }
    };
    let mut drop = Vec::new();
    let mut keep: Vec<Thinned> = Vec::new();
    for (i, v) in versions.iter().enumerate() {
        // A later version in the same hour (or day) takes this one's place.
        let replaced = slot(v.at).is_some() && versions[i + 1..].iter().find(|l| l.agent == v.agent).is_some_and(|next| slot(next.at) == slot(v.at));
        if replaced {
            drop.push(v.at);
        } else {
            keep.push(*v);
        }
    }
    let mut total: u64 = keep.iter().map(|v| v.size).sum();
    let mut left = keep.len();
    if total <= most && left <= MOST_VERSIONS {
        drop.sort();
        return drop;
    }
    let older = &keep[..keep.len().saturating_sub(1)];
    let mut hours: HashMap<u64, usize> = HashMap::new();
    for v in keep.iter().filter(|v| !v.agent) {
        *hours.entry(v.at / 3600).or_default() += 1;
    }
    let mut crowded: Vec<(u64, &Thinned)> = older.iter().filter(|v| !v.agent && hours[&(v.at / 3600)] > 1).map(|v| (worth(v.at), v)).collect();
    crowded.sort_by_key(|(worth, v)| (*worth, v.at));
    let mut gone = std::collections::HashSet::new();
    let first = older.iter().filter(|v| v.agent).map(|v| (v, false));
    let then = crowded.iter().map(|(_, v)| (*v, true));
    let last = older.iter().filter(|v| !v.agent).map(|v| (v, false));
    for (v, one_stays) in first.chain(then).chain(last) {
        if total <= most && left <= MOST_VERSIONS {
            break;
        }
        if gone.contains(&v.at) {
            continue;
        }
        if one_stays {
            let n = hours.entry(v.at / 3600).or_default();
            if *n <= 1 {
                continue;
            }
            *n -= 1;
        }
        gone.insert(v.at);
        total -= v.size;
        left -= 1;
    }
    drop.extend(gone);
    drop.sort();
    drop
}

/// Keeps `text` as a version (unless the newest version is the same text), then thins the history.
fn keep_version(dir: &Path, text: &str, by: Option<&PadAuthor>, changed: u64, before: Option<&PadAuthor>, written: Written, now: u64) -> Result<(), String> {
    let before = before.filter(|b| Some(*b) != by);
    // (An empty text is nothing to go back to.)
    if text.is_empty() {
        return Ok(());
    }
    let history = dir.join("history");
    let versions = kept_versions(dir);
    if let Some(last) = versions.last() {
        if last.size == text.len() as u64 && crate::sealed::own_text(&last.path).map(|t| t == text).unwrap_or(false) {
            // (Kept already: what is about to change it is noted there.)
            if before.is_some() || written.taking > 0 {
                let mut who: Who = crate::sealed::own_text(&last.note()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Who { by: by.cloned(), changed, before: None, typed: None, taken: 0 });
                who.before = before.cloned().or(who.before);
                who.taken = who.taken.max(written.taking);
                write(&last.note(), serde_json::to_string(&who).map_err(|e| e.to_string())?.as_bytes())?;
            }
            return Ok(());
        }
    }
    std::fs::create_dir_all(&history).map_err(|e| e.to_string())?;
    // (What was taken out since the version before is noted there: it may be the fullest copy of it.)
    if let Some(last) = versions.last().filter(|_| written.taken_since > 0) {
        if let Some(mut who) = crate::sealed::own_text(&last.note()).and_then(|t| serde_json::from_str::<Who>(&t).ok()) {
            if who.taken < written.taken_since {
                who.taken = written.taken_since;
                write(&last.note(), serde_json::to_string(&who).map_err(|e| e.to_string())?.as_bytes())?;
            }
        }
    }
    // (Never the same second twice: the name is what tells versions apart.)
    let at = versions.last().map(|last| now.max(last.at + 1)).unwrap_or(now);
    let path = history.join(format!("{at}_{}.txt", text.lines().count()));
    // (The note first: a version is never there without it.)
    let who = serde_json::to_string(&Who { by: by.cloned(), changed, before: before.cloned(), typed: Some(written.typed), taken: written.taking }).map_err(|e| e.to_string())?;
    // (Never an agent's when a person wrote since the last one: it may be the only copy of their text.)
    let agent = !written.person && by.is_some_and(|b| !b.agent.is_empty());
    write(&path.with_extension(if agent { "agent" } else { "by" }), who.as_bytes())?;
    write(&path, text.as_bytes())?;
    let all = kept_versions(dir);
    let sizes: Vec<Thinned> = all.iter().map(|v| Thinned { at: v.at, size: v.size, agent: v.agent }).collect();
    // (What a version is worth: what was typed into it, or what was taken out after it, if that is more.)
    let worth = |at: u64| {
        let note = all.iter().find(|v| v.at == at).and_then(|v| crate::sealed::own_text(&v.note()));
        note.and_then(|t| serde_json::from_str::<Who>(&t).ok()).and_then(|w| w.typed.map(|typed| typed.max(w.taken))).unwrap_or(u64::MAX)
    };
    for gone in thin(&sizes, now, MOST_HISTORY, worth) {
        if let Some(v) = all.iter().find(|v| v.at == gone) {
            let _ = std::fs::remove_file(&v.path);
            let _ = std::fs::remove_file(v.note());
        }
    }
    Ok(())
}

/// The edit that turns `old` into `new`, place by place: lines that didn't change aren't touched, so
/// what was typed in them elsewhere (and can be taken back there) isn't taken to be replaced.
pub fn fine_diff(old: &str, new: &str) -> Option<OperationSeq> {
    use similar::{DiffTag, TextDiff};
    if old == new {
        return None;
    }
    let lines = TextDiff::configure().timeout(Duration::from_millis(500)).diff_lines(old, new);
    let (a, b): (Vec<&str>, Vec<&str>) = (old.split_inclusive('\n').collect(), new.split_inclusive('\n').collect());
    // (`similar` splits at lone CRs too: where its lines aren't ours, the one-place edit does.)
    if lines.old_slices().len() != a.len() || lines.new_slices().len() != b.len() {
        return diff(old, new);
    }
    let mut op = OperationSeq::default();
    for part in lines.ops() {
        let (was, is) = (a[part.old_range()].concat(), b[part.new_range()].concat());
        if part.tag() == DiffTag::Equal {
            op.retain(was.chars().count() as u64);
            continue;
        }
        // Within the changed lines: what they share at the start and the end stays.
        match diff(&was, &is) {
            Some(inner) => {
                for o in inner.ops() {
                    match o {
                        Operation::Retain(n) => op.retain(*n),
                        Operation::Delete(n) => op.delete(*n),
                        Operation::Insert(s) => op.insert(s),
                    }
                }
            }
            None => op.retain(was.chars().count() as u64),
        }
    }
    Some(op)
}

/// How many characters an edit types in.
fn added_chars(op: &OperationSeq) -> usize {
    op.ops().iter().map(|o| if let Operation::Insert(s) = o { s.chars().count() } else { 0 }).sum()
}

/// What `op` takes out, and who typed each character after it. `typed_by` as in `Session`, `me`: the
/// writer's place in `authors`.
struct Taken {
    typed_by: Vec<u16>,
    /// Characters a person had typed.
    of_people: u64,
    /// Characters someone else than the writer had typed.
    of_others: u64,
}

fn taken_by(typed_by: &[u16], authors: &[PadAuthor], me: u16, op: &OperationSeq) -> Taken {
    let mut t = Taken { typed_by: Vec::with_capacity(op.target_len()), of_people: 0, of_others: 0 };
    let mut at = 0;
    for o in op.ops() {
        match o {
            Operation::Retain(n) => {
                t.typed_by.extend_from_slice(&typed_by[at..at + *n as usize]);
                at += *n as usize;
            }
            Operation::Delete(n) => {
                for &i in &typed_by[at..at + *n as usize] {
                    t.of_people += (i == 0 || authors[i as usize - 1].agent.is_empty()) as u64;
                    t.of_others += (i != me) as u64;
                }
                at += *n as usize;
            }
            Operation::Insert(s) => t.typed_by.extend(std::iter::repeat_n(me, s.chars().count())),
        }
    }
    t
}

/// Whether `op` puts something into a line of `text` that a person typed: between two of their characters,
/// before its first or after its last. A digit in a number or a word in a sentence changes what it says.
/// Whole lines of its own beside theirs don't count.
fn puts_inside(text: &str, typed_by: &[u16], authors: &[PadAuthor], op: &OperationSeq) -> bool {
    let person = |i: u16| i == 0 || authors[i as usize - 1].agent.is_empty();
    let (mut chars, mut at, mut before) = (text.chars().peekable(), 0, None);
    for o in op.ops() {
        match o {
            Operation::Retain(n) | Operation::Delete(n) => {
                for _ in 0..*n {
                    before = chars.next();
                }
                at += *n as usize;
            }
            Operation::Insert(s) => {
                // The characters beside it on the same line, and whether a person typed them.
                let left = before.filter(|c| *c != '\n').map(|_| person(typed_by[at - 1]));
                let right = chars.peek().filter(|c| **c != '\n').map(|_| person(typed_by[at]));
                let into = match (left, right) {
                    (Some(l), Some(r)) => l && r,
                    (None, Some(r)) => r && !s.ends_with('\n'),
                    (Some(l), None) => l && !s.starts_with('\n'),
                    (None, None) => false,
                };
                if into {
                    return true;
                }
            }
        }
    }
    false
}

/// Whether taking `removed` of `total` characters out is much.
fn much(removed: usize, total: usize) -> bool {
    removed >= BIG_REMOVAL || (total >= HALF_FROM && removed * 2 >= total)
}

/// How many characters an edit takes out.
fn removed_chars(op: &OperationSeq) -> usize {
    op.ops().iter().map(|o| if let Operation::Delete(n) = o { *n as usize } else { 0 }).sum()
}

// ───────────────────────── the pads ─────────────────────────

impl Session {
    /// A text that is there and can't be read is never taken as empty: the pad isn't opened, so nothing
    /// typed or renamed in it writes over what it holds.
    fn load(dir: &Path) -> Result<Session, No> {
        let kept = read_kept(dir).ok_or(No::Gone)?;
        let file = dir.join("text.txt");
        let text = crate::sealed::own_text_checked(&file)
            .map_err(|e| {
                eprintln!("fileflop: {} {e}; it is left as it is and nothing is written over it", file.display());
                refused("This pad can't be read now, so it isn't opened and nothing in it was changed. The server's log says more.")
            })?
            .unwrap_or_default();
        let now = Instant::now();
        let since = Since::loaded(kept.by.as_ref(), &text);
        let typed_by = vec![0; text.chars().count()];
        Ok(Session { dir: dir.to_path_buf(), title: kept.title, created: kept.created, changed: kept.changed, pinned: kept.pinned, text, typed_by, authors: Vec::new(), since, erasing: Vec::new(), by: kept.by, handover: None, revision: 0, epoch: crate::accounts::new_id("e"), edits: VecDeque::new(), seen: HashMap::new(), unsaved_since: None, unversioned_since: None, last_edit: now, used: now })
    }

    fn kept(&self) -> Kept {
        Kept { title: self.title.clone(), created: self.created, changed: self.changed, pinned: self.pinned, by: self.by.clone() }
    }

    fn opened(&self, id: &str) -> PadOpen {
        PadOpen { info: info(id, &self.title, self.changed, &self.text, self.pinned), text: self.text.clone(), revision: self.revision, epoch: self.epoch.clone() }
    }

    /// `who`'s place in `authors`, from 1.
    fn author(&mut self, who: &PadAuthor) -> u16 {
        let at = self.authors.iter().position(|a| a == who).unwrap_or_else(|| {
            // (More writers than can be told apart: the last place is shared.)
            if self.authors.len() < u16::MAX as usize - 1 {
                self.authors.push(who.clone());
            }
            self.authors.len() - 1
        });
        at as u16 + 1
    }

    /// One of `who`'s held texts as it stands with `op`, which is not applied yet: their run of erasing, or
    /// (`theirs`) what they take out of others' typing. The list is left as it is until the edit is taken.
    fn erasing_with(&self, who: &PadAuthor, theirs: bool, op: &OperationSeq, taken: &Taken) -> Option<Erasing> {
        let (removed, added) = (removed_chars(op), added_chars(op));
        let run = self.erasing.iter().find(|((w, t), _)| w == who && *t == theirs).map(|(_, r)| r.clone());
        // (Typing after a run was kept starts afresh: what is typed now can be erased bit by bit too.)
        let mut run = run.filter(|r| theirs || !(r.kept && added > 0));
        let begins = match theirs {
            false => removed > 0,
            true => taken.of_others > 0 && self.since.writers.iter().any(|w| w != who),
        };
        if run.is_none() && begins && !self.text.is_empty() {
            let mut since = OperationSeq::default();
            since.retain(self.text.chars().count() as u64);
            run = Some(Erasing { held: self.text.clone(), since, by: self.by.clone(), changed: self.changed, person: self.since.a_person(), typed: self.since.typed, net: 0, lost: 0, kept: false, added: false });
        }
        let mut run = run?;
        run.net += if theirs { taken.of_others as i64 } else { removed as i64 - added as i64 };
        run.lost += taken.of_people;
        run.added |= added > 0;
        if !run.kept {
            run.since = run.since.compose(op).ok()?;
        }
        (theirs || run.net > 0).then_some(run)
    }

    /// Whether the text as it is now is kept as a version before `who` changes it by `op`: at the start
    /// of a burst of changes, before much is taken out (less is much of what someone else typed, where
    /// another wrote since the last version), and when another takes over. `covered` and `theirs_covered`:
    /// what is taken out is in a version already.
    fn keeps_first(&mut self, who: &PadAuthor, op: &OperationSeq, taken: &Taken, covered: bool, theirs_covered: bool) -> bool {
        if self.text.is_empty() {
            return false;
        }
        let removed = removed_chars(op);
        let big = !covered && (much(removed, self.text.chars().count()) || (op.target_len() == 0 && removed > 0));
        let by_agent = !who.agent.is_empty() && (taken.of_people > 0 || puts_inside(&self.text, &self.typed_by, &self.authors, op));
        let much_of_theirs = taken.of_others as usize >= OTHERS_REMOVAL || by_agent;
        let others = !covered && !theirs_covered && much_of_theirs && self.since.writers.iter().any(|w| w != who);
        let other = self.by.as_ref().is_some_and(|b| b != who);
        let since = |least: Duration| self.handover.map_or(true, |t| t.elapsed() >= least);
        let handover = other && since(HANDOVER_AT_MOST);
        if handover {
            self.handover = Some(Instant::now());
        }
        self.unversioned_since.is_none() || big || others || handover
    }

    /// Takes an edit made on `revision` by `who`: fits it over what came since, applies it, and gives it
    /// back as everyone is told it. `disk` is held while a version is kept first.
    fn take(&mut self, disk: &Mutex<()>, who: &PadAuthor, pad: &str, page: &str, counter: u64, revision: usize, op: OperationSeq) -> Result<PadEdit, No> {
        if revision > self.revision {
            return Err(No::Behind);
        }
        let missed = self.revision - revision;
        if missed > self.edits.len() {
            return Err(No::Behind);
        }
        let mut op = op;
        for e in self.edits.iter().skip(self.edits.len() - missed) {
            op = op.transform(&e.op).map_err(|_| refused("That edit doesn't fit the pad."))?.0;
        }
        let text = op.apply(&self.text).map_err(|_| refused("That edit doesn't fit the pad."))?;
        if text.len() > MOST_TEXT {
            return Err(refused(format!("A pad holds at most {} KB of text.", MOST_TEXT / 1024)));
        }
        // (Nothing is taken out of a pad that couldn't be kept first; adding goes on.)
        let not_kept = |e: String| {
            if removed_chars(&op) > 0 {
                return Err(refused(format!("The pad couldn't be kept first, so nothing was taken out: {e}")));
            }
            eprintln!("fileflop: a pad's version couldn't be kept: {e}");
            Ok(())
        };
        // (Should the notes of who typed what ever be out of step with the text, they start afresh as not
        // known, which errs to keeping; taking them as they are would stop the server with all pads locked.)
        let chars = self.text.chars().count();
        if self.typed_by.len() != chars {
            self.typed_by = vec![0; chars];
        }
        let me = self.author(who);
        let taken = taken_by(&self.typed_by, &self.authors, me, &op);
        let mut runs = [false, true].map(|theirs| (theirs, self.erasing_with(who, theirs, &op, &taken)));
        for (theirs, run) in &mut runs {
            let Some(r) = run.as_mut().filter(|r| !r.kept) else { continue };
            let net = r.net.max(0) as usize;
            let due = if *theirs { net >= 2 * OTHERS_REMOVAL } else { op.target_len() == 0 || much(net, r.held.chars().count()) };
            if due {
                let _disk = disk.lock().unwrap();
                let written = Written { person: r.person, typed: r.typed, taken_since: self.since.taken, taking: r.lost };
                match keep_version(&self.dir, &r.held, r.by.as_ref(), r.changed, Some(who), written, crate::model::now()) {
                    Ok(()) => r.kept = true,
                    Err(e) => not_kept(e)?,
                }
            }
        }
        // (All that a run takes out is in a version only if nothing was typed since it began; what is held of
        // others' typing has all of theirs, as long as it is kept at all.)
        let covered = runs[0].1.as_ref().is_some_and(|r| r.kept && !r.added);
        let theirs_covered = runs.iter().any(|(_, r)| r.as_ref().is_some_and(|r| r.kept));
        if self.keeps_first(who, &op, &taken, covered, theirs_covered) {
            let _disk = disk.lock().unwrap();
            match keep_version(&self.dir, &self.text, self.by.as_ref(), self.changed, Some(who), self.since.written(taken.of_people), crate::model::now()) {
                Ok(()) => self.since = Since::default(),
                Err(e) => not_kept(e)?,
            }
        }
        // (The others' held texts take in this edit; a kept one no longer has it all once something is typed.)
        let (text_was, typing) = (&self.text, added_chars(&op) > 0);
        self.erasing = std::mem::take(&mut self.erasing)
            .into_iter()
            .filter(|((w, _), _)| w != who)
            .filter_map(|(key, r)| match r.kept {
                true => (!typing).then_some((key, r)),
                false => Some((key, r.took_in(&op, text_was)?)),
            })
            .collect();
        self.erasing.extend(runs.into_iter().filter_map(|(theirs, r)| Some(((who.clone(), theirs), r?))));
        self.since.wrote(who, added_chars(&op), taken.of_people);
        self.typed_by = taken.typed_by;
        self.by = Some(who.clone());
        self.text = text;
        self.revision += 1;
        let edit = PadEdit { pad: pad.to_string(), epoch: self.epoch.clone(), revision: self.revision, page: page.to_string(), counter, op };
        self.edits.push_back(edit.clone());
        while self.edits.len() > KEPT_EDITS {
            self.edits.pop_front();
        }
        let now = Instant::now();
        self.changed = crate::model::now();
        self.last_edit = now;
        self.unsaved_since.get_or_insert(now);
        self.unversioned_since.get_or_insert(now);
        Ok(edit)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum AgentEdit {
    Fit,
    Checked,
    Restore,
}

impl Pads {
    /// Does something with a pad that is held in memory, reading it from disk first when it isn't.
    fn with<R>(&self, user: &str, pad: &str, f: impl FnOnce(&mut Session) -> R) -> Result<R, No> {
        let dir = pad_dir(user, pad)?;
        let key = (user.to_string(), pad.to_string());
        let mut open = self.open.lock().unwrap();
        if !open.contains_key(&key) {
            drop(open);
            // (Read without holding the others up; when two read at once, the first in stays.)
            let loaded = {
                let _disk = self.disk.lock().unwrap();
                Session::load(&dir)?
            };
            open = self.open.lock().unwrap();
            open.entry(key.clone()).or_insert(loaded);
        }
        let s = open.get_mut(&key).ok_or(No::Gone)?;
        s.used = Instant::now();
        Ok(f(s))
    }

    /// The person's pads: the pinned ones first, then the one changed last first.
    pub fn list(&self, user: &str) -> Vec<PadInfo> {
        let Ok(dir) = person_dir(user) else { return Vec::new() };
        let mut pads = Vec::new();
        let Ok(rd) = std::fs::read_dir(&dir) else { return pads };
        for item in rd.flatten() {
            let id = item.file_name().to_string_lossy().to_string();
            if !safe(&id) || id == "removed" {
                continue;
            }
            if let Some(p) = self.info_of(user, &id) {
                pads.push(p);
            }
        }
        sort_pads(&mut pads);
        pads
    }

    /// Whether `user` has a pad with this id (in their list, not removed).
    pub fn exists(&self, user: &str, pad: &str) -> bool {
        pad_dir(user, pad).map(|d| d.join("pad.json").is_file()).unwrap_or(false)
    }

    /// One pad as it shows in the list. What is in memory is newer than what is on disk.
    pub fn info_of(&self, user: &str, pad: &str) -> Option<PadInfo> {
        let dir = pad_dir(user, pad).ok()?;
        if let Some(p) = self.open.lock().unwrap().get(&(user.to_string(), pad.to_string())).map(|s| info(pad, &s.title, s.changed, &s.text, s.pinned)) {
            return Some(p);
        }
        let kept = read_kept(&dir)?;
        let size = crate::sealed::own_len(&dir.join("text.txt"));
        let start = read_start(&dir.join("text.txt"));
        Some(PadInfo { id: pad.to_string(), title: kept.title, changed: kept.changed, size, preview: preview(&start), pinned: kept.pinned, ..Default::default() })
    }

    pub fn create(&self, user: &str, title: &str, text: &str) -> Result<PadInfo, No> {
        if text.len() > MOST_TEXT {
            return Err(refused(format!("A pad holds at most {} KB of text.", MOST_TEXT / 1024)));
        }
        if self.list(user).len() >= MOST_PADS {
            return Err(refused(format!("You have {MOST_PADS} pads, the most there can be. Remove one first.")));
        }
        let id = crate::accounts::new_id("");
        let dir = pad_dir(user, &id)?;
        let now = crate::model::now();
        let by = PadAuthor { user: user.to_string(), agent: crate::log::key_name().unwrap_or_default(), name: String::new() };
        let kept = Kept { title: clean_title(title), created: now, changed: now, pinned: false, by: Some(by) };
        let _disk = self.disk.lock().unwrap();
        write_pad(&dir, &kept, text).map_err(|e| refused(format!("The pad couldn't be kept: {e}")))?;
        Ok(info(&id, &kept.title, now, text, false))
    }

    pub fn open(&self, user: &str, pad: &str) -> Result<PadOpen, No> {
        self.with(user, pad, |s| s.opened(pad))
    }

    /// Recheck under the edit lock so typing between opening and waiting cannot be missed.
    /// The condition variable releases the lock while asleep. Other pads can wake it too.
    pub fn wait_for_edit(&self, user: &str, base: &PadOpen, timeout: Duration) {
        let key = (user.to_string(), base.info.id.clone());
        let open = self.open.lock().unwrap();
        drop(self.changed.wait_timeout_while(open, timeout, |all| {
            all.get(&key).is_some_and(|s| s.epoch == base.epoch && s.revision == base.revision)
        }).unwrap());
    }

    /// One live edit prepared outside the lock. A guarded edit must still fit exactly the
    /// snapshot it was made on. Older, unguarded tools still fit over concurrent typing.
    pub fn agent_edit(&self, owner: &str, who: &PadAuthor, page: &str, base: &PadOpen, mode: AgentEdit, op: Option<OperationSeq>, tell: impl FnOnce(&PadEdit)) -> Result<PadOpen, No> {
        let pad = &base.info.id;
        self.with(owner, pad, |s| {
            if base.epoch != s.epoch || (mode != AgentEdit::Fit && base.revision != s.revision) {
                return Err(No::Behind);
            }
            if let Some(op) = op {
                if mode == AgentEdit::Restore {
                    // Same lock order as write_all_then. A refused restore saves nothing.
                    let _disk = self.disk.lock().unwrap();
                    keep_version(&s.dir, &s.text, s.by.as_ref(), s.changed, Some(who), s.since.written(0), crate::model::now()).map_err(refused)?;
                    s.since = Since::default();
                }
                let edit = s.take(&self.disk, who, pad, page, s.revision as u64 + 1, base.revision, op)?;
                self.changed.notify_all();
                tell(&edit);
            }
            Ok(s.opened(pad))
        })?
    }

    /// Takes an edit from a page of the person `by` in the pad of `user` (its owner; the same person
    /// unless it is shared). `tell` is called with the edit as everyone hears it, before any later edit
    /// can be taken, so the news stays in order. The same edit sent twice is taken once.
    pub fn edit(&self, user: &str, by: &str, page: &str, send: &PadSend, tell: impl FnOnce(&PadEdit)) -> Result<usize, No> {
        if send.op.base_len() > MOST_TEXT || send.op.target_len() > MOST_TEXT {
            return Err(refused(format!("A pad holds at most {} KB of text.", MOST_TEXT / 1024)));
        }
        // (A program with a key can type too: over the same routes as the page.)
        let who = PadAuthor { user: by.to_string(), agent: crate::log::key_name().unwrap_or_default(), name: String::new() };
        self.with(user, &send.pad, |s| {
            if send.epoch != s.epoch {
                return Err(No::Behind);
            }
            // (A page's name is its person's: someone else naming the same one is another page.)
            let page_key = format!("{by}/{page}");
            // A resend (its answer was lost) has the same counter and was made before the revision it gave;
            // the same counter on a later revision is a new edit, from a page that opened the pad again.
            if let Some((counter, revision, _)) = s.seen.get(&page_key) {
                if *counter == send.counter && send.revision < *revision {
                    return Ok(*revision);
                }
            }
            let edit = s.take(&self.disk, &who, &send.pad, page, send.counter, send.revision, send.op.clone())?;
            if s.seen.len() > 64 {
                s.seen.retain(|_, (_, _, at)| at.elapsed() < Duration::from_secs(3600));
            }
            s.seen.insert(page_key, (send.counter, edit.revision, Instant::now()));
            self.changed.notify_all();
            tell(&edit);
            Ok(edit.revision)
        })?
    }

    /// What a page at `revision` missed; everything anew when that is too long ago or from before a restart.
    pub fn since(&self, user: &str, pad: &str, epoch: &str, revision: usize) -> Result<PadSince, No> {
        self.with(user, pad, |s| {
            let missed = s.revision.saturating_sub(revision);
            if epoch != s.epoch || revision > s.revision || missed > s.edits.len() {
                PadSince::Anew(s.opened(pad))
            } else {
                PadSince::Edits(s.edits.iter().skip(s.edits.len() - missed).cloned().collect())
            }
        })
    }

    pub fn rename(&self, user: &str, pad: &str, title: &str) -> Result<PadInfo, No> {
        let (dir, kept, text, i) = self.with(user, pad, |s| {
            s.title = clean_title(title);
            (s.dir.clone(), s.kept(), s.text.clone(), info(pad, &s.title, s.changed, &s.text, s.pinned))
        })?;
        let _disk = self.disk.lock().unwrap();
        write_pad(&dir, &kept, &text).map_err(|e| refused(format!("The title couldn't be kept: {e}")))?;
        Ok(i)
    }

    /// Pins a pad to the top of the list, or takes the pin away. (Not a change of the pad: its time stays.)
    pub fn pin(&self, user: &str, pad: &str, pinned: bool) -> Result<PadInfo, No> {
        let (dir, kept, text, i) = self.with(user, pad, |s| {
            s.pinned = pinned;
            (s.dir.clone(), s.kept(), s.text.clone(), info(pad, &s.title, s.changed, &s.text, s.pinned))
        })?;
        let _disk = self.disk.lock().unwrap();
        write_pad(&dir, &kept, &text).map_err(|e| refused(format!("The pin couldn't be kept: {e}")))?;
        Ok(i)
    }

    /// Takes a pad away: it leaves the list, and stays in `removed/` for a month.
    pub fn remove(&self, user: &str, pad: &str) -> Result<(), No> {
        let dir = pad_dir(user, pad)?;
        let last = self.open.lock().unwrap().remove(&(user.to_string(), pad.to_string()));
        self.changed.notify_all();
        let _disk = self.disk.lock().unwrap();
        if let Some(s) = last {
            // What was typed last goes along.
            let _ = write_pad(&dir, &s.kept(), &s.text);
        }
        if !dir.join("pad.json").is_file() {
            return Err(No::Gone);
        }
        let removed = person_dir(user)?.join("removed");
        std::fs::create_dir_all(&removed).map_err(refused)?;
        std::fs::rename(&dir, removed.join(format!("{}-{pad}", crate::model::now()))).map_err(|e| refused(format!("The pad couldn't be removed: {e}")))
    }

    /// The pads taken away in the last month, the one removed last first. `id` is the name it is kept
    /// under ("<when>-<pad id>"), `changed` when it was removed.
    pub fn removed(&self, user: &str) -> Vec<PadInfo> {
        let Ok(dir) = person_dir(user) else { return Vec::new() };
        let mut pads = Vec::new();
        let Ok(rd) = std::fs::read_dir(dir.join("removed")) else { return pads };
        for item in rd.flatten() {
            let name = item.file_name().to_string_lossy().to_string();
            let Some((when, _)) = removed_name(&name) else { continue };
            let Some(kept) = read_kept(&item.path()) else { continue };
            let size = crate::sealed::own_len(&item.path().join("text.txt"));
            let start = read_start(&item.path().join("text.txt"));
            pads.push(PadInfo { id: name, title: kept.title, changed: when, size, preview: preview(&start), pinned: kept.pinned, ..Default::default() });
        }
        pads.sort_by(|a, b| b.changed.cmp(&a.changed).then(a.id.cmp(&b.id)));
        pads
    }

    /// Puts a removed pad back in the list, with its text and history. Under its own id, or a new one
    /// when that is taken.
    pub fn bring_back(&self, user: &str, name: &str) -> Result<PadInfo, No> {
        let (_, id) = removed_name(name).ok_or(No::Gone)?;
        let from = person_dir(user)?.join("removed").join(name);
        if self.list(user).len() >= MOST_PADS {
            return Err(refused(format!("You have {MOST_PADS} pads, the most there can be. Remove one first.")));
        }
        let _disk = self.disk.lock().unwrap();
        let kept = read_kept(&from).ok_or(No::Gone)?;
        let mut id = id.to_string();
        if pad_dir(user, &id)?.exists() {
            id = crate::accounts::new_id("");
        }
        let to = pad_dir(user, &id)?;
        std::fs::rename(&from, &to).map_err(|e| refused(format!("The pad couldn't be brought back: {e}")))?;
        let text = read_start(&to.join("text.txt"));
        let size = crate::sealed::own_len(&to.join("text.txt"));
        Ok(PadInfo { id, title: kept.title, changed: kept.changed, size, preview: preview(&text), pinned: kept.pinned, ..Default::default() })
    }

    /// The text as it is now.
    pub fn text(&self, user: &str, pad: &str) -> Result<(String, String), No> {
        self.with(user, pad, |s| (s.title.clone(), s.text.clone()))
    }

    /// The kept versions, newest first.
    pub fn versions(&self, user: &str, pad: &str) -> Result<Vec<PadVersion>, No> {
        let dir = pad_dir(user, pad)?;
        if !dir.join("pad.json").is_file() {
            return Err(No::Gone);
        }
        let versions = kept_versions(&dir).into_iter().rev().map(|v| {
            let who: Option<Who> = crate::sealed::own_text(&v.note()).and_then(|t| serde_json::from_str(&t).ok());
            let at = who.as_ref().map(|w| w.changed).unwrap_or(v.at);
            let (by, before) = who.map_or((None, None), |w| (w.by, w.before));
            PadVersion { id: format!("{}_{}", v.at, v.lines), at, size: v.size, lines: v.lines, by, before }
        });
        Ok(versions.collect())
    }

    pub fn version_text(&self, user: &str, pad: &str, version: &str) -> Result<String, No> {
        let dir = pad_dir(user, pad)?;
        if version.is_empty() || version.len() > 40 || !version.chars().all(|c| c.is_ascii_digit() || c == '_') {
            return Err(No::Gone);
        }
        crate::sealed::own_text(&dir.join("history").join(format!("{version}.txt"))).ok_or(No::Gone)
    }

    /// Makes an earlier version the pad's text again. What the pad held is kept as a version first, so
    /// nothing is lost by going back; the change reaches open pages as an edit like any other.
    pub fn restore(&self, user: &str, pad: &str, version: &str, tell: impl FnOnce(&PadEdit)) -> Result<(), No> {
        let old = self.version_text(user, pad, version)?;
        let who = PadAuthor { user: user.to_string(), agent: crate::log::key_name().unwrap_or_default(), name: String::new() };
        // (In one go: nothing typed can come between keeping what is there and putting the old text back.)
        self.with(user, pad, |s| {
            let Some(op) = fine_diff(&s.text, &old) else { return Ok(()) };
            {
                let _disk = self.disk.lock().unwrap();
                keep_version(&s.dir, &s.text, s.by.as_ref(), s.changed, Some(&who), s.since.written(0), crate::model::now()).map_err(refused)?;
                s.since = Since::default();
            }
            let edit = s.take(&self.disk, &who, pad, "", 0, s.revision, op)?;
            self.changed.notify_all();
            tell(&edit);
            Ok(())
        })?
    }

    /// Now and then: writes what was typed, keeps versions, and forgets pads nobody has open.
    pub fn tick(&self) {
        let now = Instant::now();
        let mut to_save: Vec<((String, String), PathBuf, Kept, String, Option<Since>)> = Vec::new();
        {
            let mut open = self.open.lock().unwrap();
            for (key, s) in open.iter_mut() {
                let quiet = now.duration_since(s.last_edit);
                let save = s.unsaved_since.map(|t| quiet >= SAVE_AFTER || now.duration_since(t) >= SAVE_AT_LEAST).unwrap_or(false);
                let version = s.unversioned_since.map(|t| quiet >= VERSION_AFTER || now.duration_since(t) >= VERSION_AT_LEAST).unwrap_or(false);
                if save || version {
                    s.unsaved_since = None;
                    let version = version.then(|| {
                        s.unversioned_since = None;
                        std::mem::take(&mut s.since)
                    });
                    to_save.push((key.clone(), s.dir.clone(), s.kept(), s.text.clone(), version));
                }
            }
            // (Only what is written and has its version leaves the memory: not what is being written now, which
            // may fail and be tried again.)
            open.retain(|k, s| s.unsaved_since.is_some() || s.unversioned_since.is_some() || now.duration_since(s.used) < FORGET_AFTER || to_save.iter().any(|(key, ..)| key == k));
        }
        if to_save.is_empty() {
            return;
        }
        let mut failed = Vec::new();
        let disk = self.disk.lock().unwrap();
        for (key, dir, kept, text, version) in to_save {
            // (A pad that was removed meanwhile has no folder any more: nothing is written.)
            if !dir.join("pad.json").is_file() {
                continue;
            }
            if let Err(e) = write_pad(&dir, &kept, &text) {
                eprintln!("fileflop: a pad couldn't be written, it is tried again: {e}");
                failed.push(key);
            }
            if let Some(since) = version {
                if let Err(e) = keep_version(&dir, &text, kept.by.as_ref(), kept.changed, None, since.written(0), crate::model::now()) {
                    eprintln!("fileflop: a pad's version couldn't be kept: {e}");
                }
            }
        }
        drop(disk);
        // (What couldn't be written is tried again at the next tick, and stays in memory until then.)
        if !failed.is_empty() {
            let mut open = self.open.lock().unwrap();
            for key in failed {
                if let Some(s) = open.get_mut(&key) {
                    s.unsaved_since.get_or_insert(now);
                }
            }
        }
    }

    /// Writes everything that is held in memory and not written yet, with a version of each.
    #[cfg(test)]
    pub fn write_all(&self) {
        self.write_all_then(|_, _| {});
    }

    /// Writes everything that is held in memory and not written yet, with a version of each, then calls
    /// `then` (how many were written, how many couldn't be) while still holding the pads: no edit is taken
    /// after what was written (the server stops in `then`, see stop.rs).
    pub fn write_all_then(&self, then: impl FnOnce(usize, usize)) {
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        let _disk = self.disk.lock().unwrap_or_else(|e| e.into_inner());
        let (mut written, mut failed) = (0, 0);
        for s in open.values_mut().filter(|s| s.unsaved_since.is_some() || s.unversioned_since.is_some()) {
            // (A pad that was removed meanwhile has no folder any more: nothing is written.)
            if !s.dir.join("pad.json").is_file() {
                continue;
            }
            match write_pad(&s.dir, &s.kept(), &s.text) {
                Ok(()) => {
                    s.unsaved_since = None;
                    written += 1;
                }
                Err(e) => {
                    eprintln!("fileflop: the pad in {} couldn't be written: {e}", s.dir.display());
                    failed += 1;
                    continue;
                }
            }
            match keep_version(&s.dir, &s.text, s.by.as_ref(), s.changed, None, s.since.written(0), crate::model::now()) {
                Ok(()) => (s.unversioned_since, s.since) = (None, Since::default()),
                Err(e) => eprintln!("fileflop: a version of the pad in {} couldn't be kept: {e}", s.dir.display()),
            }
        }
        then(written, failed);
    }
}

fn read_start(path: &Path) -> String {
    use std::io::Read;
    let mut bytes = Vec::new();
    if let Ok((f, _)) = crate::sealed::own_open(path) {
        let _ = f.take(1200).read_to_end(&mut bytes);
    }
    String::from_utf8_lossy(&bytes).to_string()
}

/// The parts of the name a removed pad is kept under: when it was removed, and its id. Anything else
/// (a name that would lead elsewhere) is no removed pad.
fn removed_name(name: &str) -> Option<(u64, &str)> {
    let (when, id) = name.split_once('-')?;
    if when.is_empty() || when.len() > 12 || !when.chars().all(|c| c.is_ascii_digit()) || !safe(id) || id == "removed" {
        return None;
    }
    Some((when.parse().ok()?, id))
}

/// Removed pads that were kept long enough go for good.
fn forget_removed() {
    let now = crate::model::now();
    let Ok(people) = std::fs::read_dir(store::pads_dir()) else { return };
    for person in people.flatten() {
        let Ok(rd) = std::fs::read_dir(person.path().join("removed")) else { continue };
        for item in rd.flatten() {
            let name = item.file_name().to_string_lossy().to_string();
            let when = name.split_once('-').and_then(|(t, _)| t.parse::<u64>().ok());
            if when.map(|t| now.saturating_sub(t) > REMOVED_KEPT).unwrap_or(false) {
                let _ = std::fs::remove_dir_all(item.path());
            }
        }
    }
}

/// Starts the thread that writes pads a moment after they were typed in.
/// (And the one that writes them when the server is stopped, see stop.rs.)
pub fn watch(app: std::sync::Arc<crate::http::App>) {
    crate::stop::watch(app.clone());
    std::thread::spawn(move || {
        let mut ticks = 0u64;
        loop {
            if ticks % 3600 == 0 {
                forget_removed();
            }
            ticks += 1;
            std::thread::sleep(Duration::from_secs(1));
            app.pads.tick();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use fileflop_shared::pad::PadClient;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fileflop-test-{}-pads-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        store::TEST_ROOT.with(|r| *r.borrow_mut() = Some(d.clone()));
        d
    }

    #[test]
    fn a_page_that_opens_a_pad_again_is_heard() {
        let root = scratch("again");
        let pads = Pads::default();
        let made = pads.create("alice01", "List", "milk\n").unwrap();
        let mut page = PadClient::new(&pads.open("alice01", &made.id).unwrap(), "one");
        page.typed("milk\neggs\n");
        let first = page.to_send().unwrap();
        assert_eq!(pads.edit("alice01", "alice01", "one", &first, |_| {}).unwrap(), 1);
        // Sent again (its answer was lost): taken once.
        assert_eq!(pads.edit("alice01", "alice01", "one", &first, |_| {}).unwrap(), 1);
        // The same page opens the pad again: its counting starts anew, and its first edit is still taken.
        let mut again = PadClient::new(&pads.open("alice01", &made.id).unwrap(), "one");
        again.typed("milk\neggs\nbread\n");
        let next = again.to_send().unwrap();
        assert_eq!(next.counter, first.counter);
        assert_eq!(pads.edit("alice01", "alice01", "one", &next, |_| {}).unwrap(), 2);
        assert_eq!(pads.text("alice01", &made.id).unwrap().1, "milk\neggs\nbread\n");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn guarded_edit_cannot_pass_typing_between_read_and_commit() {
        let root = scratch("agent");
        let pads = Pads::default();
        let made = pads.create("alice01", "List", "milk").unwrap();
        let base = pads.open("alice01", &made.id).unwrap();
        let mut page = PadClient::new(&base, "one");
        page.typed("milk and eggs");
        let send = page.to_send().unwrap();
        pads.edit("alice01", "alice01", "one", &send, |e| { page.server(e); }).unwrap();
        let result = pads.agent_edit("alice01", &agent("alice01"), "agent", &base, AgentEdit::Checked, diff(&base.text, ""), |_| panic!("sent stale edit"));
        assert!(matches!(result, Err(No::Behind)));
        let current = pads.open("alice01", &made.id).unwrap();
        assert_eq!(current.text, "milk and eggs");
        pads.agent_edit("alice01", &agent("alice01"), "agent", &current, AgentEdit::Checked, diff(&current.text, "bread"), |e| { page.server(e); }).unwrap();
        assert_eq!(page.text, "bread");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn two_pages_type_in_one_pad() {
        let root = scratch("type");
        let pads = Pads::default();
        let made = pads.create("alice01", "  Shopping\nlist ", "milk\n").unwrap();
        assert_eq!(made.title, "Shoppinglist");
        let open = pads.open("alice01", &made.id).unwrap();
        let (mut one, mut two) = (PadClient::new(&open, "one"), PadClient::new(&open, "two"));
        let told = std::cell::RefCell::new(Vec::new());
        let tell = |e: &PadEdit| told.borrow_mut().push(e.clone());

        // Both type on the same revision; the server fits the second over the first.
        one.typed("milk\neggs\n");
        two.typed("oat milk\n");
        let first = one.to_send().unwrap();
        assert_eq!(pads.edit("alice01", "alice01", "one", &first, tell).unwrap(), 1);
        assert_eq!(pads.edit("alice01", "alice01", "two", &two.to_send().unwrap(), tell).unwrap(), 2);
        // The same edit sent again (its answer was lost) is taken once.
        assert_eq!(pads.edit("alice01", "alice01", "one", &first, tell).unwrap(), 1);
        assert_eq!(told.borrow().len(), 2);
        for e in told.borrow().iter() {
            one.server(e);
            two.server(e);
        }
        assert_eq!(one.text, "oat milk\neggs\n");
        assert_eq!(two.text, one.text);
        assert_eq!(pads.text("alice01", &made.id).unwrap().1, one.text);

        // A page that fell behind gets what it missed; one from before a restart gets everything anew.
        assert!(matches!(pads.since("alice01", &made.id, &open.epoch, 1).unwrap(), PadSince::Edits(e) if e.len() == 1 && e[0].revision == 2));
        assert!(matches!(pads.since("alice01", &made.id, "another", 1).unwrap(), PadSince::Anew(o) if o.revision == 2));

        // Edits that can't be: from the future, on a wrong length, over the limit, from before a restart.
        let mut bad = first.clone();
        bad.counter = 9;
        bad.revision = 99;
        assert_eq!(pads.edit("alice01", "alice01", "one", &bad, tell), Err(No::Behind));
        bad.revision = 2;
        assert!(matches!(pads.edit("alice01", "alice01", "one", &bad, tell), Err(No::Refused(_))), "made for a text of another length");
        let mut big = OperationSeq::default();
        big.retain(one.text.chars().count() as u64);
        big.insert(&"x".repeat(MOST_TEXT));
        let too_big = PadSend { pad: made.id.clone(), epoch: open.epoch.clone(), revision: 2, counter: 10, op: big };
        assert!(matches!(pads.edit("alice01", "alice01", "one", &too_big, tell), Err(No::Refused(_))));
        bad.epoch = "old".into();
        assert_eq!(pads.edit("alice01", "alice01", "one", &bad, tell), Err(No::Behind));
        assert_eq!(told.borrow().len(), 2, "nothing of that was told to anyone");

        // Written to disk; read again by a server that starts later.
        pads.write_all();
        let later = Pads::default();
        assert_eq!(later.open("alice01", &made.id).unwrap().text, "oat milk\neggs\n");
        assert_eq!(later.list("alice01")[0].preview, "oat milk\neggs");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_pad_is_only_its_owners() {
        let root = scratch("owner");
        let pads = Pads::default();
        let made = pads.create("alice01", "Mine", "secret").unwrap();
        assert_eq!(pads.open("riley01", &made.id), Err(No::Gone));
        assert_eq!(pads.text("riley01", &made.id), Err(No::Gone));
        assert_eq!(pads.versions("riley01", &made.id), Err(No::Gone));
        assert_eq!(pads.remove("riley01", &made.id), Err(No::Gone));
        assert!(pads.list("riley01").is_empty());
        // Names that would lead elsewhere are never looked for.
        for id in ["..", "../alice01", "removed", "", "a/b", "alice01/../x"] {
            assert_eq!(pads.open("alice01", id), Err(No::Gone), "{id}");
            assert_eq!(pads.open(id, &made.id), Err(No::Gone), "{id}");
        }
        assert_eq!(pads.version_text("alice01", &made.id, "../text"), Err(No::Gone));
        // Removing takes it from the list and keeps it aside.
        pads.remove("alice01", &made.id).unwrap();
        assert!(pads.list("alice01").is_empty());
        assert_eq!(pads.open("alice01", &made.id), Err(No::Gone));
        let aside: Vec<_> = std::fs::read_dir(root.join("data/pads/alice01/removed")).unwrap().flatten().collect();
        assert_eq!(aside.len(), 1);
        assert_eq!(std::fs::read_to_string(aside[0].path().join("text.txt")).unwrap(), "secret");
        // It is in the list of removed pads, of its owner only, and comes back with its text.
        let gone = pads.removed("alice01");
        assert_eq!((gone.len(), gone[0].title.as_str(), gone[0].preview.as_str()), (1, "Mine", "secret"));
        assert!(pads.removed("riley01").is_empty());
        assert_eq!(pads.bring_back("riley01", &gone[0].id), Err(No::Gone));
        for name in ["..", "../removed", "1-..", "x-abcd", "12", "1-a/b", &format!("../{}", gone[0].id), &format!("{}/..", gone[0].id)] {
            assert_eq!(pads.bring_back("alice01", name), Err(No::Gone), "{name}");
        }
        let back = pads.bring_back("alice01", &gone[0].id).unwrap();
        assert_eq!(back.id, made.id);
        assert_eq!(pads.open("alice01", &made.id).unwrap().text, "secret");
        assert!(pads.removed("alice01").is_empty());
        assert_eq!(pads.bring_back("alice01", &gone[0].id), Err(No::Gone));
        // When its id was taken meanwhile, it comes back under a new one.
        pads.remove("alice01", &made.id).unwrap();
        let gone = pads.removed("alice01");
        std::fs::create_dir_all(root.join("data/pads/alice01").join(&made.id)).unwrap();
        let back = pads.bring_back("alice01", &gone[0].id).unwrap();
        assert_ne!(back.id, made.id);
        assert_eq!(pads.open("alice01", &back.id).unwrap().text, "secret");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_pin_is_kept_with_the_pad() {
        let root = scratch("pin");
        let pads = Pads::default();
        let old = pads.create("alice01", "Old", "a").unwrap();
        // (A second later, so "New" is the one changed last.)
        let dir = root.join("data/pads/alice01");
        let kept = |id: &str| std::fs::read_to_string(dir.join(id).join("pad.json")).unwrap();
        std::fs::write(dir.join(&old.id).join("pad.json"), kept(&old.id).replace(&format!("\"changed\": {}", old.changed), "\"changed\": 1")).unwrap();
        let new = pads.create("alice01", "New", "b").unwrap();
        let order = |pads: &Pads| pads.list("alice01").iter().map(|p| (p.title.clone(), p.pinned)).collect::<Vec<_>>();
        assert_eq!(order(&pads), [("New".to_string(), false), ("Old".to_string(), false)]);
        let pinned = pads.pin("alice01", &old.id, true).unwrap();
        assert!(pinned.pinned);
        assert_eq!(pinned.changed, 1, "pinning isn't a change of the pad");
        assert_eq!(order(&pads), [("Old".to_string(), true), ("New".to_string(), false)]);
        // Kept on disk: a server that starts later has it too, also after the text was written again.
        pads.write_all();
        let later = Pads::default();
        assert_eq!(order(&later), [("Old".to_string(), true), ("New".to_string(), false)]);
        assert!(later.open("alice01", &old.id).unwrap().info.pinned);
        // Only the owner's, only a pad that is there.
        assert_eq!(pads.pin("riley01", &old.id, false), Err(No::Gone));
        assert_eq!(pads.pin("alice01", "../alice01", true), Err(No::Gone));
        pads.pin("alice01", &old.id, false).unwrap();
        assert_eq!(order(&Pads::default())[0], ("New".to_string(), false));
        // A pad kept before there were pins still reads.
        std::fs::write(dir.join(&new.id).join("pad.json"), r#"{"title":"Before pins","created":1,"changed":2}"#).unwrap();
        assert!(Pads::default().list("alice01").iter().any(|p| p.title == "Before pins" && !p.pinned));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn versions_are_kept_and_brought_back() {
        let root = scratch("versions");
        let pads = Pads::default();
        let made = pads.create("alice01", "Notes", "one\n").unwrap();
        let open = pads.open("alice01", &made.id).unwrap();
        let mut page = PadClient::new(&open, "one");
        pads.write_all();
        assert!(pads.versions("alice01", &made.id).unwrap().is_empty(), "nothing typed, nothing kept");
        page.typed("one\ntwo\n");
        pads.edit("alice01", "alice01", "one", &page.to_send().unwrap(), |e| assert_eq!(page.clone().server(e), fileflop_shared::pad::Took::Mine)).unwrap();
        pads.write_all();
        let versions = pads.versions("alice01", &made.id).unwrap();
        // (What the pad was made with, kept before the first change, and what was typed.)
        assert_eq!((versions.len(), versions[0].lines, versions[1].lines), (2, 2, 1));
        // The same text isn't kept twice.
        let dir = root.join("data/pads/alice01").join(&made.id);
        keep_version(&dir, "one\ntwo\n", None, 0, None, Since::default().written(0), crate::model::now() + 5).unwrap();
        assert_eq!(pads.versions("alice01", &made.id).unwrap().len(), 2);
        keep_version(&dir, "older text\n", None, crate::model::now(), None, Since::default().written(0), crate::model::now() + 6).unwrap();
        let versions = pads.versions("alice01", &made.id).unwrap();
        assert_eq!(pads.version_text("alice01", &made.id, &versions[0].id).unwrap(), "older text\n");
        // Bringing one back: an edit like any other, and what was there is kept first.
        let mut heard = None;
        pads.restore("alice01", &made.id, &versions[0].id, |e| heard = Some(e.clone())).unwrap();
        assert_eq!(pads.text("alice01", &made.id).unwrap().1, "older text\n");
        assert_eq!(heard.unwrap().revision, 2);
        let texts: Vec<String> = pads.versions("alice01", &made.id).unwrap().iter().map(|v| pads.version_text("alice01", &made.id, &v.id).unwrap()).collect();
        assert!(texts.contains(&"one\ntwo\n".to_string()));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn history_is_thinned() {
        let now = 100 * DAY;
        let hour = 3600;
        // Three in the last day: all stay.
        assert!(thinned(&[(now - 3 * hour, 10, false), (now - 2 * hour, 10, false), (now - 60, 10, false)], now, 1000).is_empty());
        // Three within one hour, a week ago: the newest of the hour stays.
        let base = (now - 7 * DAY) / hour * hour;
        assert_eq!(thinned(&[(base + 10, 10, false), (base + 20, 10, false), (base + 30, 10, false), (now - 60, 10, false)], now, 1000), vec![base + 10, base + 20]);
        // Two hours of one day, two months ago: the newest of the day stays.
        let base = (now - 60 * DAY) / DAY * DAY;
        assert_eq!(thinned(&[(base + hour, 10, false), (base + 5 * hour, 10, false), (now - 60, 10, false)], now, 1000), vec![base + hour]);
        // Too much altogether: the oldest go, the newest never.
        assert_eq!(thinned(&[(now - 300, 600, false), (now - 200, 600, false), (now - 100, 600, false)], now, 1000), vec![now - 300, now - 200]);
        assert!(thinned(&[(now - 100, 5000, false)], now, 1000).is_empty());
    }

    fn thinned(v: &[(u64, u64, bool)], now: u64, most: u64) -> Vec<u64> {
        let v: Vec<Thinned> = v.iter().map(|&(at, size, agent)| Thinned { at, size, agent }).collect();
        thin(&v, now, most, |_| 0)
    }

    #[test]
    fn agents_versions_go_first_and_edits_touch_only_what_changed() {
        for (a, b) in [("", "x"), ("x", ""), ("top\nmine\n", "new\ntop\nmine\nend"), ("a\rb\n", "a\rc\n"), ("é\n🐟\nz", "é\n🐟!\nz\n")] {
            assert_eq!(fine_diff(a, b).unwrap().apply(a).unwrap(), b, "{a:?} -> {b:?}");
        }
        let op = fine_diff("top\nmine\n", "new\ntop\nmine\nend").unwrap();
        assert_eq!(removed_chars(&op), 0, "nothing of the person's lines is taken out");
        let now = 100 * DAY;
        // Over the limit: the agent's go before the person's, though they are newer.
        let v = [(now - 400, 600, false), (now - 300, 600, true), (now - 200, 600, true), (now - 100, 600, false)];
        assert_eq!(thinned(&v, now, 1300), vec![now - 300, now - 200]);
        let many: Vec<(u64, u64, bool)> = (0..MOST_VERSIONS as u64 + 3).map(|i| (now - 1000 + i, 1, false)).collect();
        assert_eq!(thinned(&many, now, 1 << 30).len(), 3);
    }

    fn agent(user: &str) -> PadAuthor {
        PadAuthor { user: user.into(), agent: "Helper".into(), name: String::new() }
    }

    /// Types the pad's text into `new`, as the person's page does.
    fn types(pads: &Pads, id: &str, new: &str) {
        let mut page = PadClient::new(&pads.open("alice01", id).unwrap(), "one");
        page.typed(new);
        let mut send = page.to_send().unwrap();
        send.counter = crate::model::now() + send.revision as u64;
        pads.edit("alice01", "alice01", "one", &send, |_| {}).unwrap();
    }

    fn agent_writes(pads: &Pads, id: &str, new: &str) {
        let base = pads.open("alice01", id).unwrap();
        pads.agent_edit("alice01", &agent("alice01"), "agent", &base, AgentEdit::Checked, diff(&base.text, new), |_| {}).unwrap();
    }

    fn texts(pads: &Pads, id: &str) -> Vec<(String, String)> {
        pads.versions("alice01", id).unwrap().iter().map(|v| (pads.version_text("alice01", id, &v.id).unwrap(), v.by.as_ref().map(|b| b.agent.clone()).unwrap_or("?".into()))).collect()
    }

    #[test]
    fn what_was_there_is_kept_before_it_is_changed_or_emptied() {
        let root = scratch("first");
        let pads = Pads::default();
        let made = pads.create("alice01", "Notes", "the first text\n").unwrap();
        // The text a pad was made with is kept at the first change of it.
        types(&pads, &made.id, "the first text\nand typing");
        assert_eq!(texts(&pads, &made.id), [("the first text\n".to_string(), String::new())]);
        // An agent writes over it while the person is typing (no time has passed): kept first.
        agent_writes(&pads, &made.id, "agent's own");
        assert_eq!(texts(&pads, &made.id)[0], ("the first text\nand typing".to_string(), String::new()));
        // The person goes on, over the agent's text: that is kept too, said to be the agent's.
        types(&pads, &made.id, "a");
        assert_eq!(texts(&pads, &made.id)[0], ("agent's own".to_string(), "Helper".to_string()));
        // A long text emptied in one go can be had back.
        let long = "words ".repeat(100);
        types(&pads, &made.id, &long);
        types(&pads, &made.id, "");
        assert_eq!(texts(&pads, &made.id)[0].0, long);
        let newest = pads.versions("alice01", &made.id).unwrap()[0].id.clone();
        pads.restore("alice01", &made.id, &newest, |_| {}).unwrap();
        assert_eq!(pads.text("alice01", &made.id).unwrap().1, long);
        assert!(texts(&pads, &made.id).iter().all(|(t, _)| !t.is_empty()), "the emptied pad itself isn't a version");
        // Typing on makes no more of them.
        let many = pads.versions("alice01", &made.id).unwrap().len();
        for i in 0..20 {
            types(&pads, &made.id, &format!("{long}{}", "x".repeat(i + 1)));
        }
        assert_eq!(pads.versions("alice01", &made.id).unwrap().len(), many);
        // A removed pad comes back with them.
        pads.remove("alice01", &made.id).unwrap();
        let gone = pads.removed("alice01");
        pads.bring_back("alice01", &gone[0].id).unwrap();
        assert!(pads.versions("alice01", &made.id).unwrap().len() >= many);
        assert_eq!(pads.versions("riley01", &made.id), Err(No::Gone));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_text_from_before_an_agent_says_so() {
        let root = scratch("before");
        let pads = Pads::default();
        let made = pads.create("alice01", "Notes", "").unwrap();
        types(&pads, &made.id, "mine");
        // (No time has passed, and the agent only adds.)
        agent_writes(&pads, &made.id, "mine and the agent's");
        let kept = &pads.versions("alice01", &made.id).unwrap()[0];
        assert_eq!(pads.version_text("alice01", &made.id, &kept.id).unwrap(), "mine");
        assert_eq!(kept.before.as_ref().map(|b| b.agent.as_str()), Some("Helper"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_agent_writing_again_and_again_leaves_the_persons_text_in_the_history() {
        let root = scratch("flood");
        let pads = Pads::default();
        let made = pads.create("alice01", "Notes", "").unwrap();
        let mine = "mine ".repeat(1000);
        types(&pads, &made.id, &mine);
        for i in 0..30u8 {
            // (Each one takes out all that was there, so each is kept first.)
            agent_writes(&pads, &made.id, &char::from(b'a' + i % 26).to_string().repeat(MOST_TEXT - 10));
        }
        let kept = kept_versions(&pad_dir("alice01", &made.id).unwrap());
        assert!(kept.iter().map(|v| v.size).sum::<u64>() <= MOST_HISTORY);
        assert!(texts(&pads, &made.id).iter().any(|(t, by)| *t == mine && by.is_empty()));
        let _ = std::fs::remove_dir_all(root);
    }

    fn types_as(pads: &Pads, who: &str, id: &str, new: &str) {
        let mut page = PadClient::new(&pads.open("alice01", id).unwrap(), who);
        page.typed(new);
        let mut send = page.to_send().unwrap();
        send.counter = crate::model::now() + send.revision as u64;
        pads.edit("alice01", who, who, &send, |_| {}).unwrap();
    }

    fn held(pads: &Pads, id: &str, part: &str) -> bool {
        texts(pads, id).iter().any(|(t, _)| t.contains(part))
    }

    #[test]
    fn what_another_wrote_since_the_last_version_is_kept_before_it_is_removed() {
        let root = scratch("since");
        let pads = Pads::default();
        let made = pads.create("alice01", "Notes", "").unwrap();
        let add = |more: &str| pads.text("alice01", &made.id).unwrap().1 + more;
        types(&pads, &made.id, "start\n");
        agent_writes(&pads, &made.id, &add("agent one\n"));
        types(&pads, &made.id, &add("My precious sentence.\n"));
        agent_writes(&pads, &made.id, &add("agent two\n"));
        // (The agent wrote last, and only a little goes.)
        let without = add("").replace("My precious sentence.\n", "");
        agent_writes(&pads, &made.id, &without);
        assert!(held(&pads, &made.id, "My precious sentence."), "{:?}", texts(&pads, &made.id));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn what_a_second_person_removes_of_the_first_is_kept() {
        let root = scratch("two");
        let pads = Pads::default();
        let made = pads.create("alice01", "Notes", "").unwrap();
        let add = |more: &str| pads.text("alice01", &made.id).unwrap().1 + more;
        types(&pads, &made.id, "start\n");
        types_as(&pads, "riley01", &made.id, &add("Riley's note. "));
        types(&pads, &made.id, &add("Alice's line. "));
        types_as(&pads, "riley01", &made.id, &add("more"));
        let without = add("").replace("Alice's line. ", "");
        types_as(&pads, "riley01", &made.id, &without);
        assert!(held(&pads, &made.id, "Alice's line."), "{:?}", texts(&pads, &made.id));
        let _ = std::fs::remove_dir_all(root);
    }

    /// Takes the text away from its end, five characters an edit.
    fn erase(pads: &Pads, id: &str) {
        let mut left: Vec<char> = pads.text("alice01", id).unwrap().1.chars().collect();
        while !left.is_empty() {
            left.truncate(left.len().saturating_sub(5));
            types(pads, id, &left.iter().collect::<String>());
        }
    }

    #[test]
    fn erasing_bit_by_bit_keeps_the_text_from_before() {
        let root = scratch("erase");
        let pads = Pads::default();
        let long = "eight c. ".repeat(90);
        let made = pads.create("alice01", "Notes", "").unwrap();
        types(&pads, &made.id, &long);
        erase(&pads, &made.id);
        assert!(texts(&pads, &made.id).iter().any(|(t, _)| *t == long));
        assert!(pads.versions("alice01", &made.id).unwrap().len() <= 2, "one version for the run, not one a step");
        // A new pad, shorter than "half" counts from.
        let made = pads.create("alice01", "New", "").unwrap();
        types(&pads, &made.id, "a short new note");
        erase(&pads, &made.id);
        assert!(texts(&pads, &made.id).iter().any(|(t, _)| t == "a short new note"), "{:?}", texts(&pads, &made.id));
        // Typed again and erased again.
        types(&pads, &made.id, "and a second one");
        erase(&pads, &made.id);
        assert!(held(&pads, &made.id, "and a second one"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_version_holding_what_a_person_typed_is_not_counted_as_the_agents() {
        let root = scratch("mark");
        let pads = Pads::default();
        let made = pads.create("alice01", "Notes", "").unwrap();
        let add = |more: &str| pads.text("alice01", &made.id).unwrap().1 + more;
        types(&pads, &made.id, "start\n");
        agent_writes(&pads, &made.id, &add("agent\n"));
        types(&pads, &made.id, &add("Only here: the person's words.\n"));
        // (The agent adds after them, so it wrote last when the version is cut.)
        agent_writes(&pads, &made.id, &add("agent again\n"));
        for i in 0..40u8 {
            agent_writes(&pads, &made.id, &char::from(b'a' + i % 26).to_string().repeat(MOST_TEXT - 100));
        }
        assert!(held(&pads, &made.id, "Only here"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_text_read_from_disk_is_not_counted_as_the_agents() {
        let root = scratch("loaded");
        let pads = Pads::default();
        let made = pads.create("alice01", "Notes", "").unwrap();
        let dir = pad_dir("alice01", &made.id).unwrap();
        // (As after a stop that wrote the text and no version: a person's words, the agent last.)
        let mut kept = read_kept(&dir).unwrap();
        kept.by = Some(agent("alice01"));
        write_pad(&dir, &kept, "the person's words, then the agent's\n").unwrap();
        agent_writes(&pads, &made.id, "gone");
        assert!(!kept_versions(&dir)[0].agent);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn past_the_most_versions_the_ones_with_least_typed_go() {
        let now = 100 * DAY;
        let hour = (now - 7200) / 3600 * 3600;
        let v: Vec<Thinned> = (0..MOST_VERSIONS as u64 + 100).map(|i| Thinned { at: hour + i, size: 1000, agent: false }).collect();
        let big = [hour, hour + 50];
        let gone = thin(&v, now, MOST_HISTORY, |at| if big.contains(&at) { 400 } else { 1 });
        assert_eq!(gone.len(), 100);
        assert!(big.iter().all(|at| !gone.contains(at)));
    }

    /// Lets the time between two takeovers have passed.
    fn later(pads: &Pads, id: &str) {
        pads.open.lock().unwrap().get_mut(&("alice01".to_string(), id.to_string())).unwrap().handover = None;
    }

    #[test]
    fn typos_by_two_writers_make_no_versions() {
        let root = scratch("typos");
        let pads = Pads::default();
        let made = pads.create("alice01", "Notes", "a: \nb: \n").unwrap();
        // Each types on a line of their own, and one letter in eight is wrong and put right.
        let write = |who: &str, line: usize, c: Option<char>| {
            let mut lines: Vec<String> = pads.text("alice01", &made.id).unwrap().1.split('\n').map(String::from).collect();
            match c {
                Some(c) => lines[line].push(c),
                None => drop(lines[line].pop()),
            }
            types_as(&pads, who, &made.id, &lines.join("\n"));
        };
        for i in 0..300 {
            for (who, line) in [("alice01", 0), ("riley01", 1)] {
                write(who, line, Some('e'));
                if i % 8 == 7 {
                    write(who, line, None);
                }
            }
        }
        let made_versions = pads.versions("alice01", &made.id).unwrap().len();
        assert!(made_versions <= 3, "{made_versions}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn one_holding_backspace_while_another_types_makes_few_versions_and_loses_nothing() {
        let root = scratch("held");
        let pads = Pads::default();
        let long = "0123456789".repeat(15);
        let made = pads.create("alice01", "Notes", "").unwrap();
        types(&pads, &made.id, &format!("{long}\n"));
        let mut theirs = String::new();
        let mut left = long.clone();
        for i in 0..100 {
            theirs.push(char::from(b'A' + i % 26));
            types_as(&pads, "riley01", &made.id, &format!("{left}\n{theirs}"));
            left.pop();
            types(&pads, &made.id, &format!("{left}\n{theirs}"));
        }
        let many = pads.versions("alice01", &made.id).unwrap().len();
        assert!(many <= 8, "{many}");
        assert!(held(&pads, &made.id, &long));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn what_another_types_and_one_erases_bit_by_bit_is_kept() {
        let root = scratch("theirs");
        let pads = Pads::default();
        let made = pads.create("alice01", "Notes", "").unwrap();
        types(&pads, &made.id, "start of it");
        let now = || pads.text("alice01", &made.id).unwrap().1;
        let back = |n: usize| {
            for _ in 0..n {
                let mut t = now();
                t.pop();
                types(&pads, &made.id, &t);
            }
        };
        back(3);
        types_as(&pads, "riley01", &made.id, &(now() + " and a sentence from Riley"));
        back(26);
        assert!(held(&pads, &made.id, "a sentence from Riley"), "{:?}", texts(&pads, &made.id));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn what_an_agent_adds_does_not_hide_how_much_is_erased() {
        let root = scratch("adds");
        let pads = Pads::default();
        let mine: String = (0..80).map(|i| format!("word{i:03} ")).collect();
        let made = pads.create("alice01", "Notes", "").unwrap();
        // (The agent has had its turn before: no takeover keeps the text while it is being erased.)
        types(&pads, &made.id, "+");
        agent_writes(&pads, &made.id, "++");
        types(&pads, &made.id, &format!("++{mine}"));
        let mut added = "++".to_string();
        let mut left = mine.clone();
        for i in 0..640 {
            // (Added at the top, more often than it takes to erase what a run needs to be kept.)
            if i % 15 == 0 {
                added.push_str(&"+".repeat(300));
                agent_writes(&pads, &made.id, &format!("{added}{left}"));
            }
            left.pop();
            types(&pads, &made.id, &format!("{added}{left}"));
        }
        assert!(held(&pads, &made.id, &mine), "{:?}", pads.versions("alice01", &made.id).unwrap().len());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_plan_written_slowly_outlives_a_full_history() {
        let root = scratch("plan");
        let pads = Pads::default();
        let made = pads.create("alice01", "Notes", "").unwrap();
        let page = "x".repeat(MOST_TEXT / 2);
        agent_writes(&pads, &made.id, &format!("status 0\n{page}\n"));
        let plan = "First dig the beds, then sow the beans, then water them every other day. ".repeat(3);
        let mut written = 0;
        let turn = |i: usize, written: &str| {
            later(&pads, &made.id);
            agent_writes(&pads, &made.id, &format!("status {i}\n{page}\n{written}"));
        };
        for i in 0..plan.len() / 3 {
            turn(i, &plan[..written]);
            written += 3;
            later(&pads, &made.id);
            types(&pads, &made.id, &format!("status {i}\n{page}\n{}", &plan[..written]));
        }
        // The agent takes the plan out; both go on.
        turn(1000, "");
        for i in 0..80 {
            // (More typed at each turn now than the plan ever got at one.)
            turn(2000 + i, &"y".repeat(8 * i));
            later(&pads, &made.id);
            types(&pads, &made.id, &format!("status {}\n{page}\n{}", 2000 + i, "y".repeat(8 * i + 8)));
        }
        let kept = kept_versions(&pad_dir("alice01", &made.id).unwrap());
        assert!(kept.iter().map(|v| v.size).sum::<u64>() <= MOST_HISTORY);
        assert!(held(&pads, &made.id, &plan));
        let _ = std::fs::remove_dir_all(root);
    }

    /// Replaces `old` by `new` in the pad, as `who`'s page does.
    fn swaps(pads: &Pads, who: &str, id: &str, old: &str, new: &str) {
        let text = pads.text("alice01", id).unwrap().1.replacen(old, new, 1);
        types_as(pads, who, id, &text);
    }

    #[test]
    fn anothers_typo_in_between_does_not_end_a_run_of_erasing() {
        let root = scratch("between");
        let pads = Pads::default();
        let made = pads.create("alice01", "Notes", "").unwrap();
        types(&pads, &made.id, "riley:\n");
        types_as(&pads, "riley01", &made.id, "riley: hello there\n");
        // A fresh paragraph, in no version yet.
        let paragraph = "Nothing of this paragraph may get lost, whatever others put right meanwhile.";
        types(&pads, &made.id, &format!("riley: hello there\n{paragraph}"));
        for _ in 0..12 {
            let mut t = pads.text("alice01", &made.id).unwrap().1;
            t.truncate(t.len() - 5);
            types(&pads, &made.id, &t);
            types_as(&pads, "riley01", &made.id, &t.replacen("riley: ", "riley:", 1));
            swaps(&pads, "riley01", &made.id, "riley:", "riley: ");
        }
        assert!(held(&pads, &made.id, paragraph), "{:?}", texts(&pads, &made.id));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_sentence_reworded_by_another_in_small_pieces_is_kept() {
        let root = scratch("reword");
        let pads = Pads::default();
        let made = pads.create("alice01", "Notes", "").unwrap();
        types(&pads, &made.id, "x");
        types_as(&pads, "riley01", &made.id, "x\n");
        let sentence = "alpha bravo charlie delta echo foxtrot";
        types(&pads, &made.id, &format!("x\n{sentence}"));
        for (old, new) in [("alpha ", "ALPHA "), ("bravo ", "BRAVO "), ("charlie ", "CHARLIE "), ("delta ", "DELTA "), ("echo ", "ECHO ")] {
            swaps(&pads, "riley01", &made.id, old, new);
        }
        assert!(held(&pads, &made.id, sentence), "{:?}", texts(&pads, &made.id));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_status_line_rewritten_between_typing_makes_few_versions() {
        let root = scratch("statusline");
        let pads = Pads::default();
        let made = pads.create("alice01", "Notes", "").unwrap();
        // (Long enough that the line is less than half of it.)
        types(&pads, &made.id, &format!("status: nothing\nmine: {}", "m".repeat(80)));
        for i in 0..100u8 {
            let t = pads.text("alice01", &made.id).unwrap().1;
            let (_, rest) = t.split_once('\n').unwrap();
            // (Every character of the line is another one each time.)
            agent_writes(&pads, &made.id, &format!("{}\n{rest}", char::from(b'A' + i % 26).to_string().repeat(30)));
            let t = pads.text("alice01", &made.id).unwrap().1;
            types(&pads, &made.id, &format!("{t}e"));
        }
        let many = pads.versions("alice01", &made.id).unwrap().len();
        assert!(many <= 3, "{many}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_plan_written_slowly_outlives_five_hundred_turns() {
        let root = scratch("turns500");
        let pads = Pads::default();
        let made = pads.create("alice01", "Notes", "").unwrap();
        agent_writes(&pads, &made.id, "status 0\n");
        let plan = "First dig the beds, then sow the beans, then water them every other day. ".repeat(5);
        let turn = |i: usize, written: &str| {
            later(&pads, &made.id);
            agent_writes(&pads, &made.id, &format!("status {i}\n{written}"));
        };
        let person = |i: usize, written: &str| {
            later(&pads, &made.id);
            types(&pads, &made.id, &format!("status {i}\n{written}"));
        };
        for i in 0..plan.len() / 3 {
            turn(i, &plan[..3 * i]);
            person(i, &plan[..3 * i + 3]);
        }
        turn(1000, "");
        for i in 0..500 {
            turn(2000 + i, &"y".repeat(8 * i));
            person(2000 + i, &"y".repeat(8 * i + 8));
        }
        assert_eq!(pads.versions("alice01", &made.id).unwrap().len(), MOST_VERSIONS);
        assert!(held(&pads, &made.id, &plan[..plan.len() / 3 * 3]));
        let _ = std::fs::remove_dir_all(root);
    }

    /// Takes `n` characters off the end, one an edit.
    fn backspace(pads: &Pads, id: &str, n: usize) {
        for _ in 0..n {
            let mut t = pads.text("alice01", id).unwrap().1;
            t.pop();
            types(pads, id, &t);
        }
    }

    #[test]
    fn a_fresh_text_cut_or_emptied_after_erasing_is_kept() {
        let root = scratch("fresh");
        let pads = Pads::default();
        let old: String = (0..34).map(|i| format!("old text{i:02}")).collect();
        let sentence: String = (0..15).map(|i| format!("new {i:02} ")).collect();
        let made = pads.create("alice01", "Notes", "").unwrap();
        types(&pads, &made.id, &old);
        backspace(&pads, &made.id, 151);
        types(&pads, &made.id, &format!("{}{sentence}", &old[..old.len() - 151]));
        types(&pads, &made.id, "");
        assert!(held(&pads, &made.id, &sentence), "{:?}", texts(&pads, &made.id));
        // The same, cut with some of the old text.
        let made = pads.create("alice01", "More", "").unwrap();
        let sentence: String = (0..20).map(|i| format!("fresh {i:02} ")).collect();
        types(&pads, &made.id, &old);
        backspace(&pads, &made.id, 151);
        let before = format!("{}{sentence}", &old[..old.len() - 151]);
        types(&pads, &made.id, &before);
        types(&pads, &made.id, &before[..before.len() - 230]);
        assert!(held(&pads, &made.id, &sentence), "{:?}", texts(&pads, &made.id));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_agent_taking_a_word_out_of_a_persons_fresh_sentence_keeps_it_first() {
        let root = scratch("word");
        let pads = Pads::default();
        let made = pads.create("alice01", "Notes", "").unwrap();
        types(&pads, &made.id, &format!("{}\n", "filler ".repeat(20)));
        let add = |more: &str| pads.text("alice01", &made.id).unwrap().1 + more;
        // (The agent has just had its turn: no takeover keeps anything for a while.)
        agent_writes(&pads, &made.id, &add("log one\n"));
        types(&pads, &made.id, &add("Do not pay 4500 before June.\n"));
        agent_writes(&pads, &made.id, &add("log two\n"));
        agent_writes(&pads, &made.id, &add("").replace("not ", ""));
        agent_writes(&pads, &made.id, &add("").replace("4500", "9500"));
        assert!(held(&pads, &made.id, "Do not pay 4500 before June."), "{:?}", texts(&pads, &made.id));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn notes_of_who_typed_that_are_out_of_step_start_afresh() {
        let root = scratch("step");
        let pads = Pads::default();
        let made = pads.create("alice01", "Notes", "").unwrap();
        types(&pads, &made.id, "some text");
        pads.open.lock().unwrap().get_mut(&("alice01".to_string(), made.id.clone())).unwrap().typed_by.truncate(2);
        types(&pads, &made.id, "some");
        assert_eq!(pads.text("alice01", &made.id).unwrap().1, "some");
        let _ = std::fs::remove_dir_all(root);
    }

    /// A pad with a person's lines in it, just after the agent's turn: no takeover keeps anything for a while.
    fn after_the_agents_turn(pads: &Pads) -> String {
        let made = pads.create("alice01", "Notes", "").unwrap();
        types(pads, &made.id, "x\n");
        agent_writes(pads, &made.id, "x\nlog\n");
        types(pads, &made.id, "x\nlog\nWe pay 4500 in June.\nAnd the rest in May.\n");
        made.id
    }

    /// Writes `new` as an agent's tool does, line by line.
    fn agent_rewrites(pads: &Pads, id: &str, new: &str) {
        let base = pads.open("alice01", id).unwrap();
        pads.agent_edit("alice01", &agent("alice01"), "agent", &base, AgentEdit::Checked, fine_diff(&base.text, new), |_| {}).unwrap();
    }

    #[test]
    fn an_agent_putting_something_into_a_persons_line_keeps_it_first() {
        let root = scratch("inside");
        let pads = Pads::default();
        for (old, new) in [("4500", "45000"), ("We pay", "We never pay"), ("We pay", "Never: We pay"), ("We pay", "We never\npay"), ("in May.", "in May. Not.")] {
            let id = after_the_agents_turn(&pads);
            let was = pads.text("alice01", &id).unwrap().1;
            agent_rewrites(&pads, &id, &was.replace(old, new));
            assert!(held(&pads, &id, "We pay 4500 in June."), "{new}: {:?}", texts(&pads, &id));
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_agents_own_lines_make_no_version() {
        let root = scratch("ownline");
        let pads = Pads::default();
        let id = after_the_agents_turn(&pads);
        let many = pads.versions("alice01", &id).unwrap().len();
        let now = || pads.text("alice01", &id).unwrap().1;
        // Between two lines of the person's, at the end, and before the end of one.
        agent_rewrites(&pads, &id, &now().replace("June.\n", "June.\nnoted\n"));
        agent_rewrites(&pads, &id, &(now() + "done\n"));
        agent_rewrites(&pads, &id, &now().replace("in May.", "in May.\nchecked"));
        assert_eq!(pads.versions("alice01", &id).unwrap().len(), many, "{:?}", texts(&pads, &id));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_agent_and_a_person_taking_turns_push_out_nothing_the_person_wrote() {
        let root = scratch("turns");
        let pads = Pads::default();
        let made = pads.create("alice01", "Notes", "").unwrap();
        let first = "the first version ".repeat(20);
        types(&pads, &made.id, &first);
        let paragraph = "A paragraph only a person wrote.";
        let mut added = false;
        // Large enough that the history is full after a few rounds, small enough to be quick.
        for i in 0..80u32 {
            agent_writes(&pads, &made.id, &format!("{i} {}", "a".repeat(MOST_TEXT / 2)));
            let now = pads.text("alice01", &made.id).unwrap().1;
            if i == 10 {
                types(&pads, &made.id, &(now + paragraph));
                added = true;
            } else {
                types(&pads, &made.id, &(now + "x"));
            }
        }
        assert!(added);
        let kept = kept_versions(&pad_dir("alice01", &made.id).unwrap());
        assert!(kept.iter().map(|v| v.size).sum::<u64>() <= MOST_HISTORY);
        assert!(texts(&pads, &made.id).iter().any(|(t, _)| *t == first));
        assert!(held(&pads, &made.id, paragraph));
        let _ = std::fs::remove_dir_all(root);
    }
}
