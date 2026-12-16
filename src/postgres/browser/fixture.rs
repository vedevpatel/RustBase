//! Native-window checks and timing markers for the disposable fixture.
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{Link, Password, PostgresPane, ReadError};
use crate::{grid::Cell, metrics};
use gpui_kit::*;
use tokio_util::task::AbortOnDropHandle;

pub fn run_fixture(pane: WeakEntity<PostgresPane>, window: AnyWindowHandle, cx: &mut App) {
    let fixture = Fixture { pane, window };
    cx.spawn(async move |cx| {
        match fixture.run(cx).await {
            Ok(()) => eprintln!("postgres fixture: pages drawn, selection and footer follow paging, stale session results rejected, saved projects connect and fall back"),
            Err(error) => {
                eprintln!("postgres fixture failed: {error}");
                std::process::exit(1);
            }
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

struct Fixture {
    pane: WeakEntity<PostgresPane>,
    window: AnyWindowHandle,
}

/// What a footer last drew, and how many times it had drawn by then. A new
/// table gets a new footer, whose count starts again.
struct Shown {
    footer: EntityId,
    draws: u64,
    value: Option<String>,
    tooltip: Option<String>,
}

impl Fixture {
    fn update<T>(
        &self,
        cx: &mut AsyncApp,
        update: impl FnOnce(&mut PostgresPane, &mut Window, &mut Context<PostgresPane>) -> T,
    ) -> Result<T, String> {
        cx.update_window(self.window, |_, window, cx| {
            self.pane.update(cx, |pane, cx| update(pane, window, cx))
        })
        .and_then(|result| result)
        .map_err(|_| "The PostgreSQL fixture window closed.".into())
    }

    async fn wait_for<T>(
        &self,
        cx: &mut AsyncApp,
        label: &str,
        ready: impl Fn(&PostgresPane, &App) -> Option<T>,
    ) -> Result<T, String> {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(20) {
            match self.update(cx, |pane, _, cx| match &pane.error {
                Some(error) => Err(error.clone()),
                None => Ok(ready(pane, cx)),
            })?? {
                Some(value) => return Ok(value),
                None => {
                    cx.background_executor()
                        .timer(Duration::from_millis(5))
                        .await
                }
            }
        }
        Err(format!("Timed out waiting for {label}."))
    }

    async fn run(&self, cx: &mut AsyncApp) -> Result<(), String> {
        let port = std::env::var("RUSTBASE_TEST_PG_PORT")
            .map_err(|_| "Missing fixture PostgreSQL port.")?;
        let ca = std::env::var("RUSTBASE_TEST_PG_CA").map_err(|_| "Missing fixture CA path.")?;
        let password = Password::new(
            std::env::var("RUSTBASE_TEST_PG_PASSWORD")
                .map_err(|_| "Missing fixture password.")?
                .into_bytes(),
        );
        let password = std::str::from_utf8(&password).map_err(|_| "Invalid fixture password.")?;
        let suffix = std::env::var("RUSTBASE_TEST_PG_TENANT")
            .ok()
            .map(|tenant| format!(".{tenant}"))
            .unwrap_or_default();
        let reader = format!("rustbase_reader{suffix}");
        let reader_name = reader.clone();
        let other = format!("rustbase_other{suffix}");
        cx.background_executor()
            .timer(Duration::from_millis(200))
            .await;
        sample_footprint("postgres footprint before connect");
        self.update(cx, |pane, window, cx| {
            for (field, value) in [
                (&pane.form.host, "localhost"),
                (&pane.form.port, &port),
                (&pane.form.user, &reader),
                (&pane.form.password, password),
                (&pane.form.ca_file, &ca),
            ] {
                field.update(cx, |state, cx| state.set_value(value, window, cx));
            }
            pane.connect(window, cx);
        })?;

        let (payloads, wide) = self
            .wait_for(cx, "the first catalog", |pane, _| {
                let session = pane.session.as_ref()?;
                let payloads = session
                    .tables
                    .iter()
                    .position(|table| table.label() == "Demo Space.Payloads")?;
                let wide = session
                    .tables
                    .iter()
                    .position(|table| table.label() == "Demo Space.Wide")?;
                Some((payloads, wide))
            })
            .await?;
        sample_footprint("postgres footprint catalog");
        if !self.update(cx, |pane, _, _| pane.link.is_online())? {
            return Err("A live session was not reported online.".into());
        }

        self.update(cx, |pane, window, cx| {
            pane.load_page(payloads, 0, window, cx)
        })?;
        self.wait_for_cell(cx, 0, 0, "1").await?;
        sample_footprint("postgres footprint first page");
        let (grid, focus) = self.update(cx, |pane, window, cx| {
            let grid = pane.page.as_ref().unwrap().grid.clone();
            let focus = grid.read(cx).focus_handle(cx);
            grid.update(cx, |view, cx| view.fixture_select(3, 1, 278., cx));
            pane.step_page(true, window, cx);
            (grid, focus)
        })?;
        self.wait_for_cell(cx, 100, 0, "101").await?;
        let preserved = self.update(cx, |pane, window, cx| {
            pane.page.as_ref().unwrap().grid == grid
                && focus.is_focused(window)
                && grid.read(cx).fixture_selection(cx) == Some((3, 1, 278.))
        })?;
        if !preserved {
            return Err("Paging lost the grid's focus, selection or resized column.".into());
        }
        sample_footprint("postgres footprint next page");
        self.update(cx, |pane, window, cx| pane.load_page(wide, 0, window, cx))?;
        self.wait_for_cell(cx, 0, 0, "1").await?;
        sample_footprint("postgres footprint wide page");
        self.check_selection_across_pages(cx).await?;

        // Capture a real result from the first connection. Deliver it late
        // through the same callback that handles worker completions.
        let (reader, old_table) = self.update(cx, |pane, _, _| {
            let session = pane
                .session
                .as_ref()
                .expect("first session is still active");
            (session.reader.clone(), session.tables[wide].clone())
        })?;
        let stale = AbortOnDropHandle::new(
            super::connection::runtime()?
                .spawn(async move { reader.load_page(&old_table, 50).await }),
        )
        .await
        .map_err(|_| "Fixture read worker stopped.")?
        .map_err(|error| error.message)?;

        let (first_read, cleared) = self.update(cx, |pane, window, cx| {
            pane.load_page(wide, 50, window, cx);
            let first_read = pane.reads.active();
            pane.disconnect(cx);
            let cleared = pane.session.is_none()
                && pane.page.is_none()
                && pane.selected_table.is_none()
                && !pane.busy();
            pane.form
                .user
                .update(cx, |state, cx| state.set_value(other, window, cx));
            pane.form
                .password
                .update(cx, |state, cx| state.set_value(password, window, cx));
            pane.connect(window, cx);
            (first_read, cleared)
        })?;
        let first_read = first_read.ok_or("A page read did not start.")?;
        let cleared = cleared
            && self.update(cx, |pane, window, cx| {
                pane.complete_read(
                    first_read,
                    Err(ReadError::disconnected("stale error")),
                    window,
                    cx,
                );
                pane.connecting.is_some() && pane.error.is_none()
            })?;
        if !cleared {
            return Err("A disconnected session affected the next connection attempt.".into());
        }

        self.wait_for(cx, "the second role's catalog", |pane, _| {
            let session = pane.session.as_ref()?;
            (session.role == "rustbase_other"
                && session.tables.len() == 1
                && session.tables[0].label() == "Demo Space.Other session")
                .then_some(())
        })
        .await?;
        self.update(cx, |pane, window, cx| pane.load_page(0, 0, window, cx))?;
        self.wait_for_cell(cx, 0, 1, "second role only").await?;
        let unchanged = self.update(cx, |pane, window, cx| {
            let previous = pane.page.as_ref().map(|page| page.grid.entity_id());
            pane.complete_read(first_read, Ok(stale), window, cx);
            previous == pane.page.as_ref().map(|page| page.grid.entity_id()) && pane.error.is_none()
        })?;
        if !unchanged {
            return Err("An old result replaced the second session's grid.".into());
        }
        self.wait_for_cell(cx, 0, 1, "second role only").await?;
        self.update(cx, |pane, _, cx| pane.disconnect(cx))?;
        self.check_failure_states(cx, &reader_name, password)
            .await?;
        self.check_projects(cx, &reader_name, password).await
    }

    /// A selected coordinate keeps its place when the next page replaces the
    /// rows underneath it, so the footer, its tooltip and copy must follow the
    /// new rows. Fidelity.Paged has 130 rows: `code` is distinct per row and
    /// `kind` is the same on every row, which tells a stale footer from a
    /// correct one and a stale row number from a stale value.
    async fn check_selection_across_pages(&self, cx: &mut AsyncApp) -> Result<(), String> {
        let (paged, empty) = self.update(cx, |pane, _, _| {
            let tables = &pane.session.as_ref().expect("session is active").tables;
            let find = |label: &str| tables.iter().position(|table| table.label() == label);
            (find("Fidelity.Paged"), find("Demo Space.Empty"))
        })?;
        let (paged, empty) = paged
            .zip(empty)
            .ok_or("The pagination fixture tables are missing.")?;
        const CODE: usize = 1;
        const KIND: usize = 2;

        self.update(cx, |pane, window, cx| pane.load_page(paged, 0, window, cx))?;
        self.wait_for_page(cx, 0, 100).await?;

        // Same coordinates, different rows underneath.
        self.pick(cx, 7, CODE)?;
        let first = self
            .expect(
                cx,
                "page 1",
                Some((7, CODE)),
                Some(("code", "code-008", 8)),
                None,
            )
            .await?;
        self.page(cx, true, 100, 30).await?;
        let second = self
            .expect(
                cx,
                "page 2",
                Some((7, CODE)),
                Some(("code", "code-108", 108)),
                Some(&first),
            )
            .await?;
        if first.value == second.value || first.tooltip == second.tooltip {
            return Err(
                "The two pages did not differ at the selected cell, so the check proves nothing."
                    .into(),
            );
        }
        // Back: the first page's own value returns.
        self.page(cx, false, 0, 100).await?;
        self.expect(
            cx,
            "back on page 1",
            Some((7, CODE)),
            Some(("code", "code-008", 8)),
            Some(&second),
        )
        .await?;

        // Negative control: a value that is the same on both pages must still
        // report each page's own absolute row.
        self.pick(cx, 7, KIND)?;
        let same_first = self
            .expect(
                cx,
                "constant column, page 1",
                Some((7, KIND)),
                Some(("kind", "same", 8)),
                None,
            )
            .await?;
        self.page(cx, true, 100, 30).await?;
        let same_second = self
            .expect(
                cx,
                "constant column, page 2",
                Some((7, KIND)),
                Some(("kind", "same", 108)),
                Some(&same_first),
            )
            .await?;
        if same_first.value != same_second.value || same_first.tooltip == same_second.tooltip {
            return Err("The constant column should keep its value and change its row.".into());
        }
        self.page(cx, false, 0, 100).await?;

        // A shorter final page clamps the row and keeps the column.
        self.pick(cx, 99, CODE)?;
        let last = self
            .expect(
                cx,
                "last row of page 1",
                Some((99, CODE)),
                Some(("code", "code-100", 100)),
                None,
            )
            .await?;
        self.page(cx, true, 100, 30).await?;
        let clamped = self
            .expect(
                cx,
                "clamped on the short page",
                Some((29, CODE)),
                Some(("code", "code-130", 130)),
                Some(&last),
            )
            .await?;
        self.page(cx, false, 0, 100).await?;
        self.expect(
            cx,
            "back after clamping",
            Some((29, CODE)),
            Some(("code", "code-030", 30)),
            Some(&clamped),
        )
        .await?;

        // Past the end the page is empty. Nothing may stay selected, shown or copyable.
        self.load(cx, paged, 200).await?;
        self.wait_for_page(cx, 200, 0).await?;
        self.expect(cx, "an empty page", None, None, Some(&clamped))
            .await?;
        self.load(cx, paged, 0).await?;
        self.wait_for_page(cx, 0, 100).await?;
        let reset = self
            .expect(
                cx,
                "after the empty page",
                Some((0, 0)),
                Some(("id", "1", 1)),
                None,
            )
            .await?;

        // A table with other columns resets the selection, and an empty one clears it.
        self.pick(cx, 5, CODE)?;
        self.load(cx, empty, 0).await?;
        self.wait_for_page(cx, 0, 0).await?;
        self.expect(cx, "an empty table", None, None, Some(&reset))
            .await?;
        self.load(cx, paged, 0).await?;
        self.wait_for_page(cx, 0, 100).await?;
        self.expect(
            cx,
            "after the empty table",
            Some((0, 0)),
            Some(("id", "1", 1)),
            None,
        )
        .await
        .map(|_| ())
    }

    async fn load(&self, cx: &mut AsyncApp, table: usize, offset: usize) -> Result<(), String> {
        self.update(cx, |pane, window, cx| {
            pane.load_page(table, offset, window, cx)
        })
    }

    async fn page(
        &self,
        cx: &mut AsyncApp,
        forward: bool,
        offset: usize,
        rows: usize,
    ) -> Result<(), String> {
        self.update(cx, |pane, window, cx| pane.step_page(forward, window, cx))?;
        self.wait_for_page(cx, offset, rows).await
    }

    async fn wait_for_page(
        &self,
        cx: &mut AsyncApp,
        offset: usize,
        rows: usize,
    ) -> Result<(), String> {
        self.wait_for(cx, "the requested page", |pane, _| {
            let page = pane.page.as_ref()?;
            (!pane.busy() && page.offset == offset && page.rows == rows).then_some(())
        })
        .await
    }

    fn pick(&self, cx: &mut AsyncApp, row: usize, col: usize) -> Result<(), String> {
        self.update(cx, |pane, _, cx| {
            let grid = pane.page.as_ref().expect("a page is open").grid.clone();
            grid.update(cx, |view, cx| view.fixture_pick(row, col, cx));
        })
    }

    /// Checks the selection, then waits for the footer to be drawn again with
    /// the expected value and tooltip (or empty), and checks what copy gives.
    /// `stale` is what the footer said before the page changed; it must have
    /// been replaced by a draw, not merely differ from the expectation.
    async fn expect(
        &self,
        cx: &mut AsyncApp,
        step: &str,
        selection: Option<(usize, usize)>,
        footer: Option<(&str, &str, usize)>,
        stale: Option<&Shown>,
    ) -> Result<Shown, String> {
        let fail = |what: &str| format!("{step}: {what}");
        let started = Instant::now();
        loop {
            let seen = self.update(cx, |pane, _, cx| {
                let grid = pane.page.as_ref().expect("a page is open").grid.read(cx);
                let status = pane.selected_value(cx).expect("the grid has a footer");
                let (draws, drawn) = status.read(cx).fixture_drawn();
                let footer = status.entity_id();
                (
                    grid.fixture_cell(cx),
                    grid.fixture_copy(cx),
                    footer,
                    draws,
                    drawn,
                )
            })?;
            let (selected, copy, footer_id, draws, drawn) = seen;
            if selected != selection {
                return Err(fail(&format!(
                    "selected {selected:?}, expected {selection:?}"
                )));
            }
            let shown = drawn;
            let want = footer.map(|(column, value, row)| {
                (value.to_owned(), format!("{column} · Row {row}\n{value}"))
            });
            let fresh = stale.is_none_or(|stale| footer_id != stale.footer || draws > stale.draws);
            if shown == want && fresh {
                let expected_copy = footer.map(|(_, value, _)| Some(value.to_owned()));
                if copy != expected_copy {
                    return Err(fail(&format!(
                        "copy gave {copy:?}, expected {expected_copy:?}"
                    )));
                }
                return Ok(Shown {
                    footer: footer_id,
                    draws,
                    value: shown.as_ref().map(|shown| shown.0.clone()),
                    tooltip: shown.map(|shown| shown.1),
                });
            }
            if started.elapsed() > Duration::from_secs(10) {
                return Err(fail(&format!(
                    "the footer showed {shown:?} after {draws} draws, expected {want:?} (fresh: {fresh})"
                )));
            }
            cx.background_executor()
                .timer(Duration::from_millis(5))
                .await;
        }
    }

    /// Real failures drive the same states the project switcher uses: a
    /// rejected login waits for the user, an unreachable server will retry.
    async fn check_failure_states(
        &self,
        cx: &mut AsyncApp,
        user: &str,
        password: &str,
    ) -> Result<(), String> {
        let closed_port = std::net::TcpListener::bind(("127.0.0.1", 0))
            .and_then(|listener| listener.local_addr())
            .map_err(|_| "No free port for the unreachable-server check.")?
            .port()
            .to_string();
        let real_port = self.update(cx, |pane, _, cx| {
            pane.form.port.read(cx).value().to_string()
        })?;
        for (port, secret, expected) in [
            (&real_port, "definitely-not-the-password", "needs password"),
            (&closed_port, password, "offline"),
            (&real_port, password, "online"),
        ] {
            self.update(cx, |pane, window, cx| {
                for (field, value) in [
                    (&pane.form.port, port.as_str()),
                    (&pane.form.user, user),
                    (&pane.form.password, secret),
                ] {
                    field.update(cx, |state, cx| state.set_value(value, window, cx));
                }
                pane.connect(window, cx);
            })?;
            let started = Instant::now();
            loop {
                let (pending, link) = self.update(cx, |pane, _, _| (pane.busy(), pane.link))?;
                if !pending {
                    let matches = match expected {
                        "needs password" => link == Link::NeedsPassword,
                        "offline" => matches!(link, Link::Offline { attempts: 1, .. }),
                        _ => link.is_online(),
                    };
                    if !matches {
                        return Err(format!("Expected {expected}, found {link:?}."));
                    }
                    break;
                }
                if started.elapsed() > Duration::from_secs(20) {
                    return Err(format!("Timed out waiting for {expected}."));
                }
                cx.background_executor()
                    .timer(Duration::from_millis(5))
                    .await;
            }
            // A rejected login must not retry by itself.
            if expected == "needs password" {
                let due = self.update(cx, |pane, _, _| {
                    pane.link.due(crate::supabase::store::now() + 3_600)
                })?;
                if due {
                    return Err("A rejected login was due for an automatic retry.".into());
                }
            }
            self.update(cx, |pane, _, cx| pane.disconnect(cx))?;
        }
        Ok(())
    }

    /// Saved projects: a missing password asks instead of guessing, a saved
    /// one connects by itself, and the tables from last time stay visible
    /// while the server is unreachable.
    async fn check_projects(
        &self,
        cx: &mut AsyncApp,
        user: &str,
        password: &str,
    ) -> Result<(), String> {
        use std::cell::RefCell;
        use std::rc::Rc;

        use super::{Endpoint, PaneEvent};
        use crate::supabase::cache::CatalogSnapshot;
        use crate::supabase::credentials::SecretStore as _;
        use crate::supabase::store::Profile;

        let (port, ca, secrets) = self.update(cx, |pane, _, cx| {
            (
                pane.form.port.read(cx).value().to_string(),
                pane.form.ca_file.read(cx).value().to_string(),
                pane.secrets.clone(),
            )
        })?;
        let closed_port = std::net::TcpListener::bind(("127.0.0.1", 0))
            .and_then(|listener| listener.local_addr())
            .map_err(|_| "No free port for the unreachable-server check.")?
            .port();
        let endpoint = |port: &str| Endpoint {
            host: "localhost".into(),
            port: port.parse().unwrap(),
            database: "postgres".into(),
            user: user.to_owned(),
            ca_file: Some(ca.clone().into()),
        };
        let profile = |port: &str| Profile::new(None, None, "fixture project", &endpoint(port));
        type Seen = Rc<RefCell<(Vec<Link>, Vec<CatalogSnapshot>)>>;

        // Opens a project pane and records what it announces.
        let open = |profile: Profile,
                    saved: Option<(Arc<CatalogSnapshot>, i64)>,
                    cx: &mut AsyncApp| {
            let secrets = secrets.clone();
            let seen: Seen = Rc::default();
            let watcher = seen.clone();
            let pane = cx
                .update_window(self.window, |_, window, cx| {
                    let pane = cx.new(|cx| {
                        PostgresPane::for_profile(&profile, saved, Link::Idle, secrets, window, cx)
                    });
                    cx.subscribe(&pane, move |_, event: &PaneEvent, _| match event {
                        PaneEvent::Link(link) => watcher.borrow_mut().0.push(*link),
                        PaneEvent::Catalog(snapshot) => {
                            watcher.borrow_mut().1.push(snapshot.clone())
                        }
                        PaneEvent::Save(_)
                        | PaneEvent::PageSettled(_)
                        | PaneEvent::CatalogDismissed => {}
                    })
                    .detach();
                    pane
                })
                .map_err(|_| "The fixture window closed.".to_string())?;
            Ok::<_, String>((pane, seen))
        };
        let settle =
            async |pane: &Entity<PostgresPane>, cx: &mut AsyncApp| -> Result<Link, String> {
                let started = Instant::now();
                loop {
                    let state = cx.update(|cx| {
                        let pane = pane.read(cx);
                        (pane.busy(), pane.link)
                    });
                    if !state.0 && !matches!(state.1, Link::Idle | Link::Connecting { .. }) {
                        return Ok(state.1);
                    }
                    if started.elapsed() > Duration::from_secs(20) {
                        return Err("Timed out waiting for a project to settle.".into());
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(5))
                        .await;
                }
            };
        let activate = |pane: &Entity<PostgresPane>, active: bool, cx: &mut AsyncApp| {
            cx.update_window(self.window, |_, window, cx| {
                pane.update(cx, |pane, cx| pane.set_active(active, window, cx))
            })
            .map_err(|_| "The fixture window closed.".to_string())
        };

        // 1. Nothing saved: ask for the password, do not try an empty one.
        let (first, first_seen) = open(profile(&port), None, cx)?;
        activate(&first, true, cx)?;
        let link = settle(&first, cx).await?;
        let asked = cx.update(|cx| {
            let pane = first.read(cx);
            link == Link::NeedsPassword
                && pane.session.is_none()
                && !link.due(crate::supabase::store::now() + 3_600)
        });
        if !asked {
            return Err(format!("A project without a saved password was {link:?}."));
        }

        // 2. Typing it connects, saves it, and announces the tables.
        let typed = password.to_owned();
        cx.update_window(self.window, |_, window, cx| {
            first.update(cx, |pane, cx| {
                pane.form
                    .password
                    .update(cx, |state, cx| state.set_value(typed, window, cx));
                pane.connect(window, cx);
            })
        })
        .map_err(|_| "The fixture window closed.".to_string())?;
        let link = settle(&first, cx).await?;
        if !link.is_online() {
            return Err(format!("A project with its password was {link:?}."));
        }
        let key = endpoint(&port).keychain_key();
        let stored = secrets
            .read(&key)
            .await
            .map_err(|error| error.to_string())?;
        if stored
            .is_none_or(|(owner, secret)| owner != user || secret.as_slice() != password.as_bytes())
        {
            return Err("The typed password was not saved for the project.".into());
        }
        let snapshot = first_seen
            .borrow()
            .1
            .last()
            .cloned()
            .ok_or("A live project did not announce its tables.")?;
        if !snapshot
            .tables
            .iter()
            .any(|t| t.schema == "Demo Space" && t.name == "Payloads")
        {
            return Err("The announced tables are missing the demo table.".into());
        }
        let links = first_seen.borrow().0.clone();
        if !matches!(links.first(), Some(Link::Connecting { .. }))
            || links.last() != Some(&Link::Online)
        {
            return Err(format!("Unexpected link sequence {links:?}."));
        }

        // 3. The next pane for the same project connects with the saved password.
        let cached = Arc::new(snapshot);
        let (second, _) = open(
            profile(&port),
            Some((cached.clone(), crate::supabase::store::now() - 120)),
            cx,
        )?;
        let cached_shown = cx.update(|cx| second.read(cx).saved.is_some());
        activate(&second, true, cx)?;
        let link = settle(&second, cx).await?;
        if !cached_shown || !link.is_online() {
            return Err(format!("A project with a saved password was {link:?}."));
        }

        // 4. Unreachable: the last tables stay, and a project in the
        //    background does not retry.
        let (offline, offline_seen) = open(
            profile(&closed_port.to_string()),
            Some((cached.clone(), crate::supabase::store::now() - 60)),
            cx,
        )?;
        let key = endpoint(&closed_port.to_string()).keychain_key();
        secrets
            .write(&key, user, password.as_bytes())
            .await
            .map_err(|error| error.to_string())?;
        activate(&offline, true, cx)?;
        let link = settle(&offline, cx).await?;
        activate(&offline, false, cx)?;
        let kept = cx.update(|cx| {
            let pane = offline.read(cx);
            pane.saved
                .as_ref()
                .is_some_and(|saved| saved.snapshot.tables.len() == cached.tables.len())
                && pane.session.is_none()
        });
        if !matches!(link, Link::Offline { attempts: 1, .. }) || !kept {
            return Err(format!(
                "An unreachable project was {link:?}, kept tables: {kept}."
            ));
        }
        if offline_seen.borrow().0.last() != Some(&link) {
            return Err("The offline state was not announced.".into());
        }

        // 5. A saved password the server rejects waits for the user.
        let (rejected, _) = open(profile(&port), None, cx)?;
        secrets
            .write(
                &endpoint(&port).keychain_key(),
                user,
                b"definitely-not-the-password",
            )
            .await
            .map_err(|error| error.to_string())?;
        activate(&rejected, true, cx)?;
        let link = settle(&rejected, cx).await?;
        if link != Link::NeedsPassword || link.due(crate::supabase::store::now() + 3_600) {
            return Err(format!("A rejected saved password was {link:?}."));
        }
        Ok(())
    }

    async fn wait_for_cell(
        &self,
        cx: &mut AsyncApp,
        offset: usize,
        column: usize,
        text: &str,
    ) -> Result<(), String> {
        self.wait_for(cx, "the requested row to draw", |pane, cx| {
            let page = pane.page.as_ref()?;
            if pane.busy() || page.offset != offset {
                return None;
            }
            match page.grid.read(cx).first_rendered_cell(column, cx) {
                Some(Cell::Text(value)) if value == text => Some(()),
                _ => None,
            }
        })
        .await
    }
}

fn sample_footprint(name: &'static str) {
    if let Some(bytes) = metrics::footprint_bytes() {
        metrics::counter(name, bytes as f64 / 1_048_576.);
    }
}
