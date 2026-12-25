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
    type Io = Deadline<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Deadline<TcpStream>, SocketAddr) {
        let (stream, peer) = Listener::accept(&mut self.listener).await;
        (Deadline::new(stream, self.patience), peer)
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }
}

/// A connection that fails once its deadline passes. Only sending something
/// moves the deadline: bytes from the client do not, or one a minute would do.
#[derive(Debug)]
pub struct Deadline<S> {
    stream: S,
    ends: Pin<Box<Sleep>>,
    patience: Duration,
}

impl<S> Deadline<S> {
    fn new(stream: S, patience: Duration) -> Self {
        Self { stream, ends: Box::pin(sleep(patience)), patience }
    }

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

impl<S: AsyncRead + Unpin> AsyncRead for Deadline<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.check(cx)?;
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Deadline<S> {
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
    use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};

    use super::*;

    const PATIENCE: Duration = Duration::from_millis(600);

    /// The server's end of a connection, and the client's.
    fn connection() -> (Deadline<DuplexStream>, DuplexStream) {
        let (server, client) = duplex(64);
        (Deadline::new(server, PATIENCE), client)
    }

    // The clock of these two stands still but for the sleeps, so a slow machine
    // changes nothing.

    #[tokio::test(start_paused = true)]
    async fn bytes_from_the_client_do_not_move_the_deadline() {
        let (mut server, mut client) = connection();
        let start = Instant::now();
        tokio::spawn(async move {
            while client.write_all(b"a").await.is_ok() {
                sleep(PATIENCE / 6).await;
            }
        });
        let ended = loop {
            if let Err(error) = server.read_u8().await {
                break error;
            }
        };
        assert_eq!(ended.kind(), io::ErrorKind::TimedOut);
        assert_eq!(start.elapsed(), PATIENCE);
    }

    #[tokio::test(start_paused = true)]
    async fn every_answer_starts_the_deadline_again() {
        let (mut server, mut client) = connection();
        for _ in 0..4 {
            client.write_all(b"?").await.unwrap();
            assert_eq!(server.read_u8().await.unwrap(), b'?');
            server.write_all(b"!").await.unwrap();
            assert_eq!(client.read_u8().await.unwrap(), b'!');
            sleep(PATIENCE * 2 / 3).await;
        }
        let last = Instant::now();
        assert_eq!(server.read_u8().await.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert_eq!(last.elapsed(), PATIENCE / 3);
    }

    /// Whether the server closes the connection of a client that never
    /// finishes its request. The generous limit only bounds a failure.
    fn is_let_go(addr: SocketAddr) -> bool {
        let mut slow = std::net::TcpStream::connect(addr).unwrap();
        slow.write_all(b"GET / HTTP/1.1\r\nx: ").unwrap();
        slow.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let still_open =
            |e: &io::Error| matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut);
        !slow.read_to_end(&mut Vec::new()).is_err_and(|error| still_open(&error))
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
        assert!(tokio::task::spawn_blocking(move || is_let_go(addr)).await.unwrap());
        server.abort();
    }
}
