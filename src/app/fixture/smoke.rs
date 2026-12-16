//! `RUSTBASE_SMOKE=1 --script connection-fixture`: a targeted performance
//! smoke for the dialogs, not a benchmark. It needs no database.
//!
//! The fixture's frames are timed waits, so wall time says nothing here.
//! What it measures instead is the CPU time the process spends (from `ps`,
//! 10 ms resolution, so only totals over many repetitions mean anything), the
//! time the dispatch itself takes on the UI thread, and resident memory.

use std::rc::Rc;
use std::time::{Duration, Instant};

use super::*;
use crate::supabase::keychain::AppSecrets;

fn ps(column: &str) -> Option<String> {
    let output = std::process::Command::new("ps")
        .args([
            "-o",
            &format!("{column}="),
            "-p",
            &std::process::id().to_string(),
        ])
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Resident memory in KiB.
fn rss() -> f64 {
    ps("rss").and_then(|v| v.parse().ok()).unwrap_or(f64::NAN)
}

/// CPU seconds used so far, from `M:SS.hh`.
fn cpu() -> f64 {
    let text = ps("time").unwrap_or_default();
    let (minutes, seconds) = text.split_once(':').unwrap_or(("0", "0"));
    minutes.parse::<f64>().unwrap_or(f64::NAN) * 60. + seconds.parse::<f64>().unwrap_or(f64::NAN)
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    let index = ((sorted.len() as f64 - 1.) * p).round() as usize;
    sorted[index]
}

fn report(what: &str, mut samples: Vec<f64>) {
    samples.sort_by(f64::total_cmp);
    eprintln!(
        "smoke {what}: n={} p50={:.2} ms p95={:.2} ms max={:.2} ms",
        samples.len(),
        percentile(&samples, 0.5),
        percentile(&samples, 0.95),
        samples.last().copied().unwrap_or(0.)
    );
}

impl Fixture {
    pub(super) async fn smoke(&self, cx: &mut AsyncApp) -> Result<(), String> {
        self.frames(3, cx).await;
        self.update(cx, |view, _, _| {
            view.secrets = Rc::new(AppSecrets::Memory(Default::default()));
        })?;
        self.update(cx, |view, _, cx| view.show_launch(cx))?;
        self.frames(2, cx).await;

        // Opening and closing the PostgreSQL dialog, then alternating it with
        // the Supabase one (a fresh account list is empty, so that opens the
        // token dialog).
        for _ in 0..30 {
            self.open_close(true, cx).await?;
        }
        let (rss0, cpu0) = (rss(), cpu());
        let cycles: usize = std::env::var("RUSTBASE_SMOKE")
            .ok()
            .and_then(|v| v.parse().ok())
            .filter(|n| *n > 1)
            .unwrap_or(300);
        let mut dispatch = Vec::new();
        let mut trail = Vec::new();
        for index in 0..cycles {
            dispatch.push(self.open_close(true, cx).await?);
            if (index + 1) % (cycles / 4).max(1) == 0 {
                trail.push(format!("{:.0}", rss()));
            }
        }
        eprintln!("smoke rss (KiB) every quarter: {}", trail.join(" "));
        let (rss1, cpu1) = (rss(), cpu());
        report("PostgreSQL dialog open+close dispatch", dispatch);
        eprintln!(
            "smoke PostgreSQL dialog: {cycles} cycles used {:.2} s CPU ({:.1} ms/cycle, including 4 forced frames); rss {:.0} -> {:.0} KiB",
            cpu1 - cpu0,
            (cpu1 - cpu0) * 1000. / cycles as f64,
            rss0,
            rss1
        );

        let mut dispatch = Vec::new();
        let (rss0, cpu0) = (rss(), cpu());
        for index in 0..200 {
            dispatch.push(self.open_close(index % 2 == 0, cx).await?);
        }
        let (rss1, cpu1) = (rss(), cpu());
        report("alternating PostgreSQL and Supabase dialogs", dispatch);
        eprintln!(
            "smoke alternating: 200 cycles used {:.2} s CPU ({:.1} ms/cycle); rss {:.0} -> {:.0} KiB",
            cpu1 - cpu0,
            (cpu1 - cpu0) * 1000. / 200.,
            rss0,
            rss1
        );

        // Typing into the focused field of an open dialog.
        self.action(Box::new(ConnectPostgres), cx)?;
        self.frames(2, cx).await;
        let mut typed = Vec::new();
        let cpu0 = cpu();
        for _ in 0..200 {
            let started = Instant::now();
            self.key("a", cx)?;
            typed.push(started.elapsed().as_secs_f64() * 1000.);
            self.frame(cx).await;
        }
        report("keystroke dispatch in a dialog field", typed);
        eprintln!(
            "smoke typing: 200 keys used {:.2} s CPU including their frames",
            cpu() - cpu0
        );

        // Idle CPU over ten seconds in three states, twice each, in an order
        // that alternates so drift does not favour one: no dialog; a dialog
        // with an input focused (its caret blinks); a dialog with nothing
        // focused.
        self.key("escape", cx)?;
        self.frames(2, cx).await;
        let ten = Duration::from_secs(10);
        for round in 0..2 {
            for state in ["closed", "open, input focused", "open, nothing focused"] {
                if state != "closed" {
                    self.action(Box::new(ConnectPostgres), cx)?;
                    self.frames(3, cx).await;
                    if state == "open, nothing focused" {
                        cx.update_window(self.window, |_, window, cx| window.blur(cx))
                            .map_err(|_| "The window closed.".to_string())?;
                        self.frames(2, cx).await;
                    }
                }
                let cpu0 = cpu();
                cx.background_executor().timer(ten).await;
                let used = cpu() - cpu0;
                eprintln!(
                    "smoke idle round {}: {state}: {used:.2} s CPU over 10 s",
                    round + 1
                );
                if state != "closed" {
                    self.key("escape", cx)?;
                    self.frames(2, cx).await;
                    if self.dialog_open(cx)? {
                        // Nothing was focused, so Escape needs a click-free path.
                        self.update(cx, |_, window, cx| crate::dialog::close(window, cx))?;
                        self.frames(2, cx).await;
                    }
                }
            }
        }
        Ok(())
    }

    /// Opens a dialog, closes it with Escape, and returns the milliseconds
    /// the two dispatches took.
    async fn open_close(&self, postgres: bool, cx: &mut AsyncApp) -> Result<f64, String> {
        let started = Instant::now();
        if postgres {
            self.action(Box::new(ConnectPostgres), cx)?;
        } else {
            self.action(Box::new(ConnectSupabase), cx)?;
        }
        let mut elapsed = started.elapsed();
        self.frames(2, cx).await;
        if !self.dialog_open(cx)? {
            return Err("A dialog did not open.".into());
        }
        let started = Instant::now();
        self.key("escape", cx)?;
        elapsed += started.elapsed();
        self.frames(2, cx).await;
        if self.dialog_open(cx)? {
            return Err("A dialog did not close.".into());
        }
        Ok(elapsed.as_secs_f64() * 1000.)
    }
}
