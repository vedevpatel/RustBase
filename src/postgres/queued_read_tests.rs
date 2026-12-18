//! Reads queued behind another read on the one Browse connection (P2.1b.2
//! review): a read waiting for the connection behind a prefetch, and what
//! dropping it, stopping it, its deadline, or the prefetch retiring the
//! connection does to it.
//!
//! Each test holds a real prefetch (`read_page_speculatively`) on the
//! connection, blocked on a table lock another session holds, and queues a
//! read of the user's behind it. The prefetch's server timeout
//! (`SPECULATIVE_STATEMENT_TIMEOUT`) ends it 250 ms after it blocks, so every
//! step that must happen while it holds the connection is synchronized by
//! observation (`pg_stat_activity`, `lock_requests`), never by sleeping.
//! Each safeguard has a negative control (`LeaseFaults`): the same steps
//! with it switched off must break the property.

use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc;

use tokio::task::JoinHandle;

use super::tests::{
    await_backend, backend_pid, fixture_password, observer, owner, schema_endpoint,
};
use super::*;
use crate::postgres::keyset::{Target, ViewRequest};

/// Runs `test` on a runtime thread with room for the read futures.
fn run(test: impl Future<Output = ()> + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || runtime().unwrap().block_on(Box::pin(test)))
        .unwrap()
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
}

async fn connect() -> Session {
    Session::connect(&schema_endpoint(), &fixture_password())
        .await
        .unwrap()
        .0
}

fn open() -> PageAsk {
    PageAsk::new(Target::Open, ViewRequest::default())
}

fn table(session: &Session, schema: &str, name: &str) -> TableRef {
    session
        .tables
        .iter()
        .find(|table| table.schema == schema && table.name == name)
        .unwrap_or_else(|| panic!("{schema}.{name} is not listed"))
        .clone()
}

/// Polls `done` until it holds (within 2 s).
async fn until(what: &str, done: impl Fn() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(2), "never {what}");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

/// A read of the user's, queued with [`Blocked::queue`].
type Read = std::pin::Pin<Box<dyn Future<Output = Result<TablePage, ReadError>> + Send>>;

/// A session whose connection a prefetch holds, blocked on a lock.
struct Blocked {
    session: Session,
    /// A table nobody locks: what the user's read asks for.
    other: TableRef,
    locker: Client,
    prefetch: JoinHandle<Result<TablePage, ReadError>>,
    pid: i32,
    /// When the prefetch was seen blocked.
    blocked_at: Instant,
}

impl Blocked {
    /// Provisions `schema`, opens a session, locks `schema.t` from another
    /// session and starts a prefetch of it, which takes the connection and
    /// blocks. The session has read the table's columns already, so the
    /// prefetch blocks on its first statement.
    async fn new(schema: &str) -> Self {
        let owner = owner().await;
        owner
            .batch_execute(&format!(
                "DROP SCHEMA IF EXISTS {schema} CASCADE;
                 CREATE SCHEMA {schema};
                 GRANT USAGE ON SCHEMA {schema} TO rustbase_reader;
                 CREATE TABLE {schema}.t (id integer PRIMARY KEY, label text);
                 INSERT INTO {schema}.t SELECT i, 'row ' || i FROM generate_series(1, 300) AS i;
                 CREATE TABLE {schema}.other (id integer PRIMARY KEY);
                 INSERT INTO {schema}.other VALUES (1);
                 GRANT SELECT ON ALL TABLES IN SCHEMA {schema} TO rustbase_reader;"
            ))
            .await
            .unwrap();
        let session = connect().await;
        let (locked, other) = (
            table(&session, schema, "t"),
            table(&session, schema, "other"),
        );
        session.reader.load_view(&locked, &open()).await.unwrap();
        let pid = backend_pid(&session).await;
        let locker = super::tests::owner().await;
        locker
            .batch_execute(&format!(
                "BEGIN; LOCK TABLE {schema}.t IN ACCESS EXCLUSIVE MODE"
            ))
            .await
            .unwrap();
        // Everything slow happens before the prefetch starts: from then on
        // the server's 250 ms timeout runs.
        let observer = observer().await;
        let reader = session.reader.clone();
        let target = locked.clone();
        let prefetch =
            tokio::spawn(async move { reader.read_page_speculatively(&target, &open()).await });
        await_backend(&observer, pid, "blocked on the lock", |activity| {
            activity.is_some_and(|activity| activity.wait_event_type.as_deref() == Some("Lock"))
        })
        .await;
        Self {
            session,
            other,
            locker,
            prefetch,
            pid,
            blocked_at: Instant::now(),
        }
    }

    fn reader(&self) -> &Arc<ReadConnection> {
        &self.session.reader
    }

    /// Queues a read of the user's (of `other`) behind the prefetch, and
    /// returns once it is waiting for the connection.
    async fn queue(
        &self,
        read: impl FnOnce(Arc<ReadConnection>, TableRef) -> Read,
    ) -> JoinHandle<Result<TablePage, ReadError>> {
        let requested = self.reader().lock_requests.load(Relaxed);
        let (reader, other) = (self.reader().clone(), self.other.clone());
        let user = tokio::spawn(read(reader, other));
        let reader = self.reader().clone();
        until("queued", || reader.lock_requests.load(Relaxed) > requested).await;
        assert!(
            self.blocked_at.elapsed() < SPECULATIVE_STATEMENT_TIMEOUT,
            "too slow: the prefetch may have timed out before the read queued"
        );
        user
    }

    /// Lets the prefetch go on, and returns its answer.
    async fn release(self) -> (Session, Result<TablePage, ReadError>, Duration) {
        self.locker.batch_execute("ROLLBACK").await.unwrap();
        let answer = self.prefetch.await.unwrap();
        (self.session, answer, self.blocked_at.elapsed())
    }
}

/// The prefetch was not cancelled by anything of ours: it read its page,
/// or the server's own statement timeout ended it (if the lock was released
/// too late), and the session is kept.
fn spared(answer: &Result<TablePage, ReadError>, after: Duration) {
    match answer {
        Ok(page) => assert_eq!(page.row_count(), 100),
        Err(error) => {
            assert_eq!(
                (error.kind, error.reconnect),
                (ReadKind::ServerCancelled, false),
                "{}",
                error.message
            );
            assert!(
                after >= SPECULATIVE_STATEMENT_TIMEOUT,
                "ended after {after:?}"
            );
        }
    }
}

/// The session is the same backend, not retired, and reads.
async fn intact(session: &Session, pid: i32) {
    assert!(
        !session.reader.retired.load(Relaxed),
        "the connection retired"
    );
    assert_eq!(backend_pid(session).await, pid, "the session was replaced");
    let other = session.tables[0].clone();
    session.reader.load_view(&other, &open()).await.unwrap();
}

/// Dropping a read that waits for the connection (its pane let go of it)
/// retires nothing and cancels nothing: the prefetch holding the connection
/// is spared, and the session is kept. Control: with the guard armed before
/// the wait, as before this review, the same drop retires the connection
/// and sends a teardown cancel at the prefetch's statement.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn dropping_a_waiting_read_retires_nothing_and_cancels_nothing() {
    run(async {
        let blocked = Blocked::new("p21b2_q_drop").await;
        let user = blocked
            .queue(|reader, other| Box::pin(async move { reader.load_view(&other, &open()).await }))
            .await;
        user.abort();
        assert!(user.await.is_err_and(|error| error.is_cancelled()));
        let reader = blocked.reader().clone();
        let pid = blocked.pid;
        assert_eq!(reader.cancels.load(Relaxed), 0, "a cancel was sent");
        assert!(!reader.retired.load(Relaxed));
        let (session, answer, after) = blocked.release().await;
        spared(&answer, after);
        assert_eq!(reader.cancels.load(Relaxed), 0);
        intact(&session, pid).await;

        // Negative control.
        let blocked = Blocked::new("p21b2_q_drop").await;
        blocked
            .reader()
            .faults
            .guard_while_waiting
            .store(true, Relaxed);
        let user = blocked
            .queue(|reader, other| Box::pin(async move { reader.load_view(&other, &open()).await }))
            .await;
        user.abort();
        let _ = user.await;
        let reader = blocked.reader().clone();
        assert!(reader.retired.load(Relaxed), "control: nothing retired");
        // The drop's teardown cancel, and the prefetch's own once it sees
        // its connection gone.
        assert!(
            reader.cancels.load(Relaxed) >= 1,
            "control: no teardown cancel"
        );
        let (_, answer, _) = blocked.release().await;
        assert!(
            answer.is_err_and(|error| error.reconnect),
            "control: the prefetch survived its connection"
        );
    });
}

/// What the read queued behind a prefetch that retires the connection came
/// to.
struct Queued {
    result: Result<TablePage, ReadError>,
    /// Whether it sent its statements (leased the connection and ran).
    ran: bool,
    cancels: u64,
}

/// A prefetch's backend is terminated while a read of the user's waits
/// behind it: the prefetch fails with the connection closed and retires it.
/// `fault` switches one safeguard off. The handover is held open by hooks
/// for as long as it takes the waiting read to take the lock and decide, so
/// that what it sees does not depend on thread timing.
async fn behind_a_retiring_prefetch(
    schema: &str,
    fault: Option<fn(&LeaseFaults) -> &AtomicBool>,
) -> Queued {
    // Connected first: once the prefetch blocks, the terminate must reach
    // the server within its 250 ms timeout.
    let killer = connect().await;
    let blocked = Blocked::new(schema).await;
    let reader = blocked.reader().clone();
    if let Some(fault) = fault {
        fault(&reader.faults).store(true, Relaxed);
    }
    let (acquired, decided) = mpsc::channel();
    *reader.hooks.after_acquire.lock().unwrap() = Some(Box::new(move || {
        let _ = acquired.send(());
    }));
    *reader.hooks.after_release.lock().unwrap() = Some(Box::new(move || {
        // Wait (on the prefetch's worker) until the queued read holds the
        // lock. It decides before this returns only if retirement was
        // published first; with the fault, it decides before it is.
        // The waiter, woken by the release, sits in this worker's own slot:
        // hand the worker's other tasks over while this one blocks.
        tokio::task::block_in_place(|| {
            let _ = decided.recv_timeout(Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(20));
        });
    }));
    let executed = reader.executed.load(Relaxed);
    let user = blocked
        .queue(|reader, other| Box::pin(async move { reader.load_view(&other, &open()).await }))
        .await;
    let terminated: bool = killer
        .reader
        .client
        .lock()
        .await
        .query_one("SELECT pg_terminate_backend($1)", &[&blocked.pid])
        .await
        .unwrap()
        .get(0);
    assert!(terminated);
    let result = user.await.unwrap();
    let (_, prefetch, _) = blocked.release().await;
    assert!(
        prefetch.is_err_and(|error| error.reconnect),
        "the prefetch kept a dead connection"
    );
    assert!(reader.retired.load(Relaxed));
    Queued {
        result,
        ran: reader.executed.load(Relaxed) > executed,
        cancels: reader.cancels.load(Relaxed),
    }
}

/// A read waiting behind a prefetch that retires the connection never runs
/// on it: it is told the connection closed, sends nothing and cancels
/// nothing (the prefetch's own teardown cancel is the only one). Controls:
/// without the check under the lock, and with the lock released before
/// retirement is published, the queued read runs on the retired connection.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn a_read_queued_behind_a_retiring_prefetch_never_runs() {
    run(async {
        let queued = behind_a_retiring_prefetch("p21b2_q_retire", None).await;
        let error = queued.result.err().expect("the queued read");
        assert_eq!((error.kind, error.reconnect), (ReadKind::Lost, true));
        assert!(!queued.ran, "the queued read ran on a retired connection");
        assert_eq!(queued.cancels, 1, "the queued read sent a cancel");

        let unchecked = behind_a_retiring_prefetch(
            "p21b2_q_retire",
            Some(|faults| &faults.unchecked_under_lock),
        )
        .await;
        assert!(
            unchecked.ran,
            "control (no check under the lock): the read did not run"
        );
        assert_eq!(
            unchecked.cancels, 2,
            "control: the read sent no cancel of its own"
        );

        let late = behind_a_retiring_prefetch(
            "p21b2_q_retire",
            Some(|faults| &faults.release_before_retiring),
        )
        .await;
        assert!(
            late.ran,
            "control (released before retiring): the read did not run"
        );
    });
}

/// Stop is heard while the read waits for the connection, at once and with
/// the prefetch still holding it: nothing was sent, so nothing is cancelled
/// and the session is kept, and the prefetch runs on to its own answer.
/// Control: heard only once the connection is held, the stop waits for the
/// prefetch to let go.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn stop_is_heard_while_waiting_and_spares_the_prefetch() {
    async fn stopped(fault: bool) -> (Duration, bool, Blocked) {
        let blocked = Blocked::new("p21b2_q_stop").await;
        blocked
            .reader()
            .faults
            .stop_after_wait
            .store(fault, Relaxed);
        let (stop, request) = tokio::sync::oneshot::channel();
        let user = blocked
            .queue(move |reader, other| {
                Box::pin(async move { reader.read_page(&other, &open(), Some(request)).await })
            })
            .await;
        let asked = Instant::now();
        stop.send(()).unwrap();
        let error = user.await.unwrap().err().expect("the stopped read");
        let acknowledged = asked.elapsed();
        assert_eq!((error.kind, error.reconnect), (ReadKind::Stopped, false));
        let held = blocked.reader().client.try_lock().is_err();
        (acknowledged, held, blocked)
    }

    run(async {
        let executed = |blocked: &Blocked| blocked.reader().executed.load(Relaxed);
        let (acknowledged, held, blocked) = stopped(false).await;
        assert!(held, "the stop waited for the prefetch to let go");
        assert!(
            acknowledged < Duration::from_millis(100),
            "acknowledged after {acknowledged:?}"
        );
        let ran = executed(&blocked);
        let reader = blocked.reader().clone();
        let pid = blocked.pid;
        let (session, answer, after) = blocked.release().await;
        spared(&answer, after);
        assert_eq!(
            reader.executed.load(Relaxed),
            ran,
            "the stopped read ran (the prefetch was counted when it began)"
        );
        assert_eq!(reader.cancels.load(Relaxed), 0, "a cancel was sent");
        intact(&session, pid).await;
        eprintln!("stop while waiting behind a prefetch: acknowledged in {acknowledged:?}");

        // Negative control.
        let (acknowledged, held, blocked) = stopped(true).await;
        assert!(
            !held,
            "control: the stop was heard while the prefetch held the connection"
        );
        eprintln!("control: acknowledged in {acknowledged:?}");
        drop(blocked.release().await);
    });
}

/// The client deadline of the user's read counts its wait for the
/// connection: behind a prefetch that holds it longer, the read times out
/// before anything is sent, and the session is kept. Control: with the
/// deadline started once the connection is held, it waits out the prefetch
/// and then gets its whole deadline again.
#[test]
#[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
fn the_deadline_counts_the_wait_for_the_connection() {
    const DEADLINE: Duration = Duration::from_millis(50);
    run(async {
        let blocked = Blocked::new("p21b2_q_deadline").await;
        let started = Instant::now();
        let user = blocked
            .queue(|reader, other| {
                Box::pin(async move { reader.read_within(DEADLINE, &other, 0, None).await })
            })
            .await;
        let error = user.await.unwrap().err().expect("the read timed out");
        let took = started.elapsed();
        assert!(
            matches!(error.kind, ReadKind::TimedOut { .. }) && !error.reconnect,
            "{error:?}"
        );
        assert!(
            took >= DEADLINE && took < SPECULATIVE_STATEMENT_TIMEOUT,
            "{took:?}"
        );
        assert!(
            blocked.reader().client.try_lock().is_err(),
            "the prefetch had ended"
        );
        let reader = blocked.reader().clone();
        let pid = blocked.pid;
        let (session, answer, after) = blocked.release().await;
        spared(&answer, after);
        assert_eq!(reader.cancels.load(Relaxed), 0);
        intact(&session, pid).await;

        // Negative control.
        let blocked = Blocked::new("p21b2_q_deadline").await;
        blocked
            .reader()
            .faults
            .deadline_after_wait
            .store(true, Relaxed);
        let user = blocked
            .queue(|reader, other| {
                Box::pin(async move { reader.read_within(DEADLINE, &other, 0, None).await })
            })
            .await;
        let (_session, _, _) = blocked.release().await;
        let control = user.await.unwrap();
        assert!(control.is_ok(), "control: {:?}", control.err());
    });
}
