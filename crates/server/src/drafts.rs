//! New files that aren't saved yet. A click on "New → Document" makes a draft and opens it in its editor; the
//! work is kept here while the person goes on, and becomes an ordinary file when they choose a name and a
//! place. A draft is nobody's but its owner's: it lies in Fileflop's own folder in their home (so it counts
//! against their room, and no list, search, share, trash or agent tool ever sees it), or for someone without
//! own files in the data folder; it is named by a random number, and only looked for among the asker's own.

use std::io::Read;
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
    /// The content is sealed as Fileflop's own files are.
    sealed: bool,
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
    let at = d.dir.join(CONTENT);
    if d.meta.sealed {
        let (f, len) = crate::sealed::own_open(&at).map_err(|e| problem(409, e.sentence()))?;
        Ok((f, len))
    } else {
        let f = std::fs::File::open(&at).map_err(|_| gone())?;
        let len = f.metadata().map_err(|_| gone())?.len();
        Ok((AnyFile::Plain(f), len))
    }
}

/// Writes what comes from `from` as the draft's content: whole or not at all. `most`: refused beyond that.
fn write_content(dir: &Path, from: &mut dyn Read, most: u64) -> Result<(u64, bool), Option<Answer>> {
    let fail = |e: String| Some(problem(500, &format!("The unsaved file couldn't be kept: {e}")));
    let mut incoming = Incoming { path: dir.join(format!("{SAVING_PREFIX}{}", crate::accounts::new_id(""))), done: false };
    let (mut file, sealed) = crate::sealed::own_create(&incoming.path).map_err(fail)?;
    let n = std::io::copy(&mut from.take(most.saturating_add(1)), &mut file).map_err(|_| Some(bad("The file didn't arrive whole. Nothing was changed.")))?;
    if n > most {
        return Err(None);
    }
    file.finish_kept().map_err(|e| fail(e.to_string()))?;
    std::fs::rename(&incoming.path, dir.join(CONTENT)).map_err(|e| fail(e.to_string()))?;
    incoming.done = true;
    Ok((n, sealed))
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
    let (size, sealed) = write_content(&at, &mut blank.as_slice(), MOST).map_err(|e| e.unwrap_or_else(gone))?;
    let meta = Meta { ext: ext.into(), root: root.into(), dir: dir.into(), touched: model::now(), changed: false, sealed };
    write_meta(&at, &meta)?;
    Ok(DraftItem { id, ext: meta.ext, changed_at: meta.touched, size })
}

/// The drafts with work in them, the latest first; what is too old goes on the way.
fn list(app: &App, user: &User) -> Vec<DraftItem> {
    let now = model::now();
    let mut out = Vec::new();
    for (top, home) in folders(app, user) {
        let Ok(rd) = std::fs::read_dir(&top) else { continue };
        for item in rd.flatten() {
            let id = item.file_name().to_string_lossy().to_string();
            if !valid_id(&id) {
                continue;
            }
            let dir = item.path();
            let Some(meta) = read_meta(&dir) else { continue };
            if now.saturating_sub(meta.touched) > KEPT {
                if std::fs::remove_dir_all(&dir).is_ok() {
                    if let Some(p) = &home {
                        crate::room::changed(&p.base);
                    }
                }
                continue;
            }
            if !meta.changed {
                continue;
            }
            let d = Draft { dir, base: None, meta };
            let size = content(&d).map(|(_, n)| n).unwrap_or(0);
            out.push(DraftItem { id, ext: d.meta.ext, changed_at: d.meta.touched, size });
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
    Ok(DraftWhere {
        id: id.into(),
        ext: d.meta.ext,
        root,
        dir,
        moved: !there,
        places,
        may_save: may,
        why,
        editor,
        editor_name,
        prefix,
        author: user.shown_name().to_string(),
        lang: lang_of(app, user),
    })
}

/// The language this person's pages are shown in.
fn lang_of(app: &App, user: &User) -> String {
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

/// Keeps the work: `from` is the whole file as it is now.
fn put(app: &App, user: &User, id: &str, from: &mut dyn Read) -> Result<DraftItem, Answer> {
    need(api::rights(app, user).upload, api::NO_UPLOAD)?;
    let d = find(app, user, id)?;
    let old = content(&d).map(|(_, n)| n).unwrap_or(0);
    // Room: the new content in place of the old. (Nothing to count against in the data folder.)
    let home = d.base.as_ref().and_then(|_| place(app, user, &format!("home-{}", user.id)).ok());
    let room = match &home {
        Some(p) => api::room_left(app, p)?,
        None => None,
    };
    let most = room.map(|(left, _)| left.saturating_add(old).min(MOST)).unwrap_or(MOST);
    let (size, sealed) = write_content(&d.dir, from, most).map_err(|e| {
        e.unwrap_or_else(|| match (room, &home) {
            (Some((left, limit)), Some(p)) if most < MOST => api::no_room(p, left, limit),
            _ => problem(413, &format!("That file is too big to save here: at most {}.", model::human_size(MOST))),
        })
    })?;
    if let Some(base) = &d.base {
        crate::room::came_in(base, size);
        crate::room::went_out(base, old);
    }
    let meta = Meta { touched: model::now(), changed: true, sealed, ..d.meta };
    write_meta(&d.dir, &meta)?;
    Ok(DraftItem { id: id.into(), ext: meta.ext, changed_at: meta.touched, size })
}

fn drop_it(app: &App, user: &User, id: &str) -> Result<(), Answer> {
    let d = find(app, user, id)?;
    std::fs::remove_dir_all(&d.dir).map_err(|e| problem(500, &format!("It couldn't be thrown away: {e}")))?;
    if let Some(base) = &d.base {
        crate::room::changed(base);
    }
    Ok(())
}

/// The draft as a file called `typed` in `dir` of `root`, never over anything; the draft is gone afterwards.
/// `body`: the content to save (what the editor has now) instead of what was last kept.
#[allow(clippy::too_many_arguments)]
fn save(app: &App, user: &User, id: &str, root: &str, dir: &str, typed: &str, body: Option<&mut dyn Read>, page: &str) -> Result<DraftSaved, Answer> {
    need(api::rights(app, user).upload, api::NO_UPLOAD)?;
    let d = find(app, user, id)?;
    let p = place(app, user, root)?;
    p.writable()?;
    // The name, as a new file's always was (`plan` gives `plan.docx`).
    let ending = format!(".{}", d.meta.ext);
    ops::valid_name(typed).map_err(bad)?;
    let name = fileflop_shared::api::new_file_name(typed, &ending);
    if typed.trim() == ending || name.eq_ignore_ascii_case(&ending) {
        return Err(bad("Give it a name first."));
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
    let n = std::io::copy(&mut from.take(limit_here.saturating_add(1)), &mut file).map_err(|_| bad("The file didn't arrive whole. Nothing was changed."))?;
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
    // (The file is there: a draft that can't be removed is only a leftover in the list.)
    if std::fs::remove_dir_all(&d.dir).is_ok() {
        if let Some(base) = &d.base {
            crate::room::changed(base);
        }
    }
    crate::authors::made(&p.base, user, &fresh);
    let virt = p.virt(&model::shown_path(&fresh));
    crate::log::saved_in_editor(user, &crate::log::shown_place(&p.root), &virt.to_string_lossy(), "as a new file");
    app.hub.changed(&app.accounts.lock().unwrap(), &[folder], None, page);
    let root = if p.root.kind == RootKind::Home { format!("home-{}", user.id) } else { p.root.id.clone() };
    Ok(DraftSaved { root, path: virt.to_string_lossy().to_string(), name, stamp: stamp_of(&md) })
}

/// `/api/draft/…`.
pub fn route(mut req: Request, app: &App, user: &User, route: &str, post: bool) {
    let q = |name: &str| http::query(&req, name).unwrap_or_default();
    let (id, ext, root, dir, name, with_body) = (q("id"), q("ext"), q("root"), q("dir"), q("name"), q("body") == "1");
    let page = http::page_of(&req);
    let answer: Result<_, Answer> = match (route, post) {
        ("draft/new", true) => new(app, user, &ext, &root, &dir).map(|d| json(&d)),
        ("draft/list", false) => Ok(json(&list(app, user))),
        ("draft/info", false) => where_to(app, user, &id).map(|w| json(&w)),
        ("draft/file", false) => {
            match find(app, user, &id).and_then(|d| content(&d)) {
                Ok((f, len)) => return crate::parts::send(req, f, len, None, vec![header("Content-Type", "application/octet-stream"), header("Cache-Control", "no-store")]),
                Err(a) => return http::respond(req, a),
            }
        }
        ("draft/put", true) => put(app, user, &id, req.as_reader()).map(|d| json(&d)),
        ("draft/drop", true) => drop_it(app, user, &id).map(|()| json(&true)),
        ("draft/save", true) => {
            let body: Option<&mut dyn Read> = if with_body { Some(req.as_reader()) } else { None };
            save(app, user, &id, &root, &dir, &name, body, &page).map(|s| json(&s))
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
        assert!(w.moved && w.dir == "/", "a folder that isn't there: the top instead");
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
        assert_eq!(save("again", "").0, 404);
        let id = new("txt", "/");
        let save = |name: &str| post(&mine, &format!("/api/draft/save?id={id}&root={home}&dir=/&name={name}&body=1"), b"newer words");
        assert_eq!(save("drafted-plan").0, 409);
        assert_eq!(get(&mine, &format!("/api/file?root={home}&path=/drafted-plan.txt&mode=raw")).1, b"made up words", "nothing replaced");
        assert_eq!(save("drafted-other").0, 200);
        assert_eq!(get(&mine, &format!("/api/file?root={home}&path=/drafted-other.txt&mode=raw")).1, b"newer words", "what the editor had");
        let id = new("docx", "/");
        assert_eq!(post(&mine, &format!("/api/draft/drop?id={id}"), b"").0, 200);
        assert_eq!(get(&mine, &format!("/api/draft/file?id={id}")).0, 404);
    }
}
