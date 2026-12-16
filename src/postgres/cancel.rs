//! Stopping a page read on the server, and getting the session back.
//!
//! A read that must stop (the user's Stop, or the client deadline) is not
//! just dropped: dropping it would leave the statement running on the server
//! and the connection in an unknown state. Instead:
//!
//! 1. A halt flag keeps the read from sending any further statement.
//! 2. One cancel request goes to the server over a new connection: the same
//!    address the session uses, the same verified TLS (CA, hostname, required
//!    encryption), the session's own process id and secret key. It runs on
//!    its own task, alongside the next step.
//! 3. The read is polled until its own terminal response arrives.
//! 4. The session is reused only when no cancel can still reach it: when
//!    the read answered before our request began to be written, and the
//!    request was then withdrawn. Otherwise the connection is retired.
//! 5. One `ROLLBACK` proves the backend answers and ends any transaction the
//!    read left behind; see [`recover`].
//!
//! # What the protocol guarantees, and the tradeoff this makes
//!
//! PostgreSQL never acknowledges a cancel request. The server reads it,
//! signals the backend if the key matches, and closes the connection; the
//! signal cancels whatever statement the backend is running when it arrives,
//! and is ignored if the backend is idle. Once any byte of a request may have
//! been written, the client cannot learn whether or when that signal will
//! arrive:
//!
//! - How the cancel connection ends proves nothing. A direct server resets
//!   it as a rule (our TLS close_notify is unread when its process exits),
//!   and an intermediary may close or reset before forwarding, or forward
//!   much later. It is recorded ([`Delivery`]) and decides nothing.
//! - SQLSTATE 57014 on the stopped statement does not say whose cancel it
//!   was: the server's own statement timeout, or another authorized
//!   session's `pg_cancel_backend`, produce the same code, and ours may then
//!   still be on its way. Message text is localized and not used.
//! - Neither a successful `ROLLBACK` nor the delivery task finishing says
//!   anything about when the backend is signalled.
//!
//! So the session is kept only when the client knows no request was sent:
//! the read answered (it was stopped between statements by the halt flag,
//! or finished as Stop arrived) before the delivery task began to write, and
//! the request was withdrawn at that moment ([`Dispatch`]). In every other
//! case a late cancel could interrupt the user's next query, and the
//! connection is retired. The statement still ends promptly on the server;
//! the cost is a reconnect after most stops. Keeping the session in those
//! cases would need an acknowledged cancellation (`pg_cancel_backend` from a
//! short-lived second, authenticated connection, which returns once the
//! backend has been signalled), and so the credentials again: a security
//! tradeoff not made here.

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

/// How long the cancel request may take, connection and close included.
pub(super) const DELIVERY_DEADLINE: Duration = Duration::from_secs(3);
/// How long the stopped read may take to answer.
pub(super) const SETTLE_DEADLINE: Duration = Duration::from_secs(3);
/// How long recovery may take, both attempts together.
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

/// How a stop ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StopOutcome {
    /// No cancel was sent, and the session passed recovery: it can take the
    /// next query.
    Recovered,
    /// The read stopped, but a cancel may still be on its way: the session
    /// is closed so that it cannot interrupt a later query.
    Closed,
    /// The cancel request never left (no connection to the server), and the
    /// read did not stop by itself.
    Undelivered,
    /// The read did not answer in time, or recovery failed.
    Unconfirmed,
}

/// Whether a cancel request has begun to be written. The delivery task
/// moves Pending → Sending just before its first byte; the supervisor moves
/// Pending → Withdrawn when the read answers first. Whichever comes first
/// wins, so a withdrawn request is never sent.
#[derive(Debug, Default)]
pub(super) struct Dispatch(std::sync::atomic::AtomicU8);

impl Dispatch {
    const PENDING: u8 = 0;
    const SENDING: u8 = 1;
    const WITHDRAWN: u8 = 2;

    /// The delivery task may write: false if the request was withdrawn.
    fn start(&self) -> bool {
        self.0
            .compare_exchange(
                Self::PENDING,
                Self::SENDING,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }

    /// Withdraws the request if it has not begun: true when nothing was, or
    /// ever will be, written.
    pub fn withdraw(&self) -> bool {
        match self.0.compare_exchange(
            Self::PENDING,
            Self::WITHDRAWN,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => true,
            Err(state) => state == Self::WITHDRAWN,
        }
    }
}

/// How a cancel request's connection ended, as far as the client can see.
/// Only `NotSent` means anything for safety: see the module notes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Delivery {
    /// No connection to the server's address could be opened, or TLS could
    /// not be set up, before anything was written. No signal can follow.
    NotSent,
    /// Possibly sent; the connection then closed cleanly.
    Closed,
    /// Possibly sent; the connection was then reset.
    Reset,
    /// Possibly sent; no close within the deadline, or a failure after the
    /// connection opened.
    Unknown,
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

    /// Sends one cancel request that nothing can withdraw.
    pub async fn deliver(&self) -> Delivery {
        self.deliver_unless_withdrawn(&Dispatch::default()).await
    }

    /// Sends one cancel request unless `dispatch` withdraws it first, then
    /// waits (within [`DELIVERY_DEADLINE`]) for its connection to end.
    pub async fn deliver_unless_withdrawn(&self, dispatch: &Dispatch) -> Delivery {
        let mut sent = false;
        let delivery =
            tokio::time::timeout(DELIVERY_DEADLINE, self.send(dispatch, &mut sent)).await;
        match delivery {
            Ok(delivery) => delivery,
            Err(_) if sent => Delivery::Unknown,
            // Timed out before anything was written.
            Err(_) => Delivery::NotSent,
        }
    }

    async fn send(&self, dispatch: &Dispatch, sent: &mut bool) -> Delivery {
        let Ok(socket) = TcpStream::connect((self.ip, self.port)).await else {
            return Delivery::NotSent;
        };
        let mut tls = self.tls.clone();
        let Ok(tls) = MakeTlsConnect::<Returned>::make_tls_connect(&mut tls, &self.hostname) else {
            return Delivery::NotSent;
        };
        // From here on, bytes may reach the server, unless the read already
        // answered and the request was withdrawn.
        if !dispatch.start() {
            return Delivery::NotSent;
        }
        *sent = true;
        let (stream, returned) = Returned::new(socket);
        // tokio-postgres negotiates TLS with the session's own mode
        // (`require`), writes the request and closes its side. It does not
        // wait for the server; the socket comes back to us for that.
        if self.token.cancel_query_raw(stream, tls).await.is_err() {
            return Delivery::Unknown;
        }
        let Ok(mut socket) = returned.await else {
            return Delivery::Unknown;
        };
        let mut sink = [0u8; 512];
        loop {
            match socket.read(&mut sink).await {
                Ok(0) => return Delivery::Closed,
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::ConnectionReset => {
                    return Delivery::Reset;
                }
                Err(_) => return Delivery::Unknown,
            }
        }
    }
}

/// The cancel request's socket, handed back when tokio-postgres drops it, so
/// that how the connection ends can be seen.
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
    /// The read was stopped. `answered`: it ended within the settle
    /// deadline. `reusable`: no cancel was sent, so none can reach the
    /// session (the caller recovers it next). `undelivered`: the read did
    /// not answer and the request never left.
    Stopped {
        cause: StopCause,
        answered: bool,
        reusable: bool,
        undelivered: bool,
    },
}

/// Runs `read` until it ends, the user asks to stop, or `deadline` passes.
///
/// A finished read wins a tie, so a stop that arrives with the result sends
/// nothing. On a stop, `halt` is set, then `deliver` starts the one cancel
/// request (it must already be under way when it returns, and must not
/// write once the [`Dispatch`] it is given is withdrawn), and the read is
/// given `settle` to answer. Its answer is discarded. If it answered, the
/// request is withdrawn: the session is reusable only if that succeeds,
/// that is, if nothing had been written yet. See the module notes.
///
/// A stop request whose sender is dropped is not a stop: the pane let go of
/// the read, and dropping this future handles that.
pub(super) async fn supervise<T, E, D>(
    read: impl Future<Output = Result<T, E>>,
    halt: &AtomicBool,
    stop: Option<StopRequest>,
    deadline: Duration,
    settle: Duration,
    deliver: impl FnOnce(std::sync::Arc<Dispatch>) -> D,
) -> Supervised<T, E>
where
    D: Future<Output = Delivery>,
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
    let dispatch = std::sync::Arc::new(Dispatch::default());
    let delivery = deliver(dispatch.clone());
    if tokio::time::timeout(settle, read.as_mut()).await.is_ok() {
        // The read is over. However it ended (57014 included), only a
        // request that never began proves no cancel can follow.
        return Supervised::Stopped {
            cause,
            answered: true,
            reusable: dispatch.withdraw(),
            undelivered: false,
        };
    }
    let undelivered = delivery.await == Delivery::NotSent;
    Supervised::Stopped {
        cause,
        answered: false,
        reusable: false,
        undelivered,
    }
}

/// Brings a stopped read's session back to a known state: no transaction,
/// nothing pending, answering.
///
/// tokio-postgres already rolls back a transaction it drops, but sends that
/// `ROLLBACK` without reading its answer. This one is read: it proves the
/// backend answers in step, and ends a transaction that is still open or
/// aborted (if that implicit rollback did not run, or failed). A cancel from
/// another source that lands on it (57014) is absorbed, and it is repeated
/// once.
pub(super) async fn recover(client: &Client) -> bool {
    let rollback = || async {
        client
            .batch_execute("ROLLBACK")
            .await
            .map_err(|err| err.code() == Some(&SqlState::QUERY_CANCELED))
    };
    recover_with(rollback, RECOVERY_DEADLINE).await && !client.is_closed()
}

/// The recovery policy: an attempt that is cancelled (`Err(true)`) is
/// repeated once; any other failure, or the deadline, ends recovery.
async fn recover_with<F>(mut attempt: impl FnMut() -> F, deadline: Duration) -> bool
where
    F: Future<Output = Result<(), bool>>,
{
    let attempts = async {
        for tries in 1..=2 {
            match attempt().await {
                Ok(()) => return true,
                Err(true) if tries == 1 => {}
                Err(_) => return false,
            }
        }
        false
    };
    tokio::time::timeout(deadline, attempts)
        .await
        .unwrap_or(false)
}

/// The outcome of a stop: whether the read answered, whether the session
/// could be reused, whether the request never left, and whether recovery
/// then succeeded.
pub(super) fn outcome(
    answered: bool,
    reusable: bool,
    undelivered: bool,
    recovered: bool,
) -> StopOutcome {
    match (reusable, recovered, answered, undelivered) {
        (true, true, _, _) => StopOutcome::Recovered,
        (true, false, _, _) => StopOutcome::Unconfirmed,
        (false, _, true, _) => StopOutcome::Closed,
        (false, _, false, true) => StopOutcome::Undelivered,
        (false, _, false, false) => StopOutcome::Unconfirmed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::future::{pending, ready};
    use std::sync::Arc;

    const LONG: Duration = Duration::from_secs(30);

    fn run<F: Future>(future: F) -> F::Output {
        super::super::connection::runtime()
            .unwrap()
            .block_on(future)
    }

    /// An error that is, or is not, a cancelled statement (57014).
    #[derive(Debug, PartialEq)]
    enum Failure {
        Cancelled,
        Other,
    }

    fn stopped() -> Option<StopRequest> {
        let (request, stop) = oneshot::channel();
        request.send(()).unwrap();
        Some(stop)
    }

    /// Stops a read that answers `answer` once the cancel is dispatched.
    /// `started` says whether the delivery task had begun to write by then.
    fn stop_with(
        answer: Result<u8, Failure>,
        started: bool,
    ) -> (Supervised<u8, Failure>, Arc<Dispatch>) {
        let halt = AtomicBool::new(false);
        let (finish, finished) = oneshot::channel::<()>();
        let read = async {
            finished.await.unwrap();
            answer
        };
        let seen = Cell::new(None);
        let supervised = run(supervise(read, &halt, stopped(), LONG, LONG, |dispatch| {
            assert!(halt.load(Ordering::Acquire), "cancelled before halting");
            if started {
                assert!(dispatch.start());
            }
            seen.set(Some(dispatch));
            finish.send(()).unwrap();
            pending::<Delivery>()
        }));
        (supervised, seen.take().unwrap())
    }

    #[test]
    fn a_read_that_ends_first_sends_nothing() {
        let halt = AtomicBool::new(false);
        let sent = Cell::new(0);
        // A stop that arrives together with the result loses the tie.
        let supervised = run(supervise(
            ready(Ok::<_, Failure>(7)),
            &halt,
            stopped(),
            LONG,
            LONG,
            |_| {
                sent.set(sent.get() + 1);
                ready(Delivery::Closed)
            },
        ));
        assert!(matches!(supervised, Supervised::Ran(Ok(7))));
        assert_eq!(sent.get(), 0, "a finished read was cancelled");
        assert!(!halt.load(Ordering::Acquire));
    }

    #[test]
    fn an_answer_before_the_request_starts_withdraws_it_and_keeps_the_session() {
        for answer in [Ok(1), Err(Failure::Cancelled), Err(Failure::Other)] {
            let (supervised, dispatch) = stop_with(answer, false);
            assert!(matches!(
                supervised,
                Supervised::Stopped {
                    answered: true,
                    reusable: true,
                    ..
                }
            ));
            // The delivery task can no longer write.
            assert!(!dispatch.start(), "a withdrawn request was sent");
        }
    }

    #[test]
    fn once_the_request_has_started_no_answer_keeps_the_session() {
        // 57014 included: it may be the server's statement timeout or
        // another session's cancel, with ours still on its way.
        for answer in [Ok(1), Err(Failure::Cancelled), Err(Failure::Other)] {
            let (supervised, _) = stop_with(answer, true);
            assert!(matches!(
                supervised,
                Supervised::Stopped {
                    answered: true,
                    reusable: false,
                    undelivered: false,
                    ..
                }
            ));
        }
    }

    #[test]
    fn withdrawal_and_start_cannot_both_win() {
        let dispatch = Dispatch::default();
        assert!(dispatch.withdraw());
        assert!(dispatch.withdraw(), "withdrawing twice is still withdrawn");
        assert!(!dispatch.start());
        let dispatch = Dispatch::default();
        assert!(dispatch.start());
        assert!(!dispatch.withdraw());
        assert!(!dispatch.start(), "a request started twice");
    }

    #[test]
    fn a_read_that_never_answers_is_never_reused() {
        for delivery in [Delivery::NotSent, Delivery::Closed] {
            let halt = AtomicBool::new(false);
            let supervised = run(supervise(
                pending::<Result<(), Failure>>(),
                &halt,
                stopped(),
                LONG,
                Duration::from_millis(20),
                |_| ready(delivery),
            ));
            assert!(matches!(
                supervised,
                Supervised::Stopped {
                    answered: false,
                    reusable: false,
                    ..
                }
            ));
            if let Supervised::Stopped { undelivered, .. } = supervised {
                assert_eq!(undelivered, delivery == Delivery::NotSent);
            }
        }
    }

    #[test]
    fn the_deadline_stops_a_read() {
        let halt = AtomicBool::new(false);
        let supervised = run(supervise(
            pending::<Result<(), Failure>>(),
            &halt,
            None,
            Duration::from_millis(20),
            Duration::from_millis(20),
            |_| ready(Delivery::Closed),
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
            Ok::<u8, Failure>(3)
        };
        let supervised = run(async {
            let supervised = supervise(read, &halt, Some(stop), LONG, LONG, |_| {
                ready(Delivery::Closed)
            });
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

    /// Runs the recovery policy over scripted attempt results. `None` hangs.
    fn recovery(script: &[Option<Result<(), bool>>], deadline: Duration) -> (bool, usize) {
        let made = Cell::new(0);
        let recovered = run(recover_with(
            || {
                let step = script[made.get()];
                made.set(made.get() + 1);
                async move {
                    match step {
                        Some(result) => result,
                        None => pending().await,
                    }
                }
            },
            deadline,
        ));
        (recovered, made.get())
    }

    #[test]
    fn recovery_repeats_once_after_a_cancel_lands_on_it() {
        assert_eq!(recovery(&[Some(Ok(()))], LONG), (true, 1));
        assert_eq!(recovery(&[Some(Err(true)), Some(Ok(()))], LONG), (true, 2));
        // A second cancel, or any other failure, ends it.
        assert_eq!(
            recovery(&[Some(Err(true)), Some(Err(true))], LONG),
            (false, 2)
        );
        assert_eq!(recovery(&[Some(Err(false))], LONG), (false, 1));
        assert_eq!(
            recovery(&[Some(Err(true)), Some(Err(false))], LONG),
            (false, 2)
        );
    }

    #[test]
    fn recovery_that_does_not_answer_fails_at_its_deadline() {
        let started = std::time::Instant::now();
        assert_eq!(recovery(&[None], Duration::from_millis(30)), (false, 1));
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn only_a_stop_that_sent_nothing_and_recovered_keeps_the_session() {
        assert_eq!(outcome(true, true, false, true), StopOutcome::Recovered);
        assert_eq!(outcome(true, true, false, false), StopOutcome::Unconfirmed);
        assert_eq!(outcome(true, false, false, false), StopOutcome::Closed);
        assert_eq!(outcome(false, false, true, false), StopOutcome::Undelivered);
        assert_eq!(
            outcome(false, false, false, false),
            StopOutcome::Unconfirmed
        );
    }
}
