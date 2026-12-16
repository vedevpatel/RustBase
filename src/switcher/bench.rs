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
//!
//! The run keeps itself honest in three ways:
//!
//! - Keys the driver did not send are dropped before they reach the window,
//!   and a self-check at the start proves it. A person typing cannot change
//!   what a round sees.
//! - Every round starts from a known state: the switcher closed and no marker
//!   armed. Each key waits for the frame that answers it rather than for a
//!   fixed time, so a late frame cannot be mistaken for the next key's.
//! - A round that is disturbed anyway is never dropped quietly. It is marked
//!   in the trace with the reason, left out of the samples by the script,
//!   counted in the report, and repeated. A project that cannot get a clean
//!   round fails the run.

use std::time::{Duration, Instant};

use gpui_kit::*;

use super::fixture::{Fixture, isolate_keyboard};
use crate::app::RustBase;
use crate::metrics;

pub fn run_bench(view: WeakEntity<RustBase>, window: AnyWindowHandle, cx: &mut App) {
    isolate_keyboard(cx);
    let fixture = Fixture { view, window };
    cx.spawn(async move |cx| {
        match run(&fixture, cx).await {
            Ok(tally) => eprintln!(
                "switcher bench: {} clean rounds, {} disturbed attempts repeated, {} inputs without a frame",
                tally.rounds,
                tally.disturbed.len(),
                tally.unanswered
            ),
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

#[derive(Default)]
struct Tally {
    /// Rounds that produced samples.
    rounds: usize,
    /// One line per attempt that was thrown out and repeated.
    disturbed: Vec<String>,
    /// Inputs whose answering frame never came within `ANSWER_TIMEOUT` on a
    /// round that was kept. The script counts these from the trace too.
    unanswered: usize,
}

/// The original wait, retained for setup, recovery and the fixed control.
const SETTLE: Duration = Duration::from_millis(100);
const DEFAULT_SEED: u64 = 42;
const MIN_SETTLE_US: u64 = 75_000;
const MAX_SETTLE_US: u64 = 125_000;
const TIMING_MARK: &str = "switcher timing: ";
/// How long a key may wait for the frame that answers it. A window that is not
/// being presented never answers.
const ANSWER_TIMEOUT: Duration = Duration::from_millis(500);
/// How many times a round is tried before the run fails.
const ATTEMPTS: usize = 3;

struct Schedule {
    state: u64,
    fixed: bool,
}

impl Schedule {
    fn from_env() -> Result<Self, String> {
        let state = match std::env::var("RUSTBASE_SWITCHER_SEED") {
            Ok(seed) => seed
                .parse()
                .map_err(|_| "Expected an unsigned 64-bit switcher seed.")?,
            Err(std::env::VarError::NotPresent) => DEFAULT_SEED,
            Err(error) => return Err(format!("Cannot read switcher seed: {error}")),
        };
        let fixed = match std::env::var("RUSTBASE_SWITCHER_TIMING").as_deref() {
            Ok("fixed") => true,
            Ok("jitter") | Err(std::env::VarError::NotPresent) => false,
            _ => return Err("Expected switcher timing mode jitter or fixed.".into()),
        };
        let description = if fixed {
            "v1 fixed; 100000 us"
        } else {
            "v2 jitter; SplitMix64; 75000–125000 us in 1 us steps"
        };
        metrics::mark(&format!("{TIMING_MARK}{description}; seed {state}"));
        Ok(Self { state, fixed })
    }

    /// Reserve one wait after each key (open, query characters and Enter).
    /// The whole round owns these waits, so partial attempts never advance
    /// the schedule of the next round.
    fn round(&mut self, query: &str) -> Vec<Duration> {
        (0..query.chars().count() + 2)
            .map(|_| {
                if self.fixed {
                    return SETTLE;
                }
                self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
                let mut z = self.state;
                z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                z ^= z >> 31;
                Duration::from_micros(MIN_SETTLE_US + z % (MAX_SETTLE_US - MIN_SETTLE_US + 1))
            })
            .collect()
    }
}

fn query_for(name: &str) -> String {
    match name.strip_prefix("Service ") {
        Some(number) => number.to_owned(),
        None => name.to_lowercase().chars().take(3).collect(),
    }
}

async fn run(fixture: &Fixture, cx: &mut AsyncApp) -> Result<Tally, String> {
    let mut schedule = Schedule::from_env()?;
    // Let the first frames pass so startup work stays out of the samples.
    cx.background_executor()
        .timer(Duration::from_millis(500))
        .await;
    keep_visible(fixture, cx);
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
    check_isolation(fixture, cx).await?;

    let mut tally = Tally::default();
    for target in &targets {
        measure(
            fixture,
            target,
            "cold",
            &schedule.round(&target.query),
            &mut tally,
            cx,
        )
        .await?;
    }
    // Panes of the most recent projects are still open: alternate between them.
    let warm = [&targets[targets.len() - 2], &targets[targets.len() - 1]];
    for index in 0..targets.len() {
        let target = warm[index % 2];
        measure(
            fixture,
            target,
            "warm",
            &schedule.round(&target.query),
            &mut tally,
            cx,
        )
        .await?;
    }
    Ok(tally)
}

/// Proves that a key the driver did not send changes nothing, by sending one
/// the way a person's would arrive.
async fn check_isolation(fixture: &Fixture, cx: &mut AsyncApp) -> Result<(), String> {
    resync(fixture, cx).await?;
    fixture.dispatch(shortcut_open(), cx);
    pause(cx).await;
    if !fixture.state(cx)?.open {
        return Err("The switcher did not open for the isolation check.".into());
    }
    fixture.dispatch_foreign(character("u"), cx);
    pause(cx).await;
    let typed = fixture.state(cx)?;
    fixture.dispatch_foreign(Keystroke::parse("escape").expect("valid keystroke"), cx);
    pause(cx).await;
    let after_escape = fixture.state(cx)?;
    resync(fixture, cx).await?;
    if !typed.query.is_empty() {
        return Err(format!(
            "Keyboard isolation failed: a key from outside the driver typed {:?}.",
            typed.query
        ));
    }
    if !after_escape.open {
        return Err(
            "Keyboard isolation failed: a key from outside the driver closed the switcher.".into(),
        );
    }
    Ok(())
}

fn round_attempts(delays: &[Duration]) -> impl Iterator<Item = (usize, &[Duration])> {
    (1..=ATTEMPTS).zip(std::iter::repeat(delays))
}

/// Runs one round until it produces clean samples. Disturbed attempts are
/// recorded in the trace and the tally, then repeated from a known state.
async fn measure(
    fixture: &Fixture,
    target: &Target,
    kind: &str,
    delays: &[Duration],
    tally: &mut Tally,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    for (attempt, delays) in round_attempts(delays) {
        resync(fixture, cx).await?;
        metrics::mark(&format!("bench attempt begin: {kind} {}", target.name));
        match round(fixture, target, kind, delays, tally, cx).await? {
            Outcome::Clean => {
                metrics::mark(&format!("bench attempt clean: {kind} {}", target.name));
                tally.rounds += 1;
                return Ok(());
            }
            Outcome::Disturbed(reason) => {
                let line = format!("{kind} {} (attempt {attempt}): {reason}", target.name);
                metrics::mark(&format!("bench attempt disturbed: {line}"));
                eprintln!("switcher bench: disturbed, repeating: {line}");
                tally.disturbed.push(line);
            }
        }
    }
    Err(format!(
        "{} had no clean {kind} round in {ATTEMPTS} attempts.",
        target.name
    ))
}

/// Brings the window to a known state: in front, switcher closed, no marker
/// waiting for a frame.
async fn resync(fixture: &Fixture, cx: &mut AsyncApp) -> Result<(), String> {
    keep_visible(fixture, cx);
    for _ in 0..3 {
        if !fixture.state(cx)?.open {
            break;
        }
        fixture.dispatch(Keystroke::parse("escape").expect("valid keystroke"), cx);
        pause(cx).await;
    }
    if fixture.state(cx)?.open {
        return Err("The switcher would not close between rounds.".into());
    }
    metrics::disarm_drawn();
    pause(cx).await;
    Ok(())
}

async fn pause(cx: &mut AsyncApp) {
    cx.background_executor().timer(SETTLE).await;
}

/// Sends a key and waits for the frame that shows its result. Returns whether
/// that frame came in time. An unanswered marker is disarmed, so it cannot
/// fire later and be taken for the next key's frame.
async fn key(
    fixture: &Fixture,
    input: &str,
    drawn: &str,
    prefix: String,
    keystroke: Keystroke,
    settle: Duration,
    cx: &mut AsyncApp,
) -> bool {
    metrics::arm_drawn(drawn, prefix);
    metrics::mark(input);
    fixture.dispatch(keystroke, cx);
    let deadline = Instant::now() + ANSWER_TIMEOUT;
    while metrics::drawn_pending() && Instant::now() < deadline {
        cx.background_executor()
            .timer(Duration::from_millis(2))
            .await;
    }
    let answered = !metrics::drawn_pending();
    if !answered {
        metrics::disarm_drawn();
    }
    cx.background_executor().timer(settle).await;
    answered
}

/// Keeps the window frontmost, since macOS stops presenting frames for a
/// window that is covered, which would leave inputs without an answer.
fn keep_visible(fixture: &Fixture, cx: &mut AsyncApp) {
    cx.update(|cx| cx.activate(true));
    let _ = cx.update_window(fixture.window, |_, window, _| window.activate_window());
}

enum Outcome {
    Clean,
    /// Something other than the driver changed the window, or a frame needed
    /// for a sample never came. The reason is reported.
    Disturbed(String),
}

async fn round(
    fixture: &Fixture,
    target: &Target,
    kind: &str,
    delays: &[Duration],
    tally: &mut Tally,
    cx: &mut AsyncApp,
) -> Result<Outcome, String> {
    let before = fixture.state(cx)?;
    if before.open {
        return Ok(Outcome::Disturbed("the switcher was already open".into()));
    }
    // Another project must be on screen, or there is nothing to switch from.
    if before.active.as_deref() == Some(target.name.as_str()) {
        return Ok(Outcome::Disturbed(format!(
            "{} was already active",
            target.name
        )));
    }
    // Cold means the pane is built from the cache now; warm means it is open.
    let has_pane = fixture.read(cx, |view, _| view.has_project_pane(&target.id))?;
    if has_pane != (kind == "warm") {
        return Ok(Outcome::Disturbed(format!(
            "{} {} a pane, which a {kind} round needs the opposite of",
            target.name,
            if has_pane { "has" } else { "has no" }
        )));
    }

    let opened = key(
        fixture,
        "switcher input: open",
        "switcher drawn: open",
        "switcher||".into(),
        shortcut_open(),
        delays[0],
        cx,
    )
    .await;
    if !opened {
        return Ok(Outcome::Disturbed(
            "no frame showed the switcher opening".into(),
        ));
    }
    if !fixture.state(cx)?.open {
        return Ok(Outcome::Disturbed("the switcher did not open".into()));
    }

    let mut typed = String::new();
    for (c, &settle) in target.query.chars().zip(&delays[1..]) {
        typed.push(c);
        let answered = key(
            fixture,
            "switcher input: filter",
            "switcher drawn: filter",
            format!("switcher|{typed}|"),
            character(&c.to_string()),
            settle,
            cx,
        )
        .await;
        let state = fixture.state(cx)?;
        if state.query != typed {
            return Ok(abandon(
                fixture,
                format!("the search box held {:?}, expected {typed:?}", state.query),
                cx,
            )
            .await);
        }
        if !answered {
            return Ok(abandon(
                fixture,
                format!("no frame showed {typed:?} after the key"),
                cx,
            )
            .await);
        }
    }
    let state = fixture.state(cx)?;
    if state.selected.as_deref() != Some(target.name.as_str()) {
        return Ok(abandon(
            fixture,
            format!(
                "{:?} selected {:?}, not {} (open: {}, {} rows)",
                state.query, state.selected, target.name, state.open, state.visible
            ),
            cx,
        )
        .await);
    }

    let answered = key(
        fixture,
        &format!("project input: {kind}"),
        &format!("project drawn: {kind}"),
        format!("project|{}|{}", target.id, target.tables),
        Keystroke::parse("enter").expect("valid keystroke"),
        delays[delays.len() - 1],
        cx,
    )
    .await;
    if !answered {
        // The switch itself happened, so it cannot be repeated. The input
        // stays in the samples with no answer, where it is counted.
        tally.unanswered += 1;
        eprintln!(
            "switcher bench: no frame showed {} within {ANSWER_TIMEOUT:?} of Enter",
            target.name
        );
    }
    let after = fixture.state(cx)?;
    if after.open || after.active.as_deref() != Some(target.name.as_str()) {
        return Err(format!(
            "Enter on {} left {:?} active (open: {}).",
            target.name, after.active, after.open
        ));
    }
    Ok(Outcome::Clean)
}

/// Closes the switcher after a disturbed attempt and reports why.
async fn abandon(fixture: &Fixture, reason: String, cx: &mut AsyncApp) -> Outcome {
    fixture.dispatch(Keystroke::parse("escape").expect("valid keystroke"), cx);
    pause(cx).await;
    Outcome::Disturbed(reason)
}

fn character(text: &str) -> Keystroke {
    Keystroke {
        modifiers: Modifiers::default(),
        key: text.to_owned(),
        key_char: Some(text.to_owned()),
    }
}

fn shortcut_open() -> Keystroke {
    Keystroke::parse(if cfg!(target_os = "macos") {
        "cmd-k"
    } else {
        "ctrl-k"
    })
    .expect("valid keystroke")
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{
        ATTEMPTS, DEFAULT_SEED, MAX_SETTLE_US, MIN_SETTLE_US, SETTLE, Schedule, round_attempts,
    };

    #[test]
    fn seeds_reproduce_bounded_microsecond_waits() {
        let waits = |seed| {
            Schedule {
                state: seed,
                fixed: false,
            }
            .round(&"a".repeat(1_000))
        };
        let a = waits(0);
        assert_eq!(a, waits(0));
        assert_ne!(a, waits(1));
        assert!(a.iter().all(|delay| {
            (MIN_SETTLE_US as u128..=MAX_SETTLE_US as u128).contains(&delay.as_micros())
        }));
        assert!(a.iter().any(|delay| delay.as_micros() % 1_000 != 0));
        let mean_us = a.iter().map(Duration::as_micros).sum::<u128>() / a.len() as u128;
        assert!((99_000..=101_000).contains(&mean_us));
    }

    #[test]
    fn a_partial_attempt_replays_its_round_without_shifting_the_next_one() {
        let mut build_a = Schedule {
            state: DEFAULT_SEED,
            fixed: false,
        };
        let mut build_b = Schedule {
            state: DEFAULT_SEED,
            fixed: false,
        };
        let a = build_a.round("blo");
        let b = build_b.round("blo");
        assert_eq!(a.len(), 5);
        let mut attempts = round_attempts(&b);
        // Build B was disturbed after open and one character.
        let (first, delays) = attempts.next().unwrap();
        assert_eq!(first, 1);
        assert_eq!(delays[..2], a[..2]);
        let (retry, delays) = attempts.next().unwrap();
        assert_eq!(retry, 2);
        assert_eq!(delays, a);
        assert_eq!(attempts.count(), ATTEMPTS - 2);
        assert_eq!(build_b.round("39"), build_a.round("39"));
    }

    #[test]
    fn fixed_control_uses_the_historical_wait() {
        assert_eq!(
            Schedule {
                state: 42,
                fixed: true
            }
            .round("bi"),
            [SETTLE; 4]
        );
    }
}
