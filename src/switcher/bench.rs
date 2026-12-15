//! `--script switcher-bench`: times project switching from the key press to
//! the first presented frame that shows the right content.
//!
//! Each round opens the switcher, types a query, and presses Enter on one of
//! 40 saved projects with cached tables. A benchmark marker is armed before
//! each key and fires when a view draws the content that key should produce
//! (see `metrics::drawn`), so the trace pairs every input with the frame
//! that answered it. `scripts/bench-switcher.py` reads the pairs.
//!
//! Cold rounds visit each project for the first time, so its pane is built
//! from the cache. Warm rounds go back to a project whose pane is still open.
//! Nothing here connects anywhere: no password is stored, so every project
//! stops at "password needed" with its cached tables showing.

use std::time::Duration;

use gpui_kit::*;

use super::fixture::Fixture;
use crate::app::RustBase;
use crate::metrics;

pub fn run_bench(view: WeakEntity<RustBase>, window: AnyWindowHandle, cx: &mut App) {
    let fixture = Fixture { view, window };
    cx.spawn(async move |cx| {
        match run(&fixture, cx).await {
            Ok(rounds) => eprintln!("switcher bench: {rounds} rounds"),
            Err(error) => {
                eprintln!("switcher bench failed: {error}");
                std::process::exit(1);
            }
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

struct Target {
    id: String,
    name: String,
    tables: usize,
    query: String,
}

/// Time for the frame answering a key to be drawn and presented.
const SETTLE: Duration = Duration::from_millis(100);

fn query_for(name: &str) -> String {
    match name.strip_prefix("Service ") {
        Some(number) => number.to_owned(),
        None => name.to_lowercase().chars().take(3).collect(),
    }
}

async fn run(fixture: &Fixture, cx: &mut AsyncApp) -> Result<usize, String> {
    // Let the first frames pass so startup work stays out of the samples.
    cx.background_executor()
        .timer(Duration::from_millis(500))
        .await;
    let _ = cx.update_window(fixture.window, |_, window, _| window.activate_window());
    let targets = fixture.read(cx, |view, cx| {
        let workspace = view.workspace().read(cx);
        workspace
            .profiles()
            .iter()
            .filter(|profile| profile.project_ref.is_some())
            .map(|profile| Target {
                id: profile.id.clone(),
                name: profile.name.clone(),
                tables: workspace
                    .cache()
                    .view::<crate::supabase::cache::CatalogSnapshot>(&profile.id)
                    .value
                    .map_or(0, |snapshot| snapshot.tables.len()),
                query: query_for(&profile.name),
            })
            .collect::<Vec<_>>()
    })?;
    if targets.len() < 8 {
        return Err("Too few seeded projects.".into());
    }

    let mut rounds = 0;
    let mut skipped = 0;
    for target in &targets {
        match round(fixture, target, "cold", cx).await? {
            true => rounds += 1,
            false => skipped += 1,
        }
    }
    // Panes of the most recent projects are still open: alternate between them.
    let warm = [&targets[targets.len() - 2], &targets[targets.len() - 1]];
    for index in 0..targets.len() {
        match round(fixture, warm[index % 2], "warm", cx).await? {
            true => rounds += 1,
            false => skipped += 1,
        }
    }
    if skipped > 0 {
        eprintln!("switcher bench: skipped {skipped} rounds that other input disturbed");
    }
    Ok(rounds)
}

async fn key(
    fixture: &Fixture,
    input: &str,
    drawn: &str,
    prefix: String,
    keystroke: Keystroke,
    cx: &mut AsyncApp,
) {
    metrics::arm_drawn(drawn, prefix);
    metrics::mark(input);
    fixture.dispatch(keystroke, cx);
    cx.background_executor().timer(SETTLE).await;
}

/// Keeps the window frontmost, since macOS stops presenting frames for a
/// window that is covered, which would leave inputs without an answer.
fn keep_visible(fixture: &Fixture, cx: &mut AsyncApp) {
    cx.update(|cx| cx.activate(true));
    let _ = cx.update_window(fixture.window, |_, window, _| window.activate_window());
}

async fn round(
    fixture: &Fixture,
    target: &Target,
    kind: &str,
    cx: &mut AsyncApp,
) -> Result<bool, String> {
    keep_visible(fixture, cx);
    // Another project must be on screen, or there is nothing to switch from.
    let before = fixture.state(cx)?;
    if before.active.as_deref() == Some(target.name.as_str()) {
        return Err(format!("{} is already active.", target.name));
    }

    key(
        fixture,
        "switcher input: open",
        "switcher drawn: open",
        "switcher||".into(),
        shortcut_open(),
        cx,
    )
    .await;
    if !fixture.state(cx)?.open {
        return Err("The switcher did not open.".into());
    }

    let mut typed = String::new();
    for c in target.query.chars() {
        typed.push(c);
        let text = c.to_string();
        key(
            fixture,
            "switcher input: filter",
            "switcher drawn: filter",
            format!("switcher|{typed}|"),
            Keystroke {
                modifiers: Modifiers::default(),
                key: text.clone(),
                key_char: Some(text),
            },
            cx,
        )
        .await;
    }
    let state = fixture.state(cx)?;
    if state.selected.as_deref() != Some(target.name.as_str()) {
        // Something else typed into the window (a person at the keyboard).
        // Close the palette and leave this round out rather than time it.
        fixture.dispatch(Keystroke::parse("escape").expect("valid keystroke"), cx);
        cx.background_executor().timer(SETTLE).await;
        eprintln!(
            "switcher bench: '{}' selected {:?}, not {}; skipping",
            target.query, state.selected, target.name
        );
        return Ok(false);
    }

    key(
        fixture,
        &format!("project input: {kind}"),
        &format!("project drawn: {kind}"),
        format!("project|{}|{}", target.id, target.tables),
        Keystroke::parse("enter").expect("valid keystroke"),
        cx,
    )
    .await;
    let after = fixture.state(cx)?;
    if after.open || after.active.as_deref() != Some(target.name.as_str()) {
        return Err(format!(
            "Enter on {} left {:?} active (open: {}).",
            target.name, after.active, after.open
        ));
    }
    Ok(true)
}

fn shortcut_open() -> Keystroke {
    Keystroke::parse(if cfg!(target_os = "macos") {
        "cmd-k"
    } else {
        "ctrl-k"
    })
    .expect("valid keystroke")
}
