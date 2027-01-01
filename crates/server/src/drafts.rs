//! New files that aren't saved yet. A click on "New → Document" makes a draft and opens it in its editor; the
//! work is kept here while the person goes on, and becomes an ordinary file when they choose a name and a
//! place. A draft is nobody's but its owner's: it lies in Fileflop's own folder in their home (so it counts
//! against their room, and no list, search, share, trash or agent tool ever sees it), or for someone without
//! own files in the data folder; it is named by a random number, and only looked for among the asker's own.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use tiny_http::Request;

use crate::accounts::{RootKind, User};
use crate::api::{self, bad, need, place, Place};
use crate::editors::{put_new, stamp_of, Incoming, SAVING};
use crate::http::{self, json, problem, Answer, App};
use crate::sealed::AnyFile;
use crate::model::{self, OWN_DIR, SAVING_PREFIX};
use crate::share::header;
use crate::{ops, store};
use fileflop_shared::api::{DraftItem, DraftPlace, DraftSaved, DraftWhere, DRAFT_ENDINGS};

/// A draft that wasn't touched for this long is removed.
const KEPT: u64 = 30 * 24 * 60 * 60;
/// The most a draft may hold.
const MOST: u64 = 1 << 30;
/// A saved draft is remembered this long, so that a save asked again finds the file.
const REMEMBERED: u64 = 24 * 60 * 60;
/// How the content of every draft starts, sealed or not: what a person typed never decides how it is read.
const HEAD: &[u8; 8] = b"FFDRAFT\n";
/// The longest name a file is given here, in bytes (the sealed ending still fits after it).
const NAME_MOST: usize = 240;

/// What is kept about a draft, beside its content.
#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct Meta {
    /// The ending of its kind ("docx").
    ext: String,
    /// The folder that was shown when the person clicked New.
    root: String,
    dir: String,
    /// When its content was last kept (seconds).
    touched: u64,
    /// The person did something in it: only such drafts are listed as unsaved.
    changed: bool,
    /// Which content this is: another one with every keeping. A keeping says which one it was made from.
    #[serde(default)]
    stamp: String,
    /// The first words of it, to tell drafts of one kind apart.
    #[serde(default)]
    peek: String,
    /// Saved as a file: the draft holds nothing any more.
    #[serde(default)]
    saved: Option<Saved>,
}

#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct Saved {
    file: DraftSaved,
    /// What was asked: the place, folder and name, and the mark of the content that went there.
    root: String,
    dir: String,
    typed: String,
    mark: String,
}

/// A draft found among its owner's.
struct Draft {
    dir: PathBuf,
    /// The home it counts against; None: it lies in the data folder.
    base: Option<PathBuf>,
    meta: Meta,
}

const META: &str = "draft.json";
const CONTENT: &str = "content";

fn gone() -> Answer {
    problem(404, "This unsaved file isn't there any more.")
}

/// Where this person's drafts may be, each with the place it counts against.
fn folders(app: &App, user: &User) -> Vec<(PathBuf, Option<Place>)> {
    let mut out = Vec::new();
    if let Ok(home) = place(app, user, &format!("home-{}", user.id)) {
        out.push((home.base.join(OWN_DIR).join("drafts"), Some(home)));
    }
    let safe: String = user.id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    out.push((store::data_dir().join("drafts").join(safe), None));
    out
}

fn valid_id(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn read_meta(dir: &Path) -> Option<Meta> {
    serde_json::from_slice(&crate::sealed::own_read(&dir.join(META)).ok()?).ok()
}

fn write_meta(dir: &Path, meta: &Meta) -> Result<(), Answer> {
    let bytes = serde_json::to_vec(meta).map_err(|e| problem(500, &e.to_string()))?;
    crate::sealed::own_write(&dir.join(META), &bytes).map_err(|e| problem(500, &format!("The unsaved file couldn't be kept: {e}")))
}

fn find(app: &App, user: &User, id: &str) -> Result<Draft, Answer> {
    if !valid_id(id) {
        return Err(gone());
    }
    folders(app, user)
        .into_iter()
        .find_map(|(top, home)| {
            let dir = top.join(id);
            read_meta(&dir).map(|meta| Draft { dir, base: home.map(|p| p.base), meta })
        })
        .ok_or_else(gone)
}

/// The content of a draft and how long it is.
fn content(d: &Draft) -> Result<(AnyFile, u64), Answer> {
    let (mut f, len) = crate::sealed::own_open(&d.dir.join(CONTENT)).map_err(|e| match e {
        crate::sealed::NotOpened::Unreadable => gone(),
        e => problem(409, e.sentence()),
    })?;
    let mut head = [0u8; HEAD.len()];
    f.read_exact(&mut head).map_err(|_| gone())?;
    if &head != HEAD {
        return Err(problem(500, "This unsaved file is damaged."));
    }
    Ok((f, len.saturating_sub(HEAD.len() as u64)))
}

/// Writes what comes from `from` beside the draft's content, to take its place with `take_content`. `most`:
/// refused beyond that. Gives how long it is and its first bytes.
fn write_content(dir: &Path, from: &mut dyn Read, most: u64) -> Result<(Incoming, u64, Vec<u8>), Option<Answer>> {
    let fail = |e: String| Some(problem(500, &format!("The unsaved file couldn't be kept: {e}")));
    let incoming = Incoming { path: dir.join(format!("{SAVING_PREFIX}{}", crate::accounts::new_id(""))), done: false };
    let (mut file, _) = crate::sealed::own_create(&incoming.path).map_err(fail)?;
    file.write_all(HEAD).map_err(|e| fail(e.to_string()))?;
    let mut start = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut n = 0u64;
    let mut from = from.take(most.saturating_add(1));
    loop {
        let read = match from.read(&mut buf) {
            Ok(0) => break,
            Ok(read) => read,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(Some(bad("The file didn't arrive whole. Nothing was changed."))),
        };
        n += read as u64;
        if start.len() < PEEK_FROM {
            start.extend_from_slice(&buf[..read]);
        }
        file.write_all(&buf[..read]).map_err(|e| fail(e.to_string()))?;
    }
    if n > most {
        return Err(None);
    }
    file.finish_kept().map_err(|e| fail(e.to_string()))?;
    Ok((incoming, n, start))
}

fn take_content(mut incoming: Incoming, dir: &Path) -> Result<(), Answer> {
    std::fs::rename(&incoming.path, dir.join(CONTENT)).map_err(|e| problem(500, &format!("The unsaved file couldn't be kept: {e}")))?;
    incoming.done = true;
    Ok(())
}

/// As much of a file as is looked at for its first words.
const PEEK_FROM: usize = 8 << 20;
const PEEK_LETTERS: usize = 60;

/// The first words of a new file: of the text itself, of a drawing's first text, of a document, the first
/// cells, the first slide. Nothing of a PDF, and nothing when it can't be read.
fn peek(ext: &str, bytes: &[u8]) -> String {
    let words = match ext {
        "txt" | "md" => String::from_utf8_lossy(&bytes[..bytes.len().min(400)]).into_owned(),
        "excalidraw" => serde_json::from_slice::<serde_json::Value>(bytes)
            .ok()
            .and_then(|v| v["elements"].as_array().and_then(|all| all.iter().find_map(|e| (e["isDeleted"] != true).then(|| e["text"].as_str().map(str::to_string)).flatten())))
            .unwrap_or_default(),
        "docx" => inside_words(bytes, &["word/document.xml"]),
        "xlsx" => inside_words(bytes, &["xl/sharedStrings.xml", "xl/worksheets/sheet1.xml"]),
        "pptx" => inside_words(bytes, &["ppt/slides/slide1.xml"]),
        _ => String::new(),
    };
    let one_line = words.split_whitespace().collect::<Vec<_>>().join(" ");
    one_line.chars().filter(|c| !c.is_control()).take(PEEK_LETTERS).collect()
}

/// The text between the tags of the first of these parts of an office file that has any.
fn inside_words(bytes: &[u8], parts: &[&str]) -> String {
    let Ok(mut zip) = zip::ZipArchive::new(std::io::Cursor::new(bytes)) else { return String::new() };
    for part in parts {
        let mut xml = String::new();
        if zip.by_name(part).ok().and_then(|f| f.take(200_000).read_to_string(&mut xml).ok()).is_none() {
            continue;
        }
        let mut out = String::new();
        for (i, piece) in xml.split('<').enumerate() {
            let Some((tag, text)) = piece.split_once('>') else { continue };
            if i > 0 && !tag.starts_with('?') {
                // (A paragraph, cell or row that ends is a space.)
                if matches!(tag, "/w:p" | "/a:p" | "/si" | "/c") {
                    out.push(' ');
                }
                out.push_str(text);
            }
            if out.len() > 4 * PEEK_LETTERS {
                break;
            }
        }
        if !out.trim().is_empty() {
            return out.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&");
        }
    }
    String::new()
}

fn new(app: &App, user: &User, ext: &str, root: &str, dir: &str) -> Result<DraftItem, Answer> {
    need(api::rights(app, user).upload, api::NO_UPLOAD)?;
    if !DRAFT_ENDINGS.contains(&ext) {
        return Err(bad("Fileflop doesn't start a new file of that kind."));
    }
    let (top, _) = folders(app, user).swap_remove(0);
    let id = crate::accounts::new_id("");
    let at = top.join(&id);
    std::fs::create_dir_all(&at).map_err(|e| problem(500, &format!("The unsaved file couldn't be kept: {e}")))?;
    let blank = crate::blank::content(&format!("new.{ext}"));
    let (incoming, size, _) = write_content(&at, &mut blank.as_slice(), MOST).map_err(|e| e.unwrap_or_else(gone))?;
    take_content(incoming, &at)?;
    let meta = Meta { ext: ext.into(), root: root.into(), dir: dir.into(), touched: model::now(), changed: false, stamp: crate::accounts::new_id(""), peek: String::new(), saved: None };
    write_meta(&at, &meta)?;
    Ok(item(id, &meta, size))
}

fn item(id: String, meta: &Meta, size: u64) -> DraftItem {
    DraftItem { id, ext: meta.ext.clone(), changed_at: meta.touched, size, stamp: meta.stamp.clone(), peek: meta.peek.clone() }
}

/// Removes what is too old in one folder of drafts. True: something went.
fn tidy(top: &Path, now: u64) -> bool {
    let mut went = false;
    for e in std::fs::read_dir(top).into_iter().flatten().flatten() {
        let dir = e.path();
        if !valid_id(&e.file_name().to_string_lossy()) {
            continue;
        }
        let Some(meta) = read_meta(&dir) else { continue };
        let most = if meta.saved.is_some() { REMEMBERED } else { KEPT };
        if now.saturating_sub(meta.touched) > most {
            went |= std::fs::remove_dir_all(&dir).is_ok();
        }
    }
    went
}

/// Once a day: old drafts go, also of people who never look, and those of people who are gone.
pub fn tidy_all(app: &App) {
    let (homes, people) = {
        let a = app.accounts.lock().unwrap();
        (a.homes().cloned().collect::<Vec<_>>(), a.users.iter().map(|u| u.id.clone()).collect::<Vec<_>>())
    };
    let now = model::now();
    for home in homes {
        if tidy(&home.join(OWN_DIR).join("drafts"), now) {
            crate::room::changed(&home);
        }
    }
    for e in std::fs::read_dir(store::data_dir().join("drafts")).into_iter().flatten().flatten() {
        if people.contains(&e.file_name().to_string_lossy().to_string()) {
            tidy(&e.path(), now);
        } else {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Tidies at the start and once a day (the real server only).
pub fn watch(app: std::sync::Arc<App>) {
    std::thread::spawn(move || loop {
        tidy_all(&app);
        std::thread::sleep(std::time::Duration::from_secs(24 * 60 * 60));
    });
}

/// Every file of every draft, for what is done to all of Fileflop's own files (encryption: convert.rs).
pub fn files_of(homes: &[PathBuf]) -> Vec<PathBuf> {
    let mut tops: Vec<PathBuf> = homes.iter().map(|h| h.join(OWN_DIR).join("drafts")).collect();
    tops.extend(std::fs::read_dir(store::data_dir().join("drafts")).into_iter().flatten().flatten().map(|e| e.path()));
    let mut out = Vec::new();
    for top in tops {
        for draft in std::fs::read_dir(&top).into_iter().flatten().flatten() {
            out.extend([META, CONTENT].map(|f| draft.path().join(f)).into_iter().filter(|f| f.is_file()));
        }
    }
    out
}

/// The drafts with work in them, the latest first; what is too old goes on the way.
fn list(app: &App, user: &User) -> Vec<DraftItem> {
    let now = model::now();
    let mut out = Vec::new();
    for (top, home) in folders(app, user) {
        if tidy(&top, now) {
            if let Some(p) = &home {
                crate::room::changed(&p.base);
            }
        }
        let Ok(rd) = std::fs::read_dir(&top) else { continue };
        for entry in rd.flatten() {
            let id = entry.file_name().to_string_lossy().to_string();
            if !valid_id(&id) {
                continue;
            }
            let dir = entry.path();
            let Some(meta) = read_meta(&dir) else { continue };
            if !meta.changed || meta.saved.is_some() {
                continue;
            }
            let d = Draft { dir, base: None, meta };
            let size = content(&d).map(|(_, n)| n).unwrap_or(0);
            out.push(item(id, &d.meta, size));
        }
    }
    out.sort_by(|a, b| b.changed_at.cmp(&a.changed_at).then_with(|| a.id.cmp(&b.id)));
    out
}

/// Where a draft is offered to be saved: the folder it was started in, or when that is gone or look-only now,
/// the top of the first place the person may write in (their own files come first).
fn where_to(app: &App, user: &User, id: &str) -> Result<DraftWhere, Answer> {
    let d = find(app, user, id)?;
    let roots = app.accounts.lock().unwrap().roots_for(user);
    let places: Vec<DraftPlace> = roots.iter().filter(|r| r.writable).map(|r| DraftPlace { id: r.id.clone(), name: crate::log::shown_place(r) }).collect();
    let there = place(app, user, &d.meta.root).ok().filter(|p| p.root.writable).is_some_and(|p| p.find(&d.meta.dir).is_ok_and(|real| real.is_dir()));
    let (root, dir) = if there { (d.meta.root.clone(), d.meta.dir.clone()) } else { (places.first().map(|p| p.id.clone()).unwrap_or_default(), "/".into()) };
    let (editor, editor_name, prefix) = crate::editors::for_draft(&d.meta.ext).unwrap_or_default();
    let may = api::rights(app, user).upload && !places.is_empty();
    let why = if may { String::new() } else { api::NO_UPLOAD.into() };
    // (On its own line: the lock goes before the rest is asked.)
    let remote = app.accounts.lock().unwrap().remote_mounts_for(user).iter().any(|m| m.writable);
    Ok(DraftWhere {
        id: id.into(),
        ext: d.meta.ext,
        root,
        dir,
        moved: !there,
        places,
        remote,
        may_save: may,
        why,
        editor,
        editor_name,
        prefix,
        author: user.shown_name().to_string(),
        lang: lang_of(app, user),
        changed: d.meta.changed,
        stamp: d.meta.stamp,
        saved: d.meta.saved.map(|s| s.file),
    })
}

/// The language this person's pages are shown in.
pub(crate) fn lang_of(app: &App, user: &User) -> String {
    let start = app.settings.lock().unwrap().start.clone();
    let own = store::prefs_for(&user.id, &start).lang;
    let (languages, default) = app.accounts.lock().unwrap().languages_now();
    let (available, default) = fileflop_shared::words::settle(&languages, &default);
    if available.contains(&own) {
        own
    } else {
        default
    }
}

fn saved_already(s: &Saved) -> Answer {
    problem(410, &format!("It was saved as \"{}\" from another tab or window.", s.file.name))
}

/// One keeping or saving at a time looks at a draft's record and changes it.
static RECORD: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Keeps the work: `from` is the whole file as it is now, made from the content `stamp` names (empty: whatever
/// is there).
fn put(app: &App, user: &User, id: &str, stamp: &str, from: &mut dyn Read) -> Result<DraftItem, Answer> {
    need(api::rights(app, user).upload, api::NO_UPLOAD)?;
    let d = find(app, user, id)?;
    let other = || crate::editors::conflict("changed", "This unsaved file was changed in another tab or window.".into());
    let fits = |m: &Meta| match &m.saved {
        Some(s) => Err(saved_already(s)),
        None if !stamp.is_empty() && stamp != m.stamp => Err(other()),
        None => Ok(()),
    };
    fits(&d.meta)?;
    let old = content(&d).map(|(_, n)| n).unwrap_or(0);
    // Room: the new content in place of the old. (Nothing to count against in the data folder.)
    let home = d.base.as_ref().and_then(|_| place(app, user, &format!("home-{}", user.id)).ok());
    let room = match &home {
        Some(p) => api::room_left(app, p)?,
        None => None,
    };
    let most = room.map(|(left, _)| left.saturating_add(old).min(MOST)).unwrap_or(MOST);
    let (incoming, size, start) = write_content(&d.dir, from, most).map_err(|e| {
        e.unwrap_or_else(|| match (room, &home) {
            (Some((left, limit)), Some(p)) if most < MOST => api::no_room(p, left, limit),
            _ => problem(413, &format!("That file is too big to save here: at most {}.", model::human_size(MOST))),
        })
    })?;
    let _one = RECORD.lock().unwrap_or_else(|e| e.into_inner());
    // (Another tab may have been quicker while this one arrived.)
    let now = read_meta(&d.dir).ok_or_else(gone)?;
    fits(&now)?;
    take_content(incoming, &d.dir)?;
    if let Some(base) = &d.base {
        crate::room::came_in(base, size);
        crate::room::went_out(base, old);
    }
    let meta = Meta { touched: model::now(), changed: true, stamp: crate::accounts::new_id(""), peek: peek(&now.ext, &start), ..now };
    write_meta(&d.dir, &meta)?;
    Ok(item(id.into(), &meta, size))
}

/// `untouched`: only a draft nothing was ever kept in goes; true when it went.
fn drop_it(app: &App, user: &User, id: &str, untouched: bool) -> Result<bool, Answer> {
    let d = find(app, user, id)?;
    let _one = RECORD.lock().unwrap_or_else(|e| e.into_inner());
    if untouched && read_meta(&d.dir).is_some_and(|m| m.changed || m.saved.is_some()) {
        return Ok(false);
    }
    std::fs::remove_dir_all(&d.dir).map_err(|e| problem(500, &format!("It couldn't be thrown away: {e}")))?;
    if let Some(base) = &d.base {
        crate::room::changed(base);
    }
    Ok(true)
}

/// Reads through, and takes the mark of what passed.
struct Marked<'a>(&'a mut dyn Read, sha2::Sha256);

impl Read for Marked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use sha2::Digest;
        let n = self.0.read(buf)?;
        self.1.update(&buf[..n]);
        Ok(n)
    }
}

impl Marked<'_> {
    fn mark(self) -> String {
        use sha2::Digest;
        self.1.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// A save asked again (the answer to the first one was lost): the file it became, when what is asked is what
/// was done; else the draft is gone for this one.
fn again(app: &App, user: &User, s: &Saved, root: &str, dir: &str, typed: &str, body: Option<&mut dyn Read>) -> Result<DraftSaved, Answer> {
    let same_content = match body {
        None => true,
        Some(body) => {
            let mut marked = Marked(body, Default::default());
            std::io::copy(&mut (&mut marked).take(MOST), &mut std::io::sink()).map_err(|_| bad("The file didn't arrive whole. Nothing was changed."))?;
            marked.mark() == s.mark
        }
    };
    let there = || place(app, user, &s.file.root).ok().is_some_and(|p| p.find(&s.file.path).is_ok_and(|f| f.is_file()));
    if same_content && s.root == root && s.dir == dir && s.typed == typed && there() {
        Ok(s.file.clone())
    } else {
        Err(saved_already(s))
    }
}

/// The draft as a file called `typed` in `dir` of `root`, never over anything; the draft is gone afterwards.
/// `body`: the content to save (what the editor has now) instead of what was last kept.
#[allow(clippy::too_many_arguments)]
fn save(app: &App, user: &User, id: &str, stamp: &str, root: &str, dir: &str, typed: &str, body: Option<&mut dyn Read>, page: &str) -> Result<DraftSaved, Answer> {
    need(api::rights(app, user).upload, api::NO_UPLOAD)?;
    let d = find(app, user, id)?;
    if let Some(s) = &d.meta.saved {
        return again(app, user, s, root, dir, typed, body);
    }
    let p = place(app, user, root)?;
    p.writable()?;
    // The name, as a new file's always was (`plan` gives `plan.docx`).
    let ending = format!(".{}", d.meta.ext);
    ops::valid_name(typed).map_err(bad)?;
    let name = fileflop_shared::api::new_file_name(typed, &ending);
    if typed.trim() == ending || name.eq_ignore_ascii_case(&ending) {
        return Err(bad("Give it a name first."));
    }
    if name.len() > NAME_MOST {
        return Err(bad("That name is too long."));
    }
    let shown = p.new_in(dir, &name)?;
    ops::allowed_at(&shown).map_err(bad)?;
    let exists = || crate::editors::conflict("exists", format!("\"{name}\" already exists here."));
    if ops::taken(&shown) {
        return Err(exists());
    }
    let folder = shown.parent().map(Path::to_path_buf).ok_or_else(api::gone)?;
    let fresh = crate::sealed::target(&shown).map_err(bad)?;
    let (mut kept, kept_len);
    let (from, most): (&mut dyn Read, u64) = match body {
        Some(body) => (body, MOST),
        None => {
            (kept, kept_len) = content(&d)?;
            (&mut kept, kept_len)
        }
    };
    // Room. A draft in the same home gives back what it held.
    let freed = if d.base.as_ref() == Some(&p.base) { content(&d).map(|(_, n)| n).unwrap_or(0) } else { 0 };
    let room = api::room_left(app, &p)?;
    let limit_here = room.map(|(left, _)| left.saturating_add(freed).min(most)).unwrap_or(most);
    let mut incoming = Incoming { path: folder.join(format!("{SAVING_PREFIX}{}", crate::accounts::new_id(""))), done: false };
    let mut file = crate::sealed::create(&incoming.path, &fresh).map_err(|e| problem(500, &format!("The file couldn't be written here: {e}")))?;
    let mut marked = Marked(from, Default::default());
    let n = std::io::copy(&mut (&mut marked).take(limit_here.saturating_add(1)), &mut file).map_err(|_| bad("The file didn't arrive whole. Nothing was changed."))?;
    let mark = marked.mark();
    if n > limit_here {
        return Err(match room {
            Some((left, limit)) if left.saturating_add(freed) < MOST => api::no_room(&p, left, limit),
            _ => problem(413, &format!("That file is too big to save here: at most {}.", model::human_size(MOST))),
        });
    }
    file.finish_kept().map_err(|e| problem(500, &format!("The file couldn't be written here: {e}")))?;
    {
        let _one = SAVING.lock().unwrap_or_else(|e| e.into_inner());
        if ops::taken(&shown) || !put_new(&mut incoming, &fresh)? {
            return Err(exists());
        }
    }
    drop(incoming);
    let md = std::fs::metadata(&fresh).map_err(|_| problem(500, "The file was saved but can't be read back."))?;
    crate::room::came_in(&p.base, md.len());
    let made = {
        let virt = p.virt(&model::shown_path(&fresh));
        let root = if p.root.kind == RootKind::Home { format!("home-{}", user.id) } else { p.root.id.clone() };
        DraftSaved { root, path: virt.to_string_lossy().to_string(), name, stamp: stamp_of(&md), other: false }
    };
    // (The draft holds nothing now; what it became is remembered for a while.)
    {
        let _one = RECORD.lock().unwrap_or_else(|e| e.into_inner());
        // (The draft isn't what this tab saw any more: another tab kept newer work in it, which stays.)
        if !stamp.is_empty() && read_meta(&d.dir).is_some_and(|m| m.stamp != stamp) {
            drop(_one);
            return Ok(DraftSaved { other: true, ..made });
        }
        let saved = Saved { file: made.clone(), root: root.into(), dir: dir.into(), typed: typed.into(), mark };
        let meta = Meta { touched: model::now(), saved: Some(saved), peek: String::new(), ..d.meta.clone() };
        let _ = std::fs::remove_file(d.dir.join(CONTENT));
        if write_meta(&d.dir, &meta).is_err() {
            let _ = std::fs::remove_dir_all(&d.dir);
        }
        if let Some(base) = &d.base {
            crate::room::changed(base);
        }
    }
    crate::authors::made(&p.base, user, &fresh);
    crate::log::saved_in_editor(user, &crate::log::shown_place(&p.root), &made.path, "as a new file");
    app.hub.changed(&app.accounts.lock().unwrap(), &[folder], None, page);
    Ok(made)
}

/// `/api/draft/…`.
pub fn route(mut req: Request, app: &App, user: &User, route: &str, post: bool) {
    let q = |name: &str| http::query(&req, name).unwrap_or_default();
    let (id, ext, root, dir, name, with_body) = (q("id"), q("ext"), q("root"), q("dir"), q("name"), q("body") == "1");
    let page = http::page_of(&req);
    let (stamp, untouched) = (q("stamp"), q("untouched") == "1");
    let answer: Result<_, Answer> = match (route, post) {
        ("draft/new", true) => new(app, user, &ext, &root, &dir).map(|d| json(&d)),
        ("draft/list", false) => Ok(json(&list(app, user))),
        ("draft/info", false) => where_to(app, user, &id).map(|w| json(&w)),
        ("draft/file", false) => {
            match find(app, user, &id).and_then(|d| content(&d).map(|c| (d.meta.stamp.clone(), c))) {
                Ok((stamp, (f, len))) => {
                    let headers = vec![header("Content-Type", "application/octet-stream"), header("Cache-Control", "no-store"), header("X-Fileflop-Stamp", &stamp)];
                    return http::respond(req, tiny_http::Response::new(200.into(), headers, f, usize::try_from(len).ok(), None));
                }
                Err(a) => return http::respond(req, a),
            }
        }
        ("draft/put", true) => put(app, user, &id, &stamp, req.as_reader()).map(|d| json(&d)),
        ("draft/drop", true) => drop_it(app, user, &id, untouched).map(|went| json(&went)),
        ("draft/save", true) => {
            let body: Option<&mut dyn Read> = if with_body { Some(req.as_reader()) } else { None };
            save(app, user, &id, &stamp, &root, &dir, &name, body, &page).map(|s| json(&s))
        }
        _ => Err(problem(404, "Not found.")),
    };
    match answer {
        Ok(a) | Err(a) => http::respond(req, a),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use crate::tests::ask;
    use fileflop_shared::api::{DraftItem, DraftWhere, CHANGE_HEADER};

    /// From the whole-server test, signed in as the admin and as a member: a new file is its owner's alone,
    /// shows in no list while it is a draft, and becomes a file that never takes another's place.
    pub(crate) fn drafts_hold(port: u16, home: &str, session: &str, member: &str) {
        let mine = [("Cookie", session), (CHANGE_HEADER, "drafts-page")];
        let theirs = [("Cookie", member), (CHANGE_HEADER, "drafts-page")];
        let get = |who: &[(&str, &str)], path: &str| {
            let (status, _, body) = ask(port, "GET", path, who, b"");
            (status, body)
        };
        let post = |who: &[(&str, &str)], path: &str, body: &[u8]| {
            let (status, _, body) = ask(port, "POST", path, who, body);
            (status, body)
        };
        let listed = |who: &[(&str, &str)]| serde_json::from_slice::<Vec<DraftItem>>(&get(who, "/api/draft/list").1).unwrap();
        let new = |ext: &str, dir: &str| {
            let (status, body) = post(&mine, &format!("/api/draft/new?ext={ext}&root={home}&dir={dir}"), b"");
            assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
            serde_json::from_slice::<DraftItem>(&body).unwrap().id
        };
        assert_eq!(post(&mine, &format!("/api/draft/new?ext=exe&root={home}&dir=/"), b"").0, 400, "only the kinds of New");
        let id = new("txt", "/no-such-folder");
        assert!(listed(&mine).is_empty(), "nothing done in it: not listed");
        assert_eq!(post(&mine, &format!("/api/draft/put?id={id}"), b"made up words").0, 200);
        assert_eq!(listed(&mine).len(), 1);
        assert_eq!(get(&mine, &format!("/api/draft/file?id={id}")), (200, b"made up words".to_vec()));
        let w: DraftWhere = serde_json::from_slice(&get(&mine, &format!("/api/draft/info?id={id}")).1).unwrap();
        assert!(w.changed && w.moved && w.dir == "/", "a folder that isn't there: the top instead");
        // Another person: as if it weren't there, by every way in. Signed out: not at all.
        assert!(listed(&theirs).is_empty());
        for path in [format!("/api/draft/info?id={id}"), format!("/api/draft/file?id={id}")] {
            assert_eq!(get(&theirs, &path).0, 404, "{path}");
            assert_eq!(get(&[], &path).0, 401, "{path}");
        }
        for path in [format!("/api/draft/put?id={id}"), format!("/api/draft/drop?id={id}"), format!("/api/draft/save?id={id}&root={home}&dir=/&name=taken-over")] {
            assert_eq!(post(&theirs, &path, b"x").0, 404, "{path}");
        }
        assert_eq!(get(&mine, "/api/draft/file?id=..%2F..%2Fmeta").0, 404);
        let list = String::from_utf8(get(&mine, &format!("/api/list?root={home}&path=/&hidden=1")).1).unwrap();
        assert!(!list.contains(&id) && !list.contains(".fileflop"), "{list}");
        // A file now: with its kind's ending, and never over one that is there.
        let save = |name: &str, body: &str| post(&mine, &format!("/api/draft/save?id={id}&root={home}&dir=/&name={name}{body}"), b"newer words");
        assert_eq!(save("..", "").0, 400);
        assert_eq!(save("drafted-plan", "").0, 200);
        assert_eq!(get(&mine, &format!("/api/file?root={home}&path=/drafted-plan.txt&mode=raw")).1, b"made up words");
        assert!(listed(&mine).is_empty(), "the draft is gone");
        // Asked again (the answer got lost): the file it became. Anything else: it was saved, and says so.
        assert_eq!(save("drafted-plan", "").0, 200);
        assert_eq!(save("again", "").0, 410);
        assert_eq!(post(&mine, &format!("/api/draft/put?id={id}"), b"late").0, 410);
        let id = new("txt", "/");
        let save = |name: &str| post(&mine, &format!("/api/draft/save?id={id}&root={home}&dir=/&name={name}&body=1"), b"newer words");
        assert_eq!(save("drafted-plan").0, 409);
        assert_eq!(get(&mine, &format!("/api/file?root={home}&path=/drafted-plan.txt&mode=raw")).1, b"made up words", "nothing replaced");
        assert_eq!(save("drafted-other").0, 200);
        assert_eq!(get(&mine, &format!("/api/file?root={home}&path=/drafted-other.txt&mode=raw")).1, b"newer words", "what the editor had");
        // Two tabs: a keeping made from content that isn't there any more is refused, never written over it.
        let id = new("txt", "/");
        let stamp = serde_json::from_slice::<DraftWhere>(&get(&mine, &format!("/api/draft/info?id={id}")).1).unwrap().stamp;
        let (status, body) = post(&mine, &format!("/api/draft/put?id={id}&stamp={stamp}"), b"FFENC1\n\0 one tab");
        assert_eq!(status, 200);
        let next = serde_json::from_slice::<DraftItem>(&body).unwrap();
        assert!(next.stamp != stamp && next.peek.ends_with("one tab"), "{next:?}");
        assert_eq!(post(&mine, &format!("/api/draft/put?id={id}&stamp={stamp}"), b"other tab").0, 409);
        assert_eq!(get(&mine, &format!("/api/draft/file?id={id}")).1, b"FFENC1\n\0 one tab");
        // A save from a tab that saw older content: the file is made, and the newer work stays a draft.
        let (status, body) = post(&mine, &format!("/api/draft/save?id={id}&root={home}&dir=/&name=older-tab&body=1&stamp={stamp}"), b"older work");
        assert_eq!(status, 200);
        assert!(serde_json::from_slice::<fileflop_shared::api::DraftSaved>(&body).unwrap().other);
        assert_eq!(get(&mine, &format!("/api/file?root={home}&path=/older-tab.txt&mode=raw")).1, b"older work");
        assert_eq!(get(&mine, &format!("/api/draft/file?id={id}")).1, b"FFENC1\n\0 one tab", "the newer work is still there");
        // A tab that goes doesn't take with it what was ever kept.
        assert_eq!(post(&mine, &format!("/api/draft/drop?id={id}&untouched=1"), b""), (200, b"false".to_vec()));
        assert_eq!(listed(&mine).len(), 1);
        assert_eq!(post(&mine, &format!("/api/draft/save?id={id}&root={home}&dir=/&name={}", "n".repeat(260)), b"").0, 400);
        assert_eq!(post(&mine, &format!("/api/draft/drop?id={id}"), b""), (200, b"true".to_vec()));
        let id = new("docx", "/");
        assert_eq!(post(&mine, &format!("/api/draft/drop?id={id}&untouched=1"), b""), (200, b"true".to_vec()));
        let id = new("docx", "/");
        assert_eq!(post(&mine, &format!("/api/draft/drop?id={id}"), b"").0, 200);
        assert_eq!(get(&mine, &format!("/api/draft/file?id={id}")).0, 404);
    }
}
