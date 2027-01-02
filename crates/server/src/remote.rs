//! External storage the server speaks to itself over the network: an FTP server (`ftp.rs`), an S3 bucket
//! (`s3.rs`) or an SMB share (`smb.rs`). One set of blocking operations for all three, used by the
//! `/api/remote/…` requests, and the rules they share for names and paths.
//!
//! Where an admin or the environment switched encryption on (`Mount::sealed`, sealed.rs), a file can be on
//! the storage under its name with `.ffenc` after it. The page never sees that ending: `list` drops it, and
//! every other operation finds what is really there by listing the folder first. What is sent to and
//! fetched from the storage here is always the stored bytes; sealing and opening is done by the caller.
//!
//! Paths here are mount-relative: "" is the top, parts separated by '/'. Each kind joins them onto its own
//! top (a folder on the FTP server, a prefix in the bucket, a folder in the share) and never lets one lead
//! above it. Errors are short plain sentences that never hold a password, a key or what a server answered.

use std::fs;
use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::path::{Path, PathBuf};

use crate::accounts::{Mount, MountKind};
use crate::{ftp, s3, sealed, smb};

/// One item in a folder of external storage.
#[derive(Clone, Debug, PartialEq)]
pub struct RemoteEntry {
    pub name: String,
    pub is_dir: bool,
    /// Always 0 for a folder.
    pub size: u64,
    /// Seconds since 1970, when the server tells.
    pub modified: Option<u64>,
}

const NOT_REMOTE: &str = "That isn't external storage the server connects to.";

pub const INSIDE_ONLY: &str = "That server is inside this network. Storage you add yourself can only be outside it. Ask an admin to add it.";

/// `FILEFLOP_MEMBERS_STORAGE_PRIVATE=1`: storage members add may be inside this network too.
pub static MEMBERS_PRIVATE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether an address is out on the internet: not this machine, nor a private, link-local, unique-local,
/// shared (CGNAT), unspecified, broadcast or multicast one. An IPv4 address inside IPv6 counts as itself.
pub fn is_outside(ip: std::net::IpAddr) -> bool {
    use std::net::{IpAddr, Ipv4Addr};
    let v4 = |a: Ipv4Addr| {
        let [x, y, ..] = a.octets();
        !(a.is_loopback() || a.is_private() || a.is_link_local() || a.is_broadcast() || a.is_multicast() || a.is_documentation() || x == 0 || x >= 240 || (x == 100 && (64..128).contains(&y)) || (x == 192 && y == 0 && a.octets()[2] == 0) || (x == 198 && (18..20).contains(&y)))
    };
    match ip {
        IpAddr::V4(a) => v4(a),
        IpAddr::V6(a) => {
            if let Some(inner) = a.to_ipv4_mapped() {
                return v4(inner);
            }
            let s = a.segments();
            // (NAT64: an IPv4 address in its last part.)
            if s[0] == 0x64 && s[1] == 0xff9b && s[2..6] == [0, 0, 0, 0] {
                return v4(Ipv4Addr::new((s[6] >> 8) as u8, s[6] as u8, (s[7] >> 8) as u8, s[7] as u8));
            }
            let first = s[0];
            !(a.is_loopback() || a.is_unspecified() || a.is_multicast() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80 || (first & 0xffc0) == 0xfec0 || s[..6] == [0, 0, 0, 0, 0, 0] || (first == 0x2001 && s[1] == 0x0db8))
        }
    }
}

/// The addresses to connect to: for storage a member added (`outside_only`), only those outside this network
/// (unless `FILEFLOP_MEMBERS_STORAGE_PRIVATE=1`); none left is refused.
pub fn reachable(addresses: Vec<std::net::SocketAddr>, outside_only: bool) -> Result<Vec<std::net::SocketAddr>, String> {
    if !outside_only || MEMBERS_PRIVATE.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(addresses);
    }
    let kept: Vec<_> = addresses.into_iter().filter(|a| is_outside(a.ip())).collect();
    if kept.is_empty() {
        return Err(INSIDE_ONLY.to_string());
    }
    Ok(kept)
}

/// The folders and files in a folder. Names that `clean_name` refuses are left out.
pub fn list(m: &Mount, path: &str) -> Result<Vec<RemoteEntry>, String> {
    let mut stored = list_stored(m, path)?;
    // (A file being sent, or left by a send that broke off and not cleaned up yet.)
    stored.retain(|e| e.is_dir || !is_temporary(&e.name));
    Ok(if m.sealed { shown(stored) } else { stored })
}

/// A folder as the page is shown it: a sealed file under its name without the ending, with the size of its
/// content. When a file of that name is there too, the sealed one keeps its whole stored name.
pub fn shown(stored: Vec<RemoteEntry>) -> Vec<RemoteEntry> {
    let names: std::collections::HashSet<String> = stored.iter().map(|e| e.name.clone()).collect();
    stored
        .into_iter()
        .map(|mut e| {
            if let Some(name) = sealed::shown_name(&e.name).filter(|n| !e.is_dir && !names.contains(*n)) {
                e.size = sealed::plain_size(e.size).unwrap_or(e.size);
                e.name = name.to_string();
            }
            e
        })
        .collect()
}

/// What a shown name is on the storage, and whether that is a sealed file's name. None: nothing of that name.
pub fn stored_name(stored: &[RemoteEntry], name: &str) -> Option<(String, bool)> {
    if let Some(e) = stored.iter().find(|e| e.name == name) {
        return Some((e.name.clone(), !e.is_dir && sealed::shown_name(name).is_some()));
    }
    let with = format!("{name}{}", sealed::ENDING);
    stored.iter().find(|e| !e.is_dir && e.name == with).map(|e| (e.name.clone(), true))
}

/// A path as its folder and its last part.
fn split(path: &str) -> (&str, &str) {
    let path = path.trim_end_matches('/');
    match path.rsplit_once('/') {
        Some((dir, name)) => (dir, name),
        None => ("", path),
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.trim_matches('/').is_empty() {
        name.to_string()
    } else {
        format!("{}/{name}", dir.trim_end_matches('/'))
    }
}

/// Where a shown path really is, and whether it is a sealed file's name. What isn't there keeps its path.
fn find(m: &Mount, path: &str) -> Result<(String, bool), String> {
    if !m.sealed {
        return Ok((path.to_string(), false));
    }
    let (dir, name) = split(path);
    Ok(match stored_name(&list_stored(m, dir)?, name) {
        Some((stored, is_sealed)) => (join(dir, &stored), is_sealed),
        None => (path.to_string(), false),
    })
}

fn list_stored(m: &Mount, path: &str) -> Result<Vec<RemoteEntry>, String> {
    match m.kind {
        MountKind::Ftp => ftp::list(&m.ftp, path),
        MountKind::S3 => s3::list(&m.s3, path),
        MountKind::Smb => smb::list(&m.smb, path),
        _ => Err(NOT_REMOTE.into()),
    }
}

/// Fetches a file's stored bytes into `to` (through a ".part" file that only becomes `to` when it is all
/// there). True: it is stored under a sealed file's name, so the caller opens it (sealed.rs) when it starts as
/// one.
pub fn download(m: &Mount, path: &str, to: &Path) -> Result<bool, String> {
    let (stored, is_sealed) = find(m, path)?;
    download_stored(m, &stored, to)?;
    Ok(is_sealed)
}

fn download_stored(m: &Mount, path: &str, to: &Path) -> Result<u64, String> {
    match m.kind {
        MountKind::Ftp => ftp::download(&m.ftp, path, to),
        MountKind::S3 => s3::download(&m.s3, path, to),
        MountKind::Smb => smb::download(&m.smb, path, to),
        _ => Err(NOT_REMOTE.into()),
    }
}

/// Names being sent to right now (mount, folder, name in small letters): files go several at a time, and
/// two of one name must not get the same free one.
static SENDING: std::sync::Mutex<Vec<(String, String, String)>> = std::sync::Mutex::new(Vec::new());

struct Name((String, String, String));

impl Name {
    fn take(m: &Mount, dir: &str, name: &str) -> Option<Name> {
        let key = (m.id.clone(), dir.trim_matches('/').to_string(), name.to_lowercase());
        let mut all = SENDING.lock().unwrap_or_else(|e| e.into_inner());
        (!all.contains(&key)).then(|| {
            all.push(key.clone());
            Name(key)
        })
    }
}

impl Drop for Name {
    fn drop(&mut self) {
        SENDING.lock().unwrap_or_else(|e| e.into_inner()).retain(|k| k != &self.0);
    }
}

/// One name a file sent may get, held for as long as it is tried.
pub struct Candidate {
    /// The name as it is shown.
    pub shown: String,
    /// Where it would be stored.
    pub path: String,
    /// The other spelling of the same file (with or without `.ffenc`), which takes the name too.
    pub other: Option<String>,
    _mine: Name,
}

/// What one who waits for a long send hears of it, on the thread that sends.
pub struct Watch {
    /// The bytes of the file that have gone to the storage.
    pub sent: Arc<AtomicU64>,
    /// A file that is whole under a temporary name is about to get its own: (temporary path, path).
    /// (In a bucket: the mark the object will carry and its path, just before it is completed.)
    pub naming: Box<dyn Fn(&str, &str)>,
    /// A multipart upload is started: the name of its note.
    pub multipart: Box<dyn Fn(&str)>,
}

thread_local! {
    static WATCH: std::cell::RefCell<Option<Watch>> = const { std::cell::RefCell::new(None) };
}

/// Tells `watch` of everything this thread sends from now on, until `unwatch`.
pub fn watch(watch: Watch) {
    WATCH.with(|w| *w.borrow_mut() = Some(watch));
}

pub fn unwatch() {
    WATCH.with(|w| w.borrow_mut().take());
}

/// (From the senders.) A send of the file starts from its beginning.
pub(crate) fn from_the_start() {
    WATCH.with(|w| w.borrow().as_ref().map(|w| w.sent.store(0, Ordering::Relaxed)));
}

pub(crate) fn went(bytes: u64) {
    WATCH.with(|w| w.borrow().as_ref().map(|w| w.sent.fetch_add(bytes, Ordering::Relaxed)));
}

pub(crate) fn naming(temp: &str, path: &str) {
    WATCH.with(|w| {
        if let Some(w) = w.borrow().as_ref() {
            (w.naming)(temp, path);
        }
    });
}

/// Whether the file a send named `path` from the temporary name `temp` (in a bucket: with the mark `temp`) is
/// there. An error: the storage couldn't be reached or asked, which says nothing either way.
pub fn arrived(m: &Mount, temp: &str, path: &str, size: u64) -> Result<bool, String> {
    if m.kind == MountKind::S3 {
        return s3::arrived(&m.s3, path, temp, size);
    }
    if there(m, temp)? {
        return Ok(false);
    }
    Ok(match m.kind {
        MountKind::Ftp => ftp::size_of(&m.ftp, path)? == Some(size),
        _ => {
            let (dir, name) = split(path);
            there(m, path)? && list_stored(m, dir)?.iter().any(|e| e.name == name && !e.is_dir && e.size == size)
        }
    })
}

/// Whether there is something of that path on FTP or SMB storage.
pub fn there(m: &Mount, path: &str) -> Result<bool, String> {
    match m.kind {
        MountKind::Ftp => ftp::there(&m.ftp, path),
        MountKind::Smb => smb::there(&m.smb, path),
        _ => Ok(false),
    }
}

/// Sends a local file into the folder `dir` under `name`, or when that is taken under the next free one
/// ("name (2)"): nothing that is there is ever replaced. Gives the name it has now. Only the names tried are
/// asked for, never the whole folder (but an FTP server too old to be asked about one name). Where
/// `m.encrypt` is on, `from` must hold sealed bytes already: it is stored under the name with `.ffenc`. Where
/// the mount opens sealed files, a name is taken by either spelling.
///
/// Onto an FTP server or a share the bytes go to a temporary name in the same folder and get their name only
/// when all are there, so nothing half is ever under a real name. (A bucket stores a file whole or not at all.)
#[cfg(test)]
pub fn upload(m: &Mount, from: &Path, dir: &str, name: &str) -> Result<String, String> {
    upload_noting(m, from, dir, name).map(|sent| sent.0)
}

/// `upload`, which also says what the person should know besides: a temporary file that stays on the server.
pub fn upload_noting(m: &Mount, from: &Path, dir: &str, name: &str) -> Result<(String, Option<String>), String> {
    if m.sealed && sealed::shown_name(name).is_some() {
        return Err(sealed::OWN_ENDING.into());
    }
    if is_temporary(name) {
        return Err(RESERVED.into());
    }
    let none = || "No free name was found for it.".to_string();
    match m.kind {
        MountKind::S3 => {
            let mut next = candidates(m, dir, name);
            while let Some(c) = next() {
                if s3::upload(&m.s3, &m.id, from, &c.path, c.other.as_deref())? {
                    return Ok((c.shown, None));
                }
            }
            Err(none())
        }
        // (An account that was found not to rename: straight to the name.)
        MountKind::Ftp if cannot_rename(m) => ftp::upload_direct(&m.ftp, from, &mut candidates(m, dir, name))?.map(|s| (s, None)).ok_or_else(none),
        MountKind::Ftp => {
            let temp = Temporary::new(m, dir)?;
            match ftp::upload(&m.ftp, from, &temp.path, &mut candidates(m, dir, name)) {
                Ok(ftp::Sent::As(shown)) => {
                    temp.done(m, true);
                    Ok((shown, None))
                }
                Ok(ftp::Sent::NoName) => {
                    let left = temp.done(m, false);
                    Err(with(none(), left))
                }
                Ok(ftp::Sent::NoRename { gone }) => {
                    let left = temp.done(m, false);
                    match ftp::upload_direct(&m.ftp, from, &mut candidates(m, dir, name)) {
                        Ok(Some(shown)) => {
                            // (Only now is it sure that renaming was the trouble, not the name.)
                            if !gone {
                                remember_no_rename(m, left.is_some());
                            }
                            Ok((shown, left))
                        }
                        Ok(None) => Err(with(none(), left)),
                        Err(why) => Err(with(why, left)),
                    }
                }
                Err(why) => {
                    let left = temp.done(m, false);
                    Err(with(why, left))
                }
            }
        }
        MountKind::Smb => {
            let temp = Temporary::new(m, dir)?;
            let sent = smb::upload(&m.smb, from, &temp.path, &mut candidates(m, dir, name));
            let left = temp.done(m, matches!(sent, Ok(Some(_))));
            match sent {
                Ok(Some(shown)) => Ok((shown, None)),
                Ok(None) => Err(with(none(), left)),
                Err(why) => Err(with(why, left)),
            }
        }
        _ => Err(NOT_REMOTE.into()),
    }
}

/// `why`, and what stays on the server.
fn with(why: String, left: Option<String>) -> String {
    match left {
        Some(left) => format!("{why} {left}"),
        None => why,
    }
}

/// The names to try for `name` in `dir`, one after the other, each held while it is tried.
fn candidates<'a>(m: &'a Mount, dir: &'a str, name: &'a str) -> impl FnMut() -> Option<Candidate> + 'a {
    let mut n = 0;
    move || {
        while n < 999 {
            n += 1;
            let shown = crate::ops::numbered(name, n);
            let Some(mine) = Name::take(m, dir, &shown) else { continue };
            let plain = join(dir, &shown);
            let sealed_one = format!("{plain}{}", sealed::ENDING);
            let (path, other) = match (m.sealed, m.encrypt) {
                (true, true) => (sealed_one, Some(plain)),
                (true, false) => (plain, Some(sealed_one)),
                _ => (plain, None),
            };
            return Some(Candidate { shown, path, other, _mine: mine });
        }
        None
    }
}

// ---------------------------------------------------------------------------------------------
// Accounts that may not rename
// ---------------------------------------------------------------------------------------------

/// The FTP places found not to let this account rename. Kept beside the notes of temporary files, so a restart
/// doesn't leave one more file on such a server.
static NO_RENAME: std::sync::Mutex<Option<Vec<Mark>>> = std::sync::Mutex::new(None);

/// One such place, as "id|host|port|user|folder" (changed settings ask again), and until when it is believed
/// (seconds since 1970): one refusal can be a passing one, and rights are put right.
#[derive(serde::Serialize, serde::Deserialize)]
struct Mark {
    place: String,
    until: u64,
}

/// A new try costs one file sent twice; where the temporary file can't be removed, it also leaves one.
const ASK_AGAIN: u64 = 24 * 60 * 60;
const ASK_AGAIN_LEAVING: u64 = 30 * 24 * 60 * 60;

fn no_rename_key(m: &Mount) -> String {
    format!("{}|{}|{}|{}|{}", m.id, m.ftp.host, m.ftp.port, m.ftp.user, m.ftp.dir)
}

/// (A name with a dot, so that `clean_left` doesn't take it for a note.)
fn no_rename_path() -> PathBuf {
    left_dir().join("cannot.rename")
}

fn no_rename<R>(f: impl FnOnce(&mut Vec<Mark>) -> R) -> R {
    let mut kept = NO_RENAME.lock().unwrap_or_else(|e| e.into_inner());
    f(kept.get_or_insert_with(|| crate::store::own_json::<Vec<Mark>>(&no_rename_path()).unwrap_or_default()))
}

fn since_1970() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn cannot_rename(m: &Mount) -> bool {
    let (place, now) = (no_rename_key(m), since_1970());
    no_rename(|all| all.iter().any(|k| k.place == place && k.until > now))
}

/// `leaves`: a try to rename left a file on the server that can't be removed.
fn remember_no_rename(m: &Mount, leaves: bool) {
    let (place, now) = (no_rename_key(m), since_1970());
    let (long, words) = if leaves { (ASK_AGAIN_LEAVING, "30 days") } else { (ASK_AGAIN, "a day") };
    eprintln!("fileflop: storage \"{}\" refused to rename an uploaded file; for {words} uploads there go straight to their own name", m.name);
    no_rename(|all| {
        all.retain(|k| k.place != place && k.until > now);
        all.push(Mark { place, until: now + long });
        let _ = crate::store::write_own_json(&no_rename_path(), all);
    });
}

/// The place was changed in the control panel: its account may rename now.
pub fn may_rename_again(id: &str) {
    no_rename(|all| {
        let before = all.len();
        all.retain(|k| !k.place.starts_with(&format!("{id}|")));
        if all.len() != before {
            let _ = crate::store::write_own_json(&no_rename_path(), all);
        }
    });
}

/// (For tests: as if `by` had gone by since the marks of this place were made.)
#[cfg(test)]
pub fn test_age_marks(m: &Mount, by: std::time::Duration) {
    let place = no_rename_key(m);
    no_rename(|all| all.iter_mut().filter(|k| k.place == place).for_each(|k| k.until -= by.as_secs()));
}

/// (For tests: a mark for the place of this id, and whether one is there.)
#[cfg(test)]
pub fn test_mark(id: &str) {
    no_rename(|all| all.push(Mark { place: format!("{id}|"), until: since_1970() + ASK_AGAIN }));
}

#[cfg(test)]
pub fn test_marked(id: &str) -> bool {
    no_rename(|all| all.iter().any(|k| k.place.starts_with(&format!("{id}|"))))
}

// ---------------------------------------------------------------------------------------------
// Temporary names
// ---------------------------------------------------------------------------------------------

const TEMPORARY: &str = "fileflop-unfinished-";

/// A person's file under such a name would not be shown.
pub const RESERVED: &str = "Names like \"fileflop-unfinished-….part\" are kept for files that are still arriving. Choose another name.";

/// Is this the name of a file still being sent (or left by a send that broke off)?
pub fn is_temporary(name: &str) -> bool {
    name.strip_prefix(TEMPORARY).and_then(|r| r.strip_suffix(".part")).is_some_and(|id| id.len() == crate::share::TOKEN_LENGTH && id.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// What is noted in the data folder of a temporary file, before it is made.
#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Left {
    mount: String,
    path: String,
    /// In a bucket: the id of the multipart upload that is to be aborted (`path`: the file it was for).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    upload: Option<String>,
}

/// The notes of sends this server knows have ended, and could not clean up after.
static ENDED: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

/// A note this young that this server doesn't know of may belong to a send that another one is making.
const LEFT_FOR: std::time::Duration = std::time::Duration::from_secs(3 * 60 * 60);

/// The notes of temporary files being written now: not to be cleaned up.
static WRITING: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

fn left_dir() -> PathBuf {
    // (Tests send from several threads, which don't share a test's data folder.)
    #[cfg(test)]
    if true {
        return std::env::temp_dir().join(format!("fileflop-test-{}-sending", std::process::id()));
    }
    crate::store::parts_dir().join(SENDING_DIR)
}

/// The folder of those notes, inside the parts folder (which `upload_pieces::clean` leaves alone).
pub const SENDING_DIR: &str = ".sending";

/// A note that couldn't be written, in words (a full disk is said as one).
fn no_note(e: String) -> String {
    if e.contains("(os error 28)") {
        return "The server's disk has no room for that.".into();
    }
    format!("The server has no room to work: {e}")
}

struct Temporary {
    path: String,
    note: PathBuf,
}

impl Temporary {
    fn new(m: &Mount, dir: &str) -> Result<Temporary, String> {
        let id = crate::share::new_token();
        let path = join(dir, &format!("{TEMPORARY}{id}.part"));
        let note = left_dir().join(&id);
        WRITING.lock().unwrap_or_else(|e| e.into_inner()).push(note.clone());
        let t = Temporary { path: path.clone(), note };
        crate::store::write_own_json(&t.note, &Left { mount: m.id.clone(), path, upload: None }).map_err(no_note)?;
        Ok(t)
    }

    /// `renamed`: the file has its real name now. Else what is left of it goes, over a new connection; when
    /// that can't be done now, the note stays and it is tried again later. Gives the words for a file the
    /// server won't let go of.
    fn done(self, m: &Mount, renamed: bool) -> Option<String> {
        // (One that was there to be removed never got its name: nothing of this send is to be looked for.)
        // When that can't be asked it isn't removed now: gone unseen, it would pass for renamed later.
        let asked = if renamed { Ok(false) } else { there(m, &self.path) };
        let unnamed = asked == Ok(true);
        // (Forgotten before it is removed: an answer to the removal that gets lost must not leave it noted.)
        if unnamed {
            naming("", "");
        }
        let removed = if renamed { Ok(true) } else { asked.and_then(|_| discard(m, &self.path)) };
        if removed == Ok(true) {
            let _ = std::fs::remove_file(&self.note);
            return None;
        }
        ENDED.lock().unwrap_or_else(|e| e.into_inner()).push(self.note.clone());
        let name = self.path.rsplit('/').next().unwrap_or_default();
        (removed == Ok(false)).then(|| format!("The temporary file \"{name}\" could not be removed from the server; remove it there."))
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        WRITING.lock().unwrap_or_else(|e| e.into_inner()).retain(|n| n != &self.note);
    }
}

/// The note of a multipart upload to a bucket, kept from its start until it is completed or aborted: what a
/// stopped server left is aborted by `clean_left`, as the parts would stay (and be paid for) otherwise.
pub(crate) struct Multipart(Temporary);

impl Multipart {
    pub(crate) fn new(mount: &str, path: &str, upload: &str) -> Result<Multipart, String> {
        let id = crate::share::new_token();
        let note = left_dir().join(&id);
        WRITING.lock().unwrap_or_else(|e| e.into_inner()).push(note.clone());
        let t = Temporary { path: path.to_string(), note };
        crate::store::write_own_json(&t.note, &Left { mount: mount.to_string(), path: path.to_string(), upload: Some(upload.to_string()) }).map_err(no_note)?;
        // (An upload in pieces keeps the note's name, to have it aborted as soon as it is given up.)
        WATCH.with(|w| {
            if let Some(w) = w.borrow().as_ref() {
                (w.multipart)(&id);
            }
        });
        Ok(Multipart(t))
    }

    /// `gone`: completed or aborted, nothing of it is left. Else it is tried again later.
    pub(crate) fn ended(self, gone: bool) {
        if gone {
            let _ = std::fs::remove_file(&self.0.note);
        } else {
            ENDED.lock().unwrap_or_else(|e| e.into_inner()).push(self.0.note.clone());
        }
    }
}

/// Aborts now what the note of that name tells of, before the file is sent again. No such note: it was settled.
pub fn settle(m: &Mount, note: &str) -> Result<(), String> {
    let at = left_dir().join(note);
    if !at.is_file() {
        return Ok(());
    }
    let left = crate::store::own_json::<Left>(&at).map_err(|_| "The server can't read its note of the send before this one.".to_string())?;
    if let (MountKind::S3, Some(upload)) = (m.kind, &left.upload) {
        match s3::abort(&m.s3, &left.path, upload) {
            Ok(()) => {
                let _ = std::fs::remove_file(&at);
            }
            // (A key that may never abort: the file is sent all the same. The note stays for the cleaning, and
            // the parts for the bucket's own rule.)
            Err(why) if why == s3::NOT_ALLOWED => {}
            Err(why) => return Err(why),
        }
    }
    Ok(())
}

static AGAIN: (std::sync::Mutex<bool>, std::sync::Condvar) = (std::sync::Mutex::new(false), std::sync::Condvar::new());

/// The upload that note belonged to was cancelled or given up: it is aborted now, by the cleaning thread.
pub fn give_up(note: &str) {
    let at = left_dir().join(note);
    if !at.is_file() {
        return;
    }
    ENDED.lock().unwrap_or_else(|e| e.into_inner()).push(at);
    *AGAIN.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
    AGAIN.1.notify_all();
}

/// (For the cleaning thread.) Waits that long, or until something is given up.
pub fn until_the_next_clean(most: std::time::Duration) {
    let asked = AGAIN.0.lock().unwrap_or_else(|e| e.into_inner());
    let mut asked = AGAIN.1.wait_timeout_while(asked, most, |asked| !*asked).unwrap_or_else(|e| e.into_inner()).0;
    *asked = false;
}

/// (For tests: the notes of multipart uploads of one mount.)
#[cfg(test)]
pub fn test_uploads_noted(mount: &str) -> Vec<String> {
    let all = std::fs::read_dir(left_dir()).into_iter().flatten().flatten();
    all.filter(|e| crate::store::own_json::<Left>(&e.path()).is_ok_and(|l| l.mount == mount && l.upload.is_some())).map(|e| e.file_name().to_string_lossy().to_string()).collect()
}

/// (For tests: makes that note old enough for any clean-up.)
#[cfg(test)]
pub fn test_age(note: &str) {
    let old = std::time::SystemTime::now() - LEFT_FOR * 2;
    std::fs::File::options().write(true).open(left_dir().join(note)).unwrap().set_modified(old).unwrap();
}

/// (For tests: one name to try.)
#[cfg(test)]
pub fn test_candidate(path: &str, other: Option<&str>) -> Candidate {
    Candidate { shown: path.into(), path: path.into(), other: other.map(str::to_string), _mine: Name((crate::share::new_token(), String::new(), String::new())) }
}

/// (For tests: the note a server stopped while sending leaves, made `ago`; gives the temporary file's path.)
#[cfg(test)]
pub fn test_left(m: &Mount, ago: std::time::Duration) -> String {
    let t = Temporary::new(m, "").unwrap();
    std::fs::File::options().write(true).open(&t.note).unwrap().set_modified(std::time::SystemTime::now() - ago).unwrap();
    t.path.clone()
}

/// Removes a temporary file; Ok also when there is none.
fn discard(m: &Mount, path: &str) -> Result<bool, String> {
    match m.kind {
        MountKind::Ftp => ftp::discard(&m.ftp, path),
        MountKind::Smb => smb::discard(&m.smb, path),
        _ => Ok(true),
    }
}

/// Removes the temporary files that a stop or a lost connection left, and aborts such multipart uploads. `mount`: the one of that id, if it is
/// still there (if not, its note goes: nothing can be reached any more). Gives how many notes are settled.
pub fn clean_left(mount: impl Fn(&str) -> Option<Mount>) -> usize {
    let mut gone = 0;
    for item in std::fs::read_dir(left_dir()).into_iter().flatten().flatten() {
        let note = item.path();
        if WRITING.lock().unwrap_or_else(|e| e.into_inner()).contains(&note) {
            continue;
        }
        // (What is written beside first isn't a note yet: taking it would break the send that writes it.)
        if item.file_name().to_string_lossy().contains('.') {
            continue;
        }
        let young = item.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_none_or(|age| age < LEFT_FOR);
        if young && !ENDED.lock().unwrap_or_else(|e| e.into_inner()).contains(&note) {
            continue;
        }
        // (One that can't be read now, for want of a key, is kept.)
        let Ok(left) = crate::store::own_json::<Left>(&note) else { continue };
        let name = left.path.rsplit('/').next().unwrap_or_default();
        if left.upload.is_none() && !is_temporary(name) {
            continue;
        }
        let m = mount(&left.mount);
        // (Tests share one folder of notes: another test's note is left alone.)
        if cfg!(test) && m.is_none() {
            continue;
        }
        let settled = m.is_none_or(|m| match &left.upload {
            Some(upload) => m.kind == MountKind::S3 && s3::abort(&m.s3, &left.path, upload).is_ok(),
            None => {
                // (Not asked, not removed: see `Temporary::done`.)
                let Ok(unnamed) = there(&m, &left.path) else { return false };
                // (An upload in pieces that waits to ask after it: it never got its name. Forgotten before it
                // is removed, as the answer to the removal may get lost.)
                if unnamed {
                    crate::upload_pieces::never_named(&left.mount, &left.path);
                }
                discard(&m, &left.path) == Ok(true)
            }
        });
        if settled && std::fs::remove_file(&note).is_ok() {
            gone += 1;
        }
    }
    gone
}

pub fn make_dir(m: &Mount, path: &str) -> Result<(), String> {
    match m.kind {
        MountKind::Ftp => ftp::make_dir(&m.ftp, path),
        MountKind::S3 => s3::make_dir(&m.s3, path),
        MountKind::Smb => smb::make_dir(&m.smb, path),
        _ => Err(NOT_REMOTE.into()),
    }
}

/// Renames, or moves into another folder of the same mount. A sealed file stays one under its new name.
pub fn rename(m: &Mount, from: &str, to: &str) -> Result<(), String> {
    if is_temporary(split(to).1) {
        return Err(RESERVED.into());
    }
    if !m.sealed {
        return rename_stored(m, from, to);
    }
    if sealed::shown_name(split(to).1).is_some() {
        return Err(sealed::OWN_ENDING.into());
    }
    let (stored, is_sealed) = find(m, from)?;
    // A sealed file keeps the ending under its new name, also one shown with it (a file of the same name
    // without it is there too): without the ending it would never be opened again.
    let to = if is_sealed { format!("{}{}", to.trim_end_matches('/'), sealed::ENDING) } else { to.to_string() };
    rename_stored(m, &stored, &to)
}

fn rename_stored(m: &Mount, from: &str, to: &str) -> Result<(), String> {
    match m.kind {
        MountKind::Ftp => ftp::rename(&m.ftp, from, to),
        MountKind::S3 => s3::rename(&m.s3, from, to),
        MountKind::Smb => smb::rename(&m.smb, from, to),
        _ => Err(NOT_REMOTE.into()),
    }
}

/// Removes a file, or a folder that is empty. There is no trash out there: the page asks first.
pub fn remove(m: &Mount, path: &str, is_dir: bool) -> Result<(), String> {
    if is_dir {
        return remove_stored(m, path, true);
    }
    remove_stored(m, &find(m, path)?.0, false)
}

fn remove_stored(m: &Mount, path: &str, is_dir: bool) -> Result<(), String> {
    match m.kind {
        MountKind::Ftp => ftp::remove(&m.ftp, path, is_dir),
        MountKind::S3 => s3::remove(&m.s3, path, is_dir),
        MountKind::Smb => smb::remove(&m.smb, path, is_dir),
        _ => Err(NOT_REMOTE.into()),
    }
}

/// Where it is, as the control panel shows it: never a password or a key.
pub fn place(m: &Mount) -> String {
    match m.kind {
        MountKind::Ftp => format!(
            "ftp://{}{}{}",
            m.ftp.host,
            if m.ftp.port != 0 && m.ftp.port != ftp::DEFAULT_PORT { format!(":{}", m.ftp.port) } else { String::new() },
            if m.ftp.dir.starts_with('/') { m.ftp.dir.clone() } else { format!("/{}", m.ftp.dir) }
        ),
        MountKind::S3 => s3::place(&m.s3),
        MountKind::Smb => smb::place(&m.smb),
        _ => m.folder.display().to_string(),
    }
}

// ---------------------------------------------------------------------------------------------
// Names and paths
// ---------------------------------------------------------------------------------------------

/// A name from the server made safe to use as a local file name: the last path part only
/// ("../x" gives "x", "dir/" gives "dir"). None for "", "." and "..", and for a name with a
/// backslash, a NUL or any other control character.
pub fn clean_name(name: &str) -> Option<String> {
    if name.chars().any(char::is_control) {
        return None;
    }
    let last = name.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    if last.is_empty() || last == "." || last == ".." || last.contains('\\') {
        return None;
    }
    Some(last.to_string())
}

/// The parts of a mount-relative path; None for any "." or ".." part, a backslash or a control
/// character. Empty parts (a leading, trailing or doubled '/') are dropped, so a path can never
/// become absolute by itself.
pub fn path_parts(path: &str) -> Option<Vec<&str>> {
    if path.contains('\\') || path.chars().any(char::is_control) {
        return None;
    }
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    if parts.iter().any(|part| *part == "." || *part == "..") {
        return None;
    }
    Some(parts)
}

// ---------------------------------------------------------------------------------------------
// The ".part" file of a download
// ---------------------------------------------------------------------------------------------

/// `to` with ".part" after its whole name ("a.txt" gives "a.txt.part").
pub fn part_path(to: &Path) -> Option<PathBuf> {
    let mut name = to.file_name()?.to_os_string();
    name.push(".part");
    Some(to.with_file_name(name))
}

/// The file a download is written to. It is removed when dropped, unless `finish` gave it its
/// real name.
pub struct PartFile {
    file: Option<fs::File>,
    path: PathBuf,
    finished: bool,
}

impl PartFile {
    pub fn create(path: PathBuf) -> io::Result<PartFile> {
        let file = fs::File::create(&path)?;
        Ok(PartFile { file: Some(file), path, finished: false })
    }

    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self.file.as_mut() {
            Some(file) => file.write_all(bytes),
            None => Err(io::ErrorKind::NotFound.into()),
        }
    }

    pub fn finish(mut self, to: &Path) -> io::Result<()> {
        if let Some(mut file) = self.file.take() {
            file.flush()?;
        }
        fs::rename(&self.path, to)?;
        self.finished = true;
        Ok(())
    }
}

impl Drop for PartFile {
    fn drop(&mut self) {
        // Closed first: an open file can't be removed everywhere.
        self.file = None;
        if !self.finished {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_parts_never_lead_out() {
        assert_eq!(path_parts("/a//b/"), Some(vec!["a", "b"]));
        assert_eq!(path_parts(""), Some(vec![]));
        for bad in ["..", "a/../b", "./a", "a\\b", "a\nb", "a\0"] {
            assert_eq!(path_parts(bad), None, "{bad:?}");
        }
    }

    fn entry(name: &str, is_dir: bool, size: u64) -> RemoteEntry {
        RemoteEntry { name: name.into(), is_dir, size, modified: None }
    }

    #[test]
    fn sealed_files_are_shown_by_their_name_and_found_again() {
        let one_block = (sealed::HEADER + 16 + 500) as u64;
        let stored = vec![
            entry("report.pdf.ffenc", false, one_block),
            entry("plain.txt", false, 20),
            // Both kinds of one name: the plain one has the name, the sealed one keeps its whole stored name.
            entry("both.txt", false, 5),
            entry("both.txt.ffenc", false, one_block),
            // A folder is never a sealed file, whatever its name; nor is a name that is only the ending.
            entry("folder.ffenc", true, 0),
            entry(".ffenc", false, 3),
            // Too short to be sealed: its size is shown as it is.
            entry("short.ffenc", false, 10),
        ];
        let seen: Vec<(String, u64)> = shown(stored.clone()).into_iter().map(|e| (e.name, e.size)).collect();
        assert_eq!(seen, vec![("report.pdf".into(), 500), ("plain.txt".into(), 20), ("both.txt".into(), 5), ("both.txt.ffenc".into(), one_block), ("folder.ffenc".into(), 0), (".ffenc".into(), 3), ("short".into(), 10)]);
        assert_eq!(stored_name(&stored, "report.pdf"), Some(("report.pdf.ffenc".into(), true)));
        assert_eq!(stored_name(&stored, "plain.txt"), Some(("plain.txt".into(), false)));
        assert_eq!(stored_name(&stored, "both.txt"), Some(("both.txt".into(), false)));
        assert_eq!(stored_name(&stored, "both.txt.ffenc"), Some(("both.txt.ffenc".into(), true)));
        assert_eq!(stored_name(&stored, "folder.ffenc"), Some(("folder.ffenc".into(), false)));
        assert_eq!(stored_name(&stored, "folder"), None, "a folder isn't found without its ending");
        assert_eq!(stored_name(&stored, "nothing"), None);
        assert_eq!((split("a/b/c.txt"), split("c.txt"), split("a/b/")), (("a/b", "c.txt"), ("", "c.txt"), ("a", "b")));
        assert_eq!((join("", "x"), join("a/b", "x"), join("/", "x")), ("x".to_string(), "a/b/x".to_string(), "x".to_string()));
    }

    #[test]
    fn a_remote_mount_is_never_a_folder_of_this_computer() {
        for kind in [MountKind::Ftp, MountKind::S3, MountKind::Smb] {
            assert!(kind.is_remote());
        }
        for kind in [MountKind::Folder, MountKind::Nfs] {
            assert!(!kind.is_remote());
        }
    }
}
