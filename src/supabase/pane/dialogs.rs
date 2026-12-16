//! The Supabase dialogs: sign in with a token, manage accounts, confirm a
//! removal, and enter the database credentials of a discovered project.
//!
//! Each is a small view over the pane's own state; the pane keeps every
//! decision (what a token may do, what removal deletes, what a failure
//! means). The shared frame and the open rules are in `crate::dialog`.

use super::*;
use crate::dialog;
use crate::theme::{size, text};

/// Opens `view` with the keys wired to the pane.
fn open<V: Render>(
    view: Entity<V>,
    pane: &Entity<SupabasePane>,
    confirm: impl Fn(&mut SupabasePane, &mut Window, &mut Context<SupabasePane>) -> bool + 'static,
    cancel: impl Fn(&mut SupabasePane, &mut Window, &mut Context<SupabasePane>) -> bool + 'static,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let (on_confirm, on_cancel) = (pane.clone(), pane.clone());
    let keys = dialog::Keys {
        confirm: Rc::new(move |window, cx| {
            on_confirm.update(cx, |pane, cx| confirm(pane, window, cx))
        }),
        cancel: Rc::new(move |window, cx| {
            on_cancel.update(cx, |pane, cx| cancel(pane, window, cx))
        }),
    };
    dialog::open(view, keys, window, cx)
}

impl SupabasePane {
    pub(super) fn dialog_open(&self) -> bool {
        self.shown.as_ref().is_some_and(|d| d.upgrade().is_some())
    }

    /// Closes the dialog this pane opened, if it is still up.
    pub(super) fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog_open() {
            dialog::close(window, cx);
        }
        self.shown = None;
    }

    // ----- token ---------------------------------------------------------

    /// Asks for an access token: a new account, or a new token for `replacing`.
    pub fn sign_in(
        &mut self,
        replacing: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.signing_in.is_some()
            || self.persisting.is_some()
            || self.removing.is_some()
            || dialog::is_open(window, cx)
        {
            return;
        }
        self.token_target = replacing;
        self.signin_error = None;
        let pane = cx.entity();
        let view = cx.new(|cx| TokenDialog::new(pane.clone(), cx));
        let opened = open(
            view.clone(),
            &pane,
            |pane, window, cx| {
                pane.submit_token(window, cx);
                false
            },
            |pane, window, cx| pane.cancel_sign_in(window, cx),
            window,
            cx,
        );
        if opened {
            self.shown = Some(view.downgrade().into());
        }
        cx.notify();
    }

    /// The token dialog was dismissed; returns whether it may close.
    ///
    /// A check in flight stops with it, so its result cannot add an account
    /// the user walked away from. Once the account and token are being
    /// written, dismissing waits: stopping half way is what leaves an
    /// account with no token. Either way the token field is recreated, so
    /// nothing typed survives in its edit history.
    pub(super) fn cancel_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.persisting.is_some() {
            return false;
        }
        self.signing_in = None;
        self.signin_error = None;
        self.shown = None;
        self.reset_token_input(window, cx);
        cx.notify();
        true
    }

    // ----- accounts ------------------------------------------------------

    /// Opens the account list. Whether each token is still in the keychain
    /// is looked up now, once; nothing here touches the network.
    pub fn open_accounts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if dialog::is_open(window, cx) {
            return;
        }
        self.check_credentials(cx);
        let pane = cx.entity();
        let view = cx.new(|cx| AccountsDialog::new(pane.clone(), cx));
        let opened = open(
            view.clone(),
            &pane,
            |pane, _, _| {
                pane.shown = None;
                true
            },
            |pane, _, _| {
                pane.shown = None;
                true
            },
            window,
            cx,
        );
        if opened {
            self.shown = Some(view.downgrade().into());
        }
        cx.notify();
    }

    pub(super) fn check_credentials(&mut self, cx: &mut Context<Self>) {
        let unknown: Vec<String> = self
            .workspace
            .read(cx)
            .accounts()
            .iter()
            .map(|account| account.id.clone())
            .filter(|id| !self.tokens.contains_key(id))
            .collect();
        for id in unknown {
            let secrets = self.secrets.clone();
            // A check already running for this account answers for this
            // opening too.
            let started = self.checks.start(&id, |ticket| {
                let id = id.clone();
                cx.spawn(async move |this, cx| {
                    let loaded = TokenVault::new(secrets).load(&id).await;
                    let _ = this.update(cx, |pane, cx| {
                        // Only the account's current check may answer: one
                        // that was cancelled, because the account was removed
                        // or its token replaced, has nothing to say.
                        if !pane.checks.finish(&id, ticket) {
                            return;
                        }
                        let exists = pane
                            .workspace
                            .read(cx)
                            .accounts()
                            .iter()
                            .any(|account| account.id == id);
                        if !exists {
                            return;
                        }
                        let status = match loaded {
                            Ok(Some(token)) => {
                                pane.tokens.insert(id.clone(), Arc::new(token));
                                Credential::Present
                            }
                            Ok(None) => Credential::Missing,
                            Err(_) => Credential::Unreadable,
                        };
                        pane.credentials.insert(id, status);
                        cx.notify();
                    });
                })
            });
            if started {
                self.credentials.insert(id, Credential::Checking);
            }
        }
    }

    pub(super) fn credential(&self, id: &str) -> Credential {
        if self.tokens.contains_key(id) {
            Credential::Present
        } else {
            self.credentials
                .get(id)
                .copied()
                .unwrap_or(Credential::Checking)
        }
    }

    /// Looks at one account's projects, and asks the list to refresh once.
    pub(super) fn show_projects(
        &mut self,
        id: String,
        refresh: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_dialog(window, cx);
        self.select_account(id, cx);
        if refresh {
            self.refresh(true, cx);
        }
        cx.emit(SupabaseEvent::ShowProjects);
    }

    // ----- removal -------------------------------------------------------

    /// Asks before removing an account. Nothing is deleted until the dialog
    /// is confirmed.
    pub(super) fn request_remove(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.removing.is_some() {
            return;
        }
        // Coming from the account list: close it first, and come back to it
        // if the user backs out.
        let from_list = self.dialog_open();
        if from_list {
            self.close_dialog(window, cx);
        }
        if dialog::is_open(window, cx) {
            return;
        }
        self.remove_target = Some(id);
        self.remove_error = None;
        let pane = cx.entity();
        let view = cx.new(|cx| RemoveDialog::new(pane.clone(), from_list, cx));
        let opened = open(
            view.clone(),
            &pane,
            // Enter is the dialog's default action, and for a deletion the
            // default is to back out. Removing takes a click, or Tab to the
            // button and Space.
            move |pane, window, cx| {
                pane.cancel_remove(from_list, window, cx);
                false
            },
            move |pane, window, cx| {
                pane.cancel_remove(from_list, window, cx);
                false
            },
            window,
            cx,
        );
        if opened {
            self.shown = Some(view.downgrade().into());
        }
        cx.notify();
    }

    /// Backs out of a removal. Nothing was deleted.
    pub(super) fn cancel_remove(
        &mut self,
        from_list: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.removing.is_some() {
            return;
        }
        self.remove_target = None;
        self.remove_error = None;
        self.close_dialog(window, cx);
        if from_list {
            self.open_accounts(window, cx);
        }
    }

    /// The confirm button of the removal dialog.
    pub(super) fn confirm_remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.remove_account(window, cx);
    }

    // ----- add a project ---------------------------------------------------

    pub(super) fn open_add_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if dialog::is_open(window, cx) {
            return;
        }
        let pane = cx.entity();
        let view = cx.new(|cx| AddDialog::new(pane.clone(), cx));
        let opened = open(
            view.clone(),
            &pane,
            |pane, window, cx| {
                pane.save_add(window, cx);
                false
            },
            |pane, _, cx| pane.cancel_add(cx),
            window,
            cx,
        );
        if opened {
            self.shown = Some(view.downgrade().into());
        } else {
            self.add = None;
        }
    }

    /// Dismisses the add form. A save in flight cannot be cancelled: the
    /// connection is already stored, and the password write is finishing.
    pub(super) fn cancel_add(&mut self, cx: &mut Context<Self>) -> bool {
        if self.add.as_ref().is_some_and(|add| add.saving.is_some()) {
            return false;
        }
        self.add = None;
        self.shown = None;
        cx.notify();
        true
    }
}

// ----- views -----------------------------------------------------------------

pub(super) struct TokenDialog {
    pane: Entity<SupabasePane>,
    placed: bool,
}

impl TokenDialog {
    fn new(pane: Entity<SupabasePane>, cx: &mut Context<Self>) -> Self {
        cx.observe(&pane, |_, _, cx| cx.notify()).detach();
        Self {
            pane,
            placed: false,
        }
    }
}

impl Render for TokenDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pane_entity = self.pane.clone();
        if !self.placed {
            self.placed = true;
            let handle = pane_entity.read(cx).token_input.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
        let pane = pane_entity.read(cx);
        let theme = cx.theme().clone();
        let saving = pane.persisting.is_some();
        let busy = pane.signing_in.is_some() || saving;
        let replacing = pane.token_target.is_some();
        let (title, button) = if replacing {
            ("Enter a new access token", "Save token")
        } else {
            ("Connect Supabase", "Connect")
        };
        let muted = |text: &'static str| {
            div()
                .text_size(px(text::META))
                .text_color(theme.muted_foreground)
                .child(text)
        };

        let body = v_flex()
            .gap(px(space::M))
            .child(div().child(
                "RustBase lists your organizations and projects with a Supabase personal \
                 access token.",
            ))
            .child(
                v_flex()
                    .gap(px(space::XS))
                    .child(muted(
                        "• Read access to organizations and projects is enough.",
                    ))
                    .child(muted(
                        "• It is saved in your OS keychain and sent only to the Supabase API.",
                    ))
                    .child(muted(
                        "• It does not give RustBase access to any database. You enter each \
                         database's credentials separately.",
                    )),
            )
            .child(dialog::field(
                "Personal access token",
                Input::new(&pane.token_input)
                    .aria_label("Personal access token")
                    .content_type(InputContentType::Password)
                    .disabled(busy),
                None,
                cx,
            ))
            .children(
                pane.signin_error
                    .clone()
                    .map(|error| Alert::error("supabase-sign-in-error", error).small()),
            )
            .child(muted(
                "Create one in the Supabase dashboard under Account, Access Tokens.",
            ))
            .when(busy, |body| {
                body.child(
                    h_flex()
                        .gap(px(space::S))
                        .items_center()
                        .text_size(px(text::META))
                        .text_color(theme.muted_foreground)
                        .child(Spinner::new().small())
                        .child(if saving {
                            "Saving the token to your keychain…"
                        } else {
                            "Checking the token with Supabase…"
                        }),
                )
            });

        let footer = h_flex()
            .gap(px(space::S))
            .child(
                Button::new("supabase-cancel")
                    .label("Cancel")
                    .disabled(saving)
                    .on_click({
                        let pane = pane_entity.clone();
                        move |_, window, cx| {
                            if pane.update(cx, |pane, cx| pane.cancel_sign_in(window, cx)) {
                                dialog::close(window, cx);
                            }
                        }
                    }),
            )
            .child(
                Button::new("supabase-connect")
                    .primary()
                    .label(match (saving, busy) {
                        (true, _) => "Saving…",
                        (false, true) => "Checking…",
                        _ => button,
                    })
                    .disabled(busy)
                    .on_click({
                        let pane = pane_entity.clone();
                        move |_, window, cx| {
                            pane.update(cx, |pane, cx| pane.submit_token(window, cx));
                        }
                    }),
            );
        dialog::frame(title, body, footer, window, cx)
    }
}

pub(super) struct AccountsDialog {
    pane: Entity<SupabasePane>,
}

impl AccountsDialog {
    fn new(pane: Entity<SupabasePane>, cx: &mut Context<Self>) -> Self {
        cx.observe(&pane, |_, _, cx| cx.notify()).detach();
        Self { pane }
    }
}

/// What the cached discovery says about an account's token, with no request.
pub(super) fn standing(view: &View<Discovery>) -> Option<(String, bool)> {
    let fetched = |at: i64| accounts::ago(now(), at);
    Some(match (view.problem, view.fetched_at) {
        (Some(Problem::NeedsToken), _) => ("Token rejected or expired.".into(), true),
        (Some(Problem::NoAccess), _) => {
            ("Token cannot read organizations and projects.".into(), true)
        }
        (Some(Problem::Offline), Some(at)) => (
            format!("Offline. Showing the list from {}.", fetched(at)),
            false,
        ),
        (Some(Problem::Offline), None) => ("Offline. No saved list yet.".into(), false),
        (Some(Problem::RateLimited), _) => ("Supabase asked to slow down.".into(), false),
        (Some(Problem::Other), _) => ("The last refresh failed.".into(), false),
        (None, Some(at)) => (format!("Project list updated {}.", fetched(at)), false),
        (None, None) => return None,
    })
}

impl Render for AccountsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pane_entity = self.pane.clone();
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let (accounts, profiles) = {
            let workspace = pane_entity.read(cx).workspace.read(cx);
            (workspace.accounts().to_vec(), workspace.profiles().to_vec())
        };
        let rows: Vec<AnyElement> = accounts
            .iter()
            .enumerate()
            .map(|(index, account)| {
                let pane = pane_entity.read(cx);
                let credential = pane.credential(&account.id);
                let view = pane.cache(cx).view::<Discovery>(&account.id);
                let saved: Vec<&str> = profiles
                    .iter()
                    .filter(|profile| profile.account_id.as_deref() == Some(account.id.as_str()))
                    .map(|profile| profile.name.as_str())
                    .collect();
                let (keychain, keychain_bad) = match credential {
                    Credential::Checking => ("Checking the keychain…", false),
                    Credential::Present => ("Token in OS keychain", false),
                    Credential::Missing => ("Token missing from the keychain", true),
                    Credential::Unreadable => ("The OS keychain could not be read", true),
                };
                let standing = if credential == Credential::Present {
                    standing(&view)
                } else {
                    None
                };
                let usable = credential == Credential::Present
                    && !standing.as_ref().is_some_and(|(_, bad)| *bad);
                let saved_line = match saved.len() {
                    0 => "No saved projects".to_owned(),
                    1 => format!("1 saved project · {}", saved[0]),
                    n => format!("{n} saved projects · {}", saved.join(", ")),
                };
                let (id, label) = (account.id.clone(), account.label.clone());
                let (a, b, c) = (id.clone(), id.clone(), id.clone());
                let action = |name: &'static str| SharedString::from(format!("{name}-{index}"));
                v_flex()
                    .gap(px(space::S))
                    .p(px(space::M))
                    .rounded(px(size::RADIUS))
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        v_flex()
                            .gap(px(space::XS))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(label))
                            .child(
                                div()
                                    .text_size(px(text::META))
                                    .text_color(muted)
                                    .truncate()
                                    .child(saved_line),
                            )
                            .child(
                                div()
                                    .text_size(px(text::META))
                                    .text_color(if keychain_bad { theme.danger } else { muted })
                                    .child(keychain),
                            )
                            .children(standing.map(|(text, bad)| {
                                div()
                                    .text_size(px(text::META))
                                    .text_color(if bad { theme.danger } else { muted })
                                    .child(text)
                            })),
                    )
                    .child(
                        h_flex()
                            .gap(px(space::S))
                            .child(
                                Button::new(action("account-projects"))
                                    .small()
                                    .label("Projects")
                                    .disabled(credential != Credential::Present)
                                    .on_click({
                                        let pane = pane_entity.clone();
                                        move |_, window, cx| {
                                            let id = a.clone();
                                            pane.update(cx, |pane, cx| {
                                                pane.show_projects(id, false, window, cx)
                                            });
                                        }
                                    }),
                            )
                            .child(
                                Button::new(action("account-refresh"))
                                    .small()
                                    .label("Refresh")
                                    .disabled(!usable)
                                    .on_click({
                                        let pane = pane_entity.clone();
                                        move |_, window, cx| {
                                            let id = b.clone();
                                            pane.update(cx, |pane, cx| {
                                                pane.show_projects(id, true, window, cx)
                                            });
                                        }
                                    }),
                            )
                            .child(
                                Button::new(action("account-token"))
                                    .small()
                                    .label("New token…")
                                    .on_click({
                                        let pane = pane_entity.clone();
                                        move |_, window, cx| {
                                            let id = c.clone();
                                            pane.update(cx, |pane, cx| {
                                                pane.close_dialog(window, cx);
                                                pane.sign_in(Some(id), window, cx);
                                            });
                                        }
                                    }),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new(action("account-remove"))
                                    .small()
                                    .ghost()
                                    .label("Remove…")
                                    .text_color(theme.danger)
                                    .on_click({
                                        let pane = pane_entity.clone();
                                        move |_, window, cx| {
                                            let id = id.clone();
                                            pane.update(cx, |pane, cx| {
                                                pane.request_remove(id, window, cx)
                                            });
                                        }
                                    }),
                            ),
                    )
                    .into_any_element()
            })
            .collect();

        let body = v_flex()
            .gap(px(space::M))
            .children(rows)
            .when(accounts.is_empty(), |body| {
                body.child(
                    div()
                        .text_color(muted)
                        .child("No Supabase accounts yet. Add one with a personal access token."),
                )
            });
        let footer = h_flex()
            .gap(px(space::S))
            .child(Button::new("accounts-add").label("Add account").on_click({
                let pane = pane_entity.clone();
                move |_, window, cx| {
                    pane.update(cx, |pane, cx| {
                        pane.close_dialog(window, cx);
                        pane.sign_in(None, window, cx);
                    });
                }
            }))
            .child(
                Button::new("accounts-done")
                    .primary()
                    .label("Done")
                    .on_click({
                        let pane = pane_entity.clone();
                        move |_, window, cx| {
                            pane.update(cx, |pane, cx| pane.close_dialog(window, cx));
                        }
                    }),
            );
        dialog::frame("Accounts", body, footer, window, cx)
    }
}

pub(super) struct RemoveDialog {
    pane: Entity<SupabasePane>,
    from_list: bool,
    /// Focus starts on Cancel, so Enter backs out and never deletes.
    cancel: FocusHandle,
    placed: bool,
}

impl RemoveDialog {
    fn new(pane: Entity<SupabasePane>, from_list: bool, cx: &mut Context<Self>) -> Self {
        cx.observe(&pane, |_, _, cx| cx.notify()).detach();
        Self {
            pane,
            from_list,
            cancel: cx.focus_handle(),
            placed: false,
        }
    }
}

impl Render for RemoveDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pane_entity = self.pane.clone();
        let from_list = self.from_list;
        if !self.placed {
            self.placed = true;
            window.focus(&self.cancel, cx);
        }
        let cancel_focus = self.cancel.clone();
        let pane = pane_entity.read(cx);
        let workspace = pane.workspace.read(cx);
        let target = pane.remove_target.clone().unwrap_or_default();
        let label = workspace
            .accounts()
            .iter()
            .find(|account| account.id == target)
            .map(|account| account.label.clone())
            .unwrap_or_else(|| "this account".into());
        let projects: Vec<&str> = workspace
            .profiles()
            .iter()
            .filter(|profile| profile.account_id.as_deref() == Some(target.as_str()))
            .map(|profile| profile.name.as_str())
            .collect();
        let busy = pane.removing.is_some();
        let failed = pane.remove_error.clone();

        let effect = match projects.as_slice() {
            [] => "This deletes the saved token from your OS keychain. The account has no saved \
                   projects."
                .to_owned(),
            names => format!(
                "This deletes the saved token from your OS keychain, closes {}, and clears \
                 saved connection settings and cached table lists for {}.",
                names.join(", "),
                if names.len() == 1 { "it" } else { "them" }
            ),
        };
        let body = v_flex()
            .gap(px(space::M))
            .child(div().child(effect))
            .child(div().text_color(cx.theme().muted_foreground).child(
                "Your projects and data on Supabase are not changed. Manual \
                         PostgreSQL connections and other accounts stay as they are.",
            ))
            .children(failed.map(|error| Alert::error("remove-error", error).small()))
            .when(busy, |body| {
                body.child(
                    h_flex()
                        .gap(px(space::S))
                        .items_center()
                        .child(Spinner::new().small())
                        .child("Removing…"),
                )
            });
        let retry = pane.remove_error.is_some();
        let footer = h_flex()
            .gap(px(space::S))
            .child(
                Button::new("remove-cancel")
                    .label("Cancel")
                    .track_focus(&cancel_focus)
                    .disabled(busy)
                    .on_click({
                        let pane = pane_entity.clone();
                        move |_, window, cx| {
                            pane.update(cx, |pane, cx| pane.cancel_remove(from_list, window, cx));
                        }
                    }),
            )
            .child(
                Button::new("remove-confirm")
                    .danger()
                    .label(if busy {
                        "Removing…"
                    } else if retry {
                        "Try again"
                    } else {
                        "Remove account"
                    })
                    .disabled(busy)
                    .on_click({
                        let pane = pane_entity.clone();
                        move |_, window, cx| {
                            pane.update(cx, |pane, cx| pane.confirm_remove(window, cx));
                        }
                    }),
            );
        dialog::frame(
            format!("Remove {label} from RustBase?"),
            body,
            footer,
            window,
            cx,
        )
    }
}

pub(super) struct AddDialog {
    pane: Entity<SupabasePane>,
}

impl AddDialog {
    fn new(pane: Entity<SupabasePane>, cx: &mut Context<Self>) -> Self {
        cx.observe(&pane, |_, _, cx| cx.notify()).detach();
        Self { pane }
    }
}

impl Render for AddDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pane_entity = self.pane.clone();
        let theme = cx.theme().clone();
        let Some(add) = pane_entity.read(cx).add.as_ref() else {
            return div().into_any_element();
        };
        let busy = add.saving.is_some();
        let remember = add.remember;
        let error_for = |field: Field| {
            add.field_errors
                .iter()
                .find(|(marked, _)| *marked == field)
                .map(|(_, message)| *message)
        };
        let field = |which: Field, input: Input| {
            let error = error_for(which);
            dialog::field(
                which.label(),
                dialog::outlined(
                    input.aria_label(which.label()).disabled(busy),
                    error.is_some(),
                    cx,
                ),
                error,
                cx,
            )
        };
        let muted = theme.muted_foreground;
        let body = v_flex()
            .gap(px(space::M))
            .child(div().text_color(muted).child(
                "Your Supabase token lists projects but cannot read their data. Enter \
                         the database credentials for this project to connect.",
            ))
            .when(add.loading.is_some(), |body| {
                body.child(
                    h_flex()
                        .gap(px(space::S))
                        .items_center()
                        .text_size(px(text::META))
                        .child(Spinner::new().small())
                        .child("Looking up the database address…"),
                )
            })
            .children(
                add.error
                    .clone()
                    .map(|error| Alert::warning("supabase-add-error", error).small()),
            )
            .child(
                h_flex()
                    .gap(px(space::M))
                    .items_start()
                    .child(
                        div()
                            .flex_1()
                            .child(field(Field::Host, Input::new(&add.host))),
                    )
                    .child(
                        div()
                            .w(px(110.))
                            .child(field(Field::Port, Input::new(&add.port))),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(space::M))
                    .items_start()
                    .child(
                        div()
                            .flex_1()
                            .child(field(Field::Database, Input::new(&add.database))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .child(field(Field::User, Input::new(&add.user))),
                    ),
            )
            .child(field(
                Field::Password,
                Input::new(&add.password).content_type(InputContentType::Password),
            ))
            .child(field(Field::CaFile, Input::new(&add.ca_file)))
            .child(
                v_flex()
                    .gap(px(space::XS))
                    .child(
                        Checkbox::new("supabase-remember-password")
                            .label("Save password in the OS keychain")
                            .checked(remember)
                            .disabled(busy)
                            .on_click({
                                let pane = pane_entity.clone();
                                move |checked: &bool, _, cx| {
                                    let checked = *checked;
                                    pane.update(cx, |pane, cx| {
                                        if let Some(add) = pane.add.as_mut() {
                                            add.remember = checked;
                                        }
                                        cx.notify();
                                    });
                                }
                            }),
                    )
                    .child(
                        div()
                            .pl(px(24.))
                            .text_size(px(text::META))
                            .text_color(muted)
                            .child(if remember {
                                "Stored in your OS keychain, never in RustBase's database."
                            } else {
                                "Not saved. You will enter it each time you connect."
                            }),
                    ),
            );
        let title = format!("Connect {}", add.project.name);
        let footer = h_flex()
            .gap(px(space::S))
            .child(
                Button::new("supabase-cancel-project")
                    .label("Cancel")
                    .disabled(busy)
                    .on_click({
                        let pane = pane_entity.clone();
                        move |_, window, cx| {
                            let closed = pane.update(cx, |pane, cx| pane.cancel_add(cx));
                            if closed {
                                dialog::close(window, cx);
                            }
                        }
                    }),
            )
            .child(
                Button::new("supabase-save-project")
                    .primary()
                    .label(if busy { "Saving…" } else { "Save connection" })
                    .disabled(busy)
                    .on_click({
                        let pane = pane_entity.clone();
                        move |_, window, cx| {
                            pane.update(cx, |pane, cx| pane.save_add(window, cx));
                        }
                    }),
            );
        dialog::frame(title, body, footer, window, cx).into_any_element()
    }
}
