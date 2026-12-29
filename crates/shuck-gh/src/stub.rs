//! A small HTTP server on a local port that plays GitHub in tests: the
//! tests of this crate and of whatever is built on [`crate::gh::Client`].
//!
//! Point a client at it with [`crate::gh::Client::with_base`]. It answers
//! one request a connection and remembers every request it saw, so a test
//! can say what was sent, and above all what was not.

use std::{
    fmt::Write as _,
    io::{BufRead as _, BufReader, Read as _, Write as _},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex, PoisonError},
};

/// One request as the server saw it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seen {
    /// The method.
    pub method: String,
    /// The path with its query.
    pub path: String,
    /// The `Authorization` header, when one was sent.
    pub auth: Option<String>,
    /// The body.
    pub body: String,
}

impl Seen {
    /// `GET /repos/o/r`.
    #[must_use]
    pub fn line(&self) -> String {
        format!("{} {}", self.method, self.path)
    }

    /// Whether this request would change something.
    #[must_use]
    pub fn is_write(&self) -> bool {
        // A GraphQL query is a POST that reads; only a mutation writes.
        match self.method.as_str() {
            "GET" | "HEAD" => false,
            "POST" if self.path == "/graphql" => self.body.contains("mutation"),
            _ => true,
        }
    }
}

/// What the server answers: a status, extra headers, a body.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reply {
    /// The status.
    pub status: u16,
    /// Headers beyond the length.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: String,
}

impl Reply {
    /// 200 with a JSON body.
    #[must_use]
    pub fn json(body: &str) -> Self {
        Self::status(200, body)
    }

    /// `status` with a JSON body.
    #[must_use]
    pub fn status(status: u16, body: &str) -> Self {
        Self {
            status,
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body: body.to_owned(),
        }
    }

    /// 404 with GitHub's usual words.
    #[must_use]
    pub fn not_found() -> Self {
        Self::status(404, r#"{"message":"Not Found"}"#)
    }

    /// The same reply with one more header.
    #[must_use]
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }
}

/// A running server.
#[derive(Debug, Clone)]
pub struct Stub {
    /// Where it listens: `http://127.0.0.1:PORT`.
    pub base: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Stub {
    /// Every request so far, in order.
    #[must_use]
    pub fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The requests so far that would have changed something.
    #[must_use]
    pub fn writes(&self) -> Vec<Seen> {
        self.seen().into_iter().filter(Seen::is_write).collect()
    }

    /// The request lines so far, in order.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        self.seen().iter().map(Seen::line).collect()
    }
}

fn read_request(stream: &TcpStream) -> Option<Seen> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut first = String::new();
    if reader.read_line(&mut first).ok()? == 0 {
        return None;
    }
    let mut words = first.split_whitespace();
    let (method, path) = (words.next()?.to_owned(), words.next()?.to_owned());
    let (mut auth, mut length) = (None, 0_usize);
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).ok()?;
        let Some((name, value)) = header.trim().split_once(':') else { break };
        match name.to_lowercase().as_str() {
            "authorization" => auth = Some(value.trim().to_owned()),
            "content-length" => length = value.trim().parse().ok()?,
            _ => {}
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    Some(Seen { method, path, auth, body: String::from_utf8_lossy(&body).into_owned() })
}

/// Starts a server that answers every request with `route(request, base)`
/// until the test ends. `base` is the server's own address, for a `Link`
/// header that points back at it.
///
/// # Errors
/// When no local port could be taken.
pub fn serve(route: impl Fn(&Seen, &str) -> Reply + Send + 'static) -> std::io::Result<Stub> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let base = format!("http://{}", listener.local_addr()?);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (log, at) = (Arc::clone(&seen), base.clone());
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let Some(request) = read_request(&stream) else { continue };
            let reply = route(&request, &at);
            log.lock().unwrap_or_else(PoisonError::into_inner).push(request);
            // A 204 has no body and no length, as GitHub sends it.
            let mut out = format!("HTTP/1.1 {} X\r\nConnection: close\r\n", reply.status);
            if reply.status != 204 {
                let _ = write!(out, "Content-Length: {}\r\n", reply.body.len());
            }
            for (name, value) in &reply.headers {
                let _ = write!(out, "{name}: {value}\r\n");
            }
            let body = if reply.status == 204 { "" } else { reply.body.as_str() };
            // One write: an answer sent in pieces waits about 40 ms for the
            // client's delayed acknowledgement of the first piece.
            let _ = stream.write_all(format!("{out}\r\n{body}").as_bytes());
        }
    });
    Ok(Stub { base, seen })
}
