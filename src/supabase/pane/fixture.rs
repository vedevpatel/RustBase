//! Native-window check for the Supabase section, against a local mock of the
//! Management API and an in-memory keychain. It reaches no hosted project and
//! writes nothing to the OS keychain.
use std::time::{Duration, Instant};

use gpui_kit::*;

use super::dialogs;
use super::{Credential, Mode, SupabasePane, TokenState};
use crate::app::RustBase;
use crate::postgres::{Endpoint, PostgresPane};
use crate::supabase::cache::Problem;
use crate::supabase::credentials::TokenVault;
use crate::supabase::keychain::AppSecrets;
use crate::supabase::management::Discovery;
use crate::supabase::mock::{MockApi, Reply};
use crate::supabase::store::Profile;
use crate::supabase::token::AccessToken;
use crate::supabase::workspace::Link;

const AAA: &str = "aaaaaaaaaaaaaaaaaaaa";
const BBB: &str = "bbbbbbbbbbbbbbbbbbbb";
const CCC: &str = "cccccccccccccccccccc";

fn organizations() -> Reply {
    Reply::json(
        r#"[{"id":"o1","slug":"acme","name":"Acme"},{"id":"o2","slug":"hobby","name":"Hobby"}]"#,
    )
}

fn projects(entries: &[(&str, &str)]) -> Reply {
    let items: Vec<String> = entries
        .iter()
        .map(|(reference, name)| {
            format!(
                r#"{{"ref":"{reference}","name":"{name}","cloud_provider":"AWS","region":"us-east-1","is_branch":false,"status":"ACTIVE_HEALTHY","inserted_at":"2025-01-01T00:00:00Z","databases":[]}}"#
            )
        })
        .collect();
    Reply::json(&format!(
        r#"{{"projects":[{}],"pagination":{{"count":{},"limit":100,"offset":0}}}}"#,
        items.join(","),
        entries.len()
    ))
}

fn detail(reference: &str, name: &str, org: &str) -> Reply {
    Reply::json(&format!(
        r#"{{"ref":"{reference}","name":"{name}","organization_slug":"{org}","status":"ACTIVE_HEALTHY","database":{{"host":"localhost","version":"17.6.1"}}}}"#
    ))
}

/// Starts the mock API. Keep the value alive for the length of the run.
pub fn start_mock() -> Result<MockApi, String> {
    let runtime = crate::postgres::runtime()?;
    Ok(runtime.block_on(MockApi::start(vec![
        ("/v1/organizations", organizations()),
        (
            "/v1/organizations/acme/projects",
            projects(&[(AAA, "Billing"), (BBB, "Analytics")]),
        ),
        (
            "/v1/organizations/hobby/projects",
            projects(&[(CCC, "Blog")]),
        ),
        (
            &format!("/v1/projects/{AAA}"),
            detail(AAA, "Billing", "acme"),
        ),
        (
            &format!("/v1/projects/{BBB}"),
            detail(BBB, "Analytics", "acme"),
        ),
        (&format!("/v1/projects/{CCC}"), detail(CCC, "Blog", "hobby")),
    ])))
}

pub fn run_fixture(
    pane: WeakEntity<SupabasePane>,
    app: WeakEntity<RustBase>,
    api: MockApi,
    window: AnyWindowHandle,
    cx: &mut App,
) {
    let fixture = Fixture {
        pane,
        app,
        api,
        window,
    };
    cx.spawn(async move |cx| {
        match fixture.run(cx).await {
            Ok(()) => eprintln!(
                "supabase fixture: sign-in, discovery, offline, rejected token, add, failed and retried removal, removal during a refresh, keychain checks, token reads"
            ),
            Err(error) => {
                eprintln!("supabase fixture failed: {error}");
                std::process::exit(1);
            }
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

struct Fixture {
    pane: WeakEntity<SupabasePane>,
    app: WeakEntity<RustBase>,
    api: MockApi,
    window: AnyWindowHandle,
}

impl Fixture {
    fn update<T>(
        &self,
        cx: &mut AsyncApp,
        update: impl FnOnce(&mut SupabasePane, &mut Window, &mut Context<SupabasePane>) -> T,
    ) -> Result<T, String> {
        cx.update_window(self.window, |_, window, cx| {
            self.pane.update(cx, |pane, cx| update(pane, window, cx))
        })
        .and_then(|result| result)
        .map_err(|_| "The Supabase fixture window closed.".into())
    }

    fn app<T>(
        &self,
        cx: &mut AsyncApp,
        update: impl FnOnce(&mut RustBase, &mut Window, &mut Context<RustBase>) -> T,
    ) -> Result<T, String> {
        cx.update_window(self.window, |_, window, cx| {
            self.app.update(cx, |app, cx| update(app, window, cx))
        })
        .and_then(|result| result)
        .map_err(|_| "The app window closed.".into())
    }

    async fn wait_for<T>(
        &self,
        cx: &mut AsyncApp,
        label: &str,
        ready: impl Fn(&SupabasePane, &App) -> Option<T>,
    ) -> Result<T, String> {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(20) {
            if let Some(value) = self.update(cx, |pane, _, cx| ready(pane, cx))? {
                return Ok(value);
            }
            cx.background_executor()
                .timer(Duration::from_millis(5))
                .await;
        }
        Err(format!("Timed out waiting for {label}."))
    }

    async fn submit(&self, cx: &mut AsyncApp, token: &str) -> Result<(), String> {
        self.update(cx, |pane, window, cx| {
            pane.token_input
                .update(cx, |input, cx| input.set_value(token, window, cx));
            pane.submit_token(window, cx);
        })?;
        self.wait_for(cx, "the token check to finish", |pane, _| {
            (pane.signing_in.is_none() && pane.persisting.is_none()).then_some(())
        })
        .await
    }

    /// Enters a token through the dialog, as a person does, and presses
    /// Connect. Opens the dialog first if it is not up.
    fn submit_in_dialog(&self, cx: &mut AsyncApp, token: &str) -> Result<(), String> {
        self.update(cx, |pane, window, cx| {
            if !pane.dialog_open() {
                pane.sign_in(None, window, cx);
            }
            pane.token_input
                .update(cx, |input, cx| input.set_value(token, window, cx));
            pane.submit_token(window, cx);
        })
    }

    /// Cancellation while a token is being checked, and while the account and
    /// token are being written. The first stops cleanly; the second waits.
    async fn sign_in_cancellation(&self, cx: &mut AsyncApp) -> Result<(), String> {
        let token = format!("sbp_{}", "e5".repeat(20));
        self.api.set("/v1/organizations", organizations());

        // Cancelled during discovery: nothing is added, even when the reply
        // arrives afterwards. The typed token does not survive the dismissal.
        self.api.set(
            "/v1/organizations",
            organizations().delayed(Duration::from_millis(700)),
        );
        self.submit_in_dialog(cx, &token)?;
        self.wait_for(cx, "the check to start", |pane, _| {
            pane.signing_in.is_some().then_some(())
        })
        .await?;
        let before = self.update(cx, |pane, _, _| pane.token_input.entity_id())?;
        self.press(cx, "escape")?;
        self.settle(cx).await;
        let (open, busy, field) = self.update(cx, |pane, _, cx| {
            (
                pane.dialog_open(),
                pane.signing_in.is_some() || pane.persisting.is_some(),
                (
                    pane.token_input.entity_id(),
                    pane.token_input.read(cx).value().to_string(),
                ),
            )
        })?;
        if open || busy {
            return Err("Escape must cancel a check in flight and close the dialog.".into());
        }
        if field.0 == before || !field.1.is_empty() {
            return Err("Dismissing the dialog must recreate an empty token field.".into());
        }
        cx.background_executor()
            .timer(Duration::from_millis(900))
            .await;
        if self.accounts(cx)? != 0 || !self.update(cx, |pane, _, _| memory_keys(pane).is_empty())? {
            return Err("A check cancelled during discovery still added an account.".into());
        }
        self.api.set("/v1/organizations", organizations());

        // A keychain that is slow and then refuses: dismissing waits for it,
        // and the account that was being added is taken back out.
        set_hold(self, cx, true)?;
        self.submit_in_dialog(cx, &token)?;
        self.wait_for(cx, "the token to be written", |pane, _| {
            pane.persisting.is_some().then_some(())
        })
        .await?;
        self.refuse_dismissal(cx).await?;
        set_unavailable(self, cx, true)?;
        set_hold(self, cx, false)?;
        self.wait_for(cx, "the write to fail", |pane, _| {
            pane.persisting.is_none().then_some(())
        })
        .await?;
        set_unavailable(self, cx, false)?;
        let error = self.error(cx)?.ok_or("A refused write showed no error.")?;
        if !error.contains("not saved")
            || self.accounts(cx)? != 0
            || !self.update(cx, |pane, _, _| memory_keys(pane).is_empty())?
            || !self.dialog_open(cx)?
        {
            return Err(format!(
                "A refused write left an account or closed the dialog: {error}"
            ));
        }
        self.press(cx, "escape")?;
        self.settle(cx).await;
        if self.dialog_open(cx)? {
            return Err("Escape must close the dialog once nothing is being written.".into());
        }

        // A keychain that is slow and then accepts: the dialog waits, then
        // closes on the finished account, which has its token.
        set_hold(self, cx, true)?;
        self.submit_in_dialog(cx, &token)?;
        self.wait_for(cx, "the token to be written", |pane, _| {
            pane.persisting.is_some().then_some(())
        })
        .await?;
        self.refuse_dismissal(cx).await?;
        self.snap(cx, "14-token-saving").await?;
        set_hold(self, cx, false)?;
        self.wait_for(cx, "the account to finish", |pane, _| {
            pane.persisting.is_none().then_some(())
        })
        .await?;
        self.settle(cx).await;
        let keys = self.update(cx, |pane, _, _| memory_keys(pane).len())?;
        if self.accounts(cx)? != 1 || keys != 1 || self.dialog_open(cx)? {
            return Err(format!(
                "A delayed write must end with one account and its token and a closed dialog: \
                 accounts {}, tokens {keys}",
                self.accounts(cx)?
            ));
        }
        // The steps after this one sign in themselves.
        self.remove_selected(cx)?;
        self.wait_for(cx, "the account to be removed", |pane, cx| {
            (pane.removing.is_none() && pane.workspace.read(cx).accounts().is_empty()).then_some(())
        })
        .await?;
        self.settle(cx).await;
        Ok(())
    }

    /// While the account and token are being written, neither Escape nor
    /// Cancel may close the dialog or stop the write.
    async fn refuse_dismissal(&self, cx: &mut AsyncApp) -> Result<(), String> {
        let (accounts, keys) = (
            self.accounts(cx)?,
            self.update(cx, |pane, _, _| memory_keys(pane).len())?,
        );
        if accounts != 1 || keys != 0 {
            return Err(format!(
                "While writing, expected the account and no token yet: {accounts}, {keys}."
            ));
        }
        self.press(cx, "escape")?;
        self.settle(cx).await;
        let refused = self.update(cx, |pane, window, cx| {
            !pane.cancel_sign_in(window, cx) && pane.persisting.is_some() && pane.dialog_open()
        })?;
        if !refused || !self.dialog_open(cx)? {
            return Err("Dismissing the dialog stopped a write in flight.".into());
        }
        Ok(())
    }

    /// Saves screenshots of this window (and only this window) at both sizes,
    /// when `RUSTBASE_GALLERY_DIR` is set. Otherwise does nothing.
    async fn snap(&self, cx: &mut AsyncApp, name: &str) -> Result<(), String> {
        let Ok(dir) = std::env::var("RUSTBASE_GALLERY_DIR") else {
            return Ok(());
        };
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        for (width, height, tag) in [(1280., 800., "1280"), (900., 600., "900")] {
            cx.update_window(self.window, |_, window, _| {
                window.resize(size(px(width), px(height)));
            })
            .map_err(|_| "The window closed.".to_string())?;
            for _ in 0..4 {
                cx.update_window(self.window, |_, window, _| window.refresh())
                    .map_err(|_| "The window closed.".to_string())?;
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
            }
            crate::app::capture_window(&dir.join(format!("{tag}-{name}.png")))?;
        }
        cx.update_window(self.window, |_, window, _| {
            window.resize(size(px(1280.), px(800.)));
        })
        .map_err(|_| "The window closed.".to_string())
    }

    fn dialog_open(&self, cx: &mut AsyncApp) -> Result<bool, String> {
        cx.update_window(self.window, |_, window, cx| {
            crate::dialog::is_open(window, cx)
        })
        .map_err(|_| "The window closed.".to_string())
    }

    fn press(&self, cx: &mut AsyncApp, key: &'static str) -> Result<(), String> {
        let keystroke = Keystroke::parse(key).map_err(|e| e.to_string())?;
        cx.update_window(self.window, |_, window, cx| {
            window.dispatch_keystroke(keystroke, cx);
        })
        .map_err(|_| "The window closed.".to_string())
    }

    async fn settle(&self, cx: &mut AsyncApp) {
        cx.background_executor()
            .timer(Duration::from_millis(250))
            .await;
    }

    /// The account dialogs while the saved token is being rejected by the
    /// server: what each says, that asking never deletes, and that backing
    /// out leaves everything as it was.
    async fn dialogs_while_expired(&self, cx: &mut AsyncApp) -> Result<(), String> {
        // The screenshot is of the project list, whatever was showing before.
        self.update(cx, |_, _, cx| cx.emit(super::SupabaseEvent::ShowProjects))?;
        self.settle(cx).await;
        self.snap(cx, "09-expired-token").await?;
        // The account list says what is wrong, with no request of its own.
        let requests = self.api.requests().len();
        self.update(cx, |pane, window, cx| pane.open_accounts(window, cx))?;
        self.settle(cx).await;
        if !self.dialog_open(cx)? {
            return Err("The accounts dialog did not open.".into());
        }
        let standing = self.update(cx, |pane, _, cx| {
            let id = pane.account.clone().unwrap();
            (
                pane.credential(&id),
                dialogs::standing(&pane.cache(cx).view::<Discovery>(&id)),
            )
        })?;
        if standing.0 != Credential::Present
            || !standing
                .1
                .as_ref()
                .is_some_and(|(text, bad)| *bad && text.contains("rejected"))
        {
            return Err(format!(
                "The account list misreported an expired token: {standing:?}"
            ));
        }
        self.snap(cx, "10-accounts").await?;
        self.settle(cx).await;
        if self.api.requests().len() != requests {
            return Err("Opening the account list made a network request.".into());
        }

        // Asking to remove deletes nothing; Cancel is where focus starts, so
        // Enter backs out and brings the list back.
        let id = self.update(cx, |pane, _, _| pane.account.clone().unwrap())?;
        self.update(cx, |pane, window, cx| pane.request_remove(id, window, cx))?;
        self.settle(cx).await;
        self.snap(cx, "11-remove-confirmation").await?;
        self.press(cx, "enter")?;
        self.settle(cx).await;
        let after = self.update(cx, |pane, _, cx| {
            (
                pane.workspace.read(cx).accounts().len(),
                memory_keys(pane).len(),
                pane.remove_target.is_some(),
                pane.removing.is_some(),
                pane.dialog_open(),
            )
        })?;
        if after != (1, 1, false, false, true) {
            return Err(format!(
                "Enter on the removal dialog did not back out: {after:?}"
            ));
        }
        self.press(cx, "escape")?;
        self.settle(cx).await;
        if self.dialog_open(cx)? {
            return Err("Escape did not close the accounts dialog.".into());
        }

        // The token dialog: nothing is added by dismissing it.
        self.update(cx, |pane, window, cx| pane.sign_in(None, window, cx))?;
        self.settle(cx).await;
        self.snap(cx, "12-connect-supabase").await?;
        self.press(cx, "escape")?;
        self.settle(cx).await;
        let (open, accounts) = (self.dialog_open(cx)?, self.accounts(cx)?);
        if open || accounts != 1 || self.update(cx, |pane, _, _| pane.signing_in.is_some())? {
            return Err("Dismissing the token dialog changed something.".into());
        }
        Ok(())
    }

    /// Removes the open account the way a person does: ask, then confirm.
    /// Nothing is deleted until the confirmation, which this checks.
    fn remove_selected(&self, cx: &mut AsyncApp) -> Result<(), String> {
        let before = self.update(cx, |pane, window, cx| {
            let id = pane.account.clone().expect("an account is open");
            pane.request_remove(id, window, cx);
            (
                pane.workspace.read(cx).accounts().len(),
                memory_keys(pane).len(),
                pane.removing.is_some(),
                pane.dialog_open(),
            )
        })?;
        if before.2 || !before.3 {
            return Err(format!("Asking to remove started a removal: {before:?}"));
        }
        self.update(cx, |pane, window, cx| pane.remove_account(window, cx))
    }

    fn error(&self, cx: &mut AsyncApp) -> Result<Option<String>, String> {
        self.update(cx, |pane, _, _| pane.signin_error.clone())
    }

    fn accounts(&self, cx: &mut AsyncApp) -> Result<usize, String> {
        self.update(cx, |pane, _, cx| pane.workspace.read(cx).accounts().len())
    }

    fn view(&self, cx: &mut AsyncApp) -> Result<Option<(usize, Option<Problem>)>, String> {
        self.update(cx, |pane, _, cx| {
            let id = pane.account.clone()?;
            let view = pane.cache(cx).view::<Discovery>(&id);
            Some((
                view.value.map_or(0, |value| value.projects.len()),
                view.problem,
            ))
        })
    }

    async fn run(&self, cx: &mut AsyncApp) -> Result<(), String> {
        cx.background_executor()
            .timer(Duration::from_millis(200))
            .await;
        let good = format!("sbp_{}", "c3".repeat(20));

        // A new install starts at sign-in.
        if !self.update(cx, |pane, _, _| matches!(pane.mode, Mode::SignIn))? {
            return Err("A fresh install did not start at sign-in.".into());
        }

        // A malformed token is refused before any request.
        self.submit(cx, "has a space").await?;
        let error = self.error(cx)?.ok_or("A malformed token was accepted.")?;
        if !error.contains("spaces") || !self.api.requests().is_empty() {
            return Err(format!("A malformed token reached the network: {error}"));
        }

        // Rejected and under-scoped tokens leave no account behind.
        self.api.set("/v1/organizations", Reply::status(401));
        self.submit(cx, &good).await?;
        let error = self.error(cx)?.ok_or("A rejected token was accepted.")?;
        if !error.contains("rejected") || self.accounts(cx)? != 0 {
            return Err(format!("A rejected token was handled wrongly: {error}"));
        }
        self.api.set("/v1/organizations", Reply::status(403));
        self.submit(cx, &good).await?;
        let error = self
            .error(cx)?
            .ok_or("An under-scoped token was accepted.")?;
        if !error.contains("read access") || self.accounts(cx)? != 0 {
            return Err(format!(
                "An under-scoped token was handled wrongly: {error}"
            ));
        }
        if !self.update(cx, |pane, _, _| memory_keys(pane).is_empty())? {
            return Err("A failed sign-in stored a token.".into());
        }

        // Dismissing sign-in is safe while a token is checked, and waits while
        // the account and token are written.
        self.sign_in_cancellation(cx).await?;

        // A good token creates the account and shows the list.
        self.api.set("/v1/organizations", organizations());
        self.submit(cx, &good).await?;
        if let Some(error) = self.error(cx)? {
            return Err(format!("A good token failed: {error}"));
        }
        self.wait_for(cx, "the project list", |pane, cx| {
            let id = pane.account.clone()?;
            let projects = pane.cache(cx).view::<Discovery>(&id).value?.projects.len();
            (projects == 3 && matches!(pane.mode, Mode::Browse)).then_some(())
        })
        .await?;
        self.snap(cx, "08-project-discovery").await?;
        let sent = self
            .api
            .requests()
            .iter()
            .any(|request| request.header("authorization") == Some(&format!("Bearer {good}")));
        if !sent || self.accounts(cx)? != 1 {
            return Err(
                "The token was not sent as a bearer token, or no account was saved.".into(),
            );
        }
        let stored = self.update(cx, |pane, _, _| memory_keys(pane).len())?;
        if stored != 1 {
            return Err(format!("Expected one stored token, found {stored}."));
        }
        let label = self.update(cx, |pane, _, cx| pane.account(cx).map(|a| a.label))?;
        if label.as_deref() != Some("Acme +1") {
            return Err(format!("Unexpected account label {label:?}."));
        }

        // Search narrows by name and organization.
        let shown = self.update(cx, |pane, window, cx| {
            pane.search
                .update(cx, |input, cx| input.set_value("blog", window, cx));
            let id = pane.account.clone().unwrap();
            let discovery = pane.cache(cx).view::<Discovery>(&id).value.unwrap();
            crate::supabase::accounts::groups(&discovery, "blog", &Default::default())
                .iter()
                .map(|group| group.rows.len())
                .sum::<usize>()
        })?;
        if shown != 1 {
            return Err(format!("Search for \"blog\" matched {shown} projects."));
        }

        // Adding a project looks up its address and saves a profile.
        let target = self.update(cx, |pane, window, cx| {
            let id = pane.account.clone().unwrap();
            let discovery = pane.cache(cx).view::<Discovery>(&id).value.unwrap();
            let project = discovery
                .projects
                .iter()
                .find(|project| project.project_ref == CCC)
                .cloned()
                .unwrap();
            pane.open_add(project, window, cx);
        });
        target?;
        self.wait_for(cx, "the database address", |pane, cx| {
            let add = pane.add.as_ref()?;
            (add.loading.is_none() && add.host.read(cx).value() == "localhost").then_some(())
        })
        .await?;
        // Dismissing the add dialog drops what was typed, the password
        // included, and the next one starts from a new field.
        let typed = self.update(cx, |pane, window, cx| {
            let add = pane.add.as_ref().unwrap();
            add.password
                .update(cx, |input, cx| input.set_value("pw-typed", window, cx));
            add.password.entity_id()
        })?;
        self.press(cx, "escape")?;
        self.settle(cx).await;
        if self.update(cx, |pane, _, _| pane.add.is_some())? || self.dialog_open(cx)? {
            return Err("Escape must close the add dialog and drop its form.".into());
        }
        self.update(cx, |pane, window, cx| {
            let id = pane.account.clone().unwrap();
            let discovery = pane.cache(cx).view::<Discovery>(&id).value.unwrap();
            let project = discovery
                .projects
                .iter()
                .find(|project| project.project_ref == CCC)
                .cloned()
                .unwrap();
            pane.open_add(project, window, cx);
        })?;
        self.wait_for(cx, "the database address", |pane, cx| {
            let add = pane.add.as_ref()?;
            (add.loading.is_none() && add.host.read(cx).value() == "localhost").then_some(())
        })
        .await?;
        let (fresh, text) = self.update(cx, |pane, _, cx| {
            let add = pane.add.as_ref().unwrap();
            (
                add.password.entity_id(),
                add.password.read(cx).value().to_string(),
            )
        })?;
        if fresh == typed || !text.is_empty() {
            return Err("A reopened add dialog must have a new, empty password field.".into());
        }
        // For taking screenshots: keep the window as it is for a while.
        if let Some(seconds) = std::env::var("RUSTBASE_FIXTURE_HOLD")
            .ok()
            .and_then(|value| value.parse().ok())
        {
            self.update(cx, |pane, window, cx| {
                pane.search
                    .update(cx, |input, cx| input.set_value("", window, cx));
                cx.notify();
            })?;
            cx.background_executor()
                .timer(Duration::from_secs(seconds))
                .await;
        }
        self.update(cx, |pane, window, cx| {
            let add = pane.add.as_ref().unwrap();
            add.password
                .update(cx, |input, cx| input.set_value("", window, cx));
            pane.save_add(window, cx);
        })?;
        self.wait_for(cx, "the saved connection", |pane, cx| {
            let workspace = pane.workspace.read(cx);
            let profile = workspace.profiles().first()?;
            (workspace.profiles().len() == 1
                && profile.project_ref.as_deref() == Some(CCC)
                && profile.account_id == pane.account
                && profile.host == "localhost"
                && pane.add.is_none())
            .then_some(())
        })
        .await?;

        // Offline: the list stays, with the reason. Back online: it clears.
        self.update(cx, |pane, _, cx| {
            pane.api_base = "http://127.0.0.1:9".into();
            pane.refresh(true, cx);
        })?;
        self.wait_for(cx, "the offline state", |pane, cx| {
            let id = pane.account.clone()?;
            let view = pane.cache(cx).view::<Discovery>(&id);
            (view.problem == Some(Problem::Offline) && view.value.is_some()).then_some(())
        })
        .await?;
        let base = self.api.base();
        self.update(cx, |pane, _, cx| {
            pane.api_base = base;
            pane.refresh(true, cx);
        })?;
        self.wait_for(cx, "reconnecting", |pane, cx| {
            let id = pane.account.clone()?;
            (pane.cache(cx).view::<Discovery>(&id).problem.is_none()).then_some(())
        })
        .await?;
        if self.view(cx)?.map(|(count, _)| count) != Some(3) {
            return Err("The list changed across an offline period.".into());
        }

        // A revoked token keeps the list and asks for a new one.
        self.api.set("/v1/organizations", Reply::status(401));
        self.update(cx, |pane, _, cx| pane.refresh(true, cx))?;
        self.wait_for(cx, "the rejected-token state", |pane, cx| {
            let id = pane.account.clone()?;
            let view = pane.cache(cx).view::<Discovery>(&id);
            (view.problem == Some(Problem::NeedsToken) && view.value.is_some()).then_some(())
        })
        .await?;
        self.dialogs_while_expired(cx).await?;
        self.api.set("/v1/organizations", organizations());
        let renewed = format!("sbp_{}", "d4".repeat(20));
        // The replacement goes through the dialog, for the open account.
        self.update(cx, |pane, window, cx| {
            let id = pane.account.clone();
            pane.sign_in(id, window, cx);
        })?;
        self.submit(cx, &renewed).await?;
        self.wait_for(cx, "the renewed token", |pane, cx| {
            let id = pane.account.clone()?;
            (pane.cache(cx).view::<Discovery>(&id).problem.is_none()
                && pane.token_state() == TokenState::Ready)
                .then_some(())
        })
        .await?;
        if self.accounts(cx)? != 1 {
            return Err("Replacing a token created another account.".into());
        }
        let saved = self.update(cx, |pane, _, _| {
            let id = pane.account.clone().unwrap();
            let secrets = pane.secrets.clone();
            (id, secrets)
        })?;
        let (id, secrets) = saved;
        let token = TokenVault::new(secrets)
            .load(&id)
            .await
            .map_err(|error| error.to_string())?
            .ok_or("The renewed token was not stored.")?;
        if token.expose() != renewed {
            return Err("The stored token is not the renewed one.".into());
        }

        // A keychain that refuses to delete the token keeps the account, says
        // why, and removing again retries.
        set_fail_delete(self, cx, true)?;
        self.remove_selected(cx)?;
        let notice = self
            .wait_for(cx, "the keychain failure notice", |pane, _| {
                pane.removing
                    .is_none()
                    .then(|| pane.remove_error.clone())
                    .flatten()
            })
            .await?;
        self.snap(cx, "13-removal-keychain-failure").await?;
        let kept = self.update(cx, |pane, _, cx| {
            (
                pane.workspace.read(cx).accounts().len(),
                memory_keys(pane).len(),
                pane.account.is_some(),
                matches!(pane.mode, Mode::Browse),
            )
        })?;
        if !notice.contains("not removed") || kept != (1, 1, true, true) {
            return Err(format!(
                "A failed token deletion was handled wrongly: {notice:?} {kept:?}"
            ));
        }
        set_fail_delete(self, cx, false)?;
        self.remove_selected(cx)?;
        self.wait_for(cx, "the account to be removed", |pane, cx| {
            let workspace = pane.workspace.read(cx);
            (workspace.accounts().is_empty()
                && workspace.profiles().is_empty()
                && memory_keys(pane).is_empty()
                && pane.notice.is_none()
                && matches!(pane.mode, Mode::SignIn))
            .then_some(())
        })
        .await?;

        // Removing an account while its request is still pending leaves
        // nothing behind once the answer would have arrived.
        self.submit(cx, &good).await?;
        self.wait_for(cx, "the second account's list", |pane, cx| {
            let id = pane.account.clone()?;
            (pane.cache(cx).view::<Discovery>(&id).value.is_some()).then_some(())
        })
        .await?;
        let id = self.update(cx, |pane, _, _| pane.account.clone().unwrap())?;
        self.api.set(
            "/v1/organizations",
            organizations().delayed(Duration::from_millis(800)),
        );
        self.update(cx, |pane, _, cx| pane.refresh(true, cx))?;
        self.wait_for(cx, "the pending refresh", |pane, _| {
            pane.refreshing.is_some().then_some(())
        })
        .await?;
        self.remove_selected(cx)?;
        self.wait_for(cx, "the removal during a refresh", |pane, cx| {
            let workspace = pane.workspace.read(cx);
            (workspace.accounts().is_empty()
                && memory_keys(pane).is_empty()
                && matches!(pane.mode, Mode::SignIn))
            .then_some(())
        })
        .await?;
        // Well past the delayed reply.
        cx.background_executor()
            .timer(Duration::from_millis(1200))
            .await;
        let left = self.update(cx, |pane, _, cx| {
            (
                pane.workspace.read(cx).accounts().len(),
                pane.workspace.read(cx).profiles().len(),
                memory_keys(pane).len(),
                pane.tokens.len(),
                pane.refreshing.is_some(),
                pane.cache(cx).view::<Discovery>(&id).value.is_some(),
            )
        })?;
        if left != (0, 0, 0, 0, false, false) {
            return Err(format!(
                "A pending refresh left state behind after removal: {left:?}"
            ));
        }
        self.account_removal_closes_its_projects(cx, &good).await?;
        self.credential_checks(cx).await?;
        self.token_reads(cx).await?;
        Ok(())
    }

    /// Reading an account's token from the keychain when it is selected,
    /// while the read is slow. A read that started before a replacement
    /// cannot bring the old token back, an account is read at most once at a
    /// time however it is asked for, removal drops its read, and a failed
    /// replacement keeps the token that was there. Every case runs, and all
    /// failures are reported together.
    async fn token_reads(&self, cx: &mut AsyncApp) -> Result<(), String> {
        self.api.set("/v1/organizations", organizations());
        let mut failures = Vec::new();
        for (case, result) in [
            ("replacement", self.read_then_replace(cx).await),
            ("switching", self.read_while_switching(cx).await),
            ("removal", self.read_then_remove(cx).await),
            ("dialog", self.read_then_open_accounts(cx).await),
            (
                "failed replacement",
                self.read_then_fail_replacement(cx).await,
            ),
        ] {
            if let Err(error) = result {
                failures.push(format!("{case}: {error}"));
            }
            // A failed case may leave the keychain slow.
            set_hold_read(self, cx, false)?;
            set_hold(self, cx, false)?;
            set_unavailable(self, cx, false)?;
            self.drain_reads(cx).await?;
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join(" | "))
        }
    }

    fn old_token() -> AccessToken {
        AccessToken::parse(&format!("sbp_{}", "e8".repeat(20))).unwrap()
    }

    fn select(&self, cx: &mut AsyncApp, id: &str) -> Result<(), String> {
        self.update(cx, |pane, _, cx| pane.select_account(id.to_owned(), cx))
    }

    fn reads(&self, cx: &mut AsyncApp, id: &str) -> Result<usize, String> {
        self.update(cx, |pane, _, _| match &*pane.secrets {
            AppSecrets::Memory(memory) => memory.token_reads(id),
            AppSecrets::Os(_) => 0,
        })
    }

    /// Waits until no keychain read is running, then a little longer for
    /// anything a late answer would trigger.
    async fn drain_reads(&self, cx: &mut AsyncApp) -> Result<(), String> {
        self.wait_for(cx, "the keychain reads to finish", |pane, _| {
            (pane.token_state() != TokenState::Loading && pane.checks.len() == 0).then_some(())
        })
        .await?;
        self.settle(cx).await;
        Ok(())
    }

    fn token_of(&self, cx: &mut AsyncApp, id: &str) -> Result<Option<String>, String> {
        self.update(cx, |pane, _, _| {
            pane.tokens.get(id).map(|token| token.expose().to_owned())
        })
    }

    /// Selected while its read is slow, then its token is replaced.
    async fn read_then_replace(&self, cx: &mut AsyncApp) -> Result<(), String> {
        let id = self
            .saved_account(cx, "Replaced", &Self::old_token())
            .await?;
        let renewed = format!("sbp_{}", "b9".repeat(20));
        set_hold_read(self, cx, true)?;
        self.select(cx, &id)?;
        self.settle(cx).await;
        if self.update(cx, |pane, _, _| pane.token_state())? != TokenState::Loading {
            return Err("selecting the account did not start a keychain read".into());
        }
        self.update(cx, |pane, window, cx| {
            pane.sign_in(Some(id.clone()), window, cx)
        })?;
        self.submit(cx, &renewed).await?;
        if let Some(error) = self.error(cx)? {
            return Err(format!("the replacement failed: {error}"));
        }
        let requests = self.api.requests().len();
        set_hold_read(self, cx, false)?;
        self.drain_reads(cx).await?;
        let token = self.token_of(cx, &id)?;
        let requests = self.api.requests().len() - requests;
        self.remove_now(cx, &id).await?;
        if token.as_deref() != Some(renewed.as_str()) {
            return Err(
                "a read that started before the replacement brought back the old token".into(),
            );
        }
        if requests != 0 {
            return Err(format!("a stale read triggered {requests} request(s)"));
        }
        Ok(())
    }

    /// Two accounts selected back and forth while their reads are slow.
    async fn read_while_switching(&self, cx: &mut AsyncApp) -> Result<(), String> {
        let first = self.saved_account(cx, "First", &Self::old_token()).await?;
        let second = self.saved_account(cx, "Second", &Self::old_token()).await?;
        set_hold_read(self, cx, true)?;
        for id in [&first, &second, &first] {
            self.select(cx, id)?;
            self.settle(cx).await;
        }
        let reads = (self.reads(cx, &first)?, self.reads(cx, &second)?);
        set_hold_read(self, cx, false)?;
        self.drain_reads(cx).await?;
        let state = self.update(cx, |pane, _, _| {
            (
                pane.account.as_deref() == Some(first.as_str()),
                pane.token_state() == TokenState::Ready,
            )
        })?;
        let token = self.token_of(cx, &first)?;
        self.remove_now(cx, &first).await?;
        self.remove_now(cx, &second).await?;
        if reads != (1, 1) {
            return Err(format!(
                "each account must be read once while its read runs: {reads:?}"
            ));
        }
        if state != (true, true) || token.as_deref() != Some(Self::old_token().expose()) {
            return Err(format!(
                "the account selected last did not get its token: {state:?}"
            ));
        }
        Ok(())
    }

    /// Selected while its read is slow, then removed.
    async fn read_then_remove(&self, cx: &mut AsyncApp) -> Result<(), String> {
        let id = self.saved_account(cx, "Gone", &Self::old_token()).await?;
        set_hold_read(self, cx, true)?;
        self.select(cx, &id)?;
        self.settle(cx).await;
        self.remove_now(cx, &id).await?;
        set_hold_read(self, cx, false)?;
        self.drain_reads(cx).await?;
        let left = self.update(cx, |pane, _, _| {
            (
                pane.tokens.contains_key(&id),
                pane.credentials.contains_key(&id),
                pane.account.as_deref() == Some(id.as_str()),
            )
        })?;
        if left != (false, false, false) {
            return Err(format!(
                "a removed account's read left state behind: {left:?}"
            ));
        }
        Ok(())
    }

    /// Selected while its read is slow, then the account list opens.
    async fn read_then_open_accounts(&self, cx: &mut AsyncApp) -> Result<(), String> {
        let id = self.saved_account(cx, "Listed", &Self::old_token()).await?;
        set_hold_read(self, cx, true)?;
        self.select(cx, &id)?;
        self.settle(cx).await;
        self.update(cx, |pane, window, cx| pane.open_accounts(window, cx))?;
        self.settle(cx).await;
        self.press(cx, "escape")?;
        self.settle(cx).await;
        let reads = self.reads(cx, &id)?;
        set_hold_read(self, cx, false)?;
        self.drain_reads(cx).await?;
        let state = (
            self.token_of(cx, &id)?,
            self.update(cx, |pane, _, _| pane.credential(&id))?,
        );
        self.remove_now(cx, &id).await?;
        if reads != 1 {
            return Err(format!(
                "the account list read a token that was already being read: {reads} reads"
            ));
        }
        if state.0.as_deref() != Some(Self::old_token().expose()) || state.1 != Credential::Present
        {
            return Err(format!("the token did not load: {:?}", state.1));
        }
        Ok(())
    }

    /// A replacement the keychain refuses, first while the account's read is
    /// slow and then once its token is loaded. The saved token stays.
    async fn read_then_fail_replacement(&self, cx: &mut AsyncApp) -> Result<(), String> {
        let id = self.saved_account(cx, "Kept", &Self::old_token()).await?;
        set_hold_read(self, cx, true)?;
        self.select(cx, &id)?;
        self.settle(cx).await;
        let pending = self.refused_replacement(cx, &id).await;
        set_hold_read(self, cx, false)?;
        self.drain_reads(cx).await?;
        let while_reading = self.token_of(cx, &id)?;
        let loaded = self.refused_replacement(cx, &id).await;
        let after_loaded = self.token_of(cx, &id)?;
        self.remove_now(cx, &id).await?;
        pending?;
        loaded?;
        let old = Some(Self::old_token().expose().to_owned());
        if while_reading != old || after_loaded != old {
            return Err(format!(
                "a refused replacement lost the saved token: {:?}, {:?}",
                while_reading.is_some(),
                after_loaded.is_some()
            ));
        }
        Ok(())
    }

    /// Replaces the token through the dialog, with a keychain that refuses
    /// the write, and closes the dialog afterwards.
    async fn refused_replacement(&self, cx: &mut AsyncApp, id: &str) -> Result<(), String> {
        let replacement = format!("sbp_{}", "c0".repeat(20));
        set_hold(self, cx, true)?;
        self.update(cx, |pane, window, cx| {
            pane.sign_in(Some(id.to_owned()), window, cx)
        })?;
        self.submit_in_dialog(cx, &replacement)?;
        self.wait_for(cx, "the replacement to be written", |pane, _| {
            pane.persisting.is_some().then_some(())
        })
        .await?;
        set_unavailable(self, cx, true)?;
        set_hold(self, cx, false)?;
        self.wait_for(cx, "the write to fail", |pane, _| {
            pane.persisting.is_none().then_some(())
        })
        .await?;
        set_unavailable(self, cx, false)?;
        let error = self.error(cx)?;
        self.press(cx, "escape")?;
        self.settle(cx).await;
        if error.is_none() {
            return Err("a refused replacement reported no error".into());
        }
        Ok(())
    }

    /// The accounts dialog asks the keychain about every account whose token
    /// is not loaded. Reopening it never stacks a second check for an
    /// account, removing one account stops only its check, a check that
    /// started before a token was replaced cannot put the old token back, and
    /// a check that answers lets go of its handle.
    async fn credential_checks(&self, cx: &mut AsyncApp) -> Result<(), String> {
        self.api.set("/v1/organizations", organizations());
        let old = AccessToken::parse(&format!("sbp_{}", "f6".repeat(20))).unwrap();
        let renewed = format!("sbp_{}", "a7".repeat(20));

        // Two accounts whose tokens are saved but not loaded, as after a restart.
        let checked = self.saved_account(cx, "Checked", &old).await?;
        let removed = self.saved_account(cx, "Removed", &old).await?;

        // Slow keychain reads: open and close the account list three times.
        set_hold_read(self, cx, true)?;
        for _ in 0..3 {
            self.update(cx, |pane, window, cx| pane.open_accounts(window, cx))?;
            self.settle(cx).await;
            if !self.dialog_open(cx)? {
                return Err("The accounts dialog did not open.".into());
            }
            self.press(cx, "escape")?;
            self.settle(cx).await;
        }
        let running = self.update(cx, |pane, _, cx| {
            let unknown = pane
                .workspace
                .read(cx)
                .accounts()
                .iter()
                .filter(|account| !pane.tokens.contains_key(&account.id))
                .count();
            (
                pane.checks.len(),
                unknown,
                pane.checks.running(&checked),
                pane.checks.running(&removed),
            )
        })?;
        if running.0 != running.1 || !running.2 || !running.3 {
            return Err(format!(
                "Reopening the account list must keep one keychain check per account: \
                 {} running for {} accounts (checked {}, removed {})",
                running.0, running.1, running.2, running.3
            ));
        }

        // Removing one account stops its check and no other.
        self.remove_now(cx, &removed).await?;
        let after = self.update(cx, |pane, _, _| {
            (pane.checks.running(&checked), pane.checks.running(&removed))
        })?;
        if after != (true, false) {
            return Err(format!(
                "Removing an account must stop its keychain check and only its: {after:?}"
            ));
        }

        // Replacing a token stops the check that started before it.
        self.update(cx, |pane, window, cx| {
            pane.sign_in(Some(checked.clone()), window, cx)
        })?;
        self.submit(cx, &renewed).await?;
        if let Some(error) = self.error(cx)? {
            return Err(format!("Replacing the token failed: {error}"));
        }
        if self.update(cx, |pane, _, _| pane.checks.running(&checked))? {
            return Err("Replacing a token must stop the keychain check started before it.".into());
        }

        // The held reads answer now, with the old token. None of it applies.
        set_hold_read(self, cx, false)?;
        self.wait_for(cx, "the remaining checks to finish", |pane, _| {
            (pane.checks.len() == 0).then_some(())
        })
        .await?;
        self.settle(cx).await;
        let state = self.update(cx, |pane, _, _| {
            (
                pane.tokens
                    .get(&checked)
                    .map(|token| token.expose() == renewed),
                pane.credential(&checked),
                pane.tokens.contains_key(&removed),
                pane.credentials.contains_key(&removed),
            )
        })?;
        if state != (Some(true), Credential::Present, false, false) {
            return Err(format!(
                "A keychain answer read before a removal or a token replacement was applied: \
                 {state:?}"
            ));
        }

        // An unhurried keychain: a check answers and lets go of its handle.
        let finished = self.saved_account(cx, "Finished", &old).await?;
        self.update(cx, |pane, window, cx| pane.open_accounts(window, cx))?;
        self.wait_for(
            cx,
            "a check to answer and let go of its handle",
            |pane, _| {
                (pane.checks.len() == 0 && pane.credential(&finished) == Credential::Present)
                    .then_some(())
            },
        )
        .await?;
        self.press(cx, "escape")?;
        self.settle(cx).await;

        // Leave no account behind.
        self.remove_now(cx, &checked).await?;
        self.remove_now(cx, &finished).await
    }

    /// Adds an account whose token is saved in the keychain but not loaded.
    async fn saved_account(
        &self,
        cx: &mut AsyncApp,
        label: &str,
        token: &AccessToken,
    ) -> Result<String, String> {
        let (id, secrets) = self.update(cx, |pane, _, cx| {
            let added = pane
                .workspace
                .update(cx, |workspace, _| workspace.add_account(label));
            added
                .map(|account| (account.id, pane.secrets.clone()))
                .map_err(|error| error.to_string())
        })??;
        TokenVault::new(secrets)
            .save(&id, token)
            .await
            .map_err(|error| error.to_string())?;
        Ok(id)
    }

    /// Removes an account as confirming the removal dialog does, and waits.
    async fn remove_now(&self, cx: &mut AsyncApp, id: &str) -> Result<(), String> {
        self.update(cx, |pane, window, cx| {
            pane.request_remove(id.to_owned(), window, cx);
            pane.remove_account(window, cx);
        })?;
        self.wait_for(cx, "the account to be removed", |pane, cx| {
            let gone = !pane
                .workspace
                .read(cx)
                .accounts()
                .iter()
                .any(|account| account.id == id);
            (pane.removing.is_none() && gone).then_some(())
        })
        .await
    }
}

impl Fixture {
    fn save_profile(
        &self,
        cx: &mut AsyncApp,
        account: Option<&str>,
        name: &str,
    ) -> Result<String, String> {
        let endpoint = Endpoint {
            host: "127.0.0.1".into(),
            port: 9,
            database: name.into(),
            user: "reader".into(),
            ca_file: None,
        };
        self.update(cx, |pane, _, cx| {
            let profile = Profile::new(account.map(str::to_owned), None, name, &endpoint);
            pane.workspace
                .update(cx, |workspace, _| workspace.save_profile(&profile))
                .map(|saved| saved.id)
                .map_err(|error| error.to_string())
        })?
    }

    fn is_working(&self, cx: &mut AsyncApp, pane: &Entity<PostgresPane>) -> Result<bool, String> {
        self.update(cx, |_, _, cx| pane.read(cx).fixture_has_work())
    }

    fn is_open(&self, cx: &mut AsyncApp, id: &str) -> Result<bool, String> {
        self.app(cx, |app, _, _| app.fixture_pane(id).is_some())
    }

    /// Removing an account closes the sessions of its projects and nothing
    /// else, and a closed pane can no longer report on its project.
    async fn account_removal_closes_its_projects(
        &self,
        cx: &mut AsyncApp,
        good: &str,
    ) -> Result<(), String> {
        // Two accounts.
        let mut accounts = Vec::new();
        for _ in 0..2 {
            self.update(cx, |pane, window, cx| pane.sign_in(None, window, cx))?;
            self.submit(cx, good).await?;
            let id = self
                .wait_for(cx, "a signed-in account", |pane, _| {
                    pane.signing_in
                        .is_none()
                        .then(|| pane.account.clone())
                        .flatten()
                })
                .await?;
            accounts.push(id);
        }
        let (first, second) = (accounts[0].clone(), accounts[1].clone());
        if first == second {
            return Err("Two sign-ins gave one account.".into());
        }

        // Three projects of the first account, one of the second, one manual.
        let first_a = self.save_profile(cx, Some(&first), "first-a")?;
        let first_b = self.save_profile(cx, Some(&first), "first-b")?;
        let other = self.save_profile(cx, Some(&second), "second-a")?;
        let manual = self.save_profile(cx, None, "manual")?;

        // Open each and give it work to cancel. Four fit without eviction.
        let mut panes: Vec<(String, Entity<PostgresPane>)> = Vec::new();
        for id in [&first_a, &first_b, &other, &manual] {
            let pane = self
                .app(cx, |app, window, cx| {
                    app.fixture_open_project(id, window, cx)
                })?
                .ok_or("A project did not open.")?;
            // Let the pane's own first connection attempt finish, so it cannot
            // overwrite the work given next.
            let started = Instant::now();
            while self.is_working(cx, &pane)? {
                if started.elapsed() > Duration::from_secs(10) {
                    return Err("A new project never settled.".into());
                }
                cx.background_executor()
                    .timer(Duration::from_millis(5))
                    .await;
            }
            self.update(cx, |_, window, cx| {
                pane.update(cx, |pane, cx| pane.fixture_hold_work(window, cx))
            })?;
            panes.push((id.clone(), pane));
        }
        for (id, pane) in &panes {
            if !self.is_working(cx, pane)? {
                return Err(format!("Project {id} had no work to cancel."));
            }
        }

        // Remove the first account.
        self.update(cx, |pane, _, cx| {
            pane.select_account(first.clone(), cx);
        })?;
        self.remove_selected(cx)?;
        self.wait_for(cx, "the first account to be removed", |pane, cx| {
            let workspace = pane.workspace.read(cx);
            (workspace
                .accounts()
                .iter()
                .all(|account| account.id != first)
                && pane.removing.is_none())
            .then_some(())
        })
        .await?;

        // Its projects are closed and have stopped; the others are untouched.
        for id in [&first_a, &first_b] {
            if self.is_open(cx, id)? {
                return Err(format!(
                    "Project {id} stayed open after its account was removed."
                ));
            }
        }
        for (id, pane) in &panes[..2] {
            if self.is_working(cx, pane)? {
                return Err(format!(
                    "Project {id} kept working after its account was removed."
                ));
            }
        }
        for (id, pane) in &panes[2..] {
            let (is_open, is_working) = (self.is_open(cx, id)?, self.is_working(cx, pane)?);
            if !is_open || !is_working {
                let which = if *id == other {
                    "other account"
                } else {
                    "manual"
                };
                let link = self.update(cx, |pane, _, cx| pane.workspace.read(cx).link(id))?;
                return Err(format!(
                    "Project {id} belongs to another connection and was closed \
                     (open: {is_open}, working: {is_working}, {which}, {link:?})."
                ));
            }
            let link = self.update(cx, |pane, _, cx| pane.workspace.read(cx).link(id))?;
            if !matches!(link, Link::Offline { .. }) {
                return Err(format!("Project {id} lost its state: {link:?}."));
            }
        }

        // A late report from a removed project changes nothing.
        let (gone_id, gone) = panes[0].clone();
        self.update(cx, |_, _, cx| {
            gone.update(cx, |pane, cx| pane.fixture_report(Link::Online, cx))
        })?;
        let link = self.update(cx, |pane, _, cx| pane.workspace.read(cx).link(&gone_id))?;
        if link.is_online() {
            return Err("A removed project's late report marked it online.".into());
        }

        // A closed project that is opened again is not touched by the old pane.
        let (old_id, old) = panes[2].clone();
        let mut extra = Vec::new();
        for name in ["x1", "x2", "x3"] {
            extra.push(self.save_profile(cx, None, name)?);
        }
        for id in &extra {
            self.app(cx, |app, window, cx| {
                app.fixture_open_project(id, window, cx)
            })?;
        }
        if self.is_open(cx, &old_id)? || self.is_working(cx, &old)? {
            return Err("The oldest project was not closed to make room.".into());
        }
        self.app(cx, |app, window, cx| {
            app.fixture_open_project(&old_id, window, cx)
        })?;
        self.update(cx, |_, _, cx| {
            old.update(cx, |pane, cx| pane.fixture_report(Link::Online, cx))
        })?;
        let link = self.update(cx, |pane, _, cx| pane.workspace.read(cx).link(&old_id))?;
        if link.is_online() {
            return Err("The old pane marked the reopened project online.".into());
        }
        Ok(())
    }
}

fn set_fail_delete(fixture: &Fixture, cx: &mut AsyncApp, fail: bool) -> Result<(), String> {
    fixture.update(cx, |pane, _, _| {
        if let AppSecrets::Memory(memory) = &*pane.secrets {
            memory
                .fail_delete
                .store(fail, std::sync::atomic::Ordering::SeqCst);
        }
    })
}

fn set_hold(fixture: &Fixture, cx: &mut AsyncApp, hold: bool) -> Result<(), String> {
    fixture.update(cx, |pane, _, _| {
        if let AppSecrets::Memory(memory) = &*pane.secrets {
            memory
                .hold_write
                .store(hold, std::sync::atomic::Ordering::SeqCst);
        }
    })
}

fn set_hold_read(fixture: &Fixture, cx: &mut AsyncApp, hold: bool) -> Result<(), String> {
    fixture.update(cx, |pane, _, _| {
        if let AppSecrets::Memory(memory) = &*pane.secrets {
            memory
                .hold_read
                .store(hold, std::sync::atomic::Ordering::SeqCst);
        }
    })
}

fn set_unavailable(fixture: &Fixture, cx: &mut AsyncApp, unavailable: bool) -> Result<(), String> {
    fixture.update(cx, |pane, _, _| {
        if let AppSecrets::Memory(memory) = &*pane.secrets {
            memory
                .unavailable
                .store(unavailable, std::sync::atomic::Ordering::SeqCst);
        }
    })
}

fn memory_keys(pane: &SupabasePane) -> Vec<String> {
    match &*pane.secrets {
        AppSecrets::Memory(memory) => memory.keys(),
        AppSecrets::Os(_) => vec!["os keychain".into()],
    }
}
