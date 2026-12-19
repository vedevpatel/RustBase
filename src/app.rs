use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable as _, Selectable as _};
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::grid::{GridConfig, GridPane};
use crate::launch::{Launch, LaunchEvent};
use crate::layout::{Mode, SidebarState};
use crate::postgres::{
    Endpoint, OnOpen, PaneEvent, PostgresPane, Step, bind_catalog_keys, stop_label,
};
use crate::supabase;
use crate::supabase::cache::{Cache, CatalogSnapshot};
use crate::supabase::keychain::{AppSecrets, GpuiSecrets};
use crate::supabase::management::Discovery;
use crate::supabase::pane::{SupabaseEvent, SupabasePane};
use crate::supabase::store::{Profile, Store};
use crate::supabase::switcher::entries;
use crate::supabase::workspace::Link;
use crate::supabase::workspace::{OpenProjects, Workspace};
use crate::switcher::{Switcher, SwitcherEvent};
use crate::theme::{Tone, size, space, text};
use crate::ui::{button_text, dot, icon, link_status, meta, tabular_figures, wordmark};

#[cfg(feature = "trace")]
mod fixture;
#[cfg(feature = "trace")]
pub use fixture::{
    run as run_shell_fixture, run_bench as run_catalog_bench, run_catalog as run_catalog_fixture,
    run_connection as run_connection_fixture, run_gallery as run_catalog_gallery,
    run_launch as run_launch_fixture,
};

#[cfg(feature = "trace")]
pub(crate) use fixture::{capture_window, sort_probe};

const CONTEXT: &str = "RustBase";
/// The key context of the sidebar drawer, so Escape closes it.
const DRAWER_CONTEXT: &str = "Drawer";

gpui_kit::actions!(
    rustbase,
    [
        Quit,
        ToggleSidebar,
        NextProject,
        OpenSwitcher,
        ConnectSupabase,
        ConnectPostgres,
        CloseDrawer,
        FocusCatalogSearch,
        OpenSort,
        OpenFilter,
    ]
);

/// Cmd on macOS, Ctrl elsewhere. `KeyBinding::new` does not resolve `secondary-`.
macro_rules! primary {
    ($key:literal) => {
        if cfg!(target_os = "macos") {
            concat!("cmd-", $key)
        } else {
            concat!("ctrl-", $key)
        }
    };
}

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(primary!("q"), Quit, None),
        KeyBinding::new(primary!("b"), ToggleSidebar, Some(CONTEXT)),
        KeyBinding::new(primary!("shift-p"), NextProject, Some(CONTEXT)),
        KeyBinding::new(primary!("k"), OpenSwitcher, Some(CONTEXT)),
        // `/` focuses the table search, but never while any text field has
        // focus: there it is just a character.
        KeyBinding::new("/", FocusCatalogSearch, Some("RustBase && !Input")),
        // `S` opens the sort popover under the same rule, and not while the
        // popover or one of its menus already has focus.
        KeyBinding::new(
            "s",
            OpenSort,
            Some("RustBase && !Input && !SortEditor && !FilterEditor && !PopupMenu"),
        ),
        // `F` opens the filter builder under the same rule.
        KeyBinding::new(
            "f",
            OpenFilter,
            Some("RustBase && !Input && !SortEditor && !FilterEditor && !PopupMenu"),
        ),
        KeyBinding::new("escape", CloseDrawer, Some(DRAWER_CONTEXT)),
        // The switcher treats these as its own Up and Down.
        KeyBinding::new(
            "ctrl-n",
            gpui_kit::component::input::MoveDown,
            Some("Switcher"),
        ),
        KeyBinding::new(
            "ctrl-p",
            gpui_kit::component::input::MoveUp,
            Some("Switcher"),
        ),
    ]);
    bind_catalog_keys(cx);
    crate::launch::bind_keys(cx);
}

/// The shortcut that opens the project switcher, as shown in the header.
const SWITCHER_HINT: &str = if cfg!(target_os = "macos") {
    "⌘ K"
} else {
    "Ctrl K"
};

/// What fills the window below the header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Screen {
    /// Saved projects and the two ways to connect.
    Launch,
    /// A saved project's tables and rows.
    Project,
    /// The manual PostgreSQL form, and the browser once it is connected.
    Postgres,
    /// Supabase accounts and their projects.
    Supabase,
    /// The seeded million-row grid, for development and benchmarks.
    Synthetic,
}

/// Window state with no GPUI dependency, so it can be unit tested.
struct Shell {
    screen: Screen,
    sidebar: SidebarState,
    mode: Mode,
}

impl Shell {
    fn new(screen: Screen) -> Self {
        Self {
            screen,
            sidebar: SidebarState::default(),
            mode: Mode::Docked,
        }
    }

    fn show(&mut self, screen: Screen) {
        self.screen = screen;
    }

    fn toggle_sidebar(&mut self) {
        self.sidebar.toggle(self.mode);
    }

    /// Follows the window width; returns whether the layout mode changed.
    fn resize(&mut self, width: f32) -> bool {
        let mode = Mode::for_width(width);
        if mode == self.mode {
            return false;
        }
        self.mode = mode;
        self.sidebar.mode_changed();
        true
    }
}

pub struct RustBase {
    focus: FocusHandle,
    /// Tracks the catalog sidebar, docked or drawer, so focus inside it can be
    /// told apart from focus elsewhere.
    sidebar_focus: FocusHandle,
    /// Where focus returns when the drawer closes without a table chosen.
    drawer_restore: Option<FocusReturn>,
    /// Where Escape sends focus from a docked sidebar, when `/` brought it
    /// there.
    search_restore: Option<FocusReturn>,
    shell: Shell,
    /// The seeded grid. Built only when it was asked for.
    grid: Option<Entity<GridPane>>,
    launch: Entity<Launch>,
    postgres: Option<Entity<PostgresPane>>,
    workspace: Entity<Workspace>,
    secrets: Rc<AppSecrets>,
    supabase: Option<Entity<SupabasePane>>,
    /// Panes for projects opened this session, most recent last.
    projects: OpenProjects<Entity<PostgresPane>>,
    /// Shown above the work area when local storage could not be opened.
    notice: Option<String>,
    switcher: Option<OpenSwitcherState>,
    /// The pane whose table was just chosen in the drawer: its grid takes
    /// focus when the rows arrive, if the user is still where the pick left
    /// them. Anything the user does in the meantime drops it.
    awaiting_grid: Option<EntityId>,
}

/// The switcher while it is open, and where focus returns when it closes.
struct OpenSwitcherState {
    panel: Entity<Switcher>,
    restore: Option<FocusReturn>,
    _subscription: Subscription,
}

/// What the window was showing when a focus target was noted: the screen, and
/// the project pane on it. A pane is identified by its entity, so a project
/// that was closed and opened again is a different pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Scene {
    screen: Screen,
    pane: Option<EntityId>,
}

/// A place focus can go back to, with the scene it belonged to. Weak, so a
/// grid that was replaced is not kept alive. Focus only returns here if the
/// window still shows that scene: a handle can outlive the screen it was on,
/// and focusing it then would leave keyboard input going nowhere.
struct FocusReturn {
    handle: WeakFocusHandle,
    scene: Scene,
}

impl RustBase {
    fn scene(&self, cx: &App) -> Scene {
        Scene {
            screen: self.shell.screen,
            pane: self.browser_pane(cx).map(|pane| pane.entity_id()),
        }
    }

    /// Drops the places Escape would send focus back to. Called whenever the
    /// project or screen they belong to goes away; `focus_target` also checks
    /// the scene, so a target that slips past this is still refused.
    fn forget_focus_targets(&mut self) {
        self.drawer_restore = None;
        self.search_restore = None;
    }

    /// Notes where focus is now, to come back to.
    fn note_focus(&self, window: &Window, cx: &App) -> Option<FocusReturn> {
        Some(FocusReturn {
            handle: window.focused(cx)?.downgrade(),
            scene: self.scene(cx),
        })
    }

    /// The noted place, if it can still take focus: it exists, and the window
    /// shows what it showed then.
    fn focus_target(&self, noted: Option<FocusReturn>, cx: &App) -> Option<FocusHandle> {
        let noted = noted?;
        if noted.scene != self.scene(cx) {
            return None;
        }
        noted.handle.upgrade()
    }

    /// `synthetic` starts on the seeded grid (see `--grid`); otherwise the
    /// window opens on the project launch screen, and the grid is never built.
    pub fn view(
        config: GridConfig,
        synthetic: bool,
        isolated: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let opened = std::time::Instant::now();
        let (store, mut notice) = supabase::open_store(isolated);
        let cache = Cache::new(store.clone());
        let open = opened.elapsed();
        let workspace = Workspace::load(store, cache.clone()).unwrap_or_else(|error| {
            notice = Some(format!("Could not read saved projects: {error}"));
            let store = Arc::new(Store::open_in_memory().expect("in-memory database opens"));
            Workspace::load(store.clone(), Cache::new(store)).expect("an empty database loads")
        });
        crate::metrics::storage_loaded(open, opened.elapsed() - open);
        // Reading the cache from disk can wait: until it finishes, lookups
        // read SQLite directly and return the same answers.
        let warm = cx.background_executor().spawn(async move {
            let started = std::time::Instant::now();
            // Failures only mean lookups keep reading from disk.
            let _ = cache.warm::<Discovery>();
            let _ = cache.warm::<CatalogSnapshot>();
            crate::metrics::cache_warmed(started.elapsed());
        });
        warm.detach();
        let secrets = Rc::new(AppSecrets::Os(GpuiSecrets::new(cx.to_async())));
        let workspace = cx.new(|_| workspace);
        cx.new(|cx: &mut Context<Self>| {
            cx.observe(&workspace, |_, _, cx| cx.notify()).detach();
            let grid = synthetic.then(|| cx.new(|cx| GridPane::new(config, window, cx)));
            let launch = cx.new(|cx| Launch::new(workspace.clone(), cx));
            cx.subscribe_in(
                &launch,
                window,
                |this, _, event: &LaunchEvent, window, cx| match event {
                    LaunchEvent::Open(id) => this.switch_project(id, window, cx),
                    LaunchEvent::ConnectSupabase => this.connect_supabase(window, cx),
                    LaunchEvent::ConnectPostgres => this.connect_postgres(window, cx),
                },
            )
            .detach();
            let focus = cx.focus_handle();
            // Start in the grid so arrow keys work immediately.
            match &grid {
                Some(grid) => window.focus(&grid.read(cx).focus_handle(cx), cx),
                None => window.focus(&focus, cx),
            }
            Self {
                focus,
                sidebar_focus: cx.focus_handle(),
                drawer_restore: None,
                search_restore: None,
                shell: Shell::new(if grid.is_some() {
                    Screen::Synthetic
                } else {
                    Screen::Launch
                }),
                grid,
                launch,
                postgres: None,
                workspace,
                secrets,
                supabase: None,
                projects: OpenProjects::default(),
                notice,
                switcher: None,
                awaiting_grid: None,
            }
        })
    }

    pub fn grid(&self) -> Option<&Entity<GridPane>> {
        self.grid.as_ref()
    }

    #[cfg(feature = "trace")]
    pub fn open_postgres_fixture(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<PostgresPane> {
        // Fixtures must not touch a developer's keychain.
        self.secrets = Rc::new(AppSecrets::Memory(Default::default()));
        self.show_postgres(window, cx)
    }

    fn show(&mut self, screen: Screen, cx: &mut Context<Self>) {
        self.awaiting_grid = None;
        if self.shell.screen != screen {
            self.forget_focus_targets();
        }
        self.shell.show(screen);
        cx.notify();
    }

    fn show_launch(&mut self, cx: &mut Context<Self>) {
        self.show(Screen::Launch, cx);
    }

    fn show_supabase(&mut self, cx: &mut Context<Self>) {
        self.show(Screen::Supabase, cx);
    }

    /// "Connect Supabase": the project list for a known account, or the
    /// token dialog for a first one.
    fn connect_supabase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_supabase(cx);
        self.ensure_supabase(window, cx);
        if self.workspace.read(cx).accounts().is_empty()
            && let Some(pane) = self.supabase.clone()
        {
            pane.update(cx, |pane, cx| pane.sign_in(None, window, cx));
        }
    }

    /// The account list, over whatever is on screen.
    fn open_accounts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_supabase(window, cx);
        if let Some(pane) = self.supabase.clone() {
            pane.update(cx, |pane, cx| pane.open_accounts(window, cx));
        }
    }

    /// Opens the PostgreSQL connection dialog over whatever is on screen. A
    /// manual connection that is already live is shown instead.
    fn connect_postgres(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.ensure_postgres(window, cx);
        if pane.read(cx).is_connected() {
            self.show(Screen::Postgres, cx);
        } else {
            pane.update(cx, |pane, cx| pane.open_connect_dialog(window, cx));
        }
    }

    #[cfg(feature = "trace")]
    fn show_postgres(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<PostgresPane> {
        self.show(Screen::Postgres, cx);
        self.ensure_postgres(window, cx)
    }

    fn ensure_postgres(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<PostgresPane> {
        if let Some(pane) = &self.postgres {
            return pane.clone();
        }
        let secrets = self.secrets.clone();
        let pane = cx.new(|cx| PostgresPane::new(secrets, window, cx));
        cx.subscribe_in(
            &pane,
            window,
            |this, pane, event: &PaneEvent, window, cx| match event {
                PaneEvent::Save(endpoint) => {
                    this.save_manual_connection(endpoint, cx);
                    pane.update(cx, |pane, cx| pane.saved_as_project(cx));
                }
                PaneEvent::PageSettled(grid) => this.page_settled(pane, grid, window, cx),
                PaneEvent::CatalogDismissed => this.catalog_dismissed(window, cx),
                // The connection the dialog was opened for is up: show it.
                PaneEvent::Link(Link::Online) => this.show(Screen::Postgres, cx),
                _ => {}
            },
        )
        .detach();
        // The header and status bar read this pane's state.
        cx.observe(&pane, |this, _, cx| {
            if this.shell.screen == Screen::Postgres {
                cx.notify();
            }
        })
        .detach();
        self.postgres = Some(pane.clone());
        pane
    }

    /// Keeps a manual connection as a project without an account, so
    /// self-hosted servers appear in the switcher beside Supabase projects.
    fn save_manual_connection(
        &mut self,
        endpoint: &Endpoint,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let profile = Profile::new(None, None, &endpoint.host, endpoint);
        match self
            .workspace
            .update(cx, |workspace, _| workspace.save_profile(&profile))
        {
            Ok(saved) => {
                self.sync_link(&saved.id, cx);
                Some(saved.id)
            }
            Err(error) => {
                self.notice = Some(format!("Could not save the connection: {error}"));
                cx.notify();
                None
            }
        }
    }

    /// Saving a connection that is already a project updates that project,
    /// and the workspace starts its link over. If the project is open, its
    /// pane still holds the real state (a session, or a password it is
    /// waiting for), so the header must follow the pane, not the reset.
    fn sync_link(&mut self, profile_id: &str, cx: &mut Context<Self>) {
        let Some(link) = self
            .project_pane(profile_id)
            .map(|pane| pane.read(cx).link())
        else {
            return;
        };
        self.workspace.update(cx, |workspace, _| {
            if let Some(slot) = workspace.link_mut(profile_id) {
                *slot = link;
            }
        });
        cx.notify();
    }

    fn ensure_supabase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.supabase.is_none() {
            self.create_supabase(supabase::accounts::api_base(), window, cx);
        }
    }

    fn create_supabase(
        &mut self,
        api_base: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SupabasePane> {
        let (workspace, secrets) = (self.workspace.clone(), self.secrets.clone());
        let pane = cx.new(|cx| SupabasePane::new(workspace, secrets, api_base, window, cx));
        cx.subscribe_in(
            &pane,
            window,
            |this, _, event: &SupabaseEvent, window, cx| match event {
                SupabaseEvent::OpenPostgres => this.connect_postgres(window, cx),
                SupabaseEvent::ShowProjects => this.show_supabase(cx),
                SupabaseEvent::Added(profile_id) => {
                    this.sync_link(profile_id, cx);
                    this.switch_project(profile_id, window, cx)
                }
                SupabaseEvent::AccountRemoved(profiles) => this.remove_projects(profiles, cx),
            },
        )
        .detach();
        self.supabase = Some(pane.clone());
        pane
    }

    /// Opens the Supabase section against a local mock API, with an in-memory
    /// keychain.
    #[cfg(feature = "trace")]
    pub fn open_supabase_fixture(
        &mut self,
        api_base: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SupabasePane> {
        self.show(Screen::Supabase, cx);
        self.secrets = Rc::new(AppSecrets::Memory(Default::default()));
        self.create_supabase(api_base, window, cx)
    }

    /// Switches the active project. The cached tables and the connection
    /// state come from memory, so the switch does no I/O; a project that is
    /// not connected starts connecting in the background.
    fn switch_project(&mut self, profile_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.awaiting_grid = None;
        // What focus would go back to belongs to the project being left.
        self.forget_focus_targets();
        // The search field in the sidebar belongs to the project being left.
        if self.sidebar_focus.contains_focused(window, cx) {
            window.focus(&self.focus, cx);
        }
        let previous = self
            .workspace
            .read(cx)
            .active()
            .map(|profile| profile.id.clone());
        let Some(switched) = self
            .workspace
            .update(cx, |workspace, _| workspace.switch_to(profile_id))
        else {
            return;
        };
        if let Some(previous) = previous.filter(|previous| previous != profile_id)
            && let Some(pane) = self.project_pane(&previous)
        {
            pane.update(cx, |pane, cx| pane.set_active(false, window, cx));
        }
        let pane = match self.project_pane(profile_id) {
            Some(pane) => pane,
            None => {
                let saved = switched
                    .catalog
                    .value
                    .clone()
                    .zip(switched.catalog.fetched_at);
                let secrets = self.secrets.clone();
                let pane = cx.new(|cx| {
                    PostgresPane::for_profile(
                        &switched.profile,
                        saved,
                        switched.link,
                        secrets,
                        window,
                        cx,
                    )
                });
                let id = switched.profile.id.clone();
                cx.subscribe_in(
                    &pane,
                    window,
                    move |this, sender, event: &PaneEvent, window, cx| {
                        // Only the pane now registered for this project may speak
                        // for it: a closed pane says nothing more, and neither does
                        // an older one for a project that was opened again.
                        let current = this.project_pane(&id).map(|pane| pane.entity_id());
                        if current != Some(sender.entity_id()) {
                            return;
                        }
                        match event {
                            PaneEvent::Link(link) => {
                                this.workspace.update(cx, |workspace, _| {
                                    if let Some(slot) = workspace.link_mut(&id) {
                                        *slot = *link;
                                    }
                                });
                                cx.notify();
                            }
                            PaneEvent::Catalog(snapshot) => {
                                // The write goes to SQLite, so it stays off the UI thread.
                                let cache = this.workspace.read(cx).cache().clone();
                                let (id, snapshot) = (id.clone(), snapshot.clone());
                                cx.background_executor()
                                    .spawn(async move {
                                        cache.record(&id, snapshot);
                                    })
                                    .detach();
                            }
                            PaneEvent::PageSettled(grid) => {
                                this.page_settled(sender, grid, window, cx)
                            }
                            PaneEvent::CatalogDismissed => this.catalog_dismissed(window, cx),
                            PaneEvent::Save(_) => {}
                        }
                    },
                )
                .detach();
                // The status bar and table list read the active pane's state.
                let observed = switched.profile.id.clone();
                cx.observe(&pane, move |this, _, cx| {
                    let active = this.workspace.read(cx).active().map(|p| p.id.clone());
                    if this.shell.screen == Screen::Project && active.as_ref() == Some(&observed) {
                        cx.notify();
                    }
                })
                .detach();
                // Pane first, so its own events pass the guard above.
                for (id, closed) in self.projects.open(profile_id, pane.clone()) {
                    self.close_project(&id, &closed, cx);
                }
                pane
            }
        };
        pane.update(cx, |pane, cx| pane.set_active(true, window, cx));
        self.show(Screen::Project, cx);
    }

    /// Opens a saved project exactly as choosing it in the switcher does.
    #[cfg(feature = "trace")]
    pub fn fixture_open_project(
        &mut self,
        profile_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<PostgresPane>> {
        self.switch_project(profile_id, window, cx);
        self.project_pane(profile_id)
    }

    /// What removing an account does to its open projects.
    #[cfg(feature = "trace")]
    pub fn fixture_remove_projects(&mut self, profiles: &[String], cx: &mut Context<Self>) {
        self.remove_projects(profiles, cx);
    }

    /// Whether the table sidebar is showing, docked or as the open drawer.
    #[cfg(feature = "trace")]
    pub fn fixture_catalog_open(&self) -> bool {
        self.shell.sidebar.open(self.shell.mode)
    }

    #[cfg(feature = "trace")]
    pub fn fixture_pane(&self, profile_id: &str) -> Option<Entity<PostgresPane>> {
        self.project_pane(profile_id)
    }

    fn project_pane(&self, profile_id: &str) -> Option<Entity<PostgresPane>> {
        self.projects.get(profile_id).cloned()
    }

    /// The pane whose tables, toolbar and status bar the window shows, if any.
    fn browser_pane(&self, cx: &App) -> Option<Entity<PostgresPane>> {
        match self.shell.screen {
            Screen::Project => {
                let id = self.workspace.read(cx).active()?.id.clone();
                self.project_pane(&id)
            }
            Screen::Postgres => self
                .postgres
                .clone()
                .filter(|pane| !pane.read(cx).is_form()),
            _ => None,
        }
    }

    /// An account was removed: its projects close, and with them their
    /// panes, searches and highlights.
    fn remove_projects(&mut self, profiles: &[String], cx: &mut Context<Self>) {
        self.forget_focus_targets();
        for id in profiles {
            if let Some(closed) = self.projects.remove(id) {
                self.close_project(id, &closed, cx);
            }
        }
        cx.notify();
    }

    /// Closes a project's session to make room for another. Its pending work
    /// stops, and its connection state stops claiming a live session, so
    /// switching back connects again. Its cached tables stay.
    fn close_project(&mut self, id: &str, pane: &Entity<PostgresPane>, cx: &mut Context<Self>) {
        if self.awaiting_grid == Some(pane.entity_id()) {
            self.awaiting_grid = None;
        }
        pane.update(cx, |pane, _| pane.release());
        self.workspace
            .update(cx, |workspace, _| workspace.release(id));
    }

    /// Opens the switcher over the window. The rows come from memory, so it
    /// appears on the next frame whatever the network is doing.
    fn open_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.switcher.is_some() {
            return;
        }
        self.awaiting_grid = None;
        let rows = entries(self.workspace.read(cx));
        let restore = self.note_focus(window, cx);
        let panel = cx.new(|cx| Switcher::new(rows, window, cx));
        let subscription = cx.subscribe_in(
            &panel,
            window,
            |this, _, event: &SwitcherEvent, window, cx| match event {
                SwitcherEvent::Pick(id) => {
                    this.close_switcher(false, window, cx);
                    this.switch_project(id, window, cx);
                }
                SwitcherEvent::Close => this.close_switcher(true, window, cx),
            },
        );
        self.switcher = Some(OpenSwitcherState {
            panel,
            restore,
            _subscription: subscription,
        });
        cx.notify();
    }

    /// Closes the switcher. Focus goes back to where it was, unless a project
    /// was picked, in which case the window takes it so shortcuts keep working.
    fn close_switcher(&mut self, restore: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.switcher.take() else {
            return;
        };
        match self.focus_target(open.restore.filter(|_| restore), cx) {
            Some(handle) => window.focus(&handle, cx),
            None => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    /// Prepares the switcher fixture: an in-memory keychain and a workspace
    /// of saved projects with cached tables. Nothing connects anywhere.
    #[cfg(feature = "trace")]
    pub fn open_switcher_fixture(&mut self, cx: &mut Context<Self>) {
        self.secrets = Rc::new(AppSecrets::Memory(Default::default()));
        self.workspace
            .update(cx, |workspace, _| crate::switcher::seed(workspace));
        cx.notify();
    }

    #[cfg(feature = "trace")]
    pub fn workspace(&self) -> &Entity<Workspace> {
        &self.workspace
    }

    #[cfg(feature = "trace")]
    pub fn has_project_pane(&self, profile_id: &str) -> bool {
        self.project_pane(profile_id).is_some()
    }

    #[cfg(feature = "trace")]
    pub fn project_pane_for(&self, profile_id: &str) -> Option<Entity<PostgresPane>> {
        self.project_pane(profile_id)
    }

    #[cfg(feature = "trace")]
    pub fn switcher_panel(&self) -> Option<Entity<Switcher>> {
        self.switcher.as_ref().map(|open| open.panel.clone())
    }

    fn render_switcher_overlay(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let open = self.switcher.as_ref()?;
        Some(deferred(
            div()
                .id("switcher-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(96.))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.close_switcher(true, window, cx);
                }))
                // Clicks inside the panel must not reach the backdrop.
                .child(
                    div()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(open.panel.clone()),
                ),
        ))
    }

    // ---- sidebar and drawer ------------------------------------------------

    /// The toggle button, Cmd-B and the menu all end up here.
    fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.awaiting_grid = None;
        let mode = self.shell.mode;
        let was_open = self.shell.sidebar.open(mode);
        let had_focus = self.sidebar_focus.contains_focused(window, cx);
        match mode {
            Mode::Drawer if !was_open => {
                self.drawer_restore = self.note_focus(window, cx);
                self.shell.toggle_sidebar();
                window.focus(&self.sidebar_focus, cx);
            }
            Mode::Drawer => {
                self.shell.toggle_sidebar();
                self.restore_focus_after_drawer(window, cx);
            }
            Mode::Docked => {
                self.shell.toggle_sidebar();
                if was_open && had_focus {
                    window.focus(&self.focus, cx);
                }
            }
        }
        cx.notify();
    }

    /// Escape, the scrim and the toggle close the drawer and give focus back
    /// to where it was before the drawer opened.
    fn close_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shell.sidebar.close_drawer() {
            self.restore_focus_after_drawer(window, cx);
            cx.notify();
        }
    }

    fn restore_focus_after_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let noted = self.drawer_restore.take();
        match self.focus_target(noted, cx) {
            Some(handle) => window.focus(&handle, cx),
            None => window.focus(&self.focus, cx),
        }
    }

    /// A table was chosen in the drawer: close it and let the grid take focus
    /// once its rows arrive, if the user is still here when they do.
    fn drawer_choice(&mut self, pane: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        if self.shell.sidebar.close_drawer() {
            self.drawer_restore = None;
            window.focus(&self.focus, cx);
            self.awaiting_grid = Some(pane);
            cx.notify();
        }
    }

    /// Rows arrived for a table chosen in the drawer, or its read ended
    /// without any. The grid takes focus only if this pane is still the one
    /// on screen and nothing has moved focus off the window since the pick:
    /// no navigation, no switcher, no other control. Otherwise the user keeps
    /// what they chose.
    fn page_settled(
        &mut self,
        pane: &Entity<PostgresPane>,
        grid: &Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.awaiting_grid != Some(pane.entity_id()) {
            return;
        }
        self.awaiting_grid = None;
        let Some(grid) = grid else {
            return;
        };
        let on_screen = self.browser_pane(cx).as_ref() == Some(pane);
        let undisturbed = window
            .focused(cx)
            .is_none_or(|focused| focused == self.focus);
        if on_screen && self.switcher.is_none() && undisturbed {
            window.focus(grid, cx);
        }
    }

    /// `/`: opens the sidebar if it is closed and puts the cursor in the
    /// table search. Escape later returns to where the user was.
    fn focus_catalog_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.switcher.is_some() {
            return;
        }
        let Some(pane) = self.browser_pane(cx) else {
            return;
        };
        self.awaiting_grid = None;
        let mode = self.shell.mode;
        let inside = self.sidebar_focus.contains_focused(window, cx);
        if !self.shell.sidebar.open(mode) {
            if mode == Mode::Drawer {
                self.drawer_restore = self.note_focus(window, cx);
            } else {
                self.search_restore = self.note_focus(window, cx);
            }
            self.shell.toggle_sidebar();
        } else if !inside && mode == Mode::Docked {
            self.search_restore = self.note_focus(window, cx);
        }
        pane.update(cx, |pane, cx| pane.focus_search(window, cx));
        cx.notify();
    }

    /// Escape with nothing left to clear. A drawer closes and gives focus back;
    /// a docked sidebar sends it to where `/` found it, or to the open table.
    fn catalog_dismissed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shell.sidebar.drawer(self.shell.mode) {
            self.close_drawer(window, cx);
            return;
        }
        let noted = self.search_restore.take();
        let target = self.focus_target(noted, cx).or_else(|| {
            self.browser_pane(cx)
                .and_then(|pane| pane.read(cx).grid_focus(cx))
        });
        match target {
            Some(handle) => window.focus(&handle, cx),
            None => window.focus(&self.focus, cx),
        }
    }

    /// The window crossed the breakpoint. A drawer that was open is gone, so
    /// focus must not stay on it.
    fn layout_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_focus.contains_focused(window, cx) {
            self.restore_focus_after_drawer(window, cx);
        } else {
            self.drawer_restore = None;
        }
    }

    // ---- rendering ---------------------------------------------------------

    /// Connection status for the header, for whichever pane is on screen.
    fn header_status(&self, cx: &App) -> Option<(Tone, &'static str, bool)> {
        let link = match self.shell.screen {
            Screen::Project => {
                let workspace = self.workspace.read(cx);
                workspace.link(&workspace.active()?.id)
            }
            Screen::Postgres => self.postgres.as_ref()?.read(cx).link(),
            _ => return None,
        };
        let (tone, label) = link_status(link);
        // Every session is read-only, so say so while one is live.
        Some((tone, label, link.is_online()))
    }

    fn selector_label(&self, cx: &App) -> String {
        match self.shell.screen {
            Screen::Project => self
                .workspace
                .read(cx)
                .active()
                .map(|profile| profile.name.clone()),
            Screen::Postgres if self.header_status(cx).is_some_and(|s| s.2) => {
                Some("Manual connection".to_owned())
            }
            _ => None,
        }
        .unwrap_or_else(|| "Select a project".to_owned())
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let on_launch = self.shell.screen == Screen::Launch;
        let divider = || div().w(px(1.)).h(px(20.)).flex_shrink_0().bg(theme.border);

        let home = Button::new("home")
            .ghost()
            .px(px(space::S))
            .accessibility_label("RustBase, open projects")
            .on_click(cx.listener(|this, _, _, cx| this.show_launch(cx)))
            .child(wordmark(cx));

        let selector = {
            let label = self.selector_label(cx);
            h_flex()
                .gap(px(space::S))
                .items_center()
                .min_w_0()
                .child(
                    Button::new("project-switcher")
                        .ghost()
                        .px(px(space::S))
                        .accessibility_label(format!("Switch project. Current: {label}"))
                        .tooltip(format!("Switch project ({SWITCHER_HINT})"))
                        .on_click(cx.listener(|this, _, window, cx| this.open_switcher(window, cx)))
                        .child(
                            h_flex()
                                .gap(px(space::S))
                                .items_center()
                                .child(icon(IconName::Database))
                                .child(
                                    div()
                                        .max_w(px(240.))
                                        .truncate()
                                        .text_size(px(text::BODY))
                                        .child(label),
                                )
                                .child(icon(IconName::ChevronDown)),
                        ),
                )
                .child(Kbd::label(SWITCHER_HINT))
        };

        let status = self.header_status(cx).map(|(tone, label, read_only)| {
            let color = match tone {
                Tone::Neutral => theme.muted_foreground,
                other => other.color(cx),
            };
            h_flex()
                .gap(px(space::S))
                .items_center()
                .text_size(px(text::BODY))
                .child(dot(tone, cx))
                .child(div().text_color(color).child(label))
                .when(read_only, |row| {
                    row.child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child("· Read-only"),
                    )
                })
        });

        let accounts = Button::new("accounts")
            .ghost()
            .px(px(space::S))
            .accessibility_label("Accounts")
            .on_click(cx.listener(|this, _, window, cx| this.open_accounts(window, cx)))
            .child(
                h_flex()
                    .gap(px(space::S))
                    .items_center()
                    .child(icon(IconName::User))
                    .child(button_text("Accounts")),
            );

        let connect = Button::new("connect")
            .px(px(space::M))
            .accessibility_label("Connect")
            .child(
                h_flex()
                    .gap(px(space::S))
                    .items_center()
                    .child(icon(IconName::Plus))
                    .child(button_text("Connect")),
            )
            .dropdown_menu_with_anchor(Anchor::TopRight, |menu, _, _| {
                menu.menu("Connect Supabase", Box::new(ConnectSupabase))
                    .menu("Connect PostgreSQL", Box::new(ConnectPostgres))
            });

        TitleBar::new()
            .h(px(size::HEADER))
            .pl(px(88.))
            .pr(px(space::L))
            .bg(theme.sidebar)
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap(px(space::L))
                    .items_center()
                    .justify_between()
                    .child(
                        h_flex()
                            .gap(px(space::M))
                            .items_center()
                            .min_w_0()
                            .child(home)
                            .when(!on_launch, |row| row.child(divider()).child(selector)),
                    )
                    .when(!on_launch, |row| {
                        row.child(
                            h_flex()
                                .gap(px(space::M))
                                .items_center()
                                .flex_shrink_0()
                                .children(status)
                                .child(divider())
                                .child(accounts)
                                .child(connect),
                        )
                    }),
            )
    }

    /// What a table chosen in the drawer tells the window.
    fn drawer_open_callback(&self, pane: &Entity<PostgresPane>, cx: &mut Context<Self>) -> OnOpen {
        let weak = cx.entity().downgrade();
        let pane = pane.entity_id();
        Rc::new(move |window: &mut Window, cx: &mut App| {
            let _ = weak.update(cx, |this, cx| this.drawer_choice(pane, window, cx));
        })
    }

    /// The catalog sidebar, docked or in the drawer.
    fn render_sidebar(
        &self,
        pane: &Entity<PostgresPane>,
        drawer: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let on_open = drawer.then(|| self.drawer_open_callback(pane, cx));
        let list = pane.update(cx, |pane, pcx| pane.catalog(on_open, pcx));
        v_flex()
            .id("catalog-sidebar")
            .track_focus(&self.sidebar_focus)
            .when(drawer, |panel| panel.key_context(DRAWER_CONTEXT))
            .when(drawer, |panel| {
                panel.on_action(cx.listener(|this, _: &CloseDrawer, window, cx| {
                    this.close_drawer(window, cx);
                }))
            })
            .w(px(size::SIDEBAR))
            .h_full()
            .flex_shrink_0()
            .min_h_0()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            .child(div().flex_1().min_h_0().child(list))
    }

    /// The compact bar under the header: the sidebar toggle, the open table
    /// and the actions that apply to it.
    fn render_toolbar(
        &self,
        pane: &Entity<PostgresPane>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let (status, table) = {
            let pane = pane.read(cx);
            (
                pane.status(),
                pane.open_table()
                    .map(|(schema, name)| (schema.to_owned(), name.to_owned())),
            )
        };
        let open = self.shell.sidebar.open(self.shell.mode);
        let toggle = Button::new("sidebar-toggle")
            .ghost()
            .icon(IconName::PanelLeft)
            .accessibility_label(if open {
                "Hide table list"
            } else {
                "Show table list"
            })
            .tooltip(format!(
                "{} table list ({})",
                if open { "Hide" } else { "Show" },
                primary!("B")
            ))
            .on_click(cx.listener(|this, _, window, cx| this.toggle_sidebar(window, cx)));

        let breadcrumb = match &table {
            Some((schema, name)) => h_flex()
                .gap(px(space::S))
                .items_center()
                .min_w_0()
                .text_size(px(text::BODY))
                .child(
                    div()
                        .text_color(theme.muted_foreground)
                        .truncate()
                        .child(schema.clone()),
                )
                .child(div().text_color(theme.muted_foreground).child("/"))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(name.clone()),
                )
                .into_any_element(),
            None => meta(cx).child("No table open").into_any_element(),
        };

        let action = |id: &'static str, label: &'static str, enabled: bool| {
            Button::new(id)
                .ghost()
                .disabled(!enabled)
                .accessibility_label(label)
                .child(button_text(label))
        };
        let sort = status.view.as_ref().map(|view| {
            let pane = pane.clone();
            let label = match view.sorted {
                0 => "Sort".to_owned(),
                n => format!("Sort · {n}"),
            };
            let spoken = match view.sorted {
                0 => "Sort, no columns sorted".to_owned(),
                1 => "Sort, 1 column sorted".to_owned(),
                n => format!("Sort, {n} columns sorted"),
            };
            Button::new("sort")
                .ghost()
                .selected(view.open || view.sorted > 0)
                .disabled(!view.can_edit)
                .accessibility_label(spoken)
                .tooltip("Sort rows (S)")
                .on_click(move |_, window, cx| {
                    pane.update(cx, |pane, cx| {
                        if pane.sort_open() {
                            pane.close_sort(window, cx)
                        } else {
                            pane.open_sort(window, cx)
                        }
                    });
                })
                .child(
                    h_flex()
                        .gap(px(space::S))
                        .items_center()
                        .child(icon(IconName::SortAscending))
                        .child(button_text(label)),
                )
        });
        let filter = status.view.as_ref().map(|view| {
            let pane = pane.clone();
            let label = match view.filtered {
                0 => "Filter".to_owned(),
                n => format!("Filter · {n}"),
            };
            let spoken = match view.filtered {
                0 => "Filter, no conditions".to_owned(),
                1 => "Filter, 1 condition".to_owned(),
                n => format!("Filter, {n} conditions"),
            };
            Button::new("filter")
                .ghost()
                .selected(view.filter_open || view.filtered > 0)
                .disabled(!view.can_edit)
                .accessibility_label(spoken)
                .tooltip("Filter rows (F)")
                .on_click(move |_, window, cx| {
                    pane.update(cx, |pane, cx| {
                        if pane.filter_open() {
                            pane.close_filter(window, cx)
                        } else {
                            pane.open_filter(window, cx)
                        }
                    });
                })
                .child(
                    h_flex()
                        .gap(px(space::XS))
                        .items_center()
                        .child(icon(IconName::ListFilter))
                        .child(button_text(label)),
                )
        });
        let refresh = {
            let pane = pane.clone();
            Button::new("refresh")
                .ghost()
                .disabled(!status.can_refresh)
                .accessibility_label("Refresh")
                .on_click(move |_, window, cx| {
                    pane.update(cx, |pane, cx| pane.refresh(window, cx));
                })
                .child(
                    h_flex()
                        .gap(px(space::S))
                        .items_center()
                        .child(icon(IconName::RefreshCw))
                        .child(button_text("Refresh")),
                )
        };

        h_flex()
            .h(px(size::TOOLBAR))
            .flex_shrink_0()
            .px(px(space::L))
            .gap(px(space::M))
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .child(toggle)
            .child(breadcrumb)
            .child(div().flex_1())
            .when(status.can_save, |bar| {
                let pane = pane.clone();
                bar.child(
                    action("save-postgres-project", "Save as project", true).on_click(
                        move |_, _, cx| pane.update(cx, |pane, cx| pane.request_save(cx)),
                    ),
                )
            })
            .when(status.reading || status.stopping, |bar| {
                let pane = pane.clone();
                let label = if status.stopping {
                    "Stopping…"
                } else {
                    "Stop"
                };
                bar.child(
                    action("stop-read", label, status.reading).on_click(cx.listener(
                        move |this, _, _, cx| {
                            // Once stopped, the grid takes focus back unless the
                            // user has moved on (see `page_settled`).
                            this.awaiting_grid = Some(pane.entity_id());
                            pane.update(cx, |pane, cx| pane.stop_read(cx));
                        },
                    )),
                )
            })
            .when(status.can_disconnect, |bar| {
                let pane = pane.clone();
                bar.child(
                    action("disconnect-postgres", stop_label(status.connecting), true).on_click(
                        move |_, _, cx| pane.update(cx, |pane, cx| pane.close_session(cx)),
                    ),
                )
            })
            .children(filter)
            .children(sort)
            .child(refresh)
    }

    /// The bottom bar: how the session is secured, a note on the rows shown,
    /// and where the page is.
    fn render_footer(
        &self,
        pane: &Entity<PostgresPane>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let status = pane.read(cx).status();
        let selection = pane.read(cx).selected_value(cx);
        let connection = match &status.connection {
            Some(text) => text.clone(),
            None => "Not connected".to_owned(),
        };
        let pages = status.pages.map(|pages| {
            let nav = |id: &'static str,
                       icon_name: IconName,
                       label: &'static str,
                       enabled: bool,
                       step: Step| {
                let pane = pane.clone();
                Button::new(id)
                    .ghost()
                    .small()
                    .icon(icon_name)
                    .disabled(!enabled)
                    .accessibility_label(label)
                    .on_click(move |_, window, cx| {
                        pane.update(cx, |pane, cx| pane.go(step, window, cx))
                    })
            };
            h_flex()
                .gap(px(space::S))
                .items_center()
                .font_features(tabular_figures())
                .child(div().child(pages.label))
                .when(pages.limit_reached, |row| {
                    row.child("· Preview limit reached")
                })
                .when(pages.paged && pages.ends, |row| {
                    row.child(nav(
                        "postgres-first",
                        IconName::ChevronFirst,
                        "First page",
                        pages.can_go_first,
                        Step::First,
                    ))
                })
                .when(pages.paged, |row| {
                    row.child(nav(
                        "postgres-previous",
                        IconName::ChevronLeft,
                        "Previous page",
                        pages.can_go_back,
                        Step::Previous,
                    ))
                    .child(nav(
                        "postgres-next",
                        IconName::ChevronRight,
                        "Next page",
                        pages.can_go_forward,
                        Step::Next,
                    ))
                })
                .when(pages.paged && pages.ends, |row| {
                    row.child(nav(
                        "postgres-last",
                        IconName::ChevronLast,
                        "Last page",
                        pages.can_go_last,
                        Step::Last,
                    ))
                })
        });
        let theme = cx.theme();
        StatusBar::new()
            .h(px(size::FOOTER))
            .px(px(space::L))
            .bg(theme.background)
            .text_size(px(text::META))
            .left(
                h_flex()
                    .gap(px(space::S))
                    .items_center()
                    .child(icon(IconName::Lock).size(px(14.)))
                    .child(div().max_w(px(224.)).truncate().child(connection)),
            )
            .when_some(status.caption, |bar, caption| bar.child(caption))
            .when(!status.busy, |bar| bar.children(selection))
            .when_some(pages, |bar, pages| bar.right(pages))
    }

    /// What fills the area right of the sidebar.
    fn render_screen(&self, cx: &mut Context<Self>) -> AnyElement {
        let fill = || div().flex_1().min_h_0().min_w_0().size_full();
        match self.shell.screen {
            Screen::Launch => fill().child(self.launch.clone()).into_any_element(),
            Screen::Supabase => fill().children(self.supabase.clone()).into_any_element(),
            Screen::Postgres => fill().children(self.postgres.clone()).into_any_element(),
            Screen::Project => {
                let pane = self
                    .workspace
                    .read(cx)
                    .active()
                    .and_then(|profile| self.project_pane(&profile.id));
                fill().children(pane).into_any_element()
            }
            Screen::Synthetic => fill().children(self.grid.clone()).into_any_element(),
        }
    }

    /// The drawer: the sidebar over a dimmed grid, below the header.
    fn render_drawer(
        &self,
        pane: &Entity<PostgresPane>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        deferred(
            div()
                .id("drawer-scrim")
                .absolute()
                .top(px(size::HEADER))
                .bottom(px(size::FOOTER))
                .left_0()
                .right_0()
                .occlude()
                .bg(black().opacity(0.18))
                .on_click(cx.listener(|this, _, window, cx| this.close_drawer(window, cx)))
                .child(
                    div()
                        .h_full()
                        // Clicks inside the drawer must not reach the scrim.
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(self.render_sidebar(pane, true, cx)),
                ),
        )
    }
}

impl Render for RustBase {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.shell.resize(window.viewport_size().width.as_f32()) {
            self.layout_changed(window, cx);
        }
        if self.shell.screen == Screen::Supabase {
            self.ensure_supabase(window, cx);
        }
        if self.shell.screen == Screen::Postgres {
            self.ensure_postgres(window, cx);
        }
        // A closed drawer or changed screen can drop focus; take it back so
        // shortcuts keep working.
        let browser = self.browser_pane(cx);
        // Also when the sidebar that held focus is no longer drawn.
        if window.focused(cx).is_none()
            || (browser.is_none() && self.sidebar_focus.contains_focused(window, cx))
        {
            window.focus(&self.focus, cx);
        }
        let theme = cx.theme().clone();
        let mode = self.shell.mode;
        let docked = browser.is_some() && self.shell.sidebar.docked(mode);
        let drawer = browser.is_some() && self.shell.sidebar.drawer(mode);

        let work = match &browser {
            Some(pane) => v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(self.render_toolbar(pane, cx))
                .child(self.render_screen(cx))
                .into_any_element(),
            None => v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(self.render_screen(cx))
                .into_any_element(),
        };

        v_flex()
            .id("rustbase")
            .relative()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &ToggleSidebar, window, cx| {
                if !crate::dialog::is_open(window, cx) && this.browser_pane(cx).is_some() {
                    this.toggle_sidebar(window, cx);
                }
            }))
            // Behind a dialog nothing reacts to shortcuts: typing in a field
            // must never open the switcher or change project.
            .on_action(cx.listener(|this, _: &OpenSwitcher, window, cx| {
                if !crate::dialog::is_open(window, cx) {
                    this.open_switcher(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenSort, window, cx| {
                if !crate::dialog::is_open(window, cx)
                    && let Some(pane) = this.browser_pane(cx)
                {
                    pane.update(cx, |pane, cx| {
                        if pane.status().view.is_some_and(|view| view.can_edit) {
                            pane.open_sort(window, cx);
                        }
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &OpenFilter, window, cx| {
                if !crate::dialog::is_open(window, cx)
                    && let Some(pane) = this.browser_pane(cx)
                {
                    pane.update(cx, |pane, cx| {
                        if pane.status().view.is_some_and(|view| view.can_edit) {
                            pane.open_filter(window, cx);
                        }
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &FocusCatalogSearch, window, cx| {
                if !crate::dialog::is_open(window, cx) {
                    this.focus_catalog_search(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextProject, window, cx| {
                if crate::dialog::is_open(window, cx) {
                    return;
                }
                let next = this.workspace.read(cx).next_after_active();
                if let Some(id) = next {
                    this.switch_project(&id, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ConnectSupabase, window, cx| {
                if !crate::dialog::is_open(window, cx) {
                    this.connect_supabase(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ConnectPostgres, window, cx| {
                if !crate::dialog::is_open(window, cx) {
                    this.connect_postgres(window, cx);
                }
            }))
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .text_size(px(text::BODY))
            .child(self.render_header(cx))
            .children(self.notice.clone().map(|notice| {
                Alert::warning("storage-notice", notice)
                    .banner()
                    .on_close(cx.listener(|this, _, _, cx| {
                        this.notice = None;
                        cx.notify();
                    }))
            }))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .when_some(browser.clone().filter(|_| docked), |row, pane| {
                        row.child(self.render_sidebar(&pane, false, cx))
                    })
                    .child(work),
            )
            .when_some(browser.clone(), |root, pane| {
                root.child(self.render_footer(&pane, cx))
            })
            .when_some(browser.filter(|_| drawer), |root, pane| {
                root.child(self.render_drawer(&pane, cx))
            })
            .children(self.render_switcher_overlay(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{Mode, Screen, Shell};

    #[test]
    fn a_normal_launch_starts_on_the_project_screen_not_the_grid() {
        let shell = Shell::new(Screen::Launch);
        assert_eq!(shell.screen, Screen::Launch);
        assert!(shell.sidebar.docked(Mode::Docked));
    }

    #[test]
    fn showing_a_screen_replaces_the_last() {
        let mut shell = Shell::new(Screen::Launch);
        shell.show(Screen::Supabase);
        assert_eq!(shell.screen, Screen::Supabase);
        shell.show(Screen::Project);
        assert_eq!(shell.screen, Screen::Project);
    }

    #[test]
    fn toggling_the_sidebar_follows_the_window_width() {
        let mut shell = Shell::new(Screen::Project);
        assert!(!shell.resize(1280.), "wide is where it starts");
        shell.toggle_sidebar();
        assert!(!shell.sidebar.open(shell.mode), "collapsed");
        assert!(shell.resize(900.), "crossed into the drawer layout");
        assert!(!shell.sidebar.open(shell.mode), "drawer starts closed");
        shell.toggle_sidebar();
        assert!(shell.sidebar.drawer(shell.mode));
        assert!(shell.resize(1280.));
        assert!(
            !shell.sidebar.open(shell.mode),
            "widening drops the drawer and restores the collapsed dock"
        );
    }

    #[test]
    fn resizing_within_one_layout_changes_nothing() {
        let mut shell = Shell::new(Screen::Project);
        assert!(shell.resize(900.));
        shell.toggle_sidebar();
        assert!(!shell.resize(700.));
        assert!(shell.sidebar.drawer(shell.mode), "still open");
    }
}
