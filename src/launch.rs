//! The screen shown at launch: saved projects and the two ways to connect.
//!
//! It draws only what is already in memory (the saved profiles, the Supabase
//! account labels and each project's connection state). It never connects,
//! reads the keychain or touches the network. The list is virtualized: only
//! the rows in view are built, so a frame costs the same with ten saved
//! projects or ten thousand.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::supabase::workspace::{Link, Workspace};
use crate::theme::{size, space, text};
use crate::ui::{button_text, dot, icon, link_status, meta, tabular_figures};

actions!(launch, [NextRow, PreviousRow]);

const LIST_CONTEXT: &str = "LaunchList";
const ACTIONS_CONTEXT: &str = "LaunchActions";

/// Tab and Shift-Tab in the saved-projects list, and Shift-Tab from the
/// first action back into it. More specific than the root's own Tab, so they
/// win while focus is there.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", NextRow, Some(LIST_CONTEXT)),
        KeyBinding::new("shift-tab", PreviousRow, Some(LIST_CONTEXT)),
        KeyBinding::new("shift-tab", PreviousRow, Some(ACTIONS_CONTEXT)),
    ]);
}

/// Width of the centered column.
const COLUMN: f32 = 510.;
const ROW_HEIGHT: f32 = 62.;

/// One saved project as the launch screen lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub name: String,
    /// Where the project lives: the Supabase account or "PostgreSQL", then the host.
    pub detail: String,
    pub link: Link,
}

/// The saved project at `index` in list order, or `None` past the end.
/// Reads memory only, and only that project: the list asks for the rows in
/// view, so nothing is cloned or formatted for the others.
pub fn row(workspace: &Workspace, index: usize) -> Option<Row> {
    let profile = workspace.profiles().get(index)?;
    let origin = match (&profile.account_id, &profile.project_ref) {
        (Some(account), _) => workspace
            .accounts()
            .iter()
            .find(|candidate| &candidate.id == account)
            .map_or("Supabase", |account| account.label.as_str()),
        (None, Some(_)) => "Supabase",
        (None, None) => "PostgreSQL",
    };
    Some(Row {
        id: profile.id.clone(),
        name: profile.name.clone(),
        detail: format!("{origin} • {}", profile.host),
        link: workspace.link(&profile.id),
    })
}

/// The label over the list.
fn saved_heading(count: usize) -> String {
    if count == 1 {
        "SAVED PROJECT".to_owned()
    } else {
        format!("SAVED PROJECTS ({count})")
    }
}

pub enum LaunchEvent {
    /// Open a saved project through the normal connection lifecycle.
    Open(String),
    ConnectSupabase,
    ConnectPostgres,
}

pub struct Launch {
    workspace: Entity<Workspace>,
    scroll: UniformListScrollHandle,
    /// Keyboard focus for the rows that exist, by profile id: the rows in
    /// view and the focused one. The list owns them so it can move focus to
    /// a row that is not built yet, as Tab did when every row was built.
    row_focus: HashMap<String, FocusHandle>,
    /// The list itself. Holds focus for a focused row that scrolled out of
    /// view, so Enter, Space and Tab still act on that row.
    list_focus: FocusHandle,
    /// The row that last had focus, by position and id.
    focused: Option<(usize, String)>,
    /// The rows built for the latest frame.
    visible: Range<usize>,
    sync_pending: bool,
    supabase_focus: FocusHandle,
    #[cfg(feature = "trace")]
    probe: Probe,
    _observe: Subscription,
}

/// What the list built, for the launch fixture.
#[cfg(feature = "trace")]
#[derive(Default)]
pub struct Probe {
    /// How many times the screen has been rendered.
    pub renders: usize,
    /// Rows built since the last render, that is for the latest frame,
    /// counting the one GPUI lays out to learn the row height.
    pub built: usize,
    /// The rows the last call built, in order: the ones on screen.
    pub shown: Range<usize>,
    /// Their ids and connection states.
    pub rows: Vec<(String, Link)>,
    /// Where the heading, the saved list (or the empty state) and the
    /// actions were laid out in the last frame, in that order.
    pub column: std::rc::Rc<std::cell::RefCell<Vec<Bounds<Pixels>>>>,
}

impl EventEmitter<LaunchEvent> for Launch {}

impl Launch {
    pub fn new(workspace: Entity<Workspace>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&workspace, |_, _, cx| cx.notify());
        Self {
            workspace,
            scroll: UniformListScrollHandle::new(),
            row_focus: HashMap::new(),
            list_focus: cx.focus_handle(),
            focused: None,
            visible: 0..0,
            sync_pending: false,
            supabase_focus: cx.focus_handle(),
            #[cfg(feature = "trace")]
            probe: Probe::default(),
            _observe: observe,
        }
    }

    #[cfg(feature = "trace")]
    pub fn probe(&mut self) -> &mut Probe {
        &mut self.probe
    }

    #[cfg(feature = "trace")]
    pub fn scroll_handle(&self) -> &UniformListScrollHandle {
        &self.scroll
    }

    fn row_handle(&mut self, id: &str, cx: &mut Context<Self>) -> FocusHandle {
        self.row_focus
            .entry(id.to_owned())
            .or_insert_with(|| cx.focus_handle())
            .clone()
    }

    /// Focuses the row at `index`, scrolling it into view.
    fn focus_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self
            .workspace
            .read(cx)
            .profiles()
            .get(index)
            .map(|p| p.id.clone())
        else {
            return;
        };
        let handle = self.row_handle(&id, cx);
        self.focused = Some((index, id));
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        handle.focus(window, cx);
        cx.notify();
    }

    /// The position of the focused row: the one in view that has focus, or
    /// the one the list holds focus for.
    fn focused_index(&self, window: &Window, cx: &App) -> Option<usize> {
        let profiles = self.workspace.read(cx).profiles();
        if let Some((index, id)) = &self.focused
            && profiles.get(*index).is_some_and(|p| &p.id == id)
            && (self.list_focus.is_focused(window)
                || self.row_focus.get(id).is_some_and(|h| h.is_focused(window)))
        {
            return Some(*index);
        }
        self.visible.clone().find(|&index| {
            profiles
                .get(index)
                .and_then(|p| self.row_focus.get(&p.id))
                .is_some_and(|handle| handle.is_focused(window))
        })
    }

    /// Tab moves through every project, not only the rows in view, then on
    /// to the actions.
    fn next_row(&mut self, _: &NextRow, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.workspace.read(cx).profiles().len();
        match self.focused_index(window, cx) {
            Some(index) if index + 1 < count => self.focus_row(index + 1, window, cx),
            _ if self.list_focus.is_focused(window) => self.supabase_focus.focus(window, cx),
            _ => window.focus_next(cx),
        }
    }

    /// Shift-Tab moves back through every project, then out of the list.
    fn previous_row(&mut self, _: &PreviousRow, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.workspace.read(cx).profiles().len();
        if self.supabase_focus.is_focused(window) && count > 0 {
            // From the first action back to the last project.
            return self.focus_row(count - 1, window, cx);
        }
        match self.focused_index(window, cx) {
            Some(index) if index > 0 => self.focus_row(index - 1, window, cx),
            // The first row, parked out of view: bring it back first.
            Some(index) if self.list_focus.is_focused(window) => self.focus_row(index, window, cx),
            _ => window.focus_prev(cx),
        }
    }

    /// Enter and Space open a focused row that scrolled out of view, as the
    /// row itself would.
    fn on_list_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        if !matches!(keystroke.key.as_str(), "enter" | "space")
            || modifiers.modified()
            || !self.list_focus.is_focused(window)
        {
            return;
        }
        let Some((_, id)) = self.focused.clone() else {
            return;
        };
        cx.stop_propagation();
        self.open(id, cx);
    }

    /// Opens a project. The rows give up their focus handles, as they did
    /// when each row owned its own: the project screen takes over, and
    /// coming back starts from the top of the window again.
    fn open(&mut self, id: String, cx: &mut Context<Self>) {
        self.focused = None;
        self.row_focus.clear();
        cx.emit(LaunchEvent::Open(id));
    }

    /// After a frame: if the focused row left the view, the list holds focus
    /// for it; when it comes back, the row has focus again. Forgets the
    /// handles of rows that are gone.
    fn sync_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_pending = false;
        let profiles = self.workspace.read(cx).profiles();
        if let Some((index, id)) = &self.focused
            && profiles.get(*index).is_none_or(|p| &p.id != id)
        {
            // The list changed under it.
            self.focused = None;
        }
        let keep: HashSet<&str> = profiles
            [self.visible.start.min(profiles.len())..self.visible.end.min(profiles.len())]
            .iter()
            .map(|p| p.id.as_str())
            .chain(self.focused.as_ref().map(|(_, id)| id.as_str()))
            .collect();
        self.row_focus.retain(|id, _| keep.contains(id.as_str()));
        let Some((index, id)) = self.focused.clone() else {
            return;
        };
        let Some(handle) = self.row_focus.get(&id).cloned() else {
            return;
        };
        let in_view = self.visible.contains(&index);
        if !in_view && handle.is_focused(window) {
            self.list_focus.focus(window, cx);
        } else if in_view && self.list_focus.is_focused(window) {
            handle.focus(window, cx);
        }
    }

    /// Builds the rows in `range`, and nothing for the others.
    fn render_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        // The last call of a frame builds the rows in view (the first one
        // only measures a row).
        self.visible = range.clone();
        #[cfg(feature = "trace")]
        let shown = range.clone();
        let rows: Vec<Row> = {
            let workspace = self.workspace.read(cx);
            range
                .clone()
                .filter_map(|index| row(workspace, index))
                .collect()
        };
        for (index, row) in range.zip(&rows) {
            let handle = self.row_handle(&row.id, cx);
            if handle.is_focused(window) {
                self.focused = Some((index, row.id.clone()));
            }
        }
        if !self.sync_pending {
            self.sync_pending = true;
            cx.defer_in(window, |this, window, cx| this.sync_focus(window, cx));
        }
        #[cfg(feature = "trace")]
        {
            self.probe.built += rows.len();
            self.probe.shown = shown;
            self.probe.rows = rows.iter().map(|row| (row.id.clone(), row.link)).collect();
        }
        let border = cx.theme().border;
        rows.iter()
            .map(|row| {
                v_flex()
                    // A list item is not stretched to the list's width.
                    .w_full()
                    .border_b_1()
                    .border_color(border)
                    .child(self.render_row(row, cx))
            })
            .collect()
    }

    fn render_row(&self, row: &Row, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (tone, status) = link_status(row.link);
        let id = row.id.clone();
        let initial = row
            .name
            .chars()
            .next()
            .map(|c| c.to_uppercase().collect::<String>())
            .unwrap_or_default();
        let theme = cx.theme();
        let tile = div()
            .size(px(32.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(size::RADIUS))
            .bg(theme.muted)
            .border_1()
            .border_color(theme.border)
            .text_color(theme.muted_foreground)
            .font_weight(FontWeight::SEMIBOLD)
            .child(initial);
        let name_color = theme.foreground;
        let status_color = match tone {
            crate::theme::Tone::Neutral => theme.muted_foreground,
            other => other.color(cx),
        };
        Button::new(SharedString::from(format!("open-{}", row.id)))
            .track_focus(&self.row_focus[&row.id])
            .ghost()
            .w_full()
            .h(px(ROW_HEIGHT))
            .rounded(px(0.))
            .px(px(space::S + 2.))
            .tooltip(format!("Open {}", row.name))
            .on_click(cx.listener(move |this, _, _, cx| this.open(id.clone(), cx)))
            .child(
                h_flex()
                    .w_full()
                    .gap(px(space::M))
                    .items_center()
                    .child(tile)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .items_start()
                            .gap(px(2.))
                            .child(
                                div()
                                    .max_w_full()
                                    .truncate()
                                    .text_color(name_color)
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(row.name.clone()),
                            )
                            .child(meta(cx).max_w_full().truncate().child(row.detail.clone())),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .gap_2()
                            .items_center()
                            .text_size(px(text::META))
                            .text_color(status_color)
                            .child(dot(tone, cx))
                            .child(status),
                    ),
            )
    }

    fn render_empty(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        v_flex()
            .id("launch-empty")
            .w_full()
            .items_center()
            .gap(px(space::S))
            .py(px(space::XL))
            .px(px(space::L))
            .rounded(px(size::RADIUS + 2.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .child(
                div()
                    .size(px(40.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(size::RADIUS + 2.))
                    .bg(theme.background)
                    .border_1()
                    .border_color(theme.border)
                    .text_color(theme.primary)
                    .child(icon(IconName::Layers)),
            )
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child("No saved projects yet"),
            )
            .child(
                meta(cx)
                    .text_center()
                    .max_w(px(380.))
                    .child("Connect a Supabase account or a PostgreSQL server. Projects you open are saved here for next time."),
            )
    }
}

impl Render for Launch {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.workspace.read(cx).profiles().len();
        crate::metrics::list_drawn();
        #[cfg(feature = "trace")]
        {
            self.probe.renders += 1;
            self.probe.built = 0;
            self.probe.shown = 0..0;
            self.probe.rows.clear();
        }
        let theme = cx.theme().clone();

        let heading = v_flex()
            .flex_shrink_0()
            .gap(px(space::S))
            .child(
                div()
                    .text_size(px(text::LAUNCH))
                    .line_height(px(text::LAUNCH + 6.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Open a project"),
            )
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .child("Choose a saved project or connect a database."),
            );

        let saved = (count > 0).then(|| {
            v_flex()
                .w_full()
                // Lets the list give up height, so the actions stay in the window.
                .min_h_0()
                .child(
                    div()
                        .flex_shrink_0()
                        .pb(px(space::S))
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted_foreground)
                        .child(saved_heading(count)),
                )
                .child(
                    // As tall as its rows until the window runs out of room,
                    // then it scrolls by itself; nothing else on the screen
                    // scrolls. Only the rows in view are built.
                    uniform_list(
                        "saved-projects",
                        count,
                        cx.processor(|this, range: Range<usize>, window, cx| {
                            this.render_rows(range, window, cx)
                        }),
                    )
                    .track_scroll(&self.scroll)
                    .w_full()
                    // Its natural height: each row and its border, and the
                    // list's top border. Shrinks from there, to one row.
                    .flex_basis(px(count as f32 * (ROW_HEIGHT + 1.) + 1.))
                    .min_h(px(ROW_HEIGHT))
                    .border_t_1()
                    .border_color(theme.border),
                )
                .key_context(LIST_CONTEXT)
                .track_focus(&self.list_focus)
                .on_action(cx.listener(Self::next_row))
                .on_action(cx.listener(Self::previous_row))
                .on_key_down(cx.listener(Self::on_list_key))
        });

        let actions = h_flex()
            .flex_shrink_0()
            .gap(px(space::S))
            // Shift-Tab from the first action goes to the last project, as it
            // did when every row was built.
            .key_context(ACTIONS_CONTEXT)
            .on_action(cx.listener(Self::previous_row))
            .child(
                Button::new("connect-supabase")
                    .track_focus(&self.supabase_focus)
                    .primary()
                    .accessibility_label("Connect Supabase")
                    .child(button_text("Connect Supabase"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(LaunchEvent::ConnectSupabase))),
            )
            .child(
                Button::new("connect-postgres")
                    .accessibility_label("Connect PostgreSQL")
                    .child(button_text("Connect PostgreSQL"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(LaunchEvent::ConnectPostgres))),
            );

        let column = v_flex()
            .w(px(COLUMN))
            .max_w_full()
            // A long list takes the room left over, and no more.
            .max_h_full()
            .px(px(space::L))
            .gap(px(space::XL))
            .child(heading)
            .when_some(saved, |column, saved| column.child(saved))
            .when(count == 0, |column| column.child(self.render_empty(cx)))
            .child(actions);
        #[cfg(feature = "trace")]
        let column = {
            let laid_out = self.probe.column.clone();
            column.on_children_prepainted(move |bounds, _, _| *laid_out.borrow_mut() = bounds)
        };

        div()
            .id("launch")
            .size_full()
            .child(
                v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .py(px(space::XL))
                    .child(column),
            )
            .font_features(tabular_figures())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    // Not `super::*`: that would bring GPUI's own `test` attribute into scope.
    use super::{Link, Workspace, row, saved_heading};
    use crate::postgres::Endpoint;
    use crate::supabase::cache::Cache;
    use crate::supabase::store::{Profile, Store};

    fn workspace() -> Workspace {
        let store = Arc::new(Store::open_in_memory().unwrap());
        let cache = Cache::new(store.clone());
        Workspace::load(store, cache).unwrap()
    }

    fn endpoint(host: &str) -> Endpoint {
        Endpoint {
            host: host.into(),
            port: 5432,
            database: "postgres".into(),
            user: "reader".into(),
            ca_file: None,
        }
    }

    fn rows(workspace: &Workspace) -> Vec<super::Row> {
        (0..workspace.profiles().len())
            .map(|index| row(workspace, index).unwrap())
            .collect()
    }

    #[test]
    fn a_fresh_installation_has_no_rows() {
        assert_eq!(row(&workspace(), 0), None);
    }

    #[test]
    fn the_heading_counts_the_saved_projects() {
        assert_eq!(saved_heading(1), "SAVED PROJECT");
        assert_eq!(saved_heading(2), "SAVED PROJECTS (2)");
        assert_eq!(saved_heading(10_000), "SAVED PROJECTS (10000)");
    }

    #[test]
    fn rows_name_the_account_or_server_and_the_real_connection_state() {
        let mut workspace = workspace();
        let account = workspace.add_account("Acme").unwrap();
        let supabase = Profile::new(
            Some(account.id.clone()),
            Some("abcdefghijklmnopqrst".into()),
            "Billing",
            &endpoint("db.abcdefghijklmnopqrst.supabase.co"),
        );
        let local = Profile::new(None, None, "Local development", &endpoint("localhost"));
        let supabase = workspace.save_profile(&supabase).unwrap();
        workspace.save_profile(&local).unwrap();

        let listed = rows(&workspace);
        assert_eq!(listed.len(), 2);
        assert_eq!(row(&workspace, 2), None, "nothing past the end");
        let billing = listed.iter().find(|row| row.name == "Billing").unwrap();
        assert_eq!(billing.detail, "Acme • db.abcdefghijklmnopqrst.supabase.co");
        assert_eq!(billing.link, Link::Idle, "nothing connects by itself");
        let local = listed
            .iter()
            .find(|row| row.name == "Local development")
            .unwrap();
        assert_eq!(local.detail, "PostgreSQL • localhost");

        // The state shown is the state the workspace holds.
        *workspace.link_mut(&supabase.id).unwrap() = Link::Online;
        let listed = rows(&workspace);
        let billing = listed.iter().find(|row| row.name == "Billing").unwrap();
        assert_eq!(billing.link, Link::Online);
        let local = listed
            .iter()
            .find(|row| row.name == "Local development")
            .unwrap();
        assert_eq!(local.link, Link::Idle);
    }

    #[test]
    fn each_row_is_its_own_profile_even_when_names_repeat() {
        let mut workspace = workspace();
        let first = workspace
            .save_profile(&Profile::new(None, None, "Staging", &endpoint("one")))
            .unwrap();
        let second = workspace
            .save_profile(&Profile::new(None, None, "Staging", &endpoint("two")))
            .unwrap();
        *workspace.link_mut(&second.id).unwrap() = Link::Online;

        // Every index names the profile at that position in list order.
        for (index, profile) in workspace.profiles().iter().enumerate() {
            let row = row(&workspace, index).unwrap();
            assert_eq!(row.id, profile.id);
            assert_eq!(row.detail, format!("PostgreSQL • {}", profile.host));
        }
        let listed = rows(&workspace);
        assert_ne!(listed[0].id, listed[1].id);
        let by_id = |id: &str| listed.iter().find(|row| row.id == id).unwrap();
        assert_eq!(by_id(&first.id).link, Link::Idle);
        assert_eq!(by_id(&second.id).link, Link::Online);
    }

    /// A valid, distinct Supabase project ref: twenty lowercase letters.
    fn project_ref(mut index: usize) -> String {
        let mut letters = vec![b'a'; 20];
        for slot in letters.iter_mut().rev() {
            *slot = b'a' + (index % 26) as u8;
            index /= 26;
        }
        String::from_utf8(letters).unwrap()
    }

    #[test]
    fn a_row_far_down_a_long_list_names_its_own_account() {
        let mut workspace = workspace();
        let accounts: Vec<_> = ["Acme", "Globex", "Initech"]
            .into_iter()
            .map(|label| workspace.add_account(label).unwrap())
            .collect();
        for index in 0..300 {
            let account = &accounts[index % accounts.len()];
            let host = format!("db{index:03}.example");
            let profile = Profile::new(
                Some(account.id.clone()),
                Some(project_ref(index)),
                &format!("Service {index:03}"),
                &endpoint(&host),
            );
            workspace.save_profile(&profile).unwrap();
        }
        let last = workspace.profiles().len() - 1;
        let row = row(&workspace, last).unwrap();
        let profile = &workspace.profiles()[last];
        let label = &accounts
            .iter()
            .find(|account| Some(&account.id) == profile.account_id.as_ref())
            .unwrap()
            .label;
        assert_eq!(row.detail, format!("{label} • {}", profile.host));
    }
}
