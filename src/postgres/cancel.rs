//! Stopping a page read on the server, and getting the session back.
//!
//! A read that must stop (the user's Stop, or the client deadline) is not
//! just dropped: dropping it would leave the statement running on the server
//! and the connection in an unknown state. Instead:
//!
//! 1. A halt flag keeps the read from sending any further statement.
//! 2. One cancel request goes to the server over a new connection: the same
//!    address the session uses, the same verified TLS (CA, hostname, required
//!    encryption), the session's own process id and secret key.
//! 3. The request counts as delivered only once the server closes that
//!    connection, which PostgreSQL does after it has signalled the backend.
//! 4. The read is then polled until its own terminal response arrives.
//! 5. One `ROLLBACK` ends whatever transaction the read left, and proves the
//!    backend answers. If a cancel that lost the race to normal completion
//!    reaches the backend at that moment, the `ROLLBACK` absorbs it (57014)
//!    and is repeated once; a cancel request is acted on at most once.
//!
//! Every step has a deadline. If any step fails, the caller retires the
//! connection, as before cancellation existed.

use std::future::{Future, poll_fn};
use std::net::IpAddr;
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use postgres_native_tls::MakeTlsConnector;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::oneshot;
use tokio_postgres::error::SqlState;
use tokio_postgres::tls::MakeTlsConnect;
use tokio_postgres::{CancelToken, Client};

/// How long the cancel request may take, connection and confirmation included.
pub(super) const DELIVERY_DEADLINE: Duration = Duration::from_secs(3);
/// How long the stopped read may take to answer once the server was told.
pub(super) const SETTLE_DEADLINE: Duration = Duration::from_secs(3);
/// How long the recovery `ROLLBACK` may take.
pub(super) const RECOVERY_DEADLINE: Duration = Duration::from_secs(2);

/// A request to stop the read in flight, sent by the pane.
pub(super) type StopRequest = oneshot::Receiver<()>;

/// Why a read was stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StopCause {
    /// The user asked.
    User,
    /// The client deadline passed.
    Deadline,
}

/// How a stop ended, after the read itself had been told to stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StopOutcome {
    /// The server confirmed the cancel, the read answered, and the session
    /// passed recovery: it can take the next query.
    Recovered,
    /// The cancel request did not reach the server, or it never confirmed.
    Undelivered,
    /// The cancel was delivered, but the read did not answer in time, or the
    /// session failed recovery.
    Unconfirmed,
}

/// Where and how to ask the server to cancel this session's running
/// statement. Holds the session's cancel key, so it is never logged.
pub(super) struct CancelTarget {
    token: CancelToken,
    ip: IpAddr,
    port: u16,
    /// The name the server's certificate is checked against.
    hostname: String,
    tls: MakeTlsConnector,
}

impl CancelTarget {
    pub fn new(
        token: CancelToken,
        ip: IpAddr,
        port: u16,
        hostname: String,
        tls: MakeTlsConnector,
    ) -> Self {
        Self {
            token,
            ip,
            port,
            hostname,
            tls,
        }
    }

    /// Sends one cancel request and waits until the server has acted on it.
    /// Returns whether it did, within [`DELIVERY_DEADLINE`].
    pub async fn deliver(&self) -> bool {
        tokio::time::timeout(DELIVERY_DEADLINE, self.send())
            .await
            .unwrap_or(false)
    }

    async fn send(&self) -> bool {
        let Ok(socket) = TcpStream::connect((self.ip, self.port)).await else {
            return false;
        };
        let (stream, returned) = Returned::new(socket);
        let mut tls = self.tls.clone();
        let Ok(tls) = MakeTlsConnect::<Returned>::make_tls_connect(&mut tls, &self.hostname) else {
            return false;
        };
        // tokio-postgres negotiates TLS with the session's own mode
        // (`require`), writes the request and closes its side. It does not
        // wait for the server, so the socket comes back to us for that.
        if self.token.cancel_query_raw(stream, tls).await.is_err() {
            return false;
        }
        let Ok(mut socket) = returned.await else {
            return false;
        };
        // The server closes the connection only after it has signalled the
        // backend. Whatever it sends first (a TLS alert) is not needed.
        let mut sink = [0u8; 512];
        loop {
            match socket.read(&mut sink).await {
                Ok(0) => return true,
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::ConnectionReset => return true,
                Err(_) => return false,
            }
        }
    }
}

/// The cancel request's socket, handed back when tokio-postgres drops it, so
/// that the server's close can be observed.
struct Returned {
    socket: Option<TcpStream>,
    back: Option<oneshot::Sender<TcpStream>>,
}

impl Returned {
    fn new(socket: TcpStream) -> (Self, oneshot::Receiver<TcpStream>) {
        let (back, returned) = oneshot::channel();
        (
            Self {
                socket: Some(socket),
                back: Some(back),
            },
            returned,
        )
    }

    fn socket(self: Pin<&mut Self>) -> Pin<&mut TcpStream> {
        Pin::new(
            self.get_mut()
                .socket
                .as_mut()
                .expect("the socket stays until the stream is dropped"),
        )
    }
}

impl Drop for Returned {
    fn drop(&mut self) {
        if let (Some(socket), Some(back)) = (self.socket.take(), self.back.take()) {
            let _ = back.send(socket);
        }
    }
}

impl AsyncRead for Returned {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        self.socket().poll_read(cx, buf)
    }
}

impl AsyncWrite for Returned {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        self.socket().poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        self.socket().poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        self.socket().poll_shutdown(cx)
    }
}

/// What became of a supervised read.
pub(super) enum Supervised<T, E> {
    /// The read ended by itself, before any stop: nothing was sent.
    Ran(Result<T, E>),
    /// The read was stopped. One cancel was sent; `delivered` says whether
    /// the server confirmed it, `settled` whether the read then answered.
    Stopped {
        cause: StopCause,
        delivered: bool,
        settled: bool,
    },
}

/// Runs `read` until it ends, the user asks to stop, or `deadline` passes.
///
/// A finished read wins a tie, so a stop that arrives with the result sends
/// nothing. On a stop, `halt` is set before `deliver` sends the one cancel
/// request, so the read issues no further statement; then the read is given
/// `settle` to answer. Its answer is discarded: the caller recovers the
/// session from a known point instead.
///
/// A stop request whose sender is dropped is not a stop: the pane let go of
/// the read, and dropping this future handles that.
pub(super) async fn supervise<T, E, D>(
    read: impl Future<Output = Result<T, E>>,
    halt: &AtomicBool,
    stop: Option<StopRequest>,
    deadline: Duration,
    settle: Duration,
    deliver: impl FnOnce() -> D,
) -> Supervised<T, E>
where
    D: Future<Output = bool>,
{
    let mut read = pin!(read);
    let mut stop = stop;
    let mut timer = pin!(tokio::time::sleep(deadline));
    let cause = poll_fn(|cx| {
        if let Poll::Ready(result) = read.as_mut().poll(cx) {
            return Poll::Ready(Err(result));
        }
        if let Some(request) = stop.as_mut() {
            let polled = Pin::new(request).poll(cx);
            match polled {
                Poll::Ready(Ok(())) => return Poll::Ready(Ok(StopCause::User)),
                Poll::Ready(Err(_)) => stop = None,
                Poll::Pending => {}
            }
        }
        if timer.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Ok(StopCause::Deadline));
        }
        Poll::Pending
    })
    .await;
    let cause = match cause {
        Ok(cause) => cause,
        Err(result) => return Supervised::Ran(result),
    };
    halt.store(true, Ordering::Release);
    if !deliver().await {
        return Supervised::Stopped {
            cause,
            delivered: false,
            settled: false,
        };
    }
    let settled = tokio::time::timeout(settle, read.as_mut()).await.is_ok();
    Supervised::Stopped {
        cause,
        delivered: true,
        settled,
    }
}

/// Brings a stopped read's session back to a known state: no transaction,
/// nothing pending, answering. A cancel that reached the backend late lands
/// on the first `ROLLBACK` (57014), which is then repeated once.
pub(super) async fn recover(client: &Client) -> bool {
    let rollback = async {
        for attempt in 0..2 {
            match client.batch_execute("ROLLBACK").await {
                Ok(()) => return !client.is_closed(),
                Err(err) if attempt == 0 && err.code() == Some(&SqlState::QUERY_CANCELED) => {}
                Err(_) => return false,
            }
        }
        false
    };
    tokio::time::timeout(RECOVERY_DEADLINE, rollback)
        .await
        .unwrap_or(false)
}

/// The outcome of a stop that got as far as `delivered` and `settled`, and
/// whether recovery then succeeded.
pub(super) fn outcome(delivered: bool, settled: bool, recovered: bool) -> StopOutcome {
    match (delivered, settled && recovered) {
        (false, _) => StopOutcome::Undelivered,
        (true, false) => StopOutcome::Unconfirmed,
        (true, true) => StopOutcome::Recovered,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::future::{pending, ready};

    const LONG: Duration = Duration::from_secs(30);

    fn run<F: Future>(future: F) -> F::Output {
        super::super::connection::runtime()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn a_read_that_ends_first_sends_nothing() {
        let halt = AtomicBool::new(false);
        let sent = Cell::new(0);
        let (request, stop) = oneshot::channel();
        // A stop that arrives together with the result loses the tie.
        request.send(()).unwrap();
        let supervised = run(supervise(
            ready(Ok::<_, ()>(7)),
            &halt,
            Some(stop),
            LONG,
            LONG,
            || {
                sent.set(sent.get() + 1);
                ready(true)
            },
        ));
        assert!(matches!(supervised, Supervised::Ran(Ok(7))));
        assert_eq!(sent.get(), 0, "a finished read was cancelled");
        assert!(!halt.load(Ordering::Acquire));
    }

    #[test]
    fn a_stop_halts_then_cancels_once_then_waits_for_the_read() {
        let halt = AtomicBool::new(false);
        let sent = Cell::new(0);
        let (request, stop) = oneshot::channel();
        let (finish, finished) = oneshot::channel::<()>();
        request.send(()).unwrap();
        let read = async {
            // Answers only after the cancel was delivered.
            finished.await.unwrap();
            Ok::<u8, ()>(1)
        };
        let supervised = run(supervise(read, &halt, Some(stop), LONG, LONG, || {
            sent.set(sent.get() + 1);
            assert!(halt.load(Ordering::Acquire), "cancelled before halting");
            finish.send(()).unwrap();
            ready(true)
        }));
        assert!(matches!(
            supervised,
            Supervised::Stopped {
                cause: StopCause::User,
                delivered: true,
                settled: true
            }
        ));
        assert_eq!(sent.get(), 1);
    }

    #[test]
    fn an_undelivered_cancel_does_not_wait_for_the_read() {
        let halt = AtomicBool::new(false);
        let (request, stop) = oneshot::channel();
        request.send(()).unwrap();
        let supervised = run(supervise(
            pending::<Result<(), ()>>(),
            &halt,
            Some(stop),
            LONG,
            LONG,
            || ready(false),
        ));
        assert!(matches!(
            supervised,
            Supervised::Stopped {
                delivered: false,
                settled: false,
                ..
            }
        ));
    }

    #[test]
    fn a_read_that_never_answers_is_not_settled() {
        let halt = AtomicBool::new(false);
        let (request, stop) = oneshot::channel();
        request.send(()).unwrap();
        let supervised = run(supervise(
            pending::<Result<(), ()>>(),
            &halt,
            Some(stop),
            LONG,
            Duration::from_millis(20),
            || ready(true),
        ));
        assert!(matches!(
            supervised,
            Supervised::Stopped {
                delivered: true,
                settled: false,
                ..
            }
        ));
    }

    #[test]
    fn the_deadline_stops_a_read() {
        let halt = AtomicBool::new(false);
        let supervised = run(supervise(
            pending::<Result<(), ()>>(),
            &halt,
            None,
            Duration::from_millis(20),
            Duration::from_millis(20),
            || ready(true),
        ));
        assert!(matches!(
            supervised,
            Supervised::Stopped {
                cause: StopCause::Deadline,
                ..
            }
        ));
        assert!(halt.load(Ordering::Acquire));
    }

    #[test]
    fn a_dropped_stop_request_is_not_a_stop() {
        let halt = AtomicBool::new(false);
        let (request, stop) = oneshot::channel::<()>();
        drop(request);
        let (finish, finished) = oneshot::channel::<()>();
        let read = async {
            finished.await.unwrap();
            Ok::<u8, ()>(3)
        };
        let supervised = run(async {
            let supervised = supervise(read, &halt, Some(stop), LONG, LONG, || ready(true));
            let mut supervised = pin!(supervised);
            // The dropped request is seen, and ignored, before the read ends.
            assert!(
                tokio::time::timeout(Duration::from_millis(20), supervised.as_mut())
                    .await
                    .is_err()
            );
            finish.send(()).unwrap();
            supervised.await
        });
        assert!(matches!(supervised, Supervised::Ran(Ok(3))));
    }

    #[test]
    fn only_a_confirmed_settled_recovered_stop_keeps_the_session() {
        assert_eq!(outcome(true, true, true), StopOutcome::Recovered);
        assert_eq!(outcome(false, false, false), StopOutcome::Undelivered);
        assert_eq!(outcome(true, false, false), StopOutcome::Unconfirmed);
        assert_eq!(outcome(true, true, false), StopOutcome::Unconfirmed);
    }
}
