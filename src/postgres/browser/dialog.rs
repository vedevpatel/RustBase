//! The PostgreSQL connection dialog. It draws the pane's form; every decision
//! (validation, what a failure means, what survives it) stays in the pane.

use gpui_kit::assets::IconName;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputContentType};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{PaneEvent, PostgresPane};
use crate::dialog;
use crate::postgres::problem::Field;
use crate::supabase::workspace::Link;
use crate::theme::{size, space, text};
use crate::ui::icon;

pub(super) struct ConnectDialog {
    pane: Entity<PostgresPane>,
    /// Focus is placed once, when the dialog first draws.
    placed: bool,
}

impl ConnectDialog {
    pub(super) fn new(
        pane: Entity<PostgresPane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // The pane's state is the dialog's state: a failure or a retry shows
        // as soon as the pane says so. Typing never touches the pane, so it
        // never redraws this.
        cx.observe(&pane, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&pane, window, |_, _, event: &PaneEvent, window, cx| {
            // A session is open: the dialog has nothing left to do.
            if matches!(event, PaneEvent::Link(Link::Online)) {
                dialog::close(window, cx);
            }
        })
        .detach();
        Self {
            pane,
            placed: false,
        }
    }

    /// Where typing should start: the first field that needs attention,
    /// otherwise the first empty one.
    fn first_field(pane: &PostgresPane, cx: &App) -> Field {
        let form = &pane.form;
        if let Some(field) = pane
            .failure
            .and_then(|problem| problem.fields.first().copied())
        {
            return field;
        }
        for field in [Field::Host, Field::Database, Field::User] {
            if form.input(field).read(cx).value().is_empty() {
                return field;
            }
        }
        Field::Password
    }

    fn marked(pane: &PostgresPane, field: Field) -> Option<&'static str> {
        pane.field_errors
            .iter()
            .find(|(marked, _)| *marked == field)
            .map(|(_, message)| *message)
    }

    fn flagged(pane: &PostgresPane, field: Field) -> bool {
        Self::marked(pane, field).is_some()
            || pane
                .failure
                .is_some_and(|problem| problem.fields.contains(&field))
    }
}

impl Render for ConnectDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pane_entity = self.pane.clone();
        if !self.placed {
            self.placed = true;
            let pane = pane_entity.read(cx);
            let handle = pane
                .form
                .input(Self::first_field(pane, cx))
                .read(cx)
                .focus_handle(cx);
            window.focus(&handle, cx);
        }
        let pane = pane_entity.read(cx);
        let theme = cx.theme().clone();
        let busy = pane.pending.is_some();
        let failure = pane.failure;
        let remember = pane.form.remember_password;
        let saved_project = pane.profile_id.is_some();

        // A field, outlined when something is wrong with it, with its own
        // message when the form (not the server) found the problem.
        let field = |which: Field, input: Input| {
            let flagged = Self::flagged(pane, which);
            let control = div()
                .rounded(px(size::RADIUS))
                .border_1()
                .border_color(if flagged {
                    theme.danger
                } else {
                    gpui_kit::transparent_black()
                })
                .child(
                    input
                        .aria_label(which.label())
                        .disabled(busy)
                        .into_any_element(),
                );
            dialog::field(which.label(), control, Self::marked(pane, which), cx)
        };
        let form = &pane.form;
        let password = Input::new(&form.password).content_type(InputContentType::Password);

        let banner = failure.map(|problem| {
            Alert::error(
                "connect-failure",
                format!("{} {}", problem.what, problem.next),
            )
            .small()
        });
        let intro = saved_project.then(|| {
            div()
                .text_size(px(text::META))
                .text_color(theme.muted_foreground)
                .child("Saved project. The password is kept in your OS keychain, not in RustBase.")
        });

        let body = v_flex()
            .gap(px(space::M))
            .children(banner)
            .children(intro)
            .child(
                h_flex()
                    .gap(px(space::M))
                    .items_start()
                    .child(
                        div()
                            .flex_1()
                            .child(field(Field::Host, Input::new(&form.host))),
                    )
                    .child(
                        div()
                            .w(px(110.))
                            .child(field(Field::Port, Input::new(&form.port))),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(space::M))
                    .items_start()
                    .child(
                        div()
                            .flex_1()
                            .child(field(Field::Database, Input::new(&form.database))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .child(field(Field::User, Input::new(&form.user))),
                    ),
            )
            .child(field(Field::Password, password))
            .child(field(Field::CaFile, Input::new(&form.ca_file)))
            .child(
                h_flex()
                    .gap(px(space::S))
                    .items_center()
                    .text_size(px(text::META))
                    .text_color(theme.muted_foreground)
                    .child(icon(IconName::Lock))
                    .child("Verifies the server's identity · Read-only"),
            )
            .child(
                v_flex()
                    .gap(px(space::XS))
                    .child(
                        Checkbox::new("remember-postgres-password")
                            .label("Save password in the OS keychain")
                            .checked(remember)
                            .disabled(busy)
                            .on_click({
                                let pane = pane_entity.clone();
                                move |checked: &bool, _, cx| {
                                    let checked = *checked;
                                    pane.update(cx, |pane, cx| {
                                        pane.form.remember_password = checked;
                                        cx.notify();
                                    });
                                }
                            }),
                    )
                    .child(
                        div()
                            .pl(px(24.))
                            .text_size(px(text::META))
                            .text_color(theme.muted_foreground)
                            .child(if remember {
                                "Stored in your OS keychain. RustBase never writes it to its own database."
                            } else {
                                "Not saved. You will enter it again next time."
                            }),
                    ),
            )
            .when(busy, |body| {
                body.child(
                    h_flex()
                        .gap(px(space::S))
                        .items_center()
                        .text_size(px(text::META))
                        .text_color(theme.muted_foreground)
                        .child(Spinner::new().small())
                        .child("Connecting…"),
                )
            });

        // After a failure the same button reads "Try again". For a credential
        // problem the banner has already said to change something first.
        let again = failure.is_some() || !pane.field_errors.is_empty();
        let primary = if busy {
            "Connecting…"
        } else if again {
            "Try again"
        } else {
            "Connect"
        };
        let footer = h_flex()
            .gap(px(space::S))
            .child(Button::new("cancel-connect").label("Cancel").on_click({
                let pane = pane_entity.clone();
                move |_, window, cx| {
                    pane.update(cx, |pane, cx| pane.dismiss_dialog(cx));
                    dialog::close(window, cx);
                }
            }))
            .child(
                Button::new("connect-postgres")
                    .primary()
                    .label(primary)
                    .disabled(busy)
                    .on_click({
                        let pane = pane_entity.clone();
                        move |_, window, cx| {
                            pane.update(cx, |pane, cx| pane.connect(window, cx));
                        }
                    }),
            );

        dialog::frame("Connect to PostgreSQL", body, footer, window, cx)
    }
}
