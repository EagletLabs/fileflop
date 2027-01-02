//! For tests: a small stand-in for an S3 store, as much of it as an upload asks (whole or in parts, with the
//! mark an upload in parts puts on its object), which honours `If-None-Match: *` or says it doesn't know it.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// A multipart upload that is neither completed nor aborted.
pub struct Unfinished {
    pub key: String,
    mark: String,
    parts: BTreeMap<u32, Vec<u8>>,
}

pub struct Store {
    pub port: u16,
    pub objects: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    pub unfinished: Arc<Mutex<BTreeMap<String, Unfinished>>>,
    /// While set, a part is not answered.
    pub hold: Arc<AtomicBool>,
    /// Set: the next upload is completed and the answer says it failed, as when the answer is lost.
    pub lose_complete: Arc<AtomicBool>,
    server: Arc<tiny_http::Server>,
}

#[derive(Clone, Copy, Default)]
pub struct Ways {
    /// `If-None-Match` is not known: 501.
    pub no_condition: bool,
    /// HEAD finds nothing, as when the object arrived just after it was asked.
    pub head_misses: bool,
    /// The key may not abort an upload in parts.
    pub no_abort: bool,
}

impl Store {
    pub fn start(ways: Ways) -> Store {
        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let port = server.server_addr().to_ip().unwrap().port();
        let objects: Arc<Mutex<BTreeMap<String, Vec<u8>>>> = Default::default();
        let unfinished: Arc<Mutex<BTreeMap<String, Unfinished>>> = Default::default();
        let (hold, lose_complete): (Arc<AtomicBool>, Arc<AtomicBool>) = Default::default();
        let (serving, kept, open, holding, losing) = (server.clone(), objects.clone(), unfinished.clone(), hold.clone(), lose_complete.clone());
        std::thread::spawn(move || {
            let mut marks: BTreeMap<String, String> = BTreeMap::new();
            let mut started = 0;
            for mut request in serving.incoming_requests() {
                let url = request.url().to_string();
                let (path, query) = url.split_once('?').unwrap_or((&url, ""));
                // ("/bucket/key")
                let key = path.trim_start_matches('/').split_once('/').map(|p| p.1).unwrap_or("").replace("%20", " ").replace("%28", "(").replace("%29", ")");
                let only_new = request.headers().iter().any(|h| h.field.equiv("If-None-Match"));
                let mut body = Vec::new();
                let _ = request.as_reader().read_to_end(&mut body);
                let mark = request.headers().iter().find(|h| h.field.equiv("x-amz-meta-fileflop-send")).map(|h| h.value.to_string()).unwrap_or_default();
                let ask = |name: &str| query.split('&').find_map(|p| p.strip_prefix(name).and_then(|v| v.strip_prefix('=')));
                let (upload, part) = (ask("uploadId").map(str::to_string), ask("partNumber").and_then(|n| n.parse::<u32>().ok()));
                let mut open = open.lock().unwrap();
                let mut objects = kept.lock().unwrap();
                let mut mark_of = None;
                let (status, answer) = match request.method().as_str() {
                    "HEAD" if !ways.head_misses && objects.contains_key(&key) => {
                        mark_of = marks.get(&key).cloned();
                        (200, "x".repeat(objects[&key].len()))
                    }
                    "POST" if ask("uploads").is_some() => {
                        started += 1;
                        let id = format!("upload-{started}");
                        open.insert(id.clone(), Unfinished { key, mark, parts: BTreeMap::new() });
                        (200, format!("<InitiateMultipartUploadResult><UploadId>{id}</UploadId></InitiateMultipartUploadResult>"))
                    }
                    "DELETE" if upload.is_some() && ways.no_abort => (403, "<Error><Code>AccessDenied</Code></Error>".into()),
                    "DELETE" if upload.is_some() => match open.remove(upload.as_deref().unwrap_or("")) {
                        Some(_) => (204, String::new()),
                        None => (404, "<Error><Code>NoSuchUpload</Code></Error>".into()),
                    },
                    "PUT" if part.is_some() => match upload.as_deref().and_then(|id| open.get_mut(id)) {
                        Some(u) => {
                            u.parts.insert(part.unwrap_or(0), body);
                            (200, String::new())
                        }
                        None => (404, "<Error><Code>NoSuchUpload</Code></Error>".into()),
                    },
                    "POST" if upload.is_some() && only_new && objects.contains_key(&key) => (412, "<Error><Code>PreconditionFailed</Code></Error>".into()),
                    "POST" if upload.is_some() => match open.remove(upload.as_deref().unwrap_or("")) {
                        Some(u) => {
                            marks.insert(u.key.clone(), u.mark);
                            objects.insert(u.key, u.parts.into_values().flatten().collect());
                            if losing.swap(false, Ordering::SeqCst) { (500, "<Error><Code>InternalError</Code></Error>".into()) } else { (200, "<CompleteMultipartUploadResult/>".into()) }
                        }
                        None => (404, "<Error><Code>NoSuchUpload</Code></Error>".into()),
                    },
                    "HEAD" => (404, String::new()),
                    "GET" => {
                        let prefix = query.split('&').find_map(|p| p.strip_prefix("prefix=")).unwrap_or("").replace("%2F", "/").replace("%20", " ").replace("%28", "(").replace("%29", ")");
                        let found: String = objects.iter().filter(|(k, _)| k.starts_with(&prefix)).map(|(k, v)| format!("<Contents><Key>{k}</Key><Size>{}</Size></Contents>", v.len())).collect();
                        (200, format!("<ListBucketResult>{found}<IsTruncated>false</IsTruncated></ListBucketResult>"))
                    }
                    "PUT" if only_new && ways.no_condition => (501, "<Error><Code>NotImplemented</Code></Error>".into()),
                    "PUT" if only_new && objects.contains_key(&key) => (412, "<Error><Code>PreconditionFailed</Code></Error>".into()),
                    "PUT" => {
                        objects.insert(key, body);
                        (200, String::new())
                    }
                    _ => (405, String::new()),
                };
                drop(objects);
                drop(open);
                // (With its length said, as a real store does for HEAD.)
                let mut answer = tiny_http::Response::from_string(answer).with_status_code(status).with_chunked_threshold(usize::MAX);
                if let Some(mark) = mark_of {
                    answer.add_header(tiny_http::Header::from_bytes("x-amz-meta-fileflop-send", mark).unwrap());
                }
                if part.is_some() {
                    answer.add_header(tiny_http::Header::from_bytes("ETag", "\"part\"").unwrap());
                }
                let holding = holding.clone();
                let respond = move || {
                    while part.is_some() && holding.load(Ordering::SeqCst) {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    let _ = request.respond(answer);
                };
                if part.is_some() {
                    std::thread::spawn(respond);
                } else {
                    respond();
                }
            }
        });
        Store { port, objects, unfinished, hold, lose_complete, server }
    }

    pub fn endpoint(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        self.server.unblock();
    }
}
