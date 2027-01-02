//! Uploads sent whole: the room they take in a place with a quota before anything is read, and a file sent
//! again after its answer was lost (`once=`). Through the whole server (from
//! `the_server_lets_in_only_who_signed_in`, after the uploads in pieces).

use crate::tests::ask;
use fileflop_shared::api::{Room, State, CHANGE_HEADER};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

/// A request whose head and first bytes are sent, the rest later.
struct Half(TcpStream);

impl Half {
    fn start(port: u16, path: &str, cookie: &str, said: usize, first: &[u8]) -> Half {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let head = format!("POST {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {said}\r\nCookie: {cookie}\r\n{CHANGE_HEADER}: 1\r\n\r\n");
        s.write_all(head.as_bytes()).unwrap();
        s.write_all(first).unwrap();
        s.flush().unwrap();
        // (Until the server has taken its room.)
        std::thread::sleep(Duration::from_millis(250));
        Half(s)
    }

    /// Sends the rest (or breaks off with nothing) and gives the answer's status.
    fn end(mut self, rest: &[u8]) -> u16 {
        let _ = self.0.write_all(rest);
        let _ = self.0.shutdown(std::net::Shutdown::Write);
        let mut buf = Vec::new();
        let _ = self.0.read_to_end(&mut buf);
        String::from_utf8_lossy(&buf).split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0)
    }
}

pub(crate) fn uploads_hold(port: u16, session: &str, member: &str) {
    let riley = [("Cookie", member), (CHANGE_HEADER, "riley-page")];
    let admin_json = [("Cookie", session), (CHANGE_HEADER, "admin-page"), ("Content-Type", "application/json")];
    let state: State = serde_json::from_slice(&ask(port, "GET", "/api/state", &[("Cookie", member)], b"").2).unwrap();
    let home = state.roots.iter().find(|r| r.kind == fileflop_shared::api::RootKind::Home).unwrap().id.clone();
    let used = || serde_json::from_slice::<Room>(&ask(port, "GET", &format!("/api/room?root={home}"), &[("Cookie", member)], b"").2).unwrap().used.unwrap_or(0);
    let url = |name: &str| format!("/api/upload?root={home}&dir=/&name={name}");
    let send = |name: &str, body: &[u8]| {
        let (status, _, b) = ask(port, "POST", &url(name), &riley, body);
        (status, String::from_utf8_lossy(&b).to_string())
    };
    let quota = |mb: u64| assert_eq!(ask(port, "POST", "/api/admin", &admin_json, format!(r#"{{"SetHomeQuota":{{"mb":{mb}}}}}"#).as_bytes()).0, 200);
    let delete = |names: &[&str]| {
        let paths = names.iter().map(|n| format!("\"/{n}\"")).collect::<Vec<_>>().join(",");
        let body = format!(r#"{{"root":"{home}","op":{{"Delete":{{"paths":[{paths}]}}}}}}"#);
        assert_eq!(ask(port, "POST", "/api/op", &[("Cookie", member), (CHANGE_HEADER, "riley-page"), ("Content-Type", "application/json")], body.as_bytes()).0, 200);
    };

    // Room for a little over 3 MB more: four files of 2 MB at once, and only one of them is taken.
    let mb = used() / 1_000_000 + 4;
    quota(mb);
    let size = (mb * 1_000_000 - used()) as usize * 2 / 3;
    let file = vec![b'q'; size];
    let half = size / 2;
    let started: Vec<Half> = (0..4).map(|i| Half::start(port, &url(&format!("q{i}.bin")), member, size, &file[..half])).collect();
    let statuses: Vec<u16> = started.into_iter().map(|h| h.end(&file[half..])).collect();
    assert_eq!(statuses.iter().filter(|s| **s == 200).count(), 1, "{statuses:?}");
    assert_eq!(statuses.iter().filter(|s| **s == 403).count(), 3, "{statuses:?}");
    assert!(used() <= mb * 1_000_000);
    let first = format!("q{}.bin", statuses.iter().position(|s| *s == 200).unwrap());
    delete(&[&first]);

    // One that breaks off gives its room back.
    let cut = Half::start(port, &url("cut.bin"), member, size, &file[..half]);
    assert_eq!(send("other.bin", &file).0, 403, "taken while it is on its way");
    let _ = cut.end(b"");
    assert_eq!(send("other.bin", &file).0, 200, "given back");
    delete(&["other.bin"]);

    // One that went silent stops counting after a while, and is refused when it comes after all and the room
    // is gone.
    let silent = Half::start(port, &url("silent.bin"), member, size, &file[..half]);
    std::thread::sleep(crate::room::STALE);
    assert_eq!(send("taker.bin", &file).0, 200, "a silent upload doesn't hold the room for good");
    assert_eq!(silent.end(&file[half..]), 403);
    assert!(used() <= mb * 1_000_000);
    delete(&["taker.bin"]);
    quota(0);

    // ── Sent again under the same name: stored once ──
    let once = |n: &str, o: &str| format!("{}&once={o}", url(n));
    let o = "a".repeat(crate::share::TOKEN_LENGTH);
    let (status, _, first) = ask(port, "POST", &once("once.txt", &o), &riley, b"one");
    assert_eq!(status, 200);
    // (The answer was lost: asked again, the same answer.)
    let (status, _, again) = ask(port, "POST", &once("once.txt", &o), &riley, b"one");
    let text = |b: &[u8]| serde_json::from_slice::<fileflop_shared::api::OpResult>(b).unwrap().text;
    assert_eq!((status, text(&again)), (200, text(&first)));
    let (_, said) = send("once%20(2).txt", b"x");
    assert!(said.contains("once (2).txt"), "there was no second one: {said} / {}", text(&first));
    // While the first try is still coming, another waits; when the first brought nothing for a while, the
    // second takes over, and the first stores nothing.
    let o = "b".repeat(crate::share::TOKEN_LENGTH);
    // (Bigger than what arrives with a request's head, as a file is.)
    let slow_file = vec![b's'; 40_000];
    let slow = Half::start(port, &once("slow.txt", &o), member, 40_000, &slow_file[..20_000]);
    assert_eq!(ask(port, "POST", &once("slow.txt", &o), &riley, &slow_file).0, 503);
    std::thread::sleep(crate::upload_pieces::STALLED + Duration::from_millis(300));
    assert_eq!(ask(port, "POST", &once("slow.txt", &o), &riley, &slow_file).0, 200);
    assert_ne!(slow.end(&slow_file[20_000..]), 200);
    assert!(send("slow%20(2).txt", b"x").1.contains("slow (2).txt"), "once, not twice");
    assert_eq!(ask(port, "POST", &once("bad.txt", "..%2Fx"), &riley, b"x").0, 400);

    // ── The same once for another file: refused, nothing stored ──
    let o = "c".repeat(crate::share::TOKEN_LENGTH);
    assert_eq!(ask(port, "POST", &once("once-a.txt", &o), &riley, b"aaa").0, 200);
    for (what, status) in [
        (once("once-b.txt", &o), 409),
        (format!("{}&sub=elsewhere", once("once-a.txt", &o)), 409),
        (format!("/api/remote/upload?mount=nowhere&path=&name=once-a.txt&once={o}"), 409),
    ] {
        assert_eq!(ask(port, "POST", &what, &riley, b"bbb").0, status, "{what}");
    }
    assert_eq!(ask(port, "POST", &once("once-a.txt", &o), &riley, b"longer").0, 409, "another size");
    assert!(send("once-b.txt", b"x").1.contains("\"once-b.txt\"") || send("once-c.txt", b"x").0 == 200);
    // While the first is on its way, another file doesn't take it over, however long it is silent.
    let o = "d".repeat(crate::share::TOKEN_LENGTH);
    let slow = Half::start(port, &once("first.txt", &o), member, 40_000, &slow_file[..20_000]);
    std::thread::sleep(crate::upload_pieces::STALLED + Duration::from_millis(300));
    assert_eq!(ask(port, "POST", &once("second.txt", &o), &riley, &slow_file).0, 409);
    assert_eq!(slow.end(&slow_file[20_000..]), 200);
    delete(&["once-a.txt", "once-b.txt", "first.txt"]);

    // ── To storage outside: sent again under the same name, stored once ──
    let store = crate::s3_stand_in::Store::start(Default::default());
    let add = format!(r#"{{"AddMount":{{"name":"Once bucket","kind":"S3","folder":"","nfs_source":"","ftp_host":"","ftp_port":"","ftp_user":"","ftp_password":"","ftp_dir":"","s3":{{"endpoint":"{}","bucket":"files","access_key":"AKIAEXAMPLE","secret_key":"made-up","path_style":true}},"writable":true,"everyone":true}}}}"#, store.endpoint());
    assert_eq!(ask(port, "POST", "/api/admin", &admin_json, add.as_bytes()).0, 200);
    let state: serde_json::Value = serde_json::from_slice(&ask(port, "GET", "/api/state", &[("Cookie", member)], b"").2).unwrap();
    let mount = id_of(&state, "Once bucket").expect("the mount");
    let remote = |name: &str, o: &str| format!("/api/remote/upload?mount={mount}&path=&name={name}&once={o}");
    let o = "e".repeat(crate::share::TOKEN_LENGTH);
    let (status, _, first) = ask(port, "POST", &remote("r.txt", &o), &riley, b"there");
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&first));
    let (status, _, again) = ask(port, "POST", &remote("r.txt", &o), &riley, b"there");
    assert_eq!((status, text(&again)), (200, text(&first)));
    assert_eq!(ask(port, "POST", &remote("other.txt", &o), &riley, b"there").0, 409);
    assert_eq!(store.objects.lock().unwrap().keys().collect::<Vec<_>>(), ["r.txt"]);

    // ── Onto storage outside, in pieces: held here, then passed on ──
    let ftp = crate::ftp::tests::StandIn::start();
    let add = format!(r#"{{"AddMount":{{"name":"Pieces server","kind":"Ftp","folder":"","nfs_source":"","ftp_host":"127.0.0.1","ftp_port":"{}","ftp_user":"{}","ftp_password":"{}","ftp_dir":"","writable":true,"everyone":true}}}}"#, ftp.port(), crate::ftp::tests::StandIn::USER, crate::ftp::tests::StandIn::PASSWORD);
    assert_eq!(ask(port, "POST", "/api/admin", &admin_json, add.as_bytes()).0, 200);
    let state: serde_json::Value = serde_json::from_slice(&ask(port, "GET", "/api/state", &[("Cookie", member)], b"").2).unwrap();
    let server = id_of(&state, "Pieces server").expect("the mount");
    let body: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    let begin = |mount: &str, name: &str, size: usize| ask(port, "POST", &format!("/api/upload/start?mount={mount}&path=&name={name}&size={size}&changed=7"), &riley, b"");
    let held = |b: &[u8]| serde_json::from_slice::<fileflop_shared::pieces::Held>(b).unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(b)));
    // Asked until it isn't on its way any more.
    let finished = |id: &str| loop {
        let (status, _, b) = ask(port, "POST", &format!("/api/upload/finish?id={id}"), &riley, b"");
        if status != 202 {
            return (status, String::from_utf8_lossy(&b).to_string());
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let send_all = |mount: &str, name: &str| {
        let id = held(&begin(mount, name, body.len()).2).id;
        for at in [0, 100_000] {
            let end = if at == 0 { 100_000 } else { body.len() };
            assert_eq!(ask(port, "POST", &format!("/api/upload/piece?id={id}&at={at}"), &riley, &body[at..end]).0, 200);
            // (Gone and back: what is there is said, and it goes on from it.)
            assert_eq!(held(&begin(mount, name, body.len()).2).have, end as u64);
        }
        id
    };
    for (mount, name) in [(&server, "big.bin"), (&mount, "big.bin")] {
        let id = send_all(mount, name);
        let (status, said) = finished(&id);
        assert!(status == 200 && said.contains("Sent \\\"big.bin"), "{status} {said}");
        // The answer was lost: the same one, and no second file.
        assert_eq!(finished(&id), (200, said));
        // The same name again: kept beside it.
        let (status, said) = finished(&send_all(mount, name));
        assert!(status == 200 && said.contains("big (2).bin"), "{status} {said}");
    }
    assert_eq!(std::fs::read(ftp.dir().join("big.bin")).unwrap(), body);
    assert_eq!(std::fs::read(ftp.dir().join("big (2).bin")).unwrap(), body);
    assert_eq!(std::fs::read_dir(ftp.dir()).unwrap().count(), 2, "no temporary file stays");
    assert_eq!(store.objects.lock().unwrap().get("big.bin"), Some(&body));
    // Stopped as the file got its name, before the answer was noted: looked up, not sent twice.
    let id = send_all(&server, "named.bin");
    std::fs::write(ftp.dir().join("named.bin"), &body).unwrap();
    crate::upload_pieces::test_naming(&id, "fileflop-unfinished-gone.part", "named.bin");
    let (status, said) = finished(&id);
    assert!(status == 200 && said.contains("Sent \\\"named.bin"), "{status} {said}");
    assert!(!ftp.dir().join("named (2).bin").exists());
    // A bucket that completes an upload in parts and whose answer is lost: looked up, not sent twice.
    let large = vec![b'L'; 17 * 1024 * 1024];
    let id = held(&begin(&mount, "lost.bin", large.len()).2).id;
    for (i, part) in large.chunks(8 * 1024 * 1024).enumerate() {
        assert_eq!(ask(port, "POST", &format!("/api/upload/piece?id={id}&at={}", i * 8 * 1024 * 1024), &riley, part).0, 200);
    }
    store.lose_complete.store(true, std::sync::atomic::Ordering::SeqCst);
    let (status, said) = finished(&id);
    assert_eq!(status, 500, "{said}");
    let (status, said) = finished(&id);
    assert!(status == 200 && said.contains("Sent \\\"lost.bin"), "{status} {said}");
    assert_eq!(store.objects.lock().unwrap().keys().filter(|k| k.starts_with("lost")).collect::<Vec<_>>(), ["lost.bin"]);
    assert!(store.unfinished.lock().unwrap().is_empty());
    // A storage that says no: said, the pieces stay, and it is tried again from them.
    std::fs::create_dir(ftp.dir().join("sub")).unwrap();
    let id = held(&ask(port, "POST", &format!("/api/upload/start?mount={server}&path=nowhere&name=x.bin&size=3&changed=7"), &riley, b"").2).id;
    assert_eq!(ask(port, "POST", &format!("/api/upload/piece?id={id}&at=0"), &riley, b"abc").0, 200);
    let (status, said) = finished(&id);
    assert_eq!(status, 500, "{said}");
    std::fs::create_dir(ftp.dir().join("nowhere")).unwrap();
    assert_eq!(finished(&id).0, 200);
    assert_eq!(std::fs::read(ftp.dir().join("nowhere").join("x.bin")).unwrap(), b"abc");
    // A storage that takes its time: `finish` says how far it is and goes on by itself; Cancel and a page that
    // comes back meanwhile don't send it a second time.
    let slow = crate::ftp::tests::StandIn::slow(Duration::from_secs(3));
    let add = format!(r#"{{"AddMount":{{"name":"Slow server","kind":"Ftp","folder":"","nfs_source":"","ftp_host":"127.0.0.1","ftp_port":"{}","ftp_user":"{}","ftp_password":"{}","ftp_dir":"","writable":true,"everyone":true}}}}"#, slow.port(), crate::ftp::tests::StandIn::USER, crate::ftp::tests::StandIn::PASSWORD);
    assert_eq!(ask(port, "POST", "/api/admin", &admin_json, add.as_bytes()).0, 200);
    let state: serde_json::Value = serde_json::from_slice(&ask(port, "GET", "/api/state", &[("Cookie", member)], b"").2).unwrap();
    let away = id_of(&state, "Slow server").expect("the mount");
    let id = send_all(&away, "late.bin");
    let (status, _, b) = ask(port, "POST", &format!("/api/upload/finish?id={id}"), &riley, b"");
    assert_eq!(status, 202, "{}", String::from_utf8_lossy(&b));
    let passing: fileflop_shared::pieces::Passing = serde_json::from_slice(&b).unwrap();
    assert_eq!(passing.size, body.len() as u64);
    assert_eq!(ask(port, "POST", &format!("/api/upload/drop?id={id}"), &riley, b"").0, 503);
    let again = held(&begin(&away, "late.bin", body.len()).2);
    assert_eq!((again.id.as_str(), again.have), (id.as_str(), body.len() as u64));
    std::thread::sleep(Duration::from_secs(5));
    // (Nobody asked meanwhile: it arrived all the same, once.)
    assert_eq!(std::fs::read(slow.dir().join("late.bin")).unwrap(), body);
    let (status, said) = finished(&id);
    assert!(status == 200 && said.contains("late.bin"), "{status} {said}");
    assert_eq!(std::fs::read_dir(slow.dir()).unwrap().count(), 1);

    // Not another's, and not a storage that isn't theirs.
    assert_eq!(begin("nowhere", "a.bin", 3).0, 404);
    assert_eq!(ask(port, "POST", &format!("/api/upload/start?root={}{server}&dir=&name=a.bin&size=3", "mount:"), &riley, b"").0, 404);

    // ── Only so many answers are kept for a person ──
    let numbered = |i: usize| format!("{i:022}");
    for i in 0..crate::upload_pieces::RECEIPTS_EACH + 5 {
        assert_eq!(ask(port, "POST", &once(&format!("many-{i}.txt"), &numbered(i)), &riley, b"x").0, 200);
    }
    // (Young ones are all kept; once they are older, only so many.)
    let count = || std::fs::read_dir(crate::store::parts_dir().join(".completed")).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains("-once-")).count();
    assert!(count() > crate::upload_pieces::RECEIPTS_EACH, "{}", count());
    std::thread::sleep(crate::upload_pieces::KEPT_ANYWAY);
    assert_eq!(ask(port, "POST", &once("many-last.txt", &numbered(999)), &riley, b"x").0, 200);
    assert!(count() <= crate::upload_pieces::RECEIPTS_EACH + 5, "{}", count());

    // ── A receipt that can't be read is none ──
    for e in std::fs::read_dir(crate::store::parts_dir().join(".completed")).unwrap().flatten() {
        if e.file_name().to_string_lossy().ends_with(&numbered(999)) {
            std::fs::write(e.path(), b"").unwrap();
        }
    }
    let (status, _, said) = ask(port, "POST", &once("many-last.txt", &numbered(999)), &riley, b"x");
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&said));
    assert!(text(&said).contains("many-last (2).txt"), "{}", text(&said));
    delete(&["once.txt", "once (2).txt", "slow.txt", "slow (2).txt"]);
}

/// The id beside `name`, wherever in the answer it is.
fn id_of(v: &serde_json::Value, name: &str) -> Option<String> {
    match v {
        serde_json::Value::Object(o) if o.get("name").and_then(|n| n.as_str()) == Some(name) => o.get("id").and_then(|i| i.as_str()).map(str::to_string),
        serde_json::Value::Object(o) => o.values().find_map(|v| id_of(v, name)),
        serde_json::Value::Array(a) => a.iter().find_map(|v| id_of(v, name)),
        _ => None,
    }
}
