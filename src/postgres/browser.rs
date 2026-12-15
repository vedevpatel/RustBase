use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputContentType, InputState};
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
use crate::supabase::store::now;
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
}

impl PostgresPane {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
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
        let saved = password.is_empty().then(|| cx.read_credentials(&key));
        self.error = None;
        self.keychain_status = None;
        self.link.connecting();
        let generation = self.generation;
        crate::metrics::mark("postgres connect requested");
        self.pending = Some(cx.spawn_in(window, async move |this, cx| {
            let result = async {
                let password = match saved {
                    Some(saved) => match saved.await {
                        Ok(Some((account, secret))) => {
                            let secret = Password::new(secret);
                            if account != user {
                                return Err(ConnectError::new(
                                    ConnectKind::Auth,
                                    "The saved password belongs to another user.",
                                ));
                            }
                            secret
                        }
                        Ok(None) => password,
                        Err(_) => {
                            return Err(ConnectError::new(
                                ConnectKind::Auth,
                                "Could not read the saved password. Enter it to connect.",
                            ));
                        }
                    },
                    None => password,
                };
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
                    let save = cx.update(|_, cx| cx.write_credentials(&key, &user, &password));
                    drop(password);
                    let saved = match save {
                        Ok(task) => task.await.is_ok(),
                        Err(_) => false,
                    };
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

            let _ = this.update(cx, |pane, cx| {
                if pane.generation != generation {
                    return;
                }
                pane.pending = None;
                match result {
                    Ok((session, ended, status)) => {
                        #[cfg(feature = "trace")]
                        {
                            crate::metrics::mark_at("postgres connected", session.connected_at);
                            crate::metrics::mark_at("postgres catalog ready", session.catalog_ready_at);
                        }
                        pane.session = Some(session);
                        pane.link.connected();
                        pane.keychain_status = status;
                        pane.connection_watch = Some(cx.spawn(async move |this, cx| {
                            if ended.await.is_err() {
                                return;
                            }
                            let _ = this.update(cx, |pane, cx| {
                                if pane.generation == generation {
                                    pane.disconnect(cx);
                                    pane.link.lost(now());
                                    pane.error = Some(
                                        "The PostgreSQL connection was lost. Connect to start a new session.".into(),
                                    );
                                }
                            });
                        }));
                    }
                    Err(error) => {
                        pane.link.failed(error.kind.into(), now());
                        pane.error = Some(error.message);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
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
                        Button::new("disconnect-postgres")
                            .small()
                            .label(if busy {
                                "Cancel and disconnect"
                            } else {
                                "Disconnect"
                            })
                            .on_click(cx.listener(|pane, _, _, cx| pane.disconnect(cx))),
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
        let content = match &self.session {
            Some(session) => self.render_session(session, cx).into_any_element(),
            None => self.render_form(cx).into_any_element(),
        };
        v_flex()
            .size_full()
            .min_h_0()
            .min_w_0()
            .children(self.error.as_ref().map(|error| {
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
