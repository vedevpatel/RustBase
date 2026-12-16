//! `--script launch-fixture`: the launch screen's saved-projects list with
//! 0 to 10,000 projects, through the real window, at 1280×800, 900×600 and
//! the smallest window. Checks that only the rows in view are built, that the
//! first and last projects can be reached and opened by a real click, that
//! repeated names cannot be confused, that connection states and list changes
//! show, that the scroll position stays valid when the list shrinks, that
//! both connect actions stay in the window, and that drawing and scrolling
//! the list touch neither SQLite nor the keychain. Nothing connects: the
//! projects live in an in-memory store, their hosts do not resolve, and the
//! keychain is an in-memory one. Run it in a `trace` build.

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use super::*;
use crate::launch::Launch;
use crate::postgres::Endpoint;
use crate::supabase::cache::Cache;
use crate::supabase::keychain::AppSecrets;
use crate::supabase::store::{Profile, Store};
use crate::supabase::workspace::Workspace;

const COUNTS: [usize; 6] = [0, 1, 10, 200, 1_000, 10_000];
/// The two reference sizes, then the smallest the window allows.
const SIZES: [(f32, f32); 3] = [(1280., 800.), (900., 600.), (720., 480.)];
/// A row is 62 px plus its 1 px bottom border.
const PITCH: f32 = 63.;

pub fn run_launch(view: WeakEntity<RustBase>, window: AnyWindowHandle, cx: &mut App) {
    let fixture = Fixture {
        view,
        window,
        stray: Default::default(),
    };
    cx.spawn(async move |cx| {
        match fixture.launch_list(cx).await {
            Ok(()) => eprintln!(
                "launch fixture: 0 to 10,000 projects at 1280×800, 900×600 and 720×480; bounded rows, first and last opened by click, repeated names, connection state, adding and removing, scroll after shrinking, actions in the window, no SQLite or keychain while drawing"
            ),
            Err(error) => {
                eprintln!("launch fixture failed: {error}");
                std::process::exit(1);
            }
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// A valid, distinct Supabase project ref: twenty lowercase letters.
fn project_ref(mut index: usize) -> String {
    let mut letters = vec![b'a'; 20];
    for slot in letters.iter_mut().rev() {
        *slot = b'a' + (index % 26) as u8;
        index /= 26;
    }
    String::from_utf8(letters).expect("ascii")
}

/// `count` saved projects in a fresh in-memory store: every third is a plain
/// PostgreSQL server, the rest belong to two Supabase accounts, and each name
/// is used twice, so only the id tells two rows apart.
fn seeded(count: usize) -> Workspace {
    let store = Arc::new(Store::open_in_memory().expect("in-memory store"));
    let accounts = [
        store.add_account("Acme").expect("account"),
        store.add_account("Globex").expect("account"),
    ];
    for index in 0..count {
        let endpoint = Endpoint {
            host: format!("p{index}.launch-fixture.invalid"),
            port: 5432,
            database: "postgres".into(),
            user: "reader".into(),
            ca_file: None,
        };
        let name = format!("Project {:05}", index / 2);
        let profile = match index % 3 {
            0 => Profile::new(None, None, &name, &endpoint),
            n => Profile::new(
                Some(accounts[n - 1].id.clone()),
                Some(project_ref(index)),
                &name,
                &endpoint,
            ),
        };
        store.save_profile(&profile).expect("profile");
    }
    let cache = Cache::new(store.clone());
    Workspace::load(store, cache).expect("workspace")
}

/// What the list looked like after one frame.
#[derive(Debug)]
struct Seen {
    /// Rows built for the latest frame, including the one GPUI measures.
    built: usize,
    shown: Range<usize>,
    rows: Vec<(String, Link)>,
    /// The list's own bounds and scroll offset (negative when scrolled).
    list: Bounds<Pixels>,
    offset: f32,
    /// Heading, list or empty state, actions.
    column: Vec<Bounds<Pixels>>,
    viewport: Size<Pixels>,
    count: usize,
}

impl Seen {
    /// How many rows the list's height can show, counting a partial row at
    /// each end.
    fn capacity(&self) -> usize {
        ((self.list.size.height.as_f32() - 1.) / PITCH).ceil() as usize + 1
    }

    /// The rows built for one frame are a screenful plus GPUI's measured
    /// row, however many projects there are.
    fn bounded(&self, built: usize) -> bool {
        built <= self.capacity() + 2
    }
}

impl Fixture {
    fn launch_view(&self, cx: &mut AsyncApp) -> Result<Entity<Launch>, String> {
        self.read(cx, |view, _, _| view.launch.clone())
    }

    fn memory_reads(&self, cx: &mut AsyncApp) -> Result<usize, String> {
        self.read(cx, |view, _, _| match view.secrets.as_ref() {
            AppSecrets::Memory(secrets) => secrets.total_reads(),
            AppSecrets::Os(_) => usize::MAX,
        })
    }

    /// How many saved projects have a pane.
    fn open_panes(&self, cx: &mut AsyncApp) -> Result<usize, String> {
        self.read(cx, |view, _, cx| {
            view.workspace
                .read(cx)
                .profiles()
                .iter()
                .filter(|p| view.project_pane(&p.id).is_some())
                .count()
        })
    }

    /// Replaces the saved projects with `count` new ones and shows the list.
    async fn reseed(&self, count: usize, cx: &mut AsyncApp) -> Result<(), String> {
        let workspace = seeded(count);
        self.update(cx, |view, _, cx| {
            view.workspace.update(cx, |current, cx| {
                *current = workspace;
                cx.notify();
            });
            view.show_launch(cx);
        })?;
        self.frames(2, cx).await;
        Ok(())
    }

    /// Lets one frame draw and reports what the list built for it.
    async fn seen(&self, cx: &mut AsyncApp) -> Result<Seen, String> {
        let launch = self.launch_view(cx)?;
        // Wait for a new render; the probe then holds that frame's rows.
        let renders = cx.update(|cx| launch.update(cx, |launch, _| launch.probe().renders));
        for _ in 0..30 {
            self.frame(cx).await;
            if cx.update(|cx| launch.update(cx, |launch, _| launch.probe().renders)) > renders {
                break;
            }
        }
        let count = self.read(cx, |view, _, cx| view.workspace.read(cx).profiles().len())?;
        let viewport = self.read(cx, |_, window, _| window.viewport_size())?;
        Ok(cx.update(|cx| {
            launch.update(cx, |launch, _| {
                let (list, offset) = {
                    let state = launch.scroll_handle().0.borrow();
                    (
                        state.base_handle.bounds(),
                        state.base_handle.offset().y.as_f32(),
                    )
                };
                let probe = launch.probe();
                Seen {
                    built: probe.built,
                    shown: probe.shown.clone(),
                    rows: probe.rows.clone(),
                    list,
                    offset,
                    column: probe.column.borrow().clone(),
                    viewport,
                    count,
                }
            })
        }))
    }

    async fn scroll_to(
        &self,
        index: usize,
        strategy: ScrollStrategy,
        cx: &mut AsyncApp,
    ) -> Result<Seen, String> {
        let launch = self.launch_view(cx)?;
        cx.update(|cx| {
            launch.update(cx, |launch, cx| {
                launch.scroll_handle().scroll_to_item(index, strategy);
                cx.notify();
            })
        });
        self.frame(cx).await;
        self.seen(cx).await
    }

    /// Clicks the row for list position `index`, which must be on screen,
    /// and returns the project that became active.
    async fn click_row(
        &self,
        seen: &Seen,
        index: usize,
        cx: &mut AsyncApp,
    ) -> Result<Option<String>, String> {
        let top = seen.list.origin.y.as_f32() + 1. + index as f32 * PITCH + seen.offset;
        let position = point(
            seen.list.origin.x + seen.list.size.width / 2.,
            px(top + PITCH / 2.),
        );
        let modifiers = Modifiers::default();
        for event in [
            PlatformInput::MouseMove(MouseMoveEvent {
                position,
                pressed_button: None,
                modifiers,
            }),
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers,
                click_count: 1,
                first_mouse: false,
            }),
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers,
                click_count: 1,
            }),
        ] {
            cx.update_window(self.window, |_, window, cx| {
                window.dispatch_event(event, cx);
            })
            .map_err(|_| "The window closed.".to_string())?;
        }
        self.frames(2, cx).await;
        let opened = self.read(cx, |view, _, cx| {
            (view.shell.screen == Screen::Project)
                .then(|| view.workspace.read(cx).active().map(|p| p.id.clone()))
                .flatten()
        })?;
        self.update(cx, |view, _, cx| view.show_launch(cx))?;
        self.frames(2, cx).await;
        Ok(opened)
    }

    fn profile_at(&self, index: usize, cx: &mut AsyncApp) -> Result<(String, String), String> {
        self.read(cx, |view, _, cx| {
            let profile = &view.workspace.read(cx).profiles()[index];
            (profile.id.clone(), profile.name.clone())
        })
    }

    /// A real key press: down, then up, as a button needs to activate.
    fn key_press(&self, key: &'static str, cx: &mut AsyncApp) -> Result<(), String> {
        let keystroke = Keystroke::parse(key).map_err(|e| e.to_string())?;
        cx.update_window(self.window, |_, window, cx| {
            window.dispatch_event(
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: keystroke.clone(),
                    is_held: false,
                    prefer_character_input: false,
                }),
                cx,
            );
            window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
        })
        .map_err(|_| "The window closed.".to_string())
    }

    /// The launch screen with `count` projects, scrolled to the top, with
    /// focus where the window starts.
    async fn keyboard_start(&self, count: usize, cx: &mut AsyncApp) -> Result<(), String> {
        self.reseed(count, cx).await?;
        self.scroll_to(0, ScrollStrategy::Top, cx).await?;
        self.update(cx, |view, window, cx| window.focus(&view.focus, cx))?;
        self.frame(cx).await;
        Ok(())
    }

    /// Presses Tab `tabs` times from the start, then `key`, and says what
    /// opened: a row's position, or the screen.
    async fn keyboard_outcome(
        &self,
        count: usize,
        keys: &[&'static str],
        cx: &mut AsyncApp,
    ) -> Result<String, String> {
        self.keyboard_start(count, cx).await?;
        // No wait between keys, as with key repeat: the window redraws
        // before each key when it needs to.
        for key in keys {
            self.key_press(key, cx)?;
        }
        self.frames(2, cx).await;
        let dialog = self.dialog_open(cx)?;
        let outcome = self.read(cx, |view, _, cx| {
            let workspace = view.workspace.read(cx);
            match view.shell.screen {
                Screen::Project => workspace
                    .active()
                    .and_then(|p| workspace.profiles().iter().position(|q| q.id == p.id))
                    .map_or("project ?".to_owned(), |i| format!("row {i}")),
                Screen::Supabase => "Supabase".to_owned(),
                _ if dialog => "PostgreSQL".to_owned(),
                _ => "nothing".to_owned(),
            }
        })?;
        if self.dialog_open(cx)? {
            self.key("escape", cx)?;
            self.frames(2, cx).await;
        }
        self.update(cx, |view, _, cx| view.show_launch(cx))?;
        self.frame(cx).await;
        Ok(outcome)
    }

    /// Keyboard access as it was when every row was built: Tab and
    /// Shift-Tab reach every project and both actions, Enter and Space open
    /// the focused row, and a focused row that scrolled out of view still
    /// answers Enter and Tab.
    async fn keyboard(&self, cx: &mut AsyncApp) -> Result<(), String> {
        let started = Instant::now();
        let tabs = |n: usize| vec!["tab"; n];
        let with = |mut keys: Vec<&'static str>, more: &[&'static str]| {
            keys.extend_from_slice(more);
            keys
        };
        for count in [3usize, 200] {
            let at = |what: &str| {
                format!(
                    "keyboard, {count} projects: {what} (after {:?})",
                    started.elapsed()
                )
            };
            // Stop 1 is the header; rows follow, then the two actions.
            let cases: Vec<(Vec<&'static str>, String)> = vec![
                (with(tabs(2), &["enter"]), "row 0".into()),
                (with(tabs(2), &["space"]), "row 0".into()),
                (
                    with(tabs(count + 1), &["enter"]),
                    format!("row {}", count - 1),
                ),
                (with(tabs(count + 2), &["enter"]), "Supabase".into()),
                (with(tabs(count + 3), &["space"]), "PostgreSQL".into()),
                // Back from the first action to the last project, and on up.
                (
                    with(tabs(count + 2), &["shift-tab", "enter"]),
                    format!("row {}", count - 1),
                ),
                (
                    with(tabs(count + 2), &["shift-tab", "shift-tab", "enter"]),
                    format!("row {}", count - 2),
                ),
                // Back past the first row: the header, which opens nothing.
                (with(tabs(2), &["shift-tab", "enter"]), "nothing".into()),
            ];
            let mut cases = cases;
            if count > 20 {
                // Rows far beyond the ones in view.
                cases.push((with(tabs(12), &["enter"]), "row 10".into()));
                cases.push((with(tabs(101), &["enter"]), "row 99".into()));
            }
            for (keys, expected) in cases {
                let outcome = self.keyboard_outcome(count, &keys, cx).await?;
                let shown = format!(
                    "{} Tab, then {}",
                    keys.iter().filter(|k| **k == "tab").count(),
                    keys.iter()
                        .filter(|k| **k != "tab")
                        .copied()
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                check(
                    outcome == expected,
                    &at(&format!("{shown} opened {outcome}, expected {expected}")),
                )?;
            }

            // A focused row scrolled out of view still answers Enter, and
            // Tab goes on from it.
            if count > 20 {
                for (then, expected) in
                    [(&["enter"][..], "row 0"), (&["tab", "enter"][..], "row 1")]
                {
                    self.keyboard_start(count, cx).await?;
                    for key in ["tab", "tab"] {
                        self.key_press(key, cx)?;
                        self.frame(cx).await;
                    }
                    self.scroll_to(count - 1, ScrollStrategy::Bottom, cx)
                        .await?;
                    self.frames(2, cx).await;
                    for key in then {
                        self.key_press(key, cx)?;
                        self.frame(cx).await;
                    }
                    self.frames(2, cx).await;
                    let opened = self.read(cx, |view, _, cx| {
                        let workspace = view.workspace.read(cx);
                        (view.shell.screen == Screen::Project)
                            .then(|| {
                                workspace.active().and_then(|p| {
                                    workspace.profiles().iter().position(|q| q.id == p.id)
                                })
                            })
                            .flatten()
                    })?;
                    check(
                        opened.map(|i| format!("row {i}")).as_deref() == Some(expected),
                        &at(&format!(
                            "focused row 0 scrolled out of view, then {then:?}: opened {opened:?}, expected {expected}"
                        )),
                    )?;
                    self.update(cx, |view, _, cx| view.show_launch(cx))?;
                    self.frame(cx).await;
                }
            }

            // Back on the launch screen after opening a project by keyboard,
            // focus starts over from the top of the window.
            self.keyboard_outcome(count, &with(tabs(2), &["enter"]), cx)
                .await?;
            let root = self.read(cx, |view, window, _| view.focus.is_focused(window))?;
            check(
                root,
                &at("returning to the launch screen must leave focus where the window starts"),
            )?;
        }
        eprintln!(
            "launch fixture: keyboard, Tab and Shift-Tab through every project and both actions, Enter and Space, a focused row out of view"
        );
        Ok(())
    }

    pub(super) async fn launch_list(&self, cx: &mut AsyncApp) -> Result<(), String> {
        let started = Instant::now();
        let at = |what: &str| format!("{what} (after {:?})", started.elapsed());
        self.frames(2, cx).await;
        self.update(cx, |view, _, _| {
            view.secrets = Rc::new(AppSecrets::Memory(Default::default()));
        })?;

        // The check can fail: a list that built every row is not bounded.
        let fake = Seen {
            built: 0,
            shown: 0..0,
            rows: Vec::new(),
            list: Bounds::new(point(px(0.), px(0.)), size(px(462.), px(504.))),
            offset: 0.,
            column: Vec::new(),
            viewport: size(px(1280.), px(800.)),
            count: 200,
        };
        check(
            !fake.bounded(200) && fake.bounded(fake.capacity() + 2),
            &at("the bound check cannot tell an eager list from a virtualized one"),
        )?;

        // `RUSTBASE_LAUNCH_COUNTS=200,10000` runs only those counts.
        let counts: Vec<usize> = std::env::var("RUSTBASE_LAUNCH_COUNTS")
            .ok()
            .map(|list| {
                list.split(',')
                    .filter_map(|n| n.trim().parse().ok())
                    .collect()
            })
            .filter(|list: &Vec<usize>| !list.is_empty())
            .unwrap_or_else(|| COUNTS.to_vec());
        for count in counts {
            self.reseed(count, cx).await?;
            for (width, height) in SIZES {
                self.resize(width, height, cx).await?;
                let size_name = format!("{width}×{height}");
                let at = |what: &str| at(&format!("{count} projects, {size_name}: {what}"));
                let seen = self.seen(cx).await?;
                check(seen.count == count, &at("the seed did not load"))?;
                eprintln!(
                    "launch fixture: {count:>6} projects at {size_name:>9}: {:>5} rows built in one frame, {:>2} on screen",
                    seen.built,
                    seen.shown.len()
                );

                // Heading, list or empty state, actions: all inside the window.
                check(
                    seen.column.len() == 3,
                    &at(&format!(
                        "expected 3 column parts, found {}",
                        seen.column.len()
                    )),
                )?;
                let inside = |b: &Bounds<Pixels>| {
                    b.origin.y >= px(0.)
                        && b.bottom() <= seen.viewport.height
                        && b.size.height > px(0.)
                };
                check(
                    seen.column.iter().all(inside),
                    &at(&format!(
                        "heading, list and both connect actions must be inside the {}px-high window: {:?}",
                        seen.viewport.height.as_f32(),
                        seen.column
                    )),
                )?;

                if count == 0 {
                    check(
                        seen.built == 0 && seen.shown.is_empty(),
                        &at("an empty list must build no rows"),
                    )?;
                    continue;
                }
                check(
                    seen.bounded(seen.built),
                    &at(&format!(
                        "built {} rows in one frame; a screenful is {}",
                        seen.built,
                        seen.capacity()
                    )),
                )?;
                check(
                    seen.shown.len() <= seen.capacity() && seen.shown.end <= count,
                    &at(&format!("showed rows {:?}", seen.shown)),
                )?;
                // A list that fits is drawn whole, at its natural height.
                let natural = count as f32 * PITCH + 1.;
                if natural <= seen.list.size.height.as_f32() + 0.5 {
                    check(
                        seen.shown == (0..count),
                        &at(&format!(
                            "a short list must show every row: {:?}",
                            seen.shown
                        )),
                    )?;
                }

                // No I/O while drawing and scrolling, and nothing opened.
                let panes = self.open_panes(cx)?;
                let (uses, reads) = (Store::uses(), self.memory_reads(cx)?);
                self.scroll_to(count / 2, ScrollStrategy::Center, cx)
                    .await?;
                let bottom = self
                    .scroll_to(count - 1, ScrollStrategy::Bottom, cx)
                    .await?;
                let top = self.scroll_to(0, ScrollStrategy::Top, cx).await?;
                check(
                    Store::uses() == uses && self.memory_reads(cx)? == reads,
                    &at(&format!(
                        "drawing and scrolling the list used SQLite {} times and the keychain {} times",
                        Store::uses() - uses,
                        self.memory_reads(cx)?.saturating_sub(reads)
                    )),
                )?;
                for seen in [&bottom, &top] {
                    check(
                        seen.bounded(seen.built),
                        &at(&format!("built {} rows while scrolled", seen.built)),
                    )?;
                }
                check(
                    self.open_panes(cx)? == panes,
                    &at("drawing the list must not open or connect a project"),
                )?;

                // First and last are reachable, and a click opens the right one.
                check(
                    top.shown.start == 0 && top.offset == 0.,
                    &at(&format!(
                        "could not scroll to the first project: {:?}",
                        top.shown
                    )),
                )?;
                check(
                    bottom.shown.end == count,
                    &at(&format!(
                        "could not scroll to the last project: {:?}",
                        bottom.shown
                    )),
                )?;
                let (first, _) = self.profile_at(0, cx)?;
                let seen = self.scroll_to(0, ScrollStrategy::Top, cx).await?;
                check(
                    self.click_row(&seen, 0, cx).await?.as_deref() == Some(first.as_str()),
                    &at("clicking the first row must open the first project"),
                )?;
                let (last, last_name) = self.profile_at(count - 1, cx)?;
                let seen = self
                    .scroll_to(count - 1, ScrollStrategy::Bottom, cx)
                    .await?;
                check(
                    self.click_row(&seen, count - 1, cx).await?.as_deref() == Some(last.as_str()),
                    &at("clicking the last row must open the last project"),
                )?;
                if count >= 2 {
                    // The two last rows share a name; the click must still
                    // open the row's own profile.
                    let (twin, twin_name) = self.profile_at(count - 2, cx)?;
                    check(
                        twin_name == last_name && twin != last,
                        &at("the seed must give the last two projects one name"),
                    )?;
                    let seen = self
                        .scroll_to(count - 1, ScrollStrategy::Bottom, cx)
                        .await?;
                    let opened = self.click_row(&seen, count - 2, cx).await?;
                    check(
                        opened.as_deref() == Some(twin.as_str()),
                        &at(&format!(
                            "a project with a repeated name must open itself ({twin}), not its twin ({last}); opened {opened:?}, list {:?} offset {} rows {:?}",
                            seen.list, seen.offset, seen.shown
                        )),
                    )?;
                }
                // Back on the launch screen after opening projects.
                let back = self.seen(cx).await?;
                check(
                    self.read(cx, |view, _, _| view.shell.screen == Screen::Launch)?
                        && back.bounded(back.built)
                        && !back.shown.is_empty(),
                    &at("returning to the launch screen must draw the list again"),
                )?;
            }
        }

        // The rest runs at 1280×800.
        self.resize(1280., 800., cx).await?;
        self.keyboard(cx).await?;
        self.reseed(1_000, cx).await?;
        let at = |what: &str| at(&format!("1,000 projects: {what}"));

        // A connection state change shows on its row.
        let seen = self.scroll_to(500, ScrollStrategy::Center, cx).await?;
        let (id, _) = seen.rows.first().cloned().ok_or("no rows shown")?;
        self.update(cx, |view, _, cx| {
            view.workspace.update(cx, |workspace, cx| {
                *workspace.link_mut(&id).expect("listed") = Link::Online;
                cx.notify();
            })
        })?;
        let seen = self.seen(cx).await?;
        check(
            seen.rows
                .iter()
                .any(|(row, link)| row == &id && *link == Link::Online),
            &at("a project that came online must show it"),
        )?;
        check(
            seen.rows
                .iter()
                .filter(|(_, link)| *link == Link::Online)
                .count()
                == 1,
            &at("only that project may show online"),
        )?;

        // The mouse wheel scrolls the list.
        let seen = self.scroll_to(0, ScrollStrategy::Top, cx).await?;
        let position = seen.list.center();
        cx.update_window(self.window, |_, window, cx| {
            window.dispatch_event(
                PlatformInput::Scroll(ScrollEvent {
                    position,
                    delta: ScrollDelta::Pixels(point(px(0.), px(-630.))),
                    touch_phase: TouchPhase::Moved,
                    ..Default::default()
                }),
                cx,
            );
        })
        .map_err(|_| "The window closed.".to_string())?;
        self.frame(cx).await;
        let wheeled = self.seen(cx).await?;
        check(
            wheeled.shown.start == 10 && wheeled.bounded(wheeled.built),
            &at(&format!(
                "a 630 px wheel scroll must move ten rows: {:?}",
                wheeled.shown
            )),
        )?;

        // Adding a project lists it in order; removing projects shrinks the
        // list, and a scroll position past the new end is pulled back.
        let added = self.update(cx, |view, _, cx| {
            view.workspace.update(cx, |workspace, cx| {
                let endpoint = Endpoint {
                    host: "added.launch-fixture.invalid".into(),
                    port: 5432,
                    database: "postgres".into(),
                    user: "reader".into(),
                    ca_file: None,
                };
                let saved = workspace
                    .save_profile(&Profile::new(None, None, "Zz added last", &endpoint))
                    .expect("saved");
                cx.notify();
                saved.id
            })
        })?;
        let seen = self.scroll_to(1_000, ScrollStrategy::Bottom, cx).await?;
        check(
            seen.count == 1_001 && seen.rows.last().map(|(id, _)| id) == Some(&added),
            &at("an added project must be listed in order, here last"),
        )?;
        let acme = self.read(cx, |view, _, cx| {
            view.workspace
                .read(cx)
                .accounts()
                .iter()
                .find(|a| a.label == "Acme")
                .map(|a| a.id.clone())
        })?;
        let acme = acme.ok_or("no Acme account")?;
        self.update(cx, |view, _, cx| {
            view.workspace.update(cx, |workspace, cx| {
                workspace.remove_account(&acme).expect("removed");
                cx.notify();
            })
        })?;
        self.frame(cx).await;
        let shrunk = self.seen(cx).await?;
        let content = shrunk.count as f32 * PITCH;
        let lowest = (shrunk.list.size.height.as_f32() - 1. - content).min(0.);
        check(
            shrunk.count < 1_001
                && shrunk.offset >= lowest - 0.5
                && shrunk.offset <= 0.
                && shrunk.shown.end == shrunk.count
                && !shrunk.shown.is_empty(),
            &at(&format!(
                "after removing an account the list must stay scrolled to a valid place: {} projects, offset {}, rows {:?}",
                shrunk.count, shrunk.offset, shrunk.shown
            )),
        )?;
        check(
            shrunk.rows.last().map(|(id, _)| id) == Some(&added),
            &at("the last row after shrinking must still be the last project"),
        )?;
        // From deep in a long list down to one project, to none, and back.
        self.reseed(1, cx).await?;
        let one = self.seen(cx).await?;
        check(
            one.shown == (0..1) && one.offset == 0.,
            &at(&format!(
                "shrinking to one project must show it at the top: {:?}, offset {}",
                one.shown, one.offset
            )),
        )?;
        self.reseed(0, cx).await?;
        let none = self.seen(cx).await?;
        check(
            none.shown.is_empty() && none.built == 0,
            &at("no projects, no rows"),
        )?;
        self.reseed(10, cx).await?;
        let ten = self.seen(cx).await?;
        check(
            ten.shown.start == 0 && !ten.shown.is_empty() && ten.offset == 0.,
            &at(&format!(
                "ten projects again must show from the top: {:?}, offset {}",
                ten.shown, ten.offset
            )),
        )?;
        Ok(())
    }
}
