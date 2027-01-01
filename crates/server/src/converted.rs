//! Files LibreOffice makes of another (plan 054): a PDF of all the pages of an Apple Pages, Numbers or Keynote
//! file, to look at (`GET /api/as-pdf`), and a `.pptx` of an OpenDocument or old
//! PowerPoint slide file for DeckCraft, which doesn't read the one and doesn't save the other as `.pptx`
//! (`GET /api/edit/made`). Which endings: the table of endings (`as_pdf`, `Handed::Made`, `Handed::Remade`);
//! nothing else is ever converted here.
//!
//! - Made in the background, never while a worker waits long: a request waits a moment (`ASK_WAIT`), then
//!   is told "being made, ask again" (503 with `Retry-After`). At most `AT_ONCE` run at a time; a source
//!   bigger than `SOURCE_MOST` isn't tried; LibreOffice is stopped after `CONVERT_TIME`.
//! - LibreOffice is started as the search's reading of old office files starts it (`search.rs`): its own
//!   arguments, no shell, `--headless --norestore`, a profile of its own in a scratch folder, so it shares
//!   nothing with another run (and a fresh profile runs no macros that aren't signed). A sealed file is
//!   handed over as a readable copy that goes when it is done (`sealed::plain_copy`).
//! - Kept in `<data>/cache/made`, under a SHA-256 of the file's place, changed time, size and what was made,
//!   so a changed file is made again; sealed when the server has a key, as thumbnails are; never inside
//!   anyone's files. Above `KEEP_MOST_FILES` or `KEEP_MOST_BYTES` the oldest used go first. When a file goes
//!   to the trash or is deleted for good, what was made of it goes too (`forget`, from `thumbs::forget`).
//! - A failure is remembered for a while (`FAILED_FOR`), so a file LibreOffice can't read isn't tried
//!   again and again.

use crate::thumbs::{self, Ran};
use fileflop_shared::endings::{self, Handed};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, LazyLock, Mutex};
use std::time::{Duration, Instant};

/// What is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum To {
    Pdf,
    Pptx,
}

impl To {
    pub fn ext(self) -> &'static str {
        match self {
            To::Pdf => "pdf",
            To::Pptx => "pptx",
        }
    }
}

/// A source bigger than this isn't converted.
pub const SOURCE_MOST: u64 = 200 * 1024 * 1024;
/// LibreOffice is stopped after this long.
pub const CONVERT_TIME: Duration = Duration::from_secs(120);
/// Conversions at once (LibreOffice is heavy).
const AT_ONCE: usize = 2;
/// What is kept at most, in files and in bytes; above it the oldest used go first.
const KEEP_MOST_FILES: usize = 200;
const KEEP_MOST_BYTES: u64 = 1024 * 1024 * 1024;
/// A conversion that failed isn't tried again for this long (the file unchanged).
const FAILED_FOR: Duration = Duration::from_secs(600);
/// How long a request waits for a conversion before it is told to ask again.
pub const ASK_WAIT: Duration = Duration::from_secs(2);

/// Why nothing was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Why {
    /// LibreOffice isn't there, or an admin switched it off.
    None,
    /// The file is bigger than `SOURCE_MOST`.
    Big,
    /// LibreOffice took longer than `CONVERT_TIME`.
    Slow,
    /// LibreOffice couldn't read it (or the file couldn't be read).
    Failed,
}

/// Where a conversion is.
#[derive(Debug, PartialEq)]
pub enum State {
    /// Made: kept here.
    Ready(PathBuf),
    /// Being made, or waiting for a turn: ask again.
    Making,
    Failed(Why),
}

#[derive(Default)]
struct Work {
    /// The kept names being made now.
    running: HashSet<PathBuf>,
    /// The kept names that failed lately, and why.
    failed: HashMap<PathBuf, (Instant, Why)>,
}

static WORK: LazyLock<(Mutex<Work>, Condvar)> = LazyLock::new(|| (Mutex::new(Work::default()), Condvar::new()));

/// Where what is made is kept.
pub fn dir() -> PathBuf {
    crate::store::data_dir().join("cache").join("made")
}

/// The name a conversion of this file is kept under: a SHA-256 of its place, changed time, size and kind.
pub fn kept_at(dir: &Path, path: &Path, md: &std::fs::Metadata, to: To) -> PathBuf {
    use sha2::Digest;
    let changed = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
    // (By the path with links resolved, so the same file has one name however it was reached.)
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let key = format!("v1|{}|{changed}|{}|{}", real.display(), md.len(), to.ext());
    let hash: String = sha2::Sha256::digest(key.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    dir.join(format!("{hash}.{}", to.ext()))
}

/// What is made of `path` (a regular file the person may see, checked by the caller) into `to`: kept
/// already, or made now in the background (waiting up to `wait` for it). `soffice`: LibreOffice, when it is
/// there and allowed.
pub fn ask(path: &Path, to: To, soffice: Option<&Path>, wait: Duration) -> State {
    ask_in(&dir(), path, to, soffice, wait)
}

pub(crate) fn ask_in(dir: &Path, path: &Path, to: To, soffice: Option<&Path>, wait: Duration) -> State {
    let Ok(md) = std::fs::metadata(path) else { return State::Failed(Why::Failed) };
    if !md.is_file() {
        return State::Failed(Why::Failed);
    }
    let size = if crate::model::is_sealed_name(path) { crate::sealed::plain_size(md.len()).unwrap_or(md.len()) } else { md.len() };
    if size > SOURCE_MOST {
        return State::Failed(Why::Big);
    }
    // (Nothing made of a sealed file is kept by a server that can't seal what it keeps.)
    if crate::model::is_sealed_name(path) && !crate::sealed::own_can_seal() {
        return State::Failed(Why::Failed);
    }
    let kept = kept_at(dir, path, &md, to);
    if let Some(kept) = found(&kept) {
        // (Used now: the last to go when the room is made.)
        let _ = std::fs::File::options().append(true).open(&kept).and_then(|f| f.set_modified(std::time::SystemTime::now()));
        return State::Ready(kept);
    }
    let Some(soffice) = soffice else { return State::Failed(Why::None) };
    let (lock, bell) = &*WORK;
    let mut w = lock.lock().unwrap_or_else(|p| p.into_inner());
    w.failed.retain(|_, (at, _)| at.elapsed() < FAILED_FOR);
    if let Some((_, why)) = w.failed.get(&kept) {
        return State::Failed(*why);
    }
    let until = Instant::now() + wait;
    let mut started = false;
    loop {
        if !w.running.contains(&kept) {
            if started {
                return match w.failed.get(&kept) {
                    Some((_, why)) => State::Failed(*why),
                    None => found(&kept).map(State::Ready).unwrap_or(State::Failed(Why::Failed)),
                };
            }
            // (Made meanwhile by another request, or failed.)
            if let Some(kept) = found(&kept) {
                return State::Ready(kept);
            }
            if let Some((_, why)) = w.failed.get(&kept) {
                return State::Failed(*why);
            }
            // Its turn, when one is free (else it waits for one, as long as the request may).
            if w.running.len() < AT_ONCE {
                started = true;
                w.running.insert(kept.clone());
                let (path, kept, soffice, dir) = (path.to_path_buf(), kept.clone(), soffice.to_path_buf(), dir.to_path_buf());
                std::thread::spawn(move || {
                    let result = convert(&path, to, &soffice, &kept, &dir);
                    let (lock, bell) = &*WORK;
                    let mut w = lock.lock().unwrap_or_else(|p| p.into_inner());
                    w.running.remove(&kept);
                    if let Err(why) = result {
                        w.failed.insert(kept, (Instant::now(), why));
                    }
                    bell.notify_all();
                });
                continue;
            }
        } else {
            // (Being made already, for this request or another one.)
            started = true;
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return State::Making;
        }
        w = bell.wait_timeout(w, left).unwrap_or_else(|p| p.into_inner()).0;
    }
}

/// What is kept under `kept`, when it is: the name itself, or the one that says a picture is missing from it.
fn found(kept: &Path) -> Option<PathBuf> {
    [kept.to_path_buf(), short_of_a_picture(kept)].into_iter().find(|p| p.is_file())
}

/// The name a copy is kept under when a picture couldn't be copied into it.
fn short_of_a_picture(kept: &Path) -> PathBuf {
    let ext = kept.extension().and_then(|e| e.to_str()).unwrap_or_default();
    kept.with_extension(format!("{LOST}.{ext}"))
}

const LOST: &str = "lost";

/// A copy, as `ask` gives it, that a picture of the file is missing from.
pub fn lost_a_picture(kept: &Path) -> bool {
    kept.file_stem().is_some_and(|s| Path::new(s).extension().is_some_and(|e| e == LOST))
}

/// `xml` (flat OpenDocument) holds a picture LibreOffice couldn't read, which it leaves out when it reads the
/// file again: a `draw:image` with content and no `draw:mime-type`, with no PNG of it beside it. (Its own
/// drawing of a table, a "VCLMTF" file, has no type either and is made again. So is the one it writes after a
/// chart or an embedded object: the object itself is in the copy.)
fn holds_an_unread_picture(xml: &[u8]) -> bool {
    fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
        hay.windows(needle.len()).position(|w| w == needle)
    }
    let mut rest = xml;
    // (Images that follow each other are one picture in several forms.)
    let (mut unread, mut png) = (false, false);
    while let Some(at) = find(rest, b"<draw:image") {
        let before = rest[..at].trim_ascii_end();
        let stands_for_an_object = before.ends_with(b"</draw:object>") || before.ends_with(b"</draw:object-ole>");
        if !before.is_empty() {
            if unread && !png {
                return true;
            }
            (unread, png) = (false, false);
        }
        let tag = &rest[at..];
        let Some(open) = tag.iter().position(|b| *b == b'>') else { break };
        let head = &tag[..open];
        let end = if head.ends_with(b"/") { open + 1 } else { find(tag, b"</draw:image>").map_or(tag.len(), |e| e + b"</draw:image>".len()) };
        png |= find(head, b"image/png").is_some();
        if !stands_for_an_object && find(head, b"draw:mime-type").is_none() {
            let body = &tag[open..end];
            let data = find(body, b"<office:binary-data>").map(|d| body[d + b"<office:binary-data>".len()..].trim_ascii_start());
            unread |= data.is_some_and(|d| !d.starts_with(b"VkNMTVRG"));
        }
        rest = &tag[end..];
    }
    unread && !png
}

/// Makes `to` of `path` with LibreOffice and keeps it at `kept`.
fn convert(path: &Path, to: To, soffice: &Path, kept: &Path, dir: &Path) -> Result<(), Why> {
    let copy = crate::sealed::plain_copy(path).map_err(|_| Why::Failed)?;
    let work = thumbs::scratch_dir();
    // A profile of its own, so it never waits for another LibreOffice, and nothing of one file is in the next.
    let profile = thumbs::profile_arg(&work);
    let until = Instant::now() + CONVERT_TIME;
    let run = |source: &Path, kind: &str| -> Result<PathBuf, Why> {
        let out = work.join(kind);
        let _ = std::fs::create_dir_all(&out);
        let ran = thumbs::run_within(std::process::Command::new(soffice).arg(&profile).args(["--headless", "--norestore", "--convert-to", kind, "--outdir"]).arg(&out).arg(source), until.saturating_duration_since(Instant::now()));
        let made = std::fs::read_dir(&out).ok().and_then(|rd| rd.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(kind))));
        match (ran, made) {
            (Ran::TooLong, _) => Err(Why::Slow),
            (Ran::Done, Some(made)) => Ok(made),
            _ => Err(Why::Failed),
        }
    };
    // An old PowerPoint file goes in two steps: made into .pptx at once, LibreOffice (26.8) names some of its
    // colours after its own theme, and they come out green. Its flat XML has the true colour beside that name.
    let old = to == To::Pptx && matches!(endings::of(&crate::model::shown_name(&copy.path)).handed, Handed::Remade(_));
    let mut lost = false;
    let result = if old {
        run(&copy.path, "fodp").and_then(|flat| {
            let xml = std::fs::read(&flat).map_err(|_| Why::Failed)?;
            lost = holds_an_unread_picture(&xml);
            std::fs::write(&flat, without_theme_colours(&xml)).map_err(|_| Why::Failed)?;
            run(&flat, to.ext())
        })
    } else {
        run(&copy.path, to.ext())
    };
    let result = result.and_then(|made| keep(&made, &if lost { short_of_a_picture(kept) } else { kept.to_path_buf() }, dir));
    let _ = std::fs::remove_dir_all(&work);
    result
}

/// `xml` (flat OpenDocument, as LibreOffice writes it) without its `loext:…complex-color` elements.
fn without_theme_colours(xml: &[u8]) -> Vec<u8> {
    fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
        hay.windows(needle.len()).position(|w| w == needle)
    }
    let mut out = Vec::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(at) = find(rest, b"<loext:") {
        let tag = &rest[at..];
        let name_end = tag.iter().position(|b| b" \t\r\n/>".contains(b)).unwrap_or(tag.len());
        let name = &tag[1..name_end];
        let end = tag.iter().position(|b| *b == b'>').and_then(|open| {
            if !name.ends_with(b"complex-color") {
                return None;
            }
            if tag[open - 1] == b'/' {
                return Some(open + 1);
            }
            let close = [b"</", name, b">"].concat();
            find(tag, &close).map(|c| c + close.len())
        });
        match end {
            Some(end) => {
                out.extend_from_slice(&rest[..at]);
                rest = &tag[end..];
            }
            None => {
                out.extend_from_slice(&rest[..at + 1]);
                rest = &tag[1..];
            }
        }
    }
    out.extend_from_slice(rest);
    out
}

/// What a binary PowerPoint file is, as far as DeckCraft goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OldSlides {
    /// PowerPoint 97 or later: DeckCraft reads it.
    Readable,
    /// With a password: neither LibreOffice here nor DeckCraft opens it.
    Locked,
    /// Something else (PowerPoint 95, damaged, not PowerPoint).
    Other,
}

/// `head` starts a compound file ([MS-CFB]) of `len` bytes whose directory and allocation tables are all there.
fn is_whole(head: &[u8; 512], len: u64) -> bool {
    let number = |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
    let shift = u16::from_le_bytes([head[30], head[31]]);
    if head[..8] != [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1] || !(shift == 9 || shift == 12) {
        return false;
    }
    // (The first directory sector, and the allocation table's sectors that the header lists; 0xFFFFFFFF: none.)
    std::iter::once(48).chain((76..512).step_by(4)).map(number).all(|n| n == u32::MAX || (u64::from(n) + 2) << shift <= len)
}

/// Looks for the file's "current user" record ([MS-PPT] 2.3.2), whose token says which of these it is.
pub fn old_slides(path: &Path) -> OldSlides {
    let Ok(copy) = crate::sealed::plain_copy(path) else { return OldSlides::Other };
    let Ok(mut file) = std::fs::File::open(&copy.path) else { return OldSlides::Other };
    let Ok(len) = file.metadata().map(|m| m.len()) else { return OldSlides::Other };
    let mut buf = vec![0u8; 64 * 1024];
    let mut held = 0;
    // (A file that was cut off has its tables beyond its end: DeckCraft can't read that one.)
    let mut head = [0u8; 512];
    if std::io::Read::read_exact(&mut file, &mut head).is_err() || std::io::Seek::rewind(&mut file).is_err() {
        return OldSlides::Other;
    }
    let whole = is_whole(&head, len);
    loop {
        let Ok(n) = std::io::Read::read(&mut file, &mut buf[held..]) else { return OldSlides::Other };
        if n == 0 {
            return OldSlides::Other;
        }
        let have = held + n;
        for w in buf[..have].windows(14) {
            if w[..2] == [0xF6, 0x0F] && w[6..10] == [0x14, 0, 0, 0] {
                match w[10..14] {
                    [0x5F, 0xC0, 0x91, 0xE3] if whole => return OldSlides::Readable,
                    [0xDF, 0xC4, 0xD1, 0xF3] => return OldSlides::Locked,
                    _ => {}
                }
            }
        }
        // (A record across two reads.)
        held = have.min(13);
        buf.copy_within(have - held..have, 0);
    }
}

/// Puts what was made in the cache (sealed when the server has a key), then makes room.
fn keep(made: &Path, kept: &Path, dir: &Path) -> Result<(), Why> {
    let bytes = std::fs::read(made).map_err(|_| Why::Failed)?;
    if bytes.is_empty() {
        return Err(Why::Failed);
    }
    std::fs::create_dir_all(dir).map_err(|_| Why::Failed)?;
    let sealed = crate::sealed::own_bytes(&kept.with_extension("none"), &bytes).map_err(|_| Why::Failed)?;
    fileflop_shared::meta::write_beside(kept, &sealed, true).map_err(|_| Why::Failed)?;
    clean(dir, KEEP_MOST_FILES, KEEP_MOST_BYTES);
    Ok(())
}

/// Removes the oldest used of what was made until at most `files` files and `bytes` bytes are kept.
pub(crate) fn clean(dir: &Path, files: usize, bytes: u64) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut all: Vec<(std::time::SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let md = e.metadata().ok().filter(|m| m.is_file())?;
            Some((md.modified().unwrap_or(std::time::UNIX_EPOCH), md.len(), e.path()))
        })
        .collect();
    all.sort();
    let mut total: u64 = all.iter().map(|x| x.1).sum();
    let mut count = all.len();
    for (_, len, p) in all {
        if count <= files && total <= bytes {
            break;
        }
        if std::fs::remove_file(&p).is_ok() {
            count -= 1;
            total = total.saturating_sub(len);
        }
    }
}

/// Why nothing was made, in a plain sentence.
pub fn why_text(why: Why) -> &'static str {
    match why {
        Why::None => "LibreOffice isn't installed or is switched off here, so only a picture of the first page can be shown. Download it to see it all.",
        Why::Big => "This file is too big to be converted here. Download it to see it all.",
        Why::Slow => "Converting this file took too long. Download it to see it all.",
        Why::Failed => "LibreOffice couldn't read this file. Download it to see it all.",
    }
}

/// What was made of this file goes (it is deleted for good, or replaced by its encrypted copy).
pub fn forget(path: &Path, md: &std::fs::Metadata) {
    let dir = dir();
    for to in [To::Pdf, To::Pptx] {
        let kept = kept_at(&dir, path, md, to);
        let _ = std::fs::remove_file(short_of_a_picture(&kept));
        let _ = std::fs::remove_file(kept);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_picture_libreoffice_could_not_read_is_noticed() {
        let image = |mime: &str, data: &str| format!("<draw:image{mime}>\n <office:binary-data>{data}</office:binary-data>\n </draw:image>");
        let frame = |images: &[String]| format!("<draw:frame>\n {}\n </draw:frame>", images.join("\n "));
        let lost = |xml: String| super::holds_an_unread_picture(xml.as_bytes());
        assert!(lost(frame(&[image("", "M6oAAA")])));
        assert!(lost([frame(&[image(" draw:mime-type=\"image/png\"", "iVBOR")]), frame(&[image("", "M6oAAA")])].concat()));
        // A PNG of it beside it, a kind it knows, its own drawing of a table, and a picture linked to.
        assert!(!lost(frame(&[image("", "M6oAAA"), image(" draw:mime-type=\"image/png\"", "iVBOR")])));
        assert!(!lost(frame(&[image(" draw:mime-type=\"image/x-wmf\"", "183GmgAA")])));
        assert!(!lost(frame(&[image("", "VkNMTVRGAQAx")])));
        assert!(!lost("<draw:frame><draw:image xlink:href=\"x\"/></draw:frame>".to_string()));
        // The stand-in after a chart and after an embedded sheet; a lost picture in another frame still counts.
        for object in ["<draw:object>\n <office:document/>\n </draw:object>", "<draw:object-ole>\n <office:binary-data>0M8R</office:binary-data>\n </draw:object-ole>"] {
            let embedded = frame(&[object.to_string(), image("", "AQAAAGwA")]);
            assert!(!lost(embedded.clone()));
            assert!(lost([embedded.clone(), frame(&[image("", "M6oAAA")])].concat()));
            assert!(lost([frame(&[image("", "M6oAAA")]), embedded].concat()));
        }
    }

    #[test]
    fn theme_colour_names_are_taken_out_and_nothing_else() {
        let xml = br##"<a draw:fill-color="#5b9bd5"><loext:fill-complex-color loext:theme-type="accent1"/><loext:char-complex-color x="1"><loext:transformation/></loext:char-complex-color><loext:table x="y"/></a>"##;
        assert_eq!(super::without_theme_colours(xml), br##"<a draw:fill-color="#5b9bd5"><loext:table x="y"/></a>"##.to_vec());
    }

    #[test]
    fn an_old_powerpoint_file_is_told_apart_by_its_current_user_record() {
        let dir = std::env::temp_dir().join(format!("fileflop-old-slides-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let of = |name: &str, token: [u8; 4], before: usize, cut: bool| {
            // A header whose tables are in sector 0 (or, for a cut file, far beyond the end).
            let mut bytes = vec![0xFFu8; 512];
            bytes[..8].copy_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
            bytes[30..32].copy_from_slice(&[9, 0]);
            bytes[48..52].copy_from_slice(&[0, 0, 0, 0]);
            bytes[76..80].copy_from_slice(&(if cut { 5000u32 } else { 0 }).to_le_bytes());
            bytes.resize(1024 + before, 0);
            bytes.extend([0, 0, 0xF6, 0x0F, 30, 0, 0, 0, 0x14, 0, 0, 0]);
            bytes.extend(token);
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            super::old_slides(&path)
        };
        let readable = [0x5F, 0xC0, 0x91, 0xE3];
        assert_eq!(of("a.ppt", readable, 0, false), super::OldSlides::Readable);
        // (This one lies across two reads.)
        assert_eq!(of("b.ppt", [0xDF, 0xC4, 0xD1, 0xF3], 64 * 1024 - 1024 - 7, false), super::OldSlides::Locked);
        assert_eq!(of("c.ppt", [1, 2, 3, 4], 0, false), super::OldSlides::Other);
        assert_eq!(of("d.ppt", readable, 0, true), super::OldSlides::Other);
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    /// A stand-in for LibreOffice (no real one on the computers this was made on): a script that writes
    /// "<name>.<to>" holding "MADE:" and the file into the folder after `--outdir`, after `pause` seconds;
    /// with `fail`, it writes nothing and ends badly. It also notes its arguments.
    pub(crate) fn stand_in(dir: &Path, pause: &str, fail: bool) -> PathBuf {
        let script = dir.join("soffice");
        let body = format!(
            "#!/bin/sh\necho \"$@\" >> \"{log}\"\nsleep {pause}\n{fail}to=\"\"; out=\"\"; last=\"\"\nwhile [ $# -gt 0 ]; do\n  case \"$1\" in\n    --convert-to) to=\"$2\"; shift ;;\n    --outdir) out=\"$2\"; shift ;;\n    *) last=\"$1\" ;;\n  esac\n  shift\ndone\nname=$(basename \"$last\")\nstem=\"${{name%.*}}\"\nprintf 'MADE:' > \"$out/$stem.$to\"\ncat \"$last\" >> \"$out/$stem.$to\"\n",
            log = dir.join("asked.txt").display(),
            fail = if fail { "exit 3\n" } else { "" },
        );
        std::fs::write(&script, body).unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        script
    }

    fn wait_ready(dir: &Path, file: &Path, to: To, soffice: Option<&Path>) -> State {
        for _ in 0..100 {
            match ask_in(dir, file, to, soffice, Duration::from_millis(200)) {
                State::Making => continue,
                s => return s,
            }
        }
        State::Making
    }

    #[cfg(unix)]
    #[test]
    fn a_file_is_made_once_kept_by_its_state_and_made_again_when_it_changes() {
        let root = crate::tests::scratch("made");
        let (cache, files) = (root.join("cache"), root.join("files"));
        std::fs::create_dir_all(&files).unwrap();
        let soffice = stand_in(&root, "0", false);
        let file = files.join("Talk.key");
        std::fs::write(&file, b"KEYNOTE").unwrap();
        let State::Ready(kept) = wait_ready(&cache, &file, To::Pdf, Some(&soffice)) else { panic!("made") };
        assert!(kept.starts_with(&cache) && kept.extension().unwrap() == "pdf");
        assert_eq!(crate::sealed::own_read(&kept).unwrap(), b"MADE:KEYNOTE");
        // LibreOffice was asked as the search asks it: a profile of its own, no shell, the file last.
        let asked = std::fs::read_to_string(root.join("asked.txt")).unwrap();
        assert!(asked.starts_with("-env:UserInstallation=file://") && asked.contains("--headless --norestore --convert-to pdf --outdir"), "{asked}");
        assert!(asked.trim_end().ends_with("Talk.key"), "{asked}");
        // Asked again: what is kept, without LibreOffice.
        assert_eq!(ask_in(&cache, &file, To::Pdf, None, Duration::ZERO), State::Ready(kept.clone()));
        assert_eq!(std::fs::read_to_string(root.join("asked.txt")).unwrap().lines().count(), 1);
        // The key: the place, the changed time and the size, and what is made.
        let md = std::fs::metadata(&file).unwrap();
        assert_eq!(kept_at(&cache, &file, &md, To::Pdf), kept);
        assert_ne!(kept_at(&cache, &file, &md, To::Pptx), kept);
        assert_ne!(kept_at(&cache, &files.join("Other.key"), &md, To::Pdf), kept);
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&file, b"KEYNOTE, CHANGED").unwrap();
        let md2 = std::fs::metadata(&file).unwrap();
        assert_ne!(kept_at(&cache, &file, &md2, To::Pdf), kept);
        let State::Ready(again) = wait_ready(&cache, &file, To::Pdf, Some(&soffice)) else { panic!("made again") };
        assert_eq!(crate::sealed::own_read(&again).unwrap(), b"MADE:KEYNOTE, CHANGED");
    }

    #[cfg(unix)]
    #[test]
    fn a_file_deleted_for_good_takes_what_was_made_of_it_along() {
        let root = crate::tests::scratch("made-forget");
        crate::store::TEST_ROOT.with(|r| *r.borrow_mut() = Some(root.to_path_buf()));
        let soffice = stand_in(&root, "0", false);
        let file = root.join("Budget.numbers");
        std::fs::write(&file, b"NUMBERS").unwrap();
        let ready = |soffice: Option<&Path>| {
            for _ in 0..100 {
                match ask(&file, To::Pdf, soffice, Duration::from_millis(200)) {
                    State::Making => continue,
                    s => return s,
                }
            }
            State::Making
        };
        let State::Ready(kept) = ready(Some(&soffice)) else { panic!("made") };
        assert!(kept.starts_with(root.join("data/cache/made")), "{}", kept.display());
        crate::thumbs::forget(&file, crate::store::cache_path().as_deref());
        assert!(!kept.exists());
        crate::store::TEST_ROOT.with(|r| *r.borrow_mut() = None);
    }

    #[cfg(unix)]
    #[test]
    fn without_libreoffice_too_big_failing_or_slow_nothing_is_made_and_it_says_why() {
        let root = crate::tests::scratch("made-not");
        let cache = root.join("cache");
        let file = root.join("Letter.pages");
        std::fs::write(&file, b"PAGES").unwrap();
        // No LibreOffice: nothing is started.
        assert_eq!(ask_in(&cache, &file, To::Pdf, None, Duration::ZERO), State::Failed(Why::None));
        // LibreOffice can't read it: said, and not tried again for a while.
        let broken = stand_in(&root, "0", true);
        assert_eq!(wait_ready(&cache, &file, To::Pdf, Some(&broken)), State::Failed(Why::Failed));
        let lines = || std::fs::read_to_string(root.join("asked.txt")).unwrap().lines().count();
        assert_eq!(lines(), 1);
        assert_eq!(ask_in(&cache, &file, To::Pdf, Some(&broken), Duration::ZERO), State::Failed(Why::Failed));
        assert_eq!(lines(), 1, "a failure is remembered");
        assert!(!cache.exists() || std::fs::read_dir(&cache).unwrap().next().is_none(), "nothing kept");
        // A file too big isn't handed over at all (a sparse file: no room taken).
        let big = root.join("Big.numbers");
        std::fs::File::create(&big).unwrap().set_len(SOURCE_MOST + 1).unwrap();
        assert_eq!(ask_in(&cache, &big, To::Pdf, Some(&broken), Duration::ZERO), State::Failed(Why::Big));
        assert_eq!(lines(), 1);
        // A folder isn't a file.
        assert_eq!(ask_in(&cache, &root, To::Pdf, Some(&broken), Duration::ZERO), State::Failed(Why::Failed));
        // While it is being made the request doesn't wait long: "ask again".
        let slow_dir = root.join("slow");
        std::fs::create_dir_all(&slow_dir).unwrap();
        let slow = stand_in(&slow_dir, "1", false);
        let other = root.join("Other.key");
        std::fs::write(&other, b"K").unwrap();
        let start = Instant::now();
        assert_eq!(ask_in(&cache, &other, To::Pdf, Some(&slow), Duration::from_millis(100)), State::Making);
        assert!(start.elapsed() < Duration::from_millis(900));
        assert!(matches!(wait_ready(&cache, &other, To::Pdf, Some(&slow)), State::Ready(_)));
    }

    #[test]
    fn the_oldest_used_go_first_above_the_bounds() {
        let root = crate::tests::scratch("made-clean");
        let base = std::time::SystemTime::now() - Duration::from_secs(1000);
        for (n, age) in [("a", 5), ("b", 1), ("c", 3), ("d", 2)] {
            let p = root.join(format!("{n}.pdf"));
            std::fs::write(&p, vec![0u8; 10]).unwrap();
            std::fs::File::options().append(true).open(&p).unwrap().set_modified(base - Duration::from_secs(age * 10)).unwrap();
        }
        let left = || {
            let mut v: Vec<String> = std::fs::read_dir(&*root).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
            v.sort();
            v
        };
        clean(&root, 10, 1000);
        assert_eq!(left().len(), 4, "within both bounds nothing goes");
        clean(&root, 3, 1000);
        assert_eq!(left(), ["b.pdf", "c.pdf", "d.pdf"], "the oldest used first");
        clean(&root, 10, 20);
        assert_eq!(left(), ["b.pdf", "d.pdf"], "by size too");
    }
}
