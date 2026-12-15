//! The screen shown at launch: saved projects and the two ways to connect.
//!
//! It draws only what is already in memory (the saved profiles, the Supabase
//! account labels and each project's connection state). It never connects,
//! reads the keychain or touches the network, so it is as fast on the first
//! frame as it is with two hundred projects.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::supabase::workspace::{Link, Workspace};
use crate::theme::{size, space, text};
use crate::ui::{button_text, dot, icon, link_status, meta, tabular_figures};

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

/// The saved projects in list order. Reads memory only.
pub fn rows(workspace: &Workspace) -> Vec<Row> {
    workspace
        .profiles()
        .iter()
        .map(|profile| {
            let origin = match (&profile.account_id, &profile.project_ref) {
                (Some(account), _) => workspace
                    .accounts()
                    .iter()
                    .find(|candidate| &candidate.id == account)
                    .map_or("Supabase", |account| account.label.as_str()),
                (None, Some(_)) => "Supabase",
                (None, None) => "PostgreSQL",
            };
            Row {
                id: profile.id.clone(),
                name: profile.name.clone(),
                detail: format!("{origin} • {}", profile.host),
                link: workspace.link(&profile.id),
            }
        })
        .collect()
}

pub enum LaunchEvent {
    /// Open a saved project through the normal connection lifecycle.
    Open(String),
    ConnectSupabase,
    ConnectPostgres,
}

pub struct Launch {
    workspace: Entity<Workspace>,
    _observe: Subscription,
}

impl EventEmitter<LaunchEvent> for Launch {}

impl Launch {
    pub fn new(workspace: Entity<Workspace>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&workspace, |_, _, cx| cx.notify());
        Self {
            workspace,
            _observe: observe,
        }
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
            .ghost()
            .w_full()
            .h(px(ROW_HEIGHT))
            .rounded(px(0.))
            .px(px(space::S + 2.))
            .tooltip(format!("Open {}", row.name))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(LaunchEvent::Open(id.clone()))))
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
        let rows = rows(self.workspace.read(cx));
        crate::metrics::list_drawn();
        let theme = cx.theme().clone();

        let heading = v_flex()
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

        let saved = (!rows.is_empty()).then(|| {
            let count = rows.len();
            v_flex()
                .w_full()
                .child(
                    div()
                        .pb(px(space::S))
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted_foreground)
                        .child(if count == 1 {
                            "SAVED PROJECT".to_owned()
                        } else {
                            format!("SAVED PROJECTS ({count})")
                        }),
                )
                .child(
                    v_flex()
                        .id("saved-projects")
                        .w_full()
                        .border_t_1()
                        .border_color(theme.border)
                        .children(rows.iter().map(|row| {
                            v_flex()
                                .border_b_1()
                                .border_color(theme.border)
                                .child(self.render_row(row, cx))
                        })),
                )
        });

        let actions = h_flex()
            .gap(px(space::S))
            .child(
                Button::new("connect-supabase")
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

        div()
            .id("launch")
            .size_full()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .min_h_full()
                    .items_center()
                    .justify_center()
                    .py(px(space::XL))
                    .child(
                        v_flex()
                            .w(px(COLUMN))
                            .max_w_full()
                            .px(px(space::L))
                            .gap(px(space::XL))
                            .child(heading)
                            .when_some(saved, |column, saved| column.child(saved))
                            .when(rows.is_empty(), |column| {
                                column.child(self.render_empty(cx))
                            })
                            .child(actions),
                    ),
            )
            .font_features(tabular_figures())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    // Not `super::*`: that would bring GPUI's own `test` attribute into scope.
    use super::{Link, Workspace, rows};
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

    #[test]
    fn a_fresh_installation_has_no_rows() {
        assert!(rows(&workspace()).is_empty());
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
}
