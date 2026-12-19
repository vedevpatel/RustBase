//! `--script catalog-gallery`: walks the catalog through the states the design
//! review looks at, at two window sizes, and saves a native screenshot of each.
//! A development aid, not a check: it needs the disposable PostgreSQL that
//! `scripts/catalog-gallery.sh` starts, and writes PNG files of this window
//! (and no other) to `RUSTBASE_GALLERY_DIR`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

use super::*;
use crate::postgres::{Endpoint, PostgresPane};
use crate::supabase::cache::{CachedTable, CatalogSnapshot};
use crate::supabase::credentials::SecretStore;
use crate::supabase::keychain::AppSecrets;
use crate::supabase::management::{Discovery, Organization, Project};
use crate::supabase::store::Profile;

pub fn run_gallery(view: WeakEntity<RustBase>, window: AnyWindowHandle, cx: &mut App) {
    let fixture = Fixture {
        view,
        window,
        stray: Default::default(),
    };
    cx.spawn(async move |cx| {
        match fixture.gallery(cx).await {
            Ok(count) => eprintln!("catalog gallery: {count} screenshots"),
            Err(error) => {
                eprintln!("catalog gallery failed: {error}");
                std::process::exit(1);
            }
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// Finds this process's window by its owner name. Asks the window server only
/// for windows owned by `rustbase`, so nothing else on screen is ever named.
const WINDOW_ID: &str = "ObjC.import('CoreGraphics');\
const list = ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo($.kCGWindowListOptionOnScreenOnly, 0)));\
console.log(list.filter(w => w.kCGWindowOwnerName === 'rustbase' && w.kCGWindowLayer === 0).map(w => w.kCGWindowNumber).join('\\n'));";

fn window_id() -> Result<String, String> {
    let output = Command::new("osascript")
        .args(["-l", "JavaScript", "-e", WINDOW_ID])
        .output()
        .map_err(|e| format!("osascript: {e}"))?;
    let text = String::from_utf8_lossy(&output.stdout).into_owned()
        + &String::from_utf8_lossy(&output.stderr);
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && line.chars().all(|c| c.is_ascii_digit()))
        .map(str::to_owned)
        .ok_or_else(|| format!("no rustbase window found: {text}"))
}

/// Saves this process's window, and only that window, to `path`.
pub(crate) fn capture_window(path: &Path) -> Result<(), String> {
    let id = window_id()?;
    let status = Command::new("screencapture")
        .args(["-x", "-o", "-l", &id])
        .arg(path)
        .status()
        .map_err(|e| format!("screencapture: {e}"))?;
    if !status.success() || !path.exists() {
        return Err(format!("screencapture failed for {}", path.display()));
    }
    eprintln!("shot {}", path.display());
    Ok(())
}

impl Fixture {
    /// Saves this window, and only this window, as `<dir>/<name>.png`.
    pub(super) async fn shot(
        &self,
        dir: &Path,
        name: &str,
        cx: &mut AsyncApp,
    ) -> Result<(), String> {
        self.frames(5, cx).await;
        capture_window(&dir.join(format!("{name}.png")))
    }

    /// Opens a project and connects it with the fixture password.
    async fn connect_project(
        &self,
        id: &str,
        password: &str,
        cx: &mut AsyncApp,
    ) -> Result<(), String> {
        self.update(cx, |view, window, cx| {
            view.fixture_open_project(id, window, cx);
        })?;
        self.frames(2, cx).await;
        let pane = self.pane_entity(id, cx)?;
        cx.update_window(self.window, |_, window, cx| {
            pane.update(cx, |pane, cx| pane.fixture_connect(password, window, cx))
        })
        .map_err(|_| "closed".to_string())?;
        Ok(())
    }

    async fn online(&self, id: &str, cx: &mut AsyncApp) -> Result<(), String> {
        for _ in 0..400 {
            let online = self.read(cx, |view, _, cx| {
                view.workspace.read(cx).link(id).is_online()
            })?;
            if online {
                return Ok(());
            }
            cx.background_executor()
                .timer(std::time::Duration::from_millis(50))
                .await;
        }
        Err("a project did not come online".into())
    }

    async fn gallery(&self, cx: &mut AsyncApp) -> Result<usize, String> {
        let dir = PathBuf::from(
            std::env::var("RUSTBASE_GALLERY_DIR").map_err(|_| "Missing RUSTBASE_GALLERY_DIR.")?,
        );
        let port: u16 = std::env::var("RUSTBASE_TEST_PG_PORT")
            .map_err(|_| "Missing fixture PostgreSQL port.")?
            .parse()
            .map_err(|_| "Bad port.")?;
        let ca = PathBuf::from(
            std::env::var("RUSTBASE_TEST_PG_CA").map_err(|_| "Missing fixture CA path.")?,
        );
        let password =
            std::env::var("RUSTBASE_TEST_PG_PASSWORD").map_err(|_| "Missing fixture password.")?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

        self.frames(3, cx).await;
        // In-memory keychain: nothing here may touch a developer's.
        self.update(cx, |view, _, _| {
            view.secrets = Rc::new(AppSecrets::Memory(Default::default()));
        })?;
        let endpoint = |port: u16| Endpoint {
            host: "localhost".into(),
            port,
            database: "postgres".into(),
            user: "rustbase_reader".into(),
            ca_file: Some(ca.clone()),
        };
        // Four projects, as the design shows them.
        let closed = std::net::TcpListener::bind(("127.0.0.1", 0))
            .and_then(|l| l.local_addr())
            .map_err(|_| "no free port")?
            .port();
        let ids = self.update(cx, |view, _, cx| {
            view.workspace.update(cx, |workspace, _| {
                let account = workspace.add_account("Acme").expect("in-memory store");
                let project = |index: usize, name: &str, org: &str| Project {
                    project_ref: format!("abcdefghijklmnopqrs{}", char::from(b'a' + index as u8)),
                    name: name.into(),
                    organization_slug: org.into(),
                    region: "us-east-1".into(),
                    status: "ACTIVE_HEALTHY".into(),
                    is_branch: false,
                };
                let projects = vec![
                    project(0, "Billing", "acme"),
                    project(1, "Analytics", "acme"),
                    project(2, "Blog", "personal"),
                ];
                workspace.record_discovery(
                    &account.id,
                    Discovery {
                        organizations: vec![
                            Organization {
                                slug: "acme".into(),
                                name: "Acme".into(),
                            },
                            Organization {
                                slug: "personal".into(),
                                name: "Personal".into(),
                            },
                        ],
                        projects: projects.clone(),
                        inaccessible: Vec::new(),
                        truncated: false,
                    },
                );
                let mut ids = Vec::new();
                for (project, port) in projects.iter().zip([port, port, closed]) {
                    let profile = Profile::new(
                        Some(account.id.clone()),
                        Some(project.project_ref.clone()),
                        &project.name,
                        &endpoint(port),
                    );
                    ids.push(
                        workspace
                            .save_profile(&profile)
                            .expect("in-memory store")
                            .id,
                    );
                }
                let local = Profile::new(None, None, "Local development", &endpoint(port));
                ids.push(workspace.save_profile(&local).expect("in-memory store").id);
                // The Blog project was online once, so offline it has tables to show.
                let tables = [
                    ("public", "posts"),
                    ("public", "comments"),
                    ("public", "authors"),
                    ("public", "tags"),
                    ("public", "post_tags"),
                    ("public", "subscribers"),
                    ("cms", "pages"),
                    ("cms", "media"),
                    ("cms", "revisions"),
                    ("cms", "menus"),
                ]
                .iter()
                .map(|(schema, name)| CachedTable {
                    schema: (*schema).into(),
                    name: (*name).into(),
                })
                .collect();
                workspace.record_catalog(
                    &ids[2],
                    CatalogSnapshot {
                        role: "blog_reader".into(),
                        tables,
                        truncated: false,
                    },
                );
                ids
            })
        })?;
        let [billing, analytics, blog, local] = [&ids[0], &ids[1], &ids[2], &ids[3]];

        // Blog first. Its password is saved but its port is closed, so the
        // connection fails and the project shows its saved list, offline.
        let secrets = self.read(cx, |view, _, _| view.secrets.clone())?;
        secrets
            .write(
                &endpoint(closed).keychain_key(),
                "rustbase_reader",
                password.as_bytes(),
            )
            .await
            .map_err(|e| e.to_string())?;
        self.update(cx, |view, window, cx| {
            view.fixture_open_project(blog, window, cx);
        })?;
        cx.background_executor()
            .timer(std::time::Duration::from_millis(1500))
            .await;
        self.frames(4, cx).await;
        // Local development and Billing come online; Analytics stays unopened.
        self.connect_project(local, &password, cx).await?;
        self.online(local, cx).await?;
        self.connect_project(billing, &password, cx).await?;
        self.online(billing, cx).await?;
        let _ = analytics;

        if std::env::var_os("RUSTBASE_UNSORTED_SMOKE").is_some() {
            self.resize(1280., 800., cx).await?;
            let pane = self.pane_entity(billing, cx)?;
            self.update(cx, |_, window, cx| {
                pane.update(cx, |pane, cx| {
                    pane.fixture_open_table("app", "orders", window, cx)
                });
            })?;
            self.frames(15, cx).await;
            let mut seed = 42_u32;
            for i in 0..24 {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                cx.background_executor()
                    .timer(Duration::from_millis(u64::from(70 + seed % 151)))
                    .await;
                self.update(cx, |_, window, cx| {
                    let size = window.viewport_size();
                    let delta = if i < 12 { -36. } else { 36. };
                    crate::metrics::mark("unsorted-grid input");
                    window.dispatch_event(
                        PlatformInput::Scroll(ScrollEvent {
                            position: point(size.width * 0.7, size.height * 0.5),
                            delta: ScrollDelta::Pixels(point(px(0.), px(delta))),
                            touch_phase: TouchPhase::Moved,
                            ..Default::default()
                        }),
                        cx,
                    );
                })?;
            }
            return Ok(0);
        }

        let filter_gallery = std::env::var_os("RUSTBASE_GALLERY_FILTER").is_some();
        let sort_gallery = std::env::var_os("RUSTBASE_GALLERY_SORT").is_some() || filter_gallery;
        if sort_gallery {
            super::sort::enable_probes();
        }
        if std::env::var_os("RUSTBASE_FILTER_SMOKE").is_some() {
            super::sort::enable_probes();
            self.filter_smoke(&self.pane_entity(billing, cx)?, cx)
                .await?;
            return Ok(0);
        }
        if std::env::var_os("RUSTBASE_SORT_SMOKE").is_some() {
            super::sort::enable_probes();
            self.sort_smoke(&self.pane_entity(billing, cx)?, cx).await?;
            return Ok(0);
        }
        let mut count = 0;
        let sizes = [
            (1280., 800., "1280"),
            (900., 600., "900"),
            (720., 480., "720"),
        ];
        for &(width, height, tag) in &sizes[..if sort_gallery { 3 } else { 2 }] {
            self.resize(width, height, cx).await?;
            self.update(cx, |view, window, cx| {
                view.fixture_open_project(billing, window, cx);
                view.close_drawer(window, cx);
                window.focus(&view.focus, cx);
            })?;
            let drawer = tag != "1280";
            let open_sidebar = async |me: &Fixture, cx: &mut AsyncApp| -> Result<(), String> {
                if drawer {
                    let open =
                        me.read(cx, |view, _, _| view.shell.sidebar.drawer(view.shell.mode))?;
                    if !open {
                        me.update(cx, |view, window, cx| view.toggle_sidebar(window, cx))?;
                    }
                }
                me.frames(2, cx).await;
                Ok(())
            };
            let pane = self.pane_entity(billing, cx)?;
            let act = |cx: &mut AsyncApp,
                       f: &dyn Fn(&mut PostgresPane, &mut Window, &mut Context<PostgresPane>)| {
                let pane = pane.clone();
                cx.update_window(self.window, |_, window, cx| {
                    pane.update(cx, |pane, cx| f(pane, window, cx))
                })
                .map_err(|_| "closed".to_string())
            };

            // Open a table so the grid and the selected row show.
            act(cx, &|pane, window, cx| {
                pane.fixture_open_table("app", "orders", window, cx)
            })?;
            self.frames(15, cx).await;
            if sort_gallery {
                if filter_gallery {
                    count += self.filter_gallery(&dir, tag, &pane, cx).await?;
                    continue;
                }
                if self.read(cx, |_, _, cx| {
                    pane.read(cx)
                        .status()
                        .view
                        .is_some_and(|view| view.sorted > 0)
                })? {
                    act(cx, &|pane, window, cx| pane.fixture_clear_sort(window, cx))?;
                    self.frames(4, cx).await;
                }
                count += self
                    .sort_gallery(&dir, tag, drawer, pane.clone(), cx)
                    .await?;
                continue;
            }
            // 1. The default grouped catalog (docked) or the grid (drawer layout).
            self.shot(&dir, &format!("{tag}-01-default"), cx).await?;
            count += 1;

            // 2. Several schemas expanded, scrolled to a schema boundary.
            open_sidebar(self, cx).await?;
            act(cx, &|pane, _, cx| {
                pane.fixture_scroll_to_schema("analytics", cx)
            })?;
            self.shot(&dir, &format!("{tag}-02-expanded"), cx).await?;
            count += 1;

            // 3. A collapsed schema.
            act(cx, &|pane, _, cx| pane.fixture_collapse("analytics", cx))?;
            self.shot(&dir, &format!("{tag}-03-collapsed"), cx).await?;
            count += 1;
            act(cx, &|pane, _, cx| pane.fixture_expand("analytics", cx))?;

            // 4. Keyboard focus on a table, beside the open one.
            self.update(cx, |view, window, cx| view.focus_catalog_search(window, cx))?;
            self.frames(2, cx).await;
            self.tap("down", cx).await?;
            self.tap("down", cx).await?;
            self.tap("down", cx).await?;
            self.shot(&dir, &format!("{tag}-04-keyboard-focus"), cx)
                .await?;
            count += 1;

            // 5. Search spanning schemas.
            self.type_text("ord", cx).await?;
            self.shot(&dir, &format!("{tag}-05-search"), cx).await?;
            count += 1;

            // 6. No results.
            act(cx, &|pane, window, cx| {
                pane.fixture_search("zzzz", window, cx)
            })?;
            self.shot(&dir, &format!("{tag}-06-empty-search"), cx)
                .await?;
            count += 1;

            // 7. Long, duplicate, dotted and Unicode names.
            act(cx, &|pane, window, cx| pane.fixture_search("", window, cx))?;
            act(cx, &|pane, _, cx| pane.fixture_scroll_to_schema("app", cx))?;
            self.shot(&dir, &format!("{tag}-07-long-duplicate"), cx)
                .await?;
            count += 1;
            act(cx, &|pane, window, cx| pane.clear_search(window, cx))?;
            self.update(cx, |view, window, cx| {
                view.close_drawer(window, cx);
                window.focus(&view.focus, cx);
            })?;

            // 8. The project switcher over the work area.
            self.update(cx, |view, window, cx| view.open_switcher(window, cx))?;
            self.shot(&dir, &format!("{tag}-08-switcher"), cx).await?;
            count += 1;
            self.key("escape", cx)?;
            self.frames(2, cx).await;

            // 9. Offline, with the saved list of a project that cannot connect.
            self.update(cx, |view, window, cx| {
                view.fixture_open_project(blog, window, cx);
                view.close_drawer(window, cx);
            })?;
            self.frames(4, cx).await;
            if drawer {
                self.update(cx, |view, window, cx| view.toggle_sidebar(window, cx))?;
                self.frames(2, cx).await;
            }
            self.shot(&dir, &format!("{tag}-09-offline-saved-list"), cx)
                .await?;
            count += 1;
        }
        Ok(count)
    }

    /// P2.1c.2 sort states, over `app.orders` (`RUSTBASE_GALLERY_SORT=1`).
    async fn sort_gallery(
        &self,
        dir: &Path,
        tag: &str,
        drawer: bool,
        pane: Entity<PostgresPane>,
        cx: &mut AsyncApp,
    ) -> Result<usize, String> {
        use super::sort::{fully_visible, probe};

        let mut count = 0;
        let act =
            |cx: &mut AsyncApp,
             f: &dyn Fn(&mut PostgresPane, &mut Window, &mut Context<PostgresPane>)| {
                let pane = pane.clone();
                cx.update_window(self.window, |_, window, cx| {
                    pane.update(cx, |pane, cx| f(pane, window, cx))
                })
                .map_err(|_| "closed".to_string())
            };
        let settle = async |me: &Fixture, cx: &mut AsyncApp| {
            me.frames(20, cx).await;
        };
        if drawer {
            let open = self.read(cx, |view, _, _| view.shell.sidebar.drawer(view.shell.mode))?;
            if open {
                self.update(cx, |view, window, cx| view.toggle_sidebar(window, cx))?;
            }
        }
        let state = |cx: &mut AsyncApp| {
            self.read(cx, |_, window, cx| {
                let pane = pane.read(cx);
                let status = pane.status().view.unwrap();
                let focus = pane
                    .fixture_grid_focus(cx)
                    .is_some_and(|f| f.contains_focused(window, cx));
                (
                    status.sorted,
                    status.open,
                    focus,
                    pane.fixture_sort_selection(cx),
                )
            })
        };

        // The global shortcut must leave S available to another real text input.
        self.update(cx, |view, window, cx| view.focus_catalog_search(window, cx))?;
        self.frames(2, cx).await;
        self.sort_key("s", cx)?;
        self.frames(2, cx).await;
        check(
            !state(cx)?.1
                && self.read(cx, |_, _, cx| pane.read(cx).fixture_search_value(cx) == "s")?,
            "S did not reach catalog search or opened the sort popover",
        )?;
        act(cx, &|pane, window, cx| pane.clear_search(window, cx))?;
        self.update(cx, |view, window, cx| view.close_drawer(window, cx))?;
        act(cx, &|pane, window, cx| {
            window.focus(&pane.fixture_grid_focus(cx).unwrap(), cx)
        })?;
        self.shot(dir, &format!("{tag}-s01-default"), cx).await?;
        count += 1;

        self.sort_key("s", cx)?;
        self.shot(dir, &format!("{tag}-s02-popover-open"), cx)
            .await?;
        count += 1;
        check(state(cx)?.1, "S from the grid did not open the editor")?;
        // The header sits outside the popover. A real click cannot edit the applied sort.
        let header = probe("header", 0)?;
        self.sort_click(point(header.left() + px(20.), header.center().y), false, cx)?;
        self.frames(1, cx).await;
        check(
            state(cx)?.0 == 0 && state(cx)?.1,
            "header click superseded an active sort draft",
        )?;
        // Restore editor focus in case the header click changed it.
        self.sort_key("escape", cx)?;
        self.frames(1, cx).await;
        check(
            state(cx)?.2 && !state(cx)?.1,
            "Escape did not dismiss and restore grid focus",
        )?;

        let header = probe("header", 0)?;
        let cell = probe("cell", 0)?.center();
        self.sort_click(cell, false, cx)?;
        self.frames(1, cx).await;
        let (_, _, _, selection) = state(cx)?;
        let selection = selection.ok_or_else(|| {
            format!("native click at {cell:?} did not select a cell, header {header:?}")
        })?;
        check(
            selection.0 == 2 && selection.1 == 0,
            "native click selected the wrong cell",
        )?;
        let edge = point(probe("cell", 0)?.right() - px(2.), header.center().y);
        self.sort_pointer(edge, edge + point(px(50.), px(0.)), false, cx)?;
        self.frames(2, cx).await;
        let (sorted, _, _, resized) = state(cx)?;
        let resized = resized.ok_or("resize lost the cell selection")?;
        check(
            sorted == 0 && resized.2 > selection.2,
            &format!(
                "resize from {edge:?} changed selection {selection:?} to {resized:?}, sort count {sorted}"
            ),
        )?;

        let header = probe("header", 0)?;
        self.sort_click(header.center(), false, cx)?;
        settle(self, cx).await;
        let after = state(cx)?;
        check(
            after.0 == 1 && after.2 && after.3 == Some(resized),
            "sorting lost selection, focus, or resized width",
        )?;
        let second = probe("header", 1)?;
        self.sort_click(second.center(), true, cx)?;
        settle(self, cx).await;
        check(
            state(cx)?.0 == 2,
            "native Shift-click did not append a sort key",
        )?;
        self.shot(dir, &format!("{tag}-s03-active-indicators"), cx)
            .await?;
        count += 1;

        self.sort_key("s", cx)?;
        self.frames(2, cx).await;
        self.sort_click(probe("picker", 0)?.center(), false, cx)?;
        self.frames(2, cx).await;
        self.sort_key("s", cx)?;
        self.frames(2, cx).await;
        check(
            state(cx)?.1 && state(cx)?.0 == 2,
            "typing S in the picker changed the applied view",
        )?;
        self.sort_key("escape", cx)?;
        self.frames(1, cx).await;
        check(
            state(cx)?.1,
            "Escape in the picker dismissed the sort editor",
        )?;
        self.sort_key("escape", cx)?;
        self.frames(1, cx).await;
        // Select returns focus to its trigger. If it consumed Escape there too,
        // a second Escape still needs to reach the editor.
        if state(cx)?.1 {
            self.sort_key("escape", cx)?;
            self.frames(1, cx).await;
        }
        check(
            !state(cx)?.1 && state(cx)?.2,
            "Escape from picker did not restore the grid",
        )?;

        self.sort_key("s", cx)?;
        act(cx, &|pane, window, cx| pane.fixture_draft_sort(window, cx))?;
        self.shot(dir, &format!("{tag}-s04-eight-columns"), cx)
            .await?;
        count += 1;
        let mut reachable = [false; 8];
        for _ in 0..9 {
            check(fully_visible("footer", 0), "sort footer was clipped")?;
            for (row, visible) in reachable.iter_mut().enumerate() {
                *visible |= fully_visible("row", row);
            }
            if reachable.iter().all(|row| *row) {
                break;
            }
            self.scroll_sort(probe("body", 0)?.center(), -48., cx)?;
            self.frames(1, cx).await;
        }
        check(
            reachable.iter().all(|row| *row),
            &format!("unreachable sort rows at {tag}: {reachable:?}"),
        )?;
        act(cx, &|pane, _, cx| pane.fixture_sort_note(cx))?;
        self.scroll_sort(probe("body", 0)?.center(), -360., cx)?;
        self.shot(
            dir,
            &format!("{tag}-s05-long-column-type-and-validation"),
            cx,
        )
        .await?;
        count += 1;

        self.sort_key("enter", cx)?;
        settle(self, cx).await;
        check(
            state(cx)?.0 == 8 && !state(cx)?.1 && state(cx)?.2,
            "native Enter did not apply eight sort keys and restore focus",
        )?;
        eprintln!("sort native interaction and eight-row layout passed at {tag}");
        self.capture_sort_loading(dir, tag, &pane, cx).await?;
        if tag == "720" {
            super::sort::enable_probes();
            act(cx, &|pane, window, cx| {
                pane.fixture_open_table("app", "customers", window, cx)
            })?;
            self.frames(3, cx).await;
            self.update(cx, |view, window, cx| window.focus(&view.focus, cx))?;
            self.frames(1, cx).await;
            self.sort_key("s", cx)?;
            self.frames(2, cx).await;
            check(
                fully_visible("footer", 0),
                "the sort editor was hidden on an empty table",
            )?;
            self.sort_key("escape", cx)?;
        }
        Ok(count + 1)
    }

    async fn capture_sort_loading(
        &self,
        dir: &Path,
        tag: &str,
        pane: &Entity<PostgresPane>,
        cx: &mut AsyncApp,
    ) -> Result<(), String> {
        let name = format!("slow_sort_{tag}");
        let act = |cx: &mut AsyncApp, action: &dyn Fn(&mut PostgresPane, &mut Window, &mut Context<PostgresPane>)| {
            cx.update_window(self.window, |_, window, cx| {
                pane.update(cx, |pane, cx| action(pane, window, cx));
            })
            .map_err(|_| "the gallery window closed".to_owned())
        };
        act(cx, &|pane, window, cx| {
            pane.fixture_open_table("app", &name, window, cx)
        })?;
        self.frames(26, cx).await;
        act(cx, &|pane, window, cx| {
            pane.header_sort(1, false, window, cx);
        })?;
        self.frames(2, cx).await;
        check(
            self.read(cx, |_, _, cx| pane.read(cx).status().reading)?,
            "slow sort was not pending during capture",
        )?;
        capture_window(&dir.join(format!("{tag}-s06-loading.png")))?;
        self.frames(26, cx).await;
        Ok(())
    }
}
