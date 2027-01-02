//! Uploads, and the card at the bottom right that shows how far they are: per batch of files the name (or
//! "12 files"), a bar, how much of how much, the speed and the time left once they are steady, and Cancel.
//! Files go a few at a time (`AT_ONCE`, more when they are small), each with `net::send_with_progress` (in the
//! browser an XMLHttpRequest, which tells how much has been sent; `fetch` doesn't). What sends them (`Line`)
//! lives beside the page's frames, so a file that arrives starts the next at once, also in a tab in the
//! background. The card shows only after half a second, so small uploads look as before (a folder dropped
//! shows at once: it is read while the first files go); a finished batch says so in a toast, one that failed
//! or was stopped stays on the card until it is dismissed. The card can list a batch's files, each with how
//! far it is and what can be done with it (Cancel, Try again, Show); only the rows in sight are drawn, and the
//! finished ones are counted until they are asked for, so thousands of files cost no more than a few. While files arrive, the folder shown is read again
//! every few seconds, and once when a batch is over.
//!
//! A file bigger than `pieces::FROM` goes up in pieces (plan 051, `Chain`): the server says what it has, each
//! piece goes on from there, and a piece that fails is waited for (1, 2, 5, 10, 30 s, then every 30 s) and goes
//! on where the server is, the card saying "Waiting for the connection…" and then "Going on at 62 %". Chosen
//! again after a reload, the same file goes on too. Such a file keeps its place among `AT_ONCE` from its start to
//! its finish, so never two pieces of one file go at once.
//!
//! Onto external storage such a file goes in pieces to the server, which then passes it on: `finish` answers how
//! far that is (202) and is asked again until it answers the end. It goes on also when the page is gone.
//!
//! A file sent whole (`Whole`) whose connection breaks is waited for in the same way and sent again, also one of
//! which every byte had gone and only the answer was lost: it carries a name of its own (`once=`), under which
//! the server stores it once and answers the same again.

use crate::app::{FileflopApp, Place};
use crate::lang::{t, tf};
use crate::model::human_size;
use crate::net::{self, Body};
use crate::theme::{font, Pal};
use crate::widgets::*;
use eframe::egui::{self, Align2, CornerRadius, Frame, Margin, RichText, Sense, Stroke, Ui};
use fileflop_shared::pieces::{self, Heard, Held, Next, Passing, Pieces};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::{Rc, Weak};
use web_time::{Duration, Instant};

/// What the server says of a temporary file it could not remove (`remote.rs`).
const LEFT_THERE: &str = " could not be removed from the server";

/// The end of what the server says of a name that may hold half of an upload (`may_be_half` there).
const HALF_THERE: &str = "\" is there; it may be half of this upload.";

/// The server's words with that sentence in the person's language.
fn in_my_words(text: &str) -> String {
    half_said(text, |name| tf("A file \"{name}\" is there; it may be half of this upload.", &[("name", &name)]))
}

/// `text` with each of those sentences replaced by what `say` gives for its name.
fn half_said(text: &str, say: impl Fn(&str) -> String) -> String {
    let (mut out, mut rest) = (String::new(), text);
    while let Some(end) = rest.find(HALF_THERE) {
        let Some(start) = rest[..end].rfind("A file \"") else { break };
        out.push_str(&rest[..start]);
        out.push_str(&say(&rest[start + "A file \"".len()..end]));
        rest = &rest[end + HALF_THERE.len()..];
    }
    out + rest
}

/// Files of one batch on their way at the same time,
const AT_ONCE: usize = 3;
/// and when none of them is bigger than `SMALL`. (A browser talks to one server over six connections at most:
/// one brings the news, one is kept for the folder's list and its pictures.)
const AT_ONCE_SMALL: usize = 4;
const SMALL: u64 = 1_000_000;
/// While files arrive, the folder shown is read again at most this often (seconds).
const LOOK_EVERY: f64 = 3.0;
/// The card shows only for an upload that takes longer than this.
const SHOW_AFTER: f64 = 0.5;
/// Speed is the average over this many seconds...
const WINDOW: f64 = 5.0;
/// ...and is shown only once the upload has run this long,
const STEADY_AFTER: f64 = 3.0;
/// and changes on the card at most this often.
const SHOWN_EVERY: f64 = 1.0;
/// While the server passes a file on to external storage, it is asked this often how far it is (seconds).
const ASK_PASSING: f64 = 1.0;
/// "Going on at 62 %" shows this many seconds after the connection is back.
const GOING_ON_FOR: f64 = 4.0;
/// After this long without getting anything through, the card says so.
const KEEPS_FAILING: f64 = 180.0;
/// The height of a file's row in the list, and of the list at most.
const ROW: f32 = 66.0;
const LIST: f32 = 300.0;

/// What becomes of the page when a batch is over.
#[derive(Clone, Debug, PartialEq)]
pub enum After {
    /// Files into the folder shown: it is read again.
    Folder,
    /// A folder from the computer ("Trip"), with what was inside it.
    Tree(String),
    /// Files onto the FTP server: its list is read again.
    Remote,
}

/// A file going up in pieces lost its connection: what the card says meanwhile, in place of the speed.
#[derive(Clone, Debug, PartialEq)]
pub enum Gap {
    /// Waiting before it is tried again.
    Waiting,
    /// Going on, at this percentage of the file, since this time (seconds since the batch started).
    GoingOn(u32, f64),
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Waiting,
    Sending,
    Arrived,
    Failed(String),
    /// Stopped by Cancel before it arrived.
    Stopped,
}

/// One batch of files, and how far it is. Times are seconds since it started, so the arithmetic can be
/// tried without a clock.
pub struct Batch {
    pub id: u64,
    pub after: After,
    pub names: Vec<String>,
    pub sizes: Vec<u64>,
    pub sent: Vec<u64>,
    pub states: Vec<State>,
    /// (seconds, bytes sent in all) of the last few seconds.
    samples: VecDeque<(f64, u64)>,
    /// The speed on the card, and when it was put there.
    shown_rate: Option<(f64, f64)>,
    pub started: Instant,
    /// Stopped by Cancel.
    pub stopped: bool,
    /// What the server said of the one file of a batch of one ("Added \"x\"").
    pub said: Option<String>,
    /// A folder dropped is still being read: more files come.
    pub reading: bool,
    /// The batch was over and the page went on (`upload_over` once only).
    ended: bool,
    /// A file lost its connection.
    pub gap: Option<Gap>,
    /// The files that lost their connection and aren't moving again yet.
    waiting: Vec<usize>,
    /// Files that are all at the server, which is passing them on to external storage: how much has gone.
    passing: Vec<(usize, u64)>,
    /// The files that have lost their connection and not arrived since.
    troubled: Vec<usize>,
    /// Since when no file that waited has arrived, nor a piece of one got through (seconds since the start).
    failing_since: Option<f64>,
    /// Files the server may have although no answer said so: a try broke off or was stopped, and it isn't certain
    /// that not all of it had gone (`cut_short`).
    maybe: Vec<usize>,
    /// The server's ids of the files in pieces that failed: it keeps what was sent until the card is dismissed.
    unfinished: Vec<String>,
    line: Rc<RefCell<Line>>,
    /// The address and the content of each file, to send one again.
    items: Vec<(String, Body)>,
    /// Where an arrived file is (its path in Fileflop), where the server said.
    made: Vec<Option<std::path::PathBuf>>,
    /// The name an arrived file was kept under, when it isn't its own ("name (2)").
    kept: Vec<Option<String>>,
    /// Since when a file on its way is measured (seconds since the start), and what had gone then.
    begun: Vec<Option<(f64, u64)>>,
    /// Files going on after a break: at which percentage, since when.
    goings: Vec<(usize, u32, f64)>,
    /// The list of the files is open; and it has the finished ones too.
    pub list: bool,
    show_done: bool,
    /// The files listed, in order. Kept as it is while the pointer is over the list.
    rows: Vec<usize>,
    hovered: bool,
}

/// What sends the files of one batch. It lives outside the page's frames, shared with the answers' callbacks:
/// an answer starts the next file at once, without waiting for a frame (the page draws nothing in a tab in the
/// background). The page hears of each start and answer through its inbox, as of every other answer.
#[derive(Default)]
struct Line {
    /// Not started yet: (index in the batch, address, what, size).
    queue: VecDeque<(usize, String, Body, u64)>,
    /// The address a file sent whole went to (with its `once=`), so that it is sent there again.
    named: std::collections::HashMap<usize, String>,
    /// Files going up whole, started; let go once the page has taken their answer.
    running: Vec<(usize, Rc<RefCell<Whole>>)>,
    /// Files going up in pieces, started; let go the same way.
    chains: Vec<(usize, Rc<RefCell<Chain>>)>,
    /// Started and not answered yet, and how many of those are bigger than `SMALL`.
    on_way: usize,
    big_on_way: usize,
    limit: Option<usize>,
    /// (Starting the next files right now: an answer that comes meanwhile leaves it to that.)
    pumping: bool,
    stopped: bool,
}

impl Line {
    /// May a file of this size start now?
    fn room_for(&self, size: u64) -> bool {
        let most = if size <= SMALL && self.big_on_way == 0 { AT_ONCE_SMALL } else { AT_ONCE };
        self.on_way < self.limit.unwrap_or(most).min(most)
    }
}

type Later = Rc<dyn Fn(Box<dyn FnOnce(&mut FileflopApp)>)>;

/// Starts the next files of a batch while there is room. Called when files are added and, beside the frames,
/// when an answer comes.
fn pump(line: &Rc<RefCell<Line>>, id: u64, later: &Later) {
    if std::mem::replace(&mut line.borrow_mut().pumping, true) {
        return;
    }
    loop {
        let next = {
            let mut l = line.borrow_mut();
            let fits = !l.stopped && l.queue.front().is_some_and(|f| l.room_for(f.3));
            let next = if fits { l.queue.pop_front() } else { None };
            if let Some((_, _, _, size)) = &next {
                l.on_way += 1;
                l.big_on_way += usize::from(*size > SMALL);
            }
            next
        };
        let Some((i, url, body, size)) = next else { break };
        let big = usize::from(size > SMALL);
        later(Box::new(move |app: &mut FileflopApp| app.upload_started(id, i)));
        let (weak, on_done): (Weak<RefCell<Line>>, Later) = (Rc::downgrade(line), later.clone());
        let done = move |answer: Result<(u16, Vec<u8>), String>| {
            on_done(Box::new(move |app: &mut FileflopApp| app.upload_done(id, i, answer)));
            if let Some(line) = weak.upgrade() {
                {
                    let mut l = line.borrow_mut();
                    l.on_way = l.on_way.saturating_sub(1);
                    l.big_on_way = l.big_on_way.saturating_sub(big);
                }
                pump(&line, id, &on_done);
            }
        };
        if pieces::in_pieces(size, &url) {
            let start_url = pieces::start_url(&url, size, changed_of(&body));
            let chain = Rc::new(RefCell::new(Chain { batch: id, i, line: Rc::downgrade(line), piece: pieces::PIECE, since: Instant::now(), file: body, start_url, plan: Pieces::new(size), last_id: None, now: None, stopped: false, done: Some(Box::new(done)), later: later.clone() }));
            line.borrow_mut().chains.push((i, chain.clone()));
            prepare(chain);
            continue;
        }
        let again = sent_again(size, &url);
        let url = if again { line.borrow_mut().named.entry(i).or_insert_with(|| format!("{url}&once={}", new_once())).clone() } else { url };
        let whole = Rc::new(RefCell::new(Whole { batch: id, i, url, file: body, again, failed: 0, now: None, reported: None, stopped: false, done: Some(Box::new(done)), later: later.clone() }));
        line.borrow_mut().running.push((i, whole.clone()));
        send_whole(whole);
    }
    line.borrow_mut().pumping = false;
}

/// A file going up in one request, sent again when the connection breaks.
struct Whole {
    batch: u64,
    i: usize,
    url: String,
    file: Body,
    /// It is sent again after a broken connection (`sent_again`).
    again: bool,
    /// Tries that failed, in a row.
    failed: usize,
    /// The request on its way, to stop it.
    now: Option<net::Sending>,
    /// What the browser last said of this try: the bytes gone, and how many seconds into the try.
    reported: Option<(u64, f64)>,
    stopped: bool,
    /// Told once: the file is in place or failed for good.
    done: Option<Box<dyn FnOnce(Result<(u16, Vec<u8>), String>)>>,
    later: Later,
}

impl Whole {
    fn stop(&mut self) {
        self.stopped = true;
        if let Some(s) = &self.now {
            s.stop();
        }
    }
}

/// Whether a file sent whole is sent again after a broken connection: one into a place or a server (their
/// addresses take `once`), and not so big that sending it over and over would be worse than saying so.
fn sent_again(size: u64, url: &str) -> bool {
    size <= pieces::FROM && (url.starts_with("/api/upload?") || url.starts_with("/api/remote/upload?"))
}

/// A name for one file on its way (`once=`): 22 letters and digits, as the server wants it.
fn new_once() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    #[cfg(target_arch = "wasm32")]
    let mut random = || js_sys::Math::random();
    // (The tests and the picture program: only has to differ.)
    #[cfg(not(target_arch = "wasm32"))]
    let mut random = {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let mut n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        move || {
            let r = (n % 62) as f64 / 62.0;
            n /= 62;
            r
        }
    };
    (0..22).map(|_| ALPHABET[(random() * ALPHABET.len() as f64) as usize % ALPHABET.len()] as char).collect()
}

/// The connection broke, or the server or a proxy couldn't answer now: wait, then go on.
fn cut(answer: &Result<(u16, Vec<u8>), String>) -> bool {
    matches!(answer, Err(_) | Ok((0 | 408 | 429 | 502 | 503 | 504, _)))
}

/// Is it certain that not all of a file of `size` bytes went, by the last report of a try? The browser reports
/// only now and then, so only when what was left is more than a second's worth at the speed of that try.
/// With nothing reported it may all have gone.
fn cut_short(reported: Option<(u64, f64)>, size: u64) -> bool {
    reported.is_some_and(|(sent, secs)| sent > 0 && size.saturating_sub(sent) as f64 * secs > sent as f64)
}

fn send_whole(w: Rc<RefCell<Whole>>) {
    let (url, body, batch, i, later) = {
        let x = w.borrow();
        if x.stopped {
            return;
        }
        (x.url.clone(), x.file.clone(), x.batch, x.i, x.later.clone())
    };
    let on_progress = later.clone();
    w.borrow_mut().reported = None;
    let (began, report) = (Instant::now(), Rc::downgrade(&w));
    let progress = move |sent: f64| {
        // (Noted at once, not when the page next draws: the speed is measured from it.)
        if let Some(Ok(mut x)) = report.upgrade().as_ref().map(|w| w.try_borrow_mut()) {
            x.reported = Some((sent.max(0.0) as u64, began.elapsed().as_secs_f64()));
        }
        on_progress(Box::new(move |app: &mut FileflopApp| app.upload_progress(batch, i, sent.max(0.0) as u64)));
    };
    let weak = Rc::downgrade(&w);
    let done = move |answer: Result<(u16, Vec<u8>), String>| {
        if let Some(w) = weak.upgrade() {
            whole_answered(&w, answer);
        }
    };
    match net::send_with_progress(&url, body, progress, done) {
        Ok(sending) => {
            if let Ok(mut x) = w.try_borrow_mut() {
                // (Never let go inside its own answer.)
                if let Some(old) = x.now.replace(sending) {
                    (x.later)(Box::new(move |_| drop(old)));
                }
            }
        }
        Err(e) => whole_answered(&w, Err(e)),
    }
}

fn whole_answered(w: &Rc<RefCell<Whole>>, answer: Result<(u16, Vec<u8>), String>) {
    let mut x = w.borrow_mut();
    if x.stopped {
        return;
    }
    let (batch, i, later) = (x.batch, x.i, x.later.clone());
    if x.again && cut(&answer) {
        x.failed += 1;
        let reported = x.reported;
        let wait = pieces::WAITS[(x.failed - 1).min(pieces::WAITS.len() - 1)];
        drop(x);
        later(Box::new(move |app: &mut FileflopApp| app.upload_waiting(batch, i, reported)));
        let w = w.clone();
        net::spawn(async move {
            net::pause((wait * 1000.0) as i32).await;
            // A file that was changed or removed on the computer looks like a connection that broke: asked,
            // so that it isn't waited for without end.
            let file = w.borrow().file.clone();
            if !readable(&file).await {
                let done = w.borrow_mut().done.take();
                if let Some(done) = done {
                    done(Ok((409, t("That file can't be read.").as_bytes().to_vec())));
                }
                return;
            }
            send_whole(w);
        });
        return;
    }
    let done = x.done.take();
    drop(x);
    if let Some(done) = done {
        done(answer);
    }
}

/// Whether the browser can still read the file chosen.
async fn readable(file: &Body) -> bool {
    match file {
        #[cfg(target_arch = "wasm32")]
        Body::File(f) => match f.slice_with_f64_and_f64(0.0, f.size().min(1.0)) {
            Ok(first) => wasm_bindgen_futures::JsFuture::from(first.array_buffer()).await.is_ok(),
            Err(_) => false,
        },
        _ => true,
    }
}

/// A file going up in pieces: one request after the other, each started from the answer of the one before
/// (beside the page's frames, as `Line` is). What to send next is `Pieces`'; this sends it and sorts the answers.
struct Chain {
    line: Weak<RefCell<Line>>,
    piece: u64,
    since: Instant,
    batch: u64,
    i: usize,
    /// The whole file, sliced for each piece.
    file: Body,
    start_url: String,
    plan: Pieces,
    /// The id the server last gave (kept while `start` is asked again after a failure, for Cancel).
    last_id: Option<String>,
    /// The request on its way, to stop it.
    now: Option<net::Sending>,
    /// Cancelled: nothing more is sent.
    stopped: bool,
    /// Told once, when the file is in place or failed for good: the batch hears it as of a file sent whole.
    done: Option<Box<dyn FnOnce(Result<(u16, Vec<u8>), String>)>>,
    later: Later,
}

/// Which request an answer is of.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Asked {
    Start,
    Piece(u64),
    Finish,
}

impl Chain {
    /// Keeps what sends a request until the page's next turn: never let go inside its own answer.
    fn now_is(&mut self, sending: Option<net::Sending>) {
        if let Some(old) = std::mem::replace(&mut self.now, sending) {
            (self.later)(Box::new(move |_| drop(old)));
        }
    }

    /// Cancel: the request on its way stops, and the server forgets what it has of the file.
    fn stop(&mut self) {
        self.stopped = true;
        if let Some(s) = &self.now {
            s.stop();
        }
        if let Some(id) = self.plan.id.clone().or_else(|| self.last_id.clone()) {
            forget(&id, &self.later);
        }
    }

    /// All of it is at the server, which is putting it in place (left to finish when Cancel is pressed).
    fn finishing(&self) -> bool {
        self.plan.id.is_some() && self.plan.have >= self.plan.size
    }
}

/// Tells the server to forget an upload in pieces (Cancel). It may answer with something to be said: half a
/// file a stopped send left behind.
fn forget(id: &str, later: &Later) {
    #[cfg(test)]
    FORGOTTEN.with(|f| f.borrow_mut().push(id.to_string()));
    let url = net::url("/api/upload/drop", &[("id", id)]);
    let later = later.clone();
    net::spawn(async move {
        if let Ok((200, bytes)) = net::fetch("POST", &url, Body::Empty).await {
            if let Ok(Some(left)) = serde_json::from_slice::<Option<String>>(&bytes) {
                later(Box::new(move |app: &mut FileflopApp| app.toast(in_my_words(&left))));
            }
        }
    });
}

#[cfg(test)]
thread_local! {
    static FORGOTTEN: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// How much of a file in pieces is shown as sent while a piece goes: never all of it before the server said so,
/// so a last piece cut off leaves the file not yet sent (and Cancel stops it).
fn piece_sent(at: u64, sent: f64, size: u64) -> u64 {
    (at + sent.max(0.0) as u64).min(size.saturating_sub(1))
}

/// What a file chosen on the computer says of when it was last changed (milliseconds); 0 where not known.
fn changed_of(body: &Body) -> u64 {
    match body {
        #[cfg(target_arch = "wasm32")]
        Body::File(f) => f.last_modified().max(0.0) as u64,
        _ => 0,
    }
}

/// The bytes from `at` to `to` of a file, to be sent as a piece; None when the browser can't.
fn slice(file: &Body, at: u64, to: u64) -> Option<Body> {
    match file {
        #[cfg(target_arch = "wasm32")]
        Body::File(f) => {
            let part = f.slice_with_f64_and_f64(at as f64, to as f64).ok()?;
            web_sys::File::new_with_blob_sequence(&js_sys::Array::of1(&part), &f.name()).ok().map(Body::File)
        }
        Body::Json(text) => text.get(at as usize..to as usize).map(|t| Body::Json(t.to_string())),
        Body::Empty => None,
    }
}

// Read one small slice at a time. Never hold a borrow across an await:
// cancellation must still work while the file is being identified.
fn prepare(chain: Rc<RefCell<Chain>>) {
    #[cfg(target_arch = "wasm32")]
    {
        let file = match &chain.borrow().file {
            Body::File(f) => Some(f.clone()),
            _ => None,
        };
        if let Some(file) = file {
            net::spawn(async move {
                use sha2::{Digest, Sha256};
                let mut hash = Sha256::new();
                let mut at = 0;
                let size = file.size() as u64;
                while at < size {
                    if chain.borrow().stopped { return; }
                    let to = (at + 2_000_000).min(size);
                    let bytes = match file.slice_with_f64_and_f64(at as f64, to as f64) {
                        Ok(blob) => wasm_bindgen_futures::JsFuture::from(blob.array_buffer()).await.ok(),
                        Err(_) => None,
                    };
                    let Some(bytes) = bytes else {
                        let done = chain.borrow_mut().done.take();
                        if let Some(done) = done { done(Err(t("That file can't be read.").into())); }
                        return;
                    };
                    hash.update(js_sys::Uint8Array::new(&bytes).to_vec());
                    at = to;
                }
                chain.borrow_mut().start_url.push_str(&format!("&sha256={:x}", hash.finalize()));
                step(&chain);
            });
            return;
        }
    }
    step(&chain);
}

// Target short requests without exceeding the existing proxy limit.
fn tune(piece: u64, seconds: f64, failed: bool) -> u64 {
    if failed || seconds > 5.0 { (piece / 2).max(1_000_000) }
    else if seconds < 1.5 { (piece * 2).min(pieces::PIECE) }
    else { piece }
}

#[test]
fn tuning_stays_within_the_proxy_limit() {
    assert_eq!(tune(16_000_000, 6.0, false), 8_000_000);
    assert_eq!(tune(1_000_000, 0.1, true), 1_000_000);
    assert_eq!(tune(8_000_000, 0.5, false), 16_000_000);
    assert_eq!(tune(16_000_000, 0.5, false), 16_000_000);
}

/// Sends what the file needs next.
fn step(c: &Rc<RefCell<Chain>>) {
    let (url, body, asked, batch, i, later, size) = {
        let ch = c.borrow();
        if ch.stopped {
            return;
        }
        let id = ch.plan.id.clone().unwrap_or_default();
        let (url, body, asked) = match ch.plan.next() {
            Next::Start => (ch.start_url.clone(), Some(Body::Empty), Asked::Start),
            Next::Piece { at, to } => (net::url("/api/upload/piece", &[("id", &id), ("at", &at.to_string())]), slice(&ch.file, at, to.min(at.saturating_add(ch.piece))), Asked::Piece(at)),
            Next::Finish => (net::url("/api/upload/finish", &[("id", &id)]), Some(Body::Empty), Asked::Finish),
        };
        (url, body, asked, ch.batch, ch.i, ch.later.clone(), ch.plan.size)
    };
    let Some(body) = body else {
        return heard(c, asked, Err(t("That file can't be read.").into()));
    };
    let on_progress = later.clone();
    let progress = move |sent: f64| {
        if let Asked::Piece(at) = asked {
            let n = piece_sent(at, sent, size);
            on_progress(Box::new(move |app: &mut FileflopApp| app.upload_progress(batch, i, n)));
        }
    };
    c.borrow_mut().since = Instant::now();
    let weak = Rc::downgrade(c);
    let done = move |answer: Result<(u16, Vec<u8>), String>| {
        if let Some(c) = weak.upgrade() {
            heard(&c, asked, answer);
        }
    };
    match net::send_with_progress(&url, body, progress, done) {
        Ok(sending) => {
            if let Ok(mut ch) = c.try_borrow_mut() {
                ch.now_is(Some(sending));
            }
        }
        Err(e) => heard(c, asked, Err(e)),
    }
}

/// How the page takes an answer of a request of a file in pieces: what it tells `Pieces`, or None when the file
/// is over (in place, or failed for a reason the person reads).
fn sort(asked: Asked, answer: &Result<(u16, Vec<u8>), String>) -> Option<Heard> {
    let held = |b: &[u8]| serde_json::from_slice::<Held>(b).ok();
    match (answer, asked) {
        (Ok((200, _)), Asked::Finish) => None,
        (Ok((202, b)), Asked::Finish) => Some(if serde_json::from_slice::<Passing>(b).is_ok() { Heard::Passing } else { Heard::Cut }),
        (Ok((200, b)), _) => Some(held(b).map(Heard::Held).unwrap_or(Heard::Cut)),
        (Ok((409, b)), _) => Some(held(b).map(|h| Heard::Behind(h.have)).unwrap_or(Heard::Cut)),
        (Ok((404, _)), Asked::Piece(_) | Asked::Finish) => Some(Heard::Gone),
        // (A piece that the server got only in part: what it has is asked again.)
        (Ok((400, _)), Asked::Piece(_)) => Some(Heard::Cut),
        (Err(_), _) | (Ok((0 | 408 | 429 | 502 | 503 | 504, _)), _) => Some(Heard::Cut),
        _ => None,
    }
}

/// An answer came for a file in pieces: the next request, after a wait when it failed; or the batch hears the end.
fn heard(c: &Rc<RefCell<Chain>>, asked: Asked, answer: Result<(u16, Vec<u8>), String>) {
    let mut ch = c.borrow_mut();
    if ch.stopped {
        // (Cancelled while `start` was on its way: what the server made for it goes too.)
        if let (Asked::Start, Ok((200, b))) = (asked, &answer) {
            if let Ok(h) = serde_json::from_slice::<Held>(b) {
                forget(&h.id, &ch.later);
            }
        }
        return;
    }
    let Some(what) = sort(asked, &answer) else {
        ch.now_is(None);
        let done = ch.done.take();
        drop(ch);
        if let Some(done) = done {
            done(answer);
        }
        return;
    };
    // A piece that added nothing: the file is shorter now than when it was chosen (changed on the computer).
    if let (Asked::Piece(at), Heard::Held(h)) = (asked, &what) {
        if h.have <= at {
            forget(&h.id, &ch.later);
            let done = ch.done.take();
            ch.now_is(None);
            drop(ch);
            if let Some(done) = done {
                done(Ok((409, t("That file changed on your computer while it was uploaded. Upload it again.").as_bytes().to_vec())));
            }
            return;
        }
    }
    if matches!(asked, Asked::Piece(_)) {
        let elapsed = ch.since.elapsed().as_secs_f64();
        let failed = matches!(what, Heard::Cut);
        ch.piece = tune(ch.piece, elapsed, failed);
        if let Some(queue) = ch.line.upgrade() {
            let mut line = queue.borrow_mut();
            if failed || elapsed > 5.0 {
                line.limit = Some(1);
            } else if elapsed < 1.5 && line.limit.is_some() {
                line.limit = line.limit.map(|n| n + 1).filter(|n| *n < AT_ONCE);
                drop(line);
                pump(&queue, ch.batch, &ch.later);
            }
        }
    }
    if what == Heard::Passing {
        let passed = answer.as_ref().ok().and_then(|(_, b)| serde_json::from_slice::<Passing>(b).ok()).map_or(0, |p| p.passed);
        ch.plan.heard(what);
        let (batch, i, later) = (ch.batch, ch.i, ch.later.clone());
        later(Box::new(move |app: &mut FileflopApp| app.upload_passing(batch, i, passed)));
        drop(ch);
        let c = c.clone();
        net::spawn(async move {
            net::pause((ASK_PASSING * 1000.0) as i32).await;
            step(&c);
        });
        return;
    }
    let was_waiting = ch.plan.failed > 0;
    if let Heard::Held(h) = &what {
        ch.last_id = Some(h.id.clone());
    }
    ch.plan.heard(what);
    let (batch, i, later, wait) = (ch.batch, ch.i, ch.later.clone(), ch.plan.wait());
    if wait > 0.0 {
        later(Box::new(move |app: &mut FileflopApp| app.upload_waiting(batch, i, None)));
        drop(ch);
        let c = c.clone();
        net::spawn(async move {
            net::pause((wait * 1000.0) as i32).await;
            step(&c);
        });
        return;
    }
    let (have, percent) = (ch.plan.have, ch.plan.percent());
    if was_waiting {
        later(Box::new(move |app: &mut FileflopApp| app.upload_going_on(batch, i, have, percent)));
    } else {
        later(Box::new(move |app: &mut FileflopApp| app.upload_progress(batch, i, have)));
    }
    drop(ch);
    step(c);
}

impl Batch {
    pub fn new(id: u64, after: After, names: Vec<String>, sizes: Vec<u64>) -> Batch {
        let n = names.len();
        Batch { id, after, names, sizes, sent: vec![0; n], states: vec![State::Waiting; n], samples: VecDeque::new(), shown_rate: None, started: Instant::now(), stopped: false, said: None, reading: false, ended: false, gap: None, waiting: Vec::new(), failing_since: None, maybe: Vec::new(), passing: Vec::new(), troubled: Vec::new(), unfinished: Vec::new(), line: Rc::default(), items: Vec::new(), made: vec![None; n], kept: vec![None; n], begun: vec![None; n], goings: Vec::new(), list: false, show_done: false, rows: Vec::new(), hovered: false }
    }

    pub fn total(&self) -> u64 {
        self.sizes.iter().sum()
    }

    pub fn sent_total(&self) -> u64 {
        self.sent.iter().zip(&self.sizes).map(|(s, n)| (*s).min(*n)).sum()
    }

    pub fn arrived(&self) -> usize {
        self.states.iter().filter(|s| **s == State::Arrived).count()
    }

    /// Nothing is on its way or waiting any more, and no more files come.
    pub fn over(&self) -> bool {
        !self.reading && self.states.iter().all(|s| matches!(s, State::Arrived | State::Failed(_) | State::Stopped))
    }

    /// Cancel: files still on their way are stopped, and those not started aren't sent. A file sent whole
    /// already is left to finish: the server has all of it and keeps it.
    pub fn stop_sending(&mut self) {
        let (sent, sizes) = (&self.sent, &self.sizes);
        let whole = |i: usize| sizes[i] > 0 && sent[i] >= sizes[i];
        {
            let mut line = self.line.borrow_mut();
            line.stopped = true;
            line.queue.clear();
            let (keep, stop): (Vec<_>, Vec<_>) = std::mem::take(&mut line.running).into_iter().partition(|(i, _)| whole(*i));
            for (i, w) in stop {
                w.borrow_mut().stop();
                if !cut_short(w.borrow().reported, sizes[i]) && !self.maybe.contains(&i) {
                    self.maybe.push(i);
                }
            }
            // (One left to finish isn't sent again if its answer is lost.)
            for (_, w) in &keep {
                w.borrow_mut().again = false;
            }
            line.running = keep;
            // A file in pieces all at the server is left to be put in place; the others stop and are forgotten.
            let (keep, stop): (Vec<_>, Vec<_>) = std::mem::take(&mut line.chains).into_iter().partition(|(_, c)| c.borrow().finishing());
            for (_, c) in stop {
                c.borrow_mut().stop();
            }
            line.chains = keep;
        }
        // (A folder still being read: what is found after isn't sent.)
        self.reading = false;
        for i in 0..self.states.len() {
            if self.states[i] == State::Waiting || self.states[i] == State::Sending && !whole(i) {
                self.states[i] = State::Stopped;
            }
        }
        self.stopped = true;
        self.gap = None;
        self.waiting.clear();
    }

    /// All of a file has gone: it is left to finish, Cancel or not.
    fn all_sent(&self, i: usize) -> bool {
        self.sizes[i] > 0 && self.sent[i] >= self.sizes[i]
    }

    /// May this one file be cancelled?
    pub fn can_stop(&self, i: usize) -> bool {
        self.states[i] == State::Waiting || self.states[i] == State::Sending && !self.all_sent(i)
    }

    /// Cancel of one file; the others go on. False: it is past that.
    pub fn stop_file(&mut self, i: usize) -> bool {
        if !self.can_stop(i) {
            return false;
        }
        {
            let mut line = self.line.borrow_mut();
            line.queue.retain(|q| q.0 != i);
            let mut was_on_way = false;
            if let Some(at) = line.running.iter().position(|(j, _)| *j == i) {
                let w = line.running[at].1.clone();
                // (Its answer is on the way to the page: that counts.)
                if w.borrow().done.is_none() {
                    return false;
                }
                w.borrow_mut().stop();
                if !cut_short(w.borrow().reported, self.sizes[i]) && !self.maybe.contains(&i) {
                    self.maybe.push(i);
                }
                line.running.remove(at);
                was_on_way = true;
            }
            if let Some(at) = line.chains.iter().position(|(j, _)| *j == i) {
                let c = line.chains[at].1.clone();
                if c.borrow().done.is_none() {
                    return false;
                }
                c.borrow_mut().stop();
                line.chains.remove(at);
                was_on_way = true;
            }
            // (Its place among those on their way is free: it will never answer.)
            if was_on_way {
                line.on_way = line.on_way.saturating_sub(1);
                line.big_on_way = line.big_on_way.saturating_sub(usize::from(self.sizes[i] > SMALL));
            }
        }
        self.states[i] = State::Stopped;
        self.waiting.retain(|j| *j != i);
        self.troubled.retain(|j| *j != i);
        if self.waiting.is_empty() {
            self.gap = None;
            self.failing_since = None;
        }
        true
    }

    /// A file that failed is put back into the line, under the same `once=`: what the server may have of it
    /// already isn't stored a second time.
    fn try_again(&mut self, i: usize) -> bool {
        if !matches!(self.states[i], State::Failed(_)) {
            return false;
        }
        let Some((url, body)) = self.items.get(i).cloned() else { return false };
        let mut line = self.line.borrow_mut();
        line.stopped = false;
        line.queue.push_back((i, url, body, self.sizes[i]));
        self.states[i] = State::Waiting;
        self.sent[i] = 0;
        self.begun[i] = None;
        self.goings.retain(|g| g.0 != i);
        self.stopped = false;
        self.rows.clear();
        true
    }

    fn going(&mut self, i: usize, percent: u32, now: f64) {
        self.goings.retain(|g| g.0 != i);
        self.goings.push((i, percent, now));
    }

    /// What a file's row says of it at `now`, and whether that is bad news.
    pub fn row_words(&self, i: usize, now: f64) -> (String, bool) {
        let name = self.names[i].rsplit('/').next().unwrap_or_default();
        let may = || tf("\"{name}\" may have arrived. Look in the folder before sending it again.", &[("name", &name)]);
        match &self.states[i] {
            State::Waiting => (t("Waiting").into(), false),
            State::Arrived => match &self.kept[i] {
                Some(kept) => (tf("Done, kept as \"{name}\"", &[("name", kept)]), false),
                None => (t("Done").into(), false),
            },
            State::Failed(why) if self.maybe.contains(&i) => (format!("{why} {}", may()), true),
            State::Failed(why) => (why.clone(), true),
            State::Stopped if self.maybe.contains(&i) => (may(), false),
            State::Stopped => (tf("\"{name}\" didn't arrive; nothing of it was kept.", &[("name", &name)]), false),
            State::Sending if self.waiting.contains(&i) => (t("Waiting for the connection…").into(), false),
            State::Sending if self.passing.iter().any(|p| p.0 == i) && !self.waiting.contains(&i) => (self.passing.iter().filter(|p| p.0 == i).map(|p| passing_text(p.1, self.sizes[i])).collect(), false),
            State::Sending if self.all_sent(i) => (t("Finishing…").into(), false),
            State::Sending => {
                if let Some((_, percent, _)) = self.goings.iter().find(|g| g.0 == i && now - g.2 < GOING_ON_FOR) {
                    return (tf("Going on at {n} %", &[("n", percent)]), false);
                }
                let (sent, size) = (self.sent[i].min(self.sizes[i]), self.sizes[i]);
                let mut out = format!("{} %", if size == 0 { 0 } else { sent * 100 / size });
                if let Some((since, had)) = self.begun[i].filter(|b| now - b.0 >= STEADY_AFTER && sent > b.1) {
                    let rate = (sent - had) as f64 / (now - since);
                    out = format!("{out}  ·  {}  ·  {}", speed(rate), time_left((size - sent) as f64 / rate));
                }
                (out, false)
            }
        }
    }

    /// The files of the list: those that failed first, then the others as they were chosen; the finished ones
    /// only when asked for.
    fn list_rows(&mut self) {
        if self.hovered && !self.rows.is_empty() {
            return;
        }
        let failed = |s: &State| matches!(s, State::Failed(_));
        let mut rows: Vec<usize> = (0..self.states.len()).filter(|i| failed(&self.states[*i])).collect();
        rows.extend((0..self.states.len()).filter(|i| !failed(&self.states[*i]) && (self.show_done || self.states[*i] != State::Arrived)));
        self.rows = rows;
    }

    /// Everything has been sent; the server is still putting it in place.
    pub fn finishing(&self) -> bool {
        !self.reading && self.total() > 0 && self.sent_total() >= self.total()
    }

    /// The first file that failed, with why.
    pub fn failure(&self) -> Option<(&str, &str)> {
        self.states.iter().zip(&self.names).find_map(|(s, n)| if let State::Failed(why) = s { Some((n.as_str(), why.as_str())) } else { None })
    }

    /// The share sent, 0 to 1 (by count of files when they are all empty).
    pub fn fraction(&self) -> f32 {
        let total = self.total();
        if total == 0 {
            return self.arrived() as f32 / self.names.len().max(1) as f32;
        }
        (self.sent_total() as f64 / total as f64).clamp(0.0, 1.0) as f32
    }

    /// The file being sent now (the first of those on their way), for a batch of several.
    pub fn current(&self) -> Option<&str> {
        self.states.iter().position(|s| *s == State::Sending).map(|i| self.names[i].as_str())
    }

    /// Notes how much has gone at `now`.
    pub fn note(&mut self, now: f64) {
        let sent = self.sent_total();
        self.samples.push_back((now, sent));
        while self.samples.len() > 2 && self.samples.get(1).map(|(t, _)| now - t >= WINDOW).unwrap_or(false) {
            self.samples.pop_front();
        }
    }

    /// Bytes a second, averaged over the last few seconds; None while it isn't steady yet.
    pub fn rate(&mut self, now: f64) -> Option<f64> {
        if now < STEADY_AFTER {
            return None;
        }
        let (t0, s0) = *self.samples.front()?;
        let (t1, s1) = *self.samples.back()?;
        if t1 - t0 < WINDOW * 0.4 {
            return self.shown_rate.map(|(_, r)| r);
        }
        if s1 <= s0 {
            // (Nothing has moved for a while: no speed rather than an old one.)
            self.shown_rate = None;
            return None;
        }
        let fresh = (s1 - s0) as f64 / (t1 - t0);
        match self.shown_rate {
            Some((at, r)) if now - at < SHOWN_EVERY => Some(r),
            _ => {
                self.shown_rate = Some((now, fresh));
                Some(fresh)
            }
        }
    }

    /// Seconds left at that speed.
    pub fn left(&mut self, now: f64) -> Option<f64> {
        let rate = self.rate(now)?;
        (rate > 0.0).then(|| self.total().saturating_sub(self.sent_total()) as f64 / rate)
    }

    /// "12 files", or the one file's name.
    pub fn what(&self) -> String {
        match (&self.after, self.names.len()) {
            (After::Tree(top), _) => tf("\"{name}\"", &[("name", top)]),
            (_, 1) => tf("\"{name}\"", &[("name", &self.names[0])]),
            (_, n) => files(n),
        }
    }

    /// The card's title while it runs. (Several files are a plural, which "{what}" of one name isn't.)
    pub fn uploading_text(&self) -> String {
        match (&self.after, self.names.len()) {
            (After::Tree(_), _) | (_, 1) => tf("Uploading {what}", &[("what", &self.what())]),
            (_, n) => tf("Uploading {n} files", &[("n", &count(n))]),
        }
    }

    /// What a stopped batch says: what arrived and what didn't.
    pub fn stopped_text(&self) -> String {
        let not: Vec<&str> = self.states.iter().zip(&self.names).filter(|(s, _)| **s != State::Arrived).map(|(_, n)| n.as_str()).collect();
        let arrived = self.arrived();
        let all = files(self.names.len());
        // (One the server may have isn't said to be lost: sent again, there could be two.)
        let mut may: Vec<usize> = self.maybe.iter().copied().filter(|i| self.states[*i] != State::Arrived).collect();
        may.sort_unstable();
        if !may.is_empty() {
            let named = may.iter().map(|i| format!("\"{}\"", self.names[*i])).collect::<Vec<_>>().join(", ");
            return match self.names.len() {
                1 => tf("\"{name}\" may have arrived. Look in the folder before sending it again.", &[("name", &self.names[may[0]])]),
                _ => tf("{arrived} of {files} arrived for certain. These may have too: {names}. Look in the folder before sending them again.", &[("arrived", &arrived), ("files", &all), ("names", &named)]),
            };
        }
        match not.len() {
            0 if arrived == 1 => t("The file had arrived.").into(),
            0 => tf("All {n} files had arrived.", &[("n", &count(arrived))]),
            _ if self.names.len() == 1 => tf("\"{name}\" didn't arrive; nothing of it was kept.", &[("name", &not[0])]),
            1 => tf("{arrived} of {files} arrived; \"{name}\" didn't. Nothing of a file cut off is kept.", &[("arrived", &arrived), ("files", &all), ("name", &not[0])]),
            n => tf("{arrived} of {files} arrived; \"{name}\" and {more} more didn't. Nothing of a file cut off is kept.", &[("arrived", &arrived), ("files", &all), ("name", &not[0]), ("more", &(n - 1))]),
        }
    }

    /// What a batch with a failure says below the reason.
    pub fn failed_text(&self) -> String {
        let n = self.names.len();
        let failed = self.states.iter().filter(|s| matches!(s, State::Failed(_))).count();
        match (n, failed) {
            (1, _) => String::new(),
            (_, 1) => tf("{arrived} of {files} arrived.", &[("arrived", &self.arrived()), ("files", &files(n))]),
            (_, f) => tf("{arrived} of {files} arrived; {failed} didn't.", &[("arrived", &self.arrived()), ("files", &files(n)), ("failed", &f)]),
        }
    }
}

/// A value of an address as it was said, before `net::url` made it safe for one.
fn unescaped(value: &str) -> String {
    let mut out = Vec::with_capacity(value.len());
    let mut rest = value.as_bytes();
    while let Some((&first, tail)) = rest.split_first() {
        let hex = (first == b'%').then(|| tail.get(..2).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        match hex {
            Some(byte) => (out.push(byte), rest = &tail[2..]),
            None => (out.push(first), rest = tail),
        };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// "1 file", "12 files", "3,000 files".
pub fn files(n: usize) -> String {
    if n == 1 {
        t("1 file").into()
    } else {
        tf("{n} files", &[("n", &count(n))])
    }
}

/// 12345 as "12,345".
fn count(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// What the card says while a folder dropped is still being read.
pub fn reading_text(found: usize) -> String {
    match found {
        0 => t("Reading the folder…").into(),
        1 => t("Reading the folder… 1 file found").into(),
        n => tf("Reading the folder… {n} files found", &[("n", &count(n))]),
    }
}

/// Is the folder shown to be read again while files arrive? When some arrived since it was last read, that
/// was at least `LOOK_EVERY` ago (or never), and the last reading has been answered.
pub fn look_due(since_last: Option<f64>, arrived_since: bool, listing: bool) -> bool {
    arrived_since && !listing && since_last.is_none_or(|s| s >= LOOK_EVERY)
}

/// "18 MB/s".
pub fn speed(rate: f64) -> String {
    format!("{}/s", human_size(rate as u64))
}

/// "40 s left", "3 min left", "1 h 5 min left": rounded, so it doesn't jump.
pub fn time_left(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    if s < 10 {
        t("a few seconds left").into()
    } else if s < 60 {
        tf("{n} s left", &[("n", &(s.div_ceil(5) * 5))])
    } else if s < 3600 {
        tf("{n} min left", &[("n", &s.div_ceil(60))])
    } else {
        let m = s.div_ceil(60);
        tf("{h} h {m} min left", &[("h", &(m / 60)), ("m", &(m % 60))])
    }
}

/// A folder dropped onto the page, as start.js hands it over in parts: the batch it goes into (None: refused),
/// and where.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
struct Dropped {
    drop: u64,
    batch: Option<u64>,
    root: String,
    dir: String,
}

#[derive(Default)]
pub struct Uploads {
    pub batches: Vec<Batch>,
    next: u64,
    drops: Vec<Dropped>,
    /// Files arrived into folders (not onto an FTP server or a bucket) since the page started, and how many of
    /// them there were when the folder shown was last read again for them, and when.
    arrived: usize,
    looked_at: usize,
    looked: Option<Instant>,
}

impl Uploads {
    /// Something is still on its way (leaving the page asks first).
    pub fn running(&self) -> bool {
        self.batches.iter().any(|b| !b.over())
    }

    /// How many batches are still on their way (each counts once in the page's `busy`).
    pub fn sending(&self) -> usize {
        self.batches.iter().filter(|b| !b.over()).count()
    }

    /// Stops everything at once, without a word (signing out); returns how many batches were still on
    /// their way (each one counted as busy).
    pub fn stop_all(&mut self) -> usize {
        let running = self.batches.iter().filter(|b| !b.over()).count();
        for b in &mut self.batches {
            let mut line = b.line.borrow_mut();
            line.stopped = true;
            line.queue.clear();
            for (_, w) in line.running.drain(..) {
                w.borrow_mut().stop();
            }
            // (Signed out: what the server has of a file in pieces is kept, to go on with later.)
            for (_, c) in line.chains.drain(..) {
                let mut c = c.borrow_mut();
                c.stopped = true;
                if let Some(s) = &c.now {
                    s.stop();
                }
            }
        }
        self.batches.clear();
        self.drops.clear();
        net::leaving_asks(false);
        running
    }

    fn find(&mut self, id: u64) -> Option<&mut Batch> {
        self.batches.iter_mut().find(|b| b.id == id)
    }
}

/// The size of what is sent.
fn size_of(body: &Body) -> u64 {
    match body {
        Body::Empty => 0,
        Body::Json(t) => t.len() as u64,
        #[cfg(target_arch = "wasm32")]
        Body::File(f) => f.size().max(0.0) as u64,
    }
}

/// The uploads of a folder's files ("Trip/Day 1/a.jpg") into `dir` of the place `root`: the folders inside
/// are made by the server (`sub`).
fn folder_items(root: &str, dir: &str, files: Vec<(String, Body)>) -> Vec<(String, String, Body)> {
    files
        .into_iter()
        .map(|(path, body)| {
            let (sub, name) = match path.rsplit_once('/') {
                Some((sub, name)) => (sub.to_string(), name.to_string()),
                None => (String::new(), path.clone()),
            };
            (path, net::url("/api/upload", &[("root", root), ("dir", dir), ("name", &name), ("sub", &sub), ("notes", "no")]), body)
        })
        .collect()
}

impl FileflopApp {
    /// Sends files (name, address, what), a few at a time, with the card showing how far they are.
    pub fn start_upload(&mut self, after: After, items: Vec<(String, String, Body)>) {
        if items.is_empty() {
            return;
        }
        let id = self.begin_upload(after, false);
        self.add_to_upload(id, items);
    }

    /// A new batch, empty; `reading`: its files come later, as a folder dropped is read.
    fn begin_upload(&mut self, after: After, reading: bool) -> u64 {
        let id = self.uploads.next;
        self.uploads.next += 1;
        let mut batch = Batch::new(id, after, Vec::new(), Vec::new());
        batch.reading = reading;
        self.uploads.batches.push(batch);
        self.busy += 1;
        net::leaving_asks(true);
        // (The card appears after half a second, also when nothing else asks for a frame.)
        self.repaint_after(Duration::from_secs_f64(SHOW_AFTER + 0.05));
        id
    }

    /// More files for a batch; they start as soon as there is room.
    fn add_to_upload(&mut self, id: u64, items: Vec<(String, String, Body)>) {
        let later = self.later_jobs();
        let Some(b) = self.uploads.find(id) else { return };
        if b.stopped || b.ended {
            return;
        }
        {
            let mut line = b.line.borrow_mut();
            for (name, url, body) in items {
                let size = size_of(&body);
                line.queue.push_back((b.names.len(), url.clone(), body.clone(), size));
                b.items.push((url, body));
                b.made.push(None);
                b.kept.push(None);
                b.begun.push(None);
                b.names.push(name);
                b.sizes.push(size);
                b.sent.push(0);
                b.states.push(State::Waiting);
            }
        }
        let line = b.line.clone();
        pump(&line, id, &later);
    }

    fn upload_started(&mut self, id: u64, i: usize) {
        let Some(b) = self.uploads.find(id) else { return };
        if b.states[i] == State::Waiting {
            b.states[i] = State::Sending;
        }
    }

    fn upload_progress(&mut self, id: u64, i: usize, sent: u64) {
        let Some(b) = self.uploads.find(id) else { return };
        if b.states[i] == State::Sending {
            b.sent[i] = sent;
            if sent > 0 && b.begun[i].is_none() {
                b.begun[i] = Some((b.started.elapsed().as_secs_f64(), sent));
            }
            // (A file that never lost its connection is going: nothing keeps failing. One that did sends some
            // bytes with every try, so its bytes say nothing.)
            if sent > 0 && !b.troubled.contains(&i) {
                b.failing_since = None;
            }
            // (One that waited is moving again.)
            if sent > 0 && b.waiting.contains(&i) {
                b.waiting.retain(|j| *j != i);
                let now = b.started.elapsed().as_secs_f64();
                b.gap = Some(Gap::GoingOn((b.fraction() * 100.0).floor() as u32, now));
                let percent = (sent.min(b.sizes[i]) as f64 * 100.0 / b.sizes[i].max(1) as f64).floor() as u32;
                b.going(i, percent, now);
            }
            let now = b.started.elapsed().as_secs_f64();
            b.note(now);
        }
    }

    /// A file is all at the server, and `passed` bytes of it have gone on to the storage.
    fn upload_passing(&mut self, id: u64, i: usize, passed: u64) {
        let Some(b) = self.uploads.find(id) else { return };
        if b.states[i] != State::Sending {
            return;
        }
        b.sent[i] = b.sizes[i];
        b.passing.retain(|(j, _)| *j != i);
        b.passing.push((i, passed));
        if b.waiting.contains(&i) {
            b.waiting.retain(|j| *j != i);
        }
        if b.waiting.is_empty() {
            b.gap = None;
            b.failing_since = None;
        }
    }

    /// A file lost its connection and waits to go on.
    fn upload_waiting(&mut self, id: u64, i: usize, reported: Option<(u64, f64)>) {
        let Some(b) = self.uploads.find(id) else { return };
        if b.states[i] == State::Sending {
            b.gap = Some(Gap::Waiting);
            let now = b.started.elapsed().as_secs_f64();
            b.failing_since.get_or_insert(now);
            if !b.troubled.contains(&i) {
                b.troubled.push(i);
            }
            if !b.waiting.contains(&i) {
                b.waiting.push(i);
            }
            b.begun[i] = None;
            b.goings.retain(|g| g.0 != i);
            // (One sent whole starts over: not counted as there, and Cancel stops it.)
            if b.line.borrow().running.iter().any(|(j, _)| *j == i) {
                if !cut_short(reported, b.sizes[i]) && !b.maybe.contains(&i) {
                    b.maybe.push(i);
                }
                b.sent[i] = 0;
            }
        }
    }

    /// The connection is back: the file goes on from what the server has.
    fn upload_going_on(&mut self, id: u64, i: usize, have: u64, percent: u32) {
        let Some(b) = self.uploads.find(id) else { return };
        if b.states[i] == State::Sending {
            b.sent[i] = have;
            b.waiting.retain(|j| *j != i);
            b.failing_since = None;
            let now = b.started.elapsed().as_secs_f64();
            b.gap = Some(Gap::GoingOn(percent, now));
            b.going(i, percent, now);
            b.note(now);
        }
    }

    fn upload_done(&mut self, id: u64, i: usize, answer: Result<(u16, Vec<u8>), String>) {
        // (409 is also what the page says itself of a file it can't read any more.)
        let refused = matches!(answer, Ok((400..=408 | 410..=428 | 430..=499 | 507, _)));
        let (signed_out, result) = crate::app::answer_of(answer);
        let result = result.map_err(|why| in_my_words(&why));
        let Some(b) = self.uploads.find(id) else { return };
        {
            let mut line = b.line.borrow_mut();
            line.running.retain(|(j, _)| *j != i);
            if result.is_err() {
                let its = line.chains.iter().find(|(j, _)| *j == i).and_then(|(_, c)| c.try_borrow().ok().and_then(|c| c.plan.id.clone().or_else(|| c.last_id.clone())));
                b.unfinished.extend(its);
            }
            line.chains.retain(|(j, _)| *j != i);
        }
        let waited = b.waiting.contains(&i);
        b.waiting.retain(|j| *j != i);
        b.passing.retain(|(j, _)| *j != i);
        // (A file stopped by Cancel whose answer was already on its way: what the server said counts.)
        if !matches!(b.states[i], State::Sending | State::Stopped) {
            return;
        }
        if signed_out && self.user.is_some() {
            // (Signing out stops every upload, this one too.)
            self.signed_out();
            self.sign_in.error = Some(t("You were signed out. Please sign in again.").into());
            return;
        }
        match result {
            Ok(bytes) => {
                b.states[i] = State::Arrived;
                b.sent[i] = b.sizes[i];
                b.troubled.retain(|j| *j != i);
                b.failing_since = None;
                if waited && b.waiting.is_empty() && b.gap == Some(Gap::Waiting) {
                    let now = b.started.elapsed().as_secs_f64();
                    b.gap = Some(Gap::GoingOn((b.fraction() * 100.0).floor() as u32, now));
                }
                let said = serde_json::from_slice::<fileflop_shared::api::OpResult>(&bytes).ok().map(|r| r.text);
                let one = b.names.len() == 1;
                let stored = serde_json::from_slice::<fileflop_shared::api::OpResult>(&bytes).ok();
                if let Some(r) = stored {
                    b.made[i] = r.select.into_iter().next();
                    let own = b.names[i].rsplit('/').next().unwrap_or_default();
                    b.kept[i] = r.text.split('"').nth(1).filter(|name| *name != own).map(str::to_string);
                }
                let counts = b.after != After::Remote;
                let mut left = None;
                if one {
                    b.said = said.map(|text| in_my_words(&text));
                } else {
                    left = said.filter(|text| text.contains(LEFT_THERE) || text.contains(HALF_THERE)).map(|text| in_my_words(&text));
                }
                if counts {
                    self.uploads.arrived += 1;
                }
                // (The end of a batch only counts: what stays on the server is said as it comes.)
                if let Some(left) = left {
                    self.toast(left);
                }
            }
            Err(e) if b.states[i] == State::Sending => {
                // (The server said no: it doesn't have it.)
                if refused {
                    b.maybe.retain(|j| *j != i);
                }
                b.states[i] = State::Failed(e);
                // (Refused for good: nothing waits for it any more.)
                if b.waiting.is_empty() && b.gap == Some(Gap::Waiting) {
                    b.gap = None;
                    b.failing_since = None;
                }
            }
            Err(_) => {}
        }
        let Some(b) = self.uploads.find(id) else { return };
        let now = b.started.elapsed().as_secs_f64();
        b.note(now);
        self.check_over(id);
    }

    /// When a batch has nothing more on its way or to come, the page goes on (once).
    fn check_over(&mut self, id: u64) {
        if self.uploads.find(id).is_some_and(|b| b.over() && !b.ended) {
            self.upload_over(id);
        }
    }

    /// A batch has nothing more on its way: the folder is read again (also when it was stopped or part
    /// failed); a batch that went well says so and goes, one with a failure stays on the card.
    fn upload_over(&mut self, id: u64) {
        let Some(b) = self.uploads.find(id) else { return };
        b.ended = true;
        let (after, failed, n, stopped) = (b.after.clone(), b.failure().is_some(), b.names.len(), b.stopped || b.states.contains(&State::Stopped));
        // (A list that is open stays, to look at and to go from.)
        let listed = b.list;
        let said = b.said.clone();
        self.busy = self.busy.saturating_sub(1);
        if n == 0 {
            // (A folder dropped that held nothing.)
            self.uploads.batches.retain(|b| b.id != id);
            if !stopped {
                self.toast(t("That folder is empty: nothing to upload"));
            }
        } else if !failed && !stopped {
            if !listed {
                self.uploads.batches.retain(|b| b.id != id);
            }
            let text = match &after {
                After::Tree(top) => tf("Uploaded \"{name}\" ({files})", &[("name", top), ("files", &files(n))]),
                _ if n == 1 => said.unwrap_or_else(|| t("Uploaded 1 file").into()),
                _ => tf("Uploaded {files}", &[("files", &files(n))]),
            };
            if !listed {
                self.toast(text);
            }
        }
        net::leaving_asks(self.uploads.running());
        match after {
            After::Remote => self.remote_list(),
            _ if n == 0 => {}
            After::Tree(_) => {
                // (The folder tree shows the new folders now, not at the index's next turn.)
                self.index_again_now();
                self.reload();
            }
            After::Folder => self.reload(),
        }
        self.uploads.looked_at = self.uploads.arrived;
        self.uploads.looked = Some(Instant::now());
    }

    /// Cancel: what is on its way is stopped (the server keeps nothing of a file cut off), the rest isn't sent.
    /// (Files sent whole are being put in place by the server: their answers end the batch.)
    pub fn stop_upload(&mut self, id: u64) {
        let Some(b) = self.uploads.find(id) else { return };
        if b.over() {
            return;
        }
        b.stop_sending();
        self.check_over(id);
    }

    /// "Dismiss": the card goes, and the server drops what it has of the files that failed, so that their room
    /// is free. (Not of one that is being sent again, by choosing the same file once more.)
    pub fn dismiss_upload(&mut self, id: u64) {
        let Some(at) = self.uploads.batches.iter().position(|b| b.id == id) else { return };
        let gone = self.uploads.batches.remove(at);
        let later: Later = {
            let l = self.later();
            Rc::new(move |job| l(job))
        };
        for its in &gone.unfinished {
            let sent_again = self.uploads.batches.iter().any(|b| {
                b.line.borrow().chains.iter().any(|(_, c)| c.borrow().plan.id.as_deref() == Some(its) || c.borrow().last_id.as_deref() == Some(its))
            });
            if !sent_again {
                forget(its, &later);
            }
        }
    }

    /// While files arrive into the folders of a place, the folder shown is read again every few seconds.
    fn upload_looks(&mut self) {
        let into_folders = self.uploads.batches.iter().any(|b| !b.over() && b.after != After::Remote);
        let since = self.uploads.looked.map(|t| t.elapsed().as_secs_f64());
        if into_folders && look_due(since, self.uploads.arrived > self.uploads.looked_at, self.listing) {
            self.uploads.looked_at = self.uploads.arrived;
            self.uploads.looked = Some(Instant::now());
            self.upload_look();
        }
    }

    /// "Upload a folder…": the files of a folder chosen on the computer ("Trip/Day 1/a.jpg") into the folder
    /// shown; the server makes the folders.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn upload_folder(&mut self, files: Vec<(String, Body)>) {
        if files.is_empty() {
            return;
        }
        let (root, dir) = match self.folder_target() {
            Ok(t) => t,
            Err(e) => return self.oops(e),
        };
        let top = files.first().and_then(|(p, _)| p.split('/').next()).unwrap_or_default().to_string();
        let items = folder_items(&root, &dir, files);
        self.start_upload(After::Tree(top), items);
    }

    /// Where a folder from the computer goes: the place and the folder shown (the person's own files when
    /// something else is shown), or why it can't.
    fn folder_target(&mut self) -> Result<(String, String), String> {
        if !self.may().upload {
            return Err(t("You may not upload. Ask an admin.").into());
        }
        if !self.features().folder_uploads {
            return Err(t("Uploading folders is switched off here.").into());
        }
        self.check_writable()?;
        if !matches!(self.place, Place::Files(_)) {
            self.go(Place::Files(self.home.clone()));
        }
        Ok((self.root_id(), self.current_dir().to_string_lossy().to_string()))
    }

    /// A part of a folder dropped onto the page (start.js reads it and hands it over as it goes: first with
    /// nothing, last with how many things couldn't be read). The batch starts with the first part, so the card
    /// says at once what happens, and files go while the rest is still being read.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn folder_drop_came(&mut self, drop: u64, top: String, files: Vec<(String, Body)>, unread: usize, last: bool) {
        let known = self.uploads.drops.iter().position(|d| d.drop == drop);
        let k = match known {
            Some(k) => k,
            None => {
                let batch = if self.user.is_none() || self.dialog.is_some() {
                    None
                } else if self.place == Place::Pads {
                    self.oops(t("A folder can't be put into a pad. Drop files."));
                    None
                } else {
                    match self.folder_target() {
                        Ok((root, dir)) => Some((self.begin_upload(After::Tree(top), true), root, dir)),
                        Err(e) => {
                            self.oops(e);
                            None
                        }
                    }
                };
                let (batch, root, dir) = match batch {
                    Some((id, root, dir)) => (Some(id), root, dir),
                    None => (None, String::new(), String::new()),
                };
                self.uploads.drops.push(Dropped { drop, batch, root, dir });
                self.uploads.drops.len() - 1
            }
        };
        let d = &self.uploads.drops[k];
        let Some(id) = d.batch else {
            if last {
                self.uploads.drops.remove(k);
            }
            return;
        };
        let items = folder_items(&d.root, &d.dir, files);
        if !items.is_empty() {
            self.add_to_upload(id, items);
        }
        if last {
            self.uploads.drops.remove(k);
            if unread > 0 && self.uploads.find(id).is_some_and(|b| !b.stopped) {
                self.oops(t("Part of what was dropped couldn't be read by the browser. The rest is uploaded."));
            }
            if let Some(b) = self.uploads.find(id) {
                b.reading = false;
            }
            self.check_over(id);
        }
    }

    fn stop_file(&mut self, id: u64, i: usize) {
        let later = self.later_jobs();
        let Some(b) = self.uploads.find(id) else { return };
        if !b.stop_file(i) {
            return;
        }
        let line = b.line.clone();
        pump(&line, id, &later);
        net::leaving_asks(self.uploads.running());
        self.check_over(id);
    }

    fn try_file_again(&mut self, id: u64, i: usize) {
        let later = self.later_jobs();
        let Some(b) = self.uploads.find(id) else { return };
        if !b.try_again(i) {
            return;
        }
        let line = b.line.clone();
        if std::mem::replace(&mut b.ended, false) {
            self.busy += 1;
            net::leaving_asks(true);
        }
        pump(&line, id, &later);
    }

    /// To where an arrived file is, with it selected.
    fn show_uploaded(&mut self, id: u64, i: usize) {
        let Some(b) = self.uploads.find(id) else { return };
        let (made, url) = (b.made[i].clone(), b.items.get(i).map(|item| item.0.clone()).unwrap_or_default());
        if let Some(path) = made {
            let Some(folder) = path.parent() else { return };
            self.go(Place::Files(folder.to_path_buf()));
            self.selection.insert(path);
            return;
        }
        // (Onto external storage: its folder.)
        let said = |key: &str| url.split_once('?').and_then(|(_, q)| q.split('&').find_map(|p| p.strip_prefix(key)?.strip_prefix('='))).map(unescaped).unwrap_or_default();
        let (mount, folder) = (said("mount"), said("path"));
        if !mount.is_empty() {
            self.open_remote(&mount);
            self.remote_go(folder);
        }
    }

    /// May the row of this file offer to go to it?
    fn can_show(b: &Batch, i: usize) -> bool {
        b.states[i] == State::Arrived && (b.made[i].is_some() || b.after == After::Remote)
    }

    fn later_jobs(&mut self) -> Later {
        let l = self.later();
        Rc::new(move |job| l(job))
    }

    /// The card at the foot of the page, in the middle, one part per batch. Toasts and "Undo" go above it
    /// (`above_uploads`).
    pub fn uploads_ui(&mut self, ctx: &egui::Context) {
        self.upload_looks();
        let shown: Vec<u64> = self.uploads.batches.iter().filter(|b| b.over() || b.reading || b.started.elapsed().as_secs_f64() >= SHOW_AFTER).map(|b| b.id).collect();
        if shown.is_empty() {
            ctx.data_mut(|d| d.insert_temp(card_height_id(), 0.0f32));
            return;
        }
        if self.uploads.running() {
            // (The speed and the time left move on also between two pieces of news.)
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        let pal = self.pal;
        let width = 480.0f32.min(ctx.content_rect().width() - 32.0).max(200.0);
        let mut stop = None;
        let mut dismiss = None;
        let mut asked = None;
        let card = egui::Area::new(egui::Id::unique("uploads")).anchor(Align2::CENTER_BOTTOM, egui::vec2(0.0, -16.0)).order(egui::Order::Foreground).show(ctx, |ui| {
            Frame::new().fill(pal.raised).stroke(Stroke::new(1.0, pal.border)).corner_radius(CornerRadius::same(14)).inner_margin(Margin::same(14)).show(ui, |ui| {
                ui.set_width(width - 28.0);
                ui.spacing_mut().item_spacing.y = 4.0;
                for (k, id) in shown.iter().enumerate() {
                    let Some(b) = self.uploads.find(*id) else { continue };
                    if k > 0 {
                        ui.add_space(6.0);
                        let y = ui.cursor().top();
                        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, pal.border));
                        ui.add_space(8.0);
                    }
                    match batch_ui(ui, b, &pal) {
                        Some(Press::Stop) => stop = Some(*id),
                        Some(Press::Dismiss) => dismiss = Some(*id),
                        Some(other) => asked = Some((*id, other)),
                        None => {}
                    }
                }
            });
        });
        ctx.data_mut(|d| d.insert_temp(card_height_id(), card.response.rect.height()));
        if let Some(id) = stop {
            self.stop_upload(id);
        }
        if let Some(id) = dismiss {
            self.dismiss_upload(id);
        }
        match asked {
            Some((id, Press::StopFile(i))) => self.stop_file(id, i),
            Some((id, Press::Again(i))) => self.try_file_again(id, i),
            Some((id, Press::Show(i))) => self.show_uploaded(id, i),
            // (One list at a time: the card stays a card.)
            Some((id, Press::List)) => self.uploads.batches.iter_mut().for_each(|b| b.list = b.id == id && !b.list),
            _ => {}
        }
    }
}

fn card_height_id() -> egui::Id {
    egui::Id::unique("uploads-card-height")
}

/// How far up from the foot of the page a toast or "Undo" goes so the uploads card doesn't cover it: `own`
/// (its own distance) without the card, above the card with it.
pub fn above_uploads(ctx: &egui::Context, own: f32) -> f32 {
    let card = ctx.data(|d| d.get_temp::<f32>(card_height_id())).unwrap_or(0.0);
    if card > 0.0 {
        16.0 + card + 10.0
    } else {
        own
    }
}

/// Rows drawn beyond those in view.
const BEYOND: usize = 8;
/// The list holds its order this many seconds after the pointer over it last moved.
const HELD: f32 = 2.0;
#[cfg(test)]
thread_local! {
    /// The file whose button the keyboard is on.
    static FOCUSED: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// The least room the title has beside the card's buttons.
const TITLE: f32 = 220.0;

#[derive(Clone, Copy)]
enum Press {
    Stop,
    Dismiss,
    List,
    StopFile(usize),
    Again(usize),
    Show(usize),
}

/// One batch on the card.
fn batch_ui(ui: &mut Ui, b: &mut Batch, pal: &Pal) -> Option<Press> {
    let mut press = None;
    let now = b.started.elapsed().as_secs_f64();
    let failure = b.failure().map(|(n, w)| (n.to_string(), w.to_string()));
    let one_stopped = b.states.contains(&State::Stopped);
    let (title, ink) = if b.stopped || b.over() && failure.is_none() && one_stopped {
        (t("Upload stopped").to_string(), pal.text)
    } else if let Some((name, _)) = &failure {
        let name = name.rsplit('/').next().unwrap_or(name);
        (tf("Couldn't upload \"{name}\"", &[("name", &name)]), pal.danger)
    } else if b.over() {
        (tf("Uploaded {files}", &[("files", &files(b.arrived()))]), pal.text)
    } else {
        (b.uploading_text(), pal.text)
    };
    // The title, and the buttons on its right: under it on a narrow card, so that it can be read.
    let over = b.over();
    let second = if b.names.len() > 1 {
        Some((if b.list { t("Hide files") } else { t("Show files") }, Press::List))
    } else {
        (failure.is_some() && over).then(|| (t("Try again"), Press::Again(0)))
    };
    let first = if over {
        Some((t("Dismiss"), Press::Dismiss))
    } else {
        (!b.finishing()).then(|| (t("Cancel"), Press::Stop))
    };
    let buttons = [first, second];
    let wide: f32 = buttons.iter().flatten().map(|(label, _)| text_width(ui.painter(), label, font(13.5)) + 34.0).sum();
    let under = ui.available_width() - wide < TITLE;
    let draw = |ui: &mut Ui, press: &mut Option<Press>| {
        for (label, asks) in buttons.iter().flatten() {
            if soft_button(ui, label, None, pal, false).clicked() {
                *press = Some(*asks);
            }
        }
    };
    let titled = |ui: &mut Ui| {
        let room = ui.available_width();
        let g = elided(ui.painter(), &title, font(14.0), ink, room);
        let (r, _) = ui.allocate_exact_size(egui::vec2(room, if under { 22.0 } else { 36.0 }), Sense::hover());
        ui.painter().galley(egui::pos2(r.min.x, r.center().y - g.size().y / 2.0), g, ink);
    };
    if under {
        titled(ui);
    }
    button_row(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        draw(ui, &mut press);
        if !under {
            titled(ui);
        }
    });
    if over {
        let reason = failure.map(|(_, why)| why);
        let words = if b.stopped || one_stopped {
            [reason.unwrap_or_default(), b.stopped_text()].join(" ").trim().to_string()
        } else {
            match reason {
                Some(why) => format!("{why} {}", b.failed_text()).trim().to_string(),
                None => String::new(),
            }
        };
        if !words.is_empty() {
            ui.add(egui::Label::new(RichText::new(words).font(font(12.5)).color(pal.subtle)).wrap());
        }
        if b.list {
            list_ui(ui, b, pal, now).inspect(|p| press = Some(*p));
        }
        return press;
    }
    // (Noted at every frame too, so the speed falls when nothing moves.)
    b.note(now);
    // A batch of several: the file on its way now.
    if b.names.len() > 1 && !b.list {
        if let Some(name) = b.current() {
            let g = elided(ui.painter(), name, font(12.5), pal.faint, ui.available_width());
            let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), g.size().y), Sense::hover());
            ui.painter().galley(r.min, g, pal.faint);
        }
    }
    ui.add_space(2.0);
    let fraction = b.fraction();
    let (bar, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.0), Sense::hover());
    ui.painter().rect_filled(bar, CornerRadius::same(3), pal.hover);
    if fraction > 0.0 {
        let mut done = bar;
        done.max.x = bar.min.x + (bar.width() * fraction).max(6.0);
        ui.painter().rect_filled(done, CornerRadius::same(3), pal.accent);
    }
    ui.add_space(2.0);
    let left_words = if b.reading {
        reading_text(b.names.len())
    } else if b.total() > 0 { format!("{} %  ·  {}", (fraction * 100.0).floor() as u32, tf("{sent} of {total}", &[("sent", &human_size(b.sent_total())), ("total", &human_size(b.total()))])) } else { tf("{arrived} of {files}", &[("arrived", &b.arrived()), ("files", &files(b.names.len()))]) };
    // Everything sent, the answer not there yet: the server is putting the file in its place.
    let right_words = if let Some(words) = gap_words(b.gap.as_ref(), b.failing_since, now) {
        words
    } else if let Some((i, passed)) = b.passing.first() {
        passing_text(*passed, b.sizes[*i])
    } else if b.finishing() {
        t("Finishing…").to_string()
    } else {
        match (b.rate(now), b.left(now)) {
            (Some(r), Some(l)) => format!("{}  ·  {}", speed(r), time_left(l)),
            _ => String::new(),
        }
    };
    let (line, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 18.0), Sense::hover());
    let right = ui.painter().text(line.right_center(), Align2::RIGHT_CENTER, right_words, font(12.5), pal.subtle);
    let g = elided(ui.painter(), &left_words, font(12.5), pal.subtle, line.width() - right.width() - 8.0);
    ui.painter().galley(egui::pos2(line.min.x, line.center().y - g.size().y / 2.0), g, pal.subtle);
    if b.list {
        list_ui(ui, b, pal, now).inspect(|p| press = Some(*p));
    }
    press
}

/// The files of a batch, each with its own line. Only the rows in sight are made.
fn list_ui(ui: &mut Ui, b: &mut Batch, pal: &Pal, now: f64) -> Option<Press> {
    let mut press = None;
    ui.add_space(6.0);
    let done = b.arrived();
    if done > 0 {
        button_row(ui, |ui| {
            if soft_button(ui, if b.show_done { t("Hide finished") } else { t("Show finished") }, None, pal, false).clicked() {
                b.show_done = !b.show_done;
                b.rows.clear();
            }
            let words = if done == 1 { t("1 done").to_string() } else { tf("{n} done", &[("n", &count(done))]) };
            ui.label(RichText::new(words).font(font(12.5)).color(pal.subtle));
        });
    }
    b.list_rows();
    // (Never so high that the card leaves the window.)
    let most = LIST.min(ui.ctx().content_rect().height() * 0.4).max(ROW);
    let rows = std::mem::take(&mut b.rows);
    let shown = egui::ScrollArea::vertical().id_salt(("upload-list", b.id)).max_height(most).min_scrolled_height(most).auto_shrink([false, true]).show_viewport(ui, |ui, view| {
        let pitch = ROW + ui.spacing().item_spacing.y;
        ui.set_height((rows.len() as f32 * pitch - ui.spacing().item_spacing.y).max(0.0));
        let (left, top, width) = (ui.max_rect().left(), ui.max_rect().top(), ui.available_width());
        // (A few rows beyond what shows are there too, for Tab to go on to.)
        let first = ((view.min.y / pitch) as usize).saturating_sub(BEYOND);
        let last = ((view.max.y / pitch).ceil() as usize + BEYOND).min(rows.len());
        // (And the very first and last, where Tab and Shift+Tab come into the list from outside.)
        let ends = rows.len().saturating_sub(1);
        let top_one = (first > 0).then_some(0);
        let bottom_one = (last <= ends && !rows.is_empty()).then_some(ends);
        for k in top_one.into_iter().chain(first..last).chain(bottom_one) {
            let row = egui::Rect::from_min_size(egui::pos2(left, top + k as f32 * pitch), egui::vec2(width, ROW));
            if let Some(p) = file_row(ui, b, rows[k], row, pal, now) {
                press = Some(p);
            }
        }
    });
    // (The rows hold still under a pointer that is moving to a button, not under one that only rests there.)
    b.hovered = ui.rect_contains_pointer(shown.inner_rect) && ui.input(|i| i.pointer.time_since_last_movement()) < HELD;
    b.rows = rows;
    press
}

fn file_row(ui: &mut Ui, b: &Batch, i: usize, row: egui::Rect, pal: &Pal, now: f64) -> Option<Press> {
    let mut press = None;
    ui.painter().hline(row.x_range(), row.top(), Stroke::new(1.0, pal.border));
    // The button on the right.
    let what = match &b.states[i] {
        _ if b.can_stop(i) => Some((t("Cancel"), Press::StopFile(i))),
        State::Failed(_) => Some((t("Try again"), Press::Again(i))),
        _ if FileflopApp::can_show(b, i) => Some((t("Show"), Press::Show(i))),
        _ => None,
    };
    let mut right = row.right();
    if let Some((label, asks)) = what {
        let width = text_width(ui.painter(), label, font(13.5)) + 26.0;
        let at = egui::Rect::from_min_size(egui::pos2(row.right() - width, row.top() + 6.0), egui::vec2(width, 32.0));
        // (Known by its file, not by how many rows are drawn before it: the keyboard stays on it as the list scrolls.)
        // (A child that takes no room of its own: the row has its room already, and the next row comes after it.)
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(at).scope_id(egui::Id::unique(("upload-file", b.id, i))));
        let button = soft_button(&mut child, label, None, pal, false);
        if button.gained_focus() {
            // (The list follows the keyboard, and shows the rows next to it too: Tab only goes on to one in view.)
            ui.scroll_to_rect(row.expand2(egui::vec2(0.0, ROW)), None);
        }
        #[cfg(test)]
        if button.has_focus() {
            FOCUSED.with(|f| f.set(Some(i)));
        }
        if button.clicked() {
            press = Some(asks);
        }
        right = at.left() - 8.0;
    }
    // The name, and the folder it is in (a folder dropped can hold the same name many times).
    let (folder, name) = b.names[i].rsplit_once('/').unwrap_or(("", &b.names[i]));
    let width = right - row.left();
    let g = elided(ui.painter(), name, font(13.0), pal.text, width);
    ui.painter().galley(egui::pos2(row.left(), row.top() + 5.0), g, pal.text);
    let size = human_size(b.sizes[i]);
    let under = if folder.is_empty() { size } else { format!("{folder}  ·  {size}") };
    let g = elided_left(ui.painter(), &under, font(11.5), pal.faint, width);
    ui.painter().galley(egui::pos2(row.left(), row.top() + 23.0), g, pal.faint);
    let (words, bad) = b.row_words(i, now);
    let ink = if bad { pal.danger } else { pal.subtle };
    let mut job = egui::text::LayoutJob::simple(words.clone(), font(11.5), ink, row.width());
    job.wrap.max_rows = 2;
    let g = ui.painter().layout_job(job);
    ui.painter().galley(egui::pos2(row.left(), row.top() + 39.0), g, ink);
    // (A long reason is all there for the pointer that rests on it.)
    ui.interact(egui::Rect::from_min_max(egui::pos2(row.left(), row.top() + 39.0), row.right_bottom()), ui.scope_id().with(("upload-words", b.id, i)), Sense::hover()).on_hover_text(words);
    if b.states[i] == State::Sending && b.sizes[i] > 0 {
        let bar = egui::Rect::from_min_size(egui::pos2(row.left(), row.bottom() - 7.0), egui::vec2(row.width() * (b.sent[i].min(b.sizes[i]) as f32 / b.sizes[i] as f32), 3.0));
        ui.painter().rect_filled(bar, CornerRadius::same(2), pal.accent);
    }
    press
}

/// "Passing it on to the storage… 40 %".
pub fn passing_text(passed: u64, size: u64) -> String {
    let percent = if size == 0 { 0 } else { (passed.min(size) as f64 * 100.0 / size as f64).floor() as u32 };
    tf("Passing it on to the storage… {n} %", &[("n", &percent)])
}

/// What the card says of a file in pieces that lost its connection, in place of the speed.
pub fn gap_words(gap: Option<&Gap>, failing_since: Option<f64>, now: f64) -> Option<String> {
    // (Only while it waits: never over a file that is moving.)
    if gap == Some(&Gap::Waiting) && failing_since.is_some_and(|since| now - since >= KEEPS_FAILING) {
        return Some(t("This keeps failing. It is tried again until you press Cancel.").into());
    }
    match gap? {
        Gap::Waiting => Some(t("Waiting for the connection…").into()),
        Gap::GoingOn(percent, since) if now - since < GOING_ON_FOR => Some(tf("Going on at {n} %", &[("n", percent)])),
        Gap::GoingOn(..) => None,
    }
}

/// Made-up uploads for the picture program (FILEFLOP_SHOT_UPLOAD): start, one, finishing, many, reading,
/// failed, stopped, two (one and many at once), waiting and going-on (a file in pieces that lost its connection).
#[cfg(not(target_arch = "wasm32"))]
pub fn made_up(uploads: &mut Uploads, kind: &str) {
    const MB: u64 = 1_000_000;
    let ago = |secs: u64| Instant::now().checked_sub(Duration::from_secs(secs)).unwrap_or_else(Instant::now);
    let one = |id: u64, sent: u64| {
        let mut b = Batch::new(id, After::Folder, vec!["Holiday film.mov".into()], vec![3400 * MB]);
        b.states[0] = State::Sending;
        b.sent[0] = sent;
        b.started = ago(30);
        b.samples = [(25.0, sent - 240 * MB), (30.0, sent)].into();
        b
    };
    let many = |id: u64| {
        let names: Vec<String> = ["Harbour at dusk.jpg", "Market.jpg", "Old town.mov", "Ferry.jpg", "Lighthouse.jpg", "Dinner.jpg", "Beach.mov", "Cliffs.jpg", "Night sky.jpg", "Train.jpg", "Map.pdf", "Tickets.pdf"].iter().map(|n| format!("Trip/Day 2/{n}")).collect();
        let sizes = vec![42 * MB, 38 * MB, 310 * MB, 40 * MB, 36 * MB, 33 * MB, 280 * MB, 41 * MB, 39 * MB, 35 * MB, 2 * MB, MB];
        let mut b = Batch::new(id, After::Tree("Trip".into()), names, sizes);
        for i in 0..2 {
            b.states[i] = State::Arrived;
            b.sent[i] = b.sizes[i];
        }
        b.states[2] = State::Sending;
        b.sent[2] = 120 * MB;
        b.states[3] = State::Sending;
        b.sent[3] = 12 * MB;
        b.started = ago(20);
        let s = b.sent_total();
        b.samples = [(15.0, s - 60 * MB), (20.0, s)].into();
        b
    };
    let end = |mut b: Batch, failed: bool| {
        for (i, st) in b.states.iter_mut().enumerate() {
            *st = match (i, failed) {
                (0..=4, _) => State::Arrived,
                (5, true) => State::Failed("That doesn't fit. Your files may hold 5.0 GB, and 31.0 MB is left.".into()),
                (_, true) => State::Arrived,
                _ => State::Stopped,
            };
        }
        b.stopped = !failed;
        b
    };
    match kind {
        "start" => {
            let mut b = one(0, 240 * MB);
            b.sent[0] = 6 * MB;
            b.samples.clear();
            b.started = Instant::now().checked_sub(Duration::from_millis(900)).unwrap_or_else(Instant::now);
            uploads.batches.push(b);
        }
        "one" => uploads.batches.push(one(0, 1450 * MB)),
        "finishing" => uploads.batches.push(one(0, 3400 * MB)),
        "many" => uploads.batches.push(many(0)),
        "reading" => {
            // A folder dropped, still being read: 1,240 small files found, the first ones on their way.
            let names: Vec<String> = (0..1240).map(|i| format!("Trip/Day {}/IMG_{:04}.jpg", 1 + i / 400, 1000 + i)).collect();
            let mut b = Batch::new(0, After::Tree("Trip".into()), names, vec![180_000; 1240]);
            b.reading = true;
            for i in 0..37 {
                b.states[i] = State::Arrived;
                b.sent[i] = b.sizes[i];
            }
            for i in 37..41 {
                b.states[i] = State::Sending;
            }
            b.started = ago(2);
            uploads.batches.push(b);
        }
        "failed" => uploads.batches.push(end(many(0), true)),
        "stopped" => uploads.batches.push(end(many(0), false)),
        "two" => {
            uploads.batches.push(one(0, 1450 * MB));
            uploads.batches.push(many(1));
        }
        "waiting" => {
            let mut b = one(0, 1450 * MB);
            b.samples = [(30.0, 1450 * MB)].into();
            b.gap = Some(Gap::Waiting);
            uploads.batches.push(b);
        }
        "going-on" => {
            let mut b = one(0, 2108 * MB);
            b.samples = [(30.0, 2108 * MB)].into();
            b.gap = Some(Gap::GoingOn(62, 30.0));
            uploads.batches.push(b);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn batch(sizes: &[u64]) -> Batch {
        Batch::new(0, After::Folder, sizes.iter().enumerate().map(|(i, _)| format!("f{i}.bin")).collect(), sizes.to_vec())
    }

    #[test]
    fn speed_and_time_left_wait_until_steady_and_dont_jump() {
        let mut b = batch(&[100_000_000]);
        b.states[0] = State::Sending;
        // 10 MB a second, noted ten times a second.
        let at = |b: &mut Batch, t: f64| {
            b.sent[0] = (t * 10_000_000.0) as u64;
            b.note(t);
        };
        for k in 0..25 {
            at(&mut b, k as f64 / 10.0);
        }
        assert_eq!(b.rate(2.4), None, "nothing before the upload has run a while");
        for k in 25..40 {
            at(&mut b, k as f64 / 10.0);
        }
        let r = b.rate(3.9).expect("steady after a few seconds");
        assert!((r - 10_000_000.0).abs() < 100_000.0, "{r}");
        assert_eq!(speed(r), "10.0 MB/s");
        // A burst right after doesn't change what is shown within the second.
        b.sent[0] = 90_000_000;
        b.note(4.0);
        assert_eq!(b.rate(4.0), Some(r));
        let left = b.left(4.0).unwrap();
        assert!((left - 1.0).abs() < 0.1, "{left}");
        // Only samples of the last few seconds count; when nothing moves for that long, no speed is shown.
        for k in 41..=100 {
            b.note(k as f64 / 10.0);
        }
        assert!(b.samples.front().unwrap().0 >= 10.0 - WINDOW - 0.11, "{:?}", b.samples.front());
        assert_eq!(b.rate(10.0), None);
    }

    #[test]
    fn what_a_batch_says() {
        let mut b = batch(&[10, 20, 30, 40]);
        assert_eq!((b.total(), b.fraction(), b.what()), (100, 0.0, "4 files".to_string()));
        b.states = vec![State::Arrived, State::Sending, State::Sending, State::Waiting];
        b.sent = vec![10, 10, 50, 0];
        assert_eq!(b.sent_total(), 50, "never more than a file's size");
        assert_eq!(b.current(), Some("f1.bin"));
        assert!(!b.over());
        b.states = vec![State::Arrived, State::Stopped, State::Stopped, State::Stopped];
        assert!(b.over());
        assert_eq!(b.stopped_text(), "1 of 4 files arrived; \"f1.bin\" and 2 more didn't. Nothing of a file cut off is kept.");
        b.states = vec![State::Arrived, State::Failed("No room.".into()), State::Arrived, State::Arrived];
        assert_eq!(b.failure(), Some(("f1.bin", "No room.")));
        assert_eq!(b.failed_text(), "3 of 4 files arrived.");
        // Cancel while one file is sent whole (the server is putting it in place): that one finishes.
        let mut c = batch(&[10, 20, 30]);
        c.states = vec![State::Sending, State::Sending, State::Waiting];
        c.sent = vec![10, 5, 0];
        c.line.borrow_mut().running = vec![(0, whole()), (1, whole())];
        c.stop_sending();
        assert_eq!(c.states, [State::Sending, State::Stopped, State::Stopped]);
        assert_eq!(c.line.borrow().running.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [0]);
        assert!(c.line.borrow().stopped);
        assert!(c.stopped && !c.over() && !c.finishing());
        let mut one = batch(&[5]);
        one.states = vec![State::Stopped];
        assert_eq!((one.what(), one.stopped_text()), ("\"f0.bin\"".to_string(), "\"f0.bin\" didn't arrive; nothing of it was kept.".to_string()));
        let mut empty = batch(&[0, 0]);
        empty.states[0] = State::Arrived;
        assert_eq!(empty.fraction(), 0.5, "empty files count by number");
    }

    #[test]
    fn what_the_card_says_while_a_folder_is_read() {
        assert_eq!(reading_text(0), "Reading the folder…");
        assert_eq!(reading_text(1), "Reading the folder… 1 file found");
        assert_eq!(reading_text(1240), "Reading the folder… 1,240 files found");
        assert_eq!((files(1), files(999), files(3000), files(1_234_567)), ("1 file".to_string(), "999 files".to_string(), "3,000 files".to_string(), "1,234,567 files".to_string()));
        // Read, everything found so far sent and answered: still not over, nor finishing, while more may come.
        let mut b = batch(&[10]);
        b.reading = true;
        b.states[0] = State::Arrived;
        b.sent[0] = 10;
        assert!(!b.over() && !b.finishing());
        b.reading = false;
        assert!(b.over());
        // Cancel while it is read: no more is read into it, and it can end.
        let mut c = batch(&[10]);
        c.reading = true;
        c.stop_sending();
        assert!(!c.reading && c.over() && c.line.borrow().stopped);
    }

    #[test]
    fn the_folder_is_read_again_every_few_seconds_while_files_arrive() {
        assert!(look_due(None, true, false), "at the first file that arrived");
        assert!(!look_due(None, false, false), "not before one arrived");
        assert!(!look_due(Some(1.0), true, false), "not more often than every few seconds");
        assert!(look_due(Some(LOOK_EVERY), true, false));
        assert!(!look_due(Some(60.0), true, true), "not while the last reading isn't answered");
    }

    #[test]
    fn small_files_go_more_at_a_time() {
        let mut l = Line { on_way: AT_ONCE, ..Default::default() };
        assert!(l.room_for(1000), "a small one while small ones are on their way");
        assert!(!l.room_for(SMALL + 1), "a big one waits");
        l.big_on_way = 1;
        assert!(!l.room_for(1000), "with a big one on its way, as many as for big ones");
        l.on_way = AT_ONCE_SMALL;
        l.big_on_way = 0;
        assert!(!l.room_for(1));
    }

    fn signed_in() -> FileflopApp {
        use fileflop_shared::api::{Me, RootInfo, RootKind};
        let ctx = egui::Context::default();
        let mut app = FileflopApp::new(&ctx);
        app.user = Some(Me { maintainer: false, audit_log: false, id: "u1".into(), name: "alice".into(), display: "Alice".into(), admin: false, has_password: true, linked: false, directory: false });
        app.roots = vec![RootInfo { id: "home".into(), name: "My files".into(), kind: RootKind::Home, writable: true, owner: String::new(), away: String::new() }];
        app.place = Place::Files(app.home.clone());
        app
    }

    fn whole() -> Rc<RefCell<Whole>> {
        Rc::new(RefCell::new(Whole { batch: 0, i: 0, url: String::new(), file: Body::Empty, again: true, failed: 0, now: None, reported: None, stopped: false, done: None, later: Rc::new(|_| {}) }))
    }

    #[test]
    fn each_row_of_the_list_has_its_own_room() {
        let ctx = egui::Context::default();
        let pal = FileflopApp::new(&ctx).pal;
        let mut b = batch(&[1, 2, 3]);
        b.states = vec![State::Failed("No room.".into()); 3];
        let mut high = 0.0;
        // (Where each name is drawn.)
        let mut names = Vec::new();
        for _ in 0..3 {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                let top = ui.cursor().top();
                list_ui(ui, &mut b, &pal, 0.0);
                high = ui.min_rect().bottom() - top;
            });
            out.textures_delta.clear();
            names = out.shapes.iter().filter_map(|s| match &s.shape { egui::Shape::Text(t) if t.galley.text().ends_with(".bin") => Some(t.pos.y), _ => None }).collect();
        }
        // (The buttons of the rows once pulled each next row up over the one before it.)
        assert!(high >= 3.0 * ROW, "{high}");
        assert!(names.len() == 3 && names.windows(2).all(|w| w[1] - w[0] >= ROW), "{names:?}");
    }

    #[test]
    fn tab_reaches_every_row_of_the_list() {
        let ctx = egui::Context::default();
        let pal = FileflopApp::new(&ctx).pal;
        let mut b = batch(&[1; 40]);
        b.states = vec![State::Failed("No room.".into()); 40];
        let mut reached = std::collections::BTreeSet::new();
        // (A person's pace: a few frames, in which the list scrolls along, between one Tab and the next.)
        for frame in 0..600 {
            let tab = egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
            let events = if frame % 10 == 0 { vec![tab] } else { Vec::new() };
            let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                list_ui(ui, &mut b, &pal, 0.0);
            });
            out.textures_delta.clear();
            reached.extend(FOCUSED.with(|f| f.take()));
        }
        assert_eq!(reached, (0..40).collect(), "every row's button");
    }

    #[test]
    fn shift_tab_from_below_starts_at_the_last_row() {
        let ctx = egui::Context::default();
        let pal = FileflopApp::new(&ctx).pal;
        let mut b = batch(&[1; 40]);
        b.states = vec![State::Failed("No room.".into()); 40];
        let mut reached = Vec::new();
        for frame in 0..100 {
            // (The keyboard starts on a button under the list.)
            let tab = egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::SHIFT };
            let events = if frame > 2 && frame % 30 == 0 { vec![tab] } else { Vec::new() };
            let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                list_ui(ui, &mut b, &pal, 0.0);
                let below = ui.button("below");
                if frame == 0 {
                    below.request_focus();
                }
            });
            out.textures_delta.clear();
            if let Some(i) = FOCUSED.with(|f| f.take()) {
                if reached.last() != Some(&i) {
                    reached.push(i);
                }
            }
        }
        assert_eq!(reached, [39, 38, 37]);
    }

    #[test]
    fn a_small_file_cut_off_is_sent_again_and_stops_for_cancel() {
        let small = "/api/upload?root=home-u1&dir=%2F&name=a.bin";
        assert!(sent_again(pieces::FROM, small) && sent_again(0, "/api/remote/upload?mount=m&path=&name=a"));
        assert!(!sent_again(pieces::FROM + 1, "/api/remote/upload?mount=m&path=&name=a"), "a big one to a server isn't sent over and over");
        for status in [408, 429, 502, 503, 504] {
            assert!(cut(&Ok((status, Vec::new()))), "{status}");
        }
        assert!(cut(&Err("gone".into())));
        for status in [200, 400, 401, 403, 404, 409, 413, 500, 507] {
            assert!(!cut(&Ok((status, Vec::new()))), "{status}");
        }
        let (a, b) = (new_once(), new_once());
        assert!(a.len() == 22 && a.chars().all(|c| c.is_ascii_alphanumeric()) && a != b, "{a} {b}");
        // The card says it waits; Cancel stops it, also when all of its bytes had gone.
        let mut c = batch(&[10, 20]);
        c.states = vec![State::Sending, State::Sending];
        c.sent = vec![10, 0];
        c.line.borrow_mut().running = vec![(0, whole()), (1, whole())];
        let mut app = signed_in();
        let id = c.id;
        app.uploads.batches.push(c);
        app.upload_waiting(id, 0, None);
        let b = &mut app.uploads.batches[0];
        assert_eq!((b.gap.clone(), b.sent[0]), (Some(Gap::Waiting), 0));
        let running: Vec<_> = b.line.borrow().running.iter().map(|(_, w)| w.clone()).collect();
        b.stop_sending();
        assert_eq!(b.states, [State::Stopped, State::Stopped]);
        assert!(running.iter().all(|w| w.borrow().stopped), "nothing is sent again after Cancel");
    }

    /// The words for a lost connection go when a file moves again or is refused for good, and after Cancel a
    /// file whose bytes had all gone isn't said to be lost.
    #[test]
    fn a_wait_ends_when_the_file_moves_or_is_refused_and_a_lost_answer_is_not_called_lost() {
        assert!(gap_words(Some(&Gap::Waiting), Some(0.0), KEEPS_FAILING).unwrap().starts_with("This keeps failing"));
        let mut c = batch(&[10, 20]);
        c.states = vec![State::Sending, State::Sending];
        c.sent = vec![10, 5];
        c.line.borrow_mut().running = vec![(0, whole()), (1, whole())];
        let mut app = signed_in();
        let id = c.id;
        app.uploads.batches.push(c);
        app.upload_waiting(id, 0, None);
        app.upload_waiting(id, 1, None);
        app.upload_progress(id, 1, 7);
        assert!(app.uploads.batches[0].failing_since.is_some(), "every try sends some bytes: that is nothing got through");
        assert!(matches!(app.uploads.batches[0].gap, Some(Gap::GoingOn(..))), "sent again: no more waiting");
        app.upload_waiting(id, 1, None);
        app.upload_done(id, 1, Ok((403, b"That doesn't fit.".to_vec())));
        assert_eq!(app.uploads.batches[0].gap, Some(Gap::Waiting), "the other one still waits");
        app.upload_done(id, 0, Ok((403, b"That doesn't fit.".to_vec())));
        assert_eq!(app.uploads.batches[0].gap, None);

        let mut c = batch(&[10]);
        c.states = vec![State::Sending];
        c.sent = vec![10];
        c.line.borrow_mut().running = vec![(0, whole())];
        let id = c.id + 1;
        c.id = id;
        app.uploads.batches.push(c);
        app.upload_waiting(id, 0, None);
        let b = app.uploads.batches.last_mut().unwrap();
        b.stop_sending();
        assert_eq!(b.stopped_text(), "\"f0.bin\" may have arrived. Look in the folder before sending it again.");

        // Stopped on its way, whatever the browser says of how far it is: every such file is named.
        let mut c = batch(&[10, 20, 30]);
        c.states = vec![State::Sending, State::Sending, State::Waiting];
        c.sent = vec![3, 0, 0];
        c.line.borrow_mut().running = vec![(0, whole()), (1, whole())];
        c.stop_sending();
        assert_eq!(c.stopped_text(), "0 of 3 files arrived for certain. These may have too: \"f0.bin\", \"f1.bin\". Look in the folder before sending them again.");
    }

    fn file(text: &str) -> Body {
        Body::Json(text.into())
    }

    fn arrived(app: &mut FileflopApp, id: u64, i: usize) {
        app.upload_started(id, i);
        let said = serde_json::to_vec(&fileflop_shared::api::OpResult { text: "Added".into(), problems: Vec::new(), select: Vec::new(), meta: Default::default() }).unwrap();
        app.upload_done(id, i, Ok((200, said)));
    }

    fn toasts(app: &FileflopApp) -> Vec<String> {
        app.toasts.iter().map(|t| t.text.clone()).collect()
    }

    #[test]
    fn a_file_left_on_the_server_is_named_also_in_a_batch() {
        let mut app = signed_in();
        app.start_upload(After::Remote, vec![("a".into(), "u".into(), file("A")), ("b".into(), "u".into(), file("B"))]);
        let id = app.uploads.batches[0].id;
        let text = format!("Sent \"a\" to the server. The temporary file \"x\"{LEFT_THERE}; remove it there.");
        let said = serde_json::to_vec(&fileflop_shared::api::OpResult { text: text.clone(), problems: Vec::new(), select: Vec::new(), meta: Default::default() }).unwrap();
        app.upload_started(id, 0);
        app.upload_done(id, 0, Ok((200, said)));
        assert_eq!(toasts(&app), [text]);
    }

    #[test]
    fn a_folder_dropped_shows_at_once_goes_while_it_is_read_and_is_read_again_at_the_end() {
        let mut app = signed_in();
        // At once, before anything is found: the card shows what happens.
        app.folder_drop_came(1, "Trip".into(), Vec::new(), 0, false);
        assert_eq!(app.uploads.batches.len(), 1);
        let id = app.uploads.batches[0].id;
        assert!(app.uploads.batches[0].reading && app.busy == 1);
        assert_eq!(app.uploads.batches[0].what(), "\"Trip\"");
        // The first part: sent at once, while the rest is read.
        app.folder_drop_came(1, "Trip".into(), vec![("Trip/a.txt".into(), file("A")), ("Trip/Day 1/b.txt".into(), file("B"))], 0, false);
        assert_eq!(app.uploads.batches[0].names, ["Trip/a.txt", "Trip/Day 1/b.txt"]);
        app.listing = false;
        arrived(&mut app, id, 0);
        app.upload_looks();
        assert!(app.listing, "the folder shown is read again when the first file arrived");
        app.listing = false;
        arrived(&mut app, id, 1);
        app.upload_looks();
        assert!(!app.listing, "and not again within a few seconds");
        assert!(!app.uploads.batches[0].over(), "more may come");
        // The last part, with nothing in it: the batch is over and the folder shown is read again.
        app.folder_drop_came(1, "Trip".into(), Vec::new(), 0, true);
        assert!(app.listing, "read again at the end");
        assert_eq!(app.busy, 0);
        assert!(app.uploads.batches.is_empty());
        assert_eq!(toasts(&app), ["Uploaded \"Trip\" (2 files)"]);
        assert!(app.uploads.drops.is_empty(), "the drop is let go");
    }

    #[test]
    fn a_folder_dropped_that_is_empty_or_refused_leaves_nothing_behind() {
        let mut app = signed_in();
        app.folder_drop_came(2, "Empty".into(), Vec::new(), 0, false);
        app.folder_drop_came(2, "Empty".into(), Vec::new(), 0, true);
        assert!(app.uploads.batches.is_empty() && app.busy == 0);
        assert_eq!(toasts(&app), ["That folder is empty: nothing to upload"]);
        // Into a pad: refused at the first part, and what comes after is let go.
        app.place = Place::Pads;
        app.folder_drop_came(3, "Trip".into(), Vec::new(), 0, false);
        app.folder_drop_came(3, "Trip".into(), vec![("Trip/a.txt".into(), file("A"))], 0, false);
        app.folder_drop_came(3, "Trip".into(), Vec::new(), 0, true);
        assert!(app.uploads.batches.is_empty() && app.busy == 0 && app.uploads.drops.is_empty());
        // Signed out: nothing.
        app.place = Place::Files(app.home.clone());
        app.user = None;
        app.folder_drop_came(4, "Trip".into(), vec![("Trip/a.txt".into(), file("A"))], 0, true);
        assert!(app.uploads.batches.is_empty() && app.busy == 0);
    }

    #[test]
    fn a_batch_stopped_or_failed_is_read_again_once() {
        let mut app = signed_in();
        app.start_upload(After::Folder, (0..3).map(|i| (format!("f{i}.txt"), format!("/api/upload?name=f{i}.txt"), file("12345"))).collect());
        let id = app.uploads.batches[0].id;
        // (No server here: every file was sent and failed at once. Their answers wait in the inbox; these
        // tests give the answers themselves instead.)
        app.uploads.batches[0].states = vec![State::Sending, State::Sending, State::Waiting];
        app.uploads.batches[0].sent = vec![5, 2, 0];
        app.stop_upload(id);
        assert_eq!(app.uploads.batches[0].states, [State::Sending, State::Stopped, State::Stopped]);
        assert_eq!(app.busy, 1, "the file sent whole is still being put in place");
        app.listing = false;
        arrived(&mut app, id, 0);
        assert!(app.listing && app.busy == 0, "read again when the last answer came");
        // An answer that was on its way when Cancel was pressed: the file did arrive. The batch isn't over twice.
        app.listing = false;
        arrived(&mut app, id, 1);
        assert_eq!(app.uploads.batches[0].states, [State::Arrived, State::Arrived, State::Stopped]);
        assert!(!app.listing && app.busy == 0);
        // A batch with a failure: read again, and it stays on the card.
        app.start_upload(After::Folder, vec![("g.txt".into(), "/api/upload?name=g.txt".into(), file("1"))]);
        let id = app.uploads.batches[1].id;
        app.uploads.batches[1].states = vec![State::Sending];
        app.listing = false;
        app.upload_done(id, 0, Ok((403, b"That doesn't fit.".to_vec())));
        assert!(app.listing && app.busy == 0);
        assert!(app.uploads.batches[1].failure().is_some());
    }

    #[test]
    fn answers_of_a_file_in_pieces_are_sorted() {
        let held = |status: u16, have: u64| Ok((status, serde_json::to_vec(&Held { id: "u1".into(), have }).unwrap()));
        assert_eq!(sort(Asked::Start, &held(200, 5)), Some(Heard::Held(Held { id: "u1".into(), have: 5 })));
        assert_eq!(sort(Asked::Piece(0), &held(200, 9)), Some(Heard::Held(Held { id: "u1".into(), have: 9 })));
        assert_eq!(sort(Asked::Piece(0), &held(409, 7)), Some(Heard::Behind(7)), "another offset: go on from there");
        assert_eq!(sort(Asked::Finish, &held(409, 7)), Some(Heard::Behind(7)), "not all there yet");
        assert_eq!(sort(Asked::Finish, &Ok((200, b"{}".to_vec()))), None, "in place");
        assert_eq!(sort(Asked::Piece(0), &Ok((404, Vec::new()))), Some(Heard::Gone));
        assert_eq!(sort(Asked::Piece(0), &Ok((400, b"The piece didn't arrive whole.".to_vec()))), Some(Heard::Cut));
        for status in [0, 408, 429, 502, 503, 504] {
            assert_eq!(sort(Asked::Piece(16_000_000), &Ok((status, Vec::new()))), Some(Heard::Cut), "{status}");
        }
        assert_eq!(sort(Asked::Finish, &Err("The server can't be reached.".into())), Some(Heard::Cut));
        // What the person must read ends the file: no room, no right, signed out.
        assert_eq!(sort(Asked::Start, &Ok((403, b"That doesn't fit.".to_vec()))), None);
        assert_eq!(sort(Asked::Piece(0), &Ok((403, b"That doesn't fit.".to_vec()))), None);
        assert_eq!(sort(Asked::Start, &Ok((401, Vec::new()))), None);
        assert_eq!(sort(Asked::Start, &Ok((404, Vec::new()))), None, "a folder that isn't there");
    }

    #[test]
    fn this_keeps_failing_only_while_it_waits_and_nothing_gets_through() {
        let keeps = |b: &Batch| gap_words(b.gap.as_ref(), b.failing_since, 1e6).is_some_and(|w| w.starts_with("This keeps failing"));
        let mut c = batch(&[10, 20]);
        c.states = vec![State::Sending, State::Sending];
        let mut app = signed_in();
        let id = c.id;
        app.uploads.batches.push(c);
        app.upload_waiting(id, 0, None);
        assert!(keeps(&app.uploads.batches[0]));
        app.upload_progress(id, 0, 3);
        assert!(!keeps(&app.uploads.batches[0]), "never over a file that moves");
        app.upload_waiting(id, 0, None);
        assert!(keeps(&app.uploads.batches[0]), "it broke again: the time counts on");
        app.upload_progress(id, 1, 5);
        assert!(!keeps(&app.uploads.batches[0]), "another file is going");
    }

    /// Cancel says a file didn't arrive only when it is certain that not all of it went.
    #[test]
    fn cancel_on_a_slow_line_says_it_didnt_arrive_and_on_a_fast_one_that_it_may_have() {
        const SIZE: u64 = 8_000_000;
        let said = |reported: Option<(u64, f64)>, earlier: bool| {
            let mut c = batch(&[SIZE]);
            c.states = vec![State::Sending];
            c.sent = vec![reported.map_or(0, |r| r.0)];
            let w = whole();
            w.borrow_mut().reported = reported;
            c.line.borrow_mut().running = vec![(0, w)];
            if earlier {
                c.maybe = vec![0];
            }
            c.stop_sending();
            c.stopped_text()
        };
        let (lost, may) = ("\"f0.bin\" didn't arrive; nothing of it was kept.", "\"f0.bin\" may have arrived. Look in the folder before sending it again.");
        // About a third on a line of 1 MB/s.
        assert_eq!(said(Some((2_700_000, 2.7)), false), lost);
        // A fast line: the last report, 50 ms in, is far behind; nearly everything; everything; nothing yet.
        assert_eq!(said(Some((2_700_000, 0.05)), false), may);
        assert_eq!(said(Some((7_500_000, 7.5)), false), may);
        assert_eq!(said(None, false), may);
        assert_eq!(said(Some((0, 1.0)), false), may);
        assert!(!cut_short(Some((SIZE, 8.0)), SIZE));
        assert_eq!(said(Some((2_700_000, 2.7)), true), may, "an earlier try may have arrived");
        // The same for a connection that broke.
        let mut c = batch(&[SIZE]);
        c.states = vec![State::Sending];
        c.line.borrow_mut().running = vec![(0, whole())];
        let mut app = signed_in();
        let id = c.id;
        app.uploads.batches.push(c);
        app.upload_waiting(id, 0, Some((2_700_000, 2.7)));
        assert!(app.uploads.batches[0].maybe.is_empty());
        app.upload_waiting(id, 0, None);
        assert_eq!(app.uploads.batches[0].maybe, [0]);
    }

    #[test]
    fn the_card_says_when_a_file_waits_and_goes_on() {
        assert_eq!(gap_words(None, None, 10.0), None);
        assert_eq!(gap_words(Some(&Gap::Waiting), Some(1.0), 10.0).as_deref(), Some("Waiting for the connection…"));
        assert_eq!(gap_words(Some(&Gap::GoingOn(62, 10.0)), None, 12.0).as_deref(), Some("Going on at 62 %"));
        assert_eq!(gap_words(Some(&Gap::GoingOn(62, 10.0)), None, 10.0 + GOING_ON_FOR), None, "then the speed again");
    }

    fn listed(sizes: &[u64]) -> (FileflopApp, u64) {
        let mut app = signed_in();
        let items = sizes.iter().enumerate().map(|(i, n)| (format!("Trip/Day {i}/a.bin"), format!("/api/upload?root=home-u1&dir=%2F&name=a.bin&sub=Day%20{i}"), Body::Json("x".repeat(*n as usize)))).collect();
        app.start_upload(After::Folder, items);
        let id = app.uploads.batches[0].id;
        (app, id)
    }

    /// Cancel of one file frees its place for the next, and the others go on.
    #[test]
    fn one_file_is_cancelled_and_the_others_go_on() {
        let (mut app, id) = listed(&[10, 10, 10, 10, 10]);
        let line = app.uploads.batches[0].line.clone();
        assert_eq!((line.borrow().on_way, line.borrow().queue.len()), (4, 1));
        for i in 0..4 {
            app.upload_started(id, i);
        }
        app.stop_file(id, 0);
        assert_eq!((line.borrow().on_way, line.borrow().queue.len()), (4, 0), "the fifth took its place");
        app.upload_started(id, 4);
        app.stop_file(id, 4);
        let b = &app.uploads.batches[0];
        assert_eq!((b.states[0].clone(), b.states[1].clone(), b.states[4].clone()), (State::Stopped, State::Sending, State::Stopped));
        assert!(!b.stopped, "not the whole batch");
        // Nothing reported yet, so it may be there; and not "nothing of it was kept".
        assert_eq!(b.row_words(0, 1.0).0, "\"a.bin\" may have arrived. Look in the folder before sending it again.");
        for i in 1..4 {
            arrived(&mut app, id, i);
        }
        let b = &app.uploads.batches[0];
        assert!(b.over() && b.ended && app.busy == 0);
        assert_eq!(b.stopped_text(), "3 of 5 files arrived for certain. These may have too: \"Trip/Day 0/a.bin\", \"Trip/Day 4/a.bin\". Look in the folder before sending them again.");
        assert!(toasts(&app).is_empty(), "no \"Uploaded\" for a batch with one cancelled");
    }

    /// A file that failed is sent again under the same `once=`; the batch comes alive again and ends again.
    #[test]
    fn a_failed_file_is_tried_again_and_says_what_the_server_said() {
        let (mut app, id) = listed(&[10, 10]);
        let line = app.uploads.batches[0].line.clone();
        let first = line.borrow().named[&0].clone();
        app.upload_started(id, 0);
        app.upload_done(id, 0, Ok((403, b"That doesn't fit.".to_vec())));
        arrived(&mut app, id, 1);
        line.borrow_mut().on_way = 0;
        let b = &app.uploads.batches[0];
        assert!(b.ended && app.busy == 0);
        assert_eq!(b.row_words(0, 1.0), ("That doesn't fit.".to_string(), true));
        app.try_file_again(id, 0);
        assert_eq!(app.busy, 1);
        assert_eq!(line.borrow().named[&0], first, "the same once=");
        app.upload_started(id, 0);
        let kept = serde_json::to_vec(&fileflop_shared::api::OpResult { text: "Added \"a (2).bin\"".into(), problems: Vec::new(), select: vec![std::path::PathBuf::from("/home/a (2).bin")], meta: Default::default() }).unwrap();
        app.uploads.batches[0].list = true;
        app.upload_done(id, 0, Ok((200, kept)));
        let b = &app.uploads.batches[0];
        assert_eq!(b.row_words(0, 1.0).0, "Done, kept as \"a (2).bin\"");
        assert!(FileflopApp::can_show(b, 0) && app.busy == 0, "the open list stays, with the way to the file");
    }

    /// Thousands of files: the list holds the ones not finished, those that failed first.
    #[test]
    fn the_list_counts_the_finished_files_until_they_are_asked_for() {
        let mut b = batch(&[1; 5000]);
        for i in 0..4000 {
            b.states[i] = State::Arrived;
        }
        b.states[4500] = State::Failed("no".into());
        b.list_rows();
        assert_eq!((b.rows.len(), b.rows[0], b.rows[1]), (1000, 4500, 4000));
        // Kept as it is under the pointer.
        b.hovered = true;
        b.states[4000] = State::Arrived;
        b.list_rows();
        assert_eq!(b.rows.len(), 1000);
        (b.hovered, b.show_done) = (false, true);
        b.list_rows();
        assert_eq!(b.rows.len(), 5000);
    }

    #[test]
    fn an_address_says_the_folder_of_storage_outside_again() {
        assert_eq!(unescaped(net::url("", &[("path", "Fotos & more/é %")]).trim_start_matches("?path=")), "Fotos & more/é %");
    }

    #[test]
    fn a_big_file_onto_external_storage_goes_in_pieces_and_says_how_far_it_is_passed_on() {
        let url = "/api/remote/upload?mount=m&path=docs&name=big.bin";
        assert!(pieces::in_pieces(pieces::FROM + 1, url) && !pieces::in_pieces(pieces::FROM, url));
        assert_eq!(pieces::start_url(url, 40_000_000, 7), "/api/upload/start?mount=m&path=docs&name=big.bin&size=40000000&changed=7");
        let passing = serde_json::to_vec(&Passing { passed: 10, size: 40 }).unwrap();
        assert_eq!(sort(Asked::Finish, &Ok((202, passing.clone()))), Some(Heard::Passing));
        assert_eq!(passing_text(10, 40), "Passing it on to the storage… 25 %");
        let mut c = batch(&[40]);
        c.states = vec![State::Sending];
        let mut app = signed_in();
        let id = c.id;
        app.uploads.batches.push(c);
        app.upload_waiting(id, 0, None);
        app.upload_passing(id, 0, 10);
        let b = &app.uploads.batches[0];
        assert_eq!((b.gap.clone(), b.sent[0], b.passing.clone()), (None, 40, vec![(0, 10)]));
        assert!(b.finishing(), "all is at the server: Cancel is not offered");
        assert_eq!((b.row_words(0, 1.0).0.as_str(), b.can_stop(0)), ("Passing it on to the storage… 25 %", false));
    }

    #[test]
    fn big_files_go_in_pieces_and_small_ones_whole() {
        let mut app = signed_in();
        let big = "b".repeat(pieces::FROM as usize + 1);
        let up = |name: &str| net::url("/api/upload", &[("root", "home"), ("dir", "/"), ("name", name), ("notes", "no")]);
        app.start_upload(After::Folder, vec![("big.bin".into(), up("big.bin"), file(&big)), ("small.txt".into(), up("small.txt"), file("small"))]);
        let b = &app.uploads.batches[0];
        let line = b.line.borrow();
        assert_eq!(line.chains.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [0], "the big one in pieces");
        assert_eq!(line.running.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [1], "the small one in one request, as before");
        // (No server here: the start failed, and it waits to ask again, never sending a piece blind.)
        let chain = line.chains[0].1.clone();
        assert_eq!((chain.borrow().plan.next(), chain.borrow().plan.wait()), (Next::Start, 1.0));
        assert!(chain.borrow().start_url.starts_with("/api/upload/start?root=home&dir=%2F&name=big.bin&notes=no&size=32000001&changed="));
        drop(line);
        // Cancel: it stops, and nothing more is sent for it.
        app.stop_upload(0);
        assert!(chain.borrow().stopped);
        assert_eq!(app.uploads.batches[0].states[0], State::Stopped);
    }

    #[test]
    fn cancel_forgets_a_file_in_pieces_also_while_it_waits_and_a_cut_last_piece_isnt_whole() {
        let mut app = signed_in();
        let big = "b".repeat(pieces::FROM as usize + 10);
        let size = big.len() as u64;
        let up = net::url("/api/upload", &[("root", "home"), ("dir", "/"), ("name", "big.bin")]);
        app.start_upload(After::Folder, vec![("big.bin".into(), up.clone(), file(&big)), ("other.bin".into(), up, file(&big))]);
        let chain = app.uploads.batches[0].line.borrow().chains[0].1.clone();
        // The server had given an id, then the connection broke: `start` is asked again, the id is still known.
        {
            let mut c = chain.borrow_mut();
            c.plan = Pieces::new(size);
            c.plan.heard(Heard::Held(Held { id: "u7".into(), have: size - 5 }));
            c.last_id = Some("u7".into());
            c.plan.heard(Heard::Cut);
            assert_eq!(c.plan.next(), Next::Start);
        }
        // The last piece was all sent by the browser, not yet confirmed: not whole.
        assert_eq!(piece_sent(size - 5, 5.0, size), size - 1);
        assert_eq!(piece_sent(0, 1000.0, size), 1000);
        app.upload_started(0, 0);
        app.upload_progress(0, 0, piece_sent(size - 5, 5.0, size));
        assert!(!app.uploads.batches[0].finishing());
        FORGOTTEN.with(|f| f.borrow_mut().clear());
        app.stop_upload(0);
        assert_eq!(FORGOTTEN.with(|f| f.borrow().clone()), ["u7"], "Cancel while waiting forgets it at the server");
        assert!(chain.borrow().stopped);
        assert!(app.uploads.batches[0].states.iter().all(|s| *s == State::Stopped), "{:?}", app.uploads.batches[0].states);
        assert!(app.uploads.batches[0].over() && app.busy == 0, "the batch is over");
    }

    #[test]
    fn dismissing_a_failed_file_in_pieces_drops_what_the_server_has_of_it() {
        let mut app = signed_in();
        let big = "b".repeat(pieces::FROM as usize + 10);
        let up = net::url("/api/upload", &[("root", "home"), ("dir", "/"), ("name", "big.bin")]);
        let start = |app: &mut FileflopApp| app.start_upload(After::Folder, vec![("big.bin".into(), up.clone(), file(&big))]);
        let fail = |app: &mut FileflopApp, id: u64| {
            app.upload_started(id, 0);
            app.uploads.find(id).unwrap().line.borrow().chains[0].1.borrow_mut().last_id = Some("u7".into());
            app.upload_done(id, 0, Ok((507, b"The server's disk has no room for that.".to_vec())));
        };
        start(&mut app);
        fail(&mut app, 0);
        FORGOTTEN.with(|f| f.borrow_mut().clear());
        app.dismiss_upload(0);
        assert_eq!(FORGOTTEN.with(|f| f.borrow().clone()), ["u7"]);
        assert!(app.uploads.batches.is_empty());
        // The same file chosen again meanwhile goes on with what is there: dismissing the old card leaves it.
        start(&mut app);
        fail(&mut app, 1);
        start(&mut app);
        app.uploads.batches[1].line.borrow().chains[0].1.borrow_mut().last_id = Some("u7".into());
        FORGOTTEN.with(|f| f.borrow_mut().clear());
        app.dismiss_upload(1);
        assert!(FORGOTTEN.with(|f| f.borrow().is_empty()));
    }

    #[test]
    fn a_name_that_may_hold_half_of_an_upload_is_said() {
        let text = "Sent \"a (2)\" to the server. A file \"a\" is there; it may be half of this upload. A file \"b\" is there; it may be half of this upload.";
        assert_eq!(in_my_words(text), text, "English as the server says it");
        // (German by the table, not by the page's language, which all tests share.)
        let table = crate::lang::table();
        let german = half_said(text, |name| {
            let words = fileflop_shared::words::translate(&table, 2, "A file \"{name}\" is there; it may be half of this upload.").unwrap();
            words.replace("{name}", name)
        });
        assert_eq!(german, "Sent \"a (2)\" to the server. Eine Datei „a“ ist vorhanden; sie kann die Hälfte dieses Uploads sein. Eine Datei „b“ ist vorhanden; sie kann die Hälfte dieses Uploads sein.");
        let mut app = signed_in();
        let mut b = batch(&[10, 20]);
        b.states = vec![State::Sending, State::Sending];
        let id = b.id;
        app.uploads.batches.push(b);
        let said = serde_json::to_vec(&fileflop_shared::api::OpResult { text: text.into(), problems: Vec::new(), select: Vec::new(), meta: Default::default() }).unwrap();
        app.upload_done(id, 0, Ok((200, said)));
        assert!(app.toasts.iter().any(|t| t.text == text), "also in a batch of several");
    }

    #[test]
    fn time_left_is_rounded() {
        assert_eq!(time_left(3.0), "a few seconds left");
        assert_eq!(time_left(41.0), "45 s left");
        assert_eq!(time_left(61.0), "2 min left");
        assert_eq!(time_left(3600.0 + 5.0 * 60.0), "1 h 5 min left");
    }
}
