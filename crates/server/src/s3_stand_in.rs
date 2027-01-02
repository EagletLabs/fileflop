//! For tests: a small stand-in for an S3 store, as much of it as a small upload asks (one object each, no
//! parts), which honours `If-None-Match: *` or says it doesn't know it.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub struct Store {
    pub port: u16,
    pub objects: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    server: Arc<tiny_http::Server>,
}

#[derive(Clone, Copy, Default)]
pub struct Ways {
    /// `If-None-Match` is not known: 501.
    pub no_condition: bool,
    /// HEAD finds nothing, as when the object arrived just after it was asked.
    pub head_misses: bool,
}

impl Store {
    pub fn start(ways: Ways) -> Store {
        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let port = server.server_addr().to_ip().unwrap().port();
        let objects: Arc<Mutex<BTreeMap<String, Vec<u8>>>> = Default::default();
        let (serving, kept) = (server.clone(), objects.clone());
        std::thread::spawn(move || {
            for mut request in serving.incoming_requests() {
                let url = request.url().to_string();
                let (path, query) = url.split_once('?').unwrap_or((&url, ""));
                // ("/bucket/key")
                let key = path.trim_start_matches('/').split_once('/').map(|p| p.1).unwrap_or("").replace("%20", " ").replace("%28", "(").replace("%29", ")");
                let only_new = request.headers().iter().any(|h| h.field.equiv("If-None-Match"));
                let mut body = Vec::new();
                let _ = request.as_reader().read_to_end(&mut body);
                let mut objects = kept.lock().unwrap();
                let (status, answer) = match request.method().as_str() {
                    "HEAD" if !ways.head_misses && objects.contains_key(&key) => (200, String::new()),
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
                let _ = request.respond(tiny_http::Response::from_string(answer).with_status_code(status));
            }
        });
        Store { port, objects, server }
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
