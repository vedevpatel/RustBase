//! Performance capture for the P0 benchmarks.
//!
//! Scripts (`--script launch|idle:S|diagonal:S`) drive a repeatable workload and
//! quit, with or without tracing. With `--features trace`, `--trace PATH` also
//! records GPUI's foreground journal (input, actions, draws, presentation,
//! skipped frames), app markers and memory samples, and writes them on quit as
//! Chrome trace JSON for <https://ui.perfetto.dev>. Without the feature the
//! marker functions compile to nothing.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use gpui_kit::*;

/// A scripted workload that ends by quitting the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Script {
    /// Quit once the first frame is drawn.
    Launch,
    /// Stay idle for the given seconds.
    Idle(u64),
    /// Scroll down and right with 120 wheel events per given second, three
    /// down for each one right (paced at 120 Hz; slower machines take longer
    /// but end on the same row and column), then stay idle for the second
    /// number of seconds (`diagonal:S:I`, default 0) to see what memory the
    /// scroll leaves behind.
    Diagonal(u64, u64),
    /// Drive keys, wheel and clicks at the ends of the grid, check the
    /// results and exit nonzero on failure (see `grid::run_check`).
    Check,
    #[cfg(feature = "trace")]
    PostgresFixture,
    #[cfg(feature = "trace")]
    KeychainFixture,
    #[cfg(feature = "trace")]
    SupabaseFixture,
    #[cfg(feature = "trace")]
    SwitcherFixture,
    #[cfg(feature = "trace")]
    SwitcherBench,
    #[cfg(feature = "trace")]
    ShellFixture,
    #[cfg(feature = "trace")]
    CatalogFixture,
    #[cfg(feature = "trace")]
    CatalogGallery,
    #[cfg(feature = "trace")]
    ConnectionFixture,
    #[cfg(feature = "trace")]
    CatalogBench,
    #[cfg(feature = "trace")]
    LaunchFixture,
}

impl Script {
    /// Whether the script measures the seeded grid, so a launch with it opens
    /// the grid instead of the project screen.
    pub fn uses_synthetic_grid(self) -> bool {
        matches!(
            self,
            Script::Launch | Script::Idle(_) | Script::Diagonal(..) | Script::Check
        )
    }

    /// Whether a launch opens the seeded grid instead of the project screen.
    /// `grid_requested` is any of `--grid`, `--seed`, `--rows` or `--row`;
    /// `--empty` always keeps the shell alone.
    pub fn opens_synthetic_grid(empty: bool, grid_requested: bool, script: Option<Self>) -> bool {
        !empty && (grid_requested || script.is_some_and(Self::uses_synthetic_grid))
    }

    pub fn parse(s: &str) -> Option<Self> {
        let mut parts = s.split(':');
        let name = parts.next()?;
        let mut numbers = Vec::new();
        for part in parts {
            numbers.push(part.parse::<u64>().ok()?);
        }
        match (name, numbers.as_slice()) {
            ("launch", []) => Some(Script::Launch),
            ("check", []) => Some(Script::Check),
            #[cfg(feature = "trace")]
            ("postgres-fixture", []) => Some(Script::PostgresFixture),
            #[cfg(feature = "trace")]
            ("keychain-fixture", []) => Some(Script::KeychainFixture),
            #[cfg(feature = "trace")]
            ("supabase-fixture", []) => Some(Script::SupabaseFixture),
            #[cfg(feature = "trace")]
            ("switcher-fixture", []) => Some(Script::SwitcherFixture),
            #[cfg(feature = "trace")]
            ("shell-fixture", []) => Some(Script::ShellFixture),
            #[cfg(feature = "trace")]
            ("catalog-fixture", []) => Some(Script::CatalogFixture),
            #[cfg(feature = "trace")]
            ("catalog-gallery", []) => Some(Script::CatalogGallery),
            #[cfg(feature = "trace")]
            ("connection-fixture", []) => Some(Script::ConnectionFixture),
            #[cfg(feature = "trace")]
            ("catalog-bench", []) => Some(Script::CatalogBench),
            #[cfg(feature = "trace")]
            ("launch-fixture", []) => Some(Script::LaunchFixture),
            #[cfg(feature = "trace")]
            ("switcher-bench", []) => Some(Script::SwitcherBench),
            ("idle", []) => Some(Script::Idle(60)),
            ("idle", [secs]) => Some(Script::Idle(*secs)),
            ("diagonal", []) => Some(Script::Diagonal(60, 0)),
            ("diagonal", [secs]) => Some(Script::Diagonal(*secs, 0)),
            ("diagonal", [secs, idle]) => Some(Script::Diagonal(*secs, *idle)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Options {
    pub trace: Option<PathBuf>,
    pub script: Option<Script>,
}

/// Starts recording if `--trace` was given. Call once, early in `run`.
pub fn start(options: &Options, launched: Instant, cx: &mut App) {
    #[cfg(feature = "trace")]
    if let Some(path) = &options.trace {
        recorder::start(
            path.clone(),
            launched,
            matches!(options.script, Some(Script::SwitcherBench)),
            cx,
        );
    }
    #[cfg(not(feature = "trace"))]
    let _ = (options, launched, cx);
}

/// Records that the main window is open and starts the script, if any.
pub fn window_opened(options: &Options, launched: Instant, handle: AnyWindowHandle, cx: &mut App) {
    mark("window opened");
    #[cfg(feature = "trace")]
    let _ = handle.update(cx, |_, window, _| {
        recorder::note_window(window.scale_factor(), window.viewport_size())
    });
    if let Some(script) = options.script {
        run_script(script, launched, handle, cx);
    }
}

/// An instant marker on the trace timeline.
pub fn mark(name: &str) {
    #[cfg(feature = "trace")]
    recorder::mark(name);
    #[cfg(not(feature = "trace"))]
    let _ = name;
}

/// Records a timestamp gathered by a worker on the foreground trace.
#[cfg(feature = "trace")]
pub fn mark_at(name: &str, at: Instant) {
    recorder::mark_at(name, at);
}

/// Asks for a marker named `name` the next time a view reports a drawn key
/// that starts with `prefix`. Lets a benchmark time an input until the frame
/// that shows the right content, not just any frame.
#[cfg(feature = "trace")]
pub fn arm_drawn(name: &str, prefix: String) {
    expect::arm(name, prefix);
}

/// Whether an armed marker is still waiting for its frame.
#[cfg(feature = "trace")]
pub fn drawn_pending() -> bool {
    expect::pending()
}

/// Drops an armed marker that no frame answered, so it cannot fire late and
/// be paired with a later input.
#[cfg(feature = "trace")]
pub fn disarm_drawn() {
    expect::disarm();
}

/// Called from `render` with a key naming what the view is about to draw.
/// Does nothing unless a benchmark armed a matching marker.
#[inline(always)]
pub fn drawn(key: impl FnOnce() -> String) {
    #[cfg(feature = "trace")]
    expect::drawn(key);
    #[cfg(not(feature = "trace"))]
    let _ = key;
}

#[cfg(feature = "trace")]
mod expect {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    static ARMED: AtomicBool = AtomicBool::new(false);
    static WANTED: Mutex<Option<(String, String)>> = Mutex::new(None);

    pub fn arm(name: &str, prefix: String) {
        *WANTED.lock().unwrap_or_else(|e| e.into_inner()) = Some((name.to_owned(), prefix));
        ARMED.store(true, Ordering::Release);
    }

    pub fn pending() -> bool {
        ARMED.load(Ordering::Acquire)
    }

    pub fn disarm() {
        *WANTED.lock().unwrap_or_else(|e| e.into_inner()) = None;
        ARMED.store(false, Ordering::Release);
    }

    pub fn drawn(key: impl FnOnce() -> String) {
        if !ARMED.load(Ordering::Acquire) {
            return;
        }
        let key = key();
        let mut wanted = WANTED.lock().unwrap_or_else(|e| e.into_inner());
        if wanted
            .as_ref()
            .is_some_and(|(_, prefix)| key.starts_with(prefix.as_str()))
            && let Some((name, _)) = wanted.take()
        {
            ARMED.store(false, Ordering::Release);
            super::mark(&name);
        }
    }
}

/// A sample of a named value over time, such as the first visible row.
pub fn counter(name: &'static str, value: f64) {
    #[cfg(feature = "trace")]
    recorder::counter(name, value);
    #[cfg(not(feature = "trace"))]
    let _ = (name, value);
}

/// How long opening the local database and reading the saved projects took,
/// both on the thread that creates the window.
static STORAGE: OnceLock<(Duration, Duration)> = OnceLock::new();
/// How long reading the cached catalogs into memory took, in the background.
static WARM: OnceLock<Duration> = OnceLock::new();
/// When the project list was first drawn.
static LIST_DRAWN: OnceLock<Instant> = OnceLock::new();

/// Records what `open_store` and `Workspace::load` cost at startup.
pub fn storage_loaded(open: Duration, load: Duration) {
    let _ = STORAGE.set((open, load));
}

/// Records how long the background cache read took.
pub fn cache_warmed(took: Duration) {
    let _ = WARM.set(took);
}

/// Called each time the project list is drawn; only the first counts.
#[inline]
pub fn list_drawn() {
    if LIST_DRAWN.get().is_none() {
        let _ = LIST_DRAWN.set(Instant::now());
    }
}

/// Reports when the grid first built cells or the project list was first
/// drawn, then quits. Gives up after `frames` frames, for an empty grid.
fn wait_for_cells(launched: Instant, frames: u32, window: &mut Window, cx: &mut App) {
    let cells = crate::grid::first_cell_at();
    let list = LIST_DRAWN.get().copied();
    match cells.or(list) {
        Some(_) => {
            if let Some(at) = cells {
                eprintln!(
                    "launch: first cells in {:?}",
                    at.saturating_duration_since(launched)
                );
            }
            if let Some(at) = list {
                eprintln!(
                    "launch: project list drawn in {:?}",
                    at.saturating_duration_since(launched)
                );
            }
            if let Some((open, load)) = STORAGE.get() {
                eprintln!("launch: storage open {open:?}, workspace load {load:?}");
            }
            if let Some(took) = WARM.get() {
                eprintln!("launch: cache warm {took:?}");
            }
            cx.quit();
        }
        None if frames == 0 => cx.quit(),
        None => {
            window
                .on_next_frame(move |window, cx| wait_for_cells(launched, frames - 1, window, cx));
            window.refresh();
        }
    }
}

fn run_script(script: Script, launched: Instant, handle: AnyWindowHandle, cx: &mut App) {
    mark(&format!("script start: {script:?}"));
    match script {
        Script::Launch => {
            let _ = handle.update(cx, |_, window, _| {
                window.on_next_frame(move |window, cx| {
                    eprintln!("launch: first frame in {:?}", launched.elapsed());
                    wait_for_cells(launched, 60, window, cx);
                });
                window.refresh();
            });
        }
        Script::Idle(secs) => {
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(Duration::from_secs(secs))
                    .await;
                cx.update(|cx| cx.quit());
            })
            .detach();
        }
        // Needs the grid, so `main` starts it.
        Script::Check => {}
        #[cfg(feature = "trace")]
        Script::PostgresFixture => {}
        #[cfg(feature = "trace")]
        Script::KeychainFixture => {}
        #[cfg(feature = "trace")]
        Script::SupabaseFixture => {}
        #[cfg(feature = "trace")]
        Script::SwitcherFixture => {}
        #[cfg(feature = "trace")]
        Script::SwitcherBench => {}
        #[cfg(feature = "trace")]
        Script::ShellFixture => {}
        #[cfg(feature = "trace")]
        Script::CatalogFixture => {}
        #[cfg(feature = "trace")]
        Script::CatalogGallery => {}
        #[cfg(feature = "trace")]
        Script::ConnectionFixture => {}
        #[cfg(feature = "trace")]
        Script::CatalogBench => {}
        #[cfg(feature = "trace")]
        Script::LaunchFixture => {}
        Script::Diagonal(secs, idle) => {
            cx.spawn(async move |cx| {
                // A fixed event count, not a deadline, so every machine ends on
                // the same row and traces can be compared row for row.
                let start = Instant::now();
                let total = secs * 120;
                let mut events = 0u64;
                while events < total {
                    // About one event per 120 Hz frame, aimed at the grid.
                    // GPUI applies only the larger axis of each wheel event,
                    // so every fourth event scrolls right and the rest down.
                    let delta = if events % 4 == 3 {
                        point(px(-24.), px(0.))
                    } else {
                        point(px(0.), px(-24.))
                    };
                    let sent = cx.update_window(handle, |_, window, cx| {
                        let size = window.viewport_size();
                        window.dispatch_event(
                            PlatformInput::Scroll(ScrollEvent {
                                position: point(size.width * 0.65, size.height * 0.5),
                                delta: ScrollDelta::Pixels(delta),
                                touch_phase: TouchPhase::Moved,
                                ..Default::default()
                            }),
                            cx,
                        );
                    });
                    if sent.is_err() {
                        return;
                    }
                    events += 1;
                    cx.background_executor()
                        .timer(Duration::from_micros(8_333))
                        .await;
                }
                eprintln!(
                    "diagonal: sent {events} scroll events in {:.1} s",
                    start.elapsed().as_secs_f64()
                );
                // Let the last scroll draw, so the trace records where it ended.
                let _ = cx.update_window(handle, |_, window, _| window.refresh());
                cx.background_executor()
                    .timer(Duration::from_millis(250) + Duration::from_secs(idle))
                    .await;
                cx.update(|cx| cx.quit());
            })
            .detach();
        }
    }
}

#[cfg(feature = "trace")]
mod recorder {
    use std::cell::RefCell;
    use std::fmt::Write as _;
    use std::path::PathBuf;
    use std::process::Command;
    use std::time::{Duration, Instant};

    use gpui_kit::profiler::PresentTiming;
    use gpui_kit::profiler::journal::{
        ForegroundEvent, ForegroundJournalCollector, ForegroundJournalEntry, IntervalBoundary,
    };
    use gpui_kit::*;

    use super::alloc;

    const DRAIN_EVERY: Duration = Duration::from_millis(100);

    enum Kind {
        Span { end: Instant, args: String },
        Mark,
        Counter(f64),
    }

    struct Event {
        name: String,
        cat: &'static str,
        at: Instant,
        kind: Kind,
    }

    struct Recorder {
        path: PathBuf,
        t0: Instant,
        collector: ForegroundJournalCollector,
        events: Vec<Event>,
        lost: u64,
        first_present: bool,
        first_input: bool,
        window_open: bool,
        record_frame_signals: bool,
        refresh: Option<Duration>,
        scale: Option<f32>,
        viewport: Option<Size<Pixels>>,
    }

    thread_local! {
        static RECORDER: RefCell<Option<Recorder>> = const { RefCell::new(None) };
    }

    fn with(f: impl FnOnce(&mut Recorder)) {
        RECORDER.with_borrow_mut(|r| {
            if let Some(r) = r {
                f(r)
            }
        });
    }

    pub fn start(path: PathBuf, t0: Instant, record_frame_signals: bool, cx: &mut App) {
        gpui_kit::profiler::set_trace_enabled(true);
        let collector = cx.foreground_journal().collector();
        RECORDER.set(Some(Recorder {
            path,
            t0,
            collector,
            events: Vec::with_capacity(1 << 16),
            lost: 0,
            first_present: false,
            first_input: false,
            window_open: false,
            record_frame_signals,
            refresh: None,
            scale: None,
            viewport: None,
        }));
        mark("process start");
        with(|r| r.events.last_mut().unwrap().at = t0);

        cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(DRAIN_EVERY).await;
                drain();
                sample_memory();
            }
        })
        .detach();

        cx.on_app_quit(|_| {
            drain();
            sample_memory();
            write();
            async {}
        })
        .detach();
    }

    pub fn note_window(scale: f32, viewport: Size<Pixels>) {
        with(|r| {
            r.window_open = true;
            r.scale = Some(scale);
            r.viewport = Some(viewport);
        });
    }

    pub fn mark(name: &str) {
        mark_at(name, Instant::now());
    }

    pub fn mark_at(name: &str, at: Instant) {
        with(|r| {
            r.events.push(Event {
                name: name.into(),
                cat: "app",
                at,
                kind: Kind::Mark,
            })
        });
    }

    pub fn counter(name: &'static str, value: f64) {
        let at = Instant::now();
        with(|r| {
            r.events.push(Event {
                name: name.into(),
                cat: "app",
                at,
                kind: Kind::Counter(value),
            })
        });
    }

    fn sample_memory() {
        let at = Instant::now();
        let heap = alloc::live_bytes() as f64 / 1_048_576.;
        let footprint = super::footprint_bytes().map(|b| b as f64 / 1_048_576.);
        with(|r| {
            r.events.push(Event {
                name: "heap MB".into(),
                cat: "memory",
                at,
                kind: Kind::Counter(heap),
            });
            if let Some(mb) = footprint {
                r.events.push(Event {
                    name: "footprint MB".into(),
                    cat: "memory",
                    at,
                    kind: Kind::Counter(mb),
                });
            }
        });
    }

    fn drain() {
        with(|r| {
            let drained = r.collector.collect_unseen();
            r.lost += drained.lost;
            for entry in drained.entries {
                r.record(entry);
            }
        });
    }

    impl Recorder {
        fn span(
            &mut self,
            name: String,
            cat: &'static str,
            start: Instant,
            end: Instant,
            args: String,
        ) {
            self.events.push(Event {
                name,
                cat,
                at: start,
                kind: Kind::Span { end, args },
            });
        }

        /// A platform submission, whether or not it completed a drawn frame.
        fn present(&mut self, t: PresentTiming) {
            if !self.first_present {
                self.first_present = true;
                self.milestone("first presented frame", t.present_end);
            }
            self.span(
                "present".into(),
                "frame",
                t.present_start,
                t.present_end,
                String::new(),
            );
        }

        fn milestone(&mut self, name: &str, at: Instant) {
            self.events.push(Event {
                name: name.into(),
                cat: "launch",
                at,
                kind: Kind::Mark,
            });
            eprintln!("trace: {name} at {:?}", at.duration_since(self.t0));
        }

        fn record(&mut self, entry: ForegroundJournalEntry) {
            match entry {
                ForegroundJournalEntry::Event(event) => match event {
                    ForegroundEvent::Input(t) => {
                        if self.window_open && !self.first_input {
                            self.first_input = true;
                            self.milestone("first input", t.start);
                        }
                        let args = format!(r#"{{"invalidated":{}}}"#, t.caused_invalidation);
                        self.span(format!("input: {}", t.kind), "input", t.start, t.end, args);
                    }
                    ForegroundEvent::Action(t) => self.span(
                        format!("action: {}", t.name),
                        "action",
                        t.start,
                        t.end,
                        String::new(),
                    ),
                    ForegroundEvent::Draw(t) => {
                        self.refresh = self.refresh.or(t.refresh_interval);
                        let dirty = t
                            .dirty_at
                            .map(|d| t.draw_start.duration_since(d).as_secs_f64() * 1e3)
                            .unwrap_or(-1.);
                        let args = format!(
                            r#"{{"invalidations":{},"dirty_to_draw_ms":{dirty:.3}}}"#,
                            t.invalidations
                        );
                        self.span("draw".into(), "frame", t.draw_start, t.draw_end, args);
                    }
                    ForegroundEvent::View(t) => self.span(
                        format!("{} {:?}", short_type(t.name), t.phase),
                        "view",
                        t.start,
                        t.end,
                        String::new(),
                    ),
                    ForegroundEvent::Present(t) => self.present(t),
                    ForegroundEvent::TaskPoll(t) => self.span(
                        format!("task {}:{}", t.location.file(), t.location.line()),
                        "task",
                        t.start,
                        t.end.0,
                        String::new(),
                    ),
                    ForegroundEvent::SmallPolls(_) => {}
                },
                ForegroundJournalEntry::Boundary(IntervalBoundary::Presented(p)) => {
                    self.present(p.presentation);
                    if let Some(latency) = p.dirty_to_present_duration() {
                        self.events.push(Event {
                            name: "dirty to present ms".into(),
                            cat: "frame",
                            at: p.presentation.present_end,
                            kind: Kind::Counter(latency.as_secs_f64() * 1e3),
                        });
                    }
                }
                ForegroundJournalEntry::Boundary(IntervalBoundary::FrameSkipped(s)) => {
                    self.events.push(Event {
                        name: format!("frame skipped: {:?}", s.reason),
                        cat: "frame",
                        at: s.at,
                        kind: Kind::Mark,
                    });
                }
                ForegroundJournalEntry::PlatformSignal(signal)
                    if self.record_frame_signals
                        && signal.source == FrameRequestSource::NativeCallback =>
                {
                    if let Some(at) = signal.signal_at {
                        self.events.push(Event {
                            name: "native frame signal".into(),
                            cat: "frame",
                            at,
                            kind: Kind::Mark,
                        });
                    }
                }
                ForegroundJournalEntry::Discontinuity { lost } => {
                    self.lost += lost;
                }
                _ => {}
            }
        }
    }

    fn short_type(name: &str) -> &str {
        let base = name.split('<').next().unwrap_or(name);
        base.rsplit("::").next().unwrap_or(base)
    }

    fn write() {
        RECORDER.with_borrow_mut(|r| {
            let Some(r) = r.take() else { return };
            let mut out = String::with_capacity(r.events.len() * 120);
            out.push_str(r#"{"displayTimeUnit":"ms","traceEvents":["#);
            for (i, e) in r.events.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let ts = e.at.saturating_duration_since(r.t0).as_secs_f64() * 1e6;
                let name = json(&e.name);
                match &e.kind {
                    Kind::Span { end, args } => {
                        let dur = end.saturating_duration_since(e.at).as_secs_f64() * 1e6;
                        let args = if args.is_empty() { "{}" } else { args };
                        let _ = write!(
                            out,
                            r#"{{"name":{name},"cat":"{}","ph":"X","ts":{ts:.1},"dur":{dur:.1},"pid":1,"tid":1,"args":{args}}}"#,
                            e.cat
                        );
                    }
                    Kind::Mark => {
                        let _ = write!(
                            out,
                            r#"{{"name":{name},"cat":"{}","ph":"i","s":"g","ts":{ts:.1},"pid":1,"tid":1}}"#,
                            e.cat
                        );
                    }
                    Kind::Counter(v) => {
                        let _ = write!(
                            out,
                            r#"{{"name":{name},"cat":"{}","ph":"C","ts":{ts:.1},"pid":1,"args":{{"value":{v}}}}}"#,
                            e.cat
                        );
                    }
                }
            }
            out.push_str(r#"],"otherData":{"#);
            let mut fields = machine();
            fields.push(("args", std::env::args().skip(1).collect::<Vec<_>>().join(" ")));
            fields.push(("journal entries lost", r.lost.to_string()));
            if let Some(refresh) = r.refresh {
                fields.push(("refresh interval ms", format!("{:.3}", refresh.as_secs_f64() * 1e3)));
            }
            if let Some(scale) = r.scale {
                fields.push(("scale factor", scale.to_string()));
            }
            if let Some(v) = r.viewport {
                fields.push(("viewport", format!("{} x {}", v.width.as_f32(), v.height.as_f32())));
            }
            for (i, (k, v)) in fields.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let _ = write!(out, "{}:{}", json(k), json(v));
            }
            out.push_str("}}");
            match std::fs::write(&r.path, out) {
                Ok(()) => eprintln!(
                    "trace: wrote {} events to {}",
                    r.events.len(),
                    r.path.display()
                ),
                Err(err) => eprintln!("trace: failed to write {}: {err}", r.path.display()),
            }
        });
    }

    /// Build and machine details for the trace header.
    fn machine() -> Vec<(&'static str, String)> {
        let run = |cmd: &str, args: &[&str]| {
            Command::new(cmd)
                .args(args)
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default()
        };
        let repo = env!("CARGO_MANIFEST_DIR");
        let dirty = !run(
            "git",
            &["-C", repo, "status", "--porcelain", "--untracked-files=no"],
        )
        .is_empty();
        let mut fields = vec![
            ("build sha", run("git", &["-C", repo, "rev-parse", "HEAD"])),
            ("build dirty", dirty.to_string()),
            (
                "profile",
                if cfg!(debug_assertions) {
                    "debug"
                } else {
                    "release"
                }
                .into(),
            ),
            ("package version", env!("CARGO_PKG_VERSION").into()),
        ];
        if cfg!(target_os = "macos") {
            let sysctl = |key: &str| run("sysctl", &["-n", key]);
            fields.push((
                "os",
                format!("macOS {}", run("sw_vers", &["-productVersion"])),
            ));
            fields.push(("model", sysctl("hw.model")));
            fields.push(("cpu", sysctl("machdep.cpu.brand_string")));
            let ram = sysctl("hw.memsize").parse::<u64>().unwrap_or(0) >> 30;
            fields.push(("ram GB", ram.to_string()));
            fields.push((
                "low power mode",
                run("pmset", &["-g"])
                    .contains("lowpowermode         1")
                    .to_string(),
            ));
        }
        fields
    }

    fn json(s: &str) -> String {
        let mut out = String::with_capacity(s.len() + 2);
        out.push('"');
        for c in s.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                c if (c as u32) < 0x20 => {
                    let _ = write!(out, "\\u{:04x}", c as u32);
                }
                c => out.push(c),
            }
        }
        out.push('"');
        out
    }
}

/// Counts live heap bytes, sampled into the trace.
#[cfg(feature = "trace")]
mod alloc {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicIsize, Ordering};

    static LIVE: AtomicIsize = AtomicIsize::new(0);

    pub fn live_bytes() -> usize {
        LIVE.load(Ordering::Relaxed).max(0) as usize
    }

    struct Counting;

    // SAFETY: forwards to the system allocator unchanged and only counts sizes.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            LIVE.fetch_add(layout.size() as isize, Ordering::Relaxed);
            unsafe { System.alloc(layout) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            LIVE.fetch_sub(layout.size() as isize, Ordering::Relaxed);
            unsafe { System.dealloc(ptr, layout) }
        }

        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            LIVE.fetch_add(layout.size() as isize, Ordering::Relaxed);
            unsafe { System.alloc_zeroed(layout) }
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            LIVE.fetch_add(
                new_size as isize - layout.size() as isize,
                Ordering::Relaxed,
            );
            unsafe { System.realloc(ptr, layout, new_size) }
        }
    }

    #[global_allocator]
    static GLOBAL: Counting = Counting;
}

/// The process's physical footprint, as Activity Monitor reports it.
#[cfg(all(feature = "trace", target_os = "macos"))]
pub(crate) fn footprint_bytes() -> Option<u64> {
    // Leading fields of `task_vm_info_data_t` from <mach/task_info.h>,
    // through `phys_footprint` (revision 1).
    #[repr(C, packed(4))]
    #[derive(Default)]
    struct TaskVmInfo {
        virtual_size: u64,
        region_count: i32,
        page_size: i32,
        resident_size: u64,
        resident_size_peak: u64,
        device: u64,
        device_peak: u64,
        internal: u64,
        internal_peak: u64,
        external: u64,
        external_peak: u64,
        reusable: u64,
        reusable_peak: u64,
        purgeable_volatile_pmap: u64,
        purgeable_volatile_resident: u64,
        purgeable_volatile_virtual: u64,
        compressed: u64,
        compressed_peak: u64,
        compressed_lifetime: u64,
        phys_footprint: u64,
    }
    const TASK_VM_INFO: u32 = 22;
    unsafe extern "C" {
        static mach_task_self_: u32;
        fn task_info(task: u32, flavor: u32, info: *mut i32, count: *mut u32) -> i32;
    }
    let mut info = TaskVmInfo::default();
    let mut count = (std::mem::size_of::<TaskVmInfo>() / 4) as u32;
    // SAFETY: `info` is a correctly sized, writable task_vm_info prefix and
    // `count` gives its length in 32-bit words, as task_info requires.
    let status = unsafe {
        task_info(
            mach_task_self_,
            TASK_VM_INFO,
            (&raw mut info).cast(),
            &mut count,
        )
    };
    (status == 0).then_some(info.phys_footprint)
}

#[cfg(all(feature = "trace", not(target_os = "macos")))]
pub(crate) fn footprint_bytes() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::Script;

    #[test]
    fn parses_scripts() {
        assert_eq!(Script::parse("launch"), Some(Script::Launch));
        assert_eq!(Script::parse("idle"), Some(Script::Idle(60)));
        assert_eq!(Script::parse("idle:5"), Some(Script::Idle(5)));
        assert_eq!(Script::parse("diagonal:60"), Some(Script::Diagonal(60, 0)));
        assert_eq!(
            Script::parse("diagonal:5:10"),
            Some(Script::Diagonal(5, 10))
        );
        assert_eq!(Script::parse("diagonal:5:10:1"), None);
        assert_eq!(Script::parse("check:1"), None);
        assert_eq!(Script::parse("check"), Some(Script::Check));
        assert_eq!(Script::parse("launch:3"), None);
        assert_eq!(Script::parse("diagonal:x"), None);
        assert_eq!(Script::parse("spin"), None);
    }

    #[test]
    fn a_normal_launch_opens_the_project_screen_not_the_grid() {
        assert!(!Script::opens_synthetic_grid(false, false, None));
    }

    #[test]
    fn grid_options_and_benchmark_scripts_still_open_the_grid() {
        // `--grid`, `--seed`, `--rows` or `--row` on their own.
        assert!(Script::opens_synthetic_grid(false, true, None));
        // The scripts that measure the grid need no option.
        for script in ["launch", "idle:5", "diagonal:5", "check"] {
            let script = Script::parse(script);
            assert!(Script::opens_synthetic_grid(false, false, script));
        }
    }

    #[test]
    fn scripts_for_other_screens_do_not_open_the_grid() {
        for script in ["postgres-fixture", "supabase-fixture", "switcher-fixture"] {
            let script = Script::parse(script);
            assert!(
                !Script::opens_synthetic_grid(false, false, script),
                "{script:?}"
            );
        }
    }

    #[test]
    fn empty_keeps_the_shell_alone_whatever_else_is_asked() {
        assert!(!Script::opens_synthetic_grid(true, true, None));
        assert!(!Script::opens_synthetic_grid(
            true,
            false,
            Some(Script::Launch)
        ));
    }
}
