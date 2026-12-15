use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::sidebar::{
    Sidebar, SidebarGroup, SidebarHeader, SidebarMenu, SidebarMenuItem,
};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;

use crate::grid::{GridConfig, GridPane};
use crate::postgres::{Endpoint, PaneEvent, PostgresPane};
use crate::supabase;
use crate::supabase::cache::{Cache, CatalogSnapshot};
use crate::supabase::keychain::{AppSecrets, GpuiSecrets};
use crate::supabase::management::Discovery;
use crate::supabase::pane::{SupabaseEvent, SupabasePane};
use crate::supabase::store::{Profile, Store};
use crate::supabase::switcher::{entries, link_label};
use crate::supabase::workspace::{OpenProjects, Workspace};
use crate::switcher::{Switcher, SwitcherEvent};

const CONTEXT: &str = "RustBase";

gpui_kit::actions!(
    rustbase,
    [
        Quit,
        ToggleSidebar,
        NextTab,
        PreviousTab,
        CloseTab,
        NextProject,
        OpenSwitcher,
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
        KeyBinding::new("ctrl-tab", NextTab, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, Some(CONTEXT)),
        KeyBinding::new(primary!("w"), CloseTab, Some(CONTEXT)),
        KeyBinding::new(primary!("shift-p"), NextProject, Some(CONTEXT)),
        KeyBinding::new(primary!("k"), OpenSwitcher, Some(CONTEXT)),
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Tables,
    Supabase,
    Postgres,
    Sql,
    Storage,
    Auth,
    Functions,
    Logs,
}

impl Section {
    const PROJECT_SECTIONS: [Section; 6] = [
        Section::Tables,
        Section::Sql,
        Section::Storage,
        Section::Auth,
        Section::Functions,
        Section::Logs,
    ];

    fn label(self) -> &'static str {
        match self {
            Section::Tables => "Tables",
            Section::Supabase => "Supabase",
            Section::Postgres => "PostgreSQL",
            Section::Sql => "SQL Editor",
            Section::Storage => "Storage",
            Section::Auth => "Auth",
            Section::Functions => "Functions",
            Section::Logs => "Logs",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Section::Tables => IconName::Table,
            Section::Supabase => IconName::Cloud,
            Section::Postgres => IconName::Database,
            Section::Sql => IconName::SquareTerminal,
            Section::Storage => IconName::HardDrive,
            Section::Auth => IconName::Users,
            Section::Functions => IconName::Zap,
            Section::Logs => IconName::ScrollText,
        }
    }

    fn milestone(self) -> &'static str {
        match self {
            Section::Tables => "P0.2 synthetic grid, then P1.1 read-only Postgres",
            Section::Supabase => "P1.2",
            Section::Postgres => "P1.1",
            Section::Sql => "P2.2",
            Section::Storage | Section::Auth | Section::Functions => "P3",
            Section::Logs => "P4",
        }
    }
}

/// Window state with no GPUI dependency, so it can be unit tested.
struct Shell {
    tabs: Vec<Section>,
    active_tab: usize,
    sidebar_collapsed: bool,
}

impl Default for Shell {
    fn default() -> Self {
        Self {
            tabs: vec![Section::Tables],
            active_tab: 0,
            sidebar_collapsed: false,
        }
    }
}

impl Shell {
    fn active_section(&self) -> Option<Section> {
        self.tabs.get(self.active_tab).copied()
    }

    /// Focuses the section's tab, opening one if needed.
    fn open(&mut self, section: Section) {
        self.active_tab = match self.tabs.iter().position(|s| *s == section) {
            Some(ix) => ix,
            None => {
                self.tabs.push(section);
                self.tabs.len() - 1
            }
        };
    }

    fn select_tab(&mut self, ix: usize) {
        if ix < self.tabs.len() {
            self.active_tab = ix;
        }
    }

    fn cycle_tab(&mut self, forward: bool) {
        let len = self.tabs.len();
        if len > 1 {
            self.active_tab = if forward {
                (self.active_tab + 1) % len
            } else {
                (self.active_tab + len - 1) % len
            };
        }
    }

    fn close_tab(&mut self) {
        if self.tabs.is_empty() {
            return;
        }
        self.tabs.remove(self.active_tab);
        self.active_tab = self.active_tab.min(self.tabs.len().saturating_sub(1));
    }

    fn toggle_sidebar(&mut self) {
        self.sidebar_collapsed = !self.sidebar_collapsed;
    }
}

pub struct RustBase {
    focus: FocusHandle,
    shell: Shell,
    grid: Entity<GridPane>,
    postgres: Option<Entity<PostgresPane>>,
    workspace: Entity<Workspace>,
    secrets: Rc<AppSecrets>,
    supabase: Option<Entity<SupabasePane>>,
    /// Panes for projects opened this session, most recent last.
    projects: OpenProjects<Entity<PostgresPane>>,
    /// Shown above the work area when local storage could not be opened.
    notice: Option<String>,
    switcher: Option<OpenSwitcherState>,
}

/// The switcher while it is open, and where focus returns when it closes.
struct OpenSwitcherState {
    panel: Entity<Switcher>,
    restore: Option<FocusHandle>,
    _subscription: Subscription,
}

impl RustBase {
    /// `empty` opens with no tabs, so the grid is never drawn; it measures
    /// the shell alone.
    pub fn view(
        config: GridConfig,
        empty: bool,
        isolated: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let (store, mut notice) = supabase::open_store(isolated);
        let cache = Cache::new(store.clone());
        let workspace = Workspace::load(store, cache.clone()).unwrap_or_else(|error| {
            notice = Some(format!("Could not read saved projects: {error}"));
            let store = Arc::new(Store::open_in_memory().expect("in-memory database opens"));
            Workspace::load(store.clone(), Cache::new(store)).expect("an empty database loads")
        });
        // Reading the cache from disk can wait: until it finishes, lookups
        // read SQLite directly and return the same answers.
        let warm = cx.background_executor().spawn(async move {
            // Failures only mean lookups keep reading from disk.
            let _ = cache.warm::<Discovery>();
            let _ = cache.warm::<CatalogSnapshot>();
        });
        warm.detach();
        let secrets = Rc::new(AppSecrets::Os(GpuiSecrets::new(cx.to_async())));
        let workspace = cx.new(|_| workspace);
        cx.new(|cx| {
            cx.observe(&workspace, |_, _, cx| cx.notify()).detach();
            let grid = cx.new(|cx| GridPane::new(config, window, cx));
            let mut shell = Shell::default();
            if empty {
                shell.close_tab();
            } else {
                // Start in the grid so arrow keys work immediately.
                window.focus(&grid.read(cx).focus_handle(cx), cx);
            }
            Self {
                focus: cx.focus_handle(),
                shell,
                grid,
                postgres: None,
                workspace,
                secrets,
                supabase: None,
                projects: OpenProjects::default(),
                notice,
                switcher: None,
            }
        })
    }

    pub fn grid(&self) -> &Entity<GridPane> {
        &self.grid
    }

    #[cfg(feature = "trace")]
    pub fn open_postgres_fixture(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<PostgresPane> {
        self.apply(cx, |shell| shell.open(Section::Postgres));
        // Fixtures must not touch a developer's keychain.
        self.secrets = Rc::new(AppSecrets::Memory(Default::default()));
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
        cx.subscribe(&pane, |this, pane, event: &PaneEvent, cx| {
            if let PaneEvent::Save(endpoint) = event {
                this.save_manual_connection(endpoint, cx);
                pane.update(cx, |pane, cx| pane.saved_as_project(cx));
            }
        })
        .detach();
        self.postgres = Some(pane.clone());
        pane
    }

    /// Keeps a manual connection as a project without an account, so
    /// self-hosted servers appear in the switcher beside Supabase projects.
    fn save_manual_connection(&mut self, endpoint: &Endpoint, cx: &mut Context<Self>) {
        let profile = Profile::new(None, None, &endpoint.host, endpoint);
        if let Err(error) = self
            .workspace
            .update(cx, |workspace, _| workspace.save_profile(&profile))
        {
            self.notice = Some(format!("Could not save the connection: {error}"));
            cx.notify();
        }
    }

    /// Applies a state change and redraws.
    fn apply(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Shell)) {
        change(&mut self.shell);
        if !self.shell.tabs.contains(&Section::Postgres) {
            self.postgres = None;
        }
        if !self.shell.tabs.contains(&Section::Supabase) {
            self.supabase = None;
        }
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
                SupabaseEvent::OpenPostgres => {
                    this.apply(cx, |shell| shell.open(Section::Postgres))
                }
                SupabaseEvent::Added(profile_id) => this.switch_project(profile_id, window, cx),
                SupabaseEvent::AccountRemoved(profiles) => {
                    for id in profiles {
                        if let Some(closed) = this.projects.remove(id) {
                            this.close_project(id, &closed, cx);
                        }
                    }
                    cx.notify();
                }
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
        self.apply(cx, |shell| shell.open(Section::Supabase));
        self.secrets = Rc::new(AppSecrets::Memory(Default::default()));
        self.create_supabase(api_base, window, cx)
    }

    /// Switches the active project. The cached tables and the connection
    /// state come from memory, so the switch does no I/O; a project that is
    /// not connected starts connecting in the background.
    fn switch_project(&mut self, profile_id: &str, window: &mut Window, cx: &mut Context<Self>) {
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
                cx.subscribe(&pane, move |this, sender, event: &PaneEvent, cx| {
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
                                    if let Some(refresh) =
                                        cache.begin_refresh::<CatalogSnapshot>(&id, true)
                                    {
                                        refresh.finish(Ok(snapshot));
                                    }
                                })
                                .detach();
                        }
                        PaneEvent::Save(_) => {}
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
        self.apply(cx, |shell| shell.open(Section::Tables));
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

    #[cfg(feature = "trace")]
    pub fn fixture_pane(&self, profile_id: &str) -> Option<Entity<PostgresPane>> {
        self.project_pane(profile_id)
    }

    fn project_pane(&self, profile_id: &str) -> Option<Entity<PostgresPane>> {
        self.projects.get(profile_id).cloned()
    }

    /// Closes a project's session to make room for another. Its pending work
    /// stops, and its connection state stops claiming a live session, so
    /// switching back connects again. Its cached tables stay.
    fn close_project(&mut self, id: &str, pane: &Entity<PostgresPane>, cx: &mut Context<Self>) {
        pane.update(cx, |pane, _| pane.release());
        self.workspace
            .update(cx, |workspace, _| workspace.release(id));
    }

    fn render_project_switcher(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let workspace = self.workspace.read(cx);
        let label = match workspace.active() {
            Some(profile) => match link_label(workspace.link(&profile.id)) {
                Some(state) => format!("{} · {state}", profile.name),
                None => profile.name.clone(),
            },
            None => "No project".to_owned(),
        };
        Button::new("project-switcher")
            .ghost()
            .w_full()
            .icon(IconName::Database)
            .label(label)
            .tooltip(format!("Switch project ({})", primary!("K")))
            .on_click(cx.listener(|this, _, window, cx| this.open_switcher(window, cx)))
    }

    /// Opens the switcher over the window. The rows come from memory, so it
    /// appears on the next frame whatever the network is doing.
    fn open_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.switcher.is_some() {
            return;
        }
        let rows = entries(self.workspace.read(cx));
        let restore = window.focused(cx);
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
        match open.restore.filter(|_| restore) {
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

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let active = self.shell.active_section();
        let switcher = self.render_project_switcher(cx);
        let item = |section: Section| {
            SidebarMenuItem::new(section.label())
                .icon(section.icon())
                .active(active == Some(section))
                .on_click(cx.listener(move |this, _, _, cx| this.apply(cx, |s| s.open(section))))
        };

        Sidebar::new("sidebar")
            .collapsed(self.shell.sidebar_collapsed)
            .header(SidebarHeader::new().child(switcher))
            .child(SidebarGroup::new("Project").child(
                SidebarMenu::new().children(Section::PROJECT_SECTIONS.into_iter().map(&item)),
            ))
            .child(
                SidebarGroup::new("Connections").child(
                    SidebarMenu::new()
                        .child(item(Section::Supabase))
                        .child(item(Section::Postgres)),
                ),
            )
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        TabBar::new("tabs")
            .small()
            .selected_index(self.shell.active_tab)
            .children(
                self.shell
                    .tabs
                    .iter()
                    .map(|section| Tab::new().label(section.label())),
            )
            .on_click(cx.listener(|this, ix: &usize, _, cx| this.apply(cx, |s| s.select_tab(*ix))))
    }

    fn render_work_area(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        if self.shell.active_section() == Some(Section::Postgres) {
            return div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .size_full()
                .children(self.postgres.clone())
                .into_any_element();
        }
        if self.shell.active_section() == Some(Section::Supabase) {
            return div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .size_full()
                .children(self.supabase.clone())
                .into_any_element();
        }
        if self.shell.active_section() == Some(Section::Tables)
            && let Some(profile) = self.workspace.read(cx).active()
            && let Some(pane) = self.project_pane(&profile.id)
        {
            return div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .size_full()
                .child(pane)
                .into_any_element();
        }
        if self.shell.active_section() == Some(Section::Tables) {
            return div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .size_full()
                .child(self.grid.clone())
                .into_any_element();
        }
        let context = match self.workspace.read(cx).active() {
            Some(profile) => format!("{} · {}", profile.name, profile.host),
            None => "No project selected".to_owned(),
        };
        let body = match self.shell.active_section() {
            Some(section) => v_flex()
                .gap_2()
                .child(div().text_xl().child(section.label()))
                .child(div().text_color(theme.muted_foreground).child(context))
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(format!("Offline. Arrives in {}.", section.milestone())),
                ),
            None => v_flex().gap_2().child(
                div()
                    .text_color(theme.muted_foreground)
                    .child("No open tabs. Pick a section from the sidebar."),
            ),
        };

        div()
            .flex_1()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.background)
            .child(body)
            .into_any_element()
    }
}

impl Render for RustBase {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.shell.active_section() == Some(Section::Supabase) {
            self.ensure_supabase(window, cx);
        }
        if self.shell.active_section() == Some(Section::Postgres) {
            self.ensure_postgres(window, cx);
        }
        // Closing the focused tab drops focus; take it back so shortcuts keep working.
        if window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        let theme = cx.theme().clone();

        h_flex()
            .id("rustbase")
            .relative()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(
                cx.listener(|this, _: &ToggleSidebar, _, cx| this.apply(cx, Shell::toggle_sidebar)),
            )
            .on_action(
                cx.listener(|this, _: &NextTab, _, cx| this.apply(cx, |s| s.cycle_tab(true))),
            )
            .on_action(
                cx.listener(|this, _: &PreviousTab, _, cx| this.apply(cx, |s| s.cycle_tab(false))),
            )
            .on_action(cx.listener(|this, _: &CloseTab, _, cx| this.apply(cx, Shell::close_tab)))
            .on_action(cx.listener(|this, _: &OpenSwitcher, window, cx| {
                this.open_switcher(window, cx);
            }))
            .on_action(cx.listener(|this, _: &NextProject, window, cx| {
                let next = this.workspace.read(cx).next_after_active();
                if let Some(id) = next {
                    this.switch_project(&id, window, cx);
                }
            }))
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(self.render_sidebar(cx))
            .child(
                v_flex()
                    .flex_1()
                    // Without this the column grows to the grid's full content
                    // width and the table lays out every column.
                    .min_w_0()
                    .h_full()
                    .border_l_1()
                    .border_color(theme.border)
                    .children(self.notice.clone().map(|notice| {
                        Alert::warning("storage-notice", notice)
                            .banner()
                            .on_close(cx.listener(|this, _, _, cx| {
                                this.notice = None;
                                cx.notify();
                            }))
                    }))
                    .child(self.render_tabs(cx))
                    .child(self.render_work_area(cx)),
            )
            .children(self.render_switcher_overlay(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{Section, Shell};

    #[test]
    fn starts_on_tables() {
        let shell = Shell::default();
        assert_eq!(shell.active_section(), Some(Section::Tables));
        assert!(!shell.sidebar_collapsed);
    }

    #[test]
    fn open_reuses_existing_tab() {
        let mut shell = Shell::default();
        shell.open(Section::Sql);
        shell.open(Section::Logs);
        shell.open(Section::Sql);
        assert_eq!(shell.tabs, [Section::Tables, Section::Sql, Section::Logs]);
        assert_eq!(shell.active_section(), Some(Section::Sql));
    }

    #[test]
    fn cycle_wraps_both_ways() {
        let mut shell = Shell::default();
        shell.open(Section::Sql);
        shell.open(Section::Auth);
        shell.cycle_tab(true);
        assert_eq!(shell.active_section(), Some(Section::Tables));
        shell.cycle_tab(false);
        assert_eq!(shell.active_section(), Some(Section::Auth));
    }

    #[test]
    fn close_keeps_a_valid_selection() {
        let mut shell = Shell::default();
        shell.open(Section::Sql);
        shell.close_tab();
        assert_eq!(shell.active_section(), Some(Section::Tables));
        shell.close_tab();
        assert_eq!(shell.active_section(), None);
        shell.close_tab();
        shell.cycle_tab(true);
        assert!(shell.tabs.is_empty());
    }

    #[test]
    fn select_tab_ignores_out_of_range() {
        let mut shell = Shell::default();
        shell.select_tab(5);
        assert_eq!(shell.active_tab, 0);
    }

    #[test]
    fn toggle_sidebar_flips() {
        let mut shell = Shell::default();
        shell.toggle_sidebar();
        assert!(shell.sidebar_collapsed);
        shell.toggle_sidebar();
        assert!(!shell.sidebar_collapsed);
    }
}
