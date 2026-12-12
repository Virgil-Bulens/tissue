use serde_json::Value;
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: BTreeMap<String, String>,
    pub body: Value,
}

impl Request {
    pub fn query(&self) -> BTreeMap<String, String> {
        url::Url::parse(&format!("http://localhost{}", self.path))
            .unwrap()
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect()
    }
}

/// Reads once, and retries when a signal interrupts the call. The tests spawn
/// child processes, so a SIGCHLD can arrive during a blocking read.
fn read(stream: &mut impl Read, buffer: &mut [u8]) -> usize {
    loop {
        match stream.read(buffer) {
            Ok(count) => return count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => panic!("test server read failed: {error}"),
        }
    }
}

pub struct Server {
    pub url: String,
    pub requests: Arc<Mutex<Vec<Request>>>,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Server {
    pub fn new(handler: impl Fn(&Request) -> (u16, Value) + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let records = requests.clone();
        let thread = thread::spawn(move || {
            while !thread_stop.load(Ordering::Relaxed) {
                let (mut stream, _) = match listener.accept() {
                    Ok(pair) => pair,
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(error) => panic!("test server accept failed: {error}"),
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut data = vec![];
                let mut buffer = [0; 4096];
                let boundary = loop {
                    let count = read(&mut stream, &mut buffer);
                    if count == 0 {
                        break None;
                    }
                    data.extend_from_slice(&buffer[..count]);
                    if let Some(at) = data.windows(4).position(|s| s == b"\r\n\r\n") {
                        break Some(at + 4);
                    }
                };
                let Some(boundary) = boundary else {
                    continue;
                };
                let header = String::from_utf8(data[..boundary].to_vec()).unwrap();
                let mut lines = header.lines();
                let mut first = lines.next().unwrap().split_whitespace();
                let method = first.next().unwrap().into();
                let path = first.next().unwrap().into();
                let headers: BTreeMap<_, _> = lines
                    .filter_map(|line| line.split_once(':'))
                    .map(|(k, v)| (k.to_lowercase(), v.trim().to_owned()))
                    .collect();
                let size: usize = headers
                    .get("content-length")
                    .map(|v| v.parse().unwrap())
                    .unwrap_or(0);
                while data.len() < boundary + size {
                    let count = read(&mut stream, &mut buffer);
                    assert!(count > 0);
                    data.extend_from_slice(&buffer[..count]);
                }
                let body = if size == 0 {
                    Value::Null
                } else {
                    serde_json::from_slice(&data[boundary..boundary + size]).unwrap()
                };
                let request = Request {
                    method,
                    path,
                    headers,
                    body,
                };
                let (status, body) = handler(&request);
                records.lock().unwrap().push(request);
                let text = body.to_string();
                let response = format!(
                    "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                    text.len()
                );
                // A cancelled request can close its connection before the response.
                if let Err(error) = stream.write_all(response.as_bytes()) {
                    assert!(matches!(
                        error.kind(),
                        std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
                    ));
                }
            }
        });
        Self {
            url,
            requests,
            stop,
            thread: Some(thread),
        }
    }

    pub fn config(&self, kind: &str) -> String {
        format!(
            "[[forge]]\nname='forge'\nkind='{kind}'\nurl='{}'\ntoken_cmd=\"printf 'test-token\\\\n'\"\n",
            self.url
        )
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.take().unwrap().join().unwrap();
    }
}

pub fn raw_issue(number: u64) -> Value {
    serde_json::json!({
        "number": number, "title": format!("Issue {number}"), "body": "**body**",
        "state": "open", "user": {"login": "alice"}, "labels": [{"name": "ready"}],
        "comments": 2, "html_url": format!("https://forge.test/owner/repo/issues/{number}"),
        "updated_at": "2026-10-01T12:00:00Z", "created_at": "2026-09-01T12:00:00Z",
        "repository": {"full_name": "owner/repo"}, "repository_url": "https://api.github.com/repos/owner/repo",
    })
}
