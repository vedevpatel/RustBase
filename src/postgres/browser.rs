use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputContentType, InputState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tokio_util::task::AbortOnDropHandle;

use crate::grid::{GridPane, GridSource};

use super::connection::{
    self, ConnectError, ConnectKind, Endpoint, Password, ReadError, Session, TablePage, TableRef,
};
use crate::supabase::cache::{CachedTable, CatalogSnapshot};
use crate::supabase::credentials::SecretStore as _;
use crate::supabase::keychain::AppSecrets;
use crate::supabase::store::{Profile, now};
use crate::supabase::workspace::Link;

#[cfg(feature = "trace")]
mod fixture;
#[cfg(feature = "trace")]
pub use fixture::run_fixture;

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

    fn endpoint(&self, cx: &App) -> Result<Endpoint, String> {
        let port = self
            .port
            .read(cx)
            .value()
            .trim()
            .parse()
            .map_err(|_| "Enter a port from 1 to 65535.".to_string())?;
        let ca = self.ca_file.read(cx).value();
        let endpoint = Endpoint {
            host: self.host.read(cx).value().trim().to_owned(),
            port,
            database: self.database.read(cx).value().to_string(),
            user: self.user.read(cx).value().to_string(),
            ca_file: (!ca.is_empty()).then(|| PathBuf::from(ca.as_ref())),
        };
        endpoint.validate()?;
        Ok(endpoint)
    }
}

/// What the last failure means for the user, from the typed error kind.
fn link_hint(link: Link) -> Option<&'static str> {
    match link {
        Link::NeedsPassword => Some("Check the user and password, then connect again."),
        Link::Misconfigured => Some("Check the address, database name and certificate."),
        Link::Offline { .. } => Some("The server could not be reached. Connect to try again."),
        Link::Idle | Link::Connecting { .. } | Link::Online => None,
    }
}

fn password_input(window: &mut Window, cx: &mut Context<InputState>) -> InputState {
    InputState::new(window, cx)
        .masked(true)
        .placeholder("Leave blank to use a saved password")
}

struct PageView {
    grid: Entity<GridPane>,
    offset: usize,
    rows: usize,
    limit: usize,
    has_more: bool,
    ordered: bool,
    preview_limit_reached: bool,
}

/// Tables seen the last time this project was online.
struct Saved {
    snapshot: Arc<CatalogSnapshot>,
    /// Unix seconds.
    at: i64,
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
}

impl EventEmitter<PaneEvent> for PostgresPane {}

pub struct PostgresPane {
    form: ConnectionForm,
    session: Option<Session>,
    pending: Option<Task<()>>,
    connection_watch: Option<Task<()>>,
    generation: u64,
    selected_table: Option<usize>,
    page: Option<PageView>,
    error: Option<String>,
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
    cached_scroll: UniformListScrollHandle,
    /// The rows of the cached list built for the last frame, and the label
    /// of the last of them, for the fixture.
    #[cfg(feature = "trace")]
    cached_built: Rc<std::cell::RefCell<(std::ops::Range<usize>, String)>>,
}

/// Height of one row in the cached table list.
const CACHED_ROW: f32 = 28.;

impl PostgresPane {
    /// How many tables the cached list holds, the rows it built for the last
    /// frame and the label of the last of them.
    #[cfg(feature = "trace")]
    pub fn cached_list(&self) -> (usize, std::ops::Range<usize>, String) {
        let count = self.saved.as_ref().map_or(0, |s| s.snapshot.tables.len());
        let (range, last) = self.cached_built.borrow().clone();
        (count, range, last)
    }

    /// Label of table `index` in the cached list.
    #[cfg(feature = "trace")]
    pub fn cached_label(&self, index: usize) -> Option<String> {
        let table = self.saved.as_ref()?.snapshot.tables.get(index)?;
        Some(format!("{}.{}", table.schema, table.name))
    }

    /// Scrolls the cached list so `index` is in view.
    #[cfg(feature = "trace")]
    pub fn scroll_cached_to(&mut self, index: usize, cx: &mut Context<Self>) {
        self.cached_scroll
            .scroll_to_item(index, ScrollStrategy::Bottom);
        cx.notify();
    }

    /// The manual connection form, for any PostgreSQL server.
    pub fn new(secrets: Rc<AppSecrets>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            form: ConnectionForm::new(window, cx),
            session: None,
            pending: None,
            connection_watch: None,
            generation: 0,
            selected_table: None,
            page: None,
            error: None,
            link: Link::Idle,
            keychain_status: None,
            secrets,
            profile_id: None,
            require_password: false,
            active: false,
            editing: false,
            saved: None,
            ticker: None,
            cached_scroll: UniformListScrollHandle::new(),
            #[cfg(feature = "trace")]
            cached_built: Rc::default(),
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
        }
        cx.notify();
    }

    fn connect_if_due(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.profile_id.is_some()
            && self.active
            && self.session.is_none()
            && self.pending.is_none()
            && self.link.due(now())
        {
            self.connect(window, cx);
        } else if self.active && matches!(self.link, Link::Offline { .. }) {
            self.start_ticker(window, cx);
        }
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
                    if pane.active
                        && pane.session.is_none()
                        && pane.pending.is_none()
                        && now() >= retry_at
                    {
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
        if self.pending.is_some() || self.session.is_some() {
            return;
        }
        let (endpoint, runtime) = match self
            .form
            .endpoint(cx)
            .and_then(|endpoint| connection::runtime().map(|runtime| (endpoint, runtime)))
        {
            Ok(value) => value,
            Err(message) => {
                self.error = Some(message);
                cx.notify();
                return;
            }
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
        self.keychain_status = None;
        self.editing = false;
        self.link.connecting();
        self.publish(cx);
        let generation = self.generation;
        crate::metrics::mark("postgres connect requested");
        self.pending = Some(cx.spawn_in(window, async move |this, cx| {
            let result = async {
                let password = if password.is_empty() {
                    match secrets.read(&key).await {
                        Ok(Some((account, secret))) => {
                            if account != user {
                                return Err(ConnectError::new(
                                    ConnectKind::Auth,
                                    "The saved password belongs to another user.",
                                ));
                            }
                            Password::new(secret.to_vec())
                        }
                        Ok(None) => password,
                        Err(_) => {
                            return Err(ConnectError::new(
                                ConnectKind::Auth,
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
                pane.pending = None;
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
                        pane.saved = Some(Saved {
                            snapshot: Arc::new(snapshot.clone()),
                            at: now(),
                        });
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
                                    pane.disconnect(cx);
                                    pane.link.lost(now());
                                    pane.link_changed(window, cx);
                                    pane.error = Some("The PostgreSQL connection was lost.".into());
                                }
                            });
                        }));
                    }
                    Err(error) => {
                        pane.link.failed(error.kind.into(), now());
                        pane.link_changed(window, cx);
                        pane.error = Some(error.message);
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
        self.ticker.is_some() || self.pending.is_some() || self.session.is_some()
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
        self.pending = None;
        self.connection_watch = None;
        self.session = None;
        self.ticker = None;
        self.link.evicted();
    }

    fn disconnect(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.pending = None;
        self.connection_watch = None;
        self.session = None;
        self.selected_table = None;
        self.page = None;
        self.error = None;
        self.link.reset();
        self.keychain_status = None;
        self.ticker = None;
        self.publish(cx);
        cx.notify();
    }

    fn load_page(
        &mut self,
        index: usize,
        offset: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.session.as_ref().filter(|_| self.pending.is_none()) else {
            return;
        };
        let Some(table) = session.tables.get(index).cloned() else {
            return;
        };
        let runtime = match connection::runtime() {
            Ok(runtime) => runtime,
            Err(message) => {
                self.error = Some(message);
                cx.notify();
                return;
            }
        };
        let reader = session.reader.clone();
        let generation = self.generation;
        crate::metrics::mark("postgres page requested");
        self.error = None;
        if self.selected_table != Some(index) {
            self.page = None;
        }
        self.selected_table = Some(index);
        self.pending = Some(cx.spawn_in(window, async move |this, cx| {
            let worker = AbortOnDropHandle::new(
                runtime.spawn(async move { reader.load_page(&table, offset).await }),
            );
            let result = worker.await.unwrap_or_else(|_| {
                Err(ReadError::disconnected(
                    "The PostgreSQL read worker stopped.",
                ))
            });
            let _ = cx.update(|window, cx| {
                let _ = this.update(cx, |pane, cx| {
                    pane.finish_page(generation, result, window, cx);
                });
            });
        }));
        cx.notify();
    }

    fn finish_page(
        &mut self,
        generation: u64,
        result: Result<TablePage, ReadError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.generation != generation {
            return;
        }
        match result {
            Ok(page) => {
                crate::metrics::mark("postgres page ready");
                self.page = Some(PageView {
                    offset: page.offset,
                    rows: page.row_count(),
                    limit: page.limit,
                    has_more: page.has_more,
                    ordered: page.ordered,
                    preview_limit_reached: page.preview_limit_reached,
                    grid: cx.new(|cx| GridPane::from_source(page, window, cx)),
                });
            }
            Err(error) => {
                if error.reconnect {
                    self.disconnect(cx);
                    self.link.lost(now());
                    self.link_changed(window, cx);
                    self.error = Some(format!("{} Connect to start a new session.", error.message));
                } else {
                    self.error = Some(error.message);
                }
            }
        }
        self.pending = None;
        cx.notify();
    }

    fn render_form(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let busy = self.pending.is_some();
        let field = |label: &'static str, input: Input| {
            v_flex()
                .gap_1()
                .child(div().text_sm().child(label))
                .child(input.aria_label(label).disabled(busy))
        };
        let password = Input::new(&self.form.password).content_type(InputContentType::Password);

        v_flex()
            .size_full()
            .id("postgres-form")
            .overflow_y_scroll()
            .p_6()
            .child(
                v_flex()
                    .max_w(px(480.))
                    .gap_3()
                    .child(div().text_xl().child("Connect to PostgreSQL"))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(
                                "Read-only connection with certificate and hostname verification.",
                            ),
                    )
                    .children(link_hint(self.link).map(|hint| {
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(hint)
                    }))
                    .child(field("Host", Input::new(&self.form.host)))
                    .child(field("Port", Input::new(&self.form.port)))
                    .child(field("Database", Input::new(&self.form.database)))
                    .child(field("User", Input::new(&self.form.user)))
                    .child(field("Password", password))
                    .child(field(
                        "TLS CA certificate path (optional)",
                        Input::new(&self.form.ca_file),
                    ))
                    .child(
                        Checkbox::new("remember-postgres-password")
                            .label("Save password in the OS keychain")
                            .checked(self.form.remember_password)
                            .disabled(busy)
                            .on_click(cx.listener(|pane, checked: &bool, _, cx| {
                                pane.form.remember_password = *checked;
                                cx.notify();
                            })),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("connect-postgres")
                                    .primary()
                                    .label(if busy { "Connecting…" } else { "Connect" })
                                    .disabled(busy)
                                    .on_click(
                                        cx.listener(|pane, _, window, cx| pane.connect(window, cx)),
                                    ),
                            )
                            .when(busy, |row| {
                                row.child(
                                    Button::new("cancel-postgres").label("Cancel").on_click(
                                        cx.listener(|pane, _, _, cx| pane.disconnect(cx)),
                                    ),
                                )
                            }),
                    ),
            )
    }

    /// What a saved project shows while it has no live session: the tables it
    /// had last time, if any, and what the connection is doing about it.
    fn render_project_status(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let host = self.form.host.read(cx).value();
        let user = self.form.user.read(cx).value();
        let busy = matches!(self.link, Link::Connecting { .. });

        let banner = self.saved.as_ref().map(|saved| {
            let when = crate::supabase::accounts::ago(now(), saved.at);
            let text = match self.link {
                Link::Connecting { .. } => format!("Connecting. Showing tables from {when}."),
                Link::Offline { .. } => format!("Offline. Showing tables from {when}."),
                _ => format!("Not connected. Showing tables from {when}."),
            };
            Alert::info("project-cached", text).banner()
        });

        let tables = self.saved.as_ref().map(|saved| {
            let snapshot = saved.snapshot.clone();
            let count = snapshot.tables.len();
            let list = if count == 0 {
                div()
                    .px_2()
                    .py_1()
                    .text_sm()
                    .text_color(muted)
                    .child("No readable tables")
                    .into_any_element()
            } else {
                // Only the rows in view are built, so a project with hundreds
                // of tables draws as fast as one with a few.
                #[cfg(feature = "trace")]
                let built = self.cached_built.clone();
                uniform_list("project-cached-tables", count, move |range, _, _| {
                    #[cfg(feature = "trace")]
                    if let Some(last) = range.end.checked_sub(1) {
                        let table = &snapshot.tables[last];
                        *built.borrow_mut() =
                            (range.clone(), format!("{}.{}", table.schema, table.name));
                    }
                    range
                        .map(|ix| {
                            let table = &snapshot.tables[ix];
                            div()
                                .id(("cached-table", ix))
                                .h(px(CACHED_ROW))
                                .px_2()
                                .flex()
                                .items_center()
                                .truncate()
                                .text_sm()
                                .text_color(muted)
                                .child(format!("{}.{}", table.schema, table.name))
                        })
                        .collect::<Vec<_>>()
                })
                .track_scroll(&self.cached_scroll)
                .size_full()
                .into_any_element()
            };
            div()
                .w(px(250.))
                .h_full()
                .min_h_0()
                .flex_shrink_0()
                .border_r_1()
                .border_color(theme.border)
                .p_2()
                .child(list)
        });

        let message = self.error.clone();
        let card = match self.link {
            Link::Connecting { attempts } => v_flex()
                .gap_2()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(Spinner::new().small())
                        .child(format!("Connecting to {host}…")),
                )
                .when(attempts > 0, |card| {
                    card.child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(format!("Attempt {}", attempts + 1)),
                    )
                })
                .into_any_element(),
            Link::NeedsPassword => v_flex()
                .gap_3()
                .max_w(px(380.))
                .child(div().text_lg().child("Database password needed"))
                .child(div().text_sm().text_color(muted).child(
                    message.unwrap_or_else(|| format!("Enter the password for {user} on {host}.")),
                ))
                .child(
                    Input::new(&self.form.password)
                        .aria_label("Database password")
                        .content_type(InputContentType::Password),
                )
                .child(
                    Checkbox::new("project-remember-password")
                        .label("Save password in the OS keychain")
                        .checked(self.form.remember_password)
                        .on_click(cx.listener(|pane, checked: &bool, _, cx| {
                            pane.form.remember_password = *checked;
                            cx.notify();
                        })),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("project-connect")
                                .primary()
                                .label("Connect")
                                .on_click(
                                    cx.listener(|pane, _, window, cx| pane.connect(window, cx)),
                                ),
                        )
                        .child(
                            Button::new("project-edit")
                                .label("Edit connection")
                                .on_click(cx.listener(|pane, _, _, cx| {
                                    pane.editing = true;
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element(),
            Link::Offline { retry_at, .. } => {
                let wait = (retry_at - now()).max(0);
                v_flex()
                    .gap_3()
                    .max_w(px(420.))
                    .child(
                        Alert::warning(
                            "project-offline",
                            message.unwrap_or_else(|| format!("Could not reach {host}.")),
                        )
                        .small(),
                    )
                    .child(div().text_sm().text_color(muted).child(if self.active {
                        format!("Trying again in {wait} s")
                    } else {
                        "Will try again when you switch to this project.".to_owned()
                    }))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("project-retry")
                                    .primary()
                                    .label("Retry now")
                                    .on_click(
                                        cx.listener(|pane, _, window, cx| pane.connect(window, cx)),
                                    ),
                            )
                            .child(
                                Button::new("project-edit")
                                    .label("Edit connection")
                                    .on_click(cx.listener(|pane, _, _, cx| {
                                        pane.editing = true;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .into_any_element()
            }
            Link::Misconfigured => v_flex()
                .gap_3()
                .max_w(px(420.))
                .child(
                    Alert::error(
                        "project-misconfigured",
                        message.unwrap_or_else(|| "The connection settings need a change.".into()),
                    )
                    .small(),
                )
                .child(div().text_sm().text_color(muted).child(
                    "Check the address, database name and certificate. Retrying will not help.",
                ))
                .child(
                    h_flex().child(
                        Button::new("project-edit")
                            .primary()
                            .label("Edit connection")
                            .on_click(cx.listener(|pane, _, _, cx| {
                                pane.editing = true;
                                cx.notify();
                            })),
                    ),
                )
                .into_any_element(),
            Link::Idle | Link::Online => v_flex()
                .gap_3()
                .child(div().text_lg().child("Not connected"))
                .child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child(format!("{user} on {host}")),
                )
                .child(
                    h_flex().child(
                        Button::new("project-connect")
                            .primary()
                            .label("Connect")
                            .disabled(busy)
                            .on_click(cx.listener(|pane, _, window, cx| pane.connect(window, cx))),
                    ),
                )
                .into_any_element(),
        };

        v_flex().size_full().min_h_0().children(banner).child(
            h_flex()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .children(tables)
                .child(div().flex_1().min_w_0().p_6().child(card)),
        )
    }

    fn render_session(
        &self,
        session: &Session,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let busy = self.pending.is_some();
        let border = cx.theme().border;
        let table_buttons: Vec<_> =
            session
                .tables
                .iter()
                .enumerate()
                .map(|(index, table)| {
                    Button::new(("postgres-table", index))
                        .small()
                        .ghost()
                        .w_full()
                        .selected(self.selected_table == Some(index))
                        .label(table.label())
                        .disabled(busy)
                        .on_click(cx.listener(move |pane, _, window, cx| {
                            pane.load_page(index, 0, window, cx)
                        }))
                })
                .collect();
        let list = v_flex()
            .id("postgres-tables")
            .min_h_0()
            .overflow_y_scroll()
            .w(px(250.))
            .flex_shrink_0()
            .border_r_1()
            .border_color(border)
            .p_2()
            .when(session.tables.is_empty(), |list| {
                list.child("No readable tables")
            })
            .when(session.catalog_truncated, |list| {
                list.child("Showing the first 1,000 tables")
            })
            .children(table_buttons);
        let body = match self.selected_table {
            Some(index) => self
                .render_table(index, &session.tables[index], cx)
                .into_any_element(),
            None => div()
                .flex_1()
                .p_4()
                .child("Select a table to browse.")
                .into_any_element(),
        };
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .justify_between()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(border)
                    .child(
                        div()
                            .text_sm()
                            .child(format!("Role: {} · Read-only · Verified TLS", session.role)),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .when(self.profile_id.is_none(), |row| {
                                row.child(
                                    Button::new("save-postgres-project")
                                        .small()
                                        .label("Save as project")
                                        .on_click(cx.listener(|pane, _, _, cx| {
                                            if let Ok(endpoint) = pane.form.endpoint(cx) {
                                                cx.emit(PaneEvent::Save(endpoint));
                                            }
                                        })),
                                )
                            })
                            .child(
                                Button::new("disconnect-postgres")
                                    .small()
                                    .label(if busy {
                                        "Cancel and disconnect"
                                    } else {
                                        "Disconnect"
                                    })
                                    .on_click(cx.listener(|pane, _, _, cx| pane.disconnect(cx))),
                            ),
                    ),
            )
            .children(
                self.keychain_status
                    .map(|status| div().px_3().py_1().text_sm().child(status)),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .items_stretch()
                    .child(list)
                    .child(body),
            )
    }

    fn render_table(
        &self,
        index: usize,
        table: &TableRef,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let busy = self.pending.is_some();
        let mut body = v_flex().flex_1().min_h_0().min_w_0();
        let status = if busy {
            "Loading rows…"
        } else {
            "Cells preview up to 512 characters"
        };
        body = body.child(
            v_flex()
                .px_3()
                .py_2()
                .gap_1()
                .child(div().truncate().child(table.label()))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(status),
                ),
        );
        if let Some(page) = &self.page {
            let range = match (page.rows, page.ordered) {
                (0, _) => "No visible rows".into(),
                (rows, false) => format!("{rows} rows · preview without a readable primary key"),
                (rows, true) => format!("Rows {}–{}", page.offset + 1, page.offset + rows),
            };
            let prev = page.offset.saturating_sub(page.limit);
            let next = page.offset + page.limit;
            body = body
                .child(
                    h_flex()
                        .px_3()
                        .pb_2()
                        .gap_2()
                        .child(div().text_sm().child(range))
                        .when(page.preview_limit_reached, |bar| {
                            bar.child(div().text_sm().child("Preview limit reached"))
                        })
                        .when(page.ordered, |bar| {
                            bar.child(
                                Button::new("postgres-previous")
                                    .small()
                                    .label("Previous")
                                    .disabled(busy || page.offset == 0)
                                    .on_click(cx.listener(move |pane, _, window, cx| {
                                        pane.load_page(index, prev, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("postgres-next")
                                    .small()
                                    .label("Next")
                                    .disabled(busy || !page.has_more)
                                    .on_click(cx.listener(move |pane, _, window, cx| {
                                        pane.load_page(index, next, window, cx)
                                    })),
                            )
                        }),
                )
                .child(div().flex_1().min_h_0().min_w_0().child(page.grid.clone()));
        }
        body
    }
}

impl Render for PostgresPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        let content = match &self.session {
            Some(session) => self.render_session(session, cx).into_any_element(),
            None if self.profile_id.is_some() && !self.editing => {
                self.render_project_status(cx).into_any_element()
            }
            None => self.render_form(cx).into_any_element(),
        };
        // The status card already says why a saved project is not connected.
        let shows_card = self.session.is_some() || self.profile_id.is_none() || self.editing;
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
