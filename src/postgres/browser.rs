use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tokio_util::task::AbortOnDropHandle;

use crate::grid::{GridPane, GridStatus};
use crate::theme::{size, space, text};
use crate::ui::{icon, notice};

use super::connection::{
    self, ConnectError, ConnectKind, ConnectReason, Deadline, Endpoint, Password, PlacedPage,
    ReadError, ReadKind, Session, TablePage,
};
use super::keyset::{Ordering, PageAsk, SortKey, Target, ViewRequest};
use super::page_cache;
use super::page_read::{self, Answer, Finish, FlightId, Joined, PageReads, PageRequest, ReadId};
use super::problem::{self, Field, Problem};
use crate::supabase::cache::{CachedTable, CatalogSnapshot};
use crate::supabase::credentials::SecretStore as _;
use crate::supabase::keychain::AppSecrets;
use crate::supabase::store::{Profile, now};
use crate::supabase::workspace::Link;
#[cfg(feature = "trace")]
use flow::Navigation;
use flow::{How, Landed, PageFlow, Route, Sent};
use paging::Paging;
pub use paging::Step;

mod dialog;
mod filter_chips;
pub(super) mod filter_draft;
pub mod filter_editor;
mod filtering;

/// Characters of chips the bar shows before "+n more": about 1280 px of it.
const FILTER_BAR_CHARS: usize = 110;
#[cfg(feature = "trace")]
mod fixture;
pub(super) mod flow;
pub(super) mod paging;
pub(super) mod prefetch;
mod sidebar;
mod sort_editor;
mod sorting;

#[cfg(feature = "trace")]
pub use fixture::run_fixture;
pub use sidebar::bind_keys as bind_catalog_keys;
pub(super) use sorting::mark as sort_mark;

struct ConnectionForm {
    host: Entity<InputState>,
    port: Entity<InputState>,
    database: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    ca_file: Entity<InputState>,
    remember_password: bool,
}

impl ConnectionForm {
    fn new(window: &mut Window, cx: &mut Context<PostgresPane>) -> Self {
        Self {
            host: cx.new(|cx| InputState::new(window, cx).placeholder("db.example.com")),
            port: cx.new(|cx| InputState::new(window, cx).default_value("5432")),
            database: cx.new(|cx| InputState::new(window, cx).default_value("postgres")),
            user: cx.new(|cx| InputState::new(window, cx)),
            password: cx.new(|cx| password_input(window, cx)),
            ca_file: cx.new(|cx| InputState::new(window, cx).placeholder("System trust store")),
            remember_password: false,
        }
    }

    /// The endpoint the form describes, or every field that cannot be used.
    fn endpoint(&self, cx: &App) -> Result<Endpoint, Vec<(Field, &'static str)>> {
        // Anything that does not parse as a port is reported as port 0, which
        // the endpoint check already names.
        let port = self.port.read(cx).value().trim().parse().unwrap_or(0);
        let ca = self.ca_file.read(cx).value();
        let endpoint = Endpoint {
            host: self.host.read(cx).value().trim().to_owned(),
            port,
            database: self.database.read(cx).value().to_string(),
            user: self.user.read(cx).value().to_string(),
            ca_file: (!ca.is_empty()).then(|| PathBuf::from(ca.as_ref())),
        };
        let problems = endpoint.problems();
        if problems.is_empty() {
            Ok(endpoint)
        } else {
            Err(problems)
        }
    }

    fn input(&self, field: Field) -> &Entity<InputState> {
        match field {
            Field::Host => &self.host,
            Field::Port => &self.port,
            Field::Database => &self.database,
            Field::User => &self.user,
            Field::Password => &self.password,
            Field::CaFile => &self.ca_file,
        }
    }
}

fn password_input(window: &mut Window, cx: &mut Context<InputState>) -> InputState {
    InputState::new(window, cx)
        .masked(true)
        .placeholder("Password")
}

struct PageView {
    grid: Entity<GridPane>,
    /// Where the page is and what each step reads next (P2.1b.1).
    paging: Paging,
    /// The page shown, shared with the grid and the page cache.
    shown: Arc<TablePage>,
}

/// Tables seen the last time this project was online.
struct Saved {
    snapshot: Arc<CatalogSnapshot>,
    /// Unix seconds.
    at: i64,
}

/// A session that ended while the user was reading a table.
#[derive(Clone)]
struct Stopped {
    kind: ReadKind,
    /// `schema.name` of the table that was open.
    table: Option<String>,
}

/// What the project switcher and the app shell need to hear about.
pub enum PaneEvent {
    /// The connection state changed.
    Link(Link),
    /// Tables seen over a live connection, for the next launch and for
    /// offline use.
    Catalog(CatalogSnapshot),
    /// The user asked to keep this manual connection as a project.
    Save(Endpoint),
    /// A read of rows ended, or was dropped. Carries the new grid's focus
    /// handle when rows arrived. Whether the grid takes focus is the
    /// window's call: it alone knows where the user is by now.
    PageSettled(Option<FocusHandle>),
    /// Escape was pressed in the catalog with nothing left to clear: the
    /// window decides where focus goes.
    CatalogDismissed,
}

impl EventEmitter<PaneEvent> for PostgresPane {}

pub struct PostgresPane {
    form: ConnectionForm,
    session: Option<Session>,
    /// The attempt to open a session. Starts in `connect` while nothing is in
    /// flight and there is no session; ends when its result arrives, or is
    /// dropped by `disconnect` and `release`, which also move `generation`
    /// on so that a result already on its way is ignored.
    connecting: Option<Task<()>>,
    /// The page read of the live session. Starts in `load_page` while
    /// nothing is in flight; `stop_read` asks it to stop on the server; ends
    /// in `complete_read`, or is abandoned by `disconnect` and `release`. See
    /// `page_read::PageReads`.
    reads: PageReads,
    /// How the last read ended when it was stopped (by the user or the
    /// deadline) or cancelled by the server, with the session kept. The work
    /// area says so until the next read.
    outcome: Option<ReadKind>,
    connection_watch: Option<Task<()>>,
    generation: u64,
    selected_table: Option<usize>,
    page: Option<PageView>,
    error: Option<String>,
    /// Why the last attempt to connect failed, and which fields it is about.
    failure: Option<Problem>,
    /// Fields the form refused before any attempt was made.
    field_errors: Vec<(Field, &'static str)>,
    /// Why a session that was open is gone: the table it was reading, so the
    /// work area can explain, and offer a way back, without losing its place.
    stopped: Option<Stopped>,
    /// The connection dialog, while it is on screen.
    dialog: Option<WeakEntity<dialog::ConnectDialog>>,
    /// Where this connection stands, by the same rules the project switcher
    /// uses: a lost network retries, a rejected login waits for the user.
    link: Link,
    keychain_status: Option<&'static str>,
    secrets: Rc<AppSecrets>,
    /// The saved project this pane belongs to. `None` for the manual form.
    profile_id: Option<String>,
    /// A saved project never tries an empty password: with nothing in the
    /// keychain it asks for one instead.
    require_password: bool,
    /// Only the project on screen reconnects by itself.
    active: bool,
    /// Showing the connection form instead of the status card.
    editing: bool,
    saved: Option<Saved>,
    ticker: Option<Task<()>>,
    /// The catalog list, its search and where the highlight is.
    sidebar: sidebar::Sidebar,
    /// The page cache, prefetches and their policy (P2.1b.2); see `flow`.
    flow: PageFlow<Task<()>>,
    /// A page was just shown: once it is presented, consider a prefetch.
    prefetch_due: bool,
    /// Drops expired pages while the cache holds any of this project's.
    sweeper: Option<Task<()>>,
    /// The view each table was last shown in, by schema and name, for this
    /// session only (P2.1c.2). Filter values stay in memory: nothing here is
    /// saved, and the session's end forgets it.
    views: HashMap<(String, String), ViewRequest>,
    /// A change of view is waiting for its first page. The page on screen
    /// stays until it lands.
    view_pending: bool,
    /// Why the last sort could not be changed, until the next page.
    view_note: Option<String>,
    /// What a screen reader is told after the view changes.
    view_announcement: String,
    /// The page that lands next answers a change of sort the person made.
    view_pending_announce: bool,
    /// The active table's sort draft, built when its popover opens.
    sort_editor: Option<Entity<sort_editor::SortEditor>>,
    sort_subscription: Option<Subscription>,
    /// Where focus was when the popover opened, for Escape to restore.
    sort_opener: Option<FocusHandle>,
    /// The active table's filter draft, built when its popover opens.
    filter_editor: Option<Entity<filter_editor::FilterEditor>>,
    filter_subscription: Option<Subscription>,
    /// Where focus was when the popover opened, for Escape to restore.
    filter_opener: Option<FocusHandle>,
    /// A filter Apply is reading; the popover stays until it settles.
    filter_applying: bool,
}

impl PostgresPane {
    /// The manual connection form, for any PostgreSQL server.
    pub fn new(secrets: Rc<AppSecrets>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            form: ConnectionForm::new(window, cx),
            session: None,
            connecting: None,
            reads: PageReads::default(),
            outcome: None,
            connection_watch: None,
            generation: 0,
            selected_table: None,
            page: None,
            error: None,
            failure: None,
            field_errors: Vec::new(),
            stopped: None,
            dialog: None,
            link: Link::Idle,
            keychain_status: None,
            secrets,
            profile_id: None,
            require_password: false,
            active: false,
            editing: false,
            saved: None,
            ticker: None,
            sidebar: sidebar::Sidebar::new(window, cx),
            flow: PageFlow::new(),
            prefetch_due: false,
            sweeper: None,
            views: HashMap::new(),
            view_pending: false,
            view_note: None,
            view_announcement: String::new(),
            view_pending_announce: false,
            sort_editor: None,
            sort_subscription: None,
            sort_opener: None,
            filter_editor: None,
            filter_subscription: None,
            filter_opener: None,
            filter_applying: false,
        }
    }

    /// A saved project, prefilled. Nothing connects until `set_active`.
    pub fn for_profile(
        profile: &Profile,
        saved: Option<(Arc<CatalogSnapshot>, i64)>,
        link: Link,
        secrets: Rc<AppSecrets>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut pane = Self::new(secrets, window, cx);
        pane.profile_id = Some(profile.id.clone());
        pane.require_password = true;
        pane.form.remember_password = true;
        pane.saved = saved.map(|(snapshot, at)| Saved { snapshot, at });
        if let Some(snapshot) = pane.saved.as_ref().map(|saved| saved.snapshot.clone()) {
            pane.adopt_catalog(&snapshot.tables);
        }
        pane.link = link;
        let ca = profile
            .ca_file
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        for (field, value) in [
            (&pane.form.host, profile.host.clone()),
            (&pane.form.port, profile.port.to_string()),
            (&pane.form.database, profile.database.clone()),
            (&pane.form.user, profile.user.clone()),
            (&pane.form.ca_file, ca),
        ] {
            field.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        pane
    }

    /// Tells the user a manual connection was kept as a project.
    pub fn saved_as_project(&mut self, cx: &mut Context<Self>) {
        self.keychain_status = Some("Saved. Find it in the project switcher.");
        cx.notify();
    }

    /// The project is on screen (or not). Becoming active starts a connection
    /// when one is due; a project in the background never retries.
    pub fn set_active(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.active = active;
        if active {
            self.connect_if_due(window, cx);
        } else {
            self.discard_editors();
            self.drop_search_state(window, cx);
        }
        cx.notify();
    }

    fn connect_if_due(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.profile_id.is_some()
            && self.active
            && self.session.is_none()
            && !self.busy()
            && self.link.due(now())
        {
            self.connect(window, cx);
        } else if self.active && matches!(self.link, Link::Offline { .. }) {
            self.start_ticker(window, cx);
        }
    }

    /// A connection attempt or a page read is in flight. The two never run
    /// together: each starts only while the pane is not busy.
    fn busy(&self) -> bool {
        self.connecting.is_some() || self.reads.is_pending()
    }

    fn publish(&self, cx: &mut Context<Self>) {
        cx.emit(PaneEvent::Link(self.link));
    }

    /// Counts down to the next automatic attempt while offline, and starts it.
    fn start_ticker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.link, Link::Offline { .. }) {
            self.ticker = None;
            return;
        }
        self.ticker = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let keep = this.update_in(cx, |pane, window, cx| {
                    let Link::Offline { retry_at, .. } = pane.link else {
                        return false;
                    };
                    if pane.active && pane.session.is_none() && !pane.busy() && now() >= retry_at {
                        pane.connect(window, cx);
                    }
                    cx.notify();
                    true
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        }));
    }

    /// Called whenever the link changed because a connection failed or ended.
    fn link_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.publish(cx);
        self.start_ticker(window, cx);
    }

    fn snapshot(session: &Session) -> CatalogSnapshot {
        CatalogSnapshot {
            role: session.role.clone(),
            tables: session
                .tables
                .iter()
                .map(|table| CachedTable {
                    schema: table.schema().to_owned(),
                    name: table.name().to_owned(),
                })
                .collect(),
            truncated: session.catalog_truncated,
        }
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || self.session.is_some() {
            return;
        }
        self.field_errors.clear();
        let endpoint = match self.form.endpoint(cx) {
            Ok(endpoint) => endpoint,
            Err(problems) => {
                // Nothing is sent: the form says what to fix, and where.
                self.failure = None;
                self.field_errors = problems;
                self.focus_problem(window, cx);
                cx.notify();
                return;
            }
        };
        let Ok(runtime) = connection::runtime() else {
            self.failure = Some(problem::connect_problem(ConnectReason::Internal));
            cx.notify();
            return;
        };
        let password = Password::new(self.form.password.read(cx).text().bytes().collect());
        // Recreate the field so its edit history drops with the previous value.
        self.form.password = cx.new(|cx| password_input(window, cx));
        let key = endpoint.keychain_key();
        let user = endpoint.user.clone();
        let remember = self.form.remember_password && !password.is_empty();
        let require_password = self.require_password;
        let secrets = self.secrets.clone();
        self.error = None;
        self.failure = None;
        self.stopped = None;
        self.keychain_status = None;
        self.editing = false;
        self.link.connecting();
        self.publish(cx);
        let generation = self.generation;
        crate::metrics::mark("postgres connect requested");
        self.connecting = Some(cx.spawn_in(window, async move |this, cx| {
            let result = async {
                let password = if password.is_empty() {
                    match secrets.read(&key).await {
                        Ok(Some((account, secret))) => {
                            if account != user {
                                return Err(ConnectError::new(
                                    ConnectKind::Auth,
                                    ConnectReason::Credentials,
                                    "The saved password belongs to another user.",
                                ));
                            }
                            Password::new(secret.to_vec())
                        }
                        Ok(None) => password,
                        Err(_) => {
                            return Err(ConnectError::new(
                                ConnectKind::Auth,
                                ConnectReason::Credentials,
                                "Could not read the saved password. Enter it to connect.",
                            ));
                        }
                    }
                } else {
                    password
                };
                if password.is_empty() && require_password {
                    // Nothing saved: ask, instead of failing a login on the server.
                    return Err(ConnectError::new(
                        ConnectKind::Auth,
                        ConnectReason::PasswordNeeded,
                        "Enter the database password to connect.",
                    ));
                }
                let worker = AbortOnDropHandle::new(runtime.spawn(async move {
                    let result = Session::connect(&endpoint, &password).await;
                    (result, password)
                }));
                let (result, password) = worker.await.map_err(|_| {
                    ConnectError::new(
                        ConnectKind::Network,
                        ConnectReason::Internal,
                        "The PostgreSQL connection worker stopped.",
                    )
                })?;
                let (session, ended) = result?;
                let status = if remember {
                    let saved = secrets.write(&key, &user, &password).await.is_ok();
                    drop(password);
                    Some(if saved {
                        "Password saved in the OS keychain."
                    } else {
                        "Connected. The OS keychain could not save the password."
                    })
                } else {
                    None
                };
                Ok((session, ended, status))
            }
            .await;

            let _ = this.update_in(cx, |pane, window, cx| {
                if pane.generation != generation {
                    return;
                }
                pane.connecting = None;
                match result {
                    Ok((session, ended, status)) => {
                        #[cfg(feature = "trace")]
                        {
                            crate::metrics::mark_at("postgres connected", session.connected_at);
                            crate::metrics::mark_at(
                                "postgres catalog ready",
                                session.catalog_ready_at,
                            );
                        }
                        let snapshot = Self::snapshot(&session);
                        // The list follows the session; a query being typed and
                        // the schemas the user collapsed stay as they are.
                        pane.adopt_catalog(&snapshot.tables);
                        pane.saved = Some(Saved {
                            snapshot: Arc::new(snapshot.clone()),
                            at: now(),
                        });
                        pane.flow.begin_session(&session);
                        pane.session = Some(session);
                        pane.link.connected();
                        pane.ticker = None;
                        pane.keychain_status = status;
                        pane.publish(cx);
                        cx.emit(PaneEvent::Catalog(snapshot));
                        pane.connection_watch = Some(cx.spawn_in(window, async move |this, cx| {
                            if ended.await.is_err() {
                                return;
                            }
                            let _ = this.update_in(cx, |pane, window, cx| {
                                if pane.generation == generation {
                                    pane.stop(ReadKind::Lost, window, cx);
                                }
                            });
                        }));
                    }
                    Err(error) => {
                        pane.link.failed(error.kind.into(), now());
                        pane.link_changed(window, cx);
                        pane.failure = Some(problem::connect_problem(error.reason));
                        pane.focus_problem(window, cx);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Work the app must stop when it closes this project: a retry timer and
    /// an offline state, published like a real failed connection.
    #[cfg(feature = "trace")]
    pub fn fixture_hold_work(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.link = Link::Offline {
            attempts: 1,
            retry_at: i64::MAX,
        };
        self.start_ticker(window, cx);
        self.publish(cx);
    }

    #[cfg(feature = "trace")]
    pub fn fixture_has_work(&self) -> bool {
        self.ticker.is_some() || self.busy() || self.session.is_some()
    }

    /// Reports a state as if this pane had just reached it, for checking that
    /// a closed pane's late reports are ignored.
    #[cfg(feature = "trace")]
    pub fn fixture_report(&self, link: Link, cx: &mut Context<Self>) {
        cx.emit(PaneEvent::Link(link));
    }

    /// The app is closing this project to make room. Stops everything it has
    /// started, so nothing can report back afterwards. The saved tables stay.
    pub fn release(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.active = false;
        self.connecting = None;
        self.reads.abandon();
        self.end_cache();
        self.connection_watch = None;
        self.session = None;
        self.ticker = None;
        self.link.evicted();
    }

    fn disconnect(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.connecting = None;
        self.reads.abandon();
        self.end_cache();
        self.connection_watch = None;
        self.session = None;
        self.selected_table = None;
        self.page = None;
        self.error = None;
        self.outcome = None;
        self.failure = None;
        self.stopped = None;
        self.link.reset();
        self.keychain_status = None;
        self.ticker = None;
        // A read in flight is gone, and so is whatever waited for it.
        cx.emit(PaneEvent::PageSettled(None));
        self.publish(cx);
        cx.notify();
    }

    /// The session ended without the user asking. Drops everything that
    /// belonged to it, keeps the saved table list, and remembers which table
    /// was open so the work area can say what happened and offer a way back.
    ///
    /// A lost connection retries with backoff, like any network failure. A
    /// stop that could not be confirmed does not: the server was reachable,
    /// so reconnecting is the user's call.
    fn stop(&mut self, kind: ReadKind, window: &mut Window, cx: &mut Context<Self>) {
        let table = self
            .open_table()
            .map(|(schema, name)| format!("{schema}.{name}"));
        self.disconnect(cx);
        if matches!(kind, ReadKind::Lost) {
            self.link.lost(now());
        }
        self.link_changed(window, cx);
        self.stopped = Some(Stopped { kind, table });
        cx.notify();
    }

    /// Whether the connection dialog is on screen.
    fn dialog_open(&self) -> bool {
        self.dialog.as_ref().is_some_and(|d| d.upgrade().is_some())
    }

    /// Moves focus to the first field a failure is about, but only while the
    /// dialog is up: a late result must not take focus from anything else.
    fn focus_problem(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.dialog_open() {
            return;
        }
        let field = self
            .field_errors
            .first()
            .map(|(field, _)| *field)
            .or_else(|| self.failure.and_then(|p| p.fields.first().copied()));
        if let Some(field) = field {
            let handle = self.form.input(field).read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
    }

    /// Opens the connection dialog over whatever is on screen: the form for a
    /// manual connection, or a saved project's settings and password.
    pub fn open_connect_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.is_some() || self.dialog_open() {
            return;
        }
        let pane = cx.entity();
        let view = cx.new(|cx| dialog::ConnectDialog::new(pane.clone(), window, cx));
        let (confirm, cancel) = (pane.clone(), pane);
        let keys = crate::dialog::Keys {
            confirm: Rc::new(move |window, cx| {
                confirm.update(cx, |pane, cx| pane.connect(window, cx));
                false
            }),
            cancel: Rc::new(move |window, cx| {
                cancel.update(cx, |pane, cx| pane.dismiss_dialog(window, cx));
                true
            }),
        };
        if crate::dialog::open(view.clone(), keys, window, cx) {
            self.field_errors.clear();
            self.dialog = Some(view.downgrade());
            cx.notify();
        }
    }

    /// The Cancel button: dismisses, then closes the dialog.
    fn cancel_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_dialog(window, cx);
        crate::dialog::close(window, cx);
    }

    /// The dialog is going away without a connection: an attempt in flight is
    /// cancelled, so a late result cannot arrive afterwards and take over.
    ///
    /// The password is not kept: the field is recreated, so neither the text
    /// nor its edit history is there when the dialog is opened again. The
    /// other fields stay as they were.
    fn dismiss_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form.password = cx.new(|cx| password_input(window, cx));
        self.field_errors.clear();
        self.dialog = None;
        if self.busy() {
            self.disconnect(cx);
        }
        cx.notify();
    }

    /// The session ended: see `PageFlow::end_session`.
    fn end_cache(&mut self) {
        self.flow.end_session();
        self.prefetch_due = false;
        self.sweeper = None;
        self.views.clear();
        self.view_pending = false;
        self.view_note = None;
        self.view_pending_announce = false;
        self.view_announcement.clear();
        self.discard_editors();
    }

    /// Shows the page `ask` names of table `index`: from the cache, by
    /// joining a prefetch of the same page in flight, or by reading it (see
    /// `PageFlow::route`).
    fn load_page(
        &mut self,
        index: usize,
        ask: PageAsk,
        how: How,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() {
            return;
        }
        if self.selected_table != Some(index) {
            self.discard_editors();
        }
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let Some(request) = PageRequest::new(session, index, ask) else {
            return;
        };
        let runtime = match connection::runtime() {
            Ok(runtime) => runtime,
            Err(message) => {
                self.view_pending = false;
                self.view_pending_announce = false;
                self.error = Some(message);
                cx.emit(PaneEvent::PageSettled(None));
                cx.notify();
                return;
            }
        };
        crate::metrics::mark("postgres page requested");
        self.error = None;
        self.outcome = None;
        if self.selected_table != Some(index) {
            self.page = None;
        }
        self.selected_table = Some(index);
        let origin = self.page.as_ref().map(|view| view.shown.clone());
        let route = self.flow.route(
            session,
            request.table(),
            request.ask(),
            how,
            origin.as_ref(),
            Instant::now(),
        );
        match route {
            Route::Hit(cached) => {
                crate::metrics::mark("postgres page cache hit");
                self.apply_page(Ok(cached.page.clone()), cached.landed, window, cx);
            }
            Route::Join { receiver, fallback } => {
                crate::metrics::mark("postgres page joined prefetch");
                // One deadline for the request: waiting for the prefetch, and
                // reading the page itself if the prefetch failed.
                let deadline = Deadline::foreground();
                self.reads.start(|id, mut stop| {
                    cx.spawn_in(window, async move |this, cx| {
                        let expiry = cx.background_executor().timer(deadline.remaining());
                        let joined = page_read::join(receiver, &mut stop, async {
                            expiry.await;
                        })
                        .await;
                        let (result, sent) = match joined {
                            Joined::Stopped => (Err(ReadError::stopped_waiting()), None),
                            Joined::TimedOut => (Err(deadline.expired()), None),
                            Joined::Answered(answer) => match &*answer {
                                // The prefetch keeps its own page in the cache.
                                Ok(page) if request.ask().matches_meta(page.meta()) => {
                                    (Ok(page.clone()), None)
                                }
                                Err(error) if error.reconnect => (Err(error.clone()), None),
                                // A speculative failure is not this read's: the
                                // user's request reads the page itself, so an
                                // error shown is the server's answer to it.
                                _ => {
                                    let _ = this.update(cx, |pane, _| pane.flow.read_after_join());
                                    let result = request.execute_by(runtime, stop, deadline).await;
                                    (result.map(Arc::new), Some(fallback))
                                }
                            },
                        };
                        let _ = cx.update(|window, cx| {
                            let _ = this.update(cx, |pane, cx| {
                                pane.complete_read(id, result, sent, window, cx);
                            });
                        });
                    })
                });
            }
            Route::Read(sent) => {
                self.reads.start(|id, stop| {
                    cx.spawn_in(window, async move |this, cx| {
                        let result = request.execute(runtime, stop).await.map(Arc::new);
                        let _ = cx.update(|window, cx| {
                            let _ = this.update(cx, |pane, cx| {
                                pane.complete_read(id, result, Some(sent), window, cx);
                            });
                        });
                    })
                });
            }
        }
        cx.notify();
    }

    /// Considers a prefetch now that a page is on screen (see
    /// `PageFlow::plan_prefetch`). Called on the frame after the one that
    /// presented the page, and only if the pane was drawn: a project in the
    /// background, or a table no longer shown, prefetches nothing.
    fn prefetch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let busy = self.busy();
        let (Some(session), Some(index), Some(page)) = (
            self.session.as_ref(),
            self.selected_table,
            self.page.as_ref(),
        ) else {
            return;
        };
        let Some(table) = session.tables.get(index) else {
            return;
        };
        let Some(planned) = self.flow.plan_prefetch(
            session,
            table,
            &page.paging,
            Some(&page.shown),
            busy,
            Instant::now(),
        ) else {
            return;
        };
        let (Some(request), Ok(runtime)) = (
            PageRequest::new(session, index, planned.ask.clone()),
            connection::runtime(),
        ) else {
            return;
        };
        crate::metrics::mark("postgres prefetch started");
        let receiver = request.speculate(runtime);
        self.flow.launched(planned, receiver, |id, receiver| {
            cx.spawn_in(window, async move |this, cx| {
                let answer = page_read::answer(receiver).await;
                let _ = this.update_in(cx, |pane, window, cx| {
                    pane.prefetched(id, answer, window, cx);
                });
            })
        });
    }

    /// Prefetch `id` landed (see `PageFlow::prefetched`).
    fn prefetched(
        &mut self,
        id: FlightId,
        answer: Answer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (landed, wanted) =
            self.flow
                .prefetched(self.session.as_ref(), id, &answer, Instant::now());
        if landed != Landed::Gone {
            crate::metrics::mark("postgres prefetch landed");
        }
        if landed == Landed::Kept {
            self.keep_swept(window, cx);
        }
        if wanted {
            self.prefetch(window, cx);
        }
    }

    /// Sweeps this project's expired pages out of memory every half
    /// [`page_cache::MAX_AGE`] while it holds any, so a page leaves memory
    /// at most one and a half times that age after its read, whether or not
    /// anyone looks it up. Stops when nothing is left.
    fn keep_swept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sweeper.is_some() {
            return;
        }
        self.sweeper = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(page_cache::MAX_AGE / 2)
                    .await;
                page_cache::shared().sweep(Instant::now());
                let held = this.update(cx, |pane, _| {
                    let held = pane.flow.holds_pages();
                    if !held {
                        pane.sweeper = None;
                    }
                    held
                });
                if !matches!(held, Ok(true)) {
                    break;
                }
            }
        }));
    }

    /// Shows the open table in `view` (another filter or ordering, P2.1c.1)
    /// from its first page. Nothing in the view's cursors, cache keys or
    /// prefetches can be taken for another view's (`keyset::ViewRequest`),
    /// so a prefetch of the old view still in flight lands in the cache
    /// under its own view and is never shown. Returns whether the read
    /// started: not while another read of the user's is in flight, as for
    /// any navigation, and not with no table open.
    pub(in crate::postgres) fn set_view(
        &mut self,
        view: ViewRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(index) = self.selected_table else {
            return false;
        };
        let Some(page) = &self.page else {
            return false;
        };
        if self.busy() || self.session.is_none() {
            return false;
        }
        let mut ask = PageAsk::new(Target::Open, view);
        ask.expected_meta = Some(page.shown.meta().clone());
        self.view_pending = true;
        self.view_pending_announce = true;
        self.view_note = None;
        self.load_page(index, ask, How::View, window, cx);
        cx.notify();
        true
    }

    /// The first page of table `index` in the view it was last shown in.
    fn open_ask(&self, index: usize) -> PageAsk {
        let view = self
            .table_key(index)
            .and_then(|key| self.views.get(&key))
            .cloned()
            .unwrap_or_default();
        PageAsk::new(Target::Open, view)
    }

    fn table_key(&self, index: usize) -> Option<(String, String)> {
        let table = self.session.as_ref()?.tables.get(index)?;
        Some((table.schema().to_owned(), table.name().to_owned()))
    }

    /// The view on screen: the table's first rows when none is.
    fn applied_view(&self) -> ViewRequest {
        self.page
            .as_ref()
            .map(|page| page.shown.view.clone())
            .unwrap_or_default()
    }

    /// A click on column `col`'s header (shift for a secondary sort).
    pub fn header_sort(
        &mut self,
        col: usize,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = &self.page else {
            return;
        };
        if let Some(editor) = &self.sort_editor {
            let focus = editor.read(cx).focus_handle().clone();
            if !focus.contains_focused(window, cx) {
                window.focus(&focus, cx);
            }
            return;
        }
        if self.busy() {
            return;
        }
        let meta = page.shown.meta().clone();
        let view = self.applied_view();
        match sorting::clicked(view.ordering.keys(), &meta, col, shift) {
            Ok(keys) => {
                let view = ViewRequest {
                    ordering: Ordering::by(keys),
                    ..view
                };
                self.set_view(view, window, cx);
            }
            Err(note) => {
                self.view_note = Some(note.message());
                cx.notify();
            }
        }
    }

    /// Apply the active editor's draft to the same schema that supplied its columns.
    fn apply_ordering(
        &mut self,
        editor: &Entity<sort_editor::SortEditor>,
        keys: Vec<SortKey>,
        meta: &super::metadata::TableMeta,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sort_editor.as_ref() != Some(editor) {
            return;
        }
        let Some(page) = self.page.as_ref() else {
            self.close_sort(window, cx);
            return;
        };
        if !page.shown.meta().same_as(meta) {
            self.close_sort(window, cx);
            return;
        }
        let view = self.applied_view();
        let changed = view.ordering.keys() != keys.as_slice();
        let next = ViewRequest {
            ordering: Ordering::by(keys),
            ..view
        };
        if !changed || self.set_view(next, window, cx) {
            self.close_sort(window, cx);
        } else {
            let editor = editor.downgrade();
            cx.defer(move |cx| {
                let _ = editor.update(cx, |editor, cx| {
                    editor.say("Wait for the current read to finish, then apply again.", cx)
                });
            });
        }
    }

    pub fn sort_open(&self) -> bool {
        self.sort_editor.is_some()
    }

    /// Each opening has its own editor and subscription. Late events from an
    /// editor discarded by navigation cannot apply to a later opening.
    pub fn open_sort(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sort_open() || self.busy() || self.session.is_none() {
            return;
        }
        if self.filter_open() {
            self.close_filter(window, cx);
        }
        let Some(page) = &self.page else {
            return;
        };
        let meta = page.shown.meta().clone();
        let keys = page.shown.view.ordering.keys().to_vec();
        let editor = cx.new(|cx| sort_editor::SortEditor::new(meta, keys, window, cx));
        self.sort_subscription = Some(cx.subscribe_in(
            &editor,
            window,
            |pane, editor, event: &sort_editor::SortEditorEvent, window, cx| match event {
                sort_editor::SortEditorEvent::Apply(keys, meta) => {
                    pane.apply_ordering(editor, keys.clone(), meta, window, cx)
                }
                sort_editor::SortEditorEvent::Close => pane.close_sort(window, cx),
            },
        ));
        self.sort_opener = window.focused(cx);
        let focus = editor.read(cx).focus_handle().clone();
        self.sort_editor = Some(editor);
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Remove the editor without moving focus during navigation.
    fn discard_sort(&mut self) {
        self.sort_subscription = None;
        self.sort_editor = None;
        self.sort_opener = None;
    }

    /// Restore the opener for Cancel, Escape and Apply.
    pub fn close_sort(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.sort_open() {
            return;
        }
        let back = self.sort_opener.take().or_else(|| {
            self.page
                .as_ref()
                .map(|page| page.grid.read(cx).focus_handle(cx))
        });
        self.discard_sort();
        if let Some(back) = back {
            window.focus(&back, cx);
        }
        cx.notify();
    }

    /// A table was chosen in the catalog. From the drawer, the window is
    /// told, and decides whether the grid takes focus once it has rows.
    fn open_from_catalog(
        &mut self,
        index: usize,
        on_open: Option<&OnOpen>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Told first, so a read that cannot start settles the wait it began.
        if let Some(on_open) = on_open {
            on_open(window, cx);
        }
        let ask = self.open_ask(index);
        self.load_page(index, ask, How::Open, window, cx);
    }

    /// Chooses a table in the drawer without a server: the same steps as the
    /// click, with no read behind them.
    #[cfg(feature = "trace")]
    pub fn fixture_pick_from_drawer(
        &mut self,
        on_open: &OnOpen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_from_catalog(0, Some(on_open), window, cx);
    }

    /// Finishes the read a drawer pick started, as if its rows had just
    /// arrived, so a test decides exactly when that happens.
    #[cfg(feature = "trace")]
    pub fn fixture_deliver_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_page(Ok(Arc::new(TablePage::synthetic())), None, window, cx);
    }

    #[cfg(feature = "trace")]
    pub fn fixture_sort_selection(&self, cx: &App) -> Option<(usize, usize, f32)> {
        self.page.as_ref()?.grid.read(cx).fixture_selection(cx)
    }

    #[cfg(feature = "trace")]
    pub fn fixture_sort_note(&mut self, cx: &mut Context<Self>) {
        if let (Some(page), Some(editor)) = (&self.page, &self.sort_editor)
            && let Some((col, _)) = page
                .shown
                .meta()
                .columns
                .iter()
                .enumerate()
                .find(|(_, c)| !c.orderable)
            && let Err(note) = sorting::clicked(&[], page.shown.meta(), col, false)
        {
            editor.update(cx, |editor, cx| editor.say(&note.message(), cx));
        }
    }

    /// The open table's grid handle, for checking where focus went.
    #[cfg(feature = "trace")]
    pub fn fixture_grid_focus(&self, cx: &App) -> Option<FocusHandle> {
        self.page
            .as_ref()
            .map(|page| page.grid.read(cx).focus_handle(cx))
    }

    /// The result of read `id` arrived. Only the read in flight is applied:
    /// one that was abandoned, by a disconnect, an eviction or the end of its
    /// session, is late and changes nothing. After a Stop, rows that arrived
    /// anyway are not shown: the user asked for them not to be.
    fn complete_read(
        &mut self,
        id: ReadId,
        result: Result<Arc<TablePage>, ReadError>,
        sent: Option<Sent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.reads.finish(id) {
            Finish::Late => {}
            Finish::Apply => {
                if let Some(sent) = sent
                    && self
                        .flow
                        .read_landed(self.session.as_ref(), &result, sent, Instant::now())
                {
                    self.keep_swept(window, cx);
                }
                self.apply_page(result, None, window, cx)
            }
            Finish::AfterStop => match result {
                Ok(_) => self.read_stopped(ReadKind::Stopped, cx),
                Err(error) => self.apply_page(Err(error), None, window, cx),
            },
        }
    }

    /// Asks the read in flight to stop on the server. Repeated requests, and
    /// requests with nothing to stop, do nothing. The session stays open if
    /// the server confirms; see `cancel`.
    pub fn stop_read(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.reads.active()
            && self.reads.request_stop(id)
        {
            crate::metrics::mark("postgres stop requested");
            cx.notify();
        }
    }

    /// A read ended without rows, and the session recovered: say why, keep
    /// the rows already on screen, and let the window give the grid its
    /// focus back.
    fn read_stopped(&mut self, kind: ReadKind, cx: &mut Context<Self>) {
        self.view_pending = false;
        self.view_pending_announce = false;
        self.outcome = Some(kind);
        let grid = self
            .page
            .as_ref()
            .map(|page| page.grid.read(cx).focus_handle(cx));
        cx.emit(PaneEvent::PageSettled(grid));
        cx.notify();
    }

    /// Reads the open table again after a read that did not finish.
    fn retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.selected_table {
            let ask = self
                .page
                .as_ref()
                .and_then(|page| page.paging.ask(Step::Refresh))
                .unwrap_or_else(|| self.open_ask(index));
            // A Refresh asks for the page's own view (`Paging`'s), so a
            // retry never drops a filter or sort.
            self.load_page(index, ask, How::Retry, window, cx);
        }
    }

    /// Shows a read's rows in the grid, keeping its selection, focus and
    /// column widths, or says why there are none.
    /// `landed`: what a read of the key the cache found the page under
    /// would have reported (see `flow::adjacent`).
    fn apply_page(
        &mut self,
        result: Result<Arc<TablePage>, ReadError>,
        landed: Option<super::keyset::Landed>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.view_pending = false;
        let announce = std::mem::take(&mut self.view_pending_announce);
        if let Err(error) = &result {
            self.filter_settled(Some(&error.message), window, cx);
        }
        match result {
            Ok(page) => {
                crate::metrics::mark("postgres page ready");
                self.view_note = None;
                if self
                    .sort_editor
                    .as_ref()
                    .is_some_and(|editor| !page.meta().same_as(editor.read(cx).meta()))
                {
                    self.close_sort(window, cx);
                }
                if self.filter_editor_is_stale(page.meta(), cx) {
                    self.close_filter(window, cx);
                }
                self.view_announcement = if announce {
                    sorting::announcement(page.view.ordering.keys(), page.meta(), page.ordered)
                } else {
                    String::new()
                };
                if let Some(key) = self.selected_table.and_then(|index| self.table_key(index)) {
                    if page.view == ViewRequest::default() {
                        self.views.remove(&key);
                    } else {
                        self.views.insert(key, page.view.clone());
                    }
                }
                let paging = Paging::after_read_as(
                    self.page.as_ref().map(|view| &view.paging),
                    &page,
                    landed,
                );
                let shown = page.clone();
                let page = PlacedPage::new(page, paging.position());
                let grid = if let Some(previous) = &self.page {
                    previous
                        .grid
                        .update(cx, |grid, cx| grid.replace_page(page, cx));
                    previous.grid.clone()
                } else {
                    let grid = cx.new(|cx| GridPane::from_source(page, window, cx));
                    let pane = cx.entity().downgrade();
                    grid.update(cx, |grid, cx| {
                        grid.set_on_sort(
                            Rc::new(move |col, shift, window, cx| {
                                pane.update(cx, |pane, cx| {
                                    pane.header_sort(col, shift, window, cx)
                                })
                                .ok();
                            }),
                            cx,
                        )
                    });
                    grid
                };
                self.page = Some(PageView {
                    grid,
                    paging,
                    shown,
                });
                let grid = self
                    .page
                    .as_ref()
                    .map(|page| page.grid.read(cx).focus_handle(cx));
                cx.emit(PaneEvent::PageSettled(grid));
                self.prefetch_due = true;
                self.filter_settled(None, window, cx);
            }
            Err(error) if problem::read_ends_session(error.kind) => {
                cx.emit(PaneEvent::PageSettled(None));
                self.stop(error.kind, window, cx);
            }
            Err(error) if matches!(error.kind, ReadKind::Rejected | ReadKind::InvalidView) => {
                cx.emit(PaneEvent::PageSettled(None));
                self.error = Some(error.message);
            }
            // Stopped, timed out or cancelled by the server, and recovered.
            Err(error) => self.read_stopped(error.kind, cx),
        }
        cx.notify();
    }

    /// A button in a state card. `Dialog` opens the connection dialog;
    /// `Connect` tries the saved settings again.
    fn action(
        &self,
        id: &'static str,
        label: &'static str,
        primary: bool,
        then: Then,
        cx: &mut Context<Self>,
    ) -> Button {
        let button = Button::new(id).label(label);
        let button = if primary { button.primary() } else { button };
        button.on_click(cx.listener(move |pane, _, window, cx| match then {
            Then::Dialog => pane.open_connect_dialog(window, cx),
            Then::Connect => pane.connect(window, cx),
        }))
    }

    /// What a pane shows while it has no live session: the tables it had last
    /// time, if any, and what the connection is doing about it. A manual
    /// pane and a saved project share the cards; they differ in what the
    /// buttons do.
    fn render_not_connected(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let host = self.form.host.read(cx).value();
        let user = self.form.user.read(cx).value();
        let saved_project = self.profile_id.is_some();
        let warn = |glyph: IconName| icon(glyph).size(px(24.)).text_color(theme.warning);
        let quiet = |glyph: IconName| icon(glyph).size(px(24.)).text_color(theme.muted_foreground);

        let banner = self.saved.as_ref().map(|saved| {
            let when = crate::supabase::accounts::ago(now(), saved.at);
            let text = match self.link {
                Link::Connecting { .. } => format!("Connecting. Showing tables from {when}."),
                Link::Offline { .. } => format!("Offline. Showing saved table names from {when}."),
                _ => format!("Not connected. Showing saved table names from {when}."),
            };
            Alert::info("project-cached", text).banner()
        });

        let reconnect = if saved_project {
            Then::Connect
        } else {
            Then::Dialog
        };
        let failed = self.failure;
        let card = match self.link {
            Link::Connecting { attempts } => notice(
                Spinner::new(),
                format!("Connecting to {host}…"),
                "Waiting for the server to answer.",
                (attempts > 0).then(|| format!("Attempt {}", attempts + 1).into()),
                div(),
                cx,
            ),
            Link::NeedsPassword => notice(
                warn(IconName::Lock),
                failed.map_or("Database password needed", |p| p.what.trim_end_matches('.')),
                failed.map_or_else(
                    || format!("Enter the password for {user} on {host}."),
                    |p| p.next.to_owned(),
                ),
                None,
                self.action(
                    "project-password",
                    "Enter password…",
                    true,
                    Then::Dialog,
                    cx,
                ),
                cx,
            ),
            Link::Offline { retry_at, .. } => {
                let lost = self
                    .stopped
                    .as_ref()
                    .filter(|stopped| matches!(stopped.kind, ReadKind::Lost));
                let (title, detail) = match (lost, failed) {
                    (Some(_), _) => {
                        let read = problem::read_problem(ReadKind::Lost);
                        (read.title.to_owned(), read.detail.text())
                    }
                    (None, Some(p)) => (p.what.trim_end_matches('.').to_owned(), p.next.to_owned()),
                    (None, None) => (format!("Could not reach {host}."), String::new()),
                };
                let wait = (retry_at - now()).max(0);
                let timing = saved_project.then(|| {
                    if self.active {
                        format!("Trying again in {wait} s")
                    } else {
                        "Will try again when you switch to this project.".to_owned()
                    }
                    .into()
                });
                notice(
                    warn(IconName::TriangleAlert),
                    title,
                    detail,
                    timing,
                    h_flex()
                        .gap(px(space::S))
                        .child(self.action(
                            "project-retry",
                            match (saved_project, lost.is_some()) {
                                (true, _) => "Retry now",
                                (false, true) => "Reconnect",
                                (false, false) => "Connect…",
                            },
                            true,
                            reconnect,
                            cx,
                        ))
                        .when(saved_project, |row| {
                            row.child(self.action(
                                "project-edit",
                                "Edit connection…",
                                false,
                                Then::Dialog,
                                cx,
                            ))
                        }),
                    cx,
                )
            }
            Link::Misconfigured => notice(
                warn(IconName::TriangleAlert),
                failed.map_or("The connection settings need a change.", |p| {
                    p.what.trim_end_matches('.')
                }),
                failed.map_or_else(String::new, |p| p.next.to_owned()),
                Some("Trying again with the same settings will not help.".into()),
                self.action("project-edit", "Edit connection…", true, Then::Dialog, cx),
                cx,
            ),
            Link::Idle | Link::Online => match &self.stopped {
                Some(stopped) => {
                    let read = problem::read_problem(stopped.kind);
                    notice(
                        warn(IconName::TriangleAlert),
                        read.title,
                        read.detail.text(),
                        stopped
                            .table
                            .as_ref()
                            .map(|table| format!("While reading {table}").into()),
                        self.action("project-reconnect", read.action, true, reconnect, cx),
                        cx,
                    )
                }
                None if saved_project => notice(
                    quiet(IconName::Database),
                    "Not connected",
                    format!("{user} on {host}"),
                    None,
                    self.action("project-connect", "Connect", true, Then::Connect, cx),
                    cx,
                ),
                None => notice(
                    quiet(IconName::Database),
                    "Connect to a PostgreSQL server",
                    "Read-only. The server's identity is verified before anything is read.",
                    None,
                    self.action(
                        "connect-open",
                        "Connect PostgreSQL…",
                        true,
                        Then::Dialog,
                        cx,
                    ),
                    cx,
                ),
            },
        };

        v_flex()
            .size_full()
            .min_h_0()
            .children(banner)
            .child(div().flex_1().min_w_0().child(card))
    }

    fn sort_overlay(editor: Entity<sort_editor::SortEditor>) -> impl IntoElement {
        deferred(
            h_flex()
                .absolute()
                .top(px(space::S))
                .bottom(px(space::S))
                .left(px(space::M))
                .right(px(space::M))
                .items_start()
                .justify_end()
                .child(editor),
        )
        .with_priority(1)
    }

    /// The work area of a live session: the open table, or a state that says
    /// why there is none. The table list, its path, paging and connection
    /// details belong to the window around it (see `catalog` and `status`).
    fn render_session(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let quiet = |glyph: IconName| icon(glyph).size(px(24.)).text_color(theme.muted_foreground);
        let body = match &self.page {
            // The read worked and the table has nothing to show. Not a failure.
            Some(page) if page.paging.rows() == 0 => {
                let (title, detail) = page.paging.empty_reason();
                let filtered = page.shown.view.filter.is_some();
                let (title, detail) = if filtered && page.paging.at_start() {
                    (
                        "No rows match this filter",
                        "The read succeeded. The table may have rows; change or clear the filter to see them.",
                    )
                } else {
                    (title, detail)
                };
                let notice =
                    notice(
                        quiet(if filtered {
                            IconName::ListFilter
                        } else {
                            IconName::Table
                        }),
                        title,
                        detail,
                        None,
                        h_flex()
                            .gap(px(space::S))
                            .children(filtered.then(|| {
                                Button::new("clear-filter-empty")
                                    .label("Clear filter")
                                    .disabled(self.busy() || self.filter_open())
                                    .on_click(cx.listener(|pane, _, window, cx| {
                                        pane.clear_filter(window, cx)
                                    }))
                            }))
                            .child(
                                Button::new("refresh-empty")
                                    .label("Refresh")
                                    .disabled(self.busy())
                                    .on_click(
                                        cx.listener(|pane, _, window, cx| pane.refresh(window, cx)),
                                    ),
                            ),
                        cx,
                    )
                    .flex_1();
                v_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .children(self.filter_bar(FILTER_BAR_CHARS, cx))
                    .child(notice)
                    .children(self.sort_editor.clone().map(Self::sort_overlay))
                    .children(self.filter_editor.clone().map(Self::filter_overlay))
                    .into_any_element()
            }
            Some(page) => {
                // A change of view keeps the old rows on screen, dimmed,
                // until the new first page lands.
                let pending = self.view_pending && self.busy();
                let sorting = self.sort_editor.clone();
                v_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .children(self.filter_bar(FILTER_BAR_CHARS, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .when(pending, |grid| grid.opacity(0.55))
                            .child(page.grid.clone()),
                    )
                    .when(pending, |area| {
                        area.child(
                            h_flex()
                                .absolute()
                                .top(px(space::M))
                                .left_0()
                                .right_0()
                                .justify_center()
                                .child(
                                    h_flex()
                                        .gap(px(space::S))
                                        .items_center()
                                        .px(px(space::M))
                                        .py(px(space::XS))
                                        .rounded(px(size::RADIUS))
                                        .border_1()
                                        .border_color(theme.border)
                                        .bg(theme.popover)
                                        .text_size(px(text::BODY))
                                        .child(Spinner::new())
                                        .child("Applying the new view…"),
                                ),
                        )
                    })
                    .children(sorting.map(Self::sort_overlay))
                    .children(self.filter_editor.clone().map(Self::filter_overlay))
                    .into_any_element()
            }
            None if self.reads.is_stopping() => notice(
                Spinner::new(),
                "Stopping the read…",
                "Waiting for PostgreSQL to confirm. The connection stays open.",
                None,
                div(),
                cx,
            )
            .flex_1()
            .into_any_element(),
            None if !self.busy()
                && let Some(kind) = self.outcome =>
            {
                let read = problem::read_problem(kind);
                notice(
                    quiet(IconName::Table),
                    read.title,
                    read.detail.text(),
                    None,
                    Button::new("read-retry")
                        .label(read.action)
                        .on_click(cx.listener(|pane, _, window, cx| pane.retry(window, cx))),
                    cx,
                )
                .flex_1()
                .into_any_element()
            }
            None if self.busy() => notice(
                Spinner::new(),
                "Loading rows…",
                "Waiting for PostgreSQL to return the first page.",
                None,
                div(),
                cx,
            )
            .flex_1()
            .into_any_element(),
            None if self.session.as_ref().is_some_and(|s| s.tables.is_empty()) => notice(
                quiet(IconName::Table),
                "No readable tables",
                "This role cannot read any table in the visible schemas. Ask for SELECT on a \
                 table, or connect with another role.",
                None,
                div(),
                cx,
            )
            .flex_1()
            .into_any_element(),
            None => notice(
                quiet(IconName::Table),
                "No table selected",
                "Choose a table in the list to read its rows.",
                None,
                div(),
                cx,
            )
            .flex_1()
            .into_any_element(),
        };
        let kept_rows = self.view_note.clone().map(SharedString::from).or_else(|| {
            self.outcome
                .filter(|_| self.page.is_some())
                .map(|kind| SharedString::from(problem::kept_rows_note(kind)))
                .or_else(|| {
                    self.page
                        .as_ref()
                        .and_then(|page| page.paging.note())
                        .map(Into::into)
                })
        });
        v_flex()
            .size_full()
            .children(
                self.keychain_status
                    .map(|status| div().px_3().py_1().text_sm().child(status)),
            )
            .children(kept_rows.map(|note| {
                div()
                    .px_3()
                    .py_1()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(note)
            }))
            .child(body)
            .child(
                LiveRegion::new("view-announcement", self.view_announcement.clone())
                    .absolute()
                    .size_0()
                    .overflow_hidden(),
            )
    }
}

/// What a state card's button does.
#[derive(Clone, Copy)]
enum Then {
    Dialog,
    Connect,
}

/// What the connection fixture reads from a pane: everything a person could
/// see or feel, and nothing secret.
#[cfg(feature = "trace")]
pub struct FixtureState {
    pub failure: Option<Problem>,
    pub field_errors: Vec<Field>,
    pub busy: bool,
    pub connecting: bool,
    pub stopping: bool,
    pub link: Link,
    pub dialog: bool,
    pub connected: bool,
    pub stopped: Option<ReadKind>,
    pub stopped_table: Option<String>,
    pub host: String,
    pub port: String,
    pub database: String,
    pub user: String,
    pub password_chars: usize,
    /// Identifies the password field: a new one means a fresh edit history.
    pub password_field: EntityId,
    pub error: Option<String>,
    pub tables: usize,
    pub open_table: bool,
    pub rows: Option<usize>,
}

#[cfg(feature = "trace")]
impl PostgresPane {
    /// Opens table `index` (`offset` 0), or reads its OFFSET preview from
    /// row `offset`, as the fixture's steps name pages.
    pub fn load_at(
        &mut self,
        index: usize,
        offset: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ask = if offset == 0 {
            PageAsk::new(Target::Open, ViewRequest::default())
        } else {
            PageAsk::offset(offset)
        };
        self.load_page(index, ask, How::Open, window, cx);
    }

    #[cfg(feature = "trace")]
    pub fn fixture_clear_sort(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_view(ViewRequest::default(), window, cx);
    }

    #[cfg(feature = "trace")]
    pub fn fixture_sort_draft_column(&self, cx: &App) -> Option<i16> {
        self.sort_editor
            .as_ref()?
            .read(cx)
            .draft()
            .first()
            .map(|key| key.attnum)
    }

    #[cfg(feature = "trace")]
    pub fn fixture_add_sort_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = &self.sort_editor {
            editor.update(cx, |editor, cx| editor.add(window, cx));
        }
    }

    #[cfg(feature = "trace")]
    pub fn fixture_sort_reads(&self) -> (u64, u64) {
        let nav = self.flow.navigation();
        (nav.reads, nav.prefetches)
    }

    /// Fills the draft and changes its first NULL placement for the sort gallery.
    #[cfg(feature = "trace")]
    pub fn fixture_draft_sort(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.sort_editor.clone() {
            editor.update(cx, |editor, cx| {
                for _ in editor.draft().len()..super::keyset::MAX_SORT_KEYS {
                    editor.add(window, cx);
                }
                editor.toggle_nulls(0, cx);
            });
        }
    }

    /// What navigation did, prefetches in flight, and this project's cache.
    pub(super) fn fixture_navigation(&self) -> (Navigation, usize, page_cache::Stats) {
        (
            self.flow.navigation(),
            self.flow.in_flight(),
            self.flow.cache_stats(),
        )
    }

    /// Empties this project's page cache, so the next request reads.
    pub fn fixture_forget_pages(&mut self) {
        self.flow.forget_pages();
    }

    /// The app's cache: every project's bytes, and the most they held.
    pub(super) fn fixture_cache_total() -> (usize, usize) {
        let cache = page_cache::shared();
        (cache.total_bytes(), cache.peak_bytes())
    }

    /// The open page's first row number (from 0) and its row count.
    pub fn fixture_place(&self) -> Option<(Option<usize>, usize)> {
        let paging = &self.page.as_ref()?.paging;
        Some((paging.position(), paging.rows()))
    }

    pub fn fixture_state(&self, cx: &App) -> FixtureState {
        FixtureState {
            failure: self.failure,
            field_errors: self.field_errors.iter().map(|(field, _)| *field).collect(),
            busy: self.busy(),
            connecting: self.status().connecting,
            stopping: self.reads.is_stopping(),
            link: self.link,
            dialog: self.dialog_open(),
            connected: self.session.is_some(),
            stopped: self.stopped.as_ref().map(|stopped| stopped.kind),
            stopped_table: self
                .stopped
                .as_ref()
                .and_then(|stopped| stopped.table.clone()),
            host: self.form.host.read(cx).value().to_string(),
            port: self.form.port.read(cx).value().to_string(),
            database: self.form.database.read(cx).value().to_string(),
            user: self.form.user.read(cx).value().to_string(),
            password_chars: self.form.password.read(cx).value().chars().count(),
            password_field: self.form.password.entity_id(),
            error: self.error.clone(),
            tables: self.session.as_ref().map_or(0, |s| s.tables.len()),
            open_table: self.page.is_some(),
            rows: self.page.as_ref().map(|page| page.paging.rows()),
        }
    }

    /// Types into the form, as a person would, without connecting.
    pub fn fixture_fill(
        &mut self,
        fields: [(Field, &str); 6],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for (field, value) in fields {
            self.form
                .input(field)
                .update(cx, |state, cx| state.set_value(value, window, cx));
        }
        cx.notify();
    }

    /// The field that has focus, if one does.
    pub fn fixture_focused_field(&self, window: &Window, cx: &App) -> Option<Field> {
        [
            Field::Host,
            Field::Port,
            Field::Database,
            Field::User,
            Field::Password,
            Field::CaFile,
        ]
        .into_iter()
        .find(|field| {
            self.form
                .input(*field)
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        })
    }

    pub fn fixture_submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.connect(window, cx);
    }

    /// Presses the dialog's Cancel button.
    pub fn fixture_cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_dialog(window, cx);
    }

    /// Ends the session as a failed read would, to look at what it leaves.
    pub fn fixture_stop(&mut self, kind: ReadKind, window: &mut Window, cx: &mut Context<Self>) {
        self.stop(kind, window, cx);
    }
}

/// What the shell runs after a table is chosen from the drawer.
pub type OnOpen = Rc<dyn Fn(&mut Window, &mut App)>;

/// The toolbar's button for ending the session, or cancelling one being
/// opened. A read in flight has its own Stop button (`Status::reading`).
pub fn stop_label(connecting: bool) -> &'static str {
    if connecting { "Cancel" } else { "Disconnect" }
}

/// What the window around a project needs from its pane: the table list,
/// the open table and the figures for the status bar.
pub struct Status {
    /// What the open table's sort and filter look like in the toolbar.
    pub view: Option<ViewStatus>,
    /// "Verified TLS · role" while a session is live.
    pub connection: Option<String>,
    pub busy: bool,
    /// A connection attempt is in flight and there is no session yet:
    /// Cancel ends it.
    pub connecting: bool,
    /// A page read is in flight and can be stopped on the server.
    pub reading: bool,
    /// A stop was requested and the server has not confirmed it yet.
    pub stopping: bool,
    /// A note about the rows on screen.
    pub caption: Option<&'static str>,
    pub pages: Option<Pages>,
    /// Whether the open table can be reloaded.
    pub can_refresh: bool,
    /// A manual connection that could be kept as a project.
    pub can_save: bool,
    /// Whether there is a session to close.
    pub can_disconnect: bool,
}

/// The toolbar's Sort control.
pub struct ViewStatus {
    /// Columns sorted.
    pub sorted: usize,
    /// The sort popover is open.
    pub open: bool,
    /// The popover can open: a table is open and nothing is reading.
    pub can_edit: bool,
    /// Conditions in the filter in force.
    pub filtered: usize,
    /// The filter popover is open.
    pub filter_open: bool,
}

pub struct Pages {
    pub label: String,
    /// Previous and next are shown only when the table has a stable order.
    pub paged: bool,
    /// First and last are shown only when the table is paged by keyset.
    pub ends: bool,
    pub can_go_first: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub can_go_last: bool,
    pub limit_reached: bool,
}

impl PostgresPane {
    pub fn status(&self) -> Status {
        let connection = self
            .session
            .as_ref()
            .map(|session| format!("Verified TLS · {}", session.role));
        let busy = self.busy();
        let pages = self.page.as_ref().map(|page| {
            let paging = &page.paging;
            let can = |step| !busy && paging.can(step);
            Pages {
                label: paging.label(),
                paged: paging.paged(),
                ends: paging.has_ends(),
                can_go_first: can(Step::First) && !paging.at_start(),
                can_go_back: can(Step::Previous),
                can_go_forward: can(Step::Next),
                can_go_last: can(Step::Last) && !paging.at_end(),
                limit_reached: paging.preview_limit_reached(),
            }
        });
        let stopping = self.reads.is_stopping();
        let view = self.page.as_ref().map(|page| ViewStatus {
            sorted: page.shown.view.ordering.keys().len(),
            open: self.sort_open(),
            can_edit: !busy && self.session.is_some(),
            filtered: page
                .shown
                .view
                .filter
                .as_deref()
                .map_or(0, |filter| filter.condition_count()),
            filter_open: self.filter_open(),
        });
        Status {
            view,
            caption: match (&self.session, busy, &self.page) {
                (None, ..) => None,
                (_, true, _) if stopping => Some("Stopping…"),
                (_, true, _) => Some("Loading rows…"),
                _ => None,
            },
            connection,
            busy,
            connecting: self.connecting.is_some(),
            reading: self.reads.is_pending() && !stopping,
            stopping,
            pages,
            // A page whose edges have no cursors cannot be refreshed in
            // place; the page note says so (`Paging::note`).
            can_refresh: self.session.is_some()
                && !busy
                && self.selected_table.is_some()
                && self
                    .page
                    .as_ref()
                    .is_none_or(|page| page.paging.can(Step::Refresh)),
            can_save: self.session.is_some() && self.profile_id.is_none(),
            can_disconnect: self.session.is_some() || busy,
        }
    }

    pub fn link(&self) -> Link {
        self.link
    }

    /// The schema and name of the open table.
    pub fn open_table(&self) -> Option<(&str, &str)> {
        let table = self.session.as_ref()?.tables.get(self.selected_table?)?;
        Some((table.schema(), table.name()))
    }

    pub fn selected_value(&self, cx: &App) -> Option<Entity<GridStatus>> {
        self.page.as_ref()?.grid.read(cx).selected_value()
    }

    /// Reloads the open table where the reader is: from the first row on
    /// screen, so the page stays where it was.
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let (Some(index), Some(page)) = (self.selected_table, &self.page)
            && let Some(ask) = page.paging.ask(Step::Refresh)
        {
            self.load_page(index, ask, How::Step(Step::Refresh), window, cx);
        }
    }

    #[cfg(feature = "trace")]
    pub fn step_page(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let step = if forward { Step::Next } else { Step::Previous };
        self.go(step, window, cx);
    }

    /// Moves to another page of the open table, keeping the grid focused.
    /// The page on screen stays until the new one arrives; nothing starts
    /// while a read is in flight, so no answer can replace a newer one.
    pub fn go(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        if let (Some(index), Some(page)) = (self.selected_table, &self.page)
            && let Some(ask) = page.paging.ask(step)
        {
            window.focus(&page.grid.read(cx).focus_handle(cx), cx);
            self.load_page(index, ask, How::Step(step), window, cx);
        }
    }

    /// Ends the session, or cancels one being opened.
    pub fn close_session(&mut self, cx: &mut Context<Self>) {
        self.disconnect(cx);
    }

    /// Asks the app to keep this manual connection as a project.
    pub fn request_save(&mut self, cx: &mut Context<Self>) {
        if self.profile_id.is_none()
            && let Ok(endpoint) = self.form.endpoint(cx)
        {
            cx.emit(PaneEvent::Save(endpoint));
        }
    }

    /// Whether a session is open.
    pub fn is_connected(&self) -> bool {
        self.session.is_some()
    }

    /// Whether this is the manual pane with nothing to show: no session and
    /// no table list from an earlier one. Once it has been connected, the
    /// list stays, marked as saved, like a saved project's.
    pub fn is_form(&self) -> bool {
        self.session.is_none() && self.profile_id.is_none() && self.saved.is_none()
    }
}

impl Render for PostgresPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The page drawn now is presented by the next frame: a prefetch
        // starts then, never before the page is on screen, and never for a
        // pane that is not drawn.
        if std::mem::take(&mut self.prefetch_due) {
            cx.on_next_frame(window, |pane, window, cx| pane.prefetch(window, cx));
        }
        if let Some(id) = &self.profile_id {
            // Names this project and the tables on screen, so a benchmark can
            // tell the right content from any other frame.
            crate::metrics::drawn(|| {
                let tables = match &self.session {
                    Some(session) => session.tables.len(),
                    None => self.saved.as_ref().map_or(0, |s| s.snapshot.tables.len()),
                };
                format!("project|{id}|{tables}")
            });
        }
        #[cfg(feature = "trace")]
        crate::metrics::drawn(|| {
            format!(
                "sort-pane|{}|{}|{}",
                self.sort_open(),
                self.view_pending,
                self.applied_view().ordering.keys().len()
            )
        });
        #[cfg(feature = "trace")]
        crate::metrics::drawn(|| {
            format!(
                "filter-pane|{}|{}|{}",
                self.filter_open(),
                self.view_pending,
                self.applied_view()
                    .filter
                    .as_deref()
                    .map_or(0, |f| f.condition_count())
            )
        });
        let content = match &self.session {
            Some(_) => self.render_session(cx).into_any_element(),
            None => self.render_not_connected(cx).into_any_element(),
        };
        // A state card already says why there is no session.
        let shows_card = self.session.is_some();
        v_flex()
            .size_full()
            .min_h_0()
            .min_w_0()
            .children(self.error.as_ref().filter(|_| shows_card).map(|error| {
                div()
                    .px_3()
                    .py_2()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(error.clone())
            }))
            .child(div().flex_1().min_h_0().min_w_0().child(content))
    }
}

#[cfg(test)]
mod stop_label_tests {
    use super::stop_label;

    #[test]
    fn only_a_connection_attempt_is_cancelled() {
        assert_eq!(stop_label(true), "Cancel");
        assert_eq!(stop_label(false), "Disconnect");
    }
}
