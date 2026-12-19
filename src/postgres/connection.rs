use super::cancel::{
    self, CancelTarget, Delivery, Dispatch, StopCause, StopOutcome, StopRequest, Supervised,
};
use super::keyset::{self, KeysetPage, PageAsk, Reset, Seek, Target, ViewRequest, ViewSpec};
use super::metadata::{
    MetadataCache, PAGE_CURSOR, TableMeta, VALUE_CURSOR, columns_sql, same_table, table_name_sql,
};
use super::problem::Field;
use super::read_plan::Plan;
use super::value::{
    PINNED_SETTINGS, PINNED_STATEMENTS, PageKeys, ReadOnlyReason, RowKey, RowVersion, ValueLimit,
    ValueOutcome, value_outcome,
};
use std::fs::File;
use std::future::poll_fn;
use std::io::Read as _;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use native_tls::{Certificate, TlsConnector};
use postgres_native_tls::MakeTlsConnector;
use tokio::runtime::{Builder, Runtime};
use tokio::sync::{Mutex, MutexGuard, oneshot};
use tokio::task::AbortHandle;
use tokio_postgres::types::{ToSql, Type};
use tokio_postgres::{Client, Config, SimpleQueryMessage, SimpleQueryRow, config::SslMode};
use tokio_util::task::AbortOnDropHandle;
use zeroize::Zeroizing;

use crate::grid::{Cell, CellKind, GridSource, initial_width};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
// Leave the server's 10s statement timeout active as a backstop. The client
// limit covers the whole read, including transaction setup and network I/O.
const QUERY_TIMEOUT: Duration = Duration::from_secs(8);
/// The server's own limit on one statement, set on every session.
const STATEMENT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_TABLES: usize = 1_000;
/// Rows an OFFSET preview reaches. Keyset pages have no such limit.
pub(super) const MAX_PREVIEW_ROWS: usize = 10_000;
pub(super) const MAX_CELL_CHARS: usize = 512;

const TABLES_SQL: &str = "
    SELECT c.oid, n.nspname::text, c.relname::text
    FROM pg_class c
    JOIN pg_namespace n ON n.oid = c.relnamespace
    WHERE c.relkind IN ('r', 'p')
      AND n.nspname !~ '^pg_' AND n.nspname <> 'information_schema'
      AND has_schema_privilege(n.oid, 'USAGE')
      AND (has_table_privilege(c.oid, 'SELECT') OR has_any_column_privilege(c.oid, 'SELECT'))
    ORDER BY n.nspname, c.relname
    LIMIT $1
";

/// Why a connection attempt failed, in terms of what to do next. Decided
/// from the error's structure (SQLSTATE, I/O source), never from its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConnectKind {
    /// No route, refused, timed out, closed, or the server is not accepting
    /// connections right now. Worth retrying.
    Network,
    /// The login was rejected, or a password is needed. Retrying the same
    /// password only risks locking the role.
    Auth,
    /// The address, database, certificate or permissions are wrong. Only an
    /// edit helps. Anything this layer cannot place also lands here, so an
    /// unknown failure never retries in a loop.
    Config,
}

/// Why a connection attempt failed, finer than [`ConnectKind`], which only
/// says what to do about retrying. Decided from the error's structure (a
/// SQLSTATE, an I/O error kind, the error source chain), never from its text,
/// so the words shown to the user can change without changing the decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConnectReason {
    /// 28P01. The password was refused. For an unknown role PostgreSQL gives
    /// the same answer on purpose, so this cannot tell the two apart.
    PasswordRejected,
    /// Another class 28 error (28000), such as a role that does not exist
    /// under `trust` authentication, or an access rule rejecting this client.
    AccessDenied,
    /// A password is needed and none was entered or saved.
    PasswordNeeded,
    /// The OS keychain could not be read, or holds another user's password.
    Credentials,
    UnknownDatabase,
    /// The host name did not resolve.
    BadAddress,
    /// Nothing answered: refused, no route, or closed during setup.
    Unreachable,
    TimedOut,
    /// Connected, but listing the tables exceeded its deadline.
    DiscoveryTimedOut,
    /// The certificate or hostname did not verify, or TLS was not offered.
    Tls,
    /// The CA certificate file could not be used.
    CaFile,
    /// Shutting down, starting up, or out of connections (08, 53, 57P0x).
    ServerUnavailable,
    /// The server answered with another error.
    ServerRejected,
    /// Something inside the app stopped.
    Internal,
}

#[derive(Debug)]
pub(crate) struct ConnectError {
    pub kind: ConnectKind,
    pub reason: ConnectReason,
    pub message: String,
}

impl ConnectError {
    pub(crate) fn new(
        kind: ConnectKind,
        reason: ConnectReason,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            reason,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// The meaning of a SQLSTATE for connecting or reading the catalog.
fn sqlstate_kind(code: &str) -> ConnectKind {
    match code.get(..2) {
        // 28: invalid authorization specification (28000, 28P01).
        Some("28") => ConnectKind::Auth,
        // 08: connection exception. 53: insufficient resources, which includes
        // too many connections. 57P01-57P03: shutdown and "cannot connect now".
        Some("08" | "53") => ConnectKind::Network,
        Some("57") if matches!(code, "57P01" | "57P02" | "57P03" | "57014") => ConnectKind::Network,
        // 3D000 no such database, 42501 no privilege, and the rest.
        _ => ConnectKind::Config,
    }
}

/// The TCP connect itself failed, so no server answered at this address and
/// the next one is worth trying. A TLS or protocol failure is an answer, and
/// so is anything with a SQLSTATE; those must reach the user unchanged.
fn is_unreachable(err: &tokio_postgres::Error) -> bool {
    use std::io::ErrorKind::{
        AddrNotAvailable, ConnectionRefused, HostUnreachable, NetworkUnreachable, TimedOut,
    };
    if err.code().is_some() {
        return false;
    }
    let mut source = std::error::Error::source(err);
    while let Some(cause) = source {
        if let Some(io) = cause.downcast_ref::<std::io::Error>() {
            return matches!(
                io.kind(),
                ConnectionRefused
                    | NetworkUnreachable
                    | HostUnreachable
                    | AddrNotAvailable
                    | TimedOut
            );
        }
        source = cause.source();
    }
    false
}

/// What the error's structure says, or `None` when it says nothing useful.
fn structural_kind(err: &tokio_postgres::Error) -> Option<ConnectKind> {
    if let Some(code) = err.code() {
        return Some(sqlstate_kind(code.code()));
    }
    if err.is_closed() {
        return Some(ConnectKind::Network);
    }
    let mut source = std::error::Error::source(err);
    while let Some(cause) = source {
        if cause.is::<std::io::Error>() {
            return Some(ConnectKind::Network);
        }
        source = cause.source();
    }
    None
}

pub(crate) fn runtime() -> Result<&'static Runtime, String> {
    static RUNTIME: OnceLock<std::io::Result<Runtime>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            Builder::new_multi_thread()
                .thread_name("rustbase-io")
                .worker_threads(2)
                .enable_all()
                .build()
        })
        .as_ref()
        .map_err(|_| "Could not start PostgreSQL workers.".into())
}

#[derive(Clone)]
pub(crate) struct Endpoint {
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    pub ca_file: Option<PathBuf>,
}

impl Endpoint {
    /// Every field that cannot be used, with what is wrong with it, in form
    /// order. Checked before anything touches the network.
    pub fn problems(&self) -> Vec<(Field, &'static str)> {
        let mut found = Vec::new();
        let dns_name = !self.host.is_empty()
            && self
                .host
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'));
        if self.host.is_empty() {
            found.push((Field::Host, "Enter a host name or IP address."));
        } else if !dns_name && self.host.parse::<IpAddr>().is_err() {
            found.push((
                Field::Host,
                "Enter only the host name or IP address, without a scheme, path or port.",
            ));
        }
        if self.port == 0 {
            found.push((Field::Port, "Enter a port from 1 to 65535."));
        }
        if self.database.is_empty() {
            found.push((Field::Database, "Enter a database name."));
        }
        if self.user.is_empty() {
            found.push((Field::User, "Enter a PostgreSQL user."));
        }
        found
    }

    /// The first problem as one sentence, for callers without a form.
    pub fn validate(&self) -> Result<(), String> {
        match self.problems().first() {
            Some((_, message)) => Err((*message).into()),
            None => Ok(()),
        }
    }

    // GPUI's Keychain lookup is by server key. Length-prefix every text
    // field so different endpoints and users cannot share the same entry.
    pub fn keychain_key(&self) -> String {
        format!(
            "rustbase-postgres:{}:{}:{}:{}:{}:{}:{}",
            self.host.len(),
            self.host,
            self.port,
            self.database.len(),
            self.database,
            self.user.len(),
            self.user
        )
    }
}

#[derive(Clone)]
pub(super) struct TableRef {
    oid: u32,
    schema: String,
    name: String,
}

impl TableRef {
    pub fn oid(&self) -> u32 {
        self.oid
    }

    pub fn schema(&self) -> &str {
        &self.schema
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    #[cfg(any(test, feature = "trace"))]
    pub fn label(&self) -> String {
        format!("{}.{}", self.schema, self.name)
    }

    #[cfg(test)]
    pub fn for_test(oid: u32, schema: &str, name: &str) -> Self {
        Self {
            oid,
            schema: schema.into(),
            name: name.into(),
        }
    }
}

pub(super) struct Session {
    pub reader: Arc<ReadConnection>,
    pub role: String,
    pub tables: Vec<TableRef>,
    pub catalog_truncated: bool,
    #[cfg(feature = "trace")]
    pub connected_at: std::time::Instant,
    #[cfg(feature = "trace")]
    pub catalog_ready_at: std::time::Instant,
    _driver: AbortOnDropHandle<()>,
}

impl Drop for Session {
    /// Aborts the connection's driver before anything else is dropped.
    /// Dropping the client first would let the driver end the connection
    /// by itself, racing the abort, so what ending a session does would
    /// depend on timing.
    fn drop(&mut self) {
        self._driver.abort();
    }
}

impl Session {
    pub async fn connect(
        endpoint: &Endpoint,
        password: &[u8],
    ) -> Result<(Self, oneshot::Receiver<()>), ConnectError> {
        tokio::time::timeout(CONNECT_TIMEOUT, Self::open(endpoint, password))
            .await
            .map_err(|_| {
                ConnectError::new(
                    ConnectKind::Network,
                    ConnectReason::TimedOut,
                    "The PostgreSQL connection timed out.",
                )
            })?
    }

    async fn open(
        endpoint: &Endpoint,
        password: &[u8],
    ) -> Result<(Self, oneshot::Receiver<()>), ConnectError> {
        let ca_file = endpoint.ca_file.clone();
        let tls = tokio::task::spawn_blocking(move || tls_connector(ca_file.as_deref()))
            .await
            .map_err(|_| {
                ConnectError::new(
                    ConnectKind::Config,
                    ConnectReason::Internal,
                    "Could not initialize PostgreSQL TLS.",
                )
            })?
            .map_err(|message| {
                ConnectError::new(ConnectKind::Config, ConnectReason::CaFile, message)
            })?;
        let config = client_config(endpoint, password);

        let (mut client, connection, address) =
            connect_each_address(&config, endpoint, tls.clone())
                .await
                .map_err(|(err, unresolved)| connect_error(err, password.is_empty(), unresolved))?;
        // Cancelling goes to the address this session is connected to, with
        // the same verified TLS. Without a known address there is no target,
        // and stopping a read closes the connection instead.
        let cancel = address.map(|ip| {
            Arc::new(CancelTarget::new(
                client.cancel_token(),
                ip,
                endpoint.port,
                endpoint.host.clone(),
                tls,
            ))
        });
        #[cfg(feature = "trace")]
        let connected_at = std::time::Instant::now();
        let (ended, connection_ended) = oneshot::channel();
        let driver = AbortOnDropHandle::new(tokio::spawn(async move {
            let _ = connection.await;
            let _ = ended.send(());
        }));

        let (role, tables, catalog_truncated) =
            tokio::time::timeout(QUERY_TIMEOUT, discover_catalog(&mut client))
                .await
                .map_err(|_| {
                    ConnectError::new(
                        ConnectKind::Network,
                        ConnectReason::DiscoveryTimedOut,
                        "PostgreSQL schema discovery timed out.",
                    )
                })??;
        let session = Self {
            reader: Arc::new(ReadConnection {
                id: NEXT_CONNECTION.fetch_add(1, Ordering::Relaxed),
                client: Mutex::new(client),
                driver: driver.abort_handle(),
                retired: AtomicBool::new(false),
                cancel,
                metadata: std::sync::Mutex::default(),
                #[cfg(test)]
                page_reads: AtomicU64::new(0),
                #[cfg(test)]
                lock_waits: std::sync::Mutex::default(),
                #[cfg(test)]
                lock_requests: AtomicU64::new(0),
                #[cfg(test)]
                executed: AtomicU64::new(0),
                #[cfg(test)]
                cancels: AtomicU64::new(0),
                #[cfg(test)]
                faults: LeaseFaults::default(),
                #[cfg(test)]
                hooks: LeaseHooks::default(),
            }),
            role,
            tables,
            catalog_truncated,
            #[cfg(feature = "trace")]
            connected_at,
            #[cfg(feature = "trace")]
            catalog_ready_at: std::time::Instant::now(),
            _driver: driver,
        };
        Ok((session, connection_ended))
    }
}

/// Numbers each `ReadConnection` the process opens; never reused.
static NEXT_CONNECTION: AtomicU64 = AtomicU64::new(1);

pub(super) struct ReadConnection {
    /// Which connection this is, so that a page's keys are never used on
    /// another one, as after a reconnect or a role change.
    id: u64,
    client: Mutex<Client>,
    driver: AbortHandle,
    retired: AtomicBool,
    /// How to cancel this session's running statement on the server.
    cancel: Option<Arc<CancelTarget>>,
    /// The columns of the tables this session has read; see `metadata`.
    /// Locked only between awaits, under the client lock.
    metadata: std::sync::Mutex<MetadataCache>,
    /// Page reads sent on this connection, the user's and prefetches: what
    /// the deduplication tests count (P2.1b.2).
    #[cfg(test)]
    pub page_reads: AtomicU64,
    /// How long each read waited for the connection, by budget: the time a
    /// user's read spent behind a prefetch (P2.1b.2's benchmark).
    #[cfg(test)]
    pub lock_waits: std::sync::Mutex<Vec<(Budget, Duration)>>,
    /// Reads that began to wait for the connection, counted before they
    /// wait: the queue tests' synchronization.
    #[cfg(test)]
    pub lock_requests: AtomicU64,
    /// Reads that sent their statements: leased the connection and ran.
    #[cfg(test)]
    pub executed: AtomicU64,
    /// Cancel requests this connection started, stops and teardowns.
    #[cfg(test)]
    pub cancels: AtomicU64,
    #[cfg(test)]
    pub faults: LeaseFaults,
    #[cfg(test)]
    pub hooks: LeaseHooks,
}

/// What a failed read means, apart from its message. A timeout is not a lost
/// connection: the server was reachable and the read ran out of time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReadKind {
    /// The user stopped the read; the server cancelled it and the session
    /// recovered.
    Stopped,
    /// The read exceeded this app's deadline of `seconds`; the server
    /// cancelled it and the session recovered.
    TimedOut { seconds: u64 },
    /// The server cancelled the statement without being asked by this read
    /// (SQLSTATE 57014): its statement timeout, or someone else's cancel.
    /// Which one cannot be told apart, so neither is claimed.
    ServerCancelled,
    /// The read stopped, but a cancel request may still be on its way (see
    /// `cancel`), so the connection was closed before it could reach a later
    /// query. `timed_out` names the client deadline when that was the cause.
    StoppedAndClosed { timed_out: Option<u64> },
    /// A stop could not be confirmed: the cancel request did not reach the
    /// server, or the session did not recover. The connection was closed.
    CancelFailed { cause: StopCause },
    /// The connection is gone or unusable.
    Lost,
    /// The server answered with an error for this read, and the connection is fine.
    Rejected,
    /// The view asked for (its filter or sort) cannot be read from the
    /// table as it is now: a column gone or retyped, an operator its type
    /// does not support. Refused before anything was sent for it; the
    /// connection is fine, and pages already cached are not dropped.
    InvalidView,
}

#[derive(Clone, Debug)]
pub(super) struct ReadError {
    pub message: String,
    pub reconnect: bool,
    pub kind: ReadKind,
}

impl ReadError {
    pub fn disconnected(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            reconnect: true,
            kind: ReadKind::Lost,
        }
    }

    /// What a stop came to. Only a recovered session stays open.
    fn stopped(cause: StopCause, outcome: StopOutcome, deadline: Duration) -> Self {
        let seconds = deadline.as_secs();
        let (message, kind) = match (outcome, cause) {
            (StopOutcome::Recovered, StopCause::User) => ("Stopped.".into(), ReadKind::Stopped),
            (StopOutcome::Recovered, StopCause::Deadline) => (
                format!("The read took longer than {seconds} seconds and was stopped."),
                ReadKind::TimedOut { seconds },
            ),
            (StopOutcome::Closed, StopCause::User) => (
                "Stopped. The connection was closed so that the stop request cannot reach a \
                 later read."
                    .into(),
                ReadKind::StoppedAndClosed { timed_out: None },
            ),
            (StopOutcome::Closed, StopCause::Deadline) => (
                format!(
                    "The read took longer than {seconds} seconds and was stopped. The connection \
                     was closed so that the stop request cannot reach a later read."
                ),
                ReadKind::StoppedAndClosed {
                    timed_out: Some(seconds),
                },
            ),
            (StopOutcome::Undelivered, _) => (
                "The request to stop the read did not reach PostgreSQL, so the connection was \
                 closed."
                    .into(),
                ReadKind::CancelFailed { cause },
            ),
            (StopOutcome::Unconfirmed, _) => (
                "PostgreSQL could not confirm the read had stopped, so the connection was closed."
                    .into(),
                ReadKind::CancelFailed { cause },
            ),
        };
        Self {
            message,
            reconnect: outcome != StopOutcome::Recovered,
            kind,
        }
    }

    /// The user stopped a read that was still waiting, for the connection
    /// or for a prefetch it joined (P2.1b.2). Nothing was sent for this
    /// read, so nothing was cancelled, and the session is kept.
    pub(super) fn stopped_waiting() -> Self {
        Self {
            message: "Stopped.".into(),
            reconnect: false,
            kind: ReadKind::Stopped,
        }
    }

    /// The read was told to stop before its next statement.
    fn halted() -> Self {
        Self {
            message: "Stopped before the next statement.".into(),
            reconnect: false,
            kind: ReadKind::Stopped,
        }
    }

    fn postgres(action: &str, err: tokio_postgres::Error) -> Self {
        // A cancelled statement (57014) ends with an ordinary error response:
        // the connection stays in step, and the dropped transaction rolls
        // back. Only a failed connection or a server shutting down retires it.
        let cancelled = err.code() == Some(&tokio_postgres::error::SqlState::QUERY_CANCELED);
        let reconnect = err.code().is_none_or(|code| {
            code.code().starts_with("08") || matches!(code.code(), "57P01" | "57P02" | "57P03")
        });
        Self {
            message: query_error(action, err),
            reconnect,
            kind: if reconnect {
                ReadKind::Lost
            } else if cancelled {
                ReadKind::ServerCancelled
            } else {
                ReadKind::Rejected
            },
        }
    }
}

impl ReadConnection {
    /// Reads the OFFSET preview page from row `offset`, which nothing but
    /// the client deadline stops.
    #[cfg(any(test, feature = "trace"))]
    pub async fn load_page(&self, table: &TableRef, offset: usize) -> Result<TablePage, ReadError> {
        self.read_page(table, &PageAsk::offset(offset), None).await
    }

    /// Reads the page `ask` names, which nothing but the client deadline
    /// stops.
    #[cfg(test)]
    pub async fn load_view(&self, table: &TableRef, ask: &PageAsk) -> Result<TablePage, ReadError> {
        self.read_page(table, ask, None).await
    }

    /// Reads a page. `stop` stops it on the server, as the client deadline
    /// does; see the `cancel` module.
    #[cfg(any(test, feature = "trace"))]
    pub async fn read_page(
        &self,
        table: &TableRef,
        ask: &PageAsk,
        stop: Option<StopRequest>,
    ) -> Result<TablePage, ReadError> {
        self.read_page_by(Deadline::foreground(), table, ask, stop)
            .await
    }

    /// [`Self::read_page`], within what is left of `deadline`: a request
    /// that already spent part of its time (waiting for a prefetch it
    /// joined) keeps one deadline in all.
    pub async fn read_page_by(
        &self,
        deadline: Deadline,
        table: &TableRef,
        ask: &PageAsk,
        stop: Option<StopRequest>,
    ) -> Result<TablePage, ReadError> {
        self.read_ask_within(deadline, table, ask, stop, Budget::Foreground)
            .await
    }

    /// Reads a page nobody has asked for yet (a prefetch, P2.1b.2). Nothing
    /// can stop it: the server ends any statement that runs longer than
    /// [`SPECULATIVE_STATEMENT_TIMEOUT`], with no cancel request from us, so
    /// the session stays. That bound is per statement, not for the read as a
    /// whole (see the constant); the client deadline still applies to the
    /// whole read, as a backstop for a network that stops answering.
    pub async fn read_page_speculatively(
        &self,
        table: &TableRef,
        ask: &PageAsk,
    ) -> Result<TablePage, ReadError> {
        self.read_ask_within(
            Deadline::after(QUERY_TIMEOUT),
            table,
            ask,
            None,
            Budget::Speculative,
        )
        .await
    }

    /// Which connection this is (see `id`).
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The metadata this session last read for `table`, without touching
    /// the cache's statistics or order.
    pub fn current_meta(&self, table: &TableRef) -> Option<Arc<TableMeta>> {
        lock(&self.metadata).peek(table)
    }

    #[cfg(test)]
    async fn read_within(
        &self,
        deadline: Duration,
        table: &TableRef,
        offset: usize,
        stop: Option<StopRequest>,
    ) -> Result<TablePage, ReadError> {
        self.read_ask_within(
            Deadline::after(deadline),
            table,
            &PageAsk::offset(offset),
            stop,
            Budget::Foreground,
        )
        .await
    }

    async fn read_ask_within(
        &self,
        deadline: Deadline,
        table: &TableRef,
        ask: &PageAsk,
        stop: Option<StopRequest>,
        budget: Budget,
    ) -> Result<TablePage, ReadError> {
        #[cfg(test)]
        self.page_reads.fetch_add(1, Ordering::Relaxed);
        self.supervised(deadline, stop, budget, async |client, halt| {
            TablePage::load(client, &self.metadata, table, ask, halt, self.id, budget).await
        })
        .await
    }

    /// Loads one column's complete value from the row with exactly the key
    /// `request` names (see [`TablePage::value_request`]), in one flight.
    /// Stops and deadlines work as for a page (F1b); a request from a page
    /// another connection read is refused before anything is sent.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "P2.1d is read-only groundwork; P2.1e is the first caller"
        )
    )]
    pub async fn load_value(
        &self,
        request: &ValueRequest,
        stop: Option<StopRequest>,
    ) -> Result<ValueOutcome, ReadError> {
        if request.connection != self.id {
            return Err(ReadError {
                message: "This page was read on a connection that has since been replaced. \
                          Refresh it first."
                    .into(),
                reconnect: false,
                kind: ReadKind::Rejected,
            });
        }
        self.supervised(
            Deadline::foreground(),
            stop,
            Budget::Foreground,
            async |client, halt| read_value(client, &self.metadata, request, halt).await,
        )
        .await
    }

    /// Runs `read` on this connection's client under F1b's supervision:
    /// `stop` and `deadline` stop it on the server, and a read that ends in
    /// an unknown state retires the connection (see [`Lease`]).
    ///
    /// The read first waits for the connection, which another read (a
    /// prefetch, P2.1b.2) may hold. Nothing has been sent while it waits, so
    /// whatever ends the wait sends nothing and leaves the connection as it
    /// is: a stop ends it at once ([`ReadError::stopped_waiting`]), so does
    /// the deadline, which counts the wait, and so does dropping the read.
    /// Only once the connection is held is it checked for retirement (a read
    /// ahead may have retired it) and leased; from then on F1b's rules apply.
    async fn supervised<T>(
        &self,
        deadline: Deadline,
        stop: Option<StopRequest>,
        #[cfg_attr(not(test), expect(unused_variables, reason = "measured by the tests"))]
        budget: Budget,
        read: impl AsyncFnOnce(&Client, &AtomicBool) -> Result<T, ReadError>,
    ) -> Result<T, ReadError> {
        if self.retired.load(Ordering::Acquire) {
            return Err(Self::closed());
        }
        let mut stop = stop;
        #[cfg(test)]
        let waiting = Instant::now();
        #[cfg(test)]
        let mut deadline = deadline;
        // Negative control: the guard F1b's rules hang on, armed before the
        // wait, as it was (dropping a waiting read retired the connection).
        #[cfg(test)]
        let armed_early = self
            .faults
            .guard_while_waiting
            .load(Ordering::Relaxed)
            .then(|| WaitingGuard { connection: self });
        let client = match self.wait_for_client(&mut stop, deadline).await {
            Waited::Client(client) => client,
            Waited::Stopped => {
                #[cfg(test)]
                std::mem::forget(armed_early);
                return Err(ReadError::stopped_waiting());
            }
            Waited::TimedOut => {
                #[cfg(test)]
                std::mem::forget(armed_early);
                return Err(deadline.expired());
            }
        };
        #[cfg(test)]
        {
            std::mem::forget(armed_early);
            self.lock_waits
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((budget, waiting.elapsed()));
            if let Some(hook) = self.hooks.take(&self.hooks.after_acquire) {
                hook();
            }
            if self.faults.deadline_after_wait.load(Ordering::Relaxed) {
                deadline = Deadline::after(deadline.budget);
            }
        }
        // Checked again under the lock: a read ahead of this one may have
        // retired the connection while this one waited, and it publishes
        // that before it lets go of the lock (see `Lease`). Nothing is sent,
        // nothing is cancelled, and the connection stays retired.
        #[cfg(test)]
        let checked = !self.faults.unchecked_under_lock.load(Ordering::Relaxed);
        #[cfg(not(test))]
        let checked = true;
        if checked && self.retired.load(Ordering::Acquire) {
            return Err(Self::closed());
        }
        let mut lease = Lease {
            connection: self,
            client: Some(client),
            keep: false,
            cancel_on_drop: true,
        };
        // A stop that came as the wait ended, with the connection, ends the
        // read before anything is sent: no cancel can follow, so the session
        // is kept.
        if let Some(request) = stop.as_mut() {
            match request.try_recv() {
                Ok(()) => {
                    lease.keep = true;
                    lease.cancel_on_drop = false;
                    return Err(ReadError::halted());
                }
                Err(oneshot::error::TryRecvError::Closed) => stop = None,
                Err(oneshot::error::TryRecvError::Empty) => {}
            }
        }
        let remaining = deadline.remaining();
        if remaining.is_zero() {
            lease.keep = true;
            lease.cancel_on_drop = false;
            return Err(deadline.expired());
        }
        #[cfg(test)]
        self.executed.fetch_add(1, Ordering::Relaxed);
        let client = lease.client.as_deref().expect("leased until dropped");
        let halt = AtomicBool::new(false);
        let supervised = cancel::supervise(
            read(client, &halt),
            &halt,
            stop,
            remaining,
            cancel::SETTLE_DEADLINE,
            |dispatch| {
                // At most one cancel per read: none again if this is dropped.
                lease.cancel_on_drop = false;
                self.deliver_cancel(dispatch)
            },
        )
        .await;
        match supervised {
            Supervised::Ran(result) => {
                let closed = result.as_ref().is_err_and(|error| error.reconnect);
                // A read that ended with an answer from the server, rows or
                // error, has no statement left running. One that failed
                // because the connection closed under it (as when the
                // session is dropped before its read is) may still be
                // running on the server, which never saw the close: it keeps
                // its one teardown cancel.
                lease.cancel_on_drop = closed;
                lease.keep = !closed;
                result
            }
            Supervised::Stopped {
                cause,
                answered,
                reusable,
                undelivered,
            } => {
                let recovered = reusable && cancel::recover(client).await;
                let outcome = cancel::outcome(answered, reusable, undelivered, recovered);
                lease.keep = outcome == StopOutcome::Recovered;
                Err(ReadError::stopped(cause, outcome, deadline.budget))
            }
        }
    }

    fn closed() -> ReadError {
        ReadError::disconnected("The PostgreSQL connection has closed.")
    }

    /// Waits for the client, until a stop or the deadline, whichever comes
    /// first. The lock wins a tie; the caller then checks for a stop again.
    async fn wait_for_client(
        &self,
        stop: &mut Option<StopRequest>,
        deadline: Deadline,
    ) -> Waited<'_> {
        #[cfg(test)]
        self.lock_requests.fetch_add(1, Ordering::Release);
        #[cfg(test)]
        let (listen, timed) = (
            !self.faults.stop_after_wait.load(Ordering::Relaxed),
            !self.faults.deadline_after_wait.load(Ordering::Relaxed),
        );
        #[cfg(not(test))]
        let (listen, timed) = (true, true);
        let mut locking = pin!(self.client.lock());
        let mut timer = pin!(tokio::time::sleep(deadline.remaining()));
        std::future::poll_fn(|cx| {
            if let Poll::Ready(client) = locking.as_mut().poll(cx) {
                return Poll::Ready(Waited::Client(client));
            }
            if listen && let Some(request) = stop.as_mut() {
                match Pin::new(request).poll(cx) {
                    Poll::Ready(Ok(())) => return Poll::Ready(Waited::Stopped),
                    // Nobody can stop it any more.
                    Poll::Ready(Err(_)) => *stop = None,
                    Poll::Pending => {}
                }
            }
            if timed && timer.as_mut().poll(cx).is_ready() {
                return Poll::Ready(Waited::TimedOut);
            }
            Poll::Pending
        })
        .await
    }

    /// What this session's metadata cache has done so far.
    #[cfg(test)]
    pub fn cache_stats(&self) -> super::metadata::CacheStats {
        lock(&self.metadata).stats()
    }

    /// Sends this read's one cancel request on its own task, so that it
    /// completes (within its deadline) even if the read is dropped while it
    /// is on its way: a disconnect right after Stop must not cut it off.
    fn deliver_cancel(&self, dispatch: Arc<Dispatch>) -> impl Future<Output = Delivery> + use<> {
        #[cfg(test)]
        self.cancels.fetch_add(1, Ordering::Relaxed);
        let task = match (&self.cancel, runtime()) {
            (Some(target), Ok(runtime)) => {
                let target = target.clone();
                Some(runtime.spawn(async move { target.deliver_unless_withdrawn(&dispatch).await }))
            }
            _ => None,
        };
        async move {
            match task {
                Some(task) => task.await.unwrap_or(Delivery::Unknown),
                // No target: nothing was sent.
                None => Delivery::NotSent,
            }
        }
    }

    /// Retires the connection: no read will use it again. Published before
    /// the client lock is released (see [`Lease`]).
    fn retire(&self, cancel: bool) {
        self.retired.store(true, Ordering::Release);
        self.driver.abort();
        if cancel
            && let Some(target) = self.cancel.clone()
            && let Ok(runtime) = runtime()
        {
            #[cfg(test)]
            self.cancels.fetch_add(1, Ordering::Relaxed);
            runtime.spawn(async move {
                target.deliver().await;
            });
        }
    }
}

/// How waiting for the connection ended.
enum Waited<'a> {
    Client(MutexGuard<'a, Client>),
    /// The user stopped the read.
    Stopped,
    /// The read's deadline passed.
    TimedOut,
}

/// The client deadline of one foreground request, counted from when it was
/// made: waiting for the connection, or for a prefetch the request joined,
/// spends it as running does. After it, a stop takes at most
/// [`cancel::SETTLE_DEADLINE`] and recovery [`cancel::RECOVERY_DEADLINE`]
/// (F1b).
#[derive(Clone, Copy, Debug)]
pub(super) struct Deadline {
    at: Instant,
    /// The whole allowance, which the messages name.
    budget: Duration,
}

impl Deadline {
    pub fn after(budget: Duration) -> Self {
        Self {
            at: Instant::now() + budget,
            budget,
        }
    }

    /// A request of the user's: [`QUERY_TIMEOUT`] from now.
    pub fn foreground() -> Self {
        Self::after(QUERY_TIMEOUT)
    }

    /// What is left of it.
    pub fn remaining(self) -> Duration {
        self.at.saturating_duration_since(Instant::now())
    }

    /// It passed before anything was sent: nothing to cancel, and the
    /// session is kept.
    pub fn expired(self) -> ReadError {
        ReadError::stopped(StopCause::Deadline, StopOutcome::Recovered, self.budget)
    }
}

/// A read's hold on the connection, taken only once the client lock is held
/// and the connection is known not to be retired. It retires the connection
/// unless the read ended in a known state: dropping a query future can leave
/// an outstanding request on the wire, so the transport must not take
/// another. A read dropped mid-statement (a disconnect, eviction or
/// teardown) also gets one bounded cancel request, sent in the background,
/// so the statement does not run on to the server's timeout. It holds only
/// the cancel target, not the pane.
///
/// Retirement is published before the lock is released, explicitly in
/// `drop`: a read waiting for the lock sees it as soon as it holds the lock,
/// and never runs on a retired connection. A read still waiting holds no
/// lease, so dropping it retires nothing and cancels nothing: a cancel
/// would reach whichever statement holds the connection, another read's.
struct Lease<'a> {
    connection: &'a ReadConnection,
    /// Always `Some` until dropped.
    client: Option<MutexGuard<'a, Client>>,
    keep: bool,
    cancel_on_drop: bool,
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let connection = self.connection;
        #[cfg(test)]
        let late = connection
            .faults
            .release_before_retiring
            .load(Ordering::Relaxed);
        #[cfg(not(test))]
        let late = false;
        if !self.keep && !late {
            connection.retire(self.cancel_on_drop);
        }
        drop(self.client.take());
        #[cfg(test)]
        if !self.keep
            && let Some(hook) = connection.hooks.take(&connection.hooks.after_release)
        {
            hook();
        }
        if !self.keep && late {
            connection.retire(self.cancel_on_drop);
        }
    }
}

/// Negative control (tests only): what dropping a read that waits for the
/// connection did before the lease, when its guard was armed first.
#[cfg(test)]
struct WaitingGuard<'a> {
    connection: &'a ReadConnection,
}

#[cfg(test)]
impl Drop for WaitingGuard<'_> {
    fn drop(&mut self) {
        self.connection.retire(true);
    }
}

/// Safeguards of the connection's queue, switched off one at a time by the
/// negative controls to show the tests would catch their absence.
#[cfg(test)]
#[derive(Default)]
pub(super) struct LeaseFaults {
    /// Arm the retiring guard before waiting for the connection.
    pub guard_while_waiting: AtomicBool,
    /// Skip the retirement check under the lock.
    pub unchecked_under_lock: AtomicBool,
    /// Release the lock before publishing retirement.
    pub release_before_retiring: AtomicBool,
    /// Hear a stop only once the connection is held.
    pub stop_after_wait: AtomicBool,
    /// Start the deadline only once the connection is held.
    pub deadline_after_wait: AtomicBool,
}

/// One-shot test hooks at the points where reads hand the connection over.
#[cfg(test)]
#[derive(Default)]
pub(super) struct LeaseHooks {
    /// Runs once, on the read that next acquires the client lock, before it
    /// checks for retirement.
    pub after_acquire: std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Runs once, in the next lease that retires, right after it releases
    /// the lock.
    pub after_release: std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

#[cfg(test)]
impl LeaseHooks {
    fn take(
        &self,
        hook: &std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>>,
    ) -> Option<Box<dyn FnOnce() + Send>> {
        let _ = self;
        hook.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
}

/// An independent connection that watches sessions through
/// `pg_stat_activity`, for the cancellation checks. Never used by the app.
#[cfg(any(test, feature = "trace"))]
pub(crate) mod observe {
    use super::*;

    /// What a backend is doing, as `pg_stat_activity` reports it.
    #[derive(Debug)]
    pub struct Activity {
        pub state: Option<String>,
        pub wait_event_type: Option<String>,
        pub query: String,
        /// Inside a transaction: one is open or aborted, or holds a
        /// transaction id.
        pub in_transaction: bool,
    }

    impl Activity {
        /// Running a statement that mentions `table`.
        pub fn running(&self, table: &str) -> bool {
            self.state.as_deref() == Some("active") && self.query.contains(table)
        }

        /// Waiting for nothing, with no transaction open.
        pub fn idle(&self) -> bool {
            self.state.as_deref() == Some("idle") && !self.in_transaction
        }
    }

    /// Connects as `rustbase_observer`, over the fixture's verified TLS.
    pub async fn connect(
        port: u16,
        ca: &Path,
        password: &[u8],
        database: &str,
    ) -> Result<Client, String> {
        connect_as("rustbase_observer", port, ca, password, database).await
    }

    /// Connects as fixture role `user`, over the fixture's verified TLS.
    pub async fn connect_as(
        user: &str,
        port: u16,
        ca: &Path,
        password: &[u8],
        database: &str,
    ) -> Result<Client, String> {
        let endpoint = Endpoint {
            host: "localhost".into(),
            port,
            database: database.into(),
            user: user.into(),
            ca_file: Some(ca.into()),
        };
        let tls = tls_connector(Some(ca))?;
        let config = client_config(&endpoint, password);
        let (client, connection, _) = connect_each_address(&config, &endpoint, tls)
            .await
            .map_err(|(err, _)| err.to_string())?;
        tokio::spawn(async move {
            let _ = connection.await;
        });
        Ok(client)
    }

    /// Backend `pid`, or `None` once it has gone. Each call is a fresh
    /// snapshot: statistics are cached only within a transaction.
    #[cfg(test)]
    pub async fn backend(observer: &Client, pid: i32) -> Result<Option<Activity>, String> {
        let row = observer
            .query_opt(
                "SELECT state, wait_event_type, coalesce(query, ''),
                        xact_start IS NOT NULL OR backend_xid IS NOT NULL
                        OR coalesce(state, '') LIKE 'idle in transaction%'
                 FROM pg_stat_activity WHERE pid = $1",
                &[&pid],
            )
            .await
            .map_err(|err| err.to_string())?;
        Ok(row.map(|row| Activity {
            state: row.get(0),
            wait_event_type: row.get(1),
            query: row.get(2),
            in_transaction: row.get(3),
        }))
    }

    /// The backends of `user` in `database`, other than the observer's own.
    #[cfg(feature = "trace")]
    pub async fn backends_of(
        observer: &Client,
        user: &str,
        database: &str,
    ) -> Result<Vec<(i32, Activity)>, String> {
        let rows = observer
            .query(
                "SELECT pid, state, wait_event_type, coalesce(query, ''),
                        xact_start IS NOT NULL OR backend_xid IS NOT NULL
                        OR coalesce(state, '') LIKE 'idle in transaction%'
                 FROM pg_stat_activity
                 WHERE usename = $1 AND datname = $2 AND pid <> pg_backend_pid()",
                &[&user, &database],
            )
            .await
            .map_err(|err| err.to_string())?;
        Ok(rows
            .into_iter()
            .map(|row| {
                (
                    row.get(0),
                    Activity {
                        state: row.get(1),
                        wait_event_type: row.get(2),
                        query: row.get(3),
                        in_transaction: row.get(4),
                    },
                )
            })
            .collect())
    }
}

async fn discover_catalog(
    client: &mut Client,
) -> Result<(String, Vec<TableRef>, bool), ConnectError> {
    client
        .batch_execute(&format!(
            "SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY;
             SET search_path TO pg_catalog;
             SET DateStyle TO ISO, YMD;
             SET statement_timeout TO '{}s';",
            STATEMENT_TIMEOUT.as_secs()
        ))
        .await
        .map_err(|err| catalog_error("Could not set up the read-only session", err))?;
    let transaction = client
        .build_transaction()
        .read_only(true)
        .start()
        .await
        .map_err(|err| catalog_error("Could not start a read-only transaction", err))?;
    let settings = transaction
        .query_one(
            "SELECT current_user::text, current_setting('transaction_read_only')",
            &[],
        )
        .await
        .map_err(|err| catalog_error("Could not verify the read-only session", err))?;
    let role = settings.get(0);
    if settings.get::<_, &str>(1) != "on" {
        return Err(ConnectError::new(
            ConnectKind::Config,
            ConnectReason::ServerRejected,
            "PostgreSQL did not confirm read-only mode.",
        ));
    }

    let limit = (MAX_TABLES + 1) as i64;
    let rows = transaction
        .query(TABLES_SQL, &[&limit])
        .await
        .map_err(|err| catalog_error("Could not list tables", err))?;
    let catalog_truncated = rows.len() > MAX_TABLES;
    let tables = rows
        .into_iter()
        .take(MAX_TABLES)
        .map(|row| TableRef {
            oid: row.get(0),
            schema: row.get(1),
            name: row.get(2),
        })
        .collect();
    transaction
        .commit()
        .await
        .map_err(|err| catalog_error("Could not finish reading the table catalog", err))?;
    Ok((role, tables, catalog_truncated))
}

fn tls_connector(ca_file: Option<&Path>) -> Result<MakeTlsConnector, String> {
    let mut builder = TlsConnector::builder();
    if let Some(path) = ca_file {
        const MAX_PEM_BYTES: u64 = 128 * 1024;
        let regular_file = std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file());
        if !regular_file {
            return Err("The TLS CA path must point to a readable PEM certificate.".into());
        }
        let mut pem = Vec::new();
        File::open(path)
            .and_then(|file| file.take(MAX_PEM_BYTES + 1).read_to_end(&mut pem))
            .map_err(|_| "Could not read the TLS CA certificate.".to_string())?;
        if pem.len() as u64 > MAX_PEM_BYTES {
            return Err("The TLS CA certificate exceeds 128 KiB.".into());
        }
        let ca = Certificate::from_pem(&pem)
            .map_err(|_| "The TLS CA file must contain a PEM certificate.".to_string())?;
        builder.add_root_certificate(ca);
    }
    builder
        .build()
        .map(MakeTlsConnector::new)
        .map_err(|_| "Could not initialize verified TLS.".into())
}

fn client_config(endpoint: &Endpoint, password: &[u8]) -> Config {
    let mut config = Config::new();
    config
        .host(&endpoint.host)
        .port(endpoint.port)
        .dbname(&endpoint.database)
        .user(&endpoint.user)
        .application_name("RustBase")
        .ssl_mode(SslMode::Require)
        .connect_timeout(CONNECT_TIMEOUT);
    if !password.is_empty() {
        config.password(password);
    }
    config
}

type ConnectedSocket = tokio_postgres::Connection<
    tokio_postgres::Socket,
    postgres_native_tls::TlsStream<tokio_postgres::Socket>,
>;

/// Tries each address the host resolves to, one at a time, and stops at the
/// first one that answers. tokio-postgres would try them all and report the
/// last failure, so a server that rejected the login on `127.0.0.1` would be
/// reported as "connection refused" from `::1`.
async fn connect_each_address(
    config: &Config,
    endpoint: &Endpoint,
    tls: MakeTlsConnector,
) -> Result<(Client, ConnectedSocket, Option<IpAddr>), (tokio_postgres::Error, bool)> {
    let addresses: Vec<IpAddr> = match endpoint.host.parse::<IpAddr>() {
        Ok(ip) => vec![ip],
        Err(_) => tokio::net::lookup_host((endpoint.host.as_str(), endpoint.port))
            .await
            .map(|found| found.map(|address| address.ip()).collect())
            .unwrap_or_default(),
    };
    if addresses.is_empty() {
        // Let tokio-postgres produce its own resolution error. The second
        // value says the name did not resolve, which its error cannot say.
        return config
            .connect(tls)
            .await
            .map(|(client, socket)| (client, socket, None))
            .map_err(|err| (err, true));
    }
    connect_addresses(config, tls, &addresses)
        .await
        .map(|(client, socket, ip)| (client, socket, Some(ip)))
        .map_err(|err| (err, false))
}

/// Tries `addresses` in order; see [`connect_each_address`].
async fn connect_addresses(
    config: &Config,
    tls: MakeTlsConnector,
    addresses: &[IpAddr],
) -> Result<(Client, ConnectedSocket, IpAddr), tokio_postgres::Error> {
    let mut first_error = None;
    for &ip in addresses {
        let mut config = config.clone();
        config.hostaddr(ip);
        match config.connect(tls.clone()).await {
            Ok((client, socket)) => return Ok((client, socket, ip)),
            // Only a failed socket is worth another address. Anything else
            // means the server answered or the request itself was wrong.
            Err(err) if is_unreachable(&err) => {
                first_error.get_or_insert(err);
            }
            Err(err) => return Err(err),
        }
    }
    Err(first_error.expect("at least one address was tried"))
}

/// The kind of the first I/O error in the source chain, if there is one.
fn io_kind(err: &tokio_postgres::Error) -> Option<std::io::ErrorKind> {
    let mut source = std::error::Error::source(err);
    while let Some(cause) = source {
        if let Some(io) = cause.downcast_ref::<std::io::Error>() {
            return Some(io.kind());
        }
        source = cause.source();
    }
    None
}

fn connect_error(
    err: tokio_postgres::Error,
    password_empty: bool,
    unresolved: bool,
) -> ConnectError {
    use ConnectReason::*;
    use tokio_postgres::error::SqlState;
    // Without a SQLSTATE, an I/O source or a closed socket, the failure is in
    // TLS or the protocol. With no password given, the likeliest cause is that
    // the server wants one. Everything else needs the user to look.
    let structural = structural_kind(&err);
    let kind = structural.unwrap_or(if password_empty {
        ConnectKind::Auth
    } else {
        ConnectKind::Config
    });
    let (reason, message): (ConnectReason, String) = match err.code() {
        Some(&SqlState::INVALID_PASSWORD) => (
            PasswordRejected,
            "PostgreSQL rejected the login. Check the user and password.".into(),
        ),
        Some(&SqlState::INVALID_AUTHORIZATION_SPECIFICATION) => (
            AccessDenied,
            "PostgreSQL refused this user. The role may not exist, or the server's access \
             rules may not allow this user, database or address."
                .into(),
        ),
        Some(&SqlState::INVALID_CATALOG_NAME) => (
            UnknownDatabase,
            "PostgreSQL could not find that database.".into(),
        ),
        Some(_) => (
            if kind == ConnectKind::Network {
                ServerUnavailable
            } else {
                ServerRejected
            },
            query_error("PostgreSQL rejected the connection", err),
        ),
        None if unresolved => (
            BadAddress,
            "Could not find that host. Check the address.".into(),
        ),
        None if structural.is_some() => match io_kind(&err) {
            Some(std::io::ErrorKind::TimedOut) => (
                TimedOut,
                "The PostgreSQL server did not answer in time.".into(),
            ),
            _ => (
                Unreachable,
                "Could not reach PostgreSQL. Check the address and your network.".into(),
            ),
        },
        None if kind == ConnectKind::Auth => (
            PasswordNeeded,
            "PostgreSQL needs a password. Enter it to connect.".into(),
        ),
        None => (
            Tls,
            "Could not connect over verified TLS. Check the address, certificate and hostname."
                .into(),
        ),
    };
    ConnectError::new(kind, reason, message)
}

/// An error while reading the catalog on a new connection.
fn catalog_error(action: &str, err: tokio_postgres::Error) -> ConnectError {
    let kind = structural_kind(&err).unwrap_or(ConnectKind::Config);
    let reason = if kind == ConnectKind::Network {
        ConnectReason::ServerUnavailable
    } else {
        ConnectReason::ServerRejected
    };
    ConnectError::new(kind, reason, query_error(action, err))
}

fn query_error(action: &str, err: tokio_postgres::Error) -> String {
    match err.code() {
        Some(code) => format!("{action} (SQLSTATE {}).", code.code()),
        None => format!("{action}. The PostgreSQL connection may have closed."),
    }
}

pub(super) struct TablePage {
    /// The columns, shared with the session's metadata cache.
    meta: Arc<TableMeta>,
    rows: Vec<Vec<Cell>>,
    /// Each row's complete key and version, when the table's rows can be
    /// identified; kept apart from the previews in `rows`.
    keys: Option<PageKeys>,
    /// The `ReadConnection` that read the page.
    connection: u64,
    pub offset: usize,
    pub limit: usize,
    pub has_more: bool,
    pub ordered: bool,
    pub preview_limit_reached: bool,
    /// What a keyset read found beside its rows; `None` for an OFFSET page.
    pub keyset: Option<KeysetPage>,
    /// Why the read did not follow its request as asked.
    pub reset: Option<Reset>,
    /// The view the page was read for: its filter and ordering. A reset
    /// changes where a read starts, never which view it reads.
    pub view: ViewRequest,
    /// When the read started on the connection, before its first statement:
    /// the server's snapshot is no older. The page cache (P2.1b.2) counts a
    /// page's age from here.
    pub read_at: Instant,
    /// Whether `offset` is the first row's place in the table, so rows can
    /// be numbered. A keyset page's place is known only when the reader
    /// came from the first page (see `browser::paging`).
    numbered: bool,
    /// How long turning the server's rows into cells took, after the last
    /// response arrived. Measured for the latency harness only.
    #[cfg(all(test, feature = "trace"))]
    pub decode_time: Duration,
    /// Flights the read took: groups of requests sent together, each
    /// waiting for one round trip. Counted for the round-trip checks.
    #[cfg(test)]
    pub flights: u8,
}

/// Starts every read's transaction.
const BEGIN: &str = "START TRANSACTION READ ONLY";

/// How long the server may run each statement of a speculative read (a
/// prefetch, P2.1b.2) before it cancels the statement itself. A statement
/// the server times out ends with 57014 and no cancel request from us, so
/// F1b keeps the session (architecture P2.R, point 4): a prefetch never
/// costs the user their connection.
///
/// It is PostgreSQL's `statement_timeout`, so it bounds each statement, not
/// the read: since PostgreSQL 13 every statement of a multi-statement
/// message gets its own timer, a read sends several (the rows transaction,
/// the column check, a metadata read on a miss, one more read if the table
/// changed), and time spent on the network or between statements is not
/// counted. Nothing on the server bounds the whole read; the client
/// deadline does (`read_page_speculatively`).
pub(super) const SPECULATIVE_STATEMENT_TIMEOUT: Duration = Duration::from_millis(250);

/// The setting that applies it, inside the read's own transaction.
fn speculative_timeout_setting() -> String {
    format!(
        "SET LOCAL statement_timeout = '{}ms'",
        SPECULATIVE_STATEMENT_TIMEOUT.as_millis()
    )
}

/// Who a read is for, which decides what it may cost.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Budget {
    /// The user asked for it: the session's own statement timeout, the
    /// client deadline, and Stop.
    #[default]
    Foreground,
    /// Nobody asked yet (a prefetch): the server times each statement out
    /// after [`SPECULATIVE_STATEMENT_TIMEOUT`], so it is never cancelled by
    /// the client.
    Speculative,
}

impl Budget {
    /// The start of every transaction the read sends.
    fn begin(self) -> String {
        match self {
            Self::Foreground => BEGIN.to_owned(),
            Self::Speculative => format!("{BEGIN}; {}", speculative_timeout_setting()),
        }
    }
}

/// `statements`, run in one read-only transaction by [`run_read_only`].
///
/// They go in the same simple query message as [`BEGIN`], never in a message
/// of their own: when a statement of a simple query fails, the server skips
/// the rest of that message, but it runs every later message. A START that
/// fails (a cancel or a timeout that lands on it, a pooler's error) must not
/// leave a pipelined row query to run on its own, outside any transaction,
/// as the session's default allows: through a transaction pooler that
/// default is read-write.
#[cfg(test)]
fn read_only(statements: &str) -> String {
    read_only_within(Budget::Foreground, statements)
}

/// [`read_only`], under `budget`.
fn read_only_within(budget: Budget, statements: &str) -> String {
    format!("{}; {statements}", budget.begin())
}

/// [`read_only`], for statements that read values: the transaction pins
/// how values are written first ([`PINNED_SETTINGS`], D9), so their text
/// does not depend on the session's settings.
fn read_values(budget: Budget, statements: &str) -> String {
    format!("{}; {PINNED_SETTINGS}; {statements}", budget.begin())
}

/// The statements a [`read_values`] batch runs before its own.
const VALUES_PREAMBLE: usize = 1 + PINNED_STATEMENTS;

/// Sends `batch`, from [`read_only`] or [`read_values`], and its COMMIT
/// together, and returns the rows of each statement after the BEGIN and
/// any pinned settings. If any statement fails, the
/// server skips the rest of the batch, and the COMMIT ends the transaction
/// instead of committing it. Text results: the row query's columns are text
/// already, and the catalog's are read as text (see `metadata`).
async fn run_read_only(
    client: &Client,
    batch: &str,
) -> Result<Vec<Vec<SimpleQueryRow>>, tokio_postgres::Error> {
    let rest = batch
        .strip_prefix(BEGIN)
        .and_then(|rest| rest.strip_prefix("; "))
        .unwrap_or_default();
    let (timed, rest) = match rest
        .strip_prefix(speculative_timeout_setting().as_str())
        .and_then(|rest| rest.strip_prefix("; "))
    {
        Some(rest) => (1, rest),
        None => (0, rest),
    };
    let pinned = rest.starts_with(PINNED_SETTINGS);
    let preamble = timed + if pinned { VALUES_PREAMBLE } else { 1 };
    let (answer, commit) = join(client.simple_query(batch), client.batch_execute("COMMIT")).await;
    let mut statements = statements_of(answer?);
    commit?;
    // The BEGIN's, and the settings', before the first statement.
    statements.drain(..preamble.min(statements.len()));
    Ok(statements)
}

/// Splits a simple query's answer into each statement's rows.
fn statements_of(answer: Vec<SimpleQueryMessage>) -> Vec<Vec<SimpleQueryRow>> {
    let mut statements = vec![Vec::new()];
    for message in answer {
        match message {
            SimpleQueryMessage::Row(row) => statements.last_mut().expect("never empty").push(row),
            SimpleQueryMessage::CommandComplete(_) => statements.push(Vec::new()),
            _ => {}
        }
    }
    statements.pop();
    statements
}

/// The answers to one flight of a page read; see [`read_flight`].
struct Flight {
    /// The rows, then the name the table's oid has (see [`same_table`]).
    rows: Result<(Vec<SimpleQueryRow>, Vec<SimpleQueryRow>), tokio_postgres::Error>,
    columns: Result<Vec<SimpleQueryRow>, tokio_postgres::Error>,
}

/// The batch that reads a page's rows: the rows, then the name the table's
/// oid has, in one read-only transaction (see [`read_only`]).
fn rows_batch(budget: Budget, meta: &TableMeta, oid: u32, fetch: usize, offset: usize) -> String {
    read_values(
        budget,
        &format!("{}; {}", meta.select(fetch, offset), table_name_sql(oid)),
    )
}

/// Sends a page read's two transactions together and waits for all their
/// answers: one round trip, however many statements (tokio-postgres writes
/// a request when its future is first polled, and [`join`] polls them in
/// order).
///
/// 1. `rows`, from [`rows_batch`], and its COMMIT. The name check runs while
///    the row statement's lock on the table it read is held, so that table
///    can be neither renamed nor dropped in between, and the oid checked
///    has the name now only if it is the table read.
/// 2. `columns`, the column metadata, and its COMMIT: a transaction of its
///    own, so it is read even when the rows failed, and after them, so it
///    sees any schema change that committed before the rows statement took
///    its lock.
async fn read_flight(client: &Client, rows: &str, columns: &str) -> Flight {
    let (rows, columns) = join(run_read_only(client, rows), run_read_only(client, columns)).await;
    let rows = rows.map(|mut statements| {
        let table = statements.pop().unwrap_or_default();
        (statements.pop().unwrap_or_default(), table)
    });
    let columns = columns.map(|mut statements| statements.pop().unwrap_or_default());
    Flight { rows, columns }
}

/// Reads table `oid`'s column metadata in one flight.
#[cfg(test)]
async fn read_columns(
    client: &Client,
    oid: u32,
) -> Result<Vec<SimpleQueryRow>, tokio_postgres::Error> {
    read_columns_within(client, Budget::Foreground, oid).await
}

/// [`read_columns`], under `budget`.
async fn read_columns_within(
    client: &Client,
    budget: Budget,
    oid: u32,
) -> Result<Vec<SimpleQueryRow>, tokio_postgres::Error> {
    let mut statements =
        run_read_only(client, &read_only_within(budget, &columns_sql(oid))).await?;
    Ok(statements.pop().unwrap_or_default())
}

/// Polls two futures until both have finished, polling each in order on
/// every wake, so `a`, and every future inside it, is first polled before
/// `b`. Nested, it keeps any number in order. (Tokio's `join!` needs its
/// `macros` feature, which this crate does not build.)
async fn join<A: Future, B: Future>(a: A, b: B) -> (A::Output, B::Output) {
    fn step<F: Future>(future: Pin<&mut F>, out: &mut Option<F::Output>, cx: &mut Context) -> bool {
        if out.is_none()
            && let Poll::Ready(value) = future.poll(cx)
        {
            *out = Some(value);
        }
        out.is_some()
    }
    let (mut a, mut b) = (pin!(a), pin!(b));
    let (mut out_a, mut out_b) = (None, None);
    poll_fn(|cx| {
        // `&`, not `&&`: both are polled on every wake.
        let done = step(a.as_mut(), &mut out_a, cx) & step(b.as_mut(), &mut out_b, cx);
        if done { Poll::Ready(()) } else { Poll::Pending }
    })
    .await;
    let finished = "both futures have finished";
    (out_a.expect(finished), out_b.expect(finished))
}

fn lock(cache: &std::sync::Mutex<MetadataCache>) -> std::sync::MutexGuard<'_, MetadataCache> {
    // The cache holds no invariant a panic could break halfway.
    cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl TablePage {
    /// A small page that never touched a server, for the shell fixture.
    #[cfg(feature = "trace")]
    pub(super) fn synthetic() -> Self {
        Self {
            meta: Arc::new(TableMeta::synthetic()),
            rows: (1..=3).map(|n| vec![Cell::Text(n.to_string())]).collect(),
            keys: None,
            connection: 0,
            offset: 0,
            limit: 100,
            has_more: false,
            ordered: true,
            preview_limit_reached: false,
            keyset: None,
            reset: None,
            view: ViewRequest::default(),
            read_at: Instant::now(),
            numbered: true,
            #[cfg(test)]
            decode_time: Duration::ZERO,
            #[cfg(test)]
            flights: 0,
        }
    }

    /// Reads one page: one flight when the session has the table's
    /// metadata, two when it must read it first, and one more if the flight
    /// finds the metadata changed (see `metadata`). A keyset read that finds
    /// nothing in its direction takes one more, from that end of the table
    /// (see [`Self::load_keyset`]). Checks `halt` before each flight, so a
    /// stopped read sends nothing more. Each flight ends its own
    /// transaction; a read dropped mid-flight retires the connection
    /// (`Lease`).
    async fn load(
        client: &Client,
        cache: &std::sync::Mutex<MetadataCache>,
        table: &TableRef,
        ask: &PageAsk,
        halt: &AtomicBool,
        connection: u64,
        budget: Budget,
    ) -> Result<Self, ReadError> {
        let halted = || {
            if halt.load(Ordering::Acquire) {
                Err(ReadError::halted())
            } else {
                Ok(())
            }
        };
        halted()?;
        let read_at = Instant::now();
        let mut flights = 0u8;
        let cached = lock(cache).get(table);
        let mut meta = match cached {
            Some(meta) => meta,
            None => {
                flights += 1;
                let columns = read_columns_within(client, budget, table.oid)
                    .await
                    .map_err(|err| ReadError::postgres("Could not list columns", err))?;
                Arc::new(TableMeta::new(table, &columns)?)
            }
        };
        if let Target::Offset(offset) = ask.target {
            // Never clamped: a position past the preview is refused. In a
            // view keyset can page, so is any position (`Plan::decide`).
            if offset >= MAX_PREVIEW_ROWS {
                return Err(ReadError::position_refused());
            }
        }
        let mut reset = None;
        let mut plan = Plan::decide(connection, &meta, ask, &mut reset)?;
        let mut reread = false;
        // A keyset read that found nothing in its direction reads once more,
        // from that end; never twice.
        let mut followed = false;
        loop {
            halted()?;
            flights = flights.saturating_add(1);
            let (rows, size_column) = match &plan {
                Plan::Offset {
                    offset: asked,
                    view,
                } => {
                    // Below the preview limit: checked above, and a fallback
                    // reads from 0. A view's order is stable only with the
                    // key (`Selection::offset_order`).
                    let ordered = view.as_ref().map_or(meta.ordered, |view| view.ordered);
                    let offset = if ordered { *asked } else { 0 };
                    let page_rows = meta.limit.min(MAX_PREVIEW_ROWS - offset);
                    let columns = read_only_within(budget, &columns_sql(table.oid));
                    let flight = match view {
                        None => {
                            read_flight(
                                client,
                                &rows_batch(budget, &meta, table.oid, page_rows + 1, offset),
                                &columns,
                            )
                            .await
                        }
                        // The filter's values are parameters: bound inside the
                        // transaction through a cursor, as keyset reads bind
                        // theirs.
                        Some(view) => {
                            let params: Vec<_> = view
                                .filter
                                .as_ref()
                                .map(|filter| filter.params().collect())
                                .unwrap_or_default();
                            keyset_flight(
                                client,
                                budget,
                                &meta.view_select(
                                    view.filter.as_ref().map(|filter| filter.sql.as_str()),
                                    view.order.as_deref(),
                                    page_rows + 1,
                                    offset,
                                ),
                                &params,
                                &format!(
                                    "FETCH ALL FROM {PAGE_CURSOR}; {}",
                                    table_name_sql(table.oid)
                                ),
                                &columns,
                            )
                            .await
                        }
                    };
                    let filtered = view
                        .as_ref()
                        .is_some_and(|view| view.filter.as_ref().is_some_and(|f| f.len() > 0));
                    match checked(flight, &meta, table, cache, filtered)? {
                        Checked::Rows(rows) => {
                            lock(cache).insert(table.oid, meta.clone());
                            let mut page = Self::offset_page(
                                meta, &rows, offset, page_rows, ordered, connection, reset, flights,
                            );
                            page.read_at = read_at;
                            page.view = ask.view.clone();
                            return Ok(page);
                        }
                        Checked::Changed(changed) => {
                            if reread {
                                return Err(ReadError::columns_changed());
                            }
                            meta = changed;
                            reread = true;
                            // Decided again from the request, under the new
                            // metadata: a table that gained a key since it
                            // was cached pages by keyset now.
                            reset = None;
                            plan = Plan::decide(connection, &meta, ask, &mut reset)?;
                            continue;
                        }
                    }
                }
                Plan::Keyset { view, seek } => {
                    let page_rows = ask.page_rows().unwrap_or(meta.limit);
                    let query = keyset::page_query(view, seek);
                    let (declare, size_column) = meta.keyset_select(
                        &view.sort_columns(),
                        &query.branches,
                        &query.order,
                        page_rows + 1,
                        query.skip,
                    );
                    let flight = keyset_flight(
                        client,
                        budget,
                        &declare,
                        &query.params(),
                        &format!(
                            "FETCH ALL FROM {PAGE_CURSOR}; {}",
                            table_name_sql(table.oid)
                        ),
                        &read_only_within(budget, &columns_sql(table.oid)),
                    )
                    .await;
                    let filtered = view.filter().is_some_and(|filter| filter.len() > 0);
                    match checked(flight, &meta, table, cache, filtered)? {
                        Checked::Rows(rows) => (rows, size_column),
                        Checked::Changed(changed) => {
                            if reread {
                                return Err(ReadError::columns_changed());
                            }
                            meta = changed;
                            reread = true;
                            // Decided again under the new metadata: a cursor
                            // read under other metadata is not accepted, so
                            // the view starts again (`ViewSpec::accepts`).
                            reset = None;
                            plan = Plan::decide(connection, &meta, ask, &mut reset)?;
                            continue;
                        }
                    }
                }
            };
            let Plan::Keyset { view, seek } = &plan else {
                unreachable!("an OFFSET read returns above");
            };
            let page_rows = ask.page_rows().unwrap_or(meta.limit);
            let backward = seek.backward();
            let more = rows.len() > page_rows;
            // Nothing in the read's direction, though it did not start from
            // an end: the rows that way were deleted. Show the page at that
            // end instead of an empty one. A backward read that reaches the
            // start with less than a page shows just those rows: the rows
            // after them are the page the reader came from, and showing
            // them again would repeat rows.
            let restart = match seek {
                Seek::After(_) | Seek::AtOrAfter(_) | Seek::AfterSkipping(..)
                    if rows.is_empty() =>
                {
                    Some(Seek::Last)
                }
                Seek::Before(_) | Seek::AtOrBefore(_) | Seek::BeforeSkipping(..)
                    if rows.is_empty() =>
                {
                    Some(Seek::First)
                }
                _ => None,
            };
            if let Some(restart) = restart
                && !followed
            {
                followed = true;
                plan = Plan::Keyset {
                    view: view.clone(),
                    seek: restart,
                };
                continue;
            }
            lock(cache).insert(table.oid, meta.clone());
            let mut page: Vec<&SimpleQueryRow> = rows.iter().take(page_rows).collect();
            if backward {
                page.reverse();
            }
            let (before, after) = if backward {
                (more, !matches!(seek, Seek::Last))
            } else {
                (!matches!(seek, Seek::First), more)
            };
            let cursor = |row: &&SimpleQueryRow| view.cursor(row, size_column);
            let first = page.first().map(cursor);
            let last = page.last().map(cursor);
            // The nearest cursor to each end. Usually the end row's own; a
            // row whose sort values are over 8 KiB has none, and the search
            // goes inward (bounded by the page).
            let anchor = |index: usize, made: &Option<Result<_, _>>| {
                made.as_ref()
                    .and_then(|made: &Result<_, _>| made.as_ref().ok())
                    .map(|cursor: &keyset::Cursor| (index, cursor.clone()))
            };
            let last_index = page.len().saturating_sub(1);
            let front = anchor(0, &first).or_else(|| {
                page.iter()
                    .enumerate()
                    .skip(1)
                    .find_map(|(index, row)| cursor(row).ok().map(|made| (index, made)))
            });
            let back = anchor(last_index, &last).or_else(|| {
                page.iter()
                    .enumerate()
                    .rev()
                    .skip(1)
                    .find_map(|(index, row)| cursor(row).ok().map(|made| (index, made)))
            });
            let keyset = KeysetPage {
                landed: seek.landed(),
                before,
                after,
                #[cfg(test)]
                first,
                #[cfg(test)]
                last,
                front,
                back,
            };
            #[cfg(all(test, feature = "trace"))]
            let decoding = std::time::Instant::now();
            let (cells, keys) = decode(&meta, &page);
            return Ok(Self {
                limit: page_rows,
                meta,
                rows: cells,
                keys,
                connection,
                offset: 0,
                has_more: after,
                ordered: true,
                preview_limit_reached: false,
                keyset: Some(keyset),
                reset,
                view: ask.view.clone(),
                read_at,
                numbered: true,
                #[cfg(all(test, feature = "trace"))]
                decode_time: decoding.elapsed(),
                #[cfg(test)]
                flights,
            });
        }
    }

    /// An OFFSET page from `result`, the rows of a read of `page_rows` + 1
    /// rows from `offset`.
    #[cfg_attr(
        not(test),
        expect(unused_variables, reason = "flights are counted for tests")
    )]
    #[expect(clippy::too_many_arguments, reason = "one page's facts, passed once")]
    fn offset_page(
        meta: Arc<TableMeta>,
        result: &[SimpleQueryRow],
        offset: usize,
        page_rows: usize,
        ordered: bool,
        connection: u64,
        reset: Option<Reset>,
        flights: u8,
    ) -> Self {
        #[cfg(all(test, feature = "trace"))]
        let decoding = std::time::Instant::now();
        let more_rows = ordered && result.len() > page_rows;
        let preview_limit_reached = more_rows && offset + page_rows == MAX_PREVIEW_ROWS;
        let has_more = more_rows && !preview_limit_reached;
        let page: Vec<&SimpleQueryRow> = result.iter().take(page_rows).collect();
        let (rows, keys) = decode(&meta, &page);
        Self {
            limit: meta.limit,
            meta,
            rows,
            keys,
            connection,
            offset,
            has_more,
            ordered,
            preview_limit_reached,
            keyset: None,
            reset,
            view: ViewRequest::default(),
            read_at: Instant::now(),
            numbered: true,
            #[cfg(all(test, feature = "trace"))]
            decode_time: decoding.elapsed(),
            #[cfg(test)]
            flights,
        }
    }
}

/// What a flight's answers say: rows read under metadata that still holds,
/// or the table's new metadata, under which the rows mean nothing.
enum Checked {
    Rows(Vec<SimpleQueryRow>),
    Changed(Arc<TableMeta>),
}

/// Checks a flight's rows against the metadata the query was built from
/// and the table it named (see `TablePage::load`).
///
/// `filtered`: the read bound a filter's values. A data exception (SQLSTATE
/// class 22) or a check violation on its rows then means the server could
/// not read a value as its column's type: refused as an invalid view, by
/// SQLSTATE only, so the value never reaches a message, and nothing cached
/// is dropped (the table did not change).
fn checked(
    flight: Flight,
    meta: &TableMeta,
    table: &TableRef,
    cache: &std::sync::Mutex<MetadataCache>,
    filtered: bool,
) -> Result<Checked, ReadError> {
    let fail = |error: ReadError| {
        lock(cache).invalidate(table.oid);
        Err(error)
    };
    let Flight { rows, columns } = flight;
    // Without the columns the rows cannot be checked. The rows' own error,
    // if they failed too, says more.
    let (columns, rows) = match (columns, rows) {
        (Ok(columns), rows) => (columns, rows),
        (Err(_), Err(err)) => return fail(ReadError::postgres("Could not load rows", err)),
        (Err(err), Ok(_)) => return fail(ReadError::postgres("Could not list columns", err)),
    };
    // Rows from whatever table has the name now, not the one the metadata
    // is for: never shown, whatever its columns.
    if let Ok((_, name)) = &rows
        && !same_table(name, table)
    {
        lock(cache).invalidate(table.oid);
        return Err(ReadError {
            message: "This table was renamed, moved or replaced after the table list was read. \
                      Reconnect to list the tables again."
                .into(),
            reconnect: false,
            kind: ReadKind::Rejected,
        });
    }
    if !meta.matches(&columns) {
        // The rows were read with a query built for other columns: whatever
        // came back, it is not shown. The caller reads once more with the
        // columns as they are now.
        lock(cache).invalidate(table.oid);
        return Ok(Checked::Changed(Arc::new(TableMeta::new(table, &columns)?)));
    }
    match rows {
        Ok((rows, _)) => Ok(Checked::Rows(rows)),
        Err(err)
            if filtered
                && err.code().is_some_and(|code| {
                    code.code().starts_with("22") || code.code() == "23514"
                }) =>
        {
            Err(ReadError {
                message: format!(
                    "A filter value is not a valid value of its column's type (SQLSTATE {}).",
                    err.code().map_or("", |code| code.code())
                ),
                reconnect: false,
                kind: ReadKind::InvalidView,
            })
        }
        Err(err) => fail(ReadError::postgres("Could not load rows", err)),
    }
}

/// A read by position that would land somewhere other than asked: past
/// the OFFSET preview's limit, or in a view whose order OFFSET would not
/// keep. Nothing is read; the page on screen stays.
impl ReadError {
    pub(super) fn position_refused() -> Self {
        Self {
            message: "Rows that far in are not read by position. Use First or Last.".into(),
            reconnect: false,
            kind: ReadKind::Rejected,
        }
    }
}

impl ReadError {
    pub(super) fn columns_changed() -> Self {
        Self {
            message: "The table's columns changed while it was being read. Refresh to try again."
                .into(),
            reconnect: false,
            kind: ReadKind::Rejected,
        }
    }
}

/// Turns a page's rows, in the order shown, into cells, and their keys
/// into the page's key buffers. Rows are laid out as `TableMeta::select`
/// and `TableMeta::keyset_select` send them: previews, then `xmin` and the
/// key's size. The keys, complete, are in the key columns' own places; only
/// when the rows can be identified (an ordered table whose `xmin` the role
/// cannot read has neither).
fn decode(meta: &TableMeta, result: &[&SimpleQueryRow]) -> (Vec<Vec<Cell>>, Option<PageKeys>) {
    let width = meta.columns.len();
    let rows = result
        .iter()
        .map(|row| {
            (0..width)
                .map(|index| match row.get(index) {
                    Some(text) => preview(text),
                    None => Cell::Null,
                })
                .collect()
        })
        .collect();
    let keys = meta.read_only.is_none().then(|| {
        let text = result
            .iter()
            .flat_map(|row| {
                meta.key
                    .iter()
                    .map(|&index| row.get(index).map_or(0, str::len))
            })
            .sum();
        let mut keys = PageKeys::with_capacity(meta.key_types(), result.len(), text);
        for row in result {
            // Never past the row's end: a missing column is a missing key,
            // not a panic.
            let extra = |index| row.try_get(index).ok().flatten();
            keys.push(
                meta.key.iter().map(|&index| extra(index)),
                extra(width),
                extra(width + 1),
            );
        }
        keys
    });
    (rows, keys)
}

/// Sends a keyset read's two transactions together, in one flight, and
/// waits for all their answers (see [`read_flight`] for the second):
///
/// 1. `START TRANSACTION READ ONLY` and the pinned settings; then DECLARE of
///    [`PAGE_CURSOR`] with the cursor's values as typed parameters (the
///    extended protocol, the only way to send parameters; it runs only
///    inside a transaction block, so if START failed it fails too, rather
///    than reading outside it); then `check`: FETCH from it and the name the
///    table's oid has, under the cursor's lock; then COMMIT.
/// 2. `columns`, the column metadata, and its COMMIT.
async fn keyset_flight(
    client: &Client,
    budget: Budget,
    declare: &str,
    params: &[(&(dyn ToSql + Sync), Type)],
    check: &str,
    columns: &str,
) -> Flight {
    let begin = format!("{}; {PINNED_SETTINGS}", budget.begin());
    let (begun, (declared, (fetched, (commit, columns)))) = join(
        client.simple_query(&begin),
        join(
            client.execute_typed(declare, params),
            join(
                client.simple_query(check),
                join(
                    client.batch_execute("COMMIT"),
                    run_read_only(client, columns),
                ),
            ),
        ),
    )
    .await;
    let rows = (|| {
        begun?;
        declared?;
        let mut statements = statements_of(fetched?);
        commit?;
        let table = statements.pop().unwrap_or_default();
        Ok((statements.pop().unwrap_or_default(), table))
    })();
    let columns = columns.map(|mut statements| statements.pop().unwrap_or_default());
    Flight { rows, columns }
}

/// What one value load needs, made from a page by
/// [`TablePage::value_request`]: the row's key and version, the column, and
/// the metadata and connection the page was read with, so that a key is
/// only ever used against the table, the columns and the connection it was
/// read from.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "P2.1d is read-only groundwork; P2.1e is the first caller"
    )
)]
pub(super) struct ValueRequest {
    connection: u64,
    meta: Arc<TableMeta>,
    key: RowKey,
    version: RowVersion,
    column: usize,
    limit: ValueLimit,
}

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "P2.1d is read-only groundwork; P2.1e is the first caller"
    )
)]
impl TablePage {
    /// Why no row of this page can be identified, if none can.
    pub fn read_only(&self) -> Option<ReadOnlyReason> {
        self.meta.read_only
    }

    /// Row `row`'s complete key, or why it has none.
    pub fn row_key(&self, row: usize) -> Result<RowKey, ReadOnlyReason> {
        match (&self.keys, self.meta.read_only) {
            (_, Some(reason)) => Err(reason),
            (Some(keys), None) => keys.key(row),
            (None, None) => Err(ReadOnlyReason::KeyUnavailable),
        }
    }

    /// Row `row`'s version (`xmin`) as read, when its table can be
    /// identified.
    pub fn row_version(&self, row: usize) -> Option<RowVersion> {
        self.keys.as_ref()?.version(row)
    }

    /// Heap bytes the page's keys and versions hold.
    pub fn key_bytes(&self) -> usize {
        self.keys.as_ref().map_or(0, PageKeys::heap_bytes)
    }

    /// The request to load column `col` of row `row` in full, up to
    /// `limit`, or why that row cannot be identified.
    pub fn value_request(
        &self,
        row: usize,
        col: usize,
        limit: ValueLimit,
    ) -> Result<ValueRequest, ReadOnlyReason> {
        let key = self.row_key(row)?;
        let version = self
            .row_version(row)
            .ok_or(ReadOnlyReason::KeyUnavailable)?;
        Ok(ValueRequest {
            connection: self.connection,
            meta: self.meta.clone(),
            key,
            version,
            column: col,
            limit,
        })
    }
}

/// Sends a value load's four messages (see [`read_value`]), `begin` first,
/// and returns the rows of the third: the value, the table's name and its
/// columns. The first error is the one returned; the others follow from it.
async fn value_flight(
    client: &Client,
    begin: &str,
    request: &ValueRequest,
) -> Result<Vec<Vec<SimpleQueryRow>>, tokio_postgres::Error> {
    let meta = &request.meta;
    let declare = meta.value_cursor(request.column, request.limit.bytes());
    let check = format!(
        "FETCH ALL FROM {VALUE_CURSOR}; {}; {}",
        table_name_sql(meta.oid),
        columns_sql(meta.oid)
    );
    let params = request.key.params();
    let (begun, (declared, (checked, commit))) = join(
        client.simple_query(begin),
        join(
            client.execute_typed(&declare, &params),
            join(client.simple_query(&check), client.batch_execute("COMMIT")),
        ),
    )
    .await;
    begun?;
    declared?;
    let statements = statements_of(checked?);
    commit?;
    Ok(statements)
}

/// Loads `request`'s value in one flight of four messages:
///
/// 1. `START TRANSACTION READ ONLY` and the pinned settings.
/// 2. DECLARE of a cursor over the row, with the key as typed parameters
///    (extended protocol: the only way to send parameters). It runs only
///    inside a transaction block, so if 1 failed it fails too, rather than
///    reading outside the read-only transaction.
/// 3. FETCH from it, then the name the table's oid has and its columns,
///    while the cursor's lock on the table is held: a table renamed,
///    replaced or changed since the page was read is noticed, and its
///    value never returned.
/// 4. COMMIT, which ends the transaction however 1–3 went.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "P2.1d is read-only groundwork; P2.1e is the first caller"
    )
)]
async fn read_value(
    client: &Client,
    cache: &std::sync::Mutex<MetadataCache>,
    request: &ValueRequest,
    halt: &AtomicBool,
) -> Result<ValueOutcome, ReadError> {
    if halt.load(Ordering::Acquire) {
        return Err(ReadError::halted());
    }
    let meta = &request.meta;
    let oid = meta.oid;
    let changed = |message: &str| {
        lock(cache).invalidate(oid);
        Err(ReadError {
            message: message.into(),
            reconnect: false,
            kind: ReadKind::Rejected,
        })
    };
    let failed = |err| {
        lock(cache).invalidate(oid);
        Err(ReadError::postgres("Could not load the value", err))
    };
    let statements =
        match value_flight(client, &format!("{BEGIN}; {PINNED_SETTINGS}"), request).await {
            Ok(statements) => statements,
            Err(err) => return failed(err),
        };
    let [rows, name, columns] = &statements[..] else {
        return changed("PostgreSQL answered the value load unexpectedly.");
    };
    if !meta.named_by(name) {
        return changed(
            "This table was renamed, moved or replaced after the page was read. Reconnect to \
             list the tables again.",
        );
    }
    if !meta.matches(columns) {
        return changed(
            "The table's columns, key or inheritance changed after the page was read. Refresh \
             it first.",
        );
    }
    let row = match &rows[..] {
        [] => return Ok(ValueOutcome::Missing),
        [row] => row,
        _ => return changed("More than one row has this key. Nothing was loaded."),
    };
    value_outcome(
        |index| row.get(index),
        meta.columns[request.column].type_oid,
        &request.key,
        request.version,
        request.limit,
    )
    .or_else(|_| changed("PostgreSQL answered the value load unexpectedly."))
}

impl TablePage {
    /// Whether this table can be paged by keyset in the default view: its
    /// rows can be identified and its key ordered (see `keyset`).
    pub fn keyset_capable(&self) -> bool {
        ViewSpec::resolve(self.connection, &self.meta, &ViewRequest::default()).is_ok()
    }

    /// The metadata the page was read with.
    pub fn meta(&self) -> &Arc<TableMeta> {
        &self.meta
    }

    /// Heap bytes the page alone holds (P2.1b.2's memory accounting): the
    /// rows and their cells' text by capacity, the keys, and the cursors'
    /// values. Not the metadata or the cursors' view, which other pages and
    /// the session share; see [`Self::shared_allocations`].
    pub fn heap_bytes(&self) -> usize {
        let cells: usize = self
            .rows
            .iter()
            .map(|row| {
                row.capacity() * std::mem::size_of::<Cell>()
                    + row.iter().map(cell_heap_bytes).sum::<usize>()
            })
            .sum();
        let cursors: usize = self.keyset.as_ref().map_or(0, |keyset| {
            [&keyset.front, &keyset.back]
                .into_iter()
                .flatten()
                .map(|(_, cursor)| cursor.values().heap_bytes())
                .sum()
        });
        self.rows.capacity() * std::mem::size_of::<Vec<Cell>>()
            + cells
            + self.keys.as_ref().map_or(0, PageKeys::heap_bytes)
            + cursors
    }

    /// The shared allocations the page keeps alive, as (address, bytes):
    /// its metadata and its cursors' view. Whoever counts pages counts each
    /// once, however many pages hold it.
    pub fn shared_allocations(&self, mut each: impl FnMut(usize, usize)) {
        each(Arc::as_ptr(&self.meta) as usize, self.meta.bytes());
        if let Some(keyset) = &self.keyset {
            for (_, cursor) in [&keyset.front, &keyset.back].into_iter().flatten() {
                let view = cursor.view();
                each(Arc::as_ptr(view) as usize, view.heap_bytes());
                if !Arc::ptr_eq(view.meta(), &self.meta) {
                    each(Arc::as_ptr(view.meta()) as usize, view.meta().bytes());
                }
            }
        }
    }

    /// Where the page's first row is in the table, when that is known:
    /// rows are then numbered from it, and otherwise not numbered at all.
    /// The app shows pages through [`PlacedPage`], which shares them.
    #[cfg(test)]
    pub fn place(&mut self, position: Option<usize>) {
        self.numbered = position.is_some();
        self.offset = position.unwrap_or(0);
    }
}

impl GridSource for TablePage {
    fn row_count(&self) -> usize {
        self.rows.len()
    }

    fn column_count(&self) -> usize {
        self.meta.columns.len()
    }

    fn column_name(&self, col: usize) -> &str {
        &self.meta.columns[col].name
    }

    fn column_type(&self, col: usize) -> &str {
        &self.meta.columns[col].type_name
    }

    fn column_kind(&self, col: usize) -> CellKind {
        self.meta.columns[col].kind
    }

    fn primary_key(&self, col: usize) -> bool {
        self.meta.columns[col].primary_key
    }

    fn sort_mark(&self, col: usize) -> Option<crate::grid::SortMark> {
        super::browser::sort_mark(self.view.ordering.keys(), self.meta.columns[col].attnum)
    }

    fn row_offset(&self) -> usize {
        self.offset
    }

    fn numbered(&self) -> bool {
        self.numbered
    }

    fn column_width(&self, col: usize) -> f32 {
        let column = &self.meta.columns[col];
        initial_width(
            column.kind,
            &column.name,
            &column.type_name,
            column.primary_key,
            self.rows.iter().map(|row| &row[col]),
        )
    }

    fn cell(&self, row: usize, col: usize) -> Cell {
        self.rows[row][col].clone()
    }

    fn cell_view(&self, row: usize, col: usize) -> std::borrow::Cow<'_, Cell> {
        std::borrow::Cow::Borrowed(&self.rows[row][col])
    }
}

/// Heap bytes one cell holds beyond itself: its text, by capacity.
fn cell_heap_bytes(cell: &Cell) -> usize {
    match cell {
        Cell::Text(text) | Cell::Preview(text) | Cell::Json { preview: text, .. } => {
            text.capacity()
        }
        Cell::Null | Cell::Bool(_) | Cell::Int(_) | Cell::Float(_) => 0,
    }
}

/// A page as the grid shows it: shared with the page cache (P2.1b.2), never
/// copied, with the place the reader reached it at. The same cached page can
/// be shown at a known row number from one direction and without numbers
/// after Last.
pub(super) struct PlacedPage {
    page: Arc<TablePage>,
    offset: usize,
    numbered: bool,
}

impl PlacedPage {
    /// `page` with its first row at `position` (from 0), when known: rows are
    /// then numbered from it, and otherwise not numbered at all.
    pub fn new(page: Arc<TablePage>, position: Option<usize>) -> Self {
        Self {
            page,
            offset: position.unwrap_or(0),
            numbered: position.is_some(),
        }
    }
}

impl GridSource for PlacedPage {
    fn row_count(&self) -> usize {
        self.page.row_count()
    }

    fn column_count(&self) -> usize {
        self.page.column_count()
    }

    fn column_name(&self, col: usize) -> &str {
        self.page.column_name(col)
    }

    fn column_type(&self, col: usize) -> &str {
        self.page.column_type(col)
    }

    fn column_kind(&self, col: usize) -> CellKind {
        self.page.column_kind(col)
    }

    fn primary_key(&self, col: usize) -> bool {
        self.page.primary_key(col)
    }

    fn sort_mark(&self, col: usize) -> Option<crate::grid::SortMark> {
        self.page.sort_mark(col)
    }

    fn row_offset(&self) -> usize {
        self.offset
    }

    fn numbered(&self) -> bool {
        self.numbered
    }

    fn column_width(&self, col: usize) -> f32 {
        self.page.column_width(col)
    }

    fn cell(&self, row: usize, col: usize) -> Cell {
        self.page.cell(row, col)
    }

    fn cell_view(&self, row: usize, col: usize) -> std::borrow::Cow<'_, Cell> {
        self.page.cell_view(row, col)
    }
}

pub(super) fn identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// The bounded text of one column: at most `MAX_CELL_CHARS` plus one look-ahead
/// character, cut on the server so a large value never crosses the wire.
///
/// Casting `character(n)` to `text` removes its trailing padding, which would
/// make the clipboard differ from what the server stores and psql prints.
/// A column whose base type is `bpchar`, including through domains, is read
/// through the type's output function instead (`format('%s')`), which keeps the
/// padding: `char(8)` `'ab'` copies as `ab` followed by six spaces. Every
/// other type keeps the `::text` cast, because `format` changes some of
/// their text (`boolean` would read `t`). The NULL test keeps SQL NULL apart
/// from `format`'s empty string for NULL.
pub(super) fn preview_expression(name: &str, blank_padded: bool) -> String {
    let limit = MAX_CELL_CHARS + 1;
    if blank_padded {
        format!(
            "left(CASE WHEN source.{name} IS NULL THEN NULL ELSE format('%s', source.{name}) END, {limit})"
        )
    } else {
        format!("left(source.{name}::text, {limit})")
    }
}

fn preview(text: &str) -> Cell {
    match text.char_indices().nth(MAX_CELL_CHARS) {
        Some((end, _)) => {
            // The server gives us one extra scalar for detecting truncation.
            // Drop the last cluster if it straddles this preview boundary.
            let mut cursor = unicode_segmentation::GraphemeCursor::new(end, text.len(), true);
            let end = if cursor.is_boundary(text, 0).unwrap_or(true) {
                end
            } else {
                cursor.prev_boundary(text, 0).ok().flatten().unwrap_or(0)
            };
            Cell::Preview(text[..end].to_owned())
        }
        None => Cell::Text(text.to_owned()),
    }
}

pub(super) type Password = Zeroizing<Vec<u8>>;

/// Typed identity and full values against a real server (P2.1d).
#[cfg(test)]
#[path = "identity_tests.rs"]
mod identity_tests;

/// The filter builder's drafts against a real server (P2.1c.2).
#[cfg(test)]
#[path = "filter_draft_tests.rs"]
mod filter_draft_tests;
/// Filtering and sorting against a real server (P2.1c.1).
#[cfg(test)]
#[path = "filter_tests.rs"]
mod filter_tests;
/// Keyset pagination against a real server (P2.1b.1).
#[cfg(test)]
#[path = "keyset_tests.rs"]
mod keyset_tests;
#[cfg(test)]
#[path = "page_flow_tests.rs"]
mod page_flow_tests;
#[cfg(test)]
#[path = "queued_read_tests.rs"]
mod queued_read_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_catalog_identifiers_and_bounds_unicode_previews() {
        assert_eq!(identifier("demo.\"table\""), "\"demo.\"\"table\"\"\"");
        let text = "🦀".repeat(MAX_CELL_CHARS);
        assert_eq!(preview(&text), Cell::Text(text.clone()));
        assert_eq!(preview(&format!("{text}🦀")), Cell::Preview(text));
        let prefix = "x".repeat(MAX_CELL_CHARS - 1);
        assert_eq!(preview(&format!("{prefix}e\u{301}")), Cell::Preview(prefix));
        // Only blank-padded columns leave the plain cast.
        assert_eq!(
            preview_expression("\"a\"\"b\"", false),
            "left(source.\"a\"\"b\"::text, 513)"
        );
        assert!(preview_expression("\"a\"", true).contains("format('%s', source.\"a\")"));
        let literal = format!("{}…", "x".repeat(MAX_CELL_CHARS - 1));
        assert_eq!(
            preview(&literal).clipboard_text().as_deref(),
            Some(literal.as_str())
        );
    }

    /// The single flight relies on this: each future, nested ones too, is
    /// first polled in argument order (that is when tokio-postgres writes its
    /// request), and all of them are polled to the end, whichever finishes
    /// first.
    #[test]
    fn join_polls_in_order_and_waits_for_all() {
        use std::cell::RefCell;
        let order = RefCell::new(Vec::new());
        let step = |id: usize, yields: usize| {
            let order = &order;
            async move {
                order.borrow_mut().push(id);
                for _ in 0..yields {
                    tokio::task::yield_now().await;
                }
                id
            }
        };
        let outputs = runtime().unwrap().block_on(join(
            join(step(0, 3), step(1, 2)),
            join(step(2, 1), step(3, 0)),
        ));
        assert_eq!(outputs, ((0, 1), (2, 3)));
        assert_eq!(order.into_inner(), [0, 1, 2, 3]);
    }

    pub(super) fn fixture_endpoint() -> Endpoint {
        Endpoint {
            host: "localhost".into(),
            port: std::env::var("RUSTBASE_TEST_PG_PORT")
                .unwrap()
                .parse()
                .unwrap(),
            database: "postgres".into(),
            user: "rustbase_reader".into(),
            ca_file: Some(std::env::var_os("RUSTBASE_TEST_PG_CA").unwrap().into()),
        }
    }

    pub(super) fn fixture_password() -> Password {
        Password::new(
            std::env::var("RUSTBASE_TEST_PG_PASSWORD")
                .unwrap()
                .into_bytes(),
        )
    }

    #[test]
    fn sqlstates_map_to_what_the_user_can_do() {
        use ConnectKind::*;
        for (code, expected) in [
            ("28P01", Auth),
            ("28000", Auth),
            ("08006", Network),
            ("08001", Network),
            ("53300", Network),
            ("57P01", Network),
            ("57P03", Network),
            ("57014", Network),
            ("3D000", Config),
            ("42501", Config),
            ("XX000", Config),
            ("", Config),
            ("5", Config),
        ] {
            assert_eq!(sqlstate_kind(code), expected, "{code}");
        }
    }

    fn closed_port() -> u16 {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.local_addr().unwrap().port()
    }

    fn endpoint_on(port: u16) -> Endpoint {
        Endpoint {
            host: "127.0.0.1".into(),
            port,
            database: "postgres".into(),
            user: "someone".into(),
            ca_file: None,
        }
    }

    #[test]
    fn classifies_failures_from_structure_without_a_server() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        use tokio::net::TcpListener;
        runtime().unwrap().block_on(async {
            // Refused: nothing listens.
            let error = Session::connect(&endpoint_on(closed_port()), b"pw")
                .await
                .err()
                .unwrap();
            assert_eq!(error.kind, ConnectKind::Network);

            // A server that hangs up during the handshake.
            let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let hang_up = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                drop(stream);
            });
            let error = Session::connect(&endpoint_on(port), b"pw")
                .await
                .err()
                .unwrap();
            assert_eq!(error.kind, ConnectKind::Network, "{error}");
            hang_up.await.unwrap();

            // A server without TLS: refuses to proceed unencrypted. Not
            // something a retry fixes.
            let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            let port = listener.local_addr().unwrap().port();
            tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = [0u8; 8];
                stream.read_exact(&mut request).await.unwrap();
                stream.write_all(b"N").await.unwrap();
            });
            let error = Session::connect(&endpoint_on(port), b"pw")
                .await
                .err()
                .unwrap();
            assert_eq!(error.kind, ConnectKind::Config, "{error}");
            assert!(!error.message.is_empty());

            // A bad CA path never reaches the network and is a configuration problem.
            let mut endpoint = endpoint_on(closed_port());
            endpoint.ca_file = Some("/nonexistent/ca.pem".into());
            let error = Session::connect(&endpoint, b"pw").await.err().unwrap();
            assert_eq!(error.kind, ConnectKind::Config);
        });
    }

    /// What `connect_addresses` reports for `addresses`, in that order.
    async fn kind_via(
        addresses: &[IpAddr],
        endpoint: Endpoint,
        password: &[u8],
    ) -> Option<ConnectKind> {
        let tls = tls_connector(endpoint.ca_file.as_deref()).unwrap();
        let config = client_config(&endpoint, password);
        connect_addresses(&config, tls, addresses)
            .await
            .err()
            .map(|err| connect_error(err, password.is_empty(), false).kind)
    }

    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn address_order_never_hides_what_a_server_said() {
        runtime().unwrap().block_on(async {
            let password = fixture_password();
            let live: IpAddr = "127.0.0.1".parse().unwrap();
            let dead: IpAddr = "::1".parse().unwrap();
            let both = [[live, dead], [dead, live]];

            // Precondition: nothing answers on the IPv6 loopback at this port.
            assert_eq!(
                kind_via(&[dead], fixture_endpoint(), &password).await,
                Some(ConnectKind::Network),
                "the fixture must listen on IPv4 only for this test to mean anything"
            );

            for order in both {
                // A rejected login is Auth whichever address is tried first.
                assert_eq!(
                    kind_via(&order, fixture_endpoint(), b"not-the-password").await,
                    Some(ConnectKind::Auth),
                    "wrong password, order {order:?}"
                );
                let mut unknown_role = fixture_endpoint();
                unknown_role.user = "no_such_role".into();
                assert_eq!(
                    kind_via(&order, unknown_role, &password).await,
                    Some(ConnectKind::Auth),
                    "unknown role, order {order:?}"
                );
                // A missing password is Auth too, not a config or network error.
                assert_eq!(
                    kind_via(&order, fixture_endpoint(), b"").await,
                    Some(ConnectKind::Auth),
                    "no password, order {order:?}"
                );
                // A certificate that does not match the name is Config, and the
                // refusal from the other address must not replace it.
                let mut mismatch = fixture_endpoint();
                mismatch.host = "not-the-certificate-name.invalid".into();
                assert_eq!(
                    kind_via(&order, mismatch, &password).await,
                    Some(ConnectKind::Config),
                    "certificate mismatch, order {order:?}"
                );
                // A missing database is Config.
                let mut missing = fixture_endpoint();
                missing.database = "no_such_database".into();
                assert_eq!(
                    kind_via(&order, missing, &password).await,
                    Some(ConnectKind::Config),
                    "missing database, order {order:?}"
                );
                // An unreachable address does permit fallback to a good one.
                assert_eq!(
                    kind_via(&order, fixture_endpoint(), &password).await,
                    None,
                    "fallback must reach the live address, order {order:?}"
                );
            }

            // Genuinely nothing reachable stays a network failure.
            assert_eq!(
                kind_via(&[dead, dead], fixture_endpoint(), &password).await,
                Some(ConnectKind::Network)
            );
        });
    }

    #[test]
    fn only_refused_or_unroutable_sockets_allow_fallback() {
        // `tokio_postgres::Error` cannot be built outside the crate, so make
        // real ones: a closed local port refuses; a hostname with no TLS peer
        // is not a socket failure.
        runtime().unwrap().block_on(async {
            let port = {
                let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                listener.local_addr().unwrap().port()
            };
            let mut config = Config::new();
            config
                .host("127.0.0.1")
                .port(port)
                .user("x")
                .ssl_mode(SslMode::Disable);
            let refused = config.connect(tokio_postgres::NoTls).await.err().unwrap();
            assert!(is_unreachable(&refused), "{refused:?}");

            // The server closes without speaking: that is not "unreachable",
            // so a later address cannot paper over it.
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            tokio::spawn(async move {
                let (socket, _) = listener.accept().await.unwrap();
                drop(socket);
            });
            let mut config = Config::new();
            config
                .host("127.0.0.1")
                .port(port)
                .user("x")
                .ssl_mode(SslMode::Disable);
            let hung_up = config.connect(tokio_postgres::NoTls).await.err().unwrap();
            assert!(!is_unreachable(&hung_up), "{hung_up:?}");
        });
    }

    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn classifies_connection_failures() {
        runtime().unwrap().block_on(async {
            let password = fixture_password();
            let kind = |endpoint: Endpoint, password: Vec<u8>| async move {
                Session::connect(&endpoint, &password)
                    .await
                    .err()
                    .map(|error| {
                        // Shown only when the test fails, so a wrong class says why.
                        eprintln!(
                            "connect failed as {:?}/{:?}: {}",
                            error.kind, error.reason, error.message
                        );
                        (error.kind, error.reason)
                    })
            };

            // Rejected password, unknown role: the server's SQLSTATE says Auth.
            assert_eq!(
                kind(fixture_endpoint(), b"not-the-password".to_vec()).await,
                Some((ConnectKind::Auth, ConnectReason::PasswordRejected))
            );
            let mut unknown_role = fixture_endpoint();
            unknown_role.user = "no_such_role".into();
            assert_eq!(
                kind(unknown_role, password.to_vec()).await,
                // PostgreSQL answers an unknown role like a wrong password, on purpose.
                Some((ConnectKind::Auth, ConnectReason::PasswordRejected))
            );
            // No password given to a server that wants one.
            assert_eq!(
                kind(fixture_endpoint(), Vec::new()).await,
                Some((ConnectKind::Auth, ConnectReason::PasswordNeeded))
            );

            // A database that does not exist.
            let mut missing = fixture_endpoint();
            missing.database = "no_such_database".into();
            assert_eq!(
                kind(missing, password.to_vec()).await,
                Some((ConnectKind::Config, ConnectReason::UnknownDatabase))
            );

            // Hostname does not match the certificate.
            let mut mismatch = fixture_endpoint();
            mismatch.host = "127.0.0.1".into();
            assert_eq!(
                kind(mismatch, password.to_vec()).await,
                Some((ConnectKind::Config, ConnectReason::Tls))
            );

            // Nothing listening.
            let mut refused = fixture_endpoint();
            refused.port = closed_port();
            assert_eq!(
                kind(refused, password.to_vec()).await,
                Some((ConnectKind::Network, ConnectReason::Unreachable))
            );

            // A host name that does not resolve.
            let mut nowhere = fixture_endpoint();
            nowhere.host = "no-such-host.invalid".into();
            assert_eq!(
                kind(nowhere, password.to_vec())
                    .await
                    .map(|(_, reason)| reason),
                Some(ConnectReason::BadAddress)
            );

            // The same endpoint with the right password still connects.
            assert!(kind(fixture_endpoint(), password.to_vec()).await.is_none());
        });
    }

    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn browses_postgres_over_verified_tls() {
        let mut endpoint = fixture_endpoint();
        let password = fixture_password();
        runtime().unwrap().block_on(async {
            let (session, ended) = Session::connect(&endpoint, &password).await.unwrap();
            assert_eq!(session.role, "rustbase_reader");
            assert!(!session.catalog_truncated);
            {
                let client = session.reader.client.lock().await;
                let tls = client
                    .query_one(
                        "SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()",
                        &[],
                    )
                    .await
                    .unwrap();
                assert!(tls.get::<_, bool>(0));
                let write = client
                    .execute(
                        "INSERT INTO \"Demo Space\".\"Events \"\"archive\"\"\" (id) VALUES (999)",
                        &[],
                    )
                    .await
                    .unwrap_err();
                assert_eq!(
                    write.code(),
                    Some(&tokio_postgres::error::SqlState::READ_ONLY_SQL_TRANSACTION)
                );
            }
            let table = session
                .tables
                .iter()
                .find(|table| table.name == "Events \"archive\"")
                .unwrap();
            let page = session.reader.load_page(table, 0).await.unwrap();
            assert_eq!(page.row_count(), 100);
            assert_eq!(page.column_count(), 3);
            assert_eq!(page.column_name(0), "id");
            assert!(page.column_kind(0) == CellKind::Numeric && page.has_more && page.ordered);
            assert_eq!(page.cell(0, 0), Cell::Text("1".into()));
            assert_eq!(page.cell(0, 1), Cell::Null);
            assert_eq!(page.cell(1, 1), Cell::Text(String::new()));
            assert_eq!(page.cell(2, 1).raw().chars().count(), MAX_CELL_CHARS);
            let end = session.reader.load_page(table, 200).await.unwrap();
            assert_eq!(end.cell(0, 0), Cell::Text("201".into()));
            assert_eq!(end.row_count(), 4); // Row 205 is hidden by the role's policy.
            assert!(!end.has_more);

            let restricted = session
                .tables
                .iter()
                .find(|table| table.name == "Restricted")
                .unwrap();
            let page = session.reader.load_page(restricted, 0).await.unwrap();
            assert_eq!(page.column_count(), 1);
            assert_eq!(page.column_name(0), "public_value");
            assert_eq!(page.row_count(), 1);
            assert_eq!(page.cell(0, 0), Cell::Text("visible".into()));
            assert!(!page.has_more && !page.ordered);
            assert!(
                !session
                    .tables
                    .iter()
                    .any(|table| table.name == "Other session")
            );

            let empty = session
                .reader
                .load_page(table_named(&session, "Empty"), 0)
                .await
                .unwrap();
            assert_eq!(empty.row_count(), 0);
            assert_eq!(empty.column_count(), 2);
            assert_eq!(empty.column_type(1), r#""Demo Space".nested_amount"#);
            assert_eq!(empty.column_kind(1), CellKind::Numeric);
            assert!(empty.ordered && !empty.has_more);

            let payloads = session
                .reader
                .load_page(table_named(&session, "Payloads"), 0)
                .await
                .unwrap();
            assert_eq!(payloads.row_count(), 100);
            assert_eq!(payloads.column_type(1), "jsonb");
            assert_eq!(payloads.column_kind(1), CellKind::Json);
            assert_eq!(payloads.column_type(2), "bytea");
            assert_eq!(payloads.column_kind(2), CellKind::Binary);
            assert!(payloads.primary_key(0) && !payloads.primary_key(1));
            let json = payloads.cell(0, 1);
            assert!(json.raw().starts_with("{\"large\": \"🦀") && json.is_preview());
            assert_eq!(json.raw().chars().count(), MAX_CELL_CHARS);
            let bytes = payloads.cell(0, 2);
            assert!(bytes.raw().starts_with("\\x00ab") && bytes.is_preview());
            assert_eq!(bytes.raw().chars().count(), MAX_CELL_CHARS);
            assert_eq!(json.clipboard_text(), None);
            assert_eq!(bytes.clipboard_text(), None);

            let table = table_named(&session, "Wide");
            let page = session.reader.load_page(table, 0).await.unwrap();
            assert_eq!((page.row_count(), page.column_count()), (50, 128));
            assert!(page.has_more);
            let end = session.reader.load_page(table, 100).await.unwrap();
            assert_eq!(end.row_count(), 20);
            assert_eq!(end.cell(0, 0), Cell::Text("101".into()));
            assert!(!end.has_more);

            let table = table_named(&session, "Composite");
            let page = session.reader.load_page(table, 0).await.unwrap();
            assert_eq!(key_at(&page, 0), ("1".into(), "1".into()));
            assert_eq!(key_at(&page, 99), ("2".into(), "25".into()));
            let next = session.reader.load_page(table, 100).await.unwrap();
            assert_eq!(key_at(&next, 0), ("2".into(), "26".into()));
            assert_eq!(key_at(&next, 99), ("3".into(), "50".into()));

            drop(session);
            tokio::time::timeout(Duration::from_secs(2), ended)
                .await
                .unwrap()
                .unwrap_err();

            endpoint.host = "127.0.0.1".into();
            assert!(Session::connect(&endpoint, &password).await.is_err());
            endpoint.host = "localhost".into();
            endpoint.ca_file = None;
            assert!(Session::connect(&endpoint, &password).await.is_err());
        });
    }
    /// Whitespace as the user would paste it, read through the real query,
    /// type metadata and `Cell` conversion, then resolved by the same
    /// `clipboard_text` the grid's copy shortcut uses. The values live in
    /// "Fidelity"."Whitespace" (scripts/check-postgres.sh), one row per id.
    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn preserves_whitespace_through_the_read_path() {
        let endpoint = fixture_endpoint();
        let password = fixture_password();
        runtime().unwrap().block_on(async {
            let (session, _ended) = Session::connect(&endpoint, &password).await.unwrap();
            let table = table_named(&session, "Whitespace");
            let page = session.reader.load_page(table, 0).await.unwrap();
            let [id, fixed, varying, body, coded, edge, over] = std::array::from_fn(|n| n);
            assert_eq!(
                (0..7).map(|col| page.column_type(col)).collect::<Vec<_>>(),
                [
                    "int4",
                    "character(8)",
                    "character varying(40)",
                    "text",
                    "\"Fidelity\".code",
                    "character(512)",
                    "character(513)"
                ]
            );
            assert_eq!(page.row_count(), 13);
            let row = |wanted: usize| {
                (0..page.row_count())
                    .find(|&row| page.cell(row, id).raw() == wanted.to_string())
                    .unwrap()
            };
            let copy = |wanted: usize, col: usize| page.cell(row(wanted), col).clipboard_text();
            let complete = |wanted: usize, col: usize, expected: &str| {
                let cell = page.cell(row(wanted), col);
                assert!(
                    !cell.is_preview() && matches!(cell, Cell::Text(_)),
                    "id {wanted} column {col}: {cell:?}"
                );
                assert_eq!(
                    copy(wanted, col).as_deref(),
                    Some(expected),
                    "id {wanted} column {col}"
                );
            };
            let incomplete = |wanted: usize, col: usize, prefix: &str| {
                let cell = page.cell(row(wanted), col);
                assert!(cell.is_preview(), "id {wanted} column {col}: not a preview");
                assert_eq!(cell.raw(), prefix, "id {wanted} column {col}");
                assert_eq!(
                    cell.clipboard_text(),
                    None,
                    "an incomplete value is never copied"
                );
            };

            // character(n) is stored and printed padded to n. The preview
            // keeps that padding rather than the cast's stripped text.
            complete(1, fixed, "ab      ");
            complete(1, coded, "ab  ");
            // varchar and text keep every space, tab and newline as stored.
            complete(1, varying, "ab  ");
            complete(1, body, "  ab  ");
            complete(2, fixed, "        ");
            complete(2, coded, "    ");
            complete(2, varying, "   ");
            complete(2, body, " \t\n ");
            complete(3, body, "\u{a0}\u{3000}");
            complete(6, body, "\n lead\ttrail \n");
            // An empty character(n) is a full run of spaces; elsewhere it is
            // empty, and it is never SQL NULL.
            complete(4, fixed, "        ");
            complete(4, coded, "    ");
            complete(4, varying, "");
            complete(4, body, "");
            assert_eq!(page.cell(row(4), body), Cell::Text(String::new()));
            for col in [fixed, varying, body, coded, edge, over] {
                assert_eq!(page.cell(row(5), col), Cell::Null);
                assert_eq!(copy(5, col), None, "SQL NULL leaves the clipboard alone");
            }

            // 512 characters is complete, 513 is not, whatever the edges are.
            let bounded =
                |fill: char, length: usize| format!(" {} ", fill.to_string().repeat(length - 2));
            complete(7, body, &bounded('b', 511));
            complete(8, body, &bounded('c', 512));
            let thirteen = bounded('d', 513);
            incomplete(9, body, &thirteen[..512]);
            let fourteen = bounded('e', 514);
            incomplete(10, body, &fourteen[..512]);
            complete(11, body, &"🦀".repeat(512));
            incomplete(12, body, &"🦀".repeat(512));
            for length in [511, 512, 513, 514] {
                assert_eq!(
                    page.cell(row(length - 504), body).raw().chars().count(),
                    length.min(512)
                );
            }

            // Fixed-width columns around the same boundary: char(512) fits,
            // and char(513) holds 513 characters, so it is a preview.
            complete(13, edge, &"z".repeat(512));
            incomplete(13, over, &"y".repeat(512));
            complete(1, edge, &format!("edge{}", " ".repeat(508)));
            incomplete(1, over, &format!("over{}", " ".repeat(508)));

            // Negative control: the cast the preview used to apply to every
            // column strips char(n) padding, so the fixture would catch it.
            let client = session.reader.client.lock().await;
            let stripped = client
                .query_one(
                    "SELECT fixed::text, coded::text, varying::text, body::text
                     FROM \"Fidelity\".\"Whitespace\" WHERE id = 1",
                    &[],
                )
                .await
                .unwrap();
            assert_eq!(stripped.get::<_, &str>(0), "ab");
            assert_eq!(stripped.get::<_, &str>(1), "ab");
            assert_eq!(stripped.get::<_, &str>(2), "ab  ");
            assert_eq!(stripped.get::<_, &str>(3), "  ab  ");
        });
    }

    pub(super) fn table_named<'a>(session: &'a Session, name: &str) -> &'a TableRef {
        session
            .tables
            .iter()
            .find(|table| table.name == name)
            .unwrap()
    }

    fn key_at(page: &TablePage, row: usize) -> (String, String) {
        (
            page.cell(row, 1).raw().into_owned(),
            page.cell(row, 0).raw().into_owned(),
        )
    }

    // Relay a real TLS handshake, then keep the sockets open while dropping
    // traffic or explicitly close them to simulate an interrupted network.
    async fn pausable_proxy(
        port: u16,
    ) -> (
        u16,
        oneshot::Sender<()>,
        oneshot::Receiver<()>,
        AbortOnDropHandle<()>,
    ) {
        use tokio::net::{TcpListener, TcpStream};
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let listen_port = listener.local_addr().unwrap().port();
        let (pause, paused) = oneshot::channel();
        let (ack, acknowledged) = oneshot::channel();
        let task = AbortOnDropHandle::new(tokio::spawn(async move {
            let (mut client, _) = listener.accept().await.unwrap();
            let mut server = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            tokio::select! {
                _ = tokio::io::copy_bidirectional(&mut client, &mut server) => (),
                Ok(()) = paused => {
                    let _ = ack.send(());
                    std::future::pending::<()>().await;
                }
            }
        }));
        (listen_port, pause, acknowledged, task)
    }

    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn recovers_from_interrupted_reads() {
        let password = fixture_password();
        runtime().unwrap().block_on(async {
            let direct = fixture_endpoint();
            // With the network to the server paused, nothing can be confirmed:
            // a deadline cannot reach the server through the dead path, a
            // dropped read gets no answer, and a closed path is a lost
            // connection. Each retires the connection.
            for interrupt in ["deadline", "dropped", "network"] {
                let mut endpoint = fixture_endpoint();
                let (proxy_port, pause, paused, proxy) = pausable_proxy(direct.port).await;
                endpoint.port = proxy_port;
                let (session, ended) = Session::connect(&endpoint, &password).await.unwrap();
                let table = table_named(&session, "Events \"archive\"").clone();
                pause.send(()).unwrap();
                paused.await.unwrap();

                let deadline = Duration::from_millis(100);
                if interrupt == "deadline" {
                    let result = session.reader.read_within(deadline, &table, 0, None).await;
                    assert!(matches!(
                        result,
                        Err(ReadError {
                            reconnect: true,
                            kind: ReadKind::CancelFailed {
                                cause: StopCause::Deadline
                            },
                            ..
                        })
                    ));
                } else {
                    let mut request = Box::pin(session.reader.load_page(&table, 0));
                    assert!(
                        tokio::time::timeout(deadline, request.as_mut())
                            .await
                            .is_err()
                    );
                    if interrupt == "network" {
                        proxy.abort();
                        let result = tokio::time::timeout(Duration::from_secs(2), request.as_mut())
                            .await
                            .unwrap();
                        assert!(matches!(result, Err(error) if error.reconnect));
                    }
                    drop(request);
                }
                let _ = tokio::time::timeout(Duration::from_secs(2), ended)
                    .await
                    .unwrap();
                assert!(matches!(
                    session.reader.load_page(&table, 0).await,
                    Err(error) if error.reconnect
                ));

                let (fresh, _) = Session::connect(&direct, &password).await.unwrap();
                let page = fresh
                    .reader
                    .load_page(table_named(&fresh, "Events \"archive\""), 0)
                    .await
                    .unwrap();
                assert_eq!(page.cell(0, 0), Cell::Text("1".into()));
            }

            // The server's own statement timeout (57014, not asked for by this
            // read) is reported as such, and keeps the session: the error is
            // an ordinary response, and the dropped transaction rolls back.
            let (session, _ended) = Session::connect(&cancel_endpoint(), &password)
                .await
                .unwrap();
            let observer = observer().await;
            let pid = backend_pid(&session).await;
            set_statement_timeout(&session, "200ms").await;
            let error = session
                .reader
                .read_within(
                    Duration::from_secs(5),
                    table_named(&session, "sleepy"),
                    0,
                    None,
                )
                .await;
            let error = failed(error);
            assert_eq!(error.kind, ReadKind::ServerCancelled, "{}", error.message);
            assert!(!error.reconnect && error.message.contains("57014"));
            set_statement_timeout(&session, "10s").await;
            assert_reusable(&session, &observer, pid).await;
        });
    }

    /// The error of a read that must have failed.
    fn failed(result: Result<TablePage, ReadError>) -> ReadError {
        match result {
            Ok(_) => panic!("the read finished instead of stopping"),
            Err(error) => error,
        }
    }

    fn cancel_endpoint() -> Endpoint {
        Endpoint {
            database: "rustbase_cancel".into(),
            ..fixture_endpoint()
        }
    }

    pub(super) async fn observer() -> Client {
        let endpoint = fixture_endpoint();
        observe::connect(
            endpoint.port,
            endpoint.ca_file.as_deref().unwrap(),
            &fixture_password(),
            "rustbase_cancel",
        )
        .await
        .unwrap()
    }

    pub(super) async fn backend_pid(session: &Session) -> i32 {
        let client = session.reader.client.lock().await;
        client
            .query_one("SELECT pg_backend_pid()", &[])
            .await
            .unwrap()
            .get(0)
    }

    async fn set_statement_timeout(session: &Session, value: &str) {
        let client = session.reader.client.lock().await;
        client
            .batch_execute(&format!("SET statement_timeout TO '{value}'"))
            .await
            .unwrap();
    }

    /// Polls backend `pid` until `matches` holds, and returns how long that
    /// took. The observation is the synchronization: no fixed sleep decides
    /// whether a check passes.
    pub(super) async fn await_backend(
        observer: &Client,
        pid: i32,
        what: &str,
        matches: impl Fn(Option<&observe::Activity>) -> bool,
    ) -> Duration {
        let started = std::time::Instant::now();
        loop {
            let activity = observe::backend(observer, pid).await.unwrap();
            if matches(activity.as_ref()) {
                return started.elapsed();
            }
            assert!(
                started.elapsed() < Duration::from_secs(15),
                "backend {pid} never {what}: {activity:?}"
            );
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }

    pub(super) fn running(table: &'static str) -> impl Fn(Option<&observe::Activity>) -> bool {
        move |activity| activity.is_some_and(|activity| activity.running(table))
    }

    fn not_running(activity: Option<&observe::Activity>) -> bool {
        activity.is_none_or(|activity| activity.state.as_deref() != Some("active"))
    }

    /// The same backend takes the next read, and is then idle with no
    /// transaction open or aborted.
    async fn assert_reusable(session: &Session, observer: &Client, pid: i32) {
        assert_eq!(
            backend_pid(session).await,
            pid,
            "the session changed backend"
        );
        let page = session
            .reader
            .load_page(table_named(session, "paged"), 0)
            .await
            .unwrap();
        assert_eq!(page.cell(0, 0), Cell::Text("1".into()));
        await_backend(
            observer,
            pid,
            "went idle outside a transaction",
            |activity| activity.is_some_and(observe::Activity::idle),
        )
        .await;
    }

    /// The stop closed the connection: it ends, its backend goes away, and
    /// the session takes no further read, so no late cancel can reach one.
    async fn assert_closed(
        session: &Session,
        ended: oneshot::Receiver<()>,
        observer: &Client,
        pid: i32,
    ) {
        let _ = tokio::time::timeout(Duration::from_secs(2), ended)
            .await
            .unwrap();
        await_backend(observer, pid, "went away", |activity| activity.is_none()).await;
        assert!(matches!(
            session.reader.load_page(table_named(session, "paged"), 0).await,
            Err(error) if error.reconnect
        ));
    }

    fn spawn_read(
        session: &Session,
        table: &str,
        stop: Option<StopRequest>,
    ) -> tokio::task::JoinHandle<Result<TablePage, ReadError>> {
        let reader = session.reader.clone();
        let table = table_named(session, table).clone();
        tokio::spawn(async move { reader.read_page(&table, &PageAsk::offset(0), stop).await })
    }

    /// Prints n, p50, p95 (nearest rank) and the extremes.
    fn report(what: &str, samples: &mut [Duration]) {
        samples.sort();
        let ms = |duration: Duration| duration.as_secs_f64() * 1000.0;
        let rank = |p: f64| samples[((p * samples.len() as f64).ceil() as usize).max(1) - 1];
        eprintln!(
            "{what}: n = {}, p50 {:.2} ms, p95 {:.2} ms, min {:.2} ms, max {:.2} ms",
            samples.len(),
            ms(rank(0.50)),
            ms(rank(0.95)),
            ms(samples[0]),
            ms(samples[samples.len() - 1]),
        );
    }

    /// A: a read that is genuinely executing (seen in pg_stat_activity) is
    /// stopped on the server. C: far sooner than the 10 s statement timeout.
    /// The cancel request has gone out, so the connection is closed (see
    /// `cancel`); its backend goes away and nothing is left running.
    ///
    /// Timing: both intervals start at the same Stop timestamp and are taken
    /// independently. One task polls the observer until the statement is no
    /// longer active; the other awaits the read, which returns once the
    /// server has answered. Neither waits for the other.
    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn stops_an_executing_read_on_the_server() {
        runtime().unwrap().block_on(async {
            let observer = Arc::new(observer().await);
            let (mut to_stop, mut to_return, mut polls) = (Vec::new(), Vec::new(), Vec::new());
            for _ in 0..20 {
                let (session, ended) = Session::connect(&cancel_endpoint(), &fixture_password())
                    .await
                    .unwrap();
                let pid = backend_pid(&session).await;
                let (stop, request) = oneshot::channel();
                let read = spawn_read(&session, "sleepy", Some(request));
                await_backend(&observer, pid, "ran the read", running("sleepy")).await;
                let watcher = observer.clone();
                let asked = std::time::Instant::now();
                let server = tokio::spawn(async move {
                    let mut count = 0u32;
                    loop {
                        let activity = observe::backend(&watcher, pid).await.unwrap();
                        count += 1;
                        if not_running(activity.as_ref()) {
                            return (asked.elapsed(), count);
                        }
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                });
                stop.send(()).unwrap();
                let error = failed(read.await.unwrap());
                to_return.push(asked.elapsed());
                let (stopped, count) = server.await.unwrap();
                to_stop.push(stopped);
                polls.push(stopped / count);
                assert_eq!(
                    error.kind,
                    ReadKind::StoppedAndClosed { timed_out: None },
                    "{}",
                    error.message
                );
                assert!(error.reconnect);
                assert!(stopped < Duration::from_secs(2));
                assert_closed(&session, ended, &observer, pid).await;
            }
            report(
                "stop requested → statement ended on the server (observed)",
                &mut to_stop,
            );
            report("stop requested → read returned", &mut to_return);
            report("observer poll interval (mean per sample)", &mut polls);
        });
    }

    /// B: a read blocked on another session's lock is stopped, and the lock
    /// holder is untouched.
    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn stops_a_read_waiting_on_a_lock() {
        runtime().unwrap().block_on(async {
            let (session, ended) = Session::connect(&cancel_endpoint(), &fixture_password())
                .await
                .unwrap();
            // Statistics are cached within a transaction, so the lock holder
            // cannot also be the watcher.
            let (watcher, locker) = (observer().await, observer().await);
            let pid = backend_pid(&session).await;
            locker
                .batch_execute("BEGIN; LOCK TABLE public.paged IN ACCESS EXCLUSIVE MODE")
                .await
                .unwrap();
            let (stop, request) = oneshot::channel();
            let read = spawn_read(&session, "paged", Some(request));
            await_backend(&watcher, pid, "waited on the lock", |activity| {
                activity.is_some_and(|activity| activity.wait_event_type.as_deref() == Some("Lock"))
            })
            .await;
            stop.send(()).unwrap();
            let error = failed(read.await.unwrap());
            assert_eq!(
                error.kind,
                ReadKind::StoppedAndClosed { timed_out: None },
                "{}",
                error.message
            );
            assert!(error.reconnect);
            locker.query_one("SELECT 1", &[]).await.unwrap();
            locker.batch_execute("COMMIT").await.unwrap();
            assert_closed(&session, ended, &watcher, pid).await;
        });
    }

    /// F: Stop arrives around the moment the read finishes by itself, on
    /// either side. A session is kept only when no cancel was sent: no stop
    /// happened, or the read answered before the request began and it was
    /// withdrawn. Otherwise the connection is closed. A kept session's next
    /// statement, long enough to be hit, is never cancelled.
    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn stop_races_with_normal_completion() {
        runtime().unwrap().block_on(async {
            let observer = observer().await;
            let (counts, natural) = race_sweep(&cancel_endpoint(), &observer, 25, None).await;
            eprintln!(
                "direct, stop near completion ({natural:?} natural): {} finished first, {} stopped and kept, {} closed (n = 25)",
                counts.0, counts.1, counts.2
            );
        });
    }

    /// Stops `n` reads of `timed` at points spread around their natural
    /// completion, through `relay` if given. Returns how many finished first,
    /// were stopped with the session kept, and were stopped with the
    /// connection closed, and the natural duration.
    async fn race_sweep(
        endpoint: &Endpoint,
        observer: &Client,
        n: u32,
        relay: Option<Relay>,
    ) -> ((u32, u32, u32), Duration) {
        let open = || async {
            let mut endpoint = endpoint.clone();
            let proxy = match relay.clone() {
                Some(mode) => {
                    let (port, task) = relay_to(endpoint.port, mode).await;
                    endpoint.port = port;
                    Some(task)
                }
                None => None,
            };
            let (session, _) = Session::connect(&endpoint, &fixture_password())
                .await
                .unwrap();
            let pid = backend_pid(&session).await;
            (session, pid, proxy)
        };
        let (mut session, mut pid, mut proxy) = open().await;
        let started = std::time::Instant::now();
        session
            .reader
            .load_page(table_named(&session, "timed"), 0)
            .await
            .unwrap();
        let natural = started.elapsed();
        let mut counts = (0, 0, 0);
        for step in 0..n {
            let delay = natural.mul_f64(0.5 + f64::from(step) / f64::from(n.max(2) - 1) * 0.8);
            let (stop, request) = oneshot::channel();
            let read = spawn_read(&session, "timed", Some(request));
            // The race point itself: every outcome is checked below.
            tokio::time::sleep(delay).await;
            let _ = stop.send(());
            match read.await.unwrap() {
                Ok(page) => {
                    counts.0 += 1;
                    assert_eq!(page.row_count(), 20);
                }
                Err(error) if error.kind == ReadKind::Stopped => {
                    counts.1 += 1;
                    assert!(!error.reconnect);
                }
                Err(error) => {
                    counts.2 += 1;
                    assert_eq!(
                        error.kind,
                        ReadKind::StoppedAndClosed { timed_out: None },
                        "{}",
                        error.message
                    );
                    assert!(error.reconnect);
                    drop(proxy.take());
                    (session, pid, proxy) = open().await;
                    continue;
                }
            }
            // Long enough that a cancel still on its way would land on it.
            session
                .reader
                .client
                .lock()
                .await
                .batch_execute("SELECT pg_sleep(0.6)")
                .await
                .unwrap_or_else(|err| {
                    panic!("step {step}: a late cancel hit the next query: {err}")
                });
            assert_reusable(&session, observer, pid).await;
        }
        (counts, natural)
    }

    /// How the test relay treats a cancel connection. The session's own
    /// connection (the first one) is always passed through untouched.
    #[derive(Clone, Debug)]
    enum Relay {
        /// Each client chunk held back: a slow cancel path.
        Delay(Duration),
        /// Closes the client side cleanly the moment the request arrives,
        /// and forwards it later: an intermediary whose close proves nothing.
        CloseEarly(Duration),
        /// Resets the connection as soon as it opens, before anything
        /// reaches PostgreSQL.
        ResetOnAccept,
        /// Resets the client side once the request has arrived; `forward`
        /// says whether the request reaches PostgreSQL first.
        ResetAfterRequest { forward: bool },
        /// Holds the request, with the client side open, until the test
        /// releases it; then forwards it and signals once PostgreSQL has
        /// closed the connection (it has acted on the request by then).
        Gate(Arc<Gate>),
    }

    /// The test's hold on a gated cancel request.
    #[derive(Debug, Default)]
    struct Gate {
        /// Set once the relay has the request in hand.
        held: AtomicBool,
        release: tokio::sync::Notify,
        forwarded: tokio::sync::Notify,
    }

    /// A TCP relay to PostgreSQL on `port`. Cancel connections are handled as
    /// `mode` says. To find the request, the relay passes the 8-byte
    /// SSLRequest, then reads TLS records: the client's first application
    /// data record is the cancel request. That holds for TLS 1.2, which
    /// native-tls negotiates on macOS (Secure Transport); under TLS 1.3 the
    /// handshake itself is sent as application data records.
    async fn relay_to(port: u16, mode: Relay) -> (u16, AbortOnDropHandle<()>) {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        use tokio::net::{TcpListener, TcpStream};
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let listen_port = listener.local_addr().unwrap().port();
        let task = AbortOnDropHandle::new(tokio::spawn(async move {
            let mut first = true;
            loop {
                let (mut client, _) = listener.accept().await.unwrap();
                if std::mem::take(&mut first) {
                    tokio::spawn(async move {
                        let mut server = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                        let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
                    });
                    continue;
                }
                let mode = mode.clone();
                tokio::spawn(async move {
                    if let Relay::ResetOnAccept = mode {
                        let _ = client.set_zero_linger();
                        return;
                    }
                    let mut server = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                    let mut pending = Vec::new();
                    let mut ssl_request = 8;
                    let (mut from_client, mut from_server) = ([0u8; 4096], [0u8; 4096]);
                    let request = loop {
                        tokio::select! {
                            read = client.read(&mut from_client) => {
                                let Ok(n @ 1..) = read else { return };
                                if let Relay::Delay(delay) = mode {
                                    tokio::time::sleep(delay).await;
                                }
                                pending.extend_from_slice(&from_client[..n]);
                                // The SSLRequest, then whole TLS records.
                                if ssl_request > 0 {
                                    let take = ssl_request.min(pending.len());
                                    let bytes: Vec<u8> = pending.drain(..take).collect();
                                    ssl_request -= take;
                                    if server.write_all(&bytes).await.is_err() { return; }
                                }
                                let mut found = None;
                                while pending.len() >= 5 {
                                    let length = 5 + usize::from(u16::from_be_bytes([pending[3], pending[4]]));
                                    if pending.len() < length { break; }
                                    let record: Vec<u8> = pending.drain(..length).collect();
                                    if record[0] == 0x17 && !matches!(mode, Relay::Delay(_)) {
                                        found = Some(record);
                                        break;
                                    }
                                    if server.write_all(&record).await.is_err() { return; }
                                }
                                if let Some(record) = found { break record; }
                            }
                            read = server.read(&mut from_server) => {
                                let Ok(n @ 1..) = read else { return };
                                if client.write_all(&from_server[..n]).await.is_err() { return; }
                            }
                        }
                    };
                    match mode {
                        Relay::ResetAfterRequest { forward } => {
                            if forward {
                                let _ = server.write_all(&request).await;
                                let _ = server.write_all(&pending).await;
                            }
                            let _ = client.set_zero_linger();
                            drop(client);
                            if forward {
                                // Let PostgreSQL finish with it.
                                let _ = server.read(&mut from_server).await;
                            }
                        }
                        Relay::CloseEarly(delay) => {
                            let _ = client.shutdown().await;
                            drop(client);
                            tokio::time::sleep(delay).await;
                            let _ = server.write_all(&request).await;
                            let _ = server.write_all(&pending).await;
                            let _ = server.read(&mut from_server).await;
                        }
                        Relay::Gate(gate) => {
                            gate.held.store(true, Ordering::Release);
                            gate.release.notified().await;
                            let _ = server.write_all(&request).await;
                            let _ = server.write_all(&pending).await;
                            while let Ok(1..) = server.read(&mut from_server).await {}
                            gate.forwarded.notify_one();
                            drop(client);
                        }
                        Relay::Delay(_) | Relay::ResetOnAccept => unreachable!(),
                    }
                });
            }
        }));
        (listen_port, task)
    }

    /// Cancel connections that close, reset or forward late, as a pooler or
    /// a broken network might. A stop whose request went out always closes
    /// the connection, and a session kept because nothing was sent never has
    /// its next statement hit. For each relay: a stop of a read seen running
    /// on the server, then stops around natural completion.
    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn ambiguous_delivery_never_exposes_the_next_query() {
        runtime().unwrap().block_on(async {
            let observer = observer().await;
            for (mode, reaches_server) in [
                (Relay::Delay(Duration::from_millis(100)), true),
                (Relay::CloseEarly(Duration::from_millis(300)), true),
                (Relay::ResetAfterRequest { forward: true }, true),
                (Relay::ResetAfterRequest { forward: false }, false),
                (Relay::ResetOnAccept, false),
            ] {
                let mut endpoint = cancel_endpoint();
                let (port, _relay) = relay_to(endpoint.port, mode.clone()).await;
                endpoint.port = port;
                let (session, ended) = Session::connect(&endpoint, &fixture_password())
                    .await
                    .unwrap();
                let pid = backend_pid(&session).await;
                let (stop, request) = oneshot::channel();
                let read = spawn_read(&session, "sleepy", Some(request));
                await_backend(&observer, pid, "ran the read", running("sleepy")).await;
                stop.send(()).unwrap();
                let error = failed(read.await.unwrap());
                if reaches_server {
                    // The read answered, but the request had gone out: the
                    // connection is closed rather than trusted.
                    assert_eq!(
                        error.kind,
                        ReadKind::StoppedAndClosed { timed_out: None },
                        "{mode:?}: {}",
                        error.message
                    );
                    assert!(error.reconnect);
                    assert_closed(&session, ended, &observer, pid).await;
                } else {
                    assert_eq!(
                        error.kind,
                        ReadKind::CancelFailed {
                            cause: StopCause::User
                        },
                        "{mode:?}: {}",
                        error.message
                    );
                    assert!(error.reconnect);
                    let _ = tokio::time::timeout(Duration::from_secs(2), ended).await;
                }
                drop(session);
                let (counts, _) =
                    race_sweep(&cancel_endpoint(), &observer, 8, Some(mode.clone())).await;
                eprintln!(
                    "{mode:?}: {} finished first, {} stopped and kept, {} closed (n = 8)",
                    counts.0, counts.1, counts.2
                );
            }
        });
    }

    /// PostgreSQL produces 57014 by itself while our cancel is held on its
    /// way: its own statement timeout (after the client deadline, or after
    /// a user Stop), or another session's `pg_cancel_backend`. 57014 cannot
    /// say whose cancel it was. Once ours is let through, it must not cancel
    /// a later query on a session that was kept. Deadlines are the
    /// production 8 s / 10 s scaled to 400 ms / 500 ms.
    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn a_57014_from_another_source_never_lets_a_late_cancel_through() {
        runtime().unwrap().block_on(async {
            let observer = observer().await;
            for source in ["statement timeout after the deadline", "statement timeout after Stop", "another session's cancel"] {
                let gate = Arc::new(Gate::default());
                let mut endpoint = cancel_endpoint();
                let (port, _relay) = relay_to(endpoint.port, Relay::Gate(gate.clone())).await;
                endpoint.port = port;
                let (session, ended) = Session::connect(&endpoint, &fixture_password())
                    .await
                    .unwrap();
                let pid = backend_pid(&session).await;
                let held = async || {
                    while !gate.held.load(Ordering::Acquire) {
                        tokio::task::yield_now().await;
                    }
                };
                let error = if source == "statement timeout after the deadline" {
                    set_statement_timeout(&session, "500ms").await;
                    failed(
                        session
                            .reader
                            .read_within(Duration::from_millis(400), table_named(&session, "sleepy"), 0, None)
                            .await,
                    )
                } else {
                    if source == "statement timeout after Stop" {
                        set_statement_timeout(&session, "500ms").await;
                    }
                    let (stop, request) = oneshot::channel();
                    let read = spawn_read(&session, "sleepy", Some(request));
                    await_backend(&observer, pid, "ran the read", running("sleepy")).await;
                    stop.send(()).unwrap();
                    if source == "another session's cancel" {
                        // Our request is in the relay's hands first.
                        held().await;
                        let (other, _) = Session::connect(&cancel_endpoint(), &fixture_password())
                            .await
                            .unwrap();
                        let client = other.reader.client.lock().await;
                        let signalled: bool = client
                            .query_one("SELECT pg_cancel_backend($1)", &[&pid])
                            .await
                            .unwrap()
                            .get(0);
                        assert!(signalled);
                    }
                    failed(read.await.unwrap())
                };
                assert!(
                    gate.held.load(Ordering::Acquire),
                    "{source}: the read ended before our cancel was on its way; the case did not occur"
                );
                if !error.reconnect {
                    // The session was kept. A later query is running when our
                    // cancel finally reaches PostgreSQL.
                    set_statement_timeout(&session, "10s").await;
                    let reader = session.reader.clone();
                    let next = tokio::spawn(async move {
                        let client = reader.client.lock().await;
                        client.batch_execute("SELECT pg_sleep(2)").await
                    });
                    await_backend(&observer, pid, "ran the next query", running("pg_sleep")).await;
                    gate.release.notify_one();
                    gate.forwarded.notified().await;
                    next.await
                        .unwrap()
                        .unwrap_or_else(|err| panic!("{source}: our late cancel hit the next query: {err}"));
                } else {
                    // Retired: our cancel can only reach a closed session.
                    gate.release.notify_one();
                    gate.forwarded.notified().await;
                    let _ = tokio::time::timeout(Duration::from_secs(2), ended).await.unwrap();
                    assert!(matches!(
                        session.reader.load_page(table_named(&session, "paged"), 0).await,
                        Err(error) if error.reconnect
                    ));
                }
                eprintln!("{source}: {:?}, session kept: {}", error.kind, !error.reconnect);
            }
        });
    }

    /// A request withdrawn before it began is never sent: its connection
    /// opens (so the race with the read is real) but carries no request.
    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn a_withdrawn_cancel_is_never_sent() {
        runtime().unwrap().block_on(async {
            let gate = Arc::new(Gate::default());
            let mut endpoint = cancel_endpoint();
            let (port, _relay) = relay_to(endpoint.port, Relay::Gate(gate.clone())).await;
            endpoint.port = port;
            let (session, _ended) = Session::connect(&endpoint, &fixture_password())
                .await
                .unwrap();
            let target = session.reader.cancel.clone().unwrap();
            let dispatch = Dispatch::default();
            assert!(dispatch.withdraw());
            assert_eq!(
                target.deliver_unless_withdrawn(&dispatch).await,
                Delivery::NotSent
            );
            assert!(
                !gate.held.load(Ordering::Acquire),
                "a withdrawn request reached the relay"
            );
        });
    }

    /// The connection closes under a running read before the read itself is
    /// dropped: what `disconnect` does, since dropping the session aborts its
    /// driver at once while the read's task is cancelled later from the UI
    /// thread. The read then fails with a closed connection, but the server
    /// never saw that and is still executing: the read must still send its
    /// one teardown cancel, so the statement ends well before the timeout.
    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn a_read_whose_connection_closes_under_it_is_still_cancelled() {
        runtime().unwrap().block_on(async {
            let observer = observer().await;
            let (session, ended) = Session::connect(&cancel_endpoint(), &fixture_password())
                .await
                .unwrap();
            let pid = backend_pid(&session).await;
            let read = spawn_read(&session, "sleepy", None);
            await_backend(&observer, pid, "ran the read", running("sleepy")).await;
            session.reader.driver.abort();
            let error = failed(read.await.unwrap());
            assert!(error.reconnect, "{}", error.message);
            let _ = tokio::time::timeout(Duration::from_secs(2), ended)
                .await
                .unwrap();
            let stopped = await_backend(&observer, pid, "stopped", not_running).await;
            assert!(
                stopped < Duration::from_secs(3),
                "the read ran on for {stopped:?} after its connection closed"
            );
        });
    }

    /// How a direct PostgreSQL server ends cancel connections: recorded, not
    /// relied on. Neither ending says whether the backend was signalled.
    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn normal_cancel_connections_close_or_reset() {
        runtime().unwrap().block_on(async {
            let (session, _ended) = Session::connect(&cancel_endpoint(), &fixture_password())
                .await
                .unwrap();
            let target = session.reader.cancel.clone().unwrap();
            let (mut closed, mut reset) = (0, 0);
            for _ in 0..30 {
                match target.deliver().await {
                    Delivery::Closed => closed += 1,
                    Delivery::Reset => reset += 1,
                    other => panic!("a direct cancel connection ended as {other:?}"),
                }
            }
            eprintln!("direct cancel connections: {closed} closed, {reset} reset (n = 30)");
            // An idle backend ignores the cancels: the session is fine.
            let page = session
                .reader
                .load_page(table_named(&session, "paged"), 0)
                .await
                .unwrap();
            assert_eq!(page.row_count(), 100);
        });
    }

    /// What recovery guarantees, and why it is a separate, read ROLLBACK.
    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn recovery_guarantees() {
        runtime().unwrap().block_on(async {
            let observer = observer().await;
            let (session, ended) = Session::connect(&cancel_endpoint(), &fixture_password())
                .await
                .unwrap();
            let pid = backend_pid(&session).await;

            // 1. On the real stop path, the COMMIT sent in the read's own
            //    flight (which the server runs as a rollback once the rows
            //    are cancelled) has already ended the transaction: the
            //    explicit ROLLBACK is not what cleans up there.
            for _ in 0..5 {
                let target = session.reader.cancel.clone().unwrap();
                let table = table_named(&session, "sleepy").clone();
                let stopped = {
                    let client = session.reader.client.lock().await;
                    let ask = PageAsk::offset(0);
                    let halt = AtomicBool::new(false);
                    let (stop, request) = oneshot::channel();
                    let supervised = cancel::supervise(
                        TablePage::load(
                            &client,
                            &session.reader.metadata,
                            &table,
                            &ask,
                            &halt,
                            session.reader.id,
                            Budget::Foreground,
                        ),
                        &halt,
                        Some(request),
                        QUERY_TIMEOUT,
                        cancel::SETTLE_DEADLINE,
                        // Under way when it returns, as `supervise` requires.
                        |dispatch| {
                            let task = tokio::spawn(async move {
                                target.deliver_unless_withdrawn(&dispatch).await
                            });
                            async move { task.await.unwrap() }
                        },
                    );
                    // The read must keep being polled to send its next
                    // statement, so it runs alongside the observer.
                    let (supervised, ()) = tokio::join!(supervised, async {
                        await_backend(&observer, pid, "ran the read", running("sleepy")).await;
                        stop.send(()).unwrap();
                    });
                    matches!(supervised, Supervised::Stopped { answered: true, .. })
                };
                assert!(stopped);
                // No statement from the session since the stop: the backend
                // is idle outside a transaction all the same.
                await_backend(
                    &observer,
                    pid,
                    "went idle outside a transaction without the explicit ROLLBACK",
                    |activity| activity.is_some_and(observe::Activity::idle),
                )
                .await;
            }

            // 2. The read ROLLBACK ends a transaction that was left open, or
            //    left aborted (as when the implicit rollback did not run or
            //    failed: its answer is never read).
            for setup in ["BEGIN; SELECT 1", "BEGIN; SELECT 1/0"] {
                {
                    let client = session.reader.client.lock().await;
                    let _ = client.batch_execute(setup).await;
                }
                await_backend(&observer, pid, "was left in a transaction", |activity| {
                    activity.is_some_and(|activity| activity.in_transaction)
                })
                .await;
                let client = session.reader.client.lock().await;
                assert!(cancel::recover(&client).await, "{setup}");
                drop(client);
                assert_reusable(&session, &observer, pid).await;
            }

            // 3. A backend that does not answer fails recovery at its deadline.
            let mut endpoint = cancel_endpoint();
            let (proxy_port, pause, paused, _proxy) = pausable_proxy(endpoint.port).await;
            endpoint.port = proxy_port;
            let (silent, _) = Session::connect(&endpoint, &fixture_password())
                .await
                .unwrap();
            pause.send(()).unwrap();
            paused.await.unwrap();
            let started = std::time::Instant::now();
            assert!(!cancel::recover(&*silent.reader.client.lock().await).await);
            let waited = started.elapsed();
            assert!(
                waited >= cancel::RECOVERY_DEADLINE
                    && waited < cancel::RECOVERY_DEADLINE + Duration::from_secs(1)
            );

            // 4. A closed connection fails recovery at once.
            session.reader.driver.abort();
            let _ = tokio::time::timeout(Duration::from_secs(2), ended)
                .await
                .unwrap();
            assert!(!cancel::recover(&*session.reader.client.lock().await).await);
        });
    }

    /// I: a cancel key from a session that has ended reaches no other.
    /// M: stopping one session leaves another of the same role and database
    /// running.
    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn stale_cancels_reach_no_other_session() {
        let password = fixture_password();
        runtime().unwrap().block_on(async {
            let observer = observer().await;
            let (old, old_ended) = Session::connect(&cancel_endpoint(), &password)
                .await
                .unwrap();
            let stale = old.reader.cancel.clone().unwrap();
            let old_pid = backend_pid(&old).await;
            drop(old);
            let _ = tokio::time::timeout(Duration::from_secs(2), old_ended)
                .await
                .unwrap();
            await_backend(&observer, old_pid, "went away", |activity| {
                activity.is_none()
            })
            .await;

            let (first, first_ended) = Session::connect(&cancel_endpoint(), &password)
                .await
                .unwrap();
            let (second, second_ended) = Session::connect(&cancel_endpoint(), &password)
                .await
                .unwrap();
            let (first_pid, second_pid) = (backend_pid(&first).await, backend_pid(&second).await);
            let (stop_first, request) = oneshot::channel();
            let first_read = spawn_read(&first, "sleepy", Some(request));
            let (stop_second, request) = oneshot::channel();
            let second_read = spawn_read(&second, "sleepy", Some(request));
            await_backend(&observer, first_pid, "ran", running("sleepy")).await;
            await_backend(&observer, second_pid, "ran", running("sleepy")).await;

            // From a direct server, the close comes after the request was
            // processed: had it signalled either backend, the signal would
            // already be there. (A test-only assumption; see `cancel`.)
            assert_ne!(stale.deliver().await, Delivery::NotSent);
            for pid in [first_pid, second_pid] {
                let activity = observe::backend(&observer, pid).await.unwrap();
                assert!(
                    activity
                        .as_ref()
                        .is_some_and(|activity| activity.running("sleepy")),
                    "a stale cancel reached backend {pid}: {activity:?}"
                );
            }

            stop_first.send(()).unwrap();
            let error = failed(first_read.await.unwrap());
            assert_eq!(
                error.kind,
                ReadKind::StoppedAndClosed { timed_out: None },
                "{}",
                error.message
            );
            let activity = observe::backend(&observer, second_pid).await.unwrap();
            assert!(
                activity
                    .as_ref()
                    .is_some_and(|activity| activity.running("sleepy")),
                "stopping one session stopped another: {activity:?}"
            );
            assert_closed(&first, first_ended, &observer, first_pid).await;

            stop_second.send(()).unwrap();
            let error = failed(second_read.await.unwrap());
            assert_eq!(
                error.kind,
                ReadKind::StoppedAndClosed { timed_out: None },
                "{}",
                error.message
            );
            assert_closed(&second, second_ended, &observer, second_pid).await;
        });
    }

    /// J: the client deadline stops the read on the server too, and the
    /// connection is closed as after any stop whose request went out. (The
    /// real 8 s deadline runs in the connection fixture; here it is
    /// shortened.)
    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn the_client_deadline_stops_the_read() {
        runtime().unwrap().block_on(async {
            let (session, ended) = Session::connect(&cancel_endpoint(), &fixture_password())
                .await
                .unwrap();
            let observer = observer().await;
            let pid = backend_pid(&session).await;
            let started = std::time::Instant::now();
            let error = session
                .reader
                .read_within(
                    Duration::from_millis(300),
                    table_named(&session, "sleepy"),
                    0,
                    None,
                )
                .await;
            let error = failed(error);
            assert!(started.elapsed() < Duration::from_secs(2));
            assert_eq!(
                error.kind,
                ReadKind::StoppedAndClosed { timed_out: Some(0) },
                "{}",
                error.message
            );
            assert!(error.reconnect);
            assert_closed(&session, ended, &observer, pid).await;
        });
    }

    /// K: the network fails the cancel request (the path to the server
    /// accepts nothing new). The read never answers, so after the settle
    /// deadline the connection is retired, and no second cancel is attempted.
    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn an_undeliverable_cancel_retires_the_connection() {
        runtime().unwrap().block_on(async {
            let observer = observer().await;
            let mut endpoint = cancel_endpoint();
            // The proxy relays the session's connection and accepts no other.
            let (proxy_port, _pause, _paused, _proxy) = pausable_proxy(endpoint.port).await;
            endpoint.port = proxy_port;
            let (session, ended) = Session::connect(&endpoint, &fixture_password())
                .await
                .unwrap();
            let pid = backend_pid(&session).await;
            let (stop, request) = oneshot::channel();
            let read = spawn_read(&session, "sleepy", Some(request));
            await_backend(&observer, pid, "ran the read", running("sleepy")).await;
            let asked = std::time::Instant::now();
            stop.send(()).unwrap();
            let error = failed(read.await.unwrap());
            let waited = asked.elapsed();
            assert_eq!(
                error.kind,
                ReadKind::CancelFailed {
                    cause: StopCause::User
                },
                "{}",
                error.message
            );
            assert!(error.reconnect);
            assert!(
                waited >= cancel::SETTLE_DEADLINE
                    && waited < cancel::SETTLE_DEADLINE + Duration::from_secs(2)
            );
            let _ = tokio::time::timeout(Duration::from_secs(2), ended)
                .await
                .unwrap();
            assert!(matches!(
                session.reader.load_page(table_named(&session, "paged"), 0).await,
                Err(error) if error.reconnect
            ));
        });
    }

    /// L: a read dropped mid-statement (what disconnecting, evicting a
    /// project, removing its account or closing the window do to it) is
    /// cancelled on the server, not left to run to the statement timeout.
    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn an_abandoned_read_is_cancelled_on_the_server() {
        runtime().unwrap().block_on(async {
            let observer = observer().await;
            let (session, ended) = Session::connect(&cancel_endpoint(), &fixture_password())
                .await
                .unwrap();
            let pid = backend_pid(&session).await;
            let read = spawn_read(&session, "sleepy", None);
            await_backend(&observer, pid, "ran the read", running("sleepy")).await;
            read.abort();
            let stopped = await_backend(&observer, pid, "stopped", not_running).await;
            assert!(
                stopped < Duration::from_secs(3),
                "an abandoned read ran on for {stopped:?}"
            );
            let _ = tokio::time::timeout(Duration::from_secs(2), ended)
                .await
                .unwrap();

            // Stop, then let go almost at once (a disconnect right after
            // Stop). Whether the worker had already started the cancel or
            // not, the statement must end on the server: the delivery runs
            // on its own task, and an abandoned read without one gets the
            // teardown cancel. The delays straddle the moment the worker
            // picks up the stop.
            for delay_us in [0, 200, 500, 1_000, 2_000, 5_000] {
                let (session, _ended) = Session::connect(&cancel_endpoint(), &fixture_password())
                    .await
                    .unwrap();
                let pid = backend_pid(&session).await;
                let (stop, request) = oneshot::channel();
                let read = spawn_read(&session, "sleepy", Some(request));
                await_backend(&observer, pid, "ran the read", running("sleepy")).await;
                stop.send(()).unwrap();
                tokio::time::sleep(Duration::from_micros(delay_us)).await;
                read.abort();
                let stopped = await_backend(&observer, pid, "stopped", not_running).await;
                assert!(
                    stopped < Duration::from_secs(3),
                    "dropped {delay_us} µs after Stop, the read ran on for {stopped:?}"
                );
            }
        });
    }

    // ---- P2.1a: metadata cache and single-flight reads ----

    pub(super) fn schema_endpoint() -> Endpoint {
        Endpoint {
            database: "rustbase_schema".into(),
            ..fixture_endpoint()
        }
    }

    /// The owner of `rustbase_schema`'s tables, who changes them under the
    /// reader.
    pub(super) async fn owner() -> Client {
        let endpoint = fixture_endpoint();
        observe::connect_as(
            "rustbase_owner",
            endpoint.port,
            endpoint.ca_file.as_deref().unwrap(),
            &fixture_password(),
            "rustbase_schema",
        )
        .await
        .unwrap()
    }

    fn columns_of(page: &TablePage) -> Vec<(String, String)> {
        (0..page.column_count())
            .map(|col| (page.column_name(col).into(), page.column_type(col).into()))
            .collect()
    }

    pub(super) fn cells_of(page: &TablePage) -> Vec<Vec<Cell>> {
        (0..page.row_count())
            .map(|row| {
                (0..page.column_count())
                    .map(|col| page.cell(row, col))
                    .collect()
            })
            .collect()
    }

    fn named(columns: &[(&str, &str)]) -> Vec<(String, String)> {
        columns
            .iter()
            .map(|(name, kind)| ((*name).into(), (*kind).into()))
            .collect()
    }

    /// The round-trip targets, counted as flights: a first visit takes two
    /// (columns, then rows), and every later read of the same table one,
    /// with the same result a fresh read gives.
    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn reads_a_cached_table_in_one_flight() {
        runtime().unwrap().block_on(async {
            let (session, _ended) = Session::connect(&fixture_endpoint(), &fixture_password())
                .await
                .unwrap();
            let reader = &session.reader;
            let events = table_named(&session, "Events \"archive\"").clone();
            let composite = table_named(&session, "Composite").clone();

            let first = reader.load_page(&events, 0).await.unwrap();
            assert_eq!(first.flights, 2, "first visit");
            let next = reader.load_page(&events, 100).await.unwrap();
            assert_eq!(next.flights, 1, "next page");
            assert_eq!(next.cell(0, 0), Cell::Text("101".into()));
            let previous = reader.load_page(&events, 0).await.unwrap();
            assert_eq!(previous.flights, 1, "previous page");
            let refresh = reader.load_page(&events, 0).await.unwrap();
            assert_eq!(refresh.flights, 1, "refresh");
            let switch = reader.load_page(&composite, 0).await.unwrap();
            assert_eq!(switch.flights, 2, "first visit to another table");
            let reopen = reader.load_page(&events, 0).await.unwrap();
            assert_eq!(reopen.flights, 1, "reopen");
            for page in [&previous, &refresh, &reopen] {
                assert_eq!(columns_of(page), columns_of(&first));
                assert_eq!(cells_of(page), cells_of(&first));
                assert_eq!(
                    (page.ordered, page.has_more, page.limit),
                    (first.ordered, first.has_more, first.limit)
                );
            }
            let stats = reader.cache_stats();
            assert_eq!(
                (stats.hits, stats.misses, stats.invalidations, stats.entries),
                (4, 2, 0, 2)
            );
            eprintln!("metadata kept for 2 tables: {} bytes", stats.bytes);

            // Negative control: without the cache, every read is a first visit.
            lock(&reader.metadata).clear();
            let uncached = reader.load_page(&events, 0).await.unwrap();
            assert_eq!(uncached.flights, 2);
            assert_eq!(cells_of(&uncached), cells_of(&first));
        });
    }

    /// A table changed by its owner while the reader has it cached: the
    /// next read shows it as it is now, in one extra flight.
    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn the_next_read_follows_schema_changes() {
        runtime().unwrap().block_on(async {
            let owner = owner().await;
            owner
                .batch_execute(
                    "CREATE TABLE public.shifting (id integer PRIMARY KEY, label text, size integer);
                     INSERT INTO public.shifting SELECT i, 'ab', i FROM generate_series(1, 130) i;
                     GRANT SELECT ON public.shifting TO rustbase_reader;",
                )
                .await
                .unwrap();
            let (session, _ended) = Session::connect(&schema_endpoint(), &fixture_password())
                .await
                .unwrap();
            let reader = &session.reader;
            let table = table_named(&session, "shifting").clone();
            let page = reader.load_page(&table, 0).await.unwrap();
            assert_eq!(
                columns_of(&page),
                named(&[("id", "int4"), ("label", "text"), ("size", "int4")])
            );
            let mut invalidations = 0;
            // After `change`, the next read finds the cached columns changed
            // and reads again; the one after that is a plain cached read.
            let mut changed = async |change: &str| -> TablePage {
                owner.batch_execute(change).await.unwrap();
                let page = reader.load_page(&table, 0).await.unwrap();
                invalidations += 1;
                assert_eq!(page.flights, 2, "{change}");
                assert_eq!(reader.cache_stats().invalidations, invalidations, "{change}");
                let again = reader.load_page(&table, 0).await.unwrap();
                assert_eq!(again.flights, 1, "{change}, then read again");
                assert_eq!(cells_of(&again), cells_of(&page));
                page
            };

            // Added: the old query still runs, but the page would miss it.
            let page = changed("ALTER TABLE public.shifting ADD COLUMN extra text DEFAULT 'x'").await;
            assert_eq!(page.column_count(), 4);
            assert_eq!(page.cell(0, 3), Cell::Text("x".into()));
            // Dropped and renamed: the old query fails (42703) and is replaced.
            let page = changed("ALTER TABLE public.shifting DROP COLUMN size").await;
            assert_eq!(
                columns_of(&page),
                named(&[("id", "int4"), ("label", "text"), ("extra", "text")])
            );
            let page = changed("ALTER TABLE public.shifting RENAME COLUMN label TO title").await;
            assert_eq!(page.column_name(1), "title");

            // Retyped to character(8): the old query still runs, through a
            // cast that strips the padding. The page must keep it, so the
            // clipboard holds what the server stores.
            let stale = page.meta.clone();
            let page =
                changed("ALTER TABLE public.shifting ALTER COLUMN title TYPE character(8)").await;
            assert_eq!(page.column_type(1), "character(8)");
            assert_eq!(page.cell(0, 1).clipboard_text().as_deref(), Some("ab      "));
            // Negative control: the cached query, unchecked, reads "ab".
            let client = reader.client.lock().await;
            let unchecked = client.query_typed(&stale.select(2, 0), &[]).await.unwrap();
            assert_eq!(unchecked[0].get::<_, &str>(1), "ab");
            drop(client);

            // Two columns swap names: the old query still runs and returns
            // rows, under the wrong headers and in another order.
            let stale = page.meta.clone();
            let page = changed(
                "ALTER TABLE public.shifting RENAME COLUMN id TO swap;
                 ALTER TABLE public.shifting RENAME COLUMN extra TO id;
                 ALTER TABLE public.shifting RENAME COLUMN swap TO extra;",
            )
            .await;
            assert_eq!(
                columns_of(&page),
                named(&[("extra", "int4"), ("title", "character(8)"), ("id", "text")])
            );
            assert!(page.primary_key(0) && !page.primary_key(2) && page.ordered);
            assert_eq!(page.cell(0, 0), Cell::Text("1".into()));
            assert_eq!(page.cell(99, 0), Cell::Text("100".into()));
            // Negative control: unchecked, the cached query answers without
            // an error, with `extra`'s values under the old `id` heading.
            let client = reader.client.lock().await;
            let unchecked = client.query_typed(&stale.select(2, 0), &[]).await.unwrap();
            assert_eq!(unchecked[0].get::<_, &str>(0), "x");
            drop(client);

            // No primary key: the preview is unordered again.
            let page = changed("ALTER TABLE public.shifting DROP CONSTRAINT shifting_pkey").await;
            assert!(!page.ordered && !page.has_more && !page.primary_key(0));

            // Dropped: an error the session survives, and nothing is kept.
            owner.batch_execute("DROP TABLE public.shifting").await.unwrap();
            let error = failed(reader.load_page(&table, 0).await);
            assert_eq!(error.kind, ReadKind::Rejected, "{}", error.message);
            assert!(!error.reconnect);
            assert_eq!(reader.cache_stats().entries, 0);
        });
    }

    /// A sort draft's attribute number may still exist after a schema edit.
    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn rejects_sort_drafts_after_schema_changes() {
        runtime().unwrap().block_on(async {
            let owner = owner().await;
            owner
                .batch_execute(
                    "CREATE TABLE public.sort_draft (id integer PRIMARY KEY, price integer);
                     INSERT INTO public.sort_draft VALUES (1, 20), (2, 10);
                     GRANT SELECT ON public.sort_draft TO rustbase_reader;",
                )
                .await
                .unwrap();
            let (session, _ended) = Session::connect(&schema_endpoint(), &fixture_password())
                .await
                .unwrap();
            let reader = &session.reader;
            let table = table_named(&session, "sort_draft");
            let first = reader.load_page(table, 0).await.unwrap();
            let view = ViewRequest {
                ordering: keyset::Ordering::by(vec![keyset::SortKey::ascending(
                    first.meta().columns[1].attnum,
                )]),
                ..Default::default()
            };
            let mut draft = PageAsk::new(Target::Open, view.clone());
            draft.expected_meta = Some(first.meta().clone());
            let result = reader.read_page(table, &draft, None).await;
            let applied = result.unwrap();
            assert_eq!(applied.cell(0, 0), Cell::Text("2".into()));
            owner
                .batch_execute("ALTER TABLE public.sort_draft RENAME COLUMN price TO quantity;")
                .await
                .unwrap();
            let stale = reader.read_page(table, &draft, None).await;
            assert_eq!(failed(stale).kind, ReadKind::Rejected);

            // Without the guard, the same ordinal sorts the renamed column.
            let unguarded = PageAsk::new(Target::Open, view);
            let changed = reader.read_page(table, &unguarded, None).await.unwrap();
            assert_eq!(
                changed.meta().columns[1].attnum,
                first.meta().columns[1].attnum
            );
            assert_eq!(changed.column_name(1), "quantity");
            assert_eq!(changed.cell(0, 0), Cell::Text("2".into()));
        });
    }

    /// Column and table privileges changed while the reader has the table
    /// cached: the next read shows exactly what the role may now read.
    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn the_next_read_follows_permission_changes() {
        runtime().unwrap().block_on(async {
            let owner = owner().await;
            owner
                .batch_execute(
                    "CREATE TABLE public.guarded (id integer PRIMARY KEY, open text, secret text);
                     INSERT INTO public.guarded VALUES (1, 'open', 'secret');
                     CREATE TABLE public.bystander (id integer PRIMARY KEY);
                     INSERT INTO public.bystander VALUES (1);
                     GRANT SELECT ON public.guarded, public.bystander TO rustbase_reader;",
                )
                .await
                .unwrap();
            let (session, _ended) = Session::connect(&schema_endpoint(), &fixture_password())
                .await
                .unwrap();
            let reader = &session.reader;
            let guarded = table_named(&session, "guarded").clone();
            let bystander = table_named(&session, "bystander").clone();
            assert_eq!(
                reader.load_page(&guarded, 0).await.unwrap().column_count(),
                3
            );
            assert_eq!(reader.load_page(&guarded, 0).await.unwrap().flights, 1);

            // Narrowed to two columns: the cached query now fails (42501).
            owner
                .batch_execute(
                    "REVOKE SELECT ON public.guarded FROM rustbase_reader;
                     GRANT SELECT (id, open) ON public.guarded TO rustbase_reader;",
                )
                .await
                .unwrap();
            let page = reader.load_page(&guarded, 0).await.unwrap();
            assert_eq!((page.column_count(), page.flights), (2, 2));
            assert_eq!(page.cell(0, 1), Cell::Text("open".into()));

            // Widened again: the cached query still runs, but would hide it.
            owner
                .batch_execute("GRANT SELECT (secret) ON public.guarded TO rustbase_reader")
                .await
                .unwrap();
            let page = reader.load_page(&guarded, 0).await.unwrap();
            assert_eq!((page.column_count(), page.flights), (3, 2));
            assert_eq!(page.cell(0, 2), Cell::Text("secret".into()));

            // Nothing readable: an error the session survives, nothing kept.
            owner
                .batch_execute("REVOKE SELECT ON public.guarded FROM rustbase_reader")
                .await
                .unwrap();
            let error = failed(reader.load_page(&guarded, 0).await);
            assert_eq!(
                (error.kind, error.reconnect),
                (ReadKind::Rejected, false),
                "{}",
                error.message
            );
            assert_eq!(error.message, "This table has no readable columns.");
            assert_eq!(
                reader.load_page(&bystander, 0).await.unwrap().row_count(),
                1
            );
            let misses = reader.cache_stats().misses;

            // Granted back: read from scratch.
            owner
                .batch_execute("GRANT SELECT ON public.guarded TO rustbase_reader")
                .await
                .unwrap();
            let page = reader.load_page(&guarded, 0).await.unwrap();
            assert_eq!((page.column_count(), page.flights), (3, 2));
            assert_eq!(reader.cache_stats().misses, misses + 1);
        });
    }

    /// Every read runs in its own read-only transaction, so it stays
    /// read-only when the session's read-only default is gone, as it is
    /// through a transaction pooler. The table's row policy tries to write.
    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn reads_stay_read_only_without_session_settings() {
        runtime().unwrap().block_on(async {
            let owner = owner().await;
            owner
                .batch_execute(
                    "CREATE TABLE public.audit_log (n serial PRIMARY KEY);
                     CREATE FUNCTION public.audit() RETURNS boolean LANGUAGE plpgsql VOLATILE
                         SECURITY DEFINER SET search_path = public, pg_temp
                         AS $$ BEGIN INSERT INTO public.audit_log DEFAULT VALUES; RETURN true; END $$;
                     CREATE TABLE public.audited (id integer PRIMARY KEY, note text);
                     INSERT INTO public.audited VALUES (1, 'one');
                     ALTER TABLE public.audited ENABLE ROW LEVEL SECURITY;
                     CREATE POLICY audited_reads ON public.audited FOR SELECT TO rustbase_reader
                         USING (public.audit());
                     GRANT SELECT ON public.audited TO rustbase_reader;",
                )
                .await
                .unwrap();
            let writes = async || -> i64 {
                owner
                    .query_one("SELECT count(*) FROM public.audit_log", &[])
                    .await
                    .unwrap()
                    .get(0)
            };
            let (session, _ended) = Session::connect(&schema_endpoint(), &fixture_password())
                .await
                .unwrap();
            let reader = &session.reader;
            let audited = table_named(&session, "audited").clone();
            let refused = |result: Result<TablePage, ReadError>| {
                let error = failed(result);
                assert_eq!(error.kind, ReadKind::Rejected, "{}", error.message);
                assert!(error.message.contains("25006"), "{}", error.message);
            };
            refused(reader.load_page(&audited, 0).await);

            // The session's default is lost, as through a transaction pooler.
            {
                let client = reader.client.lock().await;
                client
                    .batch_execute("SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE")
                    .await
                    .unwrap();
                let default: String = client
                    .query_one("SHOW default_transaction_read_only", &[])
                    .await
                    .unwrap()
                    .get(0);
                assert_eq!(default, "off");
            }
            refused(reader.load_page(&audited, 0).await);
            assert_eq!(writes().await, 0, "a read wrote");

            // Negative control: the same table read without the explicit
            // transaction, on this session, writes.
            let client = reader.client.lock().await;
            client
                .query_typed("SELECT count(*) FROM public.audited", &[])
                .await
                .unwrap();
            drop(client);
            assert_eq!(writes().await, 1, "the control did not write");
        });
    }

    /// Puts `name`'s metadata in the session's cache without reading it, for
    /// tables whose reads never finish.
    async fn prime(session: &Session, name: &str) {
        let table = table_named(session, name);
        let client = session.reader.client.lock().await;
        let columns = read_columns(&client, table.oid).await.unwrap();
        let meta = Arc::new(TableMeta::new(table, &columns).unwrap());
        lock(&session.reader.metadata).insert(table.oid, meta);
    }

    /// F1b holds for a read whose metadata was cached (its only flight is
    /// the one that runs the rows): a Stop closes the connection once the
    /// cancel is out, and a server-side timeout keeps the session.
    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn a_cached_read_stops_like_any_other() {
        runtime().unwrap().block_on(async {
            let observer = observer().await;
            let (session, ended) = Session::connect(&cancel_endpoint(), &fixture_password())
                .await
                .unwrap();
            prime(&session, "sleepy").await;
            let pid = backend_pid(&session).await;
            let (stop, request) = oneshot::channel();
            let read = spawn_read(&session, "sleepy", Some(request));
            await_backend(&observer, pid, "ran the read", running("sleepy")).await;
            stop.send(()).unwrap();
            let error = failed(read.await.unwrap());
            assert_eq!(
                error.kind,
                ReadKind::StoppedAndClosed { timed_out: None },
                "{}",
                error.message
            );
            assert_eq!(
                session.reader.cache_stats().hits,
                1,
                "the read was not cached"
            );
            assert_closed(&session, ended, &observer, pid).await;

            let (session, _ended) = Session::connect(&cancel_endpoint(), &fixture_password())
                .await
                .unwrap();
            prime(&session, "sleepy").await;
            let pid = backend_pid(&session).await;
            set_statement_timeout(&session, "200ms").await;
            let error = failed(
                session
                    .reader
                    .read_within(
                        Duration::from_secs(5),
                        table_named(&session, "sleepy"),
                        0,
                        None,
                    )
                    .await,
            );
            assert_eq!(error.kind, ReadKind::ServerCancelled, "{}", error.message);
            assert!(!error.reconnect);
            let stats = session.reader.cache_stats();
            assert_eq!((stats.hits, stats.invalidations), (1, 1));
            set_statement_timeout(&session, "10s").await;
            assert_reusable(&session, &observer, pid).await;
        });
    }

    /// Metadata belongs to one session: a new or replacement session, or
    /// one on another database, starts with none, and each session finds a
    /// change by itself.
    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn each_session_keeps_its_own_metadata() {
        runtime().unwrap().block_on(async {
            let owner = owner().await;
            owner
                .batch_execute(
                    "CREATE TABLE public.replaced (id integer PRIMARY KEY, a text);
                     INSERT INTO public.replaced VALUES (1, 'a');
                     GRANT SELECT ON public.replaced TO rustbase_reader;",
                )
                .await
                .unwrap();
            let connect = async || {
                Session::connect(&schema_endpoint(), &fixture_password())
                    .await
                    .unwrap()
                    .0
            };
            let first = connect().await;
            let table = table_named(&first, "replaced").clone();
            assert_eq!(first.reader.load_page(&table, 0).await.unwrap().flights, 2);
            assert_eq!(first.reader.load_page(&table, 0).await.unwrap().flights, 1);

            owner
                .batch_execute("ALTER TABLE public.replaced ADD COLUMN b text DEFAULT 'b'")
                .await
                .unwrap();
            let second = connect().await;
            assert_eq!(second.reader.cache_stats(), Default::default());
            let page = second.reader.load_page(&table, 0).await.unwrap();
            assert_eq!((page.column_count(), page.flights), (3, 2));
            let page = first.reader.load_page(&table, 0).await.unwrap();
            assert_eq!((page.column_count(), page.flights), (3, 2));
            assert_eq!(first.reader.cache_stats().invalidations, 1);
            assert_eq!(second.reader.cache_stats().invalidations, 0);

            // The session replaced, as after a reconnect.
            drop(first);
            let replacement = connect().await;
            assert_eq!(replacement.reader.cache_stats(), Default::default());
            assert_eq!(
                replacement
                    .reader
                    .load_page(&table, 0)
                    .await
                    .unwrap()
                    .flights,
                2
            );

            // Another database: its own catalog and its own metadata.
            let (other, _) = Session::connect(&cancel_endpoint(), &fixture_password())
                .await
                .unwrap();
            assert_eq!(other.reader.cache_stats(), Default::default());
            assert!(!other.tables.iter().any(|table| table.name == "replaced"));
        });
    }

    /// A START that fails runs nothing after it, with the session's default
    /// read-write, as through a transaction pooler. The table's row policy
    /// writes whenever it runs. The START fails as a cancel that lands on it
    /// makes it fail: with 57014, while it executes.
    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn a_failed_start_runs_nothing_after_it() {
        runtime().unwrap().block_on(async {
            let owner = owner().await;
            owner
                .batch_execute(
                    "CREATE TABLE public.watch_log (n serial PRIMARY KEY);
                     CREATE FUNCTION public.watch() RETURNS boolean LANGUAGE plpgsql VOLATILE
                         SECURITY DEFINER SET search_path = public, pg_temp
                         AS $$ BEGIN INSERT INTO public.watch_log DEFAULT VALUES; RETURN true; END $$;
                     CREATE TABLE public.watched (id integer PRIMARY KEY, note text);
                     INSERT INTO public.watched VALUES (1, 'one');
                     ALTER TABLE public.watched ENABLE ROW LEVEL SECURITY;
                     CREATE POLICY watched_reads ON public.watched FOR SELECT TO rustbase_reader
                         USING (public.watch());
                     GRANT SELECT ON public.watched TO rustbase_reader;",
                )
                .await
                .unwrap();
            let writes = async || -> i64 {
                owner
                    .query_one("SELECT count(*) FROM public.watch_log", &[])
                    .await
                    .unwrap()
                    .get(0)
            };
            let (session, _ended) = Session::connect(&schema_endpoint(), &fixture_password())
                .await
                .unwrap();
            let table = table_named(&session, "watched").clone();
            let client = session.reader.client.lock().await;
            client
                .batch_execute("SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE")
                .await
                .unwrap();
            let meta = TableMeta::new(&table, &read_columns(&client, table.oid).await.unwrap())
                .unwrap();
            const CANCELLED: &str =
                "SELECT pg_catalog.pg_cancel_backend(pg_catalog.pg_backend_pid()), pg_catalog.pg_sleep(5)";
            let cancelled = |batch: String| {
                assert!(batch.starts_with(BEGIN));
                batch.replacen(BEGIN, CANCELLED, 1)
            };
            let cancelled_code = |error: &tokio_postgres::Error| {
                error.code() == Some(&tokio_postgres::error::SqlState::QUERY_CANCELED)
            };

            // The flight as it is sent, with its row transaction's START
            // failing: the rows never run, and the session is left idle.
            let Flight { rows, columns } = read_flight(
                &client,
                &cancelled(rows_batch(Budget::Foreground, &meta, table.oid, 2, 0)),
                &read_only(&columns_sql(table.oid)),
            )
            .await;
            assert!(rows.as_ref().is_err_and(cancelled_code), "{:?}", rows.err());
            assert!(meta.matches(&columns.unwrap()));
            assert_eq!(writes().await, 0, "the rows ran without their transaction");
            let state: String = client
                .query_one("SELECT pg_catalog.current_setting('transaction_read_only')", &[])
                .await
                .unwrap()
                .get(0);
            assert_eq!(state, "off", "the session's default is read-write");
            // The same with the column metadata's START failing too.
            let Flight { rows, columns } = read_flight(
                &client,
                &cancelled(rows_batch(Budget::Foreground, &meta, table.oid, 2, 0)),
                &cancelled(read_only(&columns_sql(table.oid))),
            )
            .await;
            assert!(rows.is_err() && columns.as_ref().is_err_and(cancelled_code));
            assert_eq!(writes().await, 0);

            // Negative control: the previous flight's shape, START in a
            // message of its own, failing the same way. The server goes on
            // to the next message, and the rows run outside any transaction.
            let (begin, (rows, commit)) = join(
                client.batch_execute(CANCELLED),
                join(
                    client.query_typed(&meta.select(2, 0), &[]),
                    client.batch_execute("COMMIT"),
                ),
            )
            .await;
            assert!(begin.as_ref().is_err_and(cancelled_code));
            assert_eq!(rows.unwrap().len(), 1, "the rows ran");
            commit.unwrap();
            assert_eq!(writes().await, 1, "the control did not write");
            drop(client);

            // A read as the app makes it: refused inside its transaction.
            let error = failed(session.reader.load_page(&table, 0).await);
            assert!(error.message.contains("25006"), "{}", error.message);
            assert_eq!(writes().await, 1);
        });
    }

    /// A table renamed and replaced under its old name by one with the same
    /// columns, types and primary key, but other rows. Reads through the
    /// session's reference to the original, cached, fail: refresh, paging
    /// and reopening never show the replacement's rows as the original's.
    #[test]
    #[ignore = "requires the disposable TLS PostgreSQL instance from scripts/check-postgres.sh"]
    fn a_replaced_table_is_never_read_as_the_original() {
        runtime().unwrap().block_on(async {
            let owner = owner().await;
            let create = |label: &str| {
                format!(
                    "CREATE TABLE public.original (id integer PRIMARY KEY, label text);
                     INSERT INTO public.original
                         SELECT i, '{label} ' || i FROM generate_series(1, 130) i;
                     GRANT SELECT ON public.original TO rustbase_reader;"
                )
            };
            owner
                .batch_execute(&format!(
                    "{} CREATE TABLE public.neighbour (id integer PRIMARY KEY);
                     GRANT SELECT ON public.neighbour TO rustbase_reader;",
                    create("original")
                ))
                .await
                .unwrap();
            let (session, _ended) = Session::connect(&schema_endpoint(), &fixture_password())
                .await
                .unwrap();
            let reader = &session.reader;
            let original = table_named(&session, "original").clone();
            let neighbour = table_named(&session, "neighbour").clone();
            assert_eq!(
                reader.load_page(&original, 0).await.unwrap().cell(0, 1),
                Cell::Text("original 1".into())
            );
            let page = reader.load_page(&original, 100).await.unwrap();
            assert_eq!(page.flights, 1);
            let stale = page.meta.clone();

            owner
                .batch_execute(&format!(
                    "ALTER TABLE public.original RENAME TO retired; {}",
                    create("replacement")
                ))
                .await
                .unwrap();
            let replaced = |result: Result<TablePage, ReadError>| {
                let error = failed(result);
                assert_eq!(
                    (error.kind, error.reconnect),
                    (ReadKind::Rejected, false),
                    "{}",
                    error.message
                );
                assert!(
                    error.message.contains("renamed, moved or replaced"),
                    "{}",
                    error.message
                );
            };
            replaced(reader.load_page(&original, 0).await); // refresh
            assert_eq!(reader.cache_stats().invalidations, 1);
            replaced(reader.load_page(&original, 100).await); // the next page
            reader.load_page(&neighbour, 0).await.unwrap();
            replaced(reader.load_page(&original, 0).await); // reopened
            assert_eq!(
                reader.cache_stats().entries,
                1,
                "only the neighbour is kept"
            );

            // Negative control: only the name check tells them apart. The
            // original's metadata, by oid, matches what the catalog says of
            // it now, and its query reads the replacement's rows.
            let client = reader.client.lock().await;
            assert!(stale.matches(&read_columns(&client, original.oid).await.unwrap()));
            let unchecked = client.query_typed(&stale.select(2, 0), &[]).await.unwrap();
            assert_eq!(unchecked[0].get::<_, &str>(1), "replacement 1");
            drop(client);

            // The replacement, listed again as after a reconnect, reads as
            // itself.
            let oid = async || -> u32 {
                owner
                    .query_one("SELECT 'public.original'::regclass::oid", &[])
                    .await
                    .unwrap()
                    .get(0)
            };
            let current = TableRef::for_test(oid().await, "public", "original");
            let page = reader.load_page(&current, 100).await.unwrap();
            assert_eq!(page.cell(0, 1), Cell::Text("replacement 101".into()));

            // Dropped and created again: the old oid names nothing now.
            owner
                .batch_execute(&format!(
                    "DROP TABLE public.original; {}",
                    create("recreated")
                ))
                .await
                .unwrap();
            replaced(reader.load_page(&current, 0).await);
            let recreated = TableRef::for_test(oid().await, "public", "original");
            let page = reader.load_page(&recreated, 0).await.unwrap();
            assert_eq!(page.cell(0, 1), Cell::Text("recreated 1".into()));
        });
    }
}
