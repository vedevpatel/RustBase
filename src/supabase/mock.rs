//! A loopback HTTP server that serves canned Management API responses.
//!
//! It stands in for api.supabase.com in tests and local fixtures, so nothing
//! here can reach a real project. It records every request so tests can
//! assert on what was sent.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::task::AbortOnDropHandle;

#[derive(Clone)]
pub struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
    /// Further replies for repeated requests to the same route. The last one repeats.
    then: Vec<Reply>,
    delay: std::time::Duration,
}

impl Reply {
    pub fn json(body: &str) -> Self {
        Self {
            status: 200,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: body.to_owned(),
            then: Vec::new(),
            delay: std::time::Duration::ZERO,
        }
    }

    pub fn status(status: u16) -> Self {
        Self {
            status,
            ..Self::json("{}")
        }
    }

    pub fn redirect(location: &str) -> Self {
        Self::status(302).header("Location", location)
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    pub fn retry_after(self, seconds: &str) -> Self {
        self.header("Retry-After", seconds)
    }

    /// Wait before answering, to exercise client deadlines.
    pub fn delayed(mut self, delay: std::time::Duration) -> Self {
        self.delay = delay;
        self
    }

    /// Answer successive requests to the route with each reply in turn.
    pub fn sequence(mut replies: Vec<Reply>) -> Self {
        let mut first = replies.remove(0);
        first.then = replies;
        first
    }
}

#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    pub target: String,
    headers: HashMap<String, String>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }
}

type Routes = Arc<Mutex<HashMap<String, VecDeque<Reply>>>>;

pub struct MockApi {
    port: u16,
    requests: Arc<Mutex<Vec<Request>>>,
    routes: Routes,
    _server: AbortOnDropHandle<()>,
}

impl MockApi {
    /// Each route is the request target: a path, optionally with its exact
    /// query string. A route without a query matches any query.
    pub async fn start(routes: Vec<(&str, Reply)>) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let table: Routes = Arc::new(Mutex::new(HashMap::new()));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let api = Self {
            port,
            requests: requests.clone(),
            routes: table.clone(),
            _server: AbortOnDropHandle::new(tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    tokio::spawn(serve(stream, table.clone(), requests.clone()));
                }
            })),
        };
        for (target, reply) in routes {
            api.set(target, reply);
        }
        api
    }

    /// Replace a route, for example to simulate the network coming back.
    pub fn set(&self, target: &str, reply: Reply) {
        let mut queue = VecDeque::from([reply.clone()]);
        queue.extend(reply.then.clone());
        self.routes.lock().unwrap().insert(target.to_owned(), queue);
    }

    pub fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
}

async fn serve(mut stream: TcpStream, routes: Routes, requests: Arc<Mutex<Vec<Request>>>) {
    let mut head = Vec::new();
    let mut buffer = [0u8; 1024];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
        match stream.read(&mut buffer).await {
            Ok(0) | Err(_) => return,
            Ok(read) => head.extend_from_slice(&buffer[..read]),
        }
        if head.len() > 16 * 1024 {
            return;
        }
    }
    let text = String::from_utf8_lossy(&head);
    let mut lines = text.split("\r\n");
    let mut start = lines.next().unwrap_or_default().split(' ');
    let method = start.next().unwrap_or_default().to_owned();
    let target = start.next().unwrap_or_default().to_owned();
    let headers = lines
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    requests.lock().unwrap().push(Request {
        method,
        target: target.clone(),
        headers,
    });

    let reply = {
        let path = target.split('?').next().unwrap_or_default();
        let mut routes = routes.lock().unwrap();
        let key = if routes.contains_key(&target) {
            &target
        } else {
            path
        };
        routes.get_mut(key).map(|queue| {
            if queue.len() > 1 {
                queue.pop_front().unwrap()
            } else {
                queue.front().unwrap().clone()
            }
        })
    }
    .unwrap_or_else(|| Reply::status(404));

    if !reply.delay.is_zero() {
        tokio::time::sleep(reply.delay).await;
    }
    let mut response = format!(
        "HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n",
        reply.status,
        reply.body.len()
    );
    for (name, value) in &reply.headers {
        response.push_str(&format!("{name}: {value}\r\n"));
    }
    response.push_str("\r\n");
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.write_all(reply.body.as_bytes()).await;
    let _ = stream.shutdown().await;
}
