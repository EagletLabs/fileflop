//! Uploads in pieces (upload_pieces.rs, plan 051): through the whole server (from
//! `the_server_lets_in_only_who_signed_in`, after the quotas), and an encrypted place with a server of its own.

use crate::tests::ask;
use fileflop_shared::api::{OpResult, Room, State, CHANGE_HEADER};
use fileflop_shared::pieces::Held;
use std::io::{Read, Write};
use std::path::Path;
use std::time::{Duration, SystemTime};

/// A piece whose connection breaks off: says `said` bytes, sends `sent` of them, and closes.
fn cut_piece(port: u16, path: &str, cookie: &str, said: usize, sent: &[u8]) -> u16 {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    let head = format!("POST {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {said}\r\nCookie: {cookie}\r\n{CHANGE_HEADER}: 1\r\n\r\n");
    s.write_all(head.as_bytes()).unwrap();
    s.write_all(sent).unwrap();
    let _ = s.shutdown(std::net::Shutdown::Write);
    let mut buf = Vec::new();
    let _ = s.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0)
}

pub(crate) fn pieces_hold(port: u16, root: &Path, home: &str, session: &str, member: &str) {
    let admin = [("Cookie", session), (CHANGE_HEADER, "admin-page")];
    let riley = [("Cookie", member), (CHANGE_HEADER, "riley-page")];
    let text = |b: &[u8]| String::from_utf8_lossy(b).to_string();
    let parts = root.join("data/parts");
    let start = |who: &[(&str, &str)], place: &str, rest: &str| {
        let (status, _, b) = ask(port, "POST", &format!("/api/upload/start?root={place}&dir=/&{rest}"), who, b"");
        (status, serde_json::from_slice::<Held>(&b).unwrap_or_default(), text(&b))
    };
    let piece = |who: &[(&str, &str)], id: &str, at: u64, bytes: &[u8]| {
        let (status, _, b) = ask(port, "POST", &format!("/api/upload/piece?id={id}&at={at}"), who, bytes);
        (status, serde_json::from_slice::<Held>(&b).map(|h| h.have).unwrap_or(u64::MAX), text(&b))
    };
    let finish = |who: &[(&str, &str)], id: &str| {
        let (status, _, b) = ask(port, "POST", &format!("/api/upload/finish?id={id}"), who, b"");
        (status, text(&b))
    };
    let drop_it = |who: &[(&str, &str)], id: &str| ask(port, "POST", &format!("/api/upload/drop?id={id}"), who, b"").0;
    let admin_home = {
        let state: State = serde_json::from_slice(&ask(port, "GET", "/api/state", &[("Cookie", session)], b"").2).unwrap();
        state.roots.iter().find(|r| r.id == home).map(|r| r.id.clone()).unwrap()
    };
    let real_home = {
        let (_, _, b) = ask(port, "GET", &format!("/api/list?root={home}&path=/"), &[("Cookie", session)], b"");
        assert!(!b.is_empty());
        let a: crate::accounts::Accounts = crate::accounts::Accounts::load_checked().unwrap();
        let id = home.trim_start_matches("home-");
        a.users.iter().find(|u| u.id == id).unwrap().home.canonicalize().unwrap()
    };
    // (Pieces bigger than what a request carries with its head, as real ones are.)
    let bytes: Vec<u8> = (0..40_000u32).map(|i| (i * 7 % 251) as u8).collect();

    // ── A file in pieces arrives byte for byte; a piece at the wrong offset is told where the server is ──
    let (status, h, b) = start(&admin, &admin_home, "name=Pieces.bin&size=40000&changed=1700000000000&notes=no");
    assert!(status == 200 && h.have == 0 && h.id.len() == crate::share::TOKEN_LENGTH, "{status} {b}");
    let id = h.id.clone();
    assert!(parts.join(home.trim_start_matches("home-")).join(&id).is_file(), "kept in the parts folder");
    assert_eq!(piece(&admin, &id, 0, &bytes[..15_000]).0, 200);
    let (status, have, b) = piece(&admin, &id, 0, &bytes[..15_000]);
    assert_eq!((status, have), (409, 15_000), "the same piece again: told what is there ({b})");
    let (status, have, _) = piece(&admin, &id, 20_000, &bytes[20_000..]);
    assert_eq!((status, have), (409, 15_000), "a piece further on");
    assert_eq!(piece(&admin, &id, 15_000, &bytes[15_000..35_000]).1, 35_000);
    let (status, b) = finish(&admin, &id);
    assert_eq!(status, 409, "not all there: refused ({b})");
    assert_eq!(serde_json::from_slice::<Held>(b.as_bytes()).unwrap().have, 35_000);
    let (status, _, b) = piece(&admin, &id, 35_000, &[&bytes[35_000..], b"more"].concat());
    assert!(status == 400 && b.contains("more than the size"), "never past the size promised: {status} {b}");
    assert_eq!(piece(&admin, &id, 35_000, &bytes[35_000..]).1, 40_000);
    let (status, b) = finish(&admin, &id);
    assert_eq!(status, 200, "{b}");
    let r: OpResult = serde_json::from_slice(b.as_bytes()).unwrap();
    assert_eq!((r.text.as_str(), r.select.clone()), ("Added \"Pieces.bin\"", vec![std::path::PathBuf::from("/Pieces.bin")]));
    assert_eq!(std::fs::read(real_home.join("Pieces.bin")).unwrap(), bytes, "byte for byte");
    assert!(!parts.join(home.trim_start_matches("home-")).join(&id).exists(), "nothing left in the parts folder");
    // Its answer was lost and it is asked again: the same answer, the file once.
    assert_eq!(finish(&admin, &id), (200, b.clone()));
    assert!(!real_home.join("Pieces (2).bin").exists());

    // ── The same name again: kept both, as an upload does ──
    let (_, h, _) = start(&admin, &admin_home, "name=Pieces.bin&size=3&changed=1");
    assert_eq!(piece(&admin, &h.id, 0, b"abc").1, 3);
    let (status, b) = finish(&admin, &h.id);
    assert!(status == 200 && b.contains("Pieces (2).bin"), "{b}");
    assert_eq!(std::fs::read(real_home.join("Pieces (2).bin")).unwrap(), b"abc");

    // ── A piece cut off: what arrived is kept, and starting again goes on from there ──
    let ask_again = "name=Cut.bin&size=40000&changed=1700000000123";
    let (_, h, _) = start(&admin, &admin_home, ask_again);
    let status = cut_piece(port, &format!("/api/upload/piece?id={}&at=0", h.id), session, 20_000, &bytes[..8_000]);
    assert!(status == 400 || status == 0, "{status}");
    let (status, again, _) = start(&admin, &admin_home, ask_again);
    assert_eq!((status, again.id.as_str(), again.have), (200, h.id.as_str(), 8_000), "the same upload, with what arrived");
    let (_, other, _) = start(&admin, &admin_home, "name=Cut.bin&size=40000&changed=1700000000999");
    assert_ne!(other.id, h.id, "another time changed: another upload");
    assert_eq!(drop_it(&admin, &other.id), 200);
    assert_eq!(piece(&admin, &h.id, 8_000, &bytes[8_000..]).1, 40_000);
    assert_eq!(finish(&admin, &h.id).0, 200);
    assert_eq!(std::fs::read(real_home.join("Cut.bin")).unwrap(), bytes);

    // ── A piece whose connection went silent is taken over after a while; what it sends later isn't kept ──
    let (_, h, _) = start(&admin, &admin_home, "name=Silent.bin&size=40000&changed=5");
    let mut silent = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    let head = format!("POST /api/upload/piece?id={}&at=0 HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: 40000\r\nCookie: {session}\r\n{CHANGE_HEADER}: 1\r\n\r\n", h.id);
    silent.write_all(head.as_bytes()).unwrap();
    silent.write_all(&bytes[..10_000]).unwrap();
    silent.flush().unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let (status, _, b) = piece(&admin, &h.id, 10_000, &bytes[10_000..]);
    assert_eq!(status, 503, "not while the other piece still moves: {b}");
    std::thread::sleep(crate::upload_pieces::STALLED + Duration::from_millis(300));
    let (_, again, _) = start(&admin, &admin_home, "name=Silent.bin&size=40000&changed=5");
    assert_eq!(again.have, 10_000);
    assert_eq!(piece(&admin, &h.id, 10_000, &bytes[10_000..]).1, 40_000, "taken over");
    let _ = silent.write_all(&[b'X'; 30_000]);
    let _ = silent.shutdown(std::net::Shutdown::Write);
    let _ = silent.read_to_end(&mut Vec::new());
    assert_eq!(finish(&admin, &h.id).0, 200);
    assert_eq!(std::fs::read(real_home.join("Silent.bin")).unwrap(), bytes, "nothing of the silent one after it was taken over");

    // ── Only the person's own; only signed in, with the header ──
    let (_, h, _) = start(&admin, &admin_home, "name=Mine.bin&size=4&changed=1");
    assert_eq!(piece(&riley, &h.id, 0, b"evil").0, 404, "another person's id isn't there");
    assert_eq!(finish(&riley, &h.id).0, 404);
    assert_eq!(drop_it(&riley, &h.id), 404);
    assert_eq!(piece(&riley, "../../config/accounts", 0, b"x").0, 404);
    assert_eq!(ask(port, "POST", &format!("/api/upload/piece?id={}&at=0", h.id), &[("Cookie", session)], b"evil").0, 403, "without the header");
    assert_eq!(ask(port, "POST", &format!("/api/upload/piece?id={}&at=0", h.id), &[(CHANGE_HEADER, "1")], b"evil").0, 401, "not signed in");
    assert_eq!(start(&riley, &admin_home, "name=x.bin&size=4&changed=1").0, 404, "not riley's place");
    assert_eq!(start(&admin, &admin_home, "name=..&size=4").0, 400);
    assert_eq!(start(&admin, &admin_home, "name=a%2Fb&size=4").0, 400);
    // Never outside the place, links followed: at the start, and again at the finish.
    let outside = root.join("outside-pieces");
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, real_home.join("Away")).unwrap();
    assert_eq!(start(&admin, &admin_home, "name=x.bin&size=4&changed=1").0, 200);
    assert_eq!(ask(port, "POST", &format!("/api/upload/start?root={admin_home}&dir=%2FAway&name=x.bin&size=4"), &admin, b"").0, 404, "a link out of the place");
    std::fs::create_dir_all(real_home.join("Later")).unwrap();
    let (status, later, _) = {
        let (status, _, b) = ask(port, "POST", &format!("/api/upload/start?root={admin_home}&dir=%2FLater&name=x.bin&size=4"), &admin, b"");
        (status, serde_json::from_slice::<Held>(&b).unwrap_or_default(), ())
    };
    assert_eq!(status, 200);
    piece(&admin, &later.id, 0, b"evil");
    std::fs::remove_dir(real_home.join("Later")).unwrap();
    std::os::unix::fs::symlink(&outside, real_home.join("Later")).unwrap();
    assert_eq!(finish(&admin, &later.id).0, 404, "the folder became a link out of the place meanwhile");
    assert!(std::fs::read_dir(&outside).unwrap().next().is_none(), "nothing written outside");
    assert_eq!(drop_it(&admin, &later.id), 200);
    let _ = std::fs::remove_file(real_home.join("Later"));
    let _ = std::fs::remove_file(real_home.join("Away"));
    assert_eq!(start(&admin, &admin_home, "name=x.bin&size=4&sub=..").0, 400);
    assert_eq!(start(&admin, &admin_home, "name=x.bin").0, 400, "a size is promised");
    assert_eq!(start(&admin, &admin_home, "name=x.bin&size=4&into=scratchpad").0, 400, "pasted files go in one request");
    // Cancel: the bytes go, the id with them.
    assert_eq!(piece(&admin, &h.id, 0, b"mi").1, 2);
    assert_eq!(drop_it(&admin, &h.id), 200);
    assert!(!parts.join(home.trim_start_matches("home-")).join(&h.id).exists());
    assert_eq!(piece(&admin, &h.id, 2, b"ne").0, 404);
    assert!(!real_home.join("Mine.bin").exists());

    // ── A file of a folder uploaded: its folders are made at the finish ──
    let (_, h, _) = start(&admin, &admin_home, "name=Deep.bin&size=2&sub=Trip%2FDay%201");
    assert!(!real_home.join("Trip").exists(), "nothing made before the file is whole");
    piece(&admin, &h.id, 0, b"ok");
    assert_eq!(finish(&admin, &h.id).0, 200);
    assert_eq!(std::fs::read(real_home.join("Trip/Day 1/Deep.bin")).unwrap(), b"ok");

    // ── Quota: the whole size at the start; what is held in pieces counts, also at every piece ──
    let riley_home = {
        let state: State = serde_json::from_slice(&ask(port, "GET", "/api/state", &[("Cookie", member)], b"").2).unwrap();
        state.roots.iter().find(|r| r.kind == fileflop_shared::api::RootKind::Home).unwrap().id.clone()
    };
    let room = || serde_json::from_slice::<Room>(&ask(port, "GET", &format!("/api/room?root={riley_home}"), &[("Cookie", member)], b"").2).unwrap();
    let admin_json = [("Cookie", session), (CHANGE_HEADER, "admin-page"), ("Content-Type", "application/json")];
    let used = room().used.unwrap_or(0);
    let mb = used / 1_000_000 + 3;
    assert_eq!(ask(port, "POST", "/api/admin", &admin_json, format!(r#"{{"SetHomeQuota":{{"mb":{mb}}}}}"#).as_bytes()).0, 200);
    let left = mb * 1_000_000 - room().used.unwrap();
    let (status, _, b) = start(&riley, &riley_home, &format!("name=Huge.bin&size={}", left + 1));
    assert!(status == 403 && b.contains("doesn't fit"), "the whole size at the start: {status} {b}");
    let (status, a, _) = start(&riley, &riley_home, "name=A.bin&size=1500000");
    assert_eq!(status, 200);
    assert_eq!(piece(&riley, &a.id, 0, &vec![b'a'; 1_000_000]).1, 1_000_000);
    let (status, _, b) = start(&riley, &riley_home, &format!("name=B.bin&size={}", left - 1_000_000 + 1));
    assert!(status == 403 && b.contains("doesn't fit"), "what is held in pieces counts: {status} {b}");
    let (status, _, b) = ask(port, "POST", &format!("/api/upload?root={riley_home}&dir=/&name=Filler.bin"), &riley, &vec![b'f'; (left - 1_400_000) as usize]);
    assert_eq!(status, 200, "{}", text(&b));
    let (status, have, b) = piece(&riley, &a.id, 1_000_000, &vec![b'a'; 500_000]);
    assert!(status == 403 && b.contains("doesn't fit"), "mid-way: {status} {b}");
    let riley_parts = parts.join(riley_home.trim_start_matches("home-"));
    assert_eq!(std::fs::metadata(riley_parts.join(&a.id)).unwrap().len(), 1_000_000, "nothing of the refused piece ({have})");
    assert_eq!(start(&riley, &riley_home, "name=A.bin&size=1500000").0, 403, "nor does it fit when asked again");
    assert_eq!(drop_it(&riley, &a.id), 200);
    let _ = ask(port, "POST", "/api/op", &[("Cookie", member), (CHANGE_HEADER, "riley-page"), ("Content-Type", "application/json")], format!(r#"{{"root":"{riley_home}","op":{{"Delete":{{"paths":["/Filler.bin"]}}}}}}"#).as_bytes());
    assert_eq!(ask(port, "POST", "/api/admin", &admin_json, br#"{"SetHomeQuota":{"mb":0}}"#).0, 200);

    // ── At most 20 unfinished each: the oldest goes ──
    let ids: Vec<String> = (0..21).map(|i| start(&riley, &riley_home, &format!("name=n{i}.bin&size=9&changed={i}")).1.id).collect();
    assert!(!riley_parts.join(&ids[0]).exists() && riley_parts.join(&ids[1]).exists() && riley_parts.join(&ids[20]).exists());
    for id in &ids[1..] {
        assert_eq!(drop_it(&riley, id), 200);
    }

    // ── Untouched for three days: removed (at the start of the server and every hour) ──
    let (_, old, _) = start(&riley, &riley_home, "name=Old.bin&size=9");
    let (_, fresh, _) = start(&riley, &riley_home, "name=Fresh.bin&size=9");
    let long_ago = SystemTime::now() - crate::upload_pieces::UNTOUCHED - Duration::from_secs(60);
    for f in [riley_parts.join(&old.id), riley_parts.join(format!("{}.json", old.id))] {
        std::fs::File::options().write(true).open(&f).unwrap().set_modified(long_ago).unwrap();
    }
    std::fs::write(riley_parts.join("stray.tmp"), b"left by a stop").unwrap();
    std::fs::File::options().write(true).open(riley_parts.join("stray.tmp")).unwrap().set_modified(long_ago).unwrap();
    assert!(crate::upload_pieces::clean(SystemTime::now()) >= 2);
    assert!(!riley_parts.join(&old.id).exists() && !riley_parts.join(format!("{}.json", old.id)).exists() && !riley_parts.join("stray.tmp").exists());
    assert!(riley_parts.join(&fresh.id).exists(), "a fresh one stays");
    assert_eq!(drop_it(&riley, &fresh.id), 200);

    // ── Files up to 32 MB still go in one request; nothing of the parts folder is ever a place ──
    let (status, _, _) = ask(port, "POST", &format!("/api/upload?root={admin_home}&dir=/&name=Whole.bin"), &admin, b"whole");
    assert_eq!(status, 200);
    assert!(crate::store::own_folders().contains(&crate::store::parts_dir()));
}

// ───────────────────────── an encrypted place ─────────────────────────

#[test]
fn an_upload_in_pieces_into_an_encrypted_place_is_encrypted_when_whole_and_nothing_readable_is_left() {
    use crate::accounts::{Accounts, Role};
    use crate::sealed::{self, Key, Keys};
    use crate::upload_pieces::{add, begin, cancel, end, Ask};
    let d = std::env::temp_dir().join(format!("fileflop-test-{}-pieces-sealed", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("data")).unwrap();
    let d = d.canonicalize().unwrap();
    crate::store::TEST_ROOT.with(|r| *r.borrow_mut() = Some(d.join("data")));
    fileflop_shared::meta::set_own_io(fileflop_shared::meta::OwnIo { read: sealed::own_text_checked, write: |p, text| sealed::own_write(p, text.as_bytes()) });
    sealed::set_keys(Keys::of(Key::from_bytes([9u8; 32])));
    let mut a = Accounts::default();
    let alice = a.add_user("alice", "Alice", None, Role::Admin, None, &crate::store::homes_dir()).unwrap();
    std::fs::create_dir_all(&alice.home).unwrap();
    (a.encrypt_own, a.sealed_own) = (true, true);
    a.save().unwrap();
    a.sync_sealed_roots();
    let app = crate::http::App {
        accounts: crate::http::Lock::new(a),
        settings: crate::http::Lock::new(Default::default()),
        sessions: crate::http::Lock::new(Default::default()),
        pending: crate::http::Lock::new(Default::default()),
        found: Default::default(),
        hub: Default::default(),
        pads: Default::default(),
        web_dir: std::path::PathBuf::new(),
        public_url: "http://localhost:8080".into(),
        mail: Default::default(),
        search: Default::default(),
        convert: Default::default(),
        keys: Default::default(),
    };
    let home = alice.home.canonicalize().unwrap();
    let root = format!("home-{}", alice.id);
    let marker = b"READABLE-WORDS-OF-THE-FILM ";
    let film: Vec<u8> = marker.iter().copied().cycle().take(3_000_000).collect();
    let ask = |name: &str| Ask { root: root.clone(), dir: "/".into(), name: name.into(), size: film.len() as u64, changed: 7, ..Default::default() };
    // Switching off folder uploads also stops pieces of an upload already in progress.
    let folder = Ask { sub: "Trip".into(), ..ask("Stop.mov") };
    let stopped = begin(&app, &alice, folder).unwrap_or_else(|_| panic!("started"));
    app.settings.lock().unwrap().folder_uploads = false;
    let denied = add(&app, &alice, &stopped.id, 0, Some(1), &mut &film[..1]);
    assert_eq!(denied.err().map(|a| a.status_code().0), Some(403));
    app.settings.lock().unwrap().folder_uploads = true;
    cancel(&alice, &stopped.id).unwrap_or_else(|_| panic!("cancel"));

    let held = begin(&app, &alice, ask("Film.mov")).unwrap_or_else(|_| panic!("started"));
    let mut at = 0u64;
    for chunk in film.chunks(1_000_000) {
        at = add(&app, &alice, &held.id, at, Some(chunk.len() as u64), &mut &chunk[..]).unwrap_or_else(|_| panic!("a piece")).have;
    }
    assert_eq!(at, film.len() as u64);
    let parts = crate::store::parts_dir().join(&alice.id);
    let staged = parts.join(&held.id);
    for offset in ["0", "1000000", "2000000"] {
        let bytes = std::fs::read(staged.join(offset)).unwrap();
        assert!(bytes.starts_with(b"FFENC1"));
        assert!(!bytes.windows(marker.len()).any(|w| w == marker));
    }
    assert_eq!(begin(&app, &alice, ask("Film.mov")).unwrap_or_else(|_| panic!("resume")).have, at);
    let done = end(&app, &alice, &held.id, "page").unwrap_or_else(|a| panic!("finished: {}", a.status_code().0));
    assert_eq!(done.text, "Added \"Film.mov\"");
    let made = home.join("Film.mov.ffenc");
    assert!(std::fs::read(&made).unwrap().starts_with(b"FFENC1\n\0"), "encrypted on the disk");
    assert_eq!(sealed::read_any(&made, 1 << 30).unwrap_or_default(), film, "and opened whole");
    assert!(!home.join("Film.mov").exists());
    let readable = |dir: &Path| {
        let mut found = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            for item in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = item.path();
                if p.is_dir() {
                    stack.push(p);
                } else if std::fs::read(&p).is_ok_and(|b| b.windows(marker.len()).any(|w| w == marker)) {
                    found.push(p);
                }
            }
        }
        found
    };
    assert_eq!(readable(&d), Vec::<std::path::PathBuf>::new(), "no readable copy anywhere");
    assert_eq!(std::fs::read_dir(&parts).map(|r| r.count()).unwrap_or(0), 0, "nothing left in the parts folder");

    // A finish asked again while one is putting the file in place waits, also past the time a piece is
    // taken over; then it gets the same answer, and the file is there once.
    let held = begin(&app, &alice, ask("Twice.mov")).unwrap_or_else(|_| panic!("started"));
    add(&app, &alice, &held.id, 0, None, &mut &film[..]).unwrap_or_else(|_| panic!("a piece"));
    {
        let busy = crate::upload_pieces::Turn::take(&format!("{}/{}", alice.id, held.id), true).unwrap_or_else(|_| panic!("a turn"));
        std::thread::sleep(crate::upload_pieces::STALLED + Duration::from_millis(200));
        assert_eq!(end(&app, &alice, &held.id, "page").map(|_| ()).map_err(|a| a.status_code().0), Err(503));
        drop(busy);
    }
    let mut meta = fileflop_shared::meta::Meta::default();
    meta.notes.insert("Film.mov".into(), "Private note".into());
    meta.save(&home).unwrap();
    let first = end(&app, &alice, &held.id, "page").unwrap_or_else(|_| panic!("finished"));
    let again = end(&app, &alice, &held.id, "page").unwrap_or_else(|_| panic!("asked again"));
    assert!(!first.meta.notes.is_empty());
    assert!(again.meta.notes.is_empty(), "retries must not replay old folder metadata");
    assert_eq!((first.text.as_str(), again.text.as_str()), ("Added \"Twice.mov\"", "Added \"Twice.mov\""));
    assert!(home.join("Twice.mov.ffenc").is_file() && !home.join("Twice (2).mov.ffenc").exists());

    // A receipt write failure still permits a retry without retaining folder metadata.
    let held = begin(&app, &alice, Ask { size: 1, ..ask("Fallback.mov") }).unwrap_or_else(|_| panic!("started"));
    add(&app, &alice, &held.id, 0, Some(1), &mut &film[..1]).unwrap_or_else(|_| panic!("a piece"));
    let receipts = crate::store::parts_dir().join(".completed");
    let backup = receipts.with_extension("bak");
    std::fs::rename(&receipts, &backup).unwrap();
    std::fs::write(&receipts, b"blocked").unwrap();
    let first = end(&app, &alice, &held.id, "").unwrap_or_else(|_| panic!("finish"));
    let again = end(&app, &alice, &held.id, "").unwrap_or_else(|_| panic!("retry"));
    assert_eq!(first.select, again.select);
    assert!(again.meta.notes.is_empty());
    std::fs::remove_file(&receipts).unwrap();
    std::fs::rename(backup, receipts).unwrap();

    // A temporary assembly failure keeps sealed pieces available for retry.
    let held = begin(&app, &alice, ask("Broken.mov")).unwrap_or_else(|_| panic!("started"));
    add(&app, &alice, &held.id, 0, None, &mut &film[..]).unwrap_or_else(|_| panic!("a piece"));
    std::fs::create_dir_all(parts.join(format!("{}.sealing", held.id))).unwrap();
    assert!(end(&app, &alice, &held.id, "page").is_err());
    assert!(parts.join(&held.id).is_dir());
    let _ = std::fs::remove_dir_all(parts.join(format!("{}.sealing", held.id)));
    assert!(end(&app, &alice, &held.id, "").is_ok());
    assert_eq!(readable(&d), Vec::<std::path::PathBuf>::new());

    // Identical metadata cannot join two different files. Reject wrong bytes before publication.
    use sha2::{Digest, Sha256};
    let mut good = ask("Check.mov");
    good.digest = format!("{:x}", Sha256::digest(&film));
    let mut other = good.clone();
    other.digest = "0".repeat(64);
    let held = begin(&app, &alice, good).unwrap_or_else(|_| panic!("good"));
    let bad = begin(&app, &alice, other).unwrap_or_else(|_| panic!("other"));
    assert_ne!(bad.id, held.id);
    for id in [&bad.id, &held.id] {
        add(&app, &alice, id, 0, None, &mut &film[..]).unwrap_or_else(|_| panic!("piece"));
    }
    assert_eq!(end(&app, &alice, &bad.id, "").err().unwrap().status_code().0, 422);
    assert!(!home.join("Check.mov.ffenc").exists());
    assert!(end(&app, &alice, &held.id, "").is_ok());

    // Cancelled: nothing readable left either.
    let held = begin(&app, &alice, ask("Gone.mov")).unwrap_or_else(|_| panic!("started"));
    add(&app, &alice, &held.id, 0, Some(1000), &mut &film[..1000]).unwrap_or_else(|_| panic!("a piece"));
    assert!(cancel(&alice, &held.id).is_ok());
    assert_eq!(readable(&d), Vec::<std::path::PathBuf>::new());

    crate::model::set_sealed_roots(sealed::owner(), Vec::new());
    crate::store::TEST_ROOT.with(|r| *r.borrow_mut() = None);
    let _ = std::fs::remove_dir_all(&d);
}

/// Onto encrypting storage outside: the pieces wait sealed, and what is sent on is one sealed file.
#[test]
fn an_upload_in_pieces_onto_encrypting_storage_waits_sealed_and_arrives_sealed() {
    use crate::accounts::{Accounts, Mount, MountKind, Role};
    use crate::sealed::{self, Key, Keys};
    use crate::upload_pieces::{add, begin, ended, Ask, Ended, ONTO};
    let d = std::env::temp_dir().join(format!("fileflop-test-{}-pieces-onto", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("data")).unwrap();
    let d = d.canonicalize().unwrap();
    crate::store::TEST_ROOT.with(|r| *r.borrow_mut() = Some(d.join("data")));
    sealed::set_keys(Keys::of(Key::from_bytes([9u8; 32])));
    let server = crate::ftp::tests::StandIn::start();
    let mut a = Accounts::default();
    let alice = a.add_user("alice", "Alice", None, Role::Admin, None, &crate::store::homes_dir()).unwrap();
    let ftp = crate::ftp::Target { host: "127.0.0.1".into(), port: server.port(), user: crate::ftp::tests::StandIn::USER.into(), password: crate::ftp::tests::StandIn::PASSWORD.into(), dir: String::new(), outside_only: false };
    a.mounts.push(Mount { id: "m1".into(), name: "Server".into(), kind: MountKind::Ftp, folder: Default::default(), nfs_source: String::new(), ftp, s3: Default::default(), smb: Default::default(), encrypt: true, sealed: true, writable: true, everyone: true, owner: String::new(), groups: Vec::new() });
    a.save().unwrap();
    let app = bare_app(a);
    let body = b"nobody but Fileflop reads this".repeat(20_000);
    let ask = Ask { root: format!("{ONTO}m1"), name: "secret.txt".into(), size: body.len() as u64, ..Default::default() };
    let held = begin(&app, &alice, ask).map_err(|e| e.status_code()).unwrap();
    for (at, end) in [(0, 100_000), (100_000, body.len())] {
        add(&app, &alice, &held.id, at as u64, Some((end - at) as u64), &mut &body[at..end]).map_err(|e| e.status_code()).unwrap();
    }
    let parts = crate::store::parts_dir().join(&alice.id).join(&held.id);
    for piece in std::fs::read_dir(&parts).unwrap().flatten() {
        let bytes = std::fs::read(piece.path()).unwrap();
        assert!(!bytes.windows(20).any(|w| w == &body[..20]), "a piece waits readable");
    }
    let result = loop {
        match ended(&app, &alice, &held.id, "").map_err(|e| e.status_code()).unwrap() {
            Ended::Done(result) => break result,
            Ended::Passing(_) => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    };
    assert!(result.text.contains("secret.txt"), "{}", result.text);
    let stored = server.dir().join("secret.txt.ffenc");
    assert!(!std::fs::read(&stored).unwrap().windows(20).any(|w| w == &body[..20]));
    let mut read = Vec::new();
    std::io::Read::read_to_end(&mut sealed::open_path(&stored, &app.keys).unwrap_or_else(|_| panic!("not opened")).0, &mut read).unwrap();
    assert_eq!(read, body);
    assert!(!parts.exists(), "nothing stays here");
    let _ = std::fs::remove_dir_all(&d);
}

/// An app without a running server, for calls made on the test's own thread.
fn bare_app(a: crate::accounts::Accounts) -> crate::http::App {
    use crate::sealed::{Key, Keys};
    crate::http::App {
        accounts: crate::http::Lock::new(a),
        settings: crate::http::Lock::new(Default::default()),
        sessions: crate::http::Lock::new(Default::default()),
        pending: crate::http::Lock::new(Default::default()),
        found: Default::default(),
        hub: Default::default(),
        pads: Default::default(),
        web_dir: std::path::PathBuf::new(),
        public_url: "http://localhost:8080".into(),
        mail: Default::default(),
        search: Default::default(),
        convert: Default::default(),
        keys: Keys::of(Key::from_bytes([9u8; 32])),
    }
}

#[test]
fn uploads_in_pieces_never_fill_the_disk_and_one_left_alone_holds_no_room() {
    use crate::accounts::{Accounts, Mount, MountKind, Role};
    use crate::sealed::{self, Key, Keys};
    use crate::upload_pieces::{add, begin, cancel, Ask, DISK, ONTO};
    const MB: u64 = 1_000_000;
    let d = std::env::temp_dir().join(format!("fileflop-test-{}-pieces-disk", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("data")).unwrap();
    let d = d.canonicalize().unwrap();
    crate::store::TEST_ROOT.with(|r| *r.borrow_mut() = Some(d.join("data")));
    sealed::set_keys(Keys::of(Key::from_bytes([9u8; 32])));
    let mut a = Accounts::default();
    let alice = a.add_user("alice", "Alice", None, Role::Admin, None, &crate::store::homes_dir()).unwrap();
    let riley = a.add_user("riley", "Riley", None, Role::Member, None, &crate::store::homes_dir()).unwrap();
    for (id, encrypt) in [("plain", false), ("sealing", true)] {
        a.mounts.push(Mount { id: id.into(), name: id.into(), kind: MountKind::Ftp, folder: Default::default(), nfs_source: String::new(), ftp: Default::default(), s3: Default::default(), smb: Default::default(), encrypt, sealed: encrypt, writable: true, everyone: true, owner: String::new(), groups: Vec::new() });
    }
    a.save().unwrap();
    let app = bare_app(a);
    let ask = |mount: &str, name: &str, size: u64| Ask { root: format!("{ONTO}{mount}"), name: name.into(), size, ..Default::default() };
    let status = |a: tiny_http::Response<std::io::Cursor<Vec<u8>>>| a.status_code().0;
    // A disk of 1000 MB, of which 100 MB is kept free, with 400 MB free.
    DISK.set(Some((400 * MB, 1000 * MB)));
    assert_eq!(begin(&app, &alice, ask("plain", "huge", 301 * MB)).map(|_| ()).map_err(status), Err(507));
    // Encrypted, it needs its size twice; two that don't both fit are never both let in.
    let first = begin(&app, &alice, ask("sealing", "one", 100 * MB)).map_err(status).unwrap();
    assert_eq!(begin(&app, &riley, ask("sealing", "two", 100 * MB)).map(|_| ()).map_err(status), Err(507), "what another still needs counts");
    let small = begin(&app, &riley, ask("plain", "small", 90 * MB)).map_err(status).unwrap();
    assert!(cancel(&riley, &small.id).is_ok());
    // Left alone, it holds no room for others; going on, it is let in again only when all of it fits.
    let dir = crate::store::parts_dir().join(&alice.id);
    let age = || {
        for p in [dir.join(&first.id), dir.join(format!("{}.json", first.id))] {
            std::fs::File::open(p).unwrap().set_modified(SystemTime::now() - Duration::from_secs(3600)).unwrap();
        }
    };
    age();
    let two = begin(&app, &riley, ask("sealing", "two", 100 * MB)).map_err(status).unwrap();
    let piece = |at: u64| add(&app, &alice, &first.id, at, Some(3), &mut &b"abc"[..]).map(|h| h.have).map_err(status);
    assert_eq!(piece(0), Err(507));
    assert_eq!(begin(&app, &alice, ask("sealing", "one", 100 * MB)).map(|h| h.have).map_err(status), Err(507));
    // The other one dropped: its room is free, and this one goes on.
    assert!(cancel(&riley, &two.id).is_ok());
    assert_eq!(begin(&app, &alice, ask("sealing", "one", 100 * MB)).map(|h| h.id).map_err(status), Ok(first.id.clone()));
    assert_eq!(piece(0), Ok(3));
    // Never into what is kept free, also while pieces come.
    DISK.set(Some((100 * MB, 1000 * MB)));
    assert_eq!(piece(3), Err(507));
    // Left alone and then without room: said that what was sent stays.
    age();
    let refused = add(&app, &alice, &first.id, 3, Some(3), &mut &b"abc"[..]).map(|_| ()).unwrap_err();
    let mut words = String::new();
    refused.into_reader().read_to_string(&mut words).unwrap();
    assert!(words.contains("What was sent is kept."), "{words}");
    assert!(cancel(&alice, &first.id).is_ok());
    DISK.set(None);
    let _ = std::fs::remove_dir_all(&d);
}

/// An administrator "alice" with one external storage "m1", all in a folder of this test's own.
fn with_storage(test: &str, m: crate::accounts::Mount) -> (std::path::PathBuf, crate::http::App, crate::accounts::User) {
    use crate::accounts::{Accounts, Role};
    let d = std::env::temp_dir().join(format!("fileflop-test-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("data")).unwrap();
    let d = d.canonicalize().unwrap();
    crate::store::TEST_ROOT.with(|r| *r.borrow_mut() = Some(d.join("data")));
    let mut a = Accounts::default();
    let alice = a.add_user("alice", "Alice", None, Role::Admin, None, &crate::store::homes_dir()).unwrap();
    // (An id of its own: names being sent are held by mount, and tests run side by side.)
    let mut m = m;
    m.id = test.into();
    a.mounts.push(m);
    a.save().unwrap();
    (d, bare_app(a), alice)
}

fn storage(kind: crate::accounts::MountKind, port: u16) -> crate::accounts::Mount {
    let ftp = crate::ftp::Target { host: "127.0.0.1".into(), port, user: crate::ftp::tests::StandIn::USER.into(), password: crate::ftp::tests::StandIn::PASSWORD.into(), dir: String::new(), outside_only: false };
    crate::accounts::Mount { id: "m1".into(), name: "Server".into(), kind, folder: Default::default(), nfs_source: String::new(), ftp, s3: Default::default(), smb: Default::default(), encrypt: false, sealed: false, writable: true, everyone: true, owner: String::new(), groups: Vec::new() }
}

/// All of `body` is here, under the name "named.bin", waiting to be passed on.
fn all_here(app: &crate::http::App, user: &crate::accounts::User, body: &[u8]) -> String {
    use crate::upload_pieces::{add, begin, Ask, ONTO};
    let ask = Ask { root: format!("{ONTO}{}", app.accounts.lock().unwrap().mounts[0].id), name: "named.bin".into(), size: body.len() as u64, ..Default::default() };
    let held = begin(app, user, ask).map_err(|e| e.status_code()).unwrap();
    add(app, user, &held.id, 0, Some(body.len() as u64), &mut &body[..]).map_err(|e| e.status_code()).unwrap();
    held.id
}

/// Asks until the send has ended: what it said, or why it failed.
fn passed_on(app: &crate::http::App, user: &crate::accounts::User, id: &str) -> Result<String, String> {
    passed_on_to(app, user, id, "")
}

fn passed_on_to(app: &crate::http::App, user: &crate::accounts::User, id: &str, page: &str) -> Result<String, String> {
    use crate::upload_pieces::{ended, Ended};
    loop {
        match ended(app, user, id, page) {
            Ok(Ended::Done(result)) => return Ok(result.text),
            Ok(Ended::Passing(_)) => std::thread::sleep(Duration::from_millis(50)),
            Err(a) => {
                let mut words = String::new();
                a.into_reader().read_to_string(&mut words).unwrap();
                return Err(words);
            }
        }
    }
}

#[test]
fn a_send_that_failed_as_the_file_got_its_name_is_made_again_though_another_has_that_name_now() {
    let server = crate::ftp::tests::StandIn::naming_fails_once();
    let (d, app, alice) = with_storage("pieces-named", storage(crate::accounts::MountKind::Ftp, server.port()));
    let id = all_here(&app, &alice, b"mine, 14 bytes");
    let why = passed_on(&app, &alice, &id).unwrap_err();
    assert!(why.contains("name"), "{why}");
    std::fs::write(server.dir().join("named.bin"), b"another's file").unwrap();
    // Another tab asks on, and it arrives.
    let said = passed_on_to(&app, &alice, &id, "other-tab").unwrap();
    assert!(said.contains("named (2).bin"), "{said}");
    assert_eq!(std::fs::read(server.dir().join("named (2).bin")).unwrap(), b"mine, 14 bytes");
    // The tab that was told it failed tries again: told that it arrived, and it isn't sent twice.
    let ask = || crate::upload_pieces::Ask { root: format!("{}{}", crate::upload_pieces::ONTO, app.accounts.lock().unwrap().mounts[0].id), name: "named.bin".into(), size: 14, ..Default::default() };
    let again = crate::upload_pieces::begin(&app, &alice, ask()).map_err(|e| e.status_code()).unwrap();
    assert_eq!((again.id.as_str(), again.have), (id.as_str(), 14));
    assert_eq!(passed_on(&app, &alice, &again.id).unwrap(), said);
    assert!(!server.dir().join("named (3).bin").exists());
    // Only once: chosen once more, it is a new upload.
    assert_eq!(crate::upload_pieces::begin(&app, &alice, ask()).map_err(|e| e.status_code()).unwrap().have, 0);
    let _ = std::fs::remove_dir_all(&d);
}

// A send straight to a name was stopped. Whatever has that name at the next try is never removed, replaced or
// taken for ours: another's smaller file, one still on its way (so far smaller), a smaller version put there after
// the half was cleared away, one of the same size, our own half.
#[test]
fn a_later_try_never_touches_what_has_the_name_and_sends_beside_it() {
    use crate::accounts::MountKind;
    let ours: &[u8] = b"all of the file";
    let others: [(&str, &[u8]); 4] = [("smaller", b"theirs"), ("same size", b"others' of 15 b"), ("bigger", b"theirs, and longer than ours"), ("our half", b"all of")];
    for may_delete in [true, false] {
        for (case, there) in others {
            let server = if may_delete { crate::ftp::tests::StandIn::start() } else { crate::ftp::tests::StandIn::upload_only() };
            let (d, app, alice) = with_storage(&format!("pieces-kept-{may_delete}-{}", there.len()), storage(MountKind::Ftp, server.port()));
            let id = all_here(&app, &alice, ours);
            std::fs::write(server.dir().join("named.bin"), there).unwrap();
            crate::upload_pieces::test_naming(&id, "", "named.bin");
            let told = crate::upload_pieces::left_behind(&app, &alice, &id).unwrap_or_default();
            assert!(told.contains("A file \"named.bin\" is there; it may be half of this upload."), "Cancel: {told}");
            let said = passed_on(&app, &alice, &id).unwrap();
            let read = |name: &str| std::fs::read(server.dir().join(name)).ok();
            assert_eq!(read("named.bin").as_deref(), Some(there), "{case}, may delete {may_delete}");
            assert_eq!(read("named (2).bin").as_deref(), Some(ours), "{case}, may delete {may_delete}");
            assert!(said.contains("named (2).bin") && said.contains("A file \"named.bin\" is there; it may be half"), "{said}");
            assert!(!crate::store::parts_dir().join(&alice.id).join(&id).exists(), "dropped once it arrived");
            let _ = std::fs::remove_dir_all(&d);
        }
    }
}

#[test]
fn a_send_whose_storage_is_away_keeps_its_note_and_is_not_made_twice() {
    use crate::accounts::MountKind;
    // The rename was done, its answer lost, and the server can't be reached for a while.
    let (server, away) = crate::ftp::tests::StandIn::rename_answer_lost();
    let (d, app, alice) = with_storage("pieces-away", storage(MountKind::Ftp, server.port()));
    let id = all_here(&app, &alice, b"one and only one");
    passed_on(&app, &alice, &id).unwrap_err();
    assert!(server.dir().join("named.bin").exists(), "the rename was done");
    // Still away at the next try (as after a kill with the storage gone).
    passed_on(&app, &alice, &id).unwrap_err();
    away.store(false, std::sync::atomic::Ordering::SeqCst);
    let said = passed_on(&app, &alice, &id).unwrap();
    assert!(said.contains("\"named.bin\""), "{said}");
    assert!(!server.dir().join("named (2).bin").exists());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_folder_that_is_gone_is_an_answer_and_not_a_failed_look_up() {
    let server = crate::ftp::tests::StandIn::start();
    let m = storage(crate::accounts::MountKind::Ftp, server.port());
    assert_eq!(crate::remote::arrived(&m, "gone/fileflop-unfinished-x.part", "gone/named.bin", 3), Ok(false));
}

#[test]
fn the_first_upload_on_a_fresh_data_folder_is_checked_against_the_disk() {
    use crate::upload_pieces::{begin, Ask, ONTO};
    let (d, app, alice) = with_storage("pieces-fresh", storage(crate::accounts::MountKind::Ftp, 1));
    assert!(!crate::store::parts_dir().exists());
    let ask = Ask { root: format!("{ONTO}pieces-fresh"), name: "huge.bin".into(), size: u64::MAX / 4, ..Default::default() };
    assert_eq!(begin(&app, &alice, ask).map(|_| ()).map_err(|a| a.status_code().0), Err(507));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_bucket_whose_key_may_not_abort_takes_the_file_all_the_same() {
    use crate::accounts::MountKind;
    use crate::s3_stand_in::{Store, Ways};
    let store = Store::start(Ways { no_abort: true, ..Default::default() });
    let mut m = storage(MountKind::S3, 0);
    m.s3 = crate::s3::Target { endpoint: format!("http://127.0.0.1:{}", store.port), bucket: "files".into(), access_key: "k".into(), secret_key: "s".into(), path_style: true, ..Default::default() };
    let (d, app, alice) = with_storage("pieces-no-abort", m);
    let id = all_here(&app, &alice, b"into the bucket");
    let note = crate::remote::Multipart::new("pieces-no-abort", "named.bin", "an-upload-left").unwrap();
    let name = crate::remote::test_uploads_noted("pieces-no-abort").pop().unwrap();
    note.ended(false);
    crate::upload_pieces::test_multipart(&id, &name);
    let said = passed_on(&app, &alice, &id).unwrap();
    assert!(said.contains("named.bin"), "{said}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_file_another_put_there_as_a_send_was_refused_is_never_removed() {
    let server = crate::ftp::tests::StandIn::refuses_direct();
    let (d, app, alice) = with_storage("pieces-foreign", storage(crate::accounts::MountKind::Ftp, server.port()));
    let id = all_here(&app, &alice, b"all of a file that is longer than another's");
    let there = || {
        let mut all: Vec<_> = std::fs::read_dir(server.dir()).unwrap().flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().starts_with("named")).collect();
        all.sort();
        all
    };
    passed_on(&app, &alice, &id).unwrap_err();
    let first = there();
    assert!(!first.is_empty(), "the other's file stays after the failed send");
    passed_on(&app, &alice, &id).unwrap_err();
    assert!(first.iter().all(|n| there().contains(n)), "and after the next try: {:?}", there());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_temporary_file_the_cleaning_removed_never_got_its_name() {
    let server = crate::ftp::tests::StandIn::start();
    let (d, app, alice) = with_storage("pieces-cleaned", storage(crate::accounts::MountKind::Ftp, server.port()));
    let id = all_here(&app, &alice, b"mine, 14 bytes");
    let m = app.accounts.lock().unwrap().mounts[0].clone();
    // A stopped send left its temporary file, which the cleaning removes hours later; another's file of the
    // same size has the name by then.
    let temp = crate::remote::test_left(&m, Duration::from_secs(4 * 60 * 60));
    std::fs::write(server.dir().join(&temp), b"mine, 14 bytes").unwrap();
    crate::upload_pieces::test_naming(&id, &temp, "named.bin");
    std::fs::write(server.dir().join("named.bin"), b"another's file").unwrap();
    crate::remote::clean_left(|of| (of == m.id).then(|| m.clone()));
    assert!(!server.dir().join(&temp).exists());
    let said = passed_on(&app, &alice, &id).unwrap();
    assert!(said.contains("named (2).bin"), "{said}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_half_that_was_cleared_away_is_not_named_again_and_never_our_own_file() {
    // An account that may not rename, on a server that refuses the next try's send.
    let server = crate::ftp::tests::StandIn::refuses_direct();
    let (d, app, alice) = with_storage("pieces-cleared", storage(crate::accounts::MountKind::Ftp, server.port()));
    let id = all_here(&app, &alice, b"all of the file");
    // A send was stopped and left half of it; the next try fails and names it.
    std::fs::write(server.dir().join("named.bin"), b"all of").unwrap();
    crate::upload_pieces::test_naming(&id, "", "named.bin");
    let why = passed_on(&app, &alice, &id).unwrap_err();
    assert!(why.contains("A file \"named.bin\" is there"), "{why}");
    // The person clears it away (and what the stand-in put there): Cancel has nothing to name any more.
    for item in std::fs::read_dir(server.dir()).unwrap().flatten() {
        std::fs::remove_file(item.path()).unwrap();
    }
    assert_eq!(crate::upload_pieces::left_behind(&app, &alice, &id), None);
    // The next try, on a server that takes it: ours gets the name, and nothing is said of a half.
    let good = crate::ftp::tests::StandIn::start();
    app.accounts.lock().unwrap().mounts[0].ftp.port = good.port();
    let said = passed_on(&app, &alice, &id).unwrap();
    assert!(said.contains("named.bin") && !said.contains("half"), "{said}");
    assert_eq!(std::fs::read(good.dir().join("named.bin")).unwrap(), b"all of the file");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_temporary_file_seen_there_is_forgotten_even_when_its_removal_gets_no_yes() {
    let server = crate::ftp::tests::StandIn::upload_only();
    let (d, app, alice) = with_storage("pieces-unremoved", storage(crate::accounts::MountKind::Ftp, server.port()));
    let id = all_here(&app, &alice, b"mine, 14 bytes");
    let m = app.accounts.lock().unwrap().mounts[0].clone();
    let temp = crate::remote::test_left(&m, Duration::from_secs(4 * 60 * 60));
    std::fs::write(server.dir().join(&temp), b"mine, 14 bytes").unwrap();
    crate::upload_pieces::test_naming(&id, &temp, "named.bin");
    crate::remote::clean_left(|of| (of == m.id).then(|| m.clone()));
    // It goes by other hands later, and another's file of the same size has the name: ours is still sent.
    std::fs::remove_file(server.dir().join(&temp)).unwrap();
    std::fs::write(server.dir().join("named.bin"), b"another's file").unwrap();
    let said = passed_on(&app, &alice, &id).unwrap();
    assert!(said.contains("named (2).bin"), "{said}");
    let _ = std::fs::remove_dir_all(&d);
}
