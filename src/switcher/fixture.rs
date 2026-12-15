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
/// More tables than the list once stopped at, in one project.
const MANY_TABLES: usize = 1200;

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
    /// Row position of the selection, and the rows the list built for the
    /// last frame.
    pub position: usize,
    pub built: std::ops::Range<usize>,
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
                        position: panel.selected_position(),
                        built: panel.built(),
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
        // A covered window gets no frames, and the checks of what is built
        // need frames, so keep it in front.
        cx.update(|cx| cx.activate(true));
        let _ = cx.update_window(self.window, |_, window, _| {
            window.activate_window();
            window.refresh();
        });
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

    /// Gives Analytics, which no check above opens, a catalog longer than the
    /// cached list once allowed.
    fn seed_many_tables(&self, cx: &mut AsyncApp) -> Result<(), String> {
        let seeded = self.read(cx, |view, cx| {
            let workspace = view.workspace().read(cx);
            let profile = workspace
                .profiles()
                .iter()
                .find(|profile| profile.name == "Analytics")?;
            let tables = (0..MANY_TABLES)
                .map(|n| CachedTable {
                    schema: "public".into(),
                    name: format!("table_{n:04}"),
                })
                .collect();
            Some(workspace.record_catalog(
                &profile.id,
                CatalogSnapshot {
                    role: "postgres".into(),
                    tables,
                    truncated: false,
                },
            ))
        })?;
        seeded
            .filter(|saved| *saved)
            .map(|_| ())
            .ok_or_else(|| "Could not seed a long catalog for Analytics".into())
    }

    /// The cached table list of a project with 1,200 tables builds a few rows,
    /// and its last table can be scrolled to and drawn.
    async fn check_many_tables(&self, cx: &mut AsyncApp) -> Result<(), String> {
        let started = Instant::now();
        let check = |ok: bool, what: &str| -> Result<(), String> {
            ok.then_some(())
                .ok_or_else(|| format!("{what} (after {:?})", started.elapsed()))
        };
        self.key(shortcut("k"), cx).await?;
        self.type_text("ana", cx).await?;
        let state = self.key("enter", cx).await?;
        check(
            state.active.as_deref() == Some("Analytics"),
            &format!("expected Analytics, found {:?}", state.active),
        )?;
        self.frame(cx).await;
        self.frame(cx).await;
        // The table list lives in the sidebar. A narrow window (as on a small
        // CI display) keeps that as a closed drawer, so open it to see the list.
        let opened_drawer = !self.read(cx, |view, _| view.fixture_catalog_open())?;
        if opened_drawer {
            self.key(shortcut("b"), cx).await?;
            self.frame(cx).await;
            self.frame(cx).await;
        }
        let id = self
            .read(cx, |view, cx| {
                view.workspace()
                    .read(cx)
                    .active()
                    .map(|profile| profile.id.clone())
            })?
            .ok_or("No project was active")?;
        let pane = |cx: &mut AsyncApp| {
            self.read(cx, |view, cx| {
                view.project_pane_for(&id).map(|pane| {
                    let pane = pane.read(cx);
                    (
                        pane.cached_list(),
                        pane.cached_label(MANY_TABLES - 1),
                        pane.cached_row_of(MANY_TABLES - 1),
                    )
                })
            })?
            .ok_or_else(|| "Analytics has no pane".to_string())
        };

        let ((count, built, _), expected, last_row) = pane(cx)?;
        let last_row = last_row.ok_or("the last table has no row")?;
        check(
            count == MANY_TABLES,
            &format!("the cached list holds {count} tables, not {MANY_TABLES}"),
        )?;
        check(
            built.start == 0 && !built.is_empty() && built.len() <= 60,
            &format!("{MANY_TABLES} tables built rows {built:?}, not just those in view"),
        )?;

        // Scroll to the last table. It must be built, and be the right one.
        let pane_entity = self
            .read(cx, |view, _| view.project_pane_for(&id))?
            .ok_or("Analytics has no pane")?;
        let _ = cx.update_window(self.window, |_, _, cx| {
            pane_entity.update(cx, |pane, cx| pane.scroll_cached_to(MANY_TABLES - 1, cx));
        });
        self.frame(cx).await;
        self.frame(cx).await;
        let ((_, built, last), ..) = pane(cx)?;
        check(
            built.contains(&last_row) && built.len() <= 60,
            &format!(
                "after scrolling to table {} (row {last_row}) the list built {built:?}",
                MANY_TABLES - 1
            ),
        )?;
        check(
            Some(&last) == expected.as_ref(),
            &format!("the last row built was {last:?}, not {expected:?}"),
        )?;

        // And back to the first.
        let _ = cx.update_window(self.window, |_, _, cx| {
            pane_entity.update(cx, |pane, cx| pane.scroll_cached_to(0, cx));
        });
        self.frame(cx).await;
        self.frame(cx).await;
        let ((_, built, _), ..) = pane(cx)?;
        check(
            built.contains(&0),
            &format!("after scrolling back the list built {built:?}"),
        )?;
        if opened_drawer {
            self.key(shortcut("b"), cx).await?;
        }
        Ok(())
    }

    /// The list scrolls on the frame after a key, so give the selected row a
    /// few frames to be built. A row that never appears still fails the check.
    async fn settled(&self, mut state: State, cx: &mut AsyncApp) -> Result<State, String> {
        for _ in 0..5 {
            if state.built.contains(&state.position) {
                break;
            }
            self.frame(cx).await;
            state = self.state(cx)?;
        }
        Ok(state)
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
        self.seed_many_tables(cx)?;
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

        // The list is virtual: a few rows are built, not all of them, and the
        // selection is always one of them as it moves through the whole list.
        check(
            !state.built.is_empty() && state.built.len() <= 16,
            &format!(
                "built rows {:?} of {}, not just those in view",
                state.built, state.visible
            ),
        )?;
        for step in 0..PROJECTS + 1 {
            let state = self.key("down", cx).await?;
            let state = self.settled(state, cx).await?;
            check(
                state.built.contains(&state.position),
                &format!(
                    "after {} Down presses row {} was selected but only {:?} was built",
                    step + 1,
                    state.position,
                    state.built
                ),
            )?;
        }
        let state = self.key("up", cx).await?;
        let state = self.settled(state, cx).await?;
        check(
            state.position == PROJECTS && state.built.contains(&PROJECTS),
            &format!(
                "Up from the first row selected row {} with {:?} built, not the last",
                state.position, state.built
            ),
        )?;
        let state = self.key("down", cx).await?;
        let state = self.settled(state, cx).await?;
        check(
            state.position == 0 && state.built.contains(&0),
            &format!(
                "Down from the last row selected row {} with {:?} built, not the first",
                state.position, state.built
            ),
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

        // A row far down the list opens the project it names, not the one at
        // that position in some other order.
        self.key(shortcut("k"), cx).await?;
        let mut far = self.state(cx)?;
        for _ in 0..=PROJECTS {
            if far.position >= 25 {
                break;
            }
            far = self.key("down", cx).await?;
            far = self.settled(far, cx).await?;
            check(
                far.built.contains(&far.position),
                &format!(
                    "row {} was selected but only {:?} was built",
                    far.position, far.built
                ),
            )?;
        }
        let name = far
            .selected
            .clone()
            .ok_or("no row was selected after moving down")?;
        check(
            far.position >= 25 && name != "Self-hosted staging",
            &format!("row {} {name} is not far from the top", far.position),
        )?;
        let state = self.key("enter", cx).await?;
        check(
            !state.open && state.active.as_deref() == Some(name.as_str()),
            &format!("Enter on {name} left {:?} active", state.active),
        )?;

        self.check_many_tables(cx).await?;
        Ok(())
    }
}

/// Cmd on macOS, Ctrl elsewhere, matching the app's bindings.
fn shortcut(key: &str) -> &'static str {
    match (cfg!(target_os = "macos"), key) {
        (true, "k") => "cmd-k",
        (false, "k") => "ctrl-k",
        (true, "b") => "cmd-b",
        (false, "b") => "ctrl-b",
        _ => unreachable!("only the switcher and sidebar shortcuts are used"),
    }
}
