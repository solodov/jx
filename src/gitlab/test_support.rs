use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub(crate) const PROJECT: u64 = 42;
pub(crate) const VIEWER: u64 = 17;
pub(crate) const SLUG: &str = "platform/backend/api";
pub(crate) const HOST: &str = "gitlab.company.test";

pub(crate) fn project() -> Value {
    json!({ "id": PROJECT, "path_with_namespace": SLUG })
}
pub(crate) fn viewer() -> Value {
    json!({ "id": VIEWER })
}

pub(crate) fn mr(iid: u64, branch: &str, target: &str) -> Value {
    json!({"iid": iid, "source_project_id": PROJECT, "target_project_id": PROJECT,
        "source_branch": branch, "target_branch": target, "state": "opened", "author": viewer()})
}

pub(crate) fn incoming_mr(project_id: u64, project: &str, iid: u64, draft: bool) -> Value {
    json!({
        "target_project_id": project_id, "source_project_id": project_id + 10_000,
        "iid": iid, "title": "Improve search", "author": { "username": "alex" },
        "draft": draft, "work_in_progress": draft, "state": "opened",
        "web_url": format!("https://{HOST}/{project}/-/merge_requests/{iid}"),
    })
}

/// Serves one response per request and records the exact HTTP paths and bodies.
pub(crate) struct Server {
    pub address: SocketAddr,
    requests: JoinHandle<Vec<String>>,
}

impl Server {
    pub(crate) fn json(responses: Vec<Value>) -> Self {
        Self::start(responses.into_iter().map(|value| {
            let body = value.to_string();
            format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
        }).collect())
    }

    pub(crate) fn start(responses: Vec<String>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let requests = thread::spawn(move || {
            let mut requests = Vec::new();
            for response in responses {
                let start = Instant::now();
                let (mut stream, _) = loop {
                    match listener.accept() {
                        Ok(stream) => break stream,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock && start.elapsed() < Duration::from_secs(10) => thread::sleep(Duration::from_millis(4)),
                        Err(error) => panic!("mock GitLab did not receive the next request: {error}; requests: {requests:?}"),
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut headers = String::new();
                loop {
                    let mut line = String::new();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    headers.push_str(&line);
                }
                let len = headers
                    .lines()
                    .find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or_default();
                let mut body = vec![0; len];
                reader.read_exact(&mut body).unwrap();
                requests.push(format!("{headers}\r\n{}", String::from_utf8(body).unwrap()));
                stream.write_all(response.as_bytes()).unwrap();
            }
            requests
        });
        Self { address, requests }
    }

    pub(crate) fn finish(self) -> Vec<String> {
        self.requests.join().unwrap()
    }
}
