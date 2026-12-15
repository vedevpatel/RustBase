//! Native-window checks and timing markers for the disposable fixture.
use std::time::{Duration, Instant};

use super::{Link, Password, PostgresPane, ReadError};
use crate::{grid::Cell, metrics};
use gpui_kit::*;
use tokio_util::task::AbortOnDropHandle;

pub fn run_fixture(pane: WeakEntity<PostgresPane>, window: AnyWindowHandle, cx: &mut App) {
    let fixture = Fixture { pane, window };
    cx.spawn(async move |cx| {
        match fixture.run(cx).await {
            Ok(()) => eprintln!("postgres fixture: pages drawn and stale session results rejected"),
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

        let (generation, payloads, wide) = self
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
                Some((pane.generation, payloads, wide))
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
        self.update(cx, |pane, window, cx| {
            pane.load_page(payloads, 100, window, cx)
        })?;
        self.wait_for_cell(cx, 100, 0, "101").await?;
        sample_footprint("postgres footprint next page");
        self.update(cx, |pane, window, cx| pane.load_page(wide, 0, window, cx))?;
        self.wait_for_cell(cx, 0, 0, "1").await?;
        sample_footprint("postgres footprint wide page");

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

        let cleared = self.update(cx, |pane, window, cx| {
            pane.load_page(wide, 50, window, cx);
            pane.disconnect(cx);
            let cleared = pane.session.is_none()
                && pane.page.is_none()
                && pane.selected_table.is_none()
                && pane.pending.is_none();
            pane.form
                .user
                .update(cx, |state, cx| state.set_value(other, window, cx));
            pane.form
                .password
                .update(cx, |state, cx| state.set_value(password, window, cx));
            pane.connect(window, cx);
            pane.finish_page(
                generation,
                Err(ReadError::disconnected("stale error")),
                window,
                cx,
            );
            cleared && pane.pending.is_some() && pane.error.is_none()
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
            pane.finish_page(generation, Ok(stale), window, cx);
            previous == pane.page.as_ref().map(|page| page.grid.entity_id()) && pane.error.is_none()
        })?;
        if !unchanged {
            return Err("An old result replaced the second session's grid.".into());
        }
        self.wait_for_cell(cx, 0, 1, "second role only").await?;
        self.update(cx, |pane, _, cx| pane.disconnect(cx))?;
        self.check_failure_states(cx, &reader_name, password).await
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
                let (pending, link) =
                    self.update(cx, |pane, _, _| (pane.pending.is_some(), pane.link))?;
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

    async fn wait_for_cell(
        &self,
        cx: &mut AsyncApp,
        offset: usize,
        column: usize,
        text: &str,
    ) -> Result<(), String> {
        self.wait_for(cx, "the requested row to draw", |pane, cx| {
            let page = pane.page.as_ref()?;
            if pane.pending.is_some() || page.offset != offset {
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
