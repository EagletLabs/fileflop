//! Uploads in pieces that go on where they stopped (plan 051). A file bigger than `pieces::FROM` goes up in
//! pieces: `POST /api/upload/start` gives an upload id and what the server has of it (the same one again for
//! the same person, place, folder, name, size and time changed: that is the resume, also after a reload or
//! another day), `piece?id=&at=` adds bytes only at the end of what is there (else 409 with what is there),
//! `finish?id=` puts the file in place as an upload does, `drop?id=` forgets it.
//!
//! The unfinished bytes are kept in Fileflop's own folder `<data>/parts/<person>/<id>`, with a note beside it
//! (`<id>.json`: place, folder, name, size, changed, started), never in a home or a section, so they are never
//! listed, searched, shared or synced. For an encrypted place each piece is sealed independently before its offset is committed.
//! The final file is assembled as a stream. Every route checks the place, the upload right and the folder as an upload does, at the start
//! and again at the finish. An id is one person's: another's is answered as one that isn't there. What is
//! held counts against the place's quota and the disk. At most `MOST_EACH` per person; untouched for
//! `UNTOUCHED` they are removed (at the start of the server and every hour).

use crate::accounts::User;
use crate::api::{self, bad, gone, reply};
use crate::http::{self, problem, Answer, App};
use fileflop_shared::api::OpResult;
use fileflop_shared::pieces::{Held, Passing};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use tiny_http::Request;

/// Unfinished uploads one person may have; beyond, the oldest goes.
const MOST_EACH: usize = 20;
/// An unfinished upload untouched this long is removed.
pub const UNTOUCHED: Duration = Duration::from_secs(3 * 24 * 60 * 60);
/// A piece that brought nothing for this long may be taken over by a new one for the same upload (a connection
/// that broke without the server hearing of it would otherwise hold it for good).
#[cfg(not(test))]
const STALLED: Duration = Duration::from_secs(20);
#[cfg(test)]
pub(crate) const STALLED: Duration = Duration::from_secs(2);
/// What a finish or an upload sent whole answered is said again when it is asked again this long after (its
/// answer was lost).
const REMEMBERED: Duration = Duration::from_secs(24 * 60 * 60);
/// A file being encrypted in the parts folder that hasn't grown for this long is what a stopped server left.
const SEALING_LEFT: Duration = Duration::from_secs(10 * 60);

const TOO_MUCH: &str = "That is more than the size the upload started with.";
const STILL_COMING: &str = "The last piece of that file is still arriving. Try again in a moment.";
const CHANGED: &str = "Encryption settings changed. Restart the upload.";
const STILL_FINISHING: &str = "That file is still being put in place. Try again in a moment.";
const NO_DISK: &str = "The server's disk has no room for that.";
const NO_DISK_KEPT: &str = "The server's disk has no room for that. What was sent is kept.";

/// An unfinished upload keeps the room it still needs from others while something happens with it: this long
/// after its last piece. One left alone doesn't hold the disk for the days it is kept; it asks again when it goes on.
const ACTIVE: Duration = Duration::from_secs(10 * 60);

/// The note kept beside the bytes of an unfinished upload.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Note {
    #[serde(default)]
    root: String,
    #[serde(default)]
    dir: String,
    #[serde(default)]
    name: String,
    /// The folders inside the place's folder it goes into, for a file of a folder uploaded ("Trip/Day 1").
    #[serde(default)]
    sub: String,
    #[serde(default)]
    size: u64,
    /// When the file was last changed on the person's computer (milliseconds, as the browser says).
    #[serde(default)]
    changed: u64,
    /// When it was started, in nanoseconds since 1970 (the oldest goes first beyond `MOST_EACH`).
    #[serde(default)]
    started: u128,
    /// The page wants no notes in the finish's answer (as `notes=no` of an upload).
    #[serde(default)]
    no_notes: bool,
    #[serde(default)]
    digest: String,
    #[serde(default)]
    sealed: bool,
    /// Onto external storage: the temporary name (in a bucket: the mark the object carries) and the name a send
    /// asked for last, so that one stopped in between is looked up rather than sent twice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    naming: Option<(String, String)>,
    /// Into a bucket: the note (remote.rs) of the multipart upload a send started, to abort it when this is
    /// given up or sent again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    multipart: Option<String>,
    /// Paths under which a send straight to them that was stopped may have left part of this file. Nothing there
    /// is ever removed or taken for ours by a later try: the person is told.
    #[serde(default)]
    half: Vec<String>,
}

/// What `start` is asked: where, what, how big.
#[derive(Clone, Debug, Default)]
pub(crate) struct Ask {
    pub root: String,
    pub dir: String,
    pub name: String,
    pub sub: String,
    pub size: u64,
    pub changed: u64,
    pub no_notes: bool,
    pub digest: String,
    /// The tab that asks.
    pub page: String,
}

/// In `Note.root`: the upload goes onto this external storage, into the folder `dir` of it.
pub(crate) const ONTO: &str = "mount:";

// ───────────────────────── where they are kept ─────────────────────────

/// The person's folder of unfinished uploads. (Ids of people are Fileflop's own; anything else is refused.)
fn person_dir(user: &User) -> Result<PathBuf, Answer> {
    let ok = !user.id.is_empty() && user.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !ok {
        return Err(problem(500, "The server has no room to work."));
    }
    Ok(crate::store::parts_dir().join(&user.id))
}

/// An id as `new_id` makes them; nothing else ever becomes part of a path.
fn valid_id(id: &str) -> bool {
    id.len() == crate::share::TOKEN_LENGTH && id.chars().all(|c| c.is_ascii_alphanumeric())
}

fn new_id() -> String {
    crate::share::new_token()
}

fn note_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.json"))
}

fn read_note(dir: &Path, id: &str) -> Option<Note> {
    let path = note_path(dir, id);
    path.is_file().then(|| crate::store::own_json::<Note>(&path).ok()).flatten()
}

/// The bytes there are of an upload.
fn have_of(dir: &Path, id: &str) -> Option<u64> {
    let part = dir.join(id);
    let md = part.metadata().ok()?;
    if md.is_dir() {
        return crate::store::own_json::<u64>(&part.join("offset")).ok();
    }
    md.is_file().then_some(md.len())
}

/// Every unfinished upload of a person, with its note.
fn all_of(dir: &Path) -> Vec<(String, Note)> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    rd.flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let id = name.strip_suffix(".json").filter(|id| valid_id(id))?.to_string();
            let note = read_note(dir, &id)?;
            Some((id, note))
        })
        .collect()
}

mod reservations;
use reservations::held_for;

/// An upload that goes away takes the multipart upload it may have left in a bucket with it.
fn give_up_multipart(dir: &Path, id: &str) {
    if let Some(note) = read_note(dir, id).and_then(|n| n.multipart) {
        crate::remote::give_up(&note);
    }
}

fn remove(dir: &Path, id: &str) {
    give_up_multipart(dir, id);
    let _ = std::fs::remove_file(dir.join(id));
    let _ = std::fs::remove_dir_all(dir.join(id));
    let _ = std::fs::remove_file(note_path(dir, id));
    let _ = std::fs::remove_file(dir.join(format!("{id}.sealing")));
    reservations::removed(dir, id);
}

// ───────────────────────── one at a time per upload ─────────────────────────

/// Who works on an upload now: the bytes of one piece at a time, or its finish.
#[derive(Default)]
struct Slot {
    /// Counts up whenever another takes over; one whose count is old writes nothing more.
    turn: u64,
    working: bool,
    /// The one working puts the file in place: it is never taken over (asked again meanwhile, it waits).
    finishing: bool,
    /// When the one working last moved on.
    moved: Option<Instant>,
}

type Slots = Mutex<HashMap<String, Arc<Mutex<Slot>>>>;
static SLOTS: std::sync::LazyLock<Slots> = std::sync::LazyLock::new(Default::default);
// Disk is the normal replay path. Only retain a bounded fallback when a receipt write fails.
// Neither path may replay folder metadata after access changes.
const MAX_FAILED_RECEIPTS: usize = 256;
static FAILED_RECEIPTS: Mutex<VecDeque<(String, Instant, Receipt)>> = Mutex::new(VecDeque::new());

fn key(user: &User, id: &str) -> String {
    format!("{}/{id}", user.id)
}

fn slot(key: &str) -> Arc<Mutex<Slot>> {
    SLOTS.lock().unwrap_or_else(|e| e.into_inner()).entry(key.to_string()).or_default().clone()
}

/// The upload is being worked on, and moved on lately.
fn busy(key: &str) -> bool {
    let s = SLOTS.lock().unwrap_or_else(|e| e.into_inner()).get(key).cloned();
    s.is_some_and(|s| {
        let s = s.lock().unwrap_or_else(|e| e.into_inner());
        s.working && (s.finishing || s.moved.is_some_and(|m| m.elapsed() < STALLED))
    })
}

/// A turn at working on the upload; given back when dropped. Refused while another works on it and moves on,
/// or puts it in place; a piece that stalled is taken over.
pub(crate) struct Turn {
    slot: Arc<Mutex<Slot>>,
    turn: u64,
}

impl Turn {
    pub(crate) fn take(key: &str, finishing: bool) -> Result<Turn, Answer> {
        let slot = slot(key);
        let turn = {
            let mut s = slot.lock().unwrap_or_else(|e| e.into_inner());
            if s.working && (s.finishing || s.moved.is_some_and(|m| m.elapsed() < STALLED)) {
                return Err(problem(503, if s.finishing { STILL_FINISHING } else { STILL_COMING }).with_header(crate::share::header("Retry-After", "5")));
            }
            s.turn += 1;
            s.working = true;
            s.finishing = finishing;
            s.moved = Some(Instant::now());
            s.turn
        };
        Ok(Turn { slot, turn })
    }

    /// From now this turn isn't taken over; false: it was already.
    fn finishing(&self) -> bool {
        let mut s = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if s.turn != self.turn {
            return false;
        }
        s.finishing = true;
        true
    }

    /// Does `f` while this is still the turn (nobody took over); false: it isn't any more.
    fn while_mine(&self, f: impl FnOnce()) -> bool {
        let mut s = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if s.turn != self.turn {
            return false;
        }
        f();
        s.moved = Some(Instant::now());
        true
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut s = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if s.turn == self.turn {
            s.working = false;
            s.finishing = false;
        }
    }
}

/// Whoever works on the upload stops writing (it was dropped).
fn stop_working(key: &str) {
    if let Some(s) = SLOTS.lock().unwrap_or_else(|e| e.into_inner()).remove(key) {
        s.lock().unwrap_or_else(|e| e.into_inner()).turn += 1;
    }
}

// ───────────────────────── a file sent whole, sent again ─────────────────────────

/// What an upload sent whole asked for. The same `once=` with anything else is refused: it is another file,
/// and saying "Added" for it would lose it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Asked {
    /// The route, the place, the folder, `sub`, `into` and the name, as they were said.
    pub what: String,
    /// How big the sender said it is, when it did.
    pub size: Option<u64>,
}

impl Asked {
    fn differs(&self, other: &Asked) -> bool {
        self.what != other.what || matches!((self.size, other.size), (Some(a), Some(b)) if a != b)
    }
}

/// What is kept of an upload that is stored.
#[derive(Clone, Serialize, Deserialize)]
struct Receipt {
    #[serde(flatten)]
    result: OpResult,
    /// (None for one in pieces, whose id says which file it is.)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    asked: Option<Asked>,
}

const OTHER_FILE: &str = "That once was used for another file. Nothing was stored; send this one with a new once.";

/// What the tries on their way asked for, and how many they are.
static ASKING: Mutex<Vec<(String, Asked)>> = Mutex::new(Vec::new());

/// Receipts of uploads sent whole that are kept for one person; beyond, the oldest goes, but never one younger
/// than `KEPT_ANYWAY`: its upload may still be asked again.
#[cfg(not(test))]
const RECEIPTS_EACH: usize = 10_000;
#[cfg(test)]
pub(crate) const RECEIPTS_EACH: usize = 40;

#[cfg(not(test))]
const KEPT_ANYWAY: Duration = Duration::from_secs(60 * 60);
#[cfg(test)]
pub(crate) const KEPT_ANYWAY: Duration = Duration::from_secs(3);

/// Each person's receipts on the disk, oldest first, read from the folder when first needed.
static KEPT: Mutex<Option<HashMap<String, VecDeque<String>>>> = Mutex::new(None);

/// Notes one more receipt of `user`, and removes the oldest beyond the most.
fn keep_at_most(dir: &Path, user: &str, receipt: &str) {
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let list = kept.get_or_insert_with(Default::default).entry(dir.join(user).display().to_string()).or_insert_with(|| {
        let prefix = format!("{user}-once-");
        let mut found: Vec<(SystemTime, String)> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            (name.starts_with(&prefix) && !name.contains('.') && name != receipt).then(|| (e.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH), name))
        }).collect();
        found.sort();
        found.into_iter().map(|f| f.1).collect()
    });
    list.push_back(receipt.to_string());
    while list.len() > RECEIPTS_EACH {
        let Some(oldest) = list.front() else { break };
        let young = std::fs::metadata(dir.join(oldest)).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age < KEPT_ANYWAY);
        if young {
            break;
        }
        let _ = std::fs::remove_file(dir.join(oldest));
        list.pop_front();
    }
}

/// A file sent whole that the page named (`once=`): when its answer is lost, the page sends it again under the
/// same name, and it is stored once.
pub(crate) struct Once {
    key: String,
    receipt: String,
    user: String,
    asked: Asked,
    turn: Turn,
}

impl Drop for Once {
    fn drop(&mut self) {
        let mut asking = ASKING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = asking.iter().position(|(k, _)| k == &self.key) {
            asking.swap_remove(i);
        }
    }
}

/// What came of the tries before.
pub(crate) enum Sent {
    /// It is stored: this was the answer.
    Before(OpResult),
    /// Not stored: this try may store it (None: the sender gave it no name, as agents don't).
    Now(Option<Once>),
}

pub(crate) fn sent(user: &User, once: &str, asked: Asked) -> Result<Sent, Answer> {
    if once.is_empty() {
        return Ok(Sent::Now(None));
    }
    if !valid_id(once) {
        return Err(bad("The request's once isn't one."));
    }
    let (key, receipt) = (format!("{}/once-{once}", user.id), format!("{}-once-{once}", user.id));
    let other = || problem(409, OTHER_FILE);
    let before = |r: Receipt| match &r.asked {
        Some(was) if was.differs(&asked) => Err(other()),
        _ => Ok(Sent::Before(r.result)),
    };
    if let Some(r) = remembered(&key, &receipt)? {
        return before(r);
    }
    // (Also against a try still arriving: another file never takes it over.)
    let turn = {
        let mut asking = ASKING.lock().unwrap_or_else(|e| e.into_inner());
        if asking.iter().any(|(k, was)| k == &key && was.differs(&asked)) {
            return Err(other());
        }
        // (One try at a time; one that brought nothing for a while is taken over.)
        let turn = Turn::take(&key, false)?;
        asking.push((key.clone(), asked.clone()));
        turn
    };
    let once = Once { key, receipt, user: user.id.clone(), asked: asked.clone(), turn };
    // (The try before may have ended just now.)
    if let Some(r) = remembered(&once.key, &once.receipt)? {
        return before(r);
    }
    Ok(Sent::Now(Some(once)))
}

impl Once {
    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    /// Still this try's (a later one didn't take over).
    pub(crate) fn mine(&self) -> bool {
        self.turn.while_mine(|| {})
    }

    /// All of the file is here and this try stores it: from now it isn't taken over. False: another did.
    pub(crate) fn storing(&self) -> bool {
        self.turn.finishing()
    }

    /// It is stored: what is answered, also when asked again.
    pub(crate) fn done(self, result: &OpResult) {
        remember(&self.key, &self.receipt, result, Some((&self.user, &self.asked)));
        SLOTS.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.key);
    }
}

/// The answer kept for an upload that is stored, if any.
fn remembered(key: &str, receipt: &str) -> Result<Option<Receipt>, Answer> {
    {
        let mut failed = FAILED_RECEIPTS.lock().unwrap_or_else(|e| e.into_inner());
        while failed.front().is_some_and(|(_, at, _)| at.elapsed() >= REMEMBERED) {
            failed.pop_front();
        }
        if let Some((_, _, r)) = failed.iter().find(|(k, _, _)| k == key) {
            return Ok(Some(r.clone()));
        }
    }
    let path = crate::store::parts_dir().join(".completed").join(receipt);
    if path.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age < REMEMBERED) {
        // (One that can't be read, as a crash of the machine may leave it, is none: the file is stored again.)
        return Ok(crate::store::own_json::<Option<Receipt>>(&path).ok().flatten());
    }
    Ok(None)
}

/// Keeps a small restart-safe acknowledgement, without a copy of the folder's metadata. `whole`: of a file sent
/// whole (who, and what was asked): there is one for every small file, so it isn't forced to the disk (a stop
/// of the program loses nothing; only a crash of the machine can) and each person has at most `RECEIPTS_EACH`.
fn remember(key: &str, receipt: &str, result: &OpResult, whole: Option<(&str, &Asked)>) {
    let ack = OpResult { text: result.text.clone(), problems: Vec::new(), select: result.select.clone(), meta: Default::default() };
    let ack = Receipt { result: ack, asked: whole.map(|w| w.1.clone()) };
    let dir = crate::store::parts_dir().join(".completed");
    let path = dir.join(receipt);
    let written = std::fs::create_dir_all(&dir).is_ok()
        && match whole {
            None => crate::store::write_own_json(&path, &ack).is_ok(),
            Some(_) => write_unforced(&path, &ack),
        };
    if !written {
        eprintln!("fileflop: could not persist an upload receipt");
        let mut failed = FAILED_RECEIPTS.lock().unwrap_or_else(|e| e.into_inner());
        if failed.len() >= MAX_FAILED_RECEIPTS {
            failed.pop_front();
        }
        failed.push_back((key.to_string(), Instant::now(), ack));
    } else if let Some((user, _)) = whole {
        keep_at_most(&dir, user, receipt);
    }
}

/// Beside first, then in its place, as Fileflop's own files are written, without waiting for the disk.
fn write_unforced(path: &Path, ack: &Receipt) -> bool {
    let beside = path.with_extension("new");
    serde_json::to_vec(ack).ok().and_then(|text| crate::sealed::own_bytes(path, &text).ok()).is_some_and(|bytes| std::fs::write(&beside, bytes).and_then(|()| std::fs::rename(&beside, path)).is_ok())
}

// ───────────────────────── room ─────────────────────────

/// Refuses when a file of `total` bytes (with what the person holds in other unfinished uploads into the same
/// place) doesn't fit in the place's quota.
fn room_for(app: &App, p: &api::Place, others: u64, total: u64) -> Result<(), Answer> {
    if let Some((left, limit)) = api::room_for_upload(app, p, Some(total.saturating_add(others)))? {
        if total.saturating_add(others) > left {
            return Err(api::no_room(p, left.saturating_sub(others), limit));
        }
    }
    Ok(())
}

// The disk of the parts folder: every upload in pieces waits there, whoever it is from and wherever it goes.

#[cfg(test)]
thread_local! {
    /// (Free and total bytes a test says its disk has.)
    pub(crate) static DISK: std::cell::Cell<Option<(u64, u64)>> = const { std::cell::Cell::new(None) };
}

fn parts_disk() -> Option<fileflop_shared::api::Disk> {
    // (Before the first upload the parts folder isn't made yet: the data folder's disk is asked.)
    let disk = crate::store::disk_of(&crate::store::parts_dir()).or_else(|| crate::store::disk_of(&crate::store::data_dir()));
    // (How full the machine that runs the tests is says nothing of them: where there is a disk to ask, a test
    // sees the numbers it names, else those of a huge one.)
    #[cfg(test)]
    let disk = disk.map(|_| {
        let (free, total) = DISK.get().unwrap_or((1 << 50, 1 << 51));
        fileflop_shared::api::Disk { free, total }
    });
    disk
}

/// How much of the disk uploads in pieces never take, so that the settings, the small files and the notes
/// still have room: 5 %, at least 2 GB and at most 10 GB (a big disk that is mostly full still takes files),
/// and never more than a tenth of a small disk.
fn kept_free(total: u64) -> u64 {
    (total / 20).clamp(2 << 30, 10 << 30).min(total / 10)
}

/// What an upload still needs of the disk: the bytes to come, and for encrypted storage the one sealed file
/// its pieces are put together into (what of that is written is taken already).
fn need(dir: &Path, id: &str, size: u64, sealed: bool) -> u64 {
    let to_come = size.saturating_sub(have_of(dir, id).unwrap_or(0));
    let written = std::fs::metadata(dir.join(format!("{id}.sealing"))).map_or(0, |m| m.len());
    to_come.saturating_add(if sealed { size.saturating_sub(written) } else { 0 })
}

/// Something happens with it: a piece is coming, it is being passed on, or one came not long ago.
fn in_use(dir: &Path, id: &str) -> bool {
    let key = format!("{}/{id}", dir.file_name().unwrap_or_default().to_string_lossy());
    let lately = |p: PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok().is_some_and(|t| t.elapsed().unwrap_or_default() < ACTIVE);
    busy(&key) || passing(&key) || lately(dir.join(id)) || lately(note_path(dir, id))
}

/// What the unfinished uploads of everyone, but `except`, still need.
fn claimed(except: Option<(&Path, &str)>) -> u64 {
    let mut sum = 0u64;
    for person in std::fs::read_dir(crate::store::parts_dir()).into_iter().flatten().flatten() {
        let name = person.file_name();
        if name == ".completed" || name == crate::remote::SENDING_DIR {
            continue;
        }
        let dir = person.path();
        for (id, note) in all_of(&dir) {
            if except != Some((dir.as_path(), id.as_str())) && in_use(&dir, &id) {
                sum = sum.saturating_add(need(&dir, &id, note.size, note.sealed));
            }
        }
    }
    sum
}

/// Refuses an upload that needs `needed` more bytes when the disk can't hold them beside what everyone else's
/// unfinished uploads still need.
fn admit(needed: u64, except: Option<(&Path, &str)>) -> Result<(), Answer> {
    if needed > 0 && parts_disk().is_some_and(|d| needed.saturating_add(claimed(except)).saturating_add(kept_free(d.total)) > d.free) {
        return Err(problem(507, NO_DISK));
    }
    Ok(())
}

/// Refuses `coming` more bytes when they would eat into what is kept free.
fn keeps_free(coming: u64) -> Result<(), Answer> {
    if parts_disk().is_some_and(|d| coming.saturating_add(kept_free(d.total)) > d.free) {
        return Err(problem(507, NO_DISK));
    }
    Ok(())
}

/// A failure to write, in words: a full disk is said as one, not as the system says it.
fn not_written(e: impl std::fmt::Display) -> Answer {
    let said = e.to_string();
    if said.contains("(os error 28)") {
        return problem(507, NO_DISK);
    }
    problem(500, &format!("The server has no room to work: {said}"))
}

/// Where an upload in pieces goes, checked as an upload there is.
enum Spot {
    /// A place of Fileflop's own, and the folder in it.
    Local(api::Place, PathBuf),
    /// External storage, and the name asked for on it.
    Remote(crate::accounts::Mount, String),
}

impl Spot {
    fn of(app: &App, user: &User, root: &str, dir: &str, name: &str) -> Result<Spot, Answer> {
        match root.strip_prefix(ONTO) {
            Some(id) => api::remote_target(app, user, id, name).map(|(m, name)| Spot::Remote(m, name)),
            None => api::upload_target(app, user, root, dir, name).map(|(p, top)| Spot::Local(p, top)),
        }
    }

    /// `room_for` the place; external storage has no quota.
    fn room(&self, app: &App, others: u64, total: u64) -> Result<(), Answer> {
        match self {
            Spot::Local(p, _) => room_for(app, p, others, total),
            Spot::Remote(..) => Ok(()),
        }
    }
}

// ───────────────────────── passing on to external storage ─────────────────────────

/// One file on its way from here to external storage.
struct Job {
    passed: Arc<AtomicU64>,
    size: u64,
    /// How it ended; None: it is on its way.
    end: Mutex<Option<Result<OpResult, String>>>,
}

static JOBS: std::sync::LazyLock<Mutex<HashMap<String, Arc<Job>>>> = std::sync::LazyLock::new(Default::default);

/// How long a `finish` waits for the send to end before it answers how far it is.
const WAITED: Duration = Duration::from_millis(500);

fn job(key: &str) -> Option<Arc<Job>> {
    JOBS.lock().unwrap_or_else(|e| e.into_inner()).get(key).cloned()
}

fn passing(key: &str) -> bool {
    job(key).is_some_and(|j| j.end.lock().unwrap_or_else(|e| e.into_inner()).is_none())
}

fn forget_failed(key: &str) {
    if job(key).is_some_and(|j| matches!(*j.end.lock().unwrap_or_else(|e| e.into_inner()), Some(Err(_)))) {
        JOBS.lock().unwrap_or_else(|e| e.into_inner()).remove(key);
    }
}

/// What to answer a `finish` of a file that is being passed on, or was; None: none is. An end is told once.
fn heard_of(key: &str) -> Option<Result<Ended, Answer>> {
    let job = job(key)?;
    let end = job.end.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let Some(end) = end else {
        let passed = job.passed.load(Ordering::Relaxed).min(job.size);
        return Some(Ok(Ended::Passing(Passing { passed, size: job.size })));
    };
    JOBS.lock().unwrap_or_else(|e| e.into_inner()).remove(key);
    // (500, not 502: the page waits and asks again on 502, which a proxy says, not on the storage's no.)
    Some(end.map(Ended::Done).map_err(|why| problem(500, &why)))
}

/// Starts sending the whole file, which is here, to the storage, on a thread of its own: it goes on when the
/// page that asked is gone. The pieces stay until it has arrived, so that a send that failed, or was stopped
/// with the server, is made again from here.
fn pass_on(user: &User, id: &str, m: crate::accounts::Mount, name: String, note: Note, key_for_it: Option<crate::sealed::Key>, turn: Turn) -> Result<Ended, Answer> {
    let k = key(user, id);
    let job = Arc::new(Job { passed: Default::default(), size: note.size, end: Mutex::new(None) });
    JOBS.lock().unwrap_or_else(|e| e.into_inner()).insert(k.clone(), job.clone());
    let (user, id, its, running) = (user.clone(), id.to_string(), k.clone(), job.clone());
    // (A test's data folder is its thread's.)
    #[cfg(test)]
    let root = crate::store::TEST_ROOT.with(|r| r.borrow().clone());
    let spawned = std::thread::Builder::new().name("fileflop-pass-on".into()).spawn(move || {
        #[cfg(test)]
        crate::store::TEST_ROOT.with(|r| *r.borrow_mut() = root);
        let end = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| send_on(&user, &id, &m, &name, note, key_for_it.as_ref(), &turn, running.passed.clone())));
        crate::remote::unwatch();
        let end = end.unwrap_or_else(|_| Err("It couldn't be passed on to the storage.".into()));
        *running.end.lock().unwrap_or_else(|e| e.into_inner()) = Some(end);
        drop(turn);
        SLOTS.lock().unwrap_or_else(|e| e.into_inner()).remove(&its);
    });
    if let Err(e) = spawned {
        JOBS.lock().unwrap_or_else(|e| e.into_inner()).remove(&k);
        return Err(problem(500, &format!("The server has no room to work: {e}")));
    }
    let from = Instant::now();
    loop {
        match heard_of(&k) {
            Some(Ok(Ended::Passing(_))) if from.elapsed() < WAITED => std::thread::sleep(Duration::from_millis(20)),
            Some(ended) => return ended,
            // (Another asked in between and was told the end.)
            None => return Ok(Ended::Passing(Passing { passed: 0, size: job.size })),
        }
    }
}

/// On the thread of a pass-on: the pieces put together and checked, then sent as a file sent whole is.
fn send_on(user: &User, id: &str, m: &crate::accounts::Mount, name: &str, mut note: Note, own_key: Option<&crate::sealed::Key>, turn: &Turn, passed: Arc<AtomicU64>) -> Result<OpResult, String> {
    let dir = person_dir(user).map_err(sentence)?;
    let (k, receipt) = (key(user, id), format!("{}-{id}", user.id));
    let part = dir.join(id);
    let sealing = dir.join(format!("{id}.sealing"));
    if note.sealed || !note.digest.is_empty() {
        if let Err(e) = verify(&part, &sealing, &part, own_key, turn, &note) {
            if e.status_code().0 == 422 {
                crate::performance::VERIFY_ERRORS.fetch_add(1, Ordering::Relaxed);
                remove(&dir, id);
            } else {
                let _ = std::fs::remove_file(&sealing);
            }
            return Err(sentence(e));
        }
    }
    let source = if note.sealed { sealing.clone() } else { part };
    let stored = source.metadata().map(|about| about.len()).map_err(|_| "The server has no room to work.".to_string())?;
    let done = |shown: &str, besides: Option<String>| {
        let result = api::sent_out(user, m, &note.dir, shown, besides);
        remember(&k, &receipt, &result, None);
        remove(&dir, id);
        result
    };
    // What a send before this one started in a bucket is aborted first, so that it can't complete any more.
    if let Some(left) = &note.multipart {
        crate::remote::settle(m, left)?;
    }
    // A send before this one was stopped as the file got its name: looked up, not sent again. (A storage that
    // can't be asked ends this try, and the note stays for the next.)
    if let Some((temp, path)) = note.naming.clone() {
        let shown = shown_of(m, &path);
        if temp.is_empty() {
            // (Sent straight to its own name: what is there may be half of it, or another's file, whatever its
            // size. It is left, and this file goes under the next free name.)
            if !note.half.contains(&path) {
                note.half.push(path.clone());
            }
        } else if crate::remote::arrived(m, &temp, &path, stored)? {
            keep_there(m, &mut note.half);
            return Ok(done(shown, may_be_half(m, &note.half, shown)));
        }
        // (It did not arrive: a file of that name and size found later is another one.)
        if m.kind != crate::accounts::MountKind::S3 {
            note.naming = None;
            let _ = crate::store::write_own_json(&note_path(&dir, id), &note);
        }
    }
    // (Named again only while something is there.)
    let kept_before = note.half.len();
    keep_there(m, &mut note.half);
    if note.half.len() != kept_before {
        let _ = crate::store::write_own_json(&note_path(&dir, id), &note);
    }
    let (at, kept) = (note_path(&dir, id), std::rc::Rc::new(std::cell::RefCell::new(note.clone())));
    let (its_at, its, after) = (at.clone(), kept.clone(), kept.clone());
    crate::remote::watch(crate::remote::Watch {
        sent: passed,
        naming: Box::new(move |temp, path| {
            let mut kept = kept.borrow_mut();
            // (No path: what was noted is taken back.)
            kept.naming = (!path.is_empty()).then(|| (temp.to_string(), path.to_string()));
            let _ = crate::store::write_own_json(&at, &*kept);
        }),
        multipart: Box::new(move |name| {
            let mut kept = its.borrow_mut();
            kept.multipart = Some(name.to_string());
            let _ = crate::store::write_own_json(&its_at, &*kept);
        }),
    });
    let sent = crate::remote::upload_noting(m, &source, &note.dir, name);
    crate::remote::unwatch();
    let _ = std::fs::remove_file(&sealing);
    // A send that ended with an error, and the server can still be asked: the name it noted is forgotten unless
    // the file is there after all. (A bucket's object carries a mark of its own, so its note can't mistake.)
    if sent.is_err() && m.kind != crate::accounts::MountKind::S3 {
        let mut kept = after.borrow_mut();
        // (A send straight to the name takes its note back itself; nothing is removed here.)
        let gone = kept.naming.as_ref().is_some_and(|(temp, path)| !temp.is_empty() && crate::remote::arrived(m, temp, path, stored) == Ok(false));
        if gone {
            kept.naming = None;
            let _ = crate::store::write_own_json(&note_path(&dir, id), &*kept);
        }
    }
    // (Never the name this file got: that one is all of it.)
    let half = may_be_half(m, &note.half, sent.as_ref().map_or("", |(shown, _)| shown));
    let with_half = |words: String| match &half {
        Some(half) => format!("{words} {half}"),
        None => words,
    };
    match sent {
        Ok((shown, besides)) => Ok(done(&shown, match (besides, half.clone()) {
            (Some(a), Some(b)) => Some(format!("{a} {b}")),
            (a, b) => a.or(b),
        })),
        Err(why) => Err(with_half(why)),
    }
}

/// The name as the person knows it (a sealed file without its ending).
fn shown_of<'a>(m: &crate::accounts::Mount, path: &'a str) -> &'a str {
    let stored = path.rsplit('/').next().unwrap_or(path);
    if m.sealed { crate::sealed::shown_name(stored).unwrap_or(stored) } else { stored }
}

/// What is said of names that may hold half of an upload. (The page says it in the person's language: keep in
/// step with `HALF_THERE` there.)
fn may_be_half(m: &crate::accounts::Mount, paths: &[String], ours: &str) -> Option<String> {
    let names = paths.iter().map(|p| shown_of(m, p)).filter(|n| *n != ours);
    let all: Vec<String> = names.map(|n| format!("A file \"{n}\" is there; it may be half of this upload.")).collect();
    (!all.is_empty()).then(|| all.join(" "))
}

/// Of the paths that may hold half of an upload, those where something is still, or may be: when the storage
/// can't be asked.
fn keep_there(m: &crate::accounts::Mount, paths: &mut Vec<String>) {
    paths.retain(|path| crate::remote::there(m, path) != Ok(false));
}

/// For the cleaning: the temporary file at `temp` on that storage was there and is removed, so the upload that
/// noted it never got its name.
pub(crate) fn never_named(mount: &str, temp: &str) {
    let root = format!("{ONTO}{mount}");
    for person in std::fs::read_dir(crate::store::parts_dir()).into_iter().flatten().flatten() {
        let dir = person.path();
        for (id, mut note) in all_of(&dir) {
            if note.root == root && note.naming.as_ref().is_some_and(|(t, _)| t == temp) {
                note.naming = None;
                let _ = crate::store::write_own_json(&note_path(&dir, &id), &note);
            }
        }
    }
}

/// What to tell someone who gives up an upload that may have left half a file under its name.
pub(crate) fn left_behind(app: &App, user: &User, id: &str) -> Option<String> {
    let dir = person_dir(user).ok()?;
    if !valid_id(id) {
        return None;
    }
    let note = read_note(&dir, id)?;
    let mount = note.root.strip_prefix(ONTO)?;
    let (m, _) = api::remote_target(app, user, mount, &note.name).ok()?;
    let mut paths = note.half;
    if let Some((temp, path)) = note.naming {
        if temp.is_empty() && !paths.contains(&path) {
            paths.push(path);
        }
    }
    keep_there(&m, &mut paths);
    may_be_half(&m, &paths, "")
}

fn sentence(a: Answer) -> String {
    let mut words = String::new();
    let _ = a.into_reader().read_to_string(&mut words);
    words
}

/// (For tests: as if a send into a bucket in parts had been stopped, with this note of it.)
#[cfg(test)]
pub(crate) fn test_multipart(id: &str, note_name: &str) {
    for person in std::fs::read_dir(crate::store::parts_dir()).unwrap().flatten() {
        if let Some(mut note) = read_note(&person.path(), id) {
            note.multipart = Some(note_name.into());
            crate::store::write_own_json(&note_path(&person.path(), id), &note).unwrap();
        }
    }
}

/// (For tests: as if a send had been stopped as the file got its name.)
#[cfg(test)]
pub(crate) fn test_naming(id: &str, temp: &str, path: &str) {
    for person in std::fs::read_dir(crate::store::parts_dir()).unwrap().flatten() {
        if let Some(mut note) = read_note(&person.path(), id) {
            note.naming = Some((temp.into(), path.into()));
            crate::store::write_own_json(&note_path(&person.path(), id), &note).unwrap();
        }
    }
}

// ───────────────────────── the four routes ─────────────────────────

fn held_answer(status: u16, held: &Held) -> Answer {
    http::json(held).with_status_code(status)
}

fn q(req: &Request, name: &str) -> String {
    http::query(req, name).unwrap_or_default()
}

fn number(req: &Request, name: &str) -> Result<u64, Answer> {
    q(req, name).trim().parse().map_err(|_| bad(format!("The request didn't say its {name}.")))
}

pub fn start(req: Request, app: &App, user: &User) {
    let r = (|| {
        // (Onto external storage the request says `mount` and `path`, as an upload sent whole there does.)
        let mount = q(&req, "mount");
        let (root, dir) = if mount.is_empty() { (q(&req, "root"), q(&req, "dir")) } else { (format!("{ONTO}{mount}"), q(&req, "path")) };
        if mount.is_empty() && root.starts_with(ONTO) {
            return Err(gone());
        }
        let ask = Ask { digest: q(&req, "sha256"), root, dir, name: q(&req, "name"), sub: q(&req, "sub"), size: number(&req, "size")?, changed: q(&req, "changed").parse().unwrap_or(0), no_notes: q(&req, "notes") == "no", page: http::page_of(&req) };
        if !q(&req, "into").is_empty() {
            return Err(bad("Pasted files go up in one piece."));
        }
        begin(app, user, ask)
    })();
    reply(req, r);
}

/// Starts an upload in pieces, or finds the one of before: its id and what the server has.
pub(crate) fn begin(app: &App, user: &User, ask: Ask) -> Result<Held, Answer> {
    // A file of a folder uploaded: behind the switch for folders (control.rs).
    crate::control::gate(app, "upload", &ask.sub)?;
    let spot = Spot::of(app, user, &ask.root, &ask.dir, &ask.name)?;
    let sealed = match &spot {
        Spot::Local(_, top) => {
            // (The folders inside are made at the finish; their names are checked now.)
            let mut shown = top.clone();
            for part in ask.sub.split('/').filter(|s| !s.trim().is_empty()) {
                crate::ops::valid_name(part).map_err(bad)?;
                crate::ops::allowed_at(&top.join(part.trim())).map_err(bad)?;
                shown.push(part.trim());
            }
            // Asked before anything arrives: a name that can't be there, or an encrypted place without a key.
            let like = crate::sealed::target(&shown.join(ask.name.trim())).map_err(bad)?;
            crate::model::is_sealed_name(&like)
        }
        Spot::Remote(m, _) => {
            if !ask.sub.is_empty() {
                return Err(bad("Folders can't be uploaded to external storage."));
            }
            if m.kind == crate::accounts::MountKind::S3 && ask.size > crate::s3::MOST {
                return Err(problem(413, crate::s3::TOO_BIG));
            }
            m.encrypt
        }
    };
    if !ask.digest.is_empty() && (ask.digest.len() != 64 || !ask.digest.bytes().all(|c| c.is_ascii_hexdigit())) {
        return Err(bad("Invalid SHA-256 digest."));
    }
    let dir = person_dir(user)?;
    // Arrived through another tab after this one was told it failed: this one is told that, not sent again.
    if let Some(id) = arrived_elsewhere(user, &ask) {
        return Ok(Held { id, have: ask.size });
    }
    // (One start at a time: what is let in counts for the next.)
    static ADMITTING: Mutex<()> = Mutex::new(());
    let _admitting = ADMITTING.lock().unwrap_or_else(|e| e.into_inner());
    let all = reservations::starting(&dir);
    let same = all.iter().find(|(_, n)| n.root == ask.root && n.dir == ask.dir && n.name == ask.name && n.sub == ask.sub && n.size == ask.size && n.changed == ask.changed && n.digest == ask.digest && n.sealed == sealed);
    if let Some((id, _)) = same {
        if let Some(have) = have_of(&dir, id) {
            spot.room(app, held_for(&dir, &ask.root, id), ask.size)?;
            admit(need(&dir, id, ask.size, sealed), Some((&dir, id))).map_err(|e| if have > 0 { problem(507, NO_DISK_KEPT) } else { e })?;
            // (It goes on: it counts again from now.)
            let _ = std::fs::File::options().write(true).open(note_path(&dir, id)).and_then(|f| f.set_modified(SystemTime::now()));
            // (A try to pass it on that failed and that nobody heard of is forgotten: it is tried anew.)
            forget_failed(&key(user, id));
            if have > 0 { crate::performance::RESUMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
            return Ok(Held { id: id.clone(), have });
        }
    }
    spot.room(app, held_for(&dir, &ask.root, ""), ask.size)?;
    admit(ask.size.saturating_add(if sealed { ask.size } else { 0 }), None)?;
    // At most so many at once: the oldest goes.
    let mut all = all;
    all.retain(|(id, _)| !passing(&key(user, id)));
    all.sort_by_key(|(_, n)| n.started);
    while all.len() >= MOST_EACH {
        let (id, _) = all.remove(0);
        stop_working(&key(user, &id));
        remove(&dir, &id);
    }
    let room = |e: std::io::Error| not_written(e);
    std::fs::create_dir_all(&dir).map_err(room)?;
    let id = new_id();
    if !valid_id(&id) { return Err(problem(500, "Could not allocate an upload ID.")); }
    if sealed {
        std::fs::create_dir(dir.join(&id)).map_err(room)?;
    } else {
        std::fs::File::create_new(dir.join(&id)).map_err(room)?;
    }
    let note = Note { sealed, digest: ask.digest, root: ask.root, dir: ask.dir, name: ask.name, sub: ask.sub, size: ask.size, changed: ask.changed, started: SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0), no_notes: ask.no_notes, naming: None, multipart: None, half: Vec::new() };
    if let Err(e) = crate::store::write_own_json(&note_path(&dir, &id), &note) {
        remove(&dir, &id);
        return Err(not_written(e));
    }
    Ok(Held { id, have: 0 })
}

pub fn piece(mut req: Request, app: &App, user: &User) {
    let r = (|| {
        let (id, at) = (q(&req, "id"), number(&req, "at")?);
        let said = req.body_length().map(|n| n as u64);
        let mut transfer = crate::performance::UPLOAD.start();
        let held = add(app, user, &id, at, said, req.as_reader())?;
        transfer.bytes = held.have.saturating_sub(at);
        transfer.complete = true;
        Ok(held)
    })();
    match r {
        Ok(held) => crate::http::respond(req, http::json(&held)),
        Err(a) => crate::http::respond(req, a),
    }
}

/// Adds the bytes of a piece at `at`, which must be where what is there ends. What arrives of a piece that
/// breaks off is kept: the page asks `start` what is there and goes on from it.
pub(crate) fn add(app: &App, user: &User, id: &str, at: u64, said: Option<u64>, body: &mut dyn Read) -> Result<Held, Answer> {
    let dir = person_dir(user)?;
    if !valid_id(id) {
        return Err(gone());
    }
    let note = read_note(&dir, id).ok_or_else(gone)?;
    crate::control::gate(app, "upload", &note.sub)?;
    // (Asked before this piece counts it as in use.)
    let left_alone = !in_use(&dir, id);
    let turn = Turn::take(&key(user, id), false)?;
    let have = have_of(&dir, id).ok_or_else(gone)?;
    if at != have {
        return Err(held_answer(409, &Held { id: id.into(), have }));
    }
    let left = note.size.saturating_sub(have);
    if said.is_some_and(|n| n > left) {
        return Err(bad(TOO_MUCH));
    }
    // Still the person's place, and still allowed (an admin may have taken the right away meanwhile).
    let spot = Spot::of(app, user, &note.root, &note.dir, &note.name)?;
    // (Pieces of a file for encrypting storage wait sealed, each under the server's key.)
    let (like, own_key) = match &spot {
        Spot::Local(_, top) => {
            let like = crate::sealed::target(&top.join(note.name.trim())).map_err(bad)?;
            (like, None)
        }
        Spot::Remote(m, _) => (dir.join(id), if m.encrypt { Some(app.keys.for_sealing().map_err(|e| problem(409, e))?) } else { None }),
    };
    let sealed = match &spot {
        Spot::Local(..) => crate::model::is_sealed_name(&like),
        Spot::Remote(m, _) => m.encrypt,
    };
    if sealed != note.sealed {
        return Err(problem(422, CHANGED));
    }
    let coming = said.unwrap_or(left);
    let total = have.saturating_add(coming);
    let _piece = reservations::reserve(&dir, &note.root, id, total, &turn, |others| {
        spot.room(app, others, total)?;
        // (One left alone a while held no room meanwhile: it is let in again only if all of it still fits.)
        if !left_alone {
            return keeps_free(coming);
        }
        admit(need(&dir, id, note.size, note.sealed), Some((&dir, id))).map_err(|e| if have > 0 { problem(507, NO_DISK_KEPT) } else { e })
    })?;
    let room = |e: std::io::Error| not_written(e);
    if note.sealed {
        let folder = dir.join(id);
        let tmp = folder.join(format!("pending-{}", turn.turn));
        let result = (|| {
            let mut out = match own_key {
                Some(key) => crate::sealed::create_under(&tmp, key),
                None => crate::sealed::create(&tmp, &like),
            }
            .map_err(not_written)?;
            let mut take = body.take(coming.saturating_add(1));
            let mut buffer = vec![0; 256 * 1024];
            let mut got = 0;
            loop {
                let n = take.read(&mut buffer).map_err(|_| bad("The piece was interrupted."))?;
                if n == 0 { break; }
                got += n as u64;
                if got > coming { return Err(bad(TOO_MUCH)); }
                if !turn.while_mine(|| {}) { return Err(gone()); }
                out.write_all(&buffer[..n]).map_err(room)?;
            }
            if said.is_some_and(|s| s != got) { return Err(bad("The piece was interrupted.")); }
            out.finish_kept().map_err(room)?;
            let mut committed = Ok(());
            if !turn.while_mine(|| {
                committed = std::fs::rename(&tmp, folder.join(at.to_string())).map_err(room)
                    .and_then(|_| crate::store::write_own_json(&folder.join("offset"), &(at + got)).map_err(not_written));
            }) { return Err(gone()); }
            committed?;
            Ok(Held { id: id.into(), have: at + got })
        })();
        let _ = std::fs::remove_file(tmp);
        return result;
    }
    let mut f = std::fs::OpenOptions::new().append(true).open(dir.join(id)).map_err(|_| gone())?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut got = 0u64;
    let mut broke = false;
    loop {
        let n = match body.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => {
                broke = true;
                break;
            }
        };
        if got + n as u64 > coming {
            // (Never past the size promised: what fits is kept, the rest refused.)
            let fits = (coming - got) as usize;
            let mut failed = None;
            if !turn.while_mine(|| failed = f.write_all(&buf[..fits]).err()) {
                return Err(gone());
            }
            if let Some(e) = failed {
                return Err(room(e));
            }
            return Err(bad(TOO_MUCH));
        }
        let mut failed = None;
        // (Another took the upload over meanwhile, or it was dropped: nothing more is written.)
        if !turn.while_mine(|| failed = f.write_all(&buf[..n]).err()) {
            return Err(gone());
        }
        if let Some(e) = failed {
            return Err(room(e));
        }
        got += n as u64;
    }
    let have = have_of(&dir, id).ok_or_else(gone)?;
    if broke || said.is_some_and(|n| n != got) {
        return Err(bad("The piece didn't arrive whole. What arrived of it is kept."));
    }
    Ok(Held { id: id.into(), have })
}

pub fn finish(req: Request, app: &App, user: &User) {
    let page = http::page_of(&req);
    match ended(app, user, &q(&req, "id"), &page) {
        Ok(Ended::Done(result)) => reply(req, Ok(result)),
        Ok(Ended::Passing(passing)) => crate::http::respond(req, http::json(&passing).with_status_code(202)),
        Err(a) => crate::http::respond(req, a),
    }
}

/// (For tests: `ended` of a place of Fileflop's own, which is done at once.)
#[cfg(test)]
pub(crate) fn end(app: &App, user: &User, id: &str, page: &str) -> Result<OpResult, Answer> {
    match ended(app, user, id, page)? {
        Ended::Done(result) => Ok(result),
        Ended::Passing(_) => Err(problem(500, "still being passed on")),
    }
}

/// What came of asking for a finish.
pub(crate) enum Ended {
    Done(OpResult),
    /// External storage: the file is on its way there. Asked again, it says how far that is, and then the end.
    Passing(Passing),
}

/// Puts the whole file in place, as an upload is: the same checks again (the place, the right, the folder after
/// links, the name), a free name when the name is taken, encrypted where the place is, the quota, the news, the
/// log and the authors.
pub(crate) fn ended(app: &App, user: &User, id: &str, page: &str) -> Result<Ended, Answer> {
    let end = end_of(app, user, id, page);
    match &end {
        Err(a) if a.status_code().0 >= 500 => told_failed(user, id, page),
        Ok(Ended::Done(_)) => told_done(user, id, page),
        _ => {}
    }
    end
}

/// An upload a tab was told had failed: which file it is, and the tabs told so.
struct Told {
    file: (String, String, String, String, String, u64, u64, String),
    id: String,
    pages: HashSet<String>,
    arrived: bool,
    at: Instant,
}

static TOLD: Mutex<Vec<Told>> = Mutex::new(Vec::new());

fn told() -> std::sync::MutexGuard<'static, Vec<Told>> {
    let mut all = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|t| t.at.elapsed() < REMEMBERED);
    all
}

fn told_failed(user: &User, id: &str, page: &str) {
    let Some(n) = person_dir(user).ok().and_then(|dir| read_note(&dir, id)) else { return };
    let mut all = told();
    match all.iter_mut().find(|t| t.id == id) {
        Some(t) => {
            t.pages.insert(page.into());
        }
        None => {
            if all.len() >= 200 {
                all.remove(0);
            }
            let file = (user.id.clone(), n.root, n.dir, n.name, n.sub, n.size, n.changed, n.digest);
            all.push(Told { file, id: id.into(), pages: HashSet::from([page.to_string()]), arrived: false, at: Instant::now() });
        }
    }
}

fn told_done(user: &User, id: &str, page: &str) {
    let mut all = told();
    if let Some(t) = all.iter_mut().find(|t| t.id == id && t.file.0 == user.id) {
        t.pages.remove(page);
        t.arrived = true;
    }
    all.retain(|t| !t.pages.is_empty());
}

/// The id of the upload of this very file that arrived without this tab hearing of it. Said once.
fn arrived_elsewhere(user: &User, ask: &Ask) -> Option<String> {
    let mut all = told();
    let t = all.iter_mut().find(|t| {
        let f = &t.file;
        t.arrived && t.pages.contains(&ask.page) && (&f.0, &f.1, &f.2, &f.3, &f.4, f.5, f.6, &f.7) == (&user.id, &ask.root, &ask.dir, &ask.name, &ask.sub, ask.size, ask.changed, &ask.digest)
    })?;
    t.pages.remove(&ask.page);
    let id = t.id.clone();
    all.retain(|t| !t.pages.is_empty());
    Some(id)
}

fn end_of(app: &App, user: &User, id: &str, page: &str) -> Result<Ended, Answer> {
    let dir = person_dir(user)?;
    if !valid_id(id) {
        return Err(gone());
    }
    let k = key(user, id);
    // Asked again after its answer was lost: the same answer, never the file twice.
    let receipt = format!("{}-{id}", user.id);
    if let Some(r) = remembered(&k, &receipt)? {
        JOBS.lock().unwrap_or_else(|e| e.into_inner()).remove(&k);
        return Ok(Ended::Done(r.result));
    }
    if let Some(ended) = heard_of(&k) {
        return ended;
    }
    let note = read_note(&dir, id).ok_or_else(gone)?;
    let turn = Turn::take(&k, true)?;
    let have = have_of(&dir, id).ok_or_else(gone)?;
    if have != note.size {
        // (The page goes on sending from there.)
        return Err(held_answer(409, &Held { id: id.into(), have }));
    }
    crate::control::gate(app, "upload", &note.sub)?;
    let (p, top) = match Spot::of(app, user, &note.root, &note.dir, &note.name)? {
        Spot::Local(p, top) => (p, top),
        Spot::Remote(m, name) => {
            if m.encrypt != note.sealed {
                return Err(problem(422, CHANGED));
            }
            let key = if m.encrypt { Some(app.keys.for_sealing().map_err(|e| problem(409, e))?.clone()) } else { None };
            return pass_on(user, id, m, name, note, key, turn);
        }
    };
    // Taken for as long as the file is put together: nothing else gets this room meanwhile.
    let taken = api::take_room(app, &p, &dir.join(id).to_string_lossy(), note.size, held_for(&dir, &note.root, id))?;
    if let Some(t) = &taken {
        t.firm();
    }
    let (into, made_in) = api::folders_in(&p, user, &top, &note.sub)?;
    let name = note.name.trim();
    let like = crate::sealed::target(&into.join(name)).map_err(bad)?;
    let part = dir.join(id);
    if note.sealed != crate::model::is_sealed_name(&like) {
        return Err(problem(422, CHANGED));
    }
    let sealing = dir.join(format!("{id}.sealing"));
    if note.sealed || !note.digest.is_empty() {
        if let Err(e) = verify(&part, &sealing, &like, None, &turn, &note) {
            if e.status_code().0 == 422 {
                crate::performance::VERIFY_ERRORS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                remove(&dir, id);
            } else {
                // A full disk or temporary key failure must not discard committed pieces.
                let _ = std::fs::remove_file(&sealing);
            }
            return Err(e);
        }
    }
    let source = if note.sealed { &sealing } else { &part };
    let made = crate::ops::place_written(source, &into, name).map_err(not_written)?;
    api::came_into(&p, taken, note.size);
    let result = api::uploaded(app, user, page, &p, &into, &made, made_in, !note.no_notes);
    remember(&k, &receipt, &result, None);
    remove(&dir, id);
    drop(turn);
    SLOTS.lock().unwrap_or_else(|e| e.into_inner()).remove(&k);
    Ok(Ended::Done(result))
}

/// Check the plaintext digest as we assemble sealed pieces, or read the plain upload once.
fn verify(part: &Path, sealing: &Path, like: &Path, own_key: Option<&crate::sealed::Key>, turn: &Turn, note: &Note) -> Result<(), Answer> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    let mut out = if note.sealed {
        keeps_free(note.size)?;
        Some(match own_key {
            Some(key) => crate::sealed::create_under(sealing, key),
            None => crate::sealed::create(sealing, like),
        }
        .map_err(not_written)?)
    } else { None };
    let mut buf = vec![0; 256 * 1024];
    let mut at = 0;
    let damaged = || problem(422, "Upload verification failed. Choose the file again.");
    while at < note.size {
        let mut reader: Box<dyn Read> = if note.sealed {
            let (f, len) = crate::sealed::own_open(&part.join(at.to_string())).map_err(|e| match e {
                crate::sealed::NotOpened::Broken | crate::sealed::NotOpened::Plain => damaged(),
                _ => problem(500, "Could not read the encrypted upload. Try again later."),
            })?;
            if !matches!(f, crate::sealed::AnyFile::Sealed(_)) || len == 0 { return Err(damaged()); }
            Box::new(f)
        } else {
            Box::new(std::fs::File::open(part).map_err(|_| gone())?)
        };
        let before = at;
        loop {
            let n = reader.read(&mut buf).map_err(|e| match e.kind() {
                std::io::ErrorKind::InvalidData => damaged(),
                _ => problem(500, "Could not read the upload. Try again later."),
            })?;
            if n == 0 { break; }
            if !turn.while_mine(|| {}) { return Err(gone()); }
            at += n as u64;
            if at > note.size { return Err(damaged()); }
            if !note.digest.is_empty() { hash.update(&buf[..n]); }
            if let Some(w) = &mut out { w.write_all(&buf[..n]).map_err(not_written)?; }
        }
        if at == before || !note.sealed && at != note.size { return Err(damaged()); }
    }
    if !note.digest.is_empty() && !note.digest.eq_ignore_ascii_case(&format!("{:x}", hash.finalize())) {
        return Err(damaged());
    }
    if let Some(w) = out { w.finish_kept().map_err(not_written)?; }
    Ok(())
}

pub fn drop_it(req: Request, app: &App, user: &User) {
    let id = q(&req, "id");
    let r = (|| {
        // (Looked up first: the note goes with the upload. Not while it is being passed on.)
        let left = if passing(&key(user, &id)) { None } else { left_behind(app, user, &id) };
        cancel(user, &id)?;
        Ok(left)
    })();
    reply(req, r);
}

/// Cancel: the bytes and the note go; whoever writes to it stops.
pub(crate) fn cancel(user: &User, id: &str) -> Result<bool, Answer> {
    let dir = person_dir(user)?;
    if !valid_id(id) || read_note(&dir, id).is_none() && have_of(&dir, id).is_none() {
        return Err(gone());
    }
    // (All of it is here and on its way to the storage: it is left to finish.)
    if passing(&key(user, id)) {
        return Err(problem(503, STILL_FINISHING));
    }
    stop_working(&key(user, id));
    remove(&dir, id);
    Ok(true)
}

// ───────────────────────── cleaning up ─────────────────────────

/// Removes unfinished uploads untouched since `UNTOUCHED` before `now` (bytes or note), bytes without a note
/// and a note without bytes, and what an encryption that a stopped server left behind. Not one being worked on.
pub fn clean(now: SystemTime) -> usize {
    let mut gone = 0;
    // (Ends of passing on that nobody asked for.)
    JOBS.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, job| job.end.lock().unwrap_or_else(|e| e.into_inner()).is_none());
    // A caller can hold the slot just before marking it working. Keep it until the last
    // borrower leaves so a second writer cannot acquire an independent slot.
    SLOTS.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, s| Arc::strong_count(s) > 1);
    let Ok(people) = std::fs::read_dir(crate::store::parts_dir()) else { return 0 };
    // (How long ago it was changed; a file that isn't there has no age.)
    let age = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok().map(|t| now.duration_since(t).unwrap_or_default());
    for person in people.flatten() {
        let dir = person.path();
        if person.file_name() == ".completed" {
            for item in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                if age(&item.path()).is_some_and(|a| a >= REMEMBERED) { let _ = std::fs::remove_file(item.path()); }
            }
            continue;
        }
        if !dir.is_dir() || person.file_name() == crate::remote::SENDING_DIR {
            continue;
        }
        let who = person.file_name().to_string_lossy().to_string();
        let mut ids = HashSet::new();
        for item in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = item.file_name().to_string_lossy().to_string();
            let id = name.strip_suffix(".json").or_else(|| name.strip_suffix(".sealing")).unwrap_or(&name).to_string();
            ids.insert(id);
        }
        for id in ids {
            if busy(&format!("{who}/{id}")) {
                continue;
            }
            let (bytes, note, sealing) = (dir.join(&id), note_path(&dir, &id), dir.join(format!("{id}.sealing")));
            if age(&sealing).is_some_and(|a| a >= SEALING_LEFT) {
                let _ = std::fs::remove_file(&sealing);
                gone += 1;
            }
            // (Something of before half made, or not Fileflop's: only once it is a while old, as a note is
            // written beside first and then put in place.)
            let whole = valid_id(&id) && (bytes.is_file() || bytes.is_dir()) && note.is_file();
            let untouched = [age(&bytes), age(&note)].into_iter().flatten().min().unwrap_or_default();
            if whole && untouched >= UNTOUCHED || !whole && (bytes.exists() || note.exists()) && untouched >= SEALING_LEFT {
                give_up_multipart(&dir, &id);
                let _ = std::fs::remove_file(&bytes);
                if valid_id(&id) { let _ = std::fs::remove_dir_all(&bytes); }
                let _ = std::fs::remove_file(&note);
                reservations::removed(&dir, &id);
                gone += 1;
            }
        }
        // (An empty folder of a person goes too.)
        let _ = std::fs::remove_dir(&dir);
    }
    reservations::expire();
    gone
}

/// Cleans up now and then every hour, on a thread of its own.
pub fn watch() {
    clean(SystemTime::now());
    let _ = std::thread::Builder::new().name("fileflop-parts".into()).spawn(|| loop {
        std::thread::sleep(Duration::from_secs(60 * 60));
        clean(SystemTime::now());
    });
}
