//! Native-window check of the application shell: the launch screen, both
//! connection entry points, opening a saved project, the sidebar and the
//! responsive drawer. Run with `--script shell-fixture` in a `trace` build.
//! Nothing connects anywhere: the workspace is seeded in memory and the
//! keychain is replaced by an in-memory one.

use std::time::{Duration, Instant};

use gpui_kit::*;

use super::{ConnectPostgres, ConnectSupabase, Mode, OpenSwitcher, RustBase, Screen};

mod bench;
mod catalog;
mod connection;
mod filter;
mod gallery;
mod launch_list;
mod smoke;
mod sort;
use crate::launch::{self, LaunchEvent};
use crate::supabase::workspace::Link;
pub use bench::run_bench;
pub use catalog::run_catalog;
pub use connection::run_connection;
pub(crate) use gallery::capture_window;
pub use gallery::run_gallery;
pub use launch_list::run_launch;
pub(crate) use sort::sort_probe;

pub fn run(view: WeakEntity<RustBase>, window: AnyWindowHandle, cx: &mut App) {
    let fixture = Fixture {
        view,
        window,
        stray: Default::default(),
    };
    cx.spawn(async move |cx| {
        match fixture.run(cx).await {
            Ok(()) => eprintln!(
                "shell fixture: fresh and returning launch, both entry points, opening a saved project, sidebar collapse and focus, responsive drawer, focus after a late table load"
            ),
            Err(error) => {
                eprintln!("shell fixture failed: {error}");
                std::process::exit(1);
            }
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

struct Fixture {
    view: WeakEntity<RustBase>,
    window: AnyWindowHandle,
    /// A control a scenario gave focus to, to check it keeps it.
    stray: std::cell::RefCell<Option<FocusHandle>>,
}

fn check(ok: bool, what: &str) -> Result<(), String> {
    ok.then_some(()).ok_or_else(|| what.to_owned())
}

impl Fixture {
    fn read<T>(
        &self,
        cx: &mut AsyncApp,
        read: impl FnOnce(&RustBase, &Window, &App) -> T,
    ) -> Result<T, String> {
        cx.update_window(self.window, |_, window, cx| {
            let view = self
                .view
                .upgrade()
                .ok_or("The window closed.".to_string())?;
            Ok(read(view.read(cx), window, cx))
        })
        .map_err(|_| "The window closed.".to_string())?
    }

    fn update<T>(
        &self,
        cx: &mut AsyncApp,
        update: impl FnOnce(&mut RustBase, &mut Window, &mut Context<RustBase>) -> T,
    ) -> Result<T, String> {
        cx.update_window(self.window, |_, window, cx| {
            let view = self
                .view
                .upgrade()
                .ok_or("The window closed.".to_string())?;
            Ok(view.update(cx, |view, cx| update(view, window, cx)))
        })
        .map_err(|_| "The window closed.".to_string())?
    }

    /// Lets a frame draw, and keeps the window in front: a covered window gets none.
    async fn frame(&self, cx: &mut AsyncApp) {
        cx.update(|cx| cx.activate(true));
        let _ = cx.update_window(self.window, |_, window, _| {
            window.activate_window();
            window.refresh();
        });
        cx.background_executor()
            .timer(Duration::from_millis(60))
            .await;
    }

    async fn frames(&self, count: usize, cx: &mut AsyncApp) {
        for _ in 0..count {
            self.frame(cx).await;
        }
    }

    /// Whether a dialog is up over the window.
    fn dialog_open(&self, cx: &mut AsyncApp) -> Result<bool, String> {
        cx.update_window(self.window, |_, window, cx| {
            crate::dialog::is_open(window, cx)
        })
        .map_err(|_| "The window closed.".to_string())
    }

    fn key(&self, keystroke: &'static str, cx: &mut AsyncApp) -> Result<(), String> {
        let keystroke = Keystroke::parse(keystroke).map_err(|e| e.to_string())?;
        cx.update_window(self.window, |_, window, cx| {
            window.dispatch_keystroke(keystroke, cx);
        })
        .map_err(|_| "The window closed.".to_string())
    }

    fn action(&self, action: Box<dyn Action>, cx: &mut AsyncApp) -> Result<(), String> {
        cx.update_window(self.window, |_, window, cx| {
            window.dispatch_action(action, cx)
        })
        .map_err(|_| "The window closed.".to_string())
    }

    async fn resize(&self, width: f32, height: f32, cx: &mut AsyncApp) -> Result<(), String> {
        cx.update_window(self.window, |_, window, _| {
            window.resize(size(px(width), px(height)));
        })
        .map_err(|_| "The window closed.".to_string())?;
        self.frames(3, cx).await;
        Ok(())
    }

    async fn run(&self, cx: &mut AsyncApp) -> Result<(), String> {
        let started = Instant::now();
        let at = |what: &str| format!("{what} (after {:?})", started.elapsed());
        self.frames(2, cx).await;
        // Whatever size the window opened at (a small display clamps it, as on
        // CI), start from the wide layout.
        self.resize(1280., 800., cx).await?;
        let width = self.read(cx, |_, window, _| window.viewport_size().width.as_f32())?;
        check(
            width >= crate::theme::size::DRAWER_BREAKPOINT,
            &at(&format!(
                "the window could not be made wide enough to dock the sidebar: {width} px"
            )),
        )?;

        // --- Fresh installation: no saved projects -------------------------
        let (screen, rows, grid, panes) = self.read(cx, |view, _, cx| {
            (
                view.shell.screen,
                view.workspace.read(cx).profiles().len(),
                view.grid.is_some(),
                view.postgres.is_some() || view.supabase.is_some(),
            )
        })?;
        check(
            screen == Screen::Launch,
            &at("a normal launch must open the project screen"),
        )?;
        check(rows == 0, &at("a fresh installation must list no projects"))?;
        check(
            !grid,
            &at("the seeded grid must not be built at a normal launch"),
        )?;
        check(!panes, &at("no pane may start before the user asks"))?;

        // --- Returning user: saved projects, none connected -----------------
        self.update(cx, |view, _, cx| view.open_switcher_fixture(cx))?;
        self.frames(2, cx).await;
        let (saved, idle, any_pane) = self.read(cx, |view, _, cx| {
            let workspace = view.workspace.read(cx);
            let saved = workspace.profiles().len();
            (
                saved,
                (0..saved)
                    .filter_map(|index| launch::row(workspace, index))
                    .filter(|row| row.link == Link::Idle)
                    .count(),
                workspace
                    .profiles()
                    .iter()
                    .any(|profile| view.project_pane(&profile.id).is_some()),
            )
        })?;
        check(saved > 0, &at("the seed must save projects"))?;
        check(
            idle == saved,
            &at("every saved project starts not connected"),
        )?;
        check(
            !any_pane,
            &at("listing projects must not open or connect any"),
        )?;
        check(
            self.read(cx, |view, _, _| view.shell.screen == Screen::Launch)?,
            &at("saving projects must not leave the launch screen"),
        )?;

        // --- Both connection entry points ----------------------------------
        let launch = self.read(cx, |view, _, _| view.launch.clone())?;
        cx.update_window(self.window, |_, _, cx| {
            launch.update(cx, |_, cx| cx.emit(LaunchEvent::ConnectPostgres))
        })
        .map_err(|_| "closed")?;
        self.frames(2, cx).await;
        // The form is a dialog over the screen the user was on.
        check(
            self.dialog_open(cx)?
                && self.read(cx, |view, _, _| view.shell.screen == Screen::Launch)?,
            &at("Connect PostgreSQL on the launch screen must open the dialog over it"),
        )?;
        self.key("escape", cx)?;
        self.frames(2, cx).await;
        check(
            !self.dialog_open(cx)?
                && self.read(cx, |view, _, _| view.shell.screen == Screen::Launch)?,
            &at("Escape must close the PostgreSQL dialog and stay on the launch screen"),
        )?;
        self.update(cx, |view, _, cx| view.show_launch(cx))?;
        self.frame(cx).await;
        cx.update_window(self.window, |_, _, cx| {
            launch.update(cx, |_, cx| cx.emit(LaunchEvent::ConnectSupabase))
        })
        .map_err(|_| "closed")?;
        self.frames(2, cx).await;
        check(
            self.read(cx, |view, _, _| {
                view.shell.screen == Screen::Supabase && view.supabase.is_some()
            })?,
            &at("Connect Supabase on the launch screen must open the accounts section"),
        )?;
        // With no account yet, the token dialog is open over it.
        let no_accounts = self.read(cx, |view, _, cx| {
            view.workspace.read(cx).accounts().is_empty()
        })?;
        check(
            self.dialog_open(cx)? == no_accounts,
            &at("Connect Supabase must ask for a token exactly when there is no account"),
        )?;
        if no_accounts {
            self.key("escape", cx)?;
            self.frames(2, cx).await;
            check(
                !self.dialog_open(cx)?,
                &at("Escape must close the token dialog"),
            )?;
        }
        // The header's Connect menu dispatches these same actions.
        self.update(cx, |view, _, cx| view.show_launch(cx))?;
        self.frame(cx).await;
        self.action(Box::new(ConnectPostgres), cx)?;
        self.frames(2, cx).await;
        check(
            self.dialog_open(cx)?
                && self.read(cx, |view, _, _| view.shell.screen == Screen::Launch)?,
            &at("the Connect menu's PostgreSQL item must open the dialog"),
        )?;
        self.key("escape", cx)?;
        self.frames(2, cx).await;
        check(
            !self.dialog_open(cx)?,
            &at("Escape must close the dialog opened from the Connect menu"),
        )?;
        self.action(Box::new(ConnectSupabase), cx)?;
        self.frames(2, cx).await;
        check(
            self.read(cx, |view, _, _| view.shell.screen == Screen::Supabase)?,
            &at("the Connect menu's Supabase item must open the accounts section"),
        )?;
        self.update(cx, |view, _, cx| view.show_launch(cx))?;
        self.frame(cx).await;

        // --- Opening a saved project uses the normal lifecycle --------------
        let id = self.read(cx, |view, _, cx| {
            view.workspace
                .read(cx)
                .profiles()
                .first()
                .map(|p| p.id.clone())
        })?;
        let id = id.ok_or("no saved project")?;
        cx.update_window(self.window, |_, _, cx| {
            let id = id.clone();
            launch.update(cx, |_, cx| cx.emit(LaunchEvent::Open(id)))
        })
        .map_err(|_| "closed")?;
        self.frames(3, cx).await;
        let (screen, active, pane, online) = self.read(cx, |view, _, cx| {
            let workspace = view.workspace.read(cx);
            (
                view.shell.screen,
                workspace.active().map(|p| p.id.clone()),
                view.project_pane(&id).is_some(),
                workspace.link(&id).is_online(),
            )
        })?;
        check(
            screen == Screen::Project,
            &at("opening a saved project must show it"),
        )?;
        check(
            active.as_deref() == Some(id.as_str()),
            &at("the opened project must be active"),
        )?;
        check(pane, &at("opening a saved project must create its pane"))?;
        check(
            !online,
            &at("nothing here can be reached, so it must not claim to be connected"),
        )?;
        let others = self.read(cx, |view, _, cx| {
            let workspace = view.workspace.read(cx);
            workspace
                .profiles()
                .iter()
                .filter(|p| p.id != id)
                .any(|p| view.project_pane(&p.id).is_some())
        })?;
        check(!others, &at("opening one project must not open the others"))?;

        // --- Sidebar: collapse, reopen, and where focus is ------------------
        check(
            self.read(cx, |view, _, _| {
                view.shell.mode == Mode::Docked && view.shell.sidebar.docked(view.shell.mode)
            })?,
            &at("a 1280 px window docks the sidebar"),
        )?;
        self.update(cx, |view, window, cx| window.focus(&view.focus, cx))?;
        self.key(
            if cfg!(target_os = "macos") {
                "cmd-b"
            } else {
                "ctrl-b"
            },
            cx,
        )?;
        self.frames(2, cx).await;
        check(
            self.read(cx, |view, _, _| !view.shell.sidebar.docked(view.shell.mode))?,
            &at("the shortcut must collapse the docked sidebar"),
        )?;
        check(
            self.read(cx, |view, window, _| view.focus.is_focused(window))?,
            &at("collapsing must leave focus on the window"),
        )?;
        self.key(
            if cfg!(target_os = "macos") {
                "cmd-b"
            } else {
                "ctrl-b"
            },
            cx,
        )?;
        self.frames(2, cx).await;
        check(
            self.read(cx, |view, _, _| view.shell.sidebar.docked(view.shell.mode))?,
            &at("the shortcut must reopen the sidebar"),
        )?;

        // --- Responsive: below 1040 px the sidebar is an overlay drawer ------
        self.resize(900., 600., cx).await?;
        let (mode, open) = self.read(cx, |view, _, _| {
            (view.shell.mode, view.shell.sidebar.open(view.shell.mode))
        })?;
        check(
            mode == Mode::Drawer,
            &at("900 px must switch to the drawer layout"),
        )?;
        check(
            !open,
            &at("the drawer starts closed so the grid has the width"),
        )?;
        // Focus something other than the window, so restoring it is meaningful.
        self.update(cx, |view, window, cx| window.focus(&view.focus, cx))?;
        let shortcut = if cfg!(target_os = "macos") {
            "cmd-b"
        } else {
            "ctrl-b"
        };
        self.key(shortcut, cx)?;
        self.frames(2, cx).await;
        check(
            self.read(cx, |view, _, _| view.shell.sidebar.drawer(view.shell.mode))?,
            &at("the shortcut must open the drawer"),
        )?;
        check(
            self.read(cx, |view, window, cx| {
                view.sidebar_focus.contains_focused(window, cx)
            })?,
            &at("opening the drawer must move focus into it"),
        )?;
        self.key("escape", cx)?;
        self.frames(2, cx).await;
        check(
            self.read(cx, |view, _, _| !view.shell.sidebar.drawer(view.shell.mode))?,
            &at("Escape must close the drawer"),
        )?;
        check(
            self.read(cx, |view, window, _| view.focus.is_focused(window))?,
            &at("closing the drawer must restore the focus it had"),
        )?;
        // Open again, then widen the window: the drawer must go, focus with it.
        self.key(shortcut, cx)?;
        self.frames(2, cx).await;
        self.resize(1280., 800., cx).await?;
        let (mode, drawer, stuck) = self.read(cx, |view, window, cx| {
            (
                view.shell.mode,
                view.shell.sidebar.drawer(view.shell.mode),
                view.sidebar_focus.contains_focused(window, cx),
            )
        })?;
        check(
            mode == Mode::Docked,
            &at("1280 px must dock the sidebar again"),
        )?;
        check(!drawer, &at("widening must drop the drawer"))?;
        check(!stuck, &at("focus must not stay on a drawer that is gone"))?;
        check(
            self.read(cx, |view, _, _| view.shell.sidebar.docked(view.shell.mode))?,
            &at("the docked sidebar is back"),
        )?;

        // --- A table chosen in the drawer: who gets focus when rows arrive ---
        let other = self
            .read(cx, |view, _, cx| {
                view.workspace
                    .read(cx)
                    .profiles()
                    .iter()
                    .map(|p| p.id.clone())
                    .find(|p| *p != id)
            })?
            .ok_or("the seed needs a second project")?;
        self.resize(900., 600., cx).await?;
        self.drawer_focus_scenarios(&id, &other, cx).await
    }

    /// The grid takes focus when rows arrive for a table picked in the drawer,
    /// but only if the user is still where the pick left them. Each scenario
    /// holds the read, lets the user do something else, then delivers the
    /// rows. They all run, so a failure lists every scenario that broke.
    async fn drawer_focus_scenarios(
        &self,
        id: &str,
        other: &str,
        cx: &mut AsyncApp,
    ) -> Result<(), String> {
        type Interfere<'a> = Box<dyn Fn(&Fixture, &mut AsyncApp) -> Result<(), String> + 'a>;
        let shortcut = if cfg!(target_os = "macos") {
            "cmd-b"
        } else {
            "ctrl-b"
        };
        let mut failures = Vec::new();
        let scenarios: Vec<(&str, Interfere, bool)> = vec![
            ("nothing else happened", Box::new(|_, _| Ok(())), true),
            (
                "the project switcher is open",
                Box::new(|f, cx| f.update(cx, |v, w, cx| v.open_switcher(w, cx))),
                false,
            ),
            (
                "the project switcher was opened and dismissed",
                Box::new(|f, cx| {
                    f.update(cx, |v, w, cx| v.open_switcher(w, cx))?;
                    f.key("escape", cx)
                }),
                false,
            ),
            (
                "another project was picked",
                Box::new(|f, cx| f.update(cx, |v, w, cx| v.switch_project(other, w, cx))),
                false,
            ),
            (
                "the launch screen is showing",
                Box::new(|f, cx| f.update(cx, |v, _, cx| v.show_launch(cx))),
                false,
            ),
            (
                "the launch screen was visited and the project reopened",
                Box::new(|f, cx| {
                    f.update(cx, |v, _, cx| v.show_launch(cx))?;
                    f.update(cx, |v, w, cx| v.switch_project(id, w, cx))
                }),
                false,
            ),
            (
                "account management is showing",
                Box::new(|f, cx| f.update(cx, |v, _, cx| v.show_supabase(cx))),
                false,
            ),
            (
                "another control took focus",
                Box::new(|f, cx| {
                    f.update(cx, |_, w, cx| {
                        let handle = cx.focus_handle();
                        w.focus(&handle, cx);
                        *f.stray.borrow_mut() = Some(handle);
                    })
                }),
                false,
            ),
            (
                "the drawer was opened again",
                Box::new(|f, cx| {
                    f.key(shortcut, cx)?;
                    Ok(())
                }),
                false,
            ),
        ];
        for (name, interfere, expect_grid) in scenarios {
            let outcome = async {
                self.arm(id, shortcut, cx).await?;
                interfere(self, cx)?;
                self.frames(2, cx).await;
                self.deliver(id, cx)?;
                self.frames(2, cx).await;
                let focused = self.grid_focused(id, cx)?;
                check(
                    focused == expect_grid,
                    &if expect_grid {
                        "the grid must take focus when the user stayed put".to_owned()
                    } else {
                        "the grid took focus the user had moved elsewhere".to_owned()
                    },
                )?;
                if let Some(stray) = self.stray.borrow().as_ref() {
                    check(
                        self.read(cx, |_, window, _| stray.is_focused(window))?,
                        "the control the user focused lost focus to the grid",
                    )?;
                }
                Ok::<(), String>(())
            }
            .await;
            if let Err(error) = outcome {
                failures.push(format!("[{name}] {error}"));
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(format!("drawer focus: {}", failures.join("; ")))
        }
    }

    /// Starts every drawer scenario from the same place: project `id` on
    /// screen, the drawer closed, focus on the window. Then opens the drawer
    /// and picks a table, so the read is pending and the grid is promised focus.
    async fn arm(&self, id: &str, shortcut: &'static str, cx: &mut AsyncApp) -> Result<(), String> {
        *self.stray.borrow_mut() = None;
        self.update(cx, |view, window, cx| {
            view.close_switcher(false, window, cx);
            view.switch_project(id, window, cx);
            view.close_drawer(window, cx);
            window.focus(&view.focus, cx);
        })?;
        self.frames(2, cx).await;
        self.key(shortcut, cx)?;
        self.frames(2, cx).await;
        check(
            self.read(cx, |view, window, cx| {
                view.shell.sidebar.drawer(view.shell.mode)
                    && view.sidebar_focus.contains_focused(window, cx)
            })?,
            "the drawer must open with focus inside it",
        )?;
        let pane = self
            .read(cx, |view, _, _| view.project_pane(id))?
            .ok_or("the project has no pane")?;
        let on_open = self.update(cx, |view, _, cx| view.drawer_open_callback(&pane, cx))?;
        cx.update_window(self.window, |_, window, cx| {
            pane.update(cx, |pane, cx| {
                pane.fixture_pick_from_drawer(&on_open, window, cx)
            })
        })
        .map_err(|_| "The window closed.".to_string())?;
        self.frames(2, cx).await;
        check(
            self.read(cx, |view, window, _| {
                !view.shell.sidebar.drawer(view.shell.mode) && view.focus.is_focused(window)
            })?,
            "picking a table must close the drawer and leave focus on the window",
        )
    }

    /// The pending read finishes: rows arrive for project `id`'s pane.
    fn deliver(&self, id: &str, cx: &mut AsyncApp) -> Result<(), String> {
        let pane = self
            .read(cx, |view, _, _| view.project_pane(id))?
            .ok_or("the project has no pane")?;
        cx.update_window(self.window, |_, window, cx| {
            pane.update(cx, |pane, cx| pane.fixture_deliver_page(window, cx))
        })
        .map_err(|_| "The window closed.".to_string())
    }

    fn grid_focused(&self, id: &str, cx: &mut AsyncApp) -> Result<bool, String> {
        let pane = self
            .read(cx, |view, _, _| view.project_pane(id))?
            .ok_or("the project has no pane")?;
        cx.update_window(self.window, |_, window, cx| {
            pane.read(cx)
                .fixture_grid_focus(cx)
                .is_some_and(|handle| handle.is_focused(window))
        })
        .map_err(|_| "The window closed.".to_string())
    }
}
