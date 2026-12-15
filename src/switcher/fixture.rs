//! `--script switcher-fixture`: drives the switcher with real key events
//! through the window and checks what it shows and does. The workspace is
//! seeded in memory; no connection is made and nothing is read from the
//! network or the OS keychain.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::*;

use crate::app::RustBase;
use crate::postgres::Endpoint;
use crate::supabase::cache::{CachedTable, CatalogSnapshot};
use crate::supabase::management::{Discovery, Organization, Project};
use crate::supabase::store::Profile;
use crate::supabase::workspace::Workspace;

const ORGANIZATIONS: [(&str, &str); 3] = [("acme", "Acme"), ("hobby", "Hobby"), ("labs", "Labs")];

/// The named projects the checks look for, then generated ones to make the
/// list a realistic length.
const NAMED: [(&str, &str); 3] = [
    ("Billing", "acme"),
    ("Analytics", "acme"),
    ("Blog", "hobby"),
];
pub const PROJECTS: usize = 40;

fn project_ref(index: usize) -> String {
    // References are 20 lowercase letters.
    let mut letters = format!("{index:020x}").into_bytes();
    for byte in &mut letters {
        *byte = b'a' + (*byte as char).to_digit(16).unwrap_or(0) as u8;
    }
    String::from_utf8(letters).expect("ASCII letters")
}

fn project_name(index: usize) -> String {
    match NAMED.get(index) {
        Some((name, _)) => (*name).to_owned(),
        None => format!("Service {index:02}"),
    }
}

/// Saves `PROJECTS` projects under one account, each with cached tables, plus
/// one self-hosted database.
pub fn seed(workspace: &mut Workspace) {
    let account = workspace.add_account("Acme").expect("in-memory store");
    let mut projects = Vec::new();
    for index in 0..PROJECTS {
        let slug = match NAMED.get(index) {
            Some((_, slug)) => *slug,
            None => ORGANIZATIONS[index % ORGANIZATIONS.len()].0,
        };
        projects.push(Project {
            project_ref: project_ref(index),
            name: project_name(index),
            organization_slug: slug.to_owned(),
            region: "us-east-1".into(),
            status: "ACTIVE_HEALTHY".into(),
            is_branch: false,
        });
    }
    let discovery = Discovery {
        organizations: ORGANIZATIONS
            .iter()
            .map(|(slug, name)| Organization {
                slug: (*slug).into(),
                name: (*name).into(),
            })
            .collect(),
        projects: projects.clone(),
        inaccessible: Vec::new(),
        truncated: false,
    };
    workspace.record_discovery(&account.id, discovery);
    for (index, project) in projects.iter().enumerate() {
        let endpoint = Endpoint {
            host: format!("db.{}.supabase.co", project.project_ref),
            port: 5432,
            database: "postgres".into(),
            user: "postgres".into(),
            ca_file: None,
        };
        let profile = Profile::new(
            Some(account.id.clone()),
            Some(project.project_ref.clone()),
            &project.name,
            &endpoint,
        );
        let saved = workspace.save_profile(&profile).expect("in-memory store");
        // 40 to 200 tables, in a few schemas, as a real project might have.
        let count = 40 + (index * 37) % 161;
        let tables = (0..count)
            .map(|n| CachedTable {
                schema: ["public", "auth", "storage", "billing"][n % 4].into(),
                name: format!("table_{n:03}"),
            })
            .collect();
        workspace.record_catalog(
            &saved.id,
            CatalogSnapshot {
                role: "postgres".into(),
                tables,
                truncated: false,
            },
        );
    }
    let endpoint = Endpoint {
        host: "pg.internal".into(),
        port: 5432,
        database: "app".into(),
        user: "app".into(),
        ca_file: None,
    };
    let manual = Profile::new(None, None, "Self-hosted staging", &endpoint);
    workspace.save_profile(&manual).expect("in-memory store");
}

pub fn run_fixture(view: WeakEntity<RustBase>, window: AnyWindowHandle, cx: &mut App) {
    let fixture = Fixture { view, window };
    cx.spawn(async move |cx| {
        match fixture.run(cx).await {
            Ok(()) => eprintln!(
                "switcher fixture: open, filter, navigate, cancel, pick, reopen on the active project and empty results"
            ),
            Err(error) => {
                eprintln!("switcher fixture failed: {error}");
                std::process::exit(1);
            }
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// Raised only while the driver itself dispatches a key.
static DRIVER_KEY: AtomicBool = AtomicBool::new(false);

/// Drops every key the driver did not send, so a person typing while a
/// benchmark runs cannot change what the window shows. Runs before bindings
/// and text input, and stays installed for the life of the app.
pub(super) fn isolate_keyboard(cx: &mut App) {
    cx.intercept_keystrokes(|_, _, cx| {
        if !DRIVER_KEY.load(Ordering::Acquire) {
            cx.stop_propagation();
        }
    })
    .detach();
}

pub(super) struct Fixture {
    pub(super) view: WeakEntity<RustBase>,
    pub(super) window: AnyWindowHandle,
}

/// What the switcher and the app show right now.
#[derive(Debug, Default)]
pub(super) struct State {
    pub open: bool,
    pub selected: Option<String>,
    pub query: String,
    pub visible: usize,
    pub active: Option<String>,
}

impl Fixture {
    pub(super) fn read<T>(
        &self,
        cx: &mut AsyncApp,
        read: impl FnOnce(&RustBase, &App) -> T,
    ) -> Result<T, String> {
        cx.update_window(self.window, |_, _, cx| {
            let view = self
                .view
                .upgrade()
                .ok_or("The fixture window closed.".to_string())?;
            Ok(read(view.read(cx), cx))
        })
        .map_err(|_| "The fixture window closed.".to_string())?
    }

    pub(super) fn state(&self, cx: &mut AsyncApp) -> Result<State, String> {
        self.read(cx, |view, cx| {
            let active = view
                .workspace()
                .read(cx)
                .active()
                .map(|profile| profile.name.clone());
            match view.switcher_panel() {
                Some(panel) => {
                    let panel = panel.read(cx);
                    State {
                        open: true,
                        selected: panel.selected_name().map(str::to_owned),
                        query: panel.input().read(cx).value().to_string(),
                        visible: panel.visible(),
                        active,
                    }
                }
                None => State {
                    active,
                    ..State::default()
                },
            }
        })
    }

    pub(super) async fn frame(&self, cx: &mut AsyncApp) {
        let _ = cx.update_window(self.window, |_, window, _| window.refresh());
        cx.background_executor()
            .timer(Duration::from_millis(60))
            .await;
    }

    /// Sends a key as though typed: bindings first, then the focused field.
    pub(super) fn dispatch(&self, keystroke: Keystroke, cx: &mut AsyncApp) {
        // Dispatch is synchronous on the main thread, so no real key event can
        // arrive while the flag is up.
        DRIVER_KEY.store(true, Ordering::Release);
        let _ = cx.update_window(self.window, |_, window, cx| {
            window.dispatch_keystroke(keystroke, cx);
        });
        DRIVER_KEY.store(false, Ordering::Release);
    }

    /// Sends a key down the same path without the driver's flag, which is how
    /// a person's key press reaches the window. Used to check the guard.
    pub(super) fn dispatch_foreign(&self, keystroke: Keystroke, cx: &mut AsyncApp) {
        let _ = cx.update_window(self.window, |_, window, cx| {
            window.dispatch_keystroke(keystroke, cx);
        });
    }

    async fn key(&self, key: &'static str, cx: &mut AsyncApp) -> Result<State, String> {
        self.dispatch(Keystroke::parse(key).expect("valid keystroke"), cx);
        self.frame(cx).await;
        self.state(cx)
    }

    async fn type_text(&self, text: &str, cx: &mut AsyncApp) -> Result<State, String> {
        for c in text.chars() {
            let key = c.to_string();
            self.dispatch(
                Keystroke {
                    modifiers: Modifiers::default(),
                    key: key.clone(),
                    key_char: Some(key),
                },
                cx,
            );
            self.frame(cx).await;
        }
        self.state(cx)
    }

    async fn run(&self, cx: &mut AsyncApp) -> Result<(), String> {
        // Let the window draw once, so focus and key bindings are in place.
        cx.background_executor()
            .timer(Duration::from_millis(300))
            .await;
        let _ = cx.update_window(self.window, |_, window, _| window.activate_window());
        let started = Instant::now();
        let check = |ok: bool, what: &str| -> Result<(), String> {
            ok.then_some(())
                .ok_or_else(|| format!("{what} (after {:?})", started.elapsed()))
        };

        // Cmd-K opens it listing every saved project, nothing selected by query.
        let state = self.key(shortcut("k"), cx).await?;
        check(state.open, "Cmd-K did not open the switcher")?;
        check(
            state.visible == PROJECTS + 1,
            &format!("expected {} rows, found {}", PROJECTS + 1, state.visible),
        )?;
        check(
            state.active.is_none(),
            "a project was active before any pick",
        )?;

        // Typing narrows the list and selects the best match.
        let state = self.type_text("ana", cx).await?;
        check(
            state.query == "ana",
            &format!("typed text was {:?}", state.query),
        )?;
        check(
            state.selected.as_deref() == Some("Analytics") && state.visible == 1,
            &format!(
                "'ana' showed {:?} of {} rows",
                state.selected, state.visible
            ),
        )?;

        // Organization names match too: "labs" finds the Labs projects.
        for _ in 0..3 {
            self.key("backspace", cx).await?;
        }
        let state = self.type_text("labs", cx).await?;
        check(
            state.visible > 1
                && state
                    .selected
                    .as_deref()
                    .is_some_and(|n| n.starts_with("Service")),
            &format!(
                "'labs' showed {:?} of {} rows",
                state.selected, state.visible
            ),
        )?;

        // Down and up move the selection, and wrap.
        let first = state.selected.clone();
        let second = self.key("down", cx).await?.selected;
        check(second != first, "Down did not move the selection")?;
        let back = self.key("up", cx).await?.selected;
        check(back == first, "Up did not return to the first row")?;
        let wrapped = self.key("up", cx).await?.selected;
        check(wrapped != first, "Up from the first row did not wrap")?;
        let again = self.key("down", cx).await?.selected;
        check(again == first, "Down from the last row did not wrap")?;

        // Ctrl-N and Ctrl-P do the same.
        let next = self.key("ctrl-n", cx).await?.selected;
        check(next == second, "Ctrl-N did not move down")?;
        let previous = self.key("ctrl-p", cx).await?.selected;
        check(previous == first, "Ctrl-P did not move up")?;

        // Escape closes it and leaves the project alone.
        let state = self.key("escape", cx).await?;
        check(!state.open, "Escape did not close the switcher")?;
        check(state.active.is_none(), "Escape switched project")?;

        // Pick a project by name.
        self.key(shortcut("k"), cx).await?;
        self.type_text("blog", cx).await?;
        let state = self.key("enter", cx).await?;
        check(!state.open, "Enter did not close the switcher")?;
        check(
            state.active.as_deref() == Some("Blog"),
            &format!("expected Blog to be active, found {:?}", state.active),
        )?;
        let blog_open = self.read(cx, |view, cx| {
            view.workspace()
                .read(cx)
                .active()
                .is_some_and(|profile| view.has_project_pane(&profile.id))
        })?;
        check(blog_open, "Picking a project did not open its pane")?;

        // Reopening starts on the active project, and no match does nothing.
        let state = self.key(shortcut("k"), cx).await?;
        check(
            state.selected.as_deref() == Some("Blog"),
            &format!("reopened on {:?}, not the active project", state.selected),
        )?;
        let state = self.type_text("zzzz", cx).await?;
        check(
            state.visible == 0 && state.selected.is_none(),
            "'zzzz' matched a project",
        )?;
        let state = self.key("enter", cx).await?;
        check(
            state.open && state.active.as_deref() == Some("Blog"),
            "Enter with no match closed the switcher or switched project",
        )?;
        let state = self.key("escape", cx).await?;
        check(!state.open, "Escape did not close an empty switcher")?;

        // Self-hosted databases are listed and found by their host.
        self.key(shortcut("k"), cx).await?;
        let state = self.type_text("internal", cx).await?;
        check(
            state.selected.as_deref() == Some("Self-hosted staging") && state.visible == 1,
            &format!("'internal' showed {:?}", state.selected),
        )?;
        let state = self.key("enter", cx).await?;
        check(
            state.active.as_deref() == Some("Self-hosted staging"),
            "A self-hosted project could not be picked",
        )?;
        Ok(())
    }
}

/// Cmd on macOS, Ctrl elsewhere, matching the app's bindings.
fn shortcut(key: &str) -> &'static str {
    match (cfg!(target_os = "macos"), key) {
        (true, "k") => "cmd-k",
        (false, "k") => "ctrl-k",
        _ => unreachable!("only the switcher shortcut is used"),
    }
}
