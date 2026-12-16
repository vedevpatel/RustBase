//! `--script connection-fixture`: the connection experience through a real
//! window, against the disposable TLS PostgreSQL of `scripts/check-postgres.sh`.
//!
//! It opens the connection dialog from the launch screen, fails it in every
//! way a person can (wrong password, bad address, unverified certificate, no
//! server, no such database, a server that never answers), and checks what
//! the dialog says, where focus goes, what survives and that nothing late can
//! change the screen. It then connects and walks the work area through its
//! states: nothing selected, an empty table, no readable tables, a read that
//! times out and a connection that is lost.
//!
//! With `RUSTBASE_GALLERY_DIR` set it also saves a native screenshot of this
//! window (and no other) at each state, at 1280×800 and 900×600.

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use super::*;
use crate::postgres::{Field, FixtureState, PostgresPane, ReadKind};
use crate::supabase::keychain::AppSecrets;
use crate::supabase::workspace::Link;

pub fn run_connection(view: WeakEntity<RustBase>, window: AnyWindowHandle, cx: &mut App) {
    let fixture = Fixture {
        view,
        window,
        stray: Default::default(),
    };
    cx.spawn(async move |cx| {
        match fixture.connection(cx).await {
            Ok(shots) => eprintln!(
                "connection fixture: dialog, every failure, cancellation, retry, work-area states ({shots} screenshots)"
            ),
            Err(error) => {
                eprintln!("connection fixture failed: {error}");
                std::process::exit(1);
            }
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// What the fixture needs to reach the disposable server.
struct Server {
    port: u16,
    ca: String,
    password: String,
}

impl Server {
    fn from_env() -> Result<Self, String> {
        let var = |name: &str| std::env::var(name).map_err(|_| format!("Missing {name}."));
        Ok(Self {
            port: var("RUSTBASE_TEST_PG_PORT")?
                .parse()
                .map_err(|_| "Bad port.")?,
            ca: var("RUSTBASE_TEST_PG_CA")?,
            password: var("RUSTBASE_TEST_PG_PASSWORD")?,
        })
    }

    /// The six form fields for `database`, with the right address and CA.
    fn fields<'a>(
        &'a self,
        port: &'a str,
        database: &'a str,
        password: &'a str,
    ) -> [(Field, &'a str); 6] {
        [
            (Field::Host, "localhost"),
            (Field::Port, port),
            (Field::Database, database),
            (Field::User, "rustbase_reader"),
            (Field::Password, password),
            (Field::CaFile, &self.ca),
        ]
    }
}

impl Fixture {
    fn manual(&self, cx: &mut AsyncApp) -> Result<Entity<PostgresPane>, String> {
        self.read(cx, |view, _, _| view.postgres.clone())?
            .ok_or_else(|| "The manual pane does not exist.".into())
    }

    fn state(&self, cx: &mut AsyncApp) -> Result<FixtureState, String> {
        let pane = self.manual(cx)?;
        cx.update_window(self.window, |_, _, cx| pane.read(cx).fixture_state(cx))
            .map_err(|_| "The window closed.".to_string())
    }

    fn focused(&self, cx: &mut AsyncApp) -> Result<Option<Field>, String> {
        let pane = self.manual(cx)?;
        cx.update_window(self.window, |_, window, cx| {
            pane.read(cx).fixture_focused_field(window, cx)
        })
        .map_err(|_| "The window closed.".to_string())
    }

    fn with<T>(
        &self,
        cx: &mut AsyncApp,
        f: impl FnOnce(&mut PostgresPane, &mut Window, &mut Context<PostgresPane>) -> T,
    ) -> Result<T, String> {
        let pane = self.manual(cx)?;
        cx.update_window(self.window, |_, window, cx| {
            pane.update(cx, |pane, cx| f(pane, window, cx))
        })
        .map_err(|_| "The window closed.".to_string())
    }

    /// Waits until the pane is neither connecting nor waiting on a result.
    async fn settled(&self, what: &str, cx: &mut AsyncApp) -> Result<FixtureState, String> {
        for _ in 0..400 {
            let state = self.state(cx)?;
            if !state.busy {
                return Ok(state);
            }
            cx.background_executor()
                .timer(Duration::from_millis(50))
                .await;
        }
        Err(format!("Timed out waiting for {what}."))
    }

    async fn open_dialog(&self, cx: &mut AsyncApp) -> Result<(), String> {
        self.action(Box::new(ConnectPostgres), cx)?;
        self.frames(2, cx).await;
        check(
            self.dialog_open(cx)?,
            "Connect PostgreSQL must open a dialog",
        )
    }

    /// Fills the form and presses Connect, then waits for the answer.
    async fn attempt(
        &self,
        fields: [(Field, &str); 6],
        cx: &mut AsyncApp,
    ) -> Result<FixtureState, String> {
        // The port is the server's, unless the caller names one in the CA slot.
        self.with(cx, |pane, window, cx| pane.fixture_fill(fields, window, cx))?;
        self.with(cx, |pane, window, cx| pane.fixture_submit(window, cx))?;
        self.frames(1, cx).await;
        self.settled("the connection attempt", cx).await
    }

    async fn shot_if(
        &self,
        dir: &Option<PathBuf>,
        name: &str,
        cx: &mut AsyncApp,
    ) -> Result<usize, String> {
        match dir {
            Some(dir) => self.shot(dir, name, cx).await.map(|_| 1),
            None => Ok(0),
        }
    }

    async fn connection(&self, cx: &mut AsyncApp) -> Result<usize, String> {
        if std::env::var_os("RUSTBASE_SMOKE").is_some() {
            return self.smoke(cx).await.map(|()| 0);
        }
        let server = Server::from_env()?;
        let dir = std::env::var("RUSTBASE_GALLERY_DIR")
            .ok()
            .map(PathBuf::from);
        if let Some(dir) = &dir {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let port = server.port.to_string();
        let mut shots = 0;

        self.frames(3, cx).await;
        // In-memory keychain: nothing here may touch a developer's.
        self.update(cx, |view, _, _| {
            view.secrets = Rc::new(AppSecrets::Memory(Default::default()));
        })?;

        for (width, height, tag) in [(1280., 800., "1280"), (900., 600., "900")] {
            self.resize(width, height, cx).await?;
            self.update(cx, |view, window, cx| {
                view.show_launch(cx);
                if let Some(pane) = view.postgres.clone() {
                    pane.update(cx, |pane, cx| {
                        pane.close_session(cx);
                        // A form that remembers nothing, as on a first launch.
                        pane.fixture_fill(
                            [
                                (Field::Host, ""),
                                (Field::Port, "5432"),
                                (Field::Database, "postgres"),
                                (Field::User, ""),
                                (Field::Password, ""),
                                (Field::CaFile, ""),
                            ],
                            window,
                            cx,
                        );
                    });
                }
                window.focus(&view.focus, cx);
            })?;
            self.frames(2, cx).await;
            let name = |what: &str| format!("{tag}-{what}");

            shots += self.shot_if(&dir, &name("01-fresh-launch"), cx).await?;

            // --- Open: initial focus, validation before any network ----------
            let initiator = self.read(cx, |view, _, _| view.focus.clone())?;
            self.open_dialog(cx).await?;
            // The first call creates the pane and its dialog; the form is empty.
            let first = self.focused(cx)?;
            check(
                first == Some(Field::Host),
                &format!("an empty dialog must start in Host, not {first:?}"),
            )?;
            shots += self.shot_if(&dir, &name("02-postgres-empty"), cx).await?;

            // A second open while one is up opens nothing more.
            self.action(Box::new(ConnectPostgres), cx)?;
            self.frames(2, cx).await;
            self.key("escape", cx)?;
            self.frames(2, cx).await;
            check(
                !self.dialog_open(cx)?,
                "one Escape must close the only dialog, however often it was asked for",
            )?;
            let restored = cx
                .update_window(self.window, |_, window, _| initiator.is_focused(window))
                .map_err(|_| "closed")?;
            check(restored, "Escape must put focus back where it was")?;

            // --- A dismissed dialog keeps no secret --------------------------
            // Escape and Cancel both drop the password, text and edit history,
            // and keep the settings: reopening shows them, with an empty
            // password.
            for cancel in [false, true] {
                let how = if cancel { "Cancel" } else { "Escape" };
                self.open_dialog(cx).await?;
                self.with(cx, |pane, window, cx| {
                    pane.fixture_fill(
                        [
                            (Field::Host, "db.kept.example"),
                            (Field::Port, "5433"),
                            (Field::Database, "kept"),
                            (Field::User, "kept_user"),
                            (Field::Password, "typed-secret"),
                            (Field::CaFile, ""),
                        ],
                        window,
                        cx,
                    )
                })?;
                let before = self.state(cx)?;
                check(before.password_chars == 12, "the password must be typed")?;
                if cancel {
                    self.with(cx, |pane, window, cx| pane.fixture_cancel(window, cx))?;
                } else {
                    self.key("escape", cx)?;
                }
                self.frames(2, cx).await;
                let after = self.state(cx)?;
                check(!after.dialog, &format!("{how} must close the dialog"))?;
                check(
                    after.password_chars == 0 && after.password_field != before.password_field,
                    &format!("{how} must recreate the password field, with its edit history"),
                )?;
                check(
                    (after.host.as_str(), after.port.as_str()) == ("db.kept.example", "5433")
                        && (after.database.as_str(), after.user.as_str()) == ("kept", "kept_user"),
                    &format!("{how} must keep the settings that are not secret"),
                )?;
                self.open_dialog(cx).await?;
                let reopened = self.state(cx)?;
                check(
                    reopened.password_chars == 0 && reopened.host == "db.kept.example",
                    &format!("reopening after {how} must show the settings and no password"),
                )?;
                self.key("escape", cx)?;
                self.frames(2, cx).await;
            }
            self.with(cx, |pane, window, cx| {
                pane.fixture_fill(
                    [
                        (Field::Host, ""),
                        (Field::Port, "5432"),
                        (Field::Database, "postgres"),
                        (Field::User, ""),
                        (Field::Password, ""),
                        (Field::CaFile, ""),
                    ],
                    window,
                    cx,
                )
            })?;

            // Reopen: a fresh dialog, nothing carried over but the settings.
            self.open_dialog(cx).await?;
            self.with(cx, |pane, window, cx| pane.fixture_submit(window, cx))?;
            self.frames(2, cx).await;
            let empty = self.state(cx)?;
            check(
                !empty.busy
                    && empty.failure.is_none()
                    && empty.field_errors.contains(&Field::Host)
                    && empty.dialog,
                &format!(
                    "an empty host must be refused at the form: {:?}",
                    empty.field_errors
                ),
            )?;
            check(
                self.focused(cx)? == Some(Field::Host),
                "the refused field must take focus",
            )?;
            shots += self
                .shot_if(&dir, &name("03-postgres-field-error"), cx)
                .await?;

            // --- Wrong password ----------------------------------------------
            let state = self
                .attempt(server.fields(&port, "postgres", "not-the-password"), cx)
                .await?;
            let text = state.failure.map(|p| p.what);
            check(
                text == Some("Password rejected."),
                &format!("a wrong password must say so: {text:?}"),
            )?;
            check(state.dialog, "a failed attempt must leave the dialog open")?;
            check(
                state.host == "localhost"
                    && state.port == port
                    && state.database == "postgres"
                    && state.user == "rustbase_reader",
                "the settings that are not secret must survive a failure",
            )?;
            check(
                state.password_chars == 0,
                "the password must be cleared after an attempt",
            )?;
            check(
                self.focused(cx)? == Some(Field::Password),
                "focus must go to the password after a rejection",
            )?;
            check(
                matches!(state.link, Link::NeedsPassword),
                "a rejected password must not retry by itself",
            )?;
            shots += self
                .shot_if(&dir, &name("04-postgres-invalid-password"), cx)
                .await?;
            // Waiting must not retry it.
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            check(
                !self.state(cx)?.busy,
                "a rejected password must never be retried automatically",
            )?;

            // --- A shortcut behind the dialog does nothing ------------------
            self.action(Box::new(OpenSwitcher), cx)?;
            self.frames(2, cx).await;
            check(
                self.read(cx, |view, _, _| view.switcher.is_none())?,
                "a shortcut must not act on the window behind a dialog",
            )?;

            // --- Bad address -------------------------------------------------
            let mut bad = server.fields(&port, "postgres", "x");
            bad[0].1 = "no-such-host.invalid";
            let state = self.attempt(bad, cx).await?;
            check(
                state.failure.map(|p| p.what) == Some("Host not found."),
                &format!("an unknown host must say so: {:?}", state.failure),
            )?;
            check(
                self.focused(cx)? == Some(Field::Host),
                "focus must go to the host after a bad address",
            )?;
            // A name that does not resolve may be a typo or a network that is
            // down; the retry rules treat it as the second, as they always did.
            check(
                matches!(state.link, Link::Offline { .. }),
                "an unresolved host keeps the network-failure retry rules",
            )?;
            shots += self
                .shot_if(&dir, &name("05-postgres-invalid-address"), cx)
                .await?;

            // --- A certificate the system does not trust ---------------------
            let mut untrusted = server.fields(&port, "postgres", &server.password);
            untrusted[5].1 = "";
            let state = self.attempt(untrusted, cx).await?;
            check(
                state.failure.map(|p| p.what) == Some("Server identity not verified."),
                &format!("an unverified certificate must say so: {:?}", state.failure),
            )?;
            check(
                state.dialog && state.password_chars == 0,
                "a TLS failure must keep the dialog and clear the password",
            )?;
            shots += self.shot_if(&dir, &name("06-postgres-tls"), cx).await?;

            // --- No server at that port -------------------------------------
            let closed = std::net::TcpListener::bind(("127.0.0.1", 0))
                .and_then(|l| l.local_addr())
                .map_err(|_| "no free port")?
                .port()
                .to_string();
            let mut nobody = server.fields(&port, "postgres", &server.password);
            nobody[1].1 = &closed;
            let state = self.attempt(nobody, cx).await?;
            check(
                state.failure.map(|p| p.what) == Some("Server unreachable."),
                &format!("a closed port must say so: {:?}", state.failure),
            )?;
            check(
                matches!(state.link, Link::Offline { .. }),
                "an unreachable server is a network failure",
            )?;

            // --- No such database -------------------------------------------
            let state = self
                .attempt(
                    server.fields(&port, "no_such_database", &server.password),
                    cx,
                )
                .await?;
            check(
                state.failure.map(|p| p.what) == Some("Database not found."),
                &format!("a missing database must say so: {:?}", state.failure),
            )?;
            check(
                self.focused(cx)? == Some(Field::Database),
                "focus must go to the database after it was not found",
            )?;

            // --- A server that never answers, then Cancel --------------------
            let silent = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(|_| "no port")?;
            let silent_port = silent
                .local_addr()
                .map_err(|_| "no port")?
                .port()
                .to_string();
            let mut hang = server.fields(&port, "postgres", &server.password);
            hang[1].1 = &silent_port;
            hang[5].1 = "";
            self.with(cx, |pane, window, cx| pane.fixture_fill(hang, window, cx))?;
            // Twice: a second press while connecting must start nothing new.
            self.with(cx, |pane, window, cx| pane.fixture_submit(window, cx))?;
            self.with(cx, |pane, window, cx| pane.fixture_submit(window, cx))?;
            self.frames(4, cx).await;
            let state = self.state(cx)?;
            check(
                state.busy && state.dialog,
                "a connection to a server that never answers must stay in Connecting",
            )?;
            check(
                state.connecting,
                "an attempt with no session yet is a connection, which Cancel stops",
            )?;
            shots += self
                .shot_if(&dir, &name("07-postgres-connecting"), cx)
                .await?;
            self.key("escape", cx)?;
            self.frames(3, cx).await;
            let state = self.state(cx)?;
            check(
                !state.busy && !state.dialog && state.failure.is_none(),
                "Escape must cancel a connection in flight and close the dialog",
            )?;
            // Whatever the abandoned attempt would have said must never arrive.
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let state = self.state(cx)?;
            check(
                !state.busy && state.failure.is_none() && !state.connected,
                "a cancelled attempt must not report later",
            )?;
            drop(silent);

            // --- Retry with the right password: the dialog closes ------------
            let before = self.read(cx, |view, _, _| view.shell.screen == Screen::Launch)?;
            check(before, "nothing so far may have left the launch screen")?;
            self.open_dialog(cx).await?;
            self.with(cx, |pane, window, cx| {
                pane.fixture_fill(
                    [
                        (Field::Host, "localhost"),
                        (Field::Port, &port),
                        (Field::Database, "postgres"),
                        (Field::User, "rustbase_reader"),
                        (Field::Password, &server.password),
                        (Field::CaFile, &server.ca),
                    ],
                    window,
                    cx,
                )
            })?;
            shots += self.shot_if(&dir, &name("08-postgres-filled"), cx).await?;
            let state = self
                .attempt(server.fields(&port, "postgres", &server.password), cx)
                .await?;
            check(
                state.connected && matches!(state.link, Link::Online),
                &format!("the right password must connect: {:?}", state.failure),
            )?;
            self.frames(3, cx).await;
            check(
                !self.dialog_open(cx)?,
                "a successful connection must close the dialog",
            )?;
            check(
                self.read(cx, |view, _, _| view.shell.screen == Screen::Postgres)?,
                "a successful connection must show the workspace",
            )?;

            // --- Work-area states -------------------------------------------
            let state = self.state(cx)?;
            check(
                state.tables > 0 && !state.open_table,
                "a fresh session lists tables and has none open",
            )?;
            shots += self
                .shot_if(&dir, &name("09-workspace-no-table"), cx)
                .await?;

            self.with(cx, |pane, window, cx| {
                pane.fixture_open_table("Demo Space", "Empty", window, cx)
            })?;
            let state = self.settled("the empty table", cx).await?;
            self.frames(6, cx).await;
            check(
                state.rows == Some(0) && state.error.is_none() && state.connected,
                &format!(
                    "an empty table is a successful read, not a failure: {:?}",
                    state.rows
                ),
            )?;
            shots += self.shot_if(&dir, &name("10-empty-table"), cx).await?;

            self.with(cx, |pane, window, cx| {
                pane.fixture_open_table("app", "orders", window, cx)
            })?;
            self.settled("the orders table", cx).await?;
            self.frames(8, cx).await;
            check(
                self.state(cx)?.rows.is_some_and(|rows| rows > 0),
                "a table with rows must show them",
            )?;
            shots += self
                .shot_if(&dir, &name("11-connected-workspace"), cx)
                .await?;

            // --- The connection is lost under an open table -----------------
            self.with(cx, |pane, window, cx| {
                pane.fixture_stop(ReadKind::Lost, window, cx)
            })?;
            self.frames(4, cx).await;
            let state = self.state(cx)?;
            check(
                !state.connected
                    && state.stopped == Some(ReadKind::Lost)
                    && matches!(state.link, Link::Offline { .. })
                    && state.stopped_table.as_deref() == Some("app.orders"),
                "a lost connection must say so, keep the table's name and go offline",
            )?;
            check(
                state.rows.is_none(),
                "a lost connection must never keep showing rows as if they were live",
            )?;
            shots += self.shot_if(&dir, &name("12-connection-lost"), cx).await?;

            // --- No readable tables ------------------------------------------
            self.with(cx, |pane, _, cx| pane.close_session(cx))?;
            self.attempt(server.fields(&port, "rustbase_bare", &server.password), cx)
                .await?;
            self.frames(4, cx).await;
            let state = self.state(cx)?;
            check(
                state.connected && state.tables == 0,
                &format!(
                    "a database with no tables connects with an empty list: {:?}",
                    state.failure
                ),
            )?;
            shots += self
                .shot_if(&dir, &name("13-no-readable-tables"), cx)
                .await?;

            // --- A read that runs out of time -------------------------------
            self.with(cx, |pane, _, cx| pane.close_session(cx))?;
            self.attempt(server.fields(&port, "rustbase_slow", &server.password), cx)
                .await?;
            self.frames(4, cx).await;
            check(self.state(cx)?.connected, "the slow database must connect")?;
            self.with(cx, |pane, window, cx| {
                pane.fixture_open_table("public", "slow_rows", window, cx)
            })?;
            self.frames(6, cx).await;
            let reading = self.state(cx)?;
            check(
                reading.busy && !reading.stopping,
                "a slow read must show as loading, not stopping",
            )?;
            check(
                reading.connected && !reading.connecting,
                "a read in flight is not a connection: the toolbar must say Disconnect",
            )?;
            shots += self.shot_if(&dir, &name("14-loading-table"), cx).await?;
            let state = self.settled("the read to time out", cx).await?;
            self.frames(4, cx).await;
            let state_after = self.state(cx)?;
            check(
                matches!(state.outcome, Some(ReadKind::TimedOut { .. })) && state.stopped.is_none(),
                &format!(
                    "a read past its deadline is stopped on the server and reported as a \
                     timeout, not a lost connection: {:?} / {:?}",
                    state.outcome, state.stopped
                ),
            )?;
            check(
                !matches!(state_after.link, Link::Offline { .. }),
                "a read timeout must not mark the server unreachable",
            )?;
            check(
                state_after.connected && state_after.link.is_online() && state_after.rows.is_none(),
                "a read timeout that the server confirmed must keep the session, with no rows",
            )?;
            shots += self.shot_if(&dir, &name("15-read-timeout"), cx).await?;
            // And it is not retried on its own.
            cx.background_executor()
                .timer(Duration::from_millis(2500))
                .await;
            let state = self.state(cx)?;
            check(
                !state.busy
                    && state.connected
                    && matches!(state.outcome, Some(ReadKind::TimedOut { .. })),
                "a read timeout must wait for the user, not retry",
            )?;
            self.with(cx, |pane, _, cx| pane.close_session(cx))?;

            // --- A saved project with no saved password ----------------------
            // It asks in the same dialog, with focus on the password.
            let ca = std::path::PathBuf::from(&server.ca);
            let endpoint = crate::postgres::Endpoint {
                host: "localhost".into(),
                port: server.port,
                database: "postgres".into(),
                user: "rustbase_reader".into(),
                ca_file: Some(ca),
            };
            // Saved the way "Save as project" saves: the second pass saves the
            // same endpoint, so it lands on the project the first one made and
            // its pane is reused.
            let id = self
                .update(cx, |view, _, cx| view.save_manual_connection(&endpoint, cx))?
                .ok_or("the project must save")?;
            self.update(cx, |view, window, cx| {
                view.fixture_open_project(&id, window, cx)
            })?;
            let saved = self.pane_entity(&id, cx)?;
            let mut asks = false;
            let mut seen = String::new();
            for _ in 0..100 {
                self.frame(cx).await;
                let link = self.read(cx, |_, _, cx| saved.read(cx).fixture_state(cx).link)?;
                seen = format!("{link:?}");
                asks = matches!(link, Link::NeedsPassword);
                if asks {
                    break;
                }
            }
            check(
                asks,
                &format!("a saved project with no saved password must ask for one: {seen}"),
            )?;
            self.frames(8, cx).await;
            // The header reads the workspace and the card reads the pane.
            // After settling they must say the same thing.
            let (header, card) = self.read(cx, |view, _, cx| {
                (
                    view.workspace.read(cx).link(&id),
                    saved.read(cx).fixture_state(cx).link,
                )
            })?;
            check(
                header == card && matches!(header, Link::NeedsPassword),
                &format!("the header ({header:?}) and the card ({card:?}) disagree"),
            )?;
            shots += self
                .shot_if(&dir, &name("16-saved-project-password-needed"), cx)
                .await?;
            cx.update_window(self.window, |_, window, cx| {
                saved.update(cx, |pane, cx| pane.open_connect_dialog(window, cx))
            })
            .map_err(|_| "closed")?;
            self.frames(3, cx).await;
            check(
                self.dialog_open(cx)?,
                "Enter password must open the connection dialog",
            )?;
            let focus = cx
                .update_window(self.window, |_, window, cx| {
                    saved.read(cx).fixture_focused_field(window, cx)
                })
                .map_err(|_| "closed")?;
            check(
                focus == Some(Field::Password),
                &format!("a saved project's dialog must start on the password, not {focus:?}"),
            )?;
            shots += self
                .shot_if(&dir, &name("17-saved-project-dialog"), cx)
                .await?;
            self.key("escape", cx)?;
            self.frames(2, cx).await;
            check(
                !self.dialog_open(cx)?,
                "Escape must close a saved project's dialog",
            )?;
        }
        Ok(shots)
    }
}
