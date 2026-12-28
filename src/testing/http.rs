//! A fake HTTP server. Give its `host` to `Rest`, or its `url` to a client from [`client`].

use super::{local, until};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{TcpListener, TcpStream},
    sync::{OwnedRwLockWriteGuard, RwLock},
};

#[derive(Clone, Debug)]
pub struct Request {
    /// The method and path with its query, such as `GET /api/v10/users/@me`.
    pub line: String,
    /// In lower case, as `name: value` lines.
    pub headers: String,
    pub body: String,
}

pub struct FakeHttp {
    pub host: String,
    pub url: String,
    requests: Arc<Mutex<Vec<Request>>>,
    routes: Arc<Mutex<Vec<Route>>>,
    held: Held,
}

/// The requests that get no answer now, by text in their line.
type Held = Arc<Mutex<Option<(&'static str, Arc<RwLock<()>>)>>>;

/// Text in the request line, the status and the body.
pub type Route = (&'static str, u16, Value);

/// Like `outbound::client`, but accepts a fake server's plain HTTP.
#[must_use]
pub fn client() -> reqwest::Client {
    crate::outbound::client_builder().build().unwrap()
}

/// Sends `text` as the whole answer to every request, and then closes the connection. For answers
/// that [`FakeHttp`] cannot give. Returns its URL and the requests so far.
pub async fn raw(text: String) -> (String, Arc<Mutex<Vec<Request>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = requests.clone();
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let (seen, text) = (seen.clone(), text.clone());
            tokio::spawn(async move {
                if let Some(request) = read(&mut stream).await {
                    seen.lock().unwrap().push(request);
                    // The client may stop reading early.
                    let _ = stream.write_all(text.as_bytes()).await;
                }
            });
        }
    });
    (url, requests)
}

impl FakeHttp {
    /// Answers with the first route whose text the request line contains, or else with a 404.
    pub async fn start(routes: Vec<Route>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = listener.local_addr().unwrap().to_string();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone();
        let routes = Arc::new(Mutex::new(routes));
        let current = routes.clone();
        let held = Held::default();
        let waits = held.clone();
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                // By itself, because a client may keep a connection open without using it.
                let answers = answer(stream, seen.clone(), current.clone(), waits.clone());
                tokio::spawn(answers);
            }
        });
        Self {
            url: format!("http://{host}"),
            host,
            requests,
            routes,
            held,
        }
    }

    /// Requests whose line contains `text` still arrive, but get no answer until this is dropped.
    pub async fn hold(&self, text: &'static str) -> OwnedRwLockWriteGuard<()> {
        let gate = Arc::new(RwLock::new(()));
        let closed = gate.clone().write_owned().await;
        *self.held.lock().unwrap() = Some((text, gate));
        closed
    }

    /// Changes the answer from now on, for example to make the service fail.
    pub fn answer(&self, route: Route) {
        self.routes.lock().unwrap().insert(0, route);
    }

    /// The requests so far whose line contains `text`.
    #[must_use]
    pub fn matching(&self, text: &str) -> Vec<Request> {
        let mut requests = self.requests();
        requests.retain(|request| request.line.contains(text));
        requests
    }

    /// Waits for the request number `count` whose line contains `text`, and returns it.
    pub async fn wait_for(&self, text: &str, count: usize) -> Request {
        until(|| self.matching(text).len() >= count).await;
        self.matching(text).remove(count - 1)
    }

    #[must_use]
    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
}

async fn answer(
    mut stream: TcpStream,
    seen: Arc<Mutex<Vec<Request>>>,
    routes: Arc<Mutex<Vec<Route>>>,
    held: Held,
) {
    if local::is_stray(&stream).await {
        return;
    }
    // The bot gives up a request when it stops.
    let Some(request) = read(&mut stream).await else {
        return;
    };
    let (status, body) = routes
        .lock()
        .unwrap()
        .iter()
        .find(|(route, ..)| request.line.contains(route))
        .map_or((404, json!({"code": 0, "message": "synthetic"})), |route| {
            (route.1, route.2.clone())
        });
    let held = held.lock().unwrap().clone();
    let gate = held.filter(|(text, _)| request.line.contains(text));
    seen.lock().unwrap().push(request);
    if let Some((_, gate)) = gate {
        drop(gate.read().await);
    }
    let body = if body.is_null() {
        String::new()
    } else {
        body.to_string()
    };
    let response = format!(
        "HTTP/1.1 {status} Synthetic\r\ncontent-type: application/json\r\n\
         content-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
}

/// `None` if the client closes the connection before the request is complete.
async fn read(stream: &mut TcpStream) -> Option<Request> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(stream.read_u8().await.ok()?);
    }
    let head = String::from_utf8(head).unwrap();
    let (line, headers) = head.split_once("\r\n").unwrap();
    let headers = headers.to_lowercase();
    let length = headers
        .lines()
        .find_map(|header| header.strip_prefix("content-length: "))
        .map_or(0, |length| length.parse().unwrap());
    let mut body = vec![0; length];
    stream.read_exact(&mut body).await.ok()?;
    Some(Request {
        line: line.trim_end_matches(" HTTP/1.1").to_owned(),
        headers,
        body: String::from_utf8(body).unwrap(),
    })
}
