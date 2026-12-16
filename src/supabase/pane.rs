//! The Supabase section: sign in with an access token, browse organizations
//! and projects, and save a project as a connection.
//!
//! The list is always drawn from the cache, so it appears at once and keeps
//! working offline. A background refresh updates it; its failure shows as a
//! banner above the list and never empties it.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputContentType, InputEvent, InputState};
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tokio_util::task::AbortOnDropHandle;
use zeroize::Zeroizing;

use super::accounts::{self, Group, Row};
use super::cache::{Problem, View};
use super::credentials::{SecretError, TokenVault};
use super::keychain::AppSecrets;
use super::management::{ApiError, Discovery, ManagementClient, Project};
use super::store::{Account, now};
use super::token::AccessToken;
use super::workspace::Workspace;
use crate::postgres::{Endpoint, Field, runtime};
use crate::theme::space;
use crate::ui::{icon, notice};

mod checks;
mod dialogs;
#[cfg(feature = "trace")]
mod fixture;
#[cfg(feature = "trace")]
pub use fixture::{run_fixture, start_mock};

/// Rows drawn at once. A search narrows the rest.
const MAX_ROWS: usize = 300;

pub enum SupabaseEvent {
    /// The user wants the manual PostgreSQL form, for a self-hosted server.
    OpenPostgres,
    /// A project was saved as a connection.
    Added(String),
    /// An account was removed, and with it these saved projects.
    AccountRemoved(Vec<String>),
    /// The user asked to see an account's projects: show this section.
    ShowProjects,
}

impl EventEmitter<SupabaseEvent> for SupabasePane {}

enum Mode {
    /// No account to browse: the section offers to add one.
    SignIn,
    Browse,
}

/// Whether an account's token is in the keychain, found without any network
/// request.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Credential {
    Checking,
    Present,
    /// Not in the keychain: it was deleted, or never saved.
    Missing,
    /// The keychain refused to answer.
    Unreadable,
}

/// The saved token for the selected account.
#[derive(PartialEq)]
enum TokenState {
    Loading,
    Ready,
    /// Not in the keychain, or the keychain could not be read.
    Missing,
}

struct AddProject {
    project: Project,
    host: Entity<InputState>,
    port: Entity<InputState>,
    database: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    ca_file: Entity<InputState>,
    remember: bool,
    /// Fetching the project's database address.
    loading: Option<Task<()>>,
    saving: Option<Task<()>>,
    error: Option<String>,
    /// Fields the form refused before saving anything.
    field_errors: Vec<(Field, &'static str)>,
}

impl AddProject {
    fn new(project: Project, window: &mut Window, cx: &mut Context<SupabasePane>) -> Self {
        Self {
            project,
            host: cx.new(|cx| InputState::new(window, cx).placeholder("db.<project>.supabase.co")),
            port: cx.new(|cx| InputState::new(window, cx).default_value("5432")),
            database: cx.new(|cx| InputState::new(window, cx).default_value("postgres")),
            user: cx.new(|cx| InputState::new(window, cx).default_value("postgres")),
            password: cx.new(|cx| password_input(window, cx)),
            ca_file: cx.new(|cx| InputState::new(window, cx).placeholder("System trust store")),
            remember: true,
            loading: None,
            saving: None,
            error: None,
            field_errors: Vec::new(),
        }
    }

    fn endpoint(&self, cx: &App) -> Result<Endpoint, Vec<(Field, &'static str)>> {
        // Anything that is not a port is reported as port 0, which the
        // endpoint check already names.
        let port = self.port.read(cx).value().trim().parse().unwrap_or(0);
        let ca = self.ca_file.read(cx).value();
        let endpoint = Endpoint {
            host: self.host.read(cx).value().trim().to_owned(),
            port,
            database: self.database.read(cx).value().to_string(),
            user: self.user.read(cx).value().to_string(),
            ca_file: (!ca.trim().is_empty()).then(|| PathBuf::from(ca.trim())),
        };
        let problems = endpoint.problems();
        if problems.is_empty() {
            Ok(endpoint)
        } else {
            Err(problems)
        }
    }

    fn input(&self, field: Field) -> &Entity<InputState> {
        match field {
            Field::Host => &self.host,
            Field::Port => &self.port,
            Field::Database => &self.database,
            Field::User => &self.user,
            Field::Password => &self.password,
            Field::CaFile => &self.ca_file,
        }
    }
}

fn password_input(window: &mut Window, cx: &mut Context<InputState>) -> InputState {
    InputState::new(window, cx)
        .masked(true)
        .placeholder("Database password")
}

fn token_input(window: &mut Window, cx: &mut Context<InputState>) -> InputState {
    InputState::new(window, cx)
        .masked(true)
        .placeholder("Personal access token")
}

pub struct SupabasePane {
    workspace: Entity<Workspace>,
    secrets: Rc<AppSecrets>,
    api_base: String,
    mode: Mode,
    /// The account whose token the dialog is replacing, or `None` for a new
    /// account.
    token_target: Option<String>,
    account: Option<String>,
    tokens: HashMap<String, Arc<AccessToken>>,
    token_input: Entity<InputState>,
    search: Entity<InputState>,
    signin_error: Option<String>,
    /// Checking a token with Supabase. Dismissing the dialog stops it.
    signing_in: Option<Task<()>>,
    /// Adding the account and saving its token. Nothing dismisses this: the
    /// account and its token are written together or not at all.
    persisting: Option<Task<()>>,
    refreshing: Option<Task<()>>,
    /// Set while an account is being removed; other account actions wait.
    removing: Option<Task<()>>,
    add: Option<AddProject>,
    /// Something to tell the user about the last save.
    notice: Option<String>,
    /// The notice reports something that did not work.
    notice_failed: bool,
    /// Whether each account's token is in the keychain. Looked up when the
    /// accounts dialog opens; never polled.
    credentials: HashMap<String, Credential>,
    /// Keychain reads of account tokens while they run, from selecting an
    /// account or from the account list: at most one per account.
    checks: checks::Checks<Task<()>>,
    /// The account the removal dialog is about, and why the last try failed.
    remove_target: Option<String>,
    remove_error: Option<String>,
    /// The dialog on screen, if any.
    shown: Option<AnyWeakEntity>,
    token_subscription: Subscription,
    _subscriptions: Vec<Subscription>,
}

fn client(base: &str, token: &AccessToken) -> Result<ManagementClient, ApiError> {
    // The client owns its token, and the cached one must stay available.
    let copy = AccessToken::parse(token.expose()).map_err(|_| ApiError::Unauthorized)?;
    ManagementClient::with_base(base, copy)
}

impl SupabasePane {
    pub fn new(
        workspace: Entity<Workspace>,
        secrets: Rc<AppSecrets>,
        api_base: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let token_input = cx.new(|cx| token_input(window, cx));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search projects"));
        let account = workspace
            .read(cx)
            .accounts()
            .first()
            .map(|account| account.id.clone());
        let subscriptions = vec![
            cx.observe(&workspace, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &search,
                window,
                |pane, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => pane.add_first_match(window, cx),
                    _ => {}
                },
            ),
        ];
        let token_subscription = Self::watch_token_input(&token_input, window, cx);
        let mut pane = Self {
            workspace,
            secrets,
            api_base,
            mode: Mode::SignIn,
            token_target: None,
            account: None,
            tokens: HashMap::new(),
            token_input,
            search,
            signin_error: None,
            signing_in: None,
            persisting: None,
            refreshing: None,
            removing: None,
            add: None,
            notice: None,
            notice_failed: false,
            credentials: HashMap::new(),
            checks: Default::default(),
            remove_target: None,
            remove_error: None,
            shown: None,
            token_subscription,
            _subscriptions: subscriptions,
        };
        if let Some(account) = account {
            pane.select_account(account, cx);
        }
        pane
    }

    fn watch_token_input(
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(input, window, |pane, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                pane.submit_token(window, cx);
            }
        })
    }

    fn cache(&self, cx: &App) -> Arc<super::cache::Cache> {
        self.workspace.read(cx).cache().clone()
    }

    fn account(&self, cx: &App) -> Option<Account> {
        let id = self.account.as_deref()?;
        self.workspace
            .read(cx)
            .accounts()
            .iter()
            .find(|account| account.id == id)
            .cloned()
    }

    fn token_state(&self) -> TokenState {
        match &self.account {
            Some(id) if self.tokens.contains_key(id) => TokenState::Ready,
            Some(id) if self.checks.running(id) => TokenState::Loading,
            _ => TokenState::Missing,
        }
    }

    // ----- accounts and tokens -------------------------------------------

    fn select_account(&mut self, id: String, cx: &mut Context<Self>) {
        if self.removing.is_some() {
            return;
        }
        self.account = Some(id.clone());
        self.mode = Mode::Browse;
        self.signin_error = None;
        self.add = None;
        self.notice = None;
        self.refreshing = None;
        if self.tokens.contains_key(&id) {
            self.refresh(false, cx);
        } else {
            self.read_token(&id, cx);
        }
        cx.notify();
    }

    /// Reads an account's token from the keychain, unless a read for it is
    /// already running: that one answers for this caller too. Selecting an
    /// account and opening the account list both come here, so an account is
    /// read at most once at a time.
    pub(super) fn read_token(&mut self, id: &str, cx: &mut Context<Self>) {
        let secrets = self.secrets.clone();
        self.checks.start(id, |ticket| {
            let id = id.to_owned();
            cx.spawn(async move |this, cx| {
                let loaded = TokenVault::new(secrets).load(&id).await;
                let _ = this.update(cx, |pane, cx| {
                    // Only the account's current read may answer: one that was
                    // cancelled, because the account was removed or its token
                    // replaced, has nothing to say and must not refresh.
                    if pane.checks.finish(&id, ticket) {
                        pane.token_read(id, loaded, cx);
                    }
                });
            })
        });
    }

    /// The keychain answered for an account: keep its token and say whether
    /// it is saved. The selected account's projects load once its token does.
    fn token_read(
        &mut self,
        id: String,
        loaded: Result<Option<AccessToken>, SecretError>,
        cx: &mut Context<Self>,
    ) {
        let exists = self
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
                self.tokens.insert(id.clone(), Arc::new(token));
                Credential::Present
            }
            Ok(None) => Credential::Missing,
            Err(_) => Credential::Unreadable,
        };
        self.credentials.insert(id.clone(), status);
        if status == Credential::Present && self.account.as_deref() == Some(id.as_str()) {
            self.refresh(false, cx);
        }
        cx.notify();
    }

    /// Shows the signed-out section, for when the last account is gone.
    fn start_sign_in(&mut self, replacing: Option<String>, cx: &mut Context<Self>) {
        self.mode = Mode::SignIn;
        self.token_target = replacing;
        self.signin_error = None;
        self.add = None;
        cx.notify();
    }

    /// Recreates the token field, so a token leaves its edit history.
    pub(super) fn reset_token_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.token_input = cx.new(|cx| token_input(window, cx));
        self.token_subscription = Self::watch_token_input(&self.token_input, window, cx);
    }

    fn submit_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.signing_in.is_some() || self.persisting.is_some() || self.removing.is_some() {
            return;
        }
        let replacing = self.token_target.clone();
        let token = match AccessToken::parse(&self.token_input.read(cx).value()) {
            Ok(token) => Arc::new(token),
            Err(error) => {
                self.signin_error = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        let runtime = match runtime() {
            Ok(runtime) => runtime,
            Err(message) => {
                self.signin_error = Some(message);
                cx.notify();
                return;
            }
        };
        self.reset_token_input(window, cx);
        self.signin_error = None;

        let base = self.api_base.clone();
        self.signing_in = Some(cx.spawn_in(window, async move |this, cx| {
            let worker = {
                let (token, base) = (token.clone(), base.clone());
                AbortOnDropHandle::new(
                    runtime.spawn(async move { client(&base, &token)?.discover().await }),
                )
            };
            let discovered = worker.await.unwrap_or(Err(ApiError::Unreachable));
            // The check is over. What follows writes the account and its
            // token, and is handed to a task the dialog cannot cancel.
            let _ = this.update_in(cx, |pane, window, cx| {
                pane.signing_in = None;
                match discovered {
                    Ok(discovery) => pane.persist_token(discovery, token, replacing, window, cx),
                    Err(error) => {
                        let message = accounts::explain(&error);
                        pane.signin_error = Some(format!("{} {}", message.what, message.next));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Adds the account, if it is new, and saves its token.
    ///
    /// The token is kept only if the keychain accepts it: an account that
    /// cannot sign in again after a restart would be a trap. So a failed save
    /// takes the new account back out. The dialog cannot be dismissed until
    /// this settles, so neither half is ever left behind by a cancellation.
    fn persist_token(
        &mut self,
        discovery: Discovery,
        token: Arc<AccessToken>,
        replacing: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (workspace, secrets) = (self.workspace.clone(), self.secrets.clone());
        self.persisting = Some(cx.spawn_in(window, async move |this, cx| {
            let result: Result<String, String> = async {
                let (account_id, created) = match replacing {
                    Some(id) => (id, false),
                    None => {
                        let label = accounts::account_label(&discovery);
                        let account = workspace
                            .update(cx, |workspace, _| workspace.add_account(&label))
                            .map_err(|error| error.to_string())?;
                        (account.id, true)
                    }
                };
                if let Err(error) = TokenVault::new(secrets).save(&account_id, &token).await {
                    if created {
                        let _ = workspace
                            .update(cx, |workspace, _| workspace.remove_account(&account_id));
                    }
                    return Err(format!(
                        "{error} The token was not saved, so no account was added."
                    ));
                }
                let _ = workspace.update(cx, |workspace, _| {
                    workspace.record_discovery(&account_id, discovery)
                });
                Ok(account_id)
            }
            .await;
            let _ = this.update_in(cx, |pane, window, cx| {
                pane.persisting = None;
                match result {
                    Ok(account_id) => {
                        // A keychain read that started before the new token
                        // was saved, from selecting the account or from the
                        // account list, would answer with the old one: drop
                        // it. A failed replacement leaves it running, since
                        // the old token is still the saved one.
                        pane.checks.cancel(&account_id);
                        pane.tokens.insert(account_id.clone(), token);
                        pane.credentials
                            .insert(account_id.clone(), Credential::Present);
                        pane.select_account(account_id, cx);
                        pane.close_dialog(window, cx);
                        cx.emit(SupabaseEvent::ShowProjects);
                    }
                    Err(message) => pane.signin_error = Some(message),
                }
                cx.notify();
            });
        }));
    }

    /// Removes the account the removal dialog is about, and with it the
    /// token saved for it.
    ///
    /// The token goes first. If the keychain refuses, the account stays, with
    /// a message in the dialog, and confirming again retries. The other order
    /// would leave a token behind with no account to retry from.
    fn remove_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.remove_target.clone() else {
            return;
        };
        if self.removing.is_some() {
            return;
        }
        // Nothing started for this account may finish after it is gone: a
        // token read could put the token back, a sign-in could save one.
        self.remove_error = None;
        self.notice = None;
        if self.account.as_deref() == Some(id.as_str()) {
            self.add = None;
            self.refreshing = None;
        }
        // Only this account's keychain read stops; the others' answers
        // still apply.
        self.checks.cancel(&id);
        if self.token_target.as_deref() == Some(id.as_str()) {
            self.signing_in = None;
        }
        let (workspace, secrets) = (self.workspace.clone(), self.secrets.clone());
        // The projects that go with the account, for the app to close.
        let projects: Vec<String> = workspace
            .read(cx)
            .profiles()
            .iter()
            .filter(|profile| profile.account_id.as_deref() == Some(id.as_str()))
            .map(|profile| profile.id.clone())
            .collect();
        self.removing = Some(cx.spawn_in(window, async move |this, cx| {
            let forgotten = TokenVault::new(secrets).forget(&id).await;
            let removed = match &forgotten {
                Ok(()) => Some(workspace.update(cx, |workspace, _| workspace.remove_account(&id))),
                Err(_) => None,
            };
            let _ = this.update_in(cx, |pane, window, cx| {
                pane.removing = None;
                match (forgotten, removed) {
                    (Err(error), _) => {
                        // Account and token both stay; the dialog says so.
                        pane.remove_error = Some(format!(
                            "{error} The account was not removed and its token is still saved. \
                             Try again."
                        ));
                    }
                    (Ok(()), Some(Err(_))) => {
                        // The token is gone but the local record is not, so the
                        // account asks for a new token instead of failing quietly.
                        pane.tokens.remove(&id);
                        pane.credentials.insert(id.clone(), Credential::Missing);
                        pane.remove_error = Some(
                            "The saved token was deleted, but the account could not be removed \
                             from local storage. Try again."
                                .into(),
                        );
                    }
                    (Ok(()), _) => {
                        pane.tokens.remove(&id);
                        pane.credentials.remove(&id);
                        pane.remove_target = None;
                        pane.close_dialog(window, cx);
                        if pane.account.as_deref() == Some(id.as_str()) {
                            pane.account = None;
                        }
                        cx.emit(SupabaseEvent::AccountRemoved(projects));
                        match pane.account.clone().or_else(|| {
                            pane.workspace
                                .read(cx)
                                .accounts()
                                .first()
                                .map(|account| account.id.clone())
                        }) {
                            Some(next) => pane.select_account(next, cx),
                            None => pane.start_sign_in(None, cx),
                        }
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    // ----- refresh -------------------------------------------------------

    fn refresh(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.removing.is_some() {
            return;
        }
        let Some(id) = self.account.clone() else {
            return;
        };
        let Some(token) = self.tokens.get(&id).cloned() else {
            return;
        };
        let cache = self.cache(cx);
        let ticket = if force {
            cache.begin_refresh::<Discovery>(&id, true)
        } else {
            cache.refresh_if_needed::<Discovery>(&id)
        };
        let (Some(ticket), Ok(runtime)) = (ticket, runtime()) else {
            return;
        };
        let base = self.api_base.clone();
        self.refreshing = Some(cx.spawn(async move |this, cx| {
            // The result is stored on the worker, so a large list never
            // blocks a frame, and only for the account that asked.
            let worker = AbortOnDropHandle::new(runtime.spawn(async move {
                let result = match client(&base, &token) {
                    Ok(client) => client.discover().await,
                    Err(error) => Err(error),
                };
                ticket.finish(result)
            }));
            let _ = worker.await;
            let _ = this.update(cx, |pane, cx| {
                pane.refreshing = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    // ----- adding a project ---------------------------------------------

    fn saved_refs(&self, cx: &App) -> HashSet<String> {
        let Some(account) = self.account.as_deref() else {
            return HashSet::new();
        };
        self.workspace
            .read(cx)
            .profiles()
            .iter()
            .filter(|profile| profile.account_id.as_deref() == Some(account))
            .filter_map(|profile| profile.project_ref.clone())
            .collect()
    }

    fn add_first_match(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.account.clone() else {
            return;
        };
        let view = self.cache(cx).view::<Discovery>(&id);
        let Some(discovery) = view.value else { return };
        let query = self.search.read(cx).value();
        let first = accounts::groups(&discovery, &query, &HashSet::new())
            .into_iter()
            .flat_map(|group| group.rows)
            .next()
            .map(|row| row.project.clone());
        if let Some(project) = first {
            self.open_add(project, window, cx);
        }
    }

    fn open_add(&mut self, project: Project, window: &mut Window, cx: &mut Context<Self>) {
        let Some(account) = self.account.clone() else {
            return;
        };
        let mut form = AddProject::new(project.clone(), window, cx);
        let existing = self
            .workspace
            .read(cx)
            .profiles()
            .iter()
            .find(|profile| {
                profile.account_id.as_deref() == Some(account.as_str())
                    && profile.project_ref.as_deref() == Some(project.project_ref.as_str())
            })
            .cloned();
        self.notice = None;
        if let Some(profile) = existing {
            // Editing a saved connection: its address is already known.
            let endpoint = profile.endpoint();
            Self::fill(&form, &endpoint, window, cx);
            form.password = cx.new(|cx| {
                password_input(window, cx).placeholder("Leave blank to keep the saved password")
            });
        } else if let Some(token) = self.tokens.get(&account).cloned() {
            let (reference, base) = (project.project_ref.clone(), self.api_base.clone());
            if let Ok(runtime) = runtime() {
                form.loading = Some(cx.spawn_in(window, async move |this, cx| {
                    let worker =
                        {
                            let reference = reference.clone();
                            AbortOnDropHandle::new(runtime.spawn(async move {
                                client(&base, &token)?.project(&reference).await
                            }))
                        };
                    let detail = worker.await.unwrap_or(Err(ApiError::Unreachable));
                    let _ = this.update_in(cx, |pane, window, cx| {
                        let Some(add) = pane
                            .add
                            .as_mut()
                            .filter(|add| add.project.project_ref == reference)
                        else {
                            return;
                        };
                        add.loading = None;
                        match detail {
                            Ok(detail) => {
                                let endpoint = accounts::default_endpoint(&detail);
                                Self::fill(add, &endpoint, window, cx);
                            }
                            Err(error) => {
                                let message = accounts::explain(&error);
                                add.error = Some(format!(
                                    "Could not look up the database address. {} Enter it by hand.",
                                    message.what
                                ));
                            }
                        }
                        cx.notify();
                    });
                }));
            }
        } else {
            form.error = Some("The access token is not loaded. Enter the address by hand.".into());
        }
        self.add = Some(form);
        self.open_add_dialog(window, cx);
        cx.notify();
    }

    fn fill(form: &AddProject, endpoint: &Endpoint, window: &mut Window, cx: &mut App) {
        let ca = endpoint
            .ca_file
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        for (field, value) in [
            (&form.host, endpoint.host.clone()),
            (&form.port, endpoint.port.to_string()),
            (&form.database, endpoint.database.clone()),
            (&form.user, endpoint.user.clone()),
            (&form.ca_file, ca),
        ] {
            field.update(cx, |state, cx| state.set_value(value, window, cx));
        }
    }

    fn save_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(account) = self.account(cx) else {
            return;
        };
        let Some(add) = self.add.as_mut() else { return };
        if add.saving.is_some() {
            return;
        }
        add.field_errors.clear();
        let endpoint = match add.endpoint(cx) {
            Ok(endpoint) => endpoint,
            Err(problems) => {
                let first = problems.first().map(|(field, _)| *field);
                add.field_errors = problems;
                if let Some(field) = first {
                    let handle = add.input(field).read(cx).focus_handle(cx);
                    window.focus(&handle, cx);
                }
                cx.notify();
                return;
            }
        };
        let profile = accounts::profile_for(&account, &add.project, &endpoint);
        let saved = self
            .workspace
            .update(cx, |workspace, _| workspace.save_profile(&profile));
        let saved = match saved {
            Ok(saved) => saved,
            Err(_) => {
                add.error = Some(
                    "RustBase could not save this connection to its local storage. Nothing \
                     was changed. Try again."
                        .into(),
                );
                cx.notify();
                return;
            }
        };
        add.error = None;
        let password: Zeroizing<Vec<u8>> =
            Zeroizing::new(add.password.read(cx).text().bytes().collect());
        let remember = add.remember && !password.is_empty();
        add.password = cx.new(|cx| password_input(window, cx));
        let project_name = add.project.name.clone();
        let key = endpoint.keychain_key();
        let user = endpoint.user.clone();
        let write = remember.then(|| cx.write_credentials(&key, &user, &password));
        drop(password);
        add.saving = Some(cx.spawn_in(window, async move |this, cx| {
            let stored = match write {
                Some(write) => Some(write.await.is_ok()),
                None => None,
            };
            let _ = this.update_in(cx, |pane, window, cx| {
                pane.add = None;
                pane.close_dialog(window, cx);
                pane.notice = Some(match stored {
                    Some(false) => format!(
                        "Saved {project_name}. The OS keychain could not store the password, so \
                         you will be asked for it."
                    ),
                    Some(true) => {
                        format!("Saved {project_name}. The password is in the OS keychain.")
                    }
                    None => format!("Saved {project_name}."),
                });
                cx.emit(SupabaseEvent::Added(saved.id));
                cx.notify();
            });
        }));
        cx.notify();
    }

    // ----- drawing -------------------------------------------------------

    /// What the section shows with no account: a way to add one, and the
    /// way around it for a server that is not on Supabase. The token form
    /// itself is a dialog.
    fn render_signed_out(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        notice(
            icon(IconName::Cloud).size(px(24.)).text_color(muted),
            "Connect your Supabase account",
            "A personal access token lets RustBase list your organizations and projects. \
             Database passwords are entered separately for each project.",
            None,
            h_flex()
                .gap(px(space::S))
                .child(
                    Button::new("supabase-connect-open")
                        .primary()
                        .label("Connect Supabase…")
                        .on_click(cx.listener(|pane, _, window, cx| {
                            pane.sign_in(None, window, cx);
                        })),
                )
                .child(
                    Button::new("supabase-open-postgres")
                        .icon(IconName::Database)
                        .label("Connect to PostgreSQL")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SupabaseEvent::OpenPostgres))),
                ),
            cx,
        )
    }

    fn render_header(
        &self,
        view: &View<Discovery>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let workspace = self.workspace.read(cx);
        let status = if view.refreshing {
            h_flex()
                .gap_1()
                .items_center()
                .child(Spinner::new().small())
                .child("Refreshing…")
                .into_any_element()
        } else {
            let text = match (view.problem, view.fetched_at) {
                (Some(Problem::Offline), Some(at)) => {
                    format!(
                        "Offline. Showing the list from {}",
                        accounts::ago(now(), at)
                    )
                }
                (Some(_), Some(at)) => {
                    format!("Showing the list from {}", accounts::ago(now(), at))
                }
                (None, Some(at)) => format!("Updated {}", accounts::ago(now(), at)),
                (_, None) => String::new(),
            };
            div().child(text).into_any_element()
        };
        let selected = self.account.clone();
        let account_buttons: Vec<_> = workspace
            .accounts()
            .iter()
            .enumerate()
            .map(|(index, account)| {
                let id = account.id.clone();
                Button::new(("supabase-account", index))
                    .small()
                    .ghost()
                    .label(account.label.clone())
                    .selected(selected.as_deref() == Some(account.id.as_str()))
                    .on_click(
                        cx.listener(move |pane, _, _, cx| pane.select_account(id.clone(), cx)),
                    )
            })
            .collect();

        h_flex()
            .h(px(40.))
            .px_3()
            .gap_2()
            .flex_shrink_0()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .child(Icon::new(IconName::Cloud).small().text_color(muted))
            .children(account_buttons)
            .child(
                Button::new("supabase-add-account")
                    .small()
                    .ghost()
                    .icon(IconName::Plus)
                    .tooltip("Add another account")
                    .on_click(cx.listener(|pane, _, window, cx| pane.sign_in(None, window, cx))),
            )
            .child(div().flex_1())
            .child(div().text_xs().text_color(muted).child(status))
            .child(
                Button::new("supabase-refresh")
                    .small()
                    .ghost()
                    .icon(IconName::RefreshCw)
                    .tooltip("Refresh now")
                    .disabled(view.refreshing || self.token_state() != TokenState::Ready)
                    .on_click(cx.listener(|pane, _, _, cx| pane.refresh(true, cx))),
            )
            .child(
                Button::new("supabase-remove")
                    .small()
                    .ghost()
                    .label("Remove…")
                    .on_click(cx.listener(|pane, _, window, cx| {
                        if let Some(id) = pane.account.clone() {
                            pane.request_remove(id, window, cx);
                        }
                    })),
            )
    }

    /// The banner for a failed refresh. The list below keeps what it had.
    fn render_banner(
        &self,
        view: &View<Discovery>,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let _ = cx;
        let error = match view.problem? {
            Problem::Offline => ApiError::Unreachable,
            Problem::RateLimited => ApiError::RateLimited { retry_after: None },
            Problem::NeedsToken => ApiError::Unauthorized,
            Problem::NoAccess => ApiError::Forbidden,
            Problem::Other => ApiError::Malformed,
        };
        let message = accounts::explain(&error);
        let text = format!("{} {}", message.what, message.next);
        Some(match view.problem? {
            Problem::Offline | Problem::RateLimited => {
                Alert::info("supabase-banner", text).banner()
            }
            Problem::NeedsToken | Problem::NoAccess | Problem::Other => {
                Alert::warning("supabase-banner", text).banner()
            }
        })
    }

    fn render_rows(
        &self,
        view: &View<Discovery>,
        saved: &HashSet<String>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let Some(discovery) = view.value.clone() else {
            return if view.refreshing || self.token_state() == TokenState::Loading {
                v_flex()
                    .p_3()
                    .gap_2()
                    .children((0..8).map(|_| Skeleton::new().h(px(28.)).w_full()))
                    .into_any_element()
            } else {
                div()
                    .p_6()
                    .text_sm()
                    .text_color(muted)
                    .child("No projects loaded yet.")
                    .into_any_element()
            };
        };
        let query = self.search.read(cx).value();
        let saved_refs: HashSet<&str> = saved.iter().map(String::as_str).collect();
        let groups = accounts::groups(&discovery, &query, &saved_refs);
        let total: usize = groups.iter().map(|group| group.rows.len()).sum();
        let mut remaining = MAX_ROWS;
        let adding = self.add.as_ref().map(|add| add.project.project_ref.clone());

        let mut list = v_flex()
            .id("supabase-projects")
            .size_full()
            .overflow_y_scroll();
        let mut index = 0usize;
        for Group {
            organization,
            inaccessible,
            rows,
        } in groups
        {
            list = list.child(
                h_flex()
                    .h(px(28.))
                    .px_3()
                    .gap_2()
                    .items_center()
                    .bg(theme.muted.opacity(0.4))
                    .child(Icon::new(IconName::Building2).small().text_color(muted))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .child(organization.name.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(format!("{}", rows.len())),
                    )
                    .when(inaccessible, |header| {
                        header.child(
                            Tag::warning()
                                .small()
                                .child("Token cannot list these projects"),
                        )
                    }),
            );
            for Row { project, added } in rows {
                if remaining == 0 {
                    break;
                }
                remaining -= 1;
                list = list.child(self.render_row(
                    project,
                    added,
                    adding.as_deref() == Some(project.project_ref.as_str()),
                    index,
                    cx,
                ));
                index += 1;
            }
        }
        if total == 0 {
            list = list.child(div().p_6().text_sm().text_color(muted).child(
                if query.trim().is_empty() {
                    "This account has no projects.".to_owned()
                } else {
                    format!("No projects match \"{}\".", query.trim())
                },
            ));
        } else if total > MAX_ROWS {
            list = list.child(div().p_3().text_xs().text_color(muted).child(format!(
                "{} more. Search to narrow the list.",
                total - MAX_ROWS
            )));
        }
        if discovery.truncated {
            list = list.child(
                div()
                    .p_3()
                    .text_xs()
                    .text_color(muted)
                    .child("Some organizations have more projects than can be listed."),
            );
        }
        list.into_any_element()
    }

    fn render_row(
        &self,
        project: &Project,
        added: bool,
        open: bool,
        index: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let target = project.clone();
        let note = accounts::status_note(project);

        h_flex()
            .id(("supabase-project", index))
            .h(px(36.))
            .px_3()
            .gap_3()
            .items_center()
            .border_b_1()
            .border_color(theme.border.opacity(0.5))
            .when(open, |row| row.bg(theme.list_active))
            .hover(|row| row.bg(theme.list_hover))
            .cursor_pointer()
            .on_click(
                cx.listener(move |pane, _, window, cx| pane.open_add(target.clone(), window, cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .child(project.name.clone()),
            )
            .child(
                div()
                    .w(px(170.))
                    .flex_shrink_0()
                    .truncate()
                    .text_xs()
                    .text_color(muted)
                    .child(project.project_ref.clone()),
            )
            .child(
                div()
                    .w(px(90.))
                    .flex_shrink_0()
                    .truncate()
                    .text_xs()
                    .text_color(muted)
                    .child(project.region.clone()),
            )
            .child(
                div()
                    .w(px(80.))
                    .flex_shrink_0()
                    .children(note.map(|note| Tag::secondary().small().child(note))),
            )
            .child(
                div()
                    .w(px(60.))
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(if added { theme.success } else { muted })
                    .child(if added { "Saved" } else { "Add" }),
            )
    }

    fn render_browse(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let Some(id) = self.account.clone() else {
            return div().into_any_element();
        };
        let view = self.cache(cx).view::<Discovery>(&id);
        let saved = self.saved_refs(cx);
        let theme = cx.theme().clone();
        let needs_token =
            view.problem == Some(Problem::NeedsToken) || self.token_state() == TokenState::Missing;
        let header = self.render_header(&view, cx);
        // The card below says the same thing, so a rejected token has no banner.
        let banner = if needs_token {
            None
        } else {
            self.render_banner(&view, cx)
        };
        let rows = self.render_rows(&view, &saved, cx);

        v_flex()
            .size_full()
            .min_h_0()
            .child(header)
            .children(banner)
            .children(self.notice.clone().map(|notice| {
                if self.notice_failed {
                    Alert::warning("supabase-notice", notice)
                } else {
                    Alert::success("supabase-notice", notice)
                }
                .banner()
                .on_close(cx.listener(|pane, _, _, cx| {
                    pane.notice = None;
                    cx.notify();
                }))
            }))
            .child(if needs_token {
                self.render_replace_token(cx).into_any_element()
            } else {
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(
                                div()
                                    .p_2()
                                    .flex_shrink_0()
                                    .border_b_1()
                                    .border_color(theme.border)
                                    .child(
                                        Input::new(&self.search)
                                            .aria_label("Search projects")
                                            .small()
                                            .cleanable(true)
                                            .prefix(Icon::new(IconName::Search).small()),
                                    ),
                            )
                            .child(div().flex_1().min_h_0().child(rows)),
                    )
                    .into_any_element()
            })
            .into_any_element()
    }

    /// The saved token was rejected or is gone. Browsing waits for a new one,
    /// which is entered in a dialog; the saved list and saved projects stay.
    fn render_replace_token(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = self.account.clone();
        let muted = cx.theme().muted_foreground;
        notice(
            icon(IconName::TriangleAlert)
                .size(px(24.))
                .text_color(cx.theme().warning),
            "This account needs a new access token",
            "The saved token was rejected or is no longer in the keychain. The saved list and \
             your saved connections still work.",
            Some(
                match self.token_state() {
                    TokenState::Missing => "Nothing is saved for this account.",
                    _ => "",
                }
                .into(),
            ),
            Button::new("supabase-replace-token")
                .primary()
                .label("Enter a new token…")
                .on_click(cx.listener(move |pane, _, window, cx| {
                    pane.sign_in(id.clone(), window, cx);
                })),
            cx,
        )
        .text_color(muted)
    }
}

impl Render for SupabasePane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.mode {
            Mode::SignIn => self.render_signed_out(cx).into_any_element(),
            Mode::Browse => self.render_browse(cx).into_any_element(),
        };
        div()
            .size_full()
            .min_h_0()
            .min_w_0()
            .bg(cx.theme().background)
            .child(content)
    }
}
