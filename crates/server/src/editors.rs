//! "Edit in …" (plan 002): files opened in a web editor that Fileflop serves, inside the framing page `/edit`,
//! and saved back here.
//!
//! - Where an editor's files are (plan 026): `<data>/editors/<folder>/` when its `index.html` is there (an
//!   admin's own build wins), otherwise the image's folder `FILEFLOP_EDITORS/<folder>/` (the four editors come
//!   with the image, read-only). All of one editor's files come from that one place.
//! - `/editors/<folder>/…`: the editor's own files, for signed-in people only. Only folders of the table
//!   (`editor_names.rs`), only plain names (no `..`, no escapes, no hidden names), only regular files really
//!   inside that folder after links are followed. They are the only thing that may be framed, and only by
//!   Fileflop (`frame-ancestors 'self'`), with a policy that lets an editor reach nothing but its own folder.
//!   That policy narrows mistakes, not intent: the editor runs on Fileflop's own address (its bridge needs it),
//!   so it is as trusted as Fileflop itself. Only the owner's own builds belong there, put there by the admin.
//!   A big file may be there only packed (`<file>.br`, made when the image was built): a browser that doesn't
//!   take brotli gets it unpacked while it is sent.
//! - Switched off on the Features page: `/edit`, `/editors/` and `/api/edit…` are refused.
//! - `/edit?root=<place>&path=<file>`: the framing page (`crates/server/edit/`), hand-written, with a strict
//!   policy of its own. It asks `GET /api/edit` what to open, loads the editor in a frame, hands it the file
//!   and takes its saves to `POST /api/edit/save`.
//! - Saving: a file of its own beside the file, under a name nobody sees (`model::SAVING_PREFIX`), then renamed
//!   over it, so a failed save never leaves half a file; refused when the file changed since it was opened
//!   (the page then asks). Look-only places keep a copy in the person's home instead.

use crate::accounts::User;
use crate::api::{self, need, place, room_left, Place};
use crate::http::{self, json, problem, App};
use crate::model;
use crate::ops;
use crate::share::header;
use crate::store;
use fileflop_shared::api::{EditorFrom, EditorInfo};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tiny_http::{Request, Response};

/// The fifteen themes' colours, from the page's own table (one source for both).
#[path = "../../web/src/themes.rs"]
#[allow(dead_code)]
mod themes;

/// An editor: its folder under `<data>/editors`, its name on screen, the prefix of its messages, the endings
/// it opens.
pub struct Editor {
    pub folder: &'static str,
    pub name: &'static str,
    pub prefix: &'static str,
    pub endings: &'static [&'static str],
}

/// A stand-in that speaks the same messages (`crates/server/tests/editor/`), for trying all of this without
/// a real editor. Only in builds for working on Fileflop (tests, `cargo build`, pictures); the image doesn't
/// know it.
#[cfg(any(test, debug_assertions))]
const STAND_IN: &[Editor] = &[Editor { folder: "samplecraft", name: "Samplecraft", prefix: "samplecraft", endings: &["txt"] }];
#[cfg(not(any(test, debug_assertions)))]
const STAND_IN: &[Editor] = &[];

/// A save is at most this big.
const MOST_SAVE: u64 = 1 << 30;
/// The folder of the person's home that copies saved from look-only places go to.
const COPIES: &str = "Edited copies";
/// Looking and renaming of saves happen one at a time, so two tabs saving the same file can't both win.
pub(crate) static SAVING: Mutex<()> = Mutex::new(());

fn all() -> impl Iterator<Item = &'static Editor> {
    crate::editor_names::EDITORS.iter().chain(STAND_IN.iter())
}

/// The editor a file is opened in: by its ending, only when that editor's files are there, and LibreOffice
/// when the file is made into another kind for it first (`endings::Handed::Made`, plan 054).
fn for_name(name: &str, libreoffice: bool) -> Option<&'static Editor> {
    let ext = model::ext_of(name);
    if !libreoffice && fileflop_shared::endings::of_ext(&ext).needs_libreoffice() {
        return None;
    }
    all().find(|e| e.endings.contains(&ext.as_str()) && found(e))
}

/// The editor files of this ending belong to, whether or not it is here (for its command-line program: plan 061).
pub(crate) fn by_ending(ext: &str) -> Option<&'static Editor> {
    all().find(|e| e.endings.contains(&ext))
}

/// The editor's files are there (its `index.html`, really inside its folder), in one of the two places.
fn found(e: &Editor) -> bool {
    home_of(e).is_some()
}

/// The editors for the page: the table's always (the control panel says which are missing), the stand-in
/// only when it is there. Without LibreOffice (`libreoffice`: there and allowed) an ending that must be made
/// into another kind first isn't listed.
pub fn infos(libreoffice: bool) -> Vec<EditorInfo> {
    all()
        .map(|e| {
            let from = home_of(e).map(|(from, _)| from).unwrap_or(EditorFrom::Missing);
            let endings = e.endings.iter().filter(|x| libreoffice || !fileflop_shared::endings::of_ext(x).needs_libreoffice()).map(|x| x.to_string()).collect();
            EditorInfo { folder: e.folder.into(), name: e.name.into(), endings, found: from != EditorFrom::Missing, from }
        })
        .filter(|i| i.found || crate::editor_names::EDITORS.iter().any(|e| e.folder == i.folder))
        .collect()
}

// ───────────────────────── the editors' own files ─────────────────────────

/// The editor and the file inside its folder that an address names. Only plain names: letters, digits,
/// `.`, `_` and `-`, none starting with a dot, so no `..`, no escapes (`%2e`), no `\` and nothing hidden.
fn editor_file(raw: &str) -> Option<(&'static Editor, PathBuf)> {
    let rest = raw.strip_prefix("/editors/")?;
    let (folder, file) = rest.split_once('/')?;
    let editor = all().find(|e| e.folder == folder)?;
    let file = if file.is_empty() || file.ends_with('/') { format!("{file}index.html") } else { file.to_string() };
    let mut rel = PathBuf::new();
    for part in file.split('/') {
        if part.is_empty() || part.starts_with('.') || !part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')) {
            return None;
        }
        rel.push(part);
    }
    Some((editor, rel))
}

/// The places an editor may be, in order: the admin's own builds, then the image's.
fn places() -> Vec<(EditorFrom, PathBuf)> {
    let mut out = vec![(EditorFrom::Own, store::editors_dir())];
    out.extend(store::image_editors_dir().map(|d| (EditorFrom::Image, d)));
    out
}

/// The editor's folder in `top`, after links are followed: a folder that is a link to somewhere else is refused.
fn folder_in(top: &Path, e: &Editor) -> Option<PathBuf> {
    let top = top.canonicalize().ok()?;
    let base = top.join(e.folder).canonicalize().ok()?;
    (base == top.join(e.folder)).then_some(base)
}

/// Where an editor's files are: the first place whose folder for it holds an `index.html`.
fn home_of(e: &Editor) -> Option<(EditorFrom, PathBuf)> {
    places().into_iter().find_map(|(from, top)| {
        let base = folder_in(&top, e)?;
        inside(&base, Path::new("index.html")).map(|_| (from, base))
    })
}

/// The real file `rel` inside `base` after links are followed, and a regular file.
fn inside(base: &Path, rel: &Path) -> Option<(PathBuf, std::fs::Metadata)> {
    let real = base.join(rel).canonicalize().ok()?;
    if !real.starts_with(base) {
        return None;
    }
    let md = std::fs::metadata(&real).ok()?;
    md.is_file().then_some((real, md))
}

/// `rel` with `.<ext>` after its name (`a.wasm` → `a.wasm.br`).
fn with_ending(rel: &Path, ext: &str) -> PathBuf {
    let mut p = rel.as_os_str().to_os_string();
    p.push(format!(".{ext}"));
    PathBuf::from(p)
}

fn editor_type(name: &str) -> &'static str {
    match model::ext_of(name).as_str() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "wasm" => "application/wasm",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "txt" | "md" | "toml" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// A name with a content hash in it (`app-1a2b3c4d5e6f7a8b_bg.wasm`, as the editors' builds make them): it
/// never changes, so it may be kept for a year.
fn hashed(name: &str) -> bool {
    name.rsplit_once('-').is_some_and(|(_, tail)| {
        let hash: String = tail.chars().take_while(|c| *c != '_' && *c != '.').collect();
        hash.len() >= 16 && hash.chars().all(|c| c.is_ascii_hexdigit())
    })
}

/// The `'sha256-…'` of every script written into an HTML page (the editors' builds start the program from
/// one), so the policy can allow exactly those and no other.
fn inline_scripts(html: &str) -> Vec<String> {
    use base64::Engine;
    use sha2::Digest;
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = lower[from..].find("<script").map(|i| i + from) {
        let Some(open_end) = lower[at..].find('>').map(|i| i + at) else { break };
        let Some(close) = lower[open_end..].find("</script").map(|i| i + open_end) else { break };
        let tag = &lower[at..open_end];
        if !tag.contains(" src=") && !tag.contains("\tsrc=") && !tag.contains("\nsrc=") {
            let body = &html[open_end + 1..close];
            out.push(format!("'sha256-{}'", base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(body.as_bytes()))));
        }
        from = close;
    }
    out
}

/// The addresses this request may have come through, as `host[:port]`: what the browser asked for (`Host`),
/// what a proxy says it was asked for (`X-Forwarded-Host`), and the public address. Plain characters only.
fn hosts(app: &App, req: &Request) -> Vec<String> {
    let value = |name: &'static str| req.headers().iter().find(|h| h.field.equiv(name)).map(|h| h.value.as_str().to_string());
    let public = app.public_url.split_once("://").map(|(_, rest)| rest.split('/').next().unwrap_or("").to_string());
    let mut out: Vec<String> = Vec::new();
    for h in [value("Host"), value("X-Forwarded-Host").map(|v| v.split(',').next().unwrap_or("").trim().to_string()), public].into_iter().flatten() {
        let h = h.trim().to_ascii_lowercase();
        if !h.is_empty() && h.len() <= 255 && h.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']')) && !out.contains(&h) {
            out.push(h);
        }
    }
    out
}

/// The policy of an editor's files: scripts, styles, pictures, fonts, workers and every request only from the
/// editor's own folder (so not `/api`), WebAssembly allowed, the scripts of its page by their hashes, no frames
/// and no forms inside, and framed only by Fileflop.
fn editor_policy(app: &App, req: &Request, e: &Editor, scripts: &[String]) -> String {
    let scope: Vec<String> = hosts(app, req).iter().map(|h| format!("{h}/editors/{}/", e.folder)).collect();
    let scope = if scope.is_empty() { "'self'".to_string() } else { scope.join(" ") };
    let scripts: String = scripts.iter().map(|s| format!(" {s}")).collect();
    format!(
        "default-src 'none'; script-src {scope} 'wasm-unsafe-eval'{scripts}; style-src {scope} 'unsafe-inline'; img-src {scope} data: blob:; font-src {scope} data:; \
         connect-src {scope}; worker-src {scope}; media-src {scope} blob:; manifest-src {scope}; frame-src 'none'; object-src 'none'; base-uri 'none'; \
         form-action 'none'; frame-ancestors 'self'"
    )
}

pub(crate) fn stamp_of(md: &std::fs::Metadata) -> String {
    let nanos = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
    #[cfg(unix)]
    let ino = std::os::unix::fs::MetadataExt::ino(md);
    #[cfg(not(unix))]
    let ino = 0u64;
    format!("{}-{nanos}-{ino}", md.len())
}

/// The headers every answer here has; framing only by Fileflop.
fn editor_answer<R: Read>(r: Response<R>, policy: &str) -> Response<R> {
    r.with_header(header("X-Content-Type-Options", "nosniff"))
        .with_header(header("Referrer-Policy", "no-referrer"))
        .with_header(header("X-Frame-Options", "SAMEORIGIN"))
        .with_header(header("Content-Security-Policy", policy))
}

/// Answers `/editors/<folder>/…`.
pub fn serve(req: Request, app: &App) {
    let raw = req.url().split('?').next().unwrap_or("").to_string();
    let none = "default-src 'none'; frame-ancestors 'self'";
    if http::signed_in(app, &req).is_none() {
        let _ = req.respond(editor_answer(problem(401, "Please sign in to Fileflop first."), none));
        return;
    }
    if let Err(a) = crate::control::editing_on(app) {
        let _ = req.respond(editor_answer(a, none));
        return;
    }
    let Some((editor, rel)) = editor_file(&raw) else {
        let _ = req.respond(editor_answer(problem(404, "Not found."), none));
        return;
    };
    let Some((_, base)) = home_of(editor) else {
        let _ = req.respond(editor_answer(problem(404, "Not found."), none));
        return;
    };
    let name = rel.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let is_page = model::ext_of(&name) == "html";
    // The file, or else only its packed copy (never for a page: its scripts are read for the policy).
    let (real, md, only_packed) = match inside(&base, &rel) {
        Some((real, md)) => (real, md, false),
        None => match inside(&base, &with_ending(&rel, "br")).filter(|_| !is_page) {
            Some((real, md)) => (real, md, true),
            None => {
                let _ = req.respond(editor_answer(problem(404, "Not found."), none));
                return;
            }
        },
    };
    // (Made from the file that is there: the packed copy when it is the only one.)
    let tag = format!("\"{}\"", stamp_of(&md));
    let cache = if hashed(&name) { "private, max-age=31536000, immutable" } else { "no-cache" };
    let asked = |h: &'static str| req.headers().iter().find(|x| x.field.equiv(h)).map(|x| x.value.as_str().to_string()).unwrap_or_default();
    if is_page {
        // The page: read, so the policy can name its scripts.
        let Ok(html) = std::fs::read_to_string(&real) else {
            let _ = req.respond(editor_answer(problem(404, "Not found."), none));
            return;
        };
        let policy = editor_policy(app, &req, editor, &inline_scripts(&html));
        let r = Response::from_data(html.into_bytes())
            .with_header(header("Content-Type", "text/html; charset=utf-8"))
            .with_header(header("Cache-Control", "no-cache"))
            .with_header(header("Cross-Origin-Opener-Policy", "same-origin"));
        crate::door::send(req, editor_answer(r, &policy));
        return;
    }
    let policy = editor_policy(app, &req, editor, &[]);
    if asked("If-None-Match").split(',').any(|t| t.trim() == tag) {
        let r = Response::from_data(Vec::new()).with_status_code(304).with_header(header("ETag", &tag)).with_header(header("Cache-Control", cache));
        crate::door::send(req, editor_answer(r, &policy));
        return;
    }
    // A packed copy, when the browser takes it: one the admin put beside the file (`.br`, `.gz`), or else
    // the one Fileflop made itself and keeps in its cache folder. None there yet: it is made now, in the
    // background, and this answer goes out as the file is.
    let accepts = asked("Accept-Encoding").to_ascii_lowercase();
    let takes = |enc: &str| accepts.split(',').any(|a| a.trim().split(';').next().map(str::trim) == Some(enc));
    if only_packed {
        let Ok(file) = std::fs::File::open(&real) else {
            let _ = req.respond(editor_answer(problem(404, "Not found."), none));
            return;
        };
        let headers = [("Content-Type", editor_type(&name)), ("Cache-Control", cache), ("ETag", tag.as_str()), ("Vary", "Accept-Encoding")];
        if takes("br") {
            let mut r = Response::from_file(file);
            for (k, v) in headers.into_iter().chain([("Content-Encoding", "br")]) {
                r = r.with_header(header(k, v));
            }
            crate::door::send(req, editor_answer(r, &policy));
        } else {
            // Unpacked while it is sent, never read whole (a program is some hundred megabytes).
            let mut r = Response::new(200.into(), Vec::new(), brotli::Decompressor::new(file, 1 << 16), None, None);
            for (k, v) in headers {
                r = r.with_header(header(k, v));
            }
            crate::door::send(req, editor_answer(r, &policy));
        }
        return;
    }
    let packed = [("br", "br"), ("gzip", "gz")]
        .into_iter()
        .find_map(|(enc, ext)| takes(enc).then(|| inside(&base, &with_ending(&rel, ext)).map(|(f, _)| (enc, f))).flatten())
        .or_else(|| (takes("br") && worth_packing(&name, &md)).then(|| own_packed(editor, &rel, &real, &md).map(|f| ("br", f))).flatten());
    let (file_path, encoding) = match packed {
        Some((enc, f)) => (f, Some(enc)),
        None => (real, None),
    };
    let Ok(file) = std::fs::File::open(&file_path) else {
        let _ = req.respond(editor_answer(problem(404, "Not found."), none));
        return;
    };
    let mut r = Response::from_file(file).with_header(header("Content-Type", editor_type(&name))).with_header(header("Cache-Control", cache)).with_header(header("ETag", &tag)).with_header(header("Vary", "Accept-Encoding"));
    if let Some(enc) = encoding {
        r = r.with_header(header("Content-Encoding", enc));
    }
    crate::door::send(req, editor_answer(r, &policy));
}

// ───────────────────────── packed copies ─────────────────────────

/// Files worth packing: the kinds that shrink (an editor's program is some hundred megabytes and packs to
/// a quarter), and not the small ones.
fn worth_packing(name: &str, md: &std::fs::Metadata) -> bool {
    md.len() >= 64 * 1024 && matches!(model::ext_of(name).as_str(), "wasm" | "js" | "mjs" | "css" | "json" | "svg" | "txt" | "map" | "onnx" | "bin" | "traineddata")
}

/// Where Fileflop keeps its packed copies: its cache folder, never the editors' own folder.
fn packed_dir(e: &Editor) -> PathBuf {
    store::data_dir().join("cache").join("editors").join(e.folder)
}

/// The packed copy of one file as it is now (its size, time and number are in the name, so a new build of
/// the editor never gets an old copy).
fn packed_path(e: &Editor, rel: &Path, md: &std::fs::Metadata) -> PathBuf {
    let flat: String = rel.to_string_lossy().chars().map(|c| if c == '/' { '~' } else { c }).collect();
    packed_dir(e).join(format!("{flat}.{}.br", stamp_of(md)))
}

/// The files being packed right now, so each is packed once.
fn packing() -> &'static std::sync::Mutex<std::collections::HashSet<PathBuf>> {
    static NOW: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<PathBuf>>> = std::sync::OnceLock::new();
    NOW.get_or_init(Default::default)
}

/// Fileflop's own packed copy, when it is there. When it isn't, it is started in the background (one at a
/// time per file) and the answer is None: this request gets the file as it is.
fn own_packed(e: &'static Editor, rel: &Path, real: &Path, md: &std::fs::Metadata) -> Option<PathBuf> {
    let to = packed_path(e, rel, md);
    if to.is_file() {
        return Some(to);
    }
    if packing().lock().map(|mut now| now.insert(to.clone())).unwrap_or(false) {
        let (from, flat) = (real.to_path_buf(), packed_path(e, rel, md));
        std::thread::spawn(move || {
            if let Err(why) = pack(&from, &flat) {
                eprintln!("fileflop: an editor's file couldn't be packed ({why}); it is sent as it is.");
            }
            if let Ok(mut now) = packing().lock() {
                now.remove(&flat);
            }
        });
    }
    None
}

/// Packs `from` into `to` (brotli): written under another name first and renamed when whole, readable only
/// by Fileflop. Older copies of the same file are removed.
fn pack(from: &Path, to: &Path) -> Result<(), String> {
    let dir = to.parent().ok_or("no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    let name = to.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let part = dir.join(format!(".{name}.part"));
    let done = (|| -> std::io::Result<()> {
        let mut input = std::io::BufReader::new(std::fs::File::open(from)?);
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        let out = opts.open(&part)?;
        // (Quality 9 of 11: close to the smallest, in a fraction of the time. Window 2^22.)
        let mut w = brotli::CompressorWriter::new(std::io::BufWriter::new(out), 1 << 16, 9, 22);
        std::io::copy(&mut input, &mut w)?;
        std::io::Write::flush(&mut w)?;
        drop(w);
        std::fs::rename(&part, to)
    })();
    if let Err(e) = done {
        let _ = std::fs::remove_file(&part);
        return Err(e.to_string());
    }
    // Copies of earlier builds of this file: the same name before the stamp.
    if let Some(stem) = name.strip_suffix(".br").and_then(|n| n.rsplit_once('.')).map(|(s, _)| format!("{s}.")) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let other = entry.file_name().to_string_lossy().to_string();
            if other != name && other.starts_with(&stem) && other.ends_with(".br") && other[stem.len()..].trim_end_matches(".br").chars().all(|c| c.is_ascii_digit() || c == '-') {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    Ok(())
}

/// At the start: every editor that is there has its big files packed, so the first person to open one
/// doesn't wait for the whole of it. One file after another, in the background.
pub fn pack_all() {
    std::thread::spawn(|| {
        for e in all() {
            let Some((_, base)) = home_of(e) else { continue };
            let mut dirs = vec![base.clone()];
            while let Some(dir) = dirs.pop() {
                for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    let Ok(rel) = entry.path().strip_prefix(&base).map(Path::to_path_buf) else { continue };
                    if name.starts_with('.') {
                        continue;
                    }
                    match entry.file_type() {
                        Ok(t) if t.is_dir() => dirs.push(entry.path()),
                        Ok(t) if t.is_file() => {
                            let Some((real, md)) = inside(&base, &rel) else { continue };
                            let to = packed_path(e, &rel, &md);
                            // (A copy the admin put beside it is used as it is.)
                            let beside = real.with_file_name(format!("{name}.br")).is_file();
                            if worth_packing(&name, &md) && !beside && !to.is_file() && packing().lock().map(|mut now| now.insert(to.clone())).unwrap_or(false) {
                                if let Err(why) = pack(&real, &to) {
                                    eprintln!("fileflop: an editor's file couldn't be packed ({why}); it is sent as it is.");
                                }
                                if let Ok(mut now) = packing().lock() {
                                    now.remove(&to);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    });
}

// ───────────────────────── the framing page ─────────────────────────

const EDIT_HTML: &str = include_str!("../edit/edit.html");
const EDIT_JS: &str = include_str!("../edit/edit.js");
const EDIT_CSS: &str = include_str!("../edit/edit.css");
/// The framing page's policy: its own script and styles only, requests to Fileflop, a frame of Fileflop's
/// (the editor), never framed itself.
const EDIT_POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; frame-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// The framing page, its script and styles named with a mark of what is in them, so one kept from an older
/// version (by the browser, or a proxy such as Cloudflare) is never used with this page.
fn edit_html(app: &App) -> String {
    use sha2::Digest;
    let mut html = EDIT_HTML.to_string();
    // The tab icon as chosen, named in its address so a change shows at once (as the page does; tab_icon.rs).
    let looks = crate::control::looks(app);
    for address in ["/favicon.svg", "/favicon.ico"] {
        html = html.replace(&format!("\"{address}\""), &format!("\"{address}?v={}\"", looks.tab_icon_mark()));
    }
    // This Fileflop's own name and picture, as in the page's corner; its own logo in the theme's colours.
    let picture = match looks.picture {
        0 => "/edit/logo.png".to_string(),
        n => format!("/api/looks/picture?v={n}"),
    };
    html = html.replace("src=\"/logo.png\"", &format!("src=\"{picture}\""));
    let name = looks.name.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    html = html.replace("id=\"brand\">Fileflop<", &format!("id=\"brand\">{name}<")).replace("aria-label=\"Fileflop\"", &format!("aria-label=\"{name}\""));
    if looks.tab_icon == "logo" {
        // (The logo is a PNG at both addresses.)
        html = html.replace(r#"type="image/svg+xml""#, r#"type="image/png""#);
    }
    for (address, body) in [("/edit/edit.js", EDIT_JS), ("/edit/edit.css", EDIT_CSS)] {
        let mark: String = sha2::Sha256::digest(body).iter().take(8).map(|b| format!("{b:02x}")).collect();
        html = html.replace(&format!("\"{address}\""), &format!("\"{address}?v={mark}\""));
    }
    html
}

/// Answers `/edit` and its script and styles.
pub fn page(req: Request, app: &App, path: &str) {
    if let Err(a) = crate::control::editing_on(app) {
        return http::respond(req, a.with_header(header("Content-Security-Policy", EDIT_POLICY)));
    }
    if path == "/edit/logo.png" {
        let dark = req.url().ends_with("?dark=1");
        let tile = logo_tile(&chosen_theme(app, &req), dark).to_vec();
        let r = Response::from_data(tile).with_header(header("Content-Type", "image/png")).with_header(header("Cache-Control", "no-cache"));
        return http::respond(req, r);
    }
    let (body, kind, cache) = match path {
        "/edit" => (edit_html(app), "text/html; charset=utf-8", "no-cache"),
        "/edit/edit.js" => (EDIT_JS.to_string(), "text/javascript; charset=utf-8", "no-cache"),
        "/edit/edit.css" => (EDIT_CSS.to_string(), "text/css; charset=utf-8", "no-cache"),
        _ => (theme_css(app, &req), "text/css; charset=utf-8", "no-store"),
    };
    let r = Response::from_data(body.into_bytes())
        .with_header(header("Content-Type", kind))
        .with_header(header("Cache-Control", cache))
        .with_header(header("Content-Security-Policy", EDIT_POLICY))
        .with_header(header("Cross-Origin-Opener-Policy", "same-origin"));
    http::respond(req, r);
}

/// Colours of a theme as the framing page's variables.
struct Look {
    dark: bool,
    bg: [u8; 3],
    bar: [u8; 3],
    raised: [u8; 3],
    border: [u8; 3],
    text: [u8; 3],
    subtle: [u8; 3],
    faint: [u8; 3],
    accent: [u8; 3],
    button: [u8; 3],
    on_button: [u8; 3],
    danger: [u8; 3],
    good: [u8; 3],
    warn: [u8; 3],
}

impl Look {
    fn of(t: &themes::ThemeDef) -> Look {
        Look {
            dark: t.dark,
            bg: t.bg,
            bar: t.surface,
            raised: if t.dark { t.raised } else { t.sunken },
            border: t.border,
            text: t.text,
            subtle: t.text_secondary,
            faint: t.text_muted,
            accent: if t.dark { t.primary_light } else { t.primary },
            button: t.primary,
            on_button: t.on_primary,
            danger: t.error,
            good: t.success,
            warn: t.warning,
        }
    }

    /// Fileflop's own two looks (the page's `Pal::dark` and `Pal::light`).
    fn own(dark: bool) -> Look {
        if dark {
            Look { dark, bg: [15, 17, 23], bar: [25, 28, 38], raised: [32, 36, 48], border: [40, 44, 58], text: [232, 234, 240], subtle: [150, 158, 178], faint: [100, 108, 128], accent: [122, 134, 255], button: [122, 134, 255], on_button: [255, 255, 255], danger: [255, 107, 122], good: [52, 211, 170], warn: [255, 196, 72] }
        } else {
            Look { dark, bg: [247, 248, 252], bar: [255, 255, 255], raised: [255, 255, 255], border: [222, 226, 237], text: [27, 31, 42], subtle: [98, 106, 126], faint: [150, 157, 175], accent: [79, 70, 229], button: [79, 70, 229], on_button: [255, 255, 255], danger: [220, 53, 80], good: [14, 159, 120], warn: [240, 165, 20] }
        }
    }

    fn named(id: &str) -> Option<Look> {
        match id {
            "fileflop-night" => Some(Look::own(true)),
            "fileflop-day" => Some(Look::own(false)),
            _ => themes::THEMES.iter().find(|t| t.id == id).map(Look::of),
        }
    }

    fn css(&self) -> String {
        let c = |v: [u8; 3]| format!("#{:02x}{:02x}{:02x}", v[0], v[1], v[2]);
        format!(
            ":root{{color-scheme:{};--bg:{};--bar:{};--raised:{};--border:{};--text:{};--subtle:{};--faint:{};--accent:{};--button:{};--on-button:{};--danger:{};--good:{};--warn:{}}}",
            if self.dark { "dark" } else { "light" },
            c(self.bg),
            c(self.bar),
            c(self.raised),
            c(self.border),
            c(self.text),
            c(self.subtle),
            c(self.faint),
            c(self.accent),
            c(self.button),
            c(self.on_button),
            c(self.danger),
            c(self.good),
            c(self.warn)
        )
    }
}

/// The person's theme; the server's default one when theirs is "Like the system".
fn chosen_theme(app: &App, req: &Request) -> String {
    let mine = http::signed_in(app, req).map(|u| store::load_prefs(&u.id).theme).unwrap_or_default();
    if mine.is_empty() || mine == "auto" { app.settings.lock().unwrap().theme.clone() } else { mine }
}

/// Fileflop's logo in the colours of a theme, as the page has it (the web's brand.rs); "Like the system" (and
/// anything unknown) has Sand's, or Ember's for a browser that is dark.
fn logo_tile(theme: &str, dark: bool) -> &'static [u8] {
    macro_rules! tiles {
        ($($id:literal)*) => {
            match theme {
                $($id => include_bytes!(concat!("../../../assets/brand/", $id, "/app-icon-192.png")),)*
                _ if dark => include_bytes!("../../../assets/brand/ember/app-icon-192.png"),
                _ => include_bytes!("../../../assets/brand/sand/app-icon-192.png"),
            }
        };
    }
    tiles!("abyss" "dark" "dune" "ember" "evergreen" "fileflop-day" "fileflop-night" "graphite" "harbour" "indigo" "ink" "light" "moss" "porcelain" "sage" "sand" "stone")
}

/// The person's theme as the framing page's colours (the server's default theme when theirs is "Like the
/// system"); like the system (Sand or Ember), when neither chose one or nobody is signed in.
fn theme_css(app: &App, req: &Request) -> String {
    match Look::named(&chosen_theme(app, req)) {
        Some(look) => look.css(),
        None => {
            let light = Look::named("sand").unwrap_or_else(|| Look::own(false));
            let dark = Look::named("ember").unwrap_or_else(|| Look::own(true));
            format!("{}\n@media (prefers-color-scheme: dark){{{}}}", light.css(), dark.css())
        }
    }
}

// ───────────────────────── what to open, and saving ─────────────────────────

#[derive(serde::Serialize)]
struct EditInfo {
    /// The editor's folder (its address is `/editors/<folder>/`), name and message prefix.
    editor: String,
    editor_name: String,
    prefix: String,
    root: String,
    /// The file and its folder, as the page names them ("/Projects/plan.docx", "/Projects").
    path: String,
    dir: String,
    name: String,
    /// The place's name ("My files", a section).
    place: String,
    size: u64,
    /// The file as it is now; a save says which one it replaces.
    stamp: String,
    /// Saving over the file is allowed.
    may_save: bool,
    /// When it isn't: a copy can be kept in the home's "Edited copies" (None: nothing can be saved).
    copies: Option<String>,
    /// When nothing can be saved: why.
    why: String,
    /// The person, for notes and comments made in the editor.
    author: String,
    /// The name the editor is handed the file under (plan 054: "Talk.pptx" for "Talk.pptm", "Talk.odp" or "Talk.ppt");
    /// its saves of that name go beside the file, never over it.
    handed: String,
    /// The editor is handed a copy LibreOffice made (`GET /api/edit/made`), not the file itself.
    made: bool,
    /// A line to show once the file is open (what isn't kept), or empty.
    note: String,
    /// The person's language, for this page's own words and the editor's.
    lang: String,
    /// The line to show when the copy can't be made and the editor is handed the file as it is instead.
    as_is_note: String,
}

/// `GET /api/edit?root=&path=`: which editor opens this file, and what may be done with it.
pub fn info(req: Request, app: &App, user: &User) {
    let r = (|| {
        let root = http::query(&req, "root").unwrap_or_default();
        if root.starts_with(fileflop_shared::collections::ROOT_MARK) {
            return Err(problem(400, "Open it from the folder it is in."));
        }
        let p = place(app, user, &root)?;
        let real = p.find(&http::query(&req, "path").unwrap_or_default())?;
        let md = std::fs::metadata(&real).map_err(|_| problem(404, "That isn't there any more."))?;
        if !md.is_file() {
            return Err(problem(400, "Only files can be opened in an editor."));
        }
        let name = model::shown_name(&real);
        let editor = for_name(&name, app.helpers().soffice.is_some()).ok_or_else(|| problem(404, &format!("No editor for {} files is set up here. An admin can add one in the control panel, under Editors.", ending_words(&name))))?;
        let rights = api::rights(app, user);
        let may_save = p.root.writable && rights.upload;
        // (A copy goes into the person's own files: not for someone who has none now.)
        let has_home = app.accounts.lock().unwrap().has_home(user);
        let copies = (!p.root.writable && rights.upload && has_home).then(|| format!("{COPIES}, in My files"));
        let why = if may_save || copies.is_some() {
            String::new()
        } else if !p.root.writable && rights.upload {
            api::LOOK_ONLY.to_string()
        } else {
            api::NO_UPLOAD.to_string()
        };
        let path = p.virt(&real);
        let dir = path.parent().map(|d| d.to_string_lossy().to_string()).unwrap_or_else(|| "/".into());
        let libreoffice = app.helpers().soffice.is_some();
        let (handed, made, note) = (handed_name(&name, libreoffice), is_made(&name, libreoffice), handed_note(&name, libreoffice));
        Ok(EditInfo {
            editor: editor.folder.into(),
            editor_name: editor.name.into(),
            prefix: editor.prefix.into(),
            root: p.root.id.clone(),
            path: path.to_string_lossy().to_string(),
            dir,
            name,
            place: crate::log::shown_place(&p.root),
            size: md.len(),
            stamp: stamp_of(&md),
            may_save,
            copies,
            why,
            author: user.shown_name().to_string(),
            handed,
            made,
            note,
            lang: crate::drafts::lang_of(app, user),
            as_is_note: if made && is_remade(&fileflop_shared::endings::of(&model::shown_name(&real))) { AS_IS_NOTE.into() } else { String::new() },
        })
    })();
    match r {
        Ok(i) => http::respond(req, json(&i)),
        Err(a) => http::respond(req, a),
    }
}

/// `GET /api/edit/made?root=&path=`: the file made into the kind its editor reads, by LibreOffice (an `.odp`
/// or an old `.ppt` as a `.pptx`, plan 054; converted.rs), checked as `GET /api/edit` checks it. 503 while it is being made
/// (ask again), 422 with a plain sentence when it can't be.
pub fn made(req: Request, app: &App, user: &User) {
    use crate::converted::{State, To};
    let r = (|| {
        let root = http::query(&req, "root").unwrap_or_default();
        if root.starts_with(fileflop_shared::collections::ROOT_MARK) {
            return Err(problem(400, "Open it from the folder it is in."));
        }
        let p = place(app, user, &root)?;
        let real = p.find(&http::query(&req, "path").unwrap_or_default())?;
        let name = model::shown_name(&real);
        let soffice = app.helpers().soffice;
        if !is_made(&name, soffice.is_some()) || !real.is_file() || for_name(&name, soffice.is_some()).is_none() {
            return Err(problem(400, "This file is opened in its editor as it is."));
        }
        let remade = is_remade(&fileflop_shared::endings::of(&name));
        Ok((crate::converted::ask(&real, To::Pptx, soffice.as_deref(), crate::converted::ASK_WAIT), remade, real))
    })();
    match r {
        Ok((State::Ready(kept), ..)) => match crate::sealed::own_open(&kept) {
            Ok((f, len)) => {
                let mut headers = vec![header("Content-Type", "application/octet-stream"), header("Cache-Control", "private, no-cache")];
                if crate::converted::lost_a_picture(&kept) {
                    headers.push(header("X-Fileflop-Note", LOST_NOTE));
                }
                crate::parts::send(req, f, len, None, headers)
            }
            Err(_) => http::respond(req, problem(422, "The copy made for the editor can't be read. Download the original instead.")),
        },
        Ok((State::Making, ..)) => http::respond(req, problem(503, "The copy for the editor is being made. Try again in a moment.").with_header(header("Retry-After", "2"))),
        Ok((State::Failed(why), remade, real)) => {
            use crate::converted::OldSlides;
            let answer = match remade.then(|| crate::converted::old_slides(&real)) {
                Some(OldSlides::Locked) => problem(422, "This file is protected with a password, so it can't be opened here. Download it to open it."),
                // (DeckCraft reads it itself: the page hands it over as it is.)
                Some(OldSlides::Readable) => problem(422, crate::converted::why_text(why)).with_header(header("X-Fileflop-As-Is", "1")),
                _ => problem(422, crate::converted::why_text(why)),
            };
            http::respond(req, answer)
        }
        Err(a) => http::respond(req, a),
    }
}

/// The editor a new, unsaved file of this kind opens in: its folder, name and message prefix.
pub(crate) fn for_draft(ext: &str) -> Option<(String, String, String)> {
    for_name(&format!("new.{ext}"), false).map(|e| (e.folder.into(), e.name.into(), e.prefix.into()))
}

const AS_IS_NOTE: &str = "This is an old PowerPoint file, and no .pptx copy of it could be made. Saving writes a .deckcraft beside it; the original stays as it is. If slides are missing, the file is damaged.";

const LOST_NOTE: &str = "A picture couldn't be copied; it is still in the original.";

fn is_remade(ending: &fileflop_shared::endings::Ending) -> bool {
    matches!(ending.handed, fileflop_shared::endings::Handed::Remade(_))
}

/// The editor is handed a copy LibreOffice makes of this file.
fn is_made(name: &str, libreoffice: bool) -> bool {
    use fileflop_shared::endings::Handed;
    match fileflop_shared::endings::of(name).handed {
        Handed::Made(_) => true,
        Handed::Remade(_) => libreoffice,
        Handed::AsIs | Handed::Named(_) => false,
    }
}

/// The name an editor is handed a file under: its own, or with the ending the table says (plan 054).
fn handed_name(name: &str, libreoffice: bool) -> String {
    use fileflop_shared::endings::Handed;
    match fileflop_shared::endings::of(name).handed {
        Handed::AsIs => name.to_string(),
        Handed::Remade(_) if !libreoffice => name.to_string(),
        Handed::Named(to) | Handed::Made(to) | Handed::Remade(to) => format!("{}.{to}", name.rsplit_once('.').map(|(stem, _)| stem).unwrap_or(name)),
    }
}

/// What the person is told once a file handed under another name is open.
fn handed_note(name: &str, libreoffice: bool) -> String {
    use fileflop_shared::endings::Handed;
    match fileflop_shared::endings::of(name).handed {
        Handed::AsIs => String::new(),
        Handed::Named(_) => "Macros in this file don't run here and aren't kept in the copy you save.".into(),
        Handed::Remade(_) if !libreoffice => "This is an old PowerPoint file. Without LibreOffice, saving writes a .deckcraft beside it, not a .pptx; the original stays as it is. If slides are missing, the file is damaged.".into(),
        Handed::Made(to) | Handed::Remade(to) => format!("This is a copy made for this editor. Saving writes a .{to} beside the file; the original stays as it is."),
    }
}

fn ending_words(name: &str) -> String {
    let ext = model::ext_of(name);
    if ext.is_empty() {
        "these".into()
    } else {
        format!(".{ext}")
    }
}

#[derive(serde::Serialize)]
struct Saved {
    root: String,
    path: String,
    name: String,
    stamp: String,
    text: String,
}

/// Why a save wasn't done, for the page to ask what to do: the file `changed` or is `gone` since it was
/// opened, or a file of that name `exists`.
#[derive(serde::Serialize)]
struct Conflict {
    conflict: &'static str,
    text: String,
}

pub(crate) fn conflict(kind: &'static str, text: String) -> http::Answer {
    json(&Conflict { conflict: kind, text }).with_status_code(409)
}

/// How a save is written.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum How {
    /// Over the file that was opened, if it is still the one with this stamp.
    Save,
    /// Over it whatever happened to it; a copy of what was there goes to the trash.
    Overwrite,
    /// A new file; refused when the name is taken.
    New,
    /// A new file; what had the name goes to the trash first.
    Replace,
    /// A new file under a free name ("Plan (2).docx").
    Copy,
    /// A copy in the person's home, in "Edited copies" (from a look-only place).
    Keep,
}

fn how_of(s: &str) -> Option<How> {
    Some(match s {
        "save" => How::Save,
        "overwrite" => How::Overwrite,
        "new" => How::New,
        "replace" => How::Replace,
        "copy" => How::Copy,
        "keep" => How::Keep,
        _ => return None,
    })
}

/// A file being written, removed again unless it was put in its place.
pub(crate) struct Incoming {
    pub(crate) path: PathBuf,
    pub(crate) done: bool,
}

impl Drop for Incoming {
    fn drop(&mut self) {
        if !self.done {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// `POST /api/edit/save?root=&dir=&name=&how=&stamp=` with the file as the body.
pub fn save(mut req: Request, app: &App, user: &User) {
    let q = |name: &str| http::query(&req, name).unwrap_or_default();
    let (root, dir, name, how, stamp, editor) = (q("root"), q("dir"), q("name"), q("how"), q("stamp"), q("editor"));
    let page = http::page_of(&req);
    let r = (|| {
        let how = how_of(&how).ok_or_else(|| problem(400, "The page asked for a kind of save Fileflop doesn't know."))?;
        // (Nothing is saved from a collection, not even a copy: editors open files from their folder.)
        if root.starts_with(fileflop_shared::collections::ROOT_MARK) {
            return Err(problem(400, "Open it from the folder it is in."));
        }
        let editor = all().find(|e| e.folder == editor).ok_or_else(|| problem(400, "The page didn't say which editor this comes from."))?;
        let rights = api::rights(app, user);
        need(rights.upload, api::NO_UPLOAD)?;
        // A copy from a look-only place: into the person's own home, whatever place was named.
        let (p, dir) = if how == How::Keep {
            let home = place(app, user, &format!("home-{}", user.id))?;
            home.writable()?;
            let copies = home.folder.join(COPIES);
            if !copies.exists() {
                std::fs::create_dir(&copies).map_err(|e| problem(500, &format!("The folder \"{COPIES}\" couldn't be made: {e}")))?;
            }
            let copies = crate::share::inside(&home.folder, &copies).filter(|d| d.is_dir()).ok_or_else(|| problem(400, &format!("\"{COPIES}\" in your files is not a folder.")))?;
            (home, copies)
        } else {
            let p = place(app, user, &root)?;
            p.writable()?;
            let dir = p.find(&dir)?;
            if !dir.is_dir() {
                return Err(problem(404, "The folder of this file isn't there any more."));
            }
            (p, dir)
        };
        ops::valid_name(&name).map_err(|e| problem(400, &e))?;
        let name = name.trim().to_string();
        // Where a new file of that name is written (with the ending where files are encrypted), and what is
        // there now under that name, of either kind (never through a link: the page names real files).
        let fresh = crate::sealed::target(&dir.join(&name)).map_err(|e| problem(400, &e))?;
        let target = model::stored_of(&dir.join(&name));
        let there = std::fs::symlink_metadata(&target).ok();
        if there.as_ref().is_some_and(|m| m.file_type().is_symlink() || m.is_dir()) {
            return Err(problem(400, &format!("\"{name}\" here is a folder or a link, not a file. Save it under another name.")));
        }
        check(how, there.as_ref(), &stamp, &name)?;
        // Room: a save over the file frees what the old one held; everything else adds.
        let freed = if how == How::Save { there.as_ref().map(|m| m.len()).unwrap_or(0) } else { 0 };
        let room = room_left(app, &p)?;
        let most = match room {
            Some((left, _)) => (left + freed).min(MOST_SAVE),
            None => MOST_SAVE,
        };
        if req.body_length().is_some_and(|n| n as u64 > most) {
            return Err(too_big(&p, room, freed));
        }
        let mut incoming = Incoming { path: dir.join(format!("{}{}", model::SAVING_PREFIX, crate::accounts::new_id(""))), done: false };
        // (Sealed as it arrives where files are encrypted.)
        let mut file = crate::sealed::create(&incoming.path, &fresh).map_err(|e| problem(500, &format!("The file couldn't be written here: {e}")))?;
        let n = std::io::copy(&mut req.as_reader().take(most + 1), &mut file).map_err(|_| problem(400, "The file didn't arrive whole. Nothing was changed."))?;
        if n > most {
            return Err(too_big(&p, room, freed));
        }
        file.finish_kept().map_err(|e| problem(500, &format!("The file couldn't be written here: {e}")))?;
        // Looked at again and put in place, one save at a time.
        let _one = SAVING.lock().unwrap_or_else(|e| e.into_inner());
        let there = std::fs::symlink_metadata(&target).ok();
        check(how, there.as_ref(), &stamp, &name)?;
        let made = match how {
            // (Over the file of that name: when it was of the other kind, that one goes, so the name is there once.)
            How::Save => {
                std::fs::rename(&incoming.path, &fresh).map_err(|e| problem(500, &format!("The file couldn't be saved: {e}")))?;
                crate::sealed::settle(&fresh);
                fresh.clone()
            }
            How::Overwrite => {
                if there.is_some() {
                    ops::trash_copy_noted(&p.base, &target).map_err(|e| problem(500, &format!("The old file couldn't be put in the trash, so nothing was changed: {e}")))?;
                }
                std::fs::rename(&incoming.path, &fresh).map_err(|e| problem(500, &format!("The file couldn't be saved: {e}")))?;
                crate::sealed::settle(&fresh);
                fresh.clone()
            }
            How::New => {
                if !put_new(&mut incoming, &fresh)? {
                    return Err(conflict("exists", format!("\"{name}\" already exists here.")));
                }
                fresh.clone()
            }
            How::Replace => {
                if there.is_some() {
                    let mut follow = crate::sharing::Follow::default();
                    follow.owner = p.root.owner.clone();
                    let rel = p.noted(&target);
                    let mut why = String::new();
                    let trashed = ops::trash_all(&p.base, std::slice::from_ref(&target), |_, r| why = r.err().unwrap_or_default()).map_err(|e| e.to_string());
                    if let Some(e) = trashed.err().or_else(|| (!why.is_empty()).then_some(why)) {
                        return Err(problem(500, &format!("The old \"{name}\" couldn't be put in the trash, so nothing was changed: {e}")));
                    }
                    follow.removed.push(rel);
                    crate::sharing::follow(app, user, follow);
                }
                if !put_new(&mut incoming, &fresh)? {
                    return Err(conflict("exists", format!("\"{name}\" already exists here.")));
                }
                fresh.clone()
            }
            How::Copy | How::Keep => {
                let mut made = None;
                for _ in 0..1000 {
                    let free = crate::sealed::target(&ops::free_path(&dir, &name)).map_err(|e| problem(400, &e))?;
                    if put_new(&mut incoming, &free)? {
                        made = Some(free);
                        break;
                    }
                }
                made.ok_or_else(|| problem(500, "No free name was found for the copy."))?
            }
        };
        // (Renamed: nothing left to remove. Linked: the name it was written under goes.)
        if matches!(how, How::Save | How::Overwrite) {
            incoming.done = true;
        }
        drop(incoming);
        drop(_one);
        let md = std::fs::metadata(&made).map_err(|_| problem(500, "The file was saved but can't be read back."))?;
        // (What the place holds: the new file came in; a save over the old one freed what that held. An old file
        // put in the trash still counts.)
        crate::room::came_in(&p.base, md.len());
        crate::room::went_out(&p.base, freed);
        let virt = p.virt(&made);
        let made_name = model::shown_name(&made);
        if matches!(how, How::Save | How::Overwrite) && there.is_some() {
            crate::authors::changed(&p.base, user, &made);
        } else {
            crate::authors::made(&p.base, user, &made);
        }
        crate::log::saved_in_editor(user, &crate::log::shown_place(&p.root), &virt.to_string_lossy(), &format!("in {}", editor.name));
        app.hub.changed(&app.accounts.lock().unwrap(), &[dir.clone()], None, &page);
        let text = match how {
            How::Save | How::Overwrite => "Saved".to_string(),
            How::New | How::Replace => format!("Saved as \"{made_name}\""),
            How::Copy => format!("Saved a copy as \"{made_name}\""),
            How::Keep => format!("Kept a copy as \"{made_name}\" in {COPIES}, in My files"),
        };
        Ok(Saved { root: p.root.id.clone(), path: virt.to_string_lossy().to_string(), name: made_name, stamp: stamp_of(&md), text })
    })();
    match r {
        Ok(s) => http::respond(req, json(&s)),
        Err(a) => http::respond(req, a),
    }
}

/// Puts the file being written under a new name, never over a file that is there (`ops::place_new`).
/// False: the name is taken.
pub(crate) fn put_new(incoming: &mut Incoming, to: &Path) -> Result<bool, http::Answer> {
    let placed = ops::place_new(&incoming.path, to).map_err(|e| problem(500, &format!("The file couldn't be saved: {e}")))?;
    incoming.done |= placed;
    Ok(placed)
}

/// Whether this save may go ahead with what is there now under its name.
fn check(how: How, there: Option<&std::fs::Metadata>, stamp: &str, name: &str) -> Result<(), http::Answer> {
    match (how, there) {
        (How::Save, None) => Err(conflict("gone", format!("\"{name}\" was moved, renamed or removed since you opened it."))),
        (How::Save, Some(m)) if stamp_of(m) != stamp => Err(conflict("changed", format!("\"{name}\" was changed by someone else since you opened it."))),
        (How::New, Some(_)) => Err(conflict("exists", format!("\"{name}\" already exists here."))),
        _ => Ok(()),
    }
}

fn too_big(p: &Place, room: Option<(u64, u64)>, freed: u64) -> http::Answer {
    match room {
        Some((left, limit)) if left + freed < MOST_SAVE => api::no_room(p, left + freed, limit),
        _ => problem(413, &format!("That file is too big to save here: at most {}.", model::human_size(MOST_SAVE))),
    }
}

// ───────────────────────── the page's own text editor ─────────────────────────
//
// Plain UTF-8 files, regardless of name, are edited inside the page itself, not in a tab of their
// own: opened whole with their stamp, saved back the same way as above (beside the file, then renamed over
// it, one save at a time), refused when the file changed since it was opened, unless the person said to
// overwrite (then what was there goes to the trash first). Not under the "Edit in …" switch: that is for the
// Office editors.

const TEXT_ONLY: &str = "Only text and code files can be edited here.";

/// The most a file of this name may hold to be edited in the page: more for a drawing, which carries its pictures.
fn most_to_edit(name: &str) -> u64 {
    if fileflop_shared::api::is_drawing(name) { fileflop_shared::api::DRAWING_EDIT_MOST } else { fileflop_shared::api::TEXT_EDIT_MOST }
}

/// The biggest save request: the biggest drawing, with what JSON adds to it.
pub(crate) const MOST_SAVE_REQUEST: u64 = fileflop_shared::api::DRAWING_EDIT_MOST * 3 / 2;

fn too_big_to_edit(most: u64) -> http::Answer {
    problem(413, &format!("This file is too big to edit here: at most {}. You can still look at it and download it.", model::human_size(most)))
}

pub(crate) fn is_text(name: &str) -> bool {
    matches!(model::kind_of(name, false), model::Kind::Text | model::Kind::Code)
}

/// `GET /api/text/open?root=&path=`: the whole text of a text file, its stamp, and whether it may be saved.
pub fn open_text(req: Request, app: &App, user: &User) {
    let r = (|| {
        let root = http::query(&req, "root").unwrap_or_default();
        if root.starts_with(fileflop_shared::collections::ROOT_MARK) {
            return Err(problem(400, "Open it from the folder it is in."));
        }
        let p = place(app, user, &root)?;
        let real = p.find(&http::query(&req, "path").unwrap_or_default())?;
        text_of_most(app, user, &p, &real, most_to_edit(&model::shown_name(&real)))
    })();
    match r {
        Ok(t) => http::respond(req, json(&t)),
        Err(a) => http::respond(req, a),
    }
}

/// The text of a file found and checked in `p`, its stamp, and whether this person may save it.
pub(crate) fn text_of(app: &App, user: &User, p: &Place, real: &Path) -> Result<fileflop_shared::api::TextToEdit, http::Answer> {
    text_of_most(app, user, p, real, fileflop_shared::api::TEXT_EDIT_MOST)
}

fn text_of_most(app: &App, user: &User, p: &Place, real: &Path, most: u64) -> Result<fileflop_shared::api::TextToEdit, http::Answer> {
    let md = std::fs::metadata(real).map_err(|_| problem(404, "That isn't there any more."))?;
    if !md.is_file() {
        return Err(problem(400, TEXT_ONLY));
    }
    let stamp = stamp_of(&md);
    let text = read_editable(real, most)?;
    let rights = api::rights(app, user);
    let why = if !p.root.writable {
        api::LOOK_ONLY.to_string()
    } else if !rights.upload {
        api::NO_UPLOAD.to_string()
    } else {
        String::new()
    };
    Ok(fileflop_shared::api::TextToEdit { text, stamp, may_save: why.is_empty(), why })
}

// Validate the full contents only when opening or saving, never during a folder listing.
fn plain_text(text: &str) -> bool {
    !text.bytes().any(|b| matches!(b, 0..=8 | 14..=31 | 127))
}

fn read_editable(real: &Path, most: u64) -> Result<String, http::Answer> {
    let (file, len) = crate::sealed::open_any(real).map_err(|e| problem(409, e.sentence()))?;
    if len > most {
        return Err(too_big_to_edit(most));
    }
    let mut bytes = Vec::new();
    file.take(most + 1).read_to_end(&mut bytes).map_err(|e| problem(400, &format!("This file couldn't be read: {e}")))?;
    if bytes.len() as u64 > most {
        return Err(too_big_to_edit(most));
    }
    let text = String::from_utf8(bytes).map_err(|_| problem(400, "This file isn't plain text (UTF-8), so it can't be edited here."))?;
    if !plain_text(&text) {
        return Err(problem(400, TEXT_ONLY));
    }
    Ok(text)
}

/// `POST /api/text/save` with a `TextSave`: the new text over the file, if it is still the one opened (or
/// whatever happened to it, when `overwrite`).
pub fn save_text(mut req: Request, app: &App, user: &User) {
    let page = http::page_of(&req);
    let r = http::read_json_most(&mut req, MOST_SAVE_REQUEST).and_then(|s: fileflop_shared::api::TextSave| {
        let by = if fileflop_shared::api::is_drawing(&s.path) { "in the drawing editor" } else { "in the text editor" };
        let most = most_to_edit(&s.path);
        put_text_most(app, user, s, &page, by, false, most)
    });
    match r {
        Ok(s) => http::respond(req, json(&s)),
        Err(a) => http::respond(req, a),
    }
}

/// The save itself, for the page's editor and for an agent (mcp.rs); `by`: which of them, for the log.
/// `copy`: what was there goes to the trash first, also when nobody else changed it.
pub(crate) fn put_text(app: &App, user: &User, s: fileflop_shared::api::TextSave, page: &str, by: &str, copy: bool) -> Result<fileflop_shared::api::TextSaved, http::Answer> {
    put_text_most(app, user, s, page, by, copy, fileflop_shared::api::TEXT_EDIT_MOST)
}

fn put_text_most(app: &App, user: &User, s: fileflop_shared::api::TextSave, page: &str, by: &str, copy: bool, most: u64) -> Result<fileflop_shared::api::TextSaved, http::Answer> {
    if s.text.len() as u64 > most {
        return Err(too_big_to_edit(most));
    }
    if !plain_text(&s.text) {
        return Err(problem(400, TEXT_ONLY));
    }
    let over = Over { root: &s.root, path: &s.path, stamp: &s.stamp, how: if s.overwrite { How::Overwrite } else { How::Save }, copy, page, by };
    put_over(app, user, over, &mut s.text.as_bytes(), s.text.len() as u64, |path| read_editable(path, most).map(drop))
}

/// Puts what a program made of the file at `path` (an agent's change inside a document, mcp_crafts.rs) in its
/// place, as a save of the page's editors is: only over the file with this stamp, and what was there goes to the
/// trash. `made`: the new file, readable, `len` bytes long.
pub(crate) fn put_made(app: &App, user: &User, root: &str, path: &str, stamp: &str, made: &mut dyn Read, len: u64, by: &str) -> Result<fileflop_shared::api::TextSaved, http::Answer> {
    put_over(app, user, Over { root, path, stamp, how: How::Save, copy: true, page: "", by }, made, len, |_| Ok(()))
}

/// A file that is there, to be written over.
struct Over<'a> {
    root: &'a str,
    path: &'a str,
    /// The file as it was read.
    stamp: &'a str,
    how: How,
    /// What was there goes to the trash first, also when nobody else changed it.
    copy: bool,
    page: &'a str,
    by: &'a str,
}

/// `len` bytes of `from` over a file, if `may` (asked with its path) lets it.
fn put_over(app: &App, user: &User, s: Over, from: &mut dyn Read, len: u64, may: impl Fn(&Path) -> Result<(), http::Answer>) -> Result<fileflop_shared::api::TextSaved, http::Answer> {
    let Over { how, copy, page, by, .. } = s;
    need(api::rights(app, user).upload, api::NO_UPLOAD)?;
    let p = place(app, user, s.root)?;
    p.writable()?;
    let shown = s.path.rsplit('/').next().unwrap_or_default().to_string();
    let target = p.find(s.path).map_err(|_| conflict("gone", format!("\"{shown}\" was moved, renamed or removed since you opened it.")))?;
    let name = model::shown_name(&target);
    let fresh = crate::sealed::target(&model::shown_path(&target)).map_err(|e| problem(400, &e))?;
    let md = std::fs::metadata(&target).map_err(|_| conflict("gone", format!("\"{name}\" was moved, renamed or removed since you opened it.")))?;
    if !md.is_file() {
        return Err(problem(400, TEXT_ONLY));
    }
    may(&target)?;
    let dir = target.parent().map(Path::to_path_buf).ok_or_else(|| problem(404, "The folder of this file isn't there any more."))?;
    check(how, Some(&md), s.stamp, &name)?;
    // Room: the new one in place of what the old file held; all of it where the old one is kept in the trash
    // (which counts too).
    let adding = if how == How::Overwrite || copy { len } else { len.saturating_sub(md.len()) };
    if let Some((left, limit)) = room_left(app, &p)? {
        if adding > left {
            return Err(api::no_room(&p, left, limit));
        }
    }
    let mut incoming = Incoming { path: dir.join(format!("{}{}", model::SAVING_PREFIX, crate::accounts::new_id(""))), done: false };
    let mut file = crate::sealed::create(&incoming.path, &fresh).map_err(|e| problem(500, &format!("The file couldn't be written here: {e}")))?;
    let whole = |n: u64| if n == len { Ok(()) } else { Err(std::io::Error::other("it isn't all there")) };
    std::io::copy(from, &mut file).and_then(whole).and_then(|_| file.finish_kept()).map_err(|e| problem(500, &format!("The file couldn't be written here: {e}")))?;
    // Looked at again and put in place, one save at a time.
    let _one = SAVING.lock().unwrap_or_else(|e| e.into_inner());
    let there = std::fs::symlink_metadata(&target).ok();
    check(how, there.as_ref(), s.stamp, &name)?;
    if (how == How::Overwrite || copy) && there.is_some() {
        ops::trash_copy_noted(&p.base, &target).map_err(|e| problem(500, &format!("The old file couldn't be put in the trash, so nothing was changed: {e}")))?;
    }
    std::fs::rename(&incoming.path, &fresh).map_err(|e| problem(500, &format!("The file couldn't be saved: {e}")))?;
    crate::sealed::settle(&fresh);
    // (What the place holds: the new one in place of the old file's, or beside it when that went to the trash.)
    crate::room::came_in(&p.base, len);
    if how == How::Save && !copy {
        crate::room::went_out(&p.base, there.as_ref().map(|m| m.len()).unwrap_or(0));
    }
    let target = fresh;
    incoming.done = true;
    drop(incoming);
    drop(_one);
    let md = std::fs::metadata(&target).map_err(|_| problem(500, "The file was saved but can't be read back."))?;
    if there.is_some() {
        crate::authors::changed(&p.base, user, &target);
    } else {
        crate::authors::made(&p.base, user, &target);
    }
    crate::log::saved_in_editor(user, &crate::log::shown_place(&p.root), &p.virt(&target).to_string_lossy(), by);
    app.hub.changed(&app.accounts.lock().unwrap(), &[dir], None, page);
    Ok(fileflop_shared::api::TextSaved { stamp: stamp_of(&md), text: format!("Saved \"{name}\"") })
}

#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
mod packing_tests {
    use super::*;

    /// A packed copy unpacks to the file it was made from, is readable only by Fileflop, leaves no part
    /// file, and takes the place of the copy of an earlier build.
    #[test]
    fn a_packed_copy_is_the_same_file_and_replaces_the_older_one() {
        let dir = std::env::temp_dir().join(format!("fileflop-pack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let from = dir.join("program.wasm");
        let text: Vec<u8> = (0..300_000u32).flat_map(|i| format!("line {} of a made-up program\n", i % 97).into_bytes()).collect();
        std::fs::write(&from, &text).unwrap();
        let cache = dir.join("cache");
        let old = cache.join("program.wasm.10-20-30.br");
        let other = cache.join("program.wasm.map.10-20-30.br");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(&old, b"old").unwrap();
        std::fs::write(&other, b"another file's copy").unwrap();
        let to = cache.join("program.wasm.11-21-31.br");
        pack(&from, &to).unwrap();

        let mut back = Vec::new();
        std::io::Read::read_to_end(&mut brotli::Decompressor::new(std::fs::File::open(&to).unwrap(), 4096), &mut back).unwrap();
        assert_eq!(back, text);
        assert!(std::fs::metadata(&to).unwrap().len() < text.len() as u64 / 4);
        assert!(!old.exists(), "the copy of the earlier build is removed");
        assert!(other.exists(), "another file's copy stays");
        assert!(std::fs::read_dir(&cache).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().ends_with(".part")));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&to).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_big_files_that_shrink_are_packed() {
        let dir = std::env::temp_dir().join(format!("fileflop-pack-kinds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("big"), vec![b'a'; 70_000]).unwrap();
        std::fs::write(dir.join("small"), b"a").unwrap();
        let (big, small) = (std::fs::metadata(dir.join("big")).unwrap(), std::fs::metadata(dir.join("small")).unwrap());
        assert!(worth_packing("editor_bg.wasm", &big));
        assert!(worth_packing("editor.js", &big));
        assert!(!worth_packing("editor.js", &small));
        assert!(!worth_packing("picture.png", &big));
        assert!(!worth_packing("letters.woff2", &big));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
