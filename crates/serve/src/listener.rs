//! The listening socket, with a deadline on every connection.
//!
//! axum's server waits forever for a request to arrive, so a client that opens
//! connections and says nothing (or a header byte now and then) would keep
//! them until the process has no file descriptors left and nobody else gets in.

use std::{
    io,
    net::SocketAddr,
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};

use axum::serve::Listener;
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    time::{Instant, Sleep, sleep},
};

/// How long a connection may go without an answer being sent on it. Every
/// answer here takes well under a second, so past it the client is idle or
/// slow on purpose.
pub const PATIENCE: Duration = Duration::from_secs(60);

/// A TCP listener whose connections end after `patience` without an answer.
#[derive(Debug)]
pub struct Patient {
    listener: TcpListener,
    patience: Duration,
}

impl Patient {
    /// Accept from `listener`.
    #[must_use]
    pub const fn new(listener: TcpListener, patience: Duration) -> Self {
        Self { listener, patience }
    }
}

impl Listener for Patient {
    type Io = Deadline;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Deadline, SocketAddr) {
        let (stream, peer) = Listener::accept(&mut self.listener).await;
        let ends = Box::pin(sleep(self.patience));
        (Deadline { stream, ends, patience: self.patience }, peer)
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }
}

/// A connection that fails once its deadline passes. Only sending something
/// moves the deadline: bytes from the client do not, or one a minute would do.
#[derive(Debug)]
pub struct Deadline {
    stream: TcpStream,
    ends: Pin<Box<Sleep>>,
    patience: Duration,
}

impl Deadline {
    fn check(&mut self, cx: &mut Context<'_>) -> io::Result<()> {
        if self.ends.as_mut().poll(cx).is_ready() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }

    fn sent(&mut self, written: Poll<io::Result<usize>>) -> Poll<io::Result<usize>> {
        if matches!(written, Poll::Ready(Ok(1..))) {
            let ends = Instant::now() + self.patience;
            self.ends.as_mut().reset(ends);
        }
        written
    }
}

impl AsyncRead for Deadline {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.check(cx)?;
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for Deadline {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let written = Pin::new(&mut self.stream).poll_write(cx, buf);
        if written.is_pending() {
            self.check(cx)?;
        }
        self.sent(written)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let written = Pin::new(&mut self.stream).poll_write_vectored(cx, bufs);
        if written.is_pending() {
            self.check(cx)?;
        }
        self.sent(written)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use axum::{Router, routing::get, serve::ListenerExt};

    use super::*;

    const PATIENCE: Duration = Duration::from_millis(600);

    /// One slow client and one that keeps asking, against `addr`.
    fn clients(addr: SocketAddr) {
        // One header byte at a time.
        let mut slow = std::net::TcpStream::connect(addr).unwrap();
        slow.write_all(b"GET / HTTP/1.1\r\nx: ").unwrap();
        // An answer every 400 ms: past the deadline twice over, and served.
        let mut busy = std::net::TcpStream::connect(addr).unwrap();
        for _ in 0..4 {
            busy.write_all(b"GET / HTTP/1.1\r\nhost: x\r\n\r\n").unwrap();
            let mut answer = [0_u8; 1024];
            let read = busy.read(&mut answer).unwrap();
            assert!(answer[..read].starts_with(b"HTTP/1.1 200"));
            for _ in 0..4 {
                let _ = slow.write_all(b"a");
                std::thread::sleep(PATIENCE / 6);
            }
        }
        slow.set_read_timeout(Some(PATIENCE * 3)).unwrap();
        let still_open =
            |e: &io::Error| matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut);
        let ended = slow.read_to_end(&mut Vec::new());
        assert!(!ended.as_ref().is_err_and(still_open), "the slow connection is still open");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_client_that_never_finishes_a_request_is_let_go() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let patient = Patient::new(listener, PATIENCE).tap_io(|_| {});
        let app = Router::new().route("/", get(|| async { "hi" }));
        let server = tokio::spawn(async move {
            axum::serve(patient, app.into_make_service_with_connect_info::<SocketAddr>()).await
        });
        tokio::task::spawn_blocking(move || clients(addr)).await.unwrap();
        server.abort();
    }
}
