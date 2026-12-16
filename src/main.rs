mod app;
mod catalog;
mod dialog;
mod grid;
mod launch;
mod layout;
mod metrics;
mod postgres;
mod supabase;
mod switcher;
mod theme;
mod ui;

use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::*;

use app::RustBase;
use grid::{GridConfig, Workload};
use metrics::Script;

// Icons outside the default component bundle.
gpui_kit::assets::icon_assets!(
    ExtraIcons,
    [
        Cloud, Database, KeyRound, Layers, Lock, ScrollText, Table, Users, WifiOff, X, Zap
    ]
);

struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match ExtraIcons.load(path)? {
            Some(bytes) => Ok(Some(bytes)),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

fn usage() -> ! {
    eprintln!(
        "usage: rustbase [--grid narrow|wide] [--seed N] [--rows N] [--row N] [--empty]\n\
         \x20               [--script launch|idle:S|diagonal:S|check] [--trace FILE.json]"
    );
    #[cfg(feature = "trace")]
    eprintln!(
        "fixture validation: --script postgres-fixture | keychain-fixture | supabase-fixture | switcher-fixture | switcher-bench | shell-fixture | catalog-fixture | catalog-gallery | catalog-bench | connection-fixture | launch-fixture"
    );
    std::process::exit(2);
}

fn main() {
    let launched = Instant::now();

    let mut config = GridConfig::default();
    let mut metrics = metrics::Options::default();
    let mut empty = false;
    // Any of --grid, --seed, --rows or --row asks for the seeded grid.
    let mut grid_requested = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--empty" {
            empty = true;
            continue;
        }
        let value = args.next().unwrap_or_else(|| usage());
        grid_requested |= matches!(arg.as_str(), "--grid" | "--seed" | "--rows" | "--row");
        match arg.as_str() {
            "--grid" => config.workload = Workload::parse(&value).unwrap_or_else(|| usage()),
            "--seed" => config.seed = value.parse().unwrap_or_else(|_| usage()),
            "--rows" => config.rows = value.parse().unwrap_or_else(|_| usage()),
            "--row" => config.start_row = Some(value.parse().unwrap_or_else(|_| usage())),
            "--script" => metrics.script = Some(Script::parse(&value).unwrap_or_else(|| usage())),
            "--trace" if cfg!(feature = "trace") => metrics.trace = Some(value.into()),
            "--trace" => {
                eprintln!("--trace needs a build with `--features trace`");
                std::process::exit(2);
            }
            _ => usage(),
        }
    }

    // Scripted runs measure the app itself; they must not touch saved projects.
    let isolated = metrics.script.is_some();
    // A normal launch opens the project screen. The seeded grid is for
    // development and benchmarks: ask for it with a grid option, or run one of
    // the scripts that measure it. `--empty` keeps the shell alone.
    let synthetic = Script::opens_synthetic_grid(empty, grid_requested, metrics.script);

    gpui_kit::application()
        .with_assets(AppAssets)
        .run(move |cx| {
            metrics::start(&metrics, launched, cx);
            gpui_kit::init(cx);
            theme::Palette::light().apply(cx);
            app::bind_keys(cx);

            cx.on_action(|_: &app::Quit, cx| cx.quit());
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            // The header draws the title bar, so the native window buttons sit
            // in it and the app handles dragging.
            let options = WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("RustBase".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(15.), px(17.))),
                }),
                app_owns_titlebar_drag: true,
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1280.), px(800.)),
                    cx,
                ))),
                window_min_size: Some(size(px(720.), px(480.))),
                app_id: Some("rustbase".into()),
                ..Default::default()
            };

            let grid = Rc::new(RefCell::new(None));
            #[cfg(feature = "trace")]
            let postgres_pane = Rc::new(RefCell::new(None));
            #[cfg(feature = "trace")]
            let supabase_pane = Rc::new(RefCell::new(None));
            #[cfg(feature = "trace")]
            let switcher_view = Rc::new(RefCell::new(None));
            #[cfg(feature = "trace")]
            let shell_view = Rc::new(RefCell::new(None));
            let task = gpui_kit::open_window(options, cx, {
                let grid = grid.clone();
                #[cfg(feature = "trace")]
                let (postgres_pane, supabase_pane, switcher_view, shell_view, script) = (
                    postgres_pane.clone(),
                    supabase_pane.clone(),
                    switcher_view.clone(),
                    shell_view.clone(),
                    metrics.script,
                );
                move |window, cx| {
                    let view = RustBase::view(config, synthetic, isolated, window, cx);
                    *grid.borrow_mut() = view.read(cx).grid().map(Entity::downgrade);
                    #[cfg(feature = "trace")]
                    if script == Some(Script::SupabaseFixture) {
                        match supabase::pane::start_mock() {
                            Ok(api) => {
                                let pane = view.update(cx, |view, cx| {
                                    view.open_supabase_fixture(api.base(), window, cx)
                                });
                                *supabase_pane.borrow_mut() =
                                    Some((pane.downgrade(), view.downgrade(), api));
                            }
                            Err(error) => {
                                eprintln!("supabase fixture: {error}");
                                std::process::exit(1);
                            }
                        }
                    }
                    #[cfg(feature = "trace")]
                    if matches!(
                        script,
                        Some(Script::SwitcherFixture | Script::SwitcherBench)
                    ) {
                        view.update(cx, |view, cx| view.open_switcher_fixture(cx));
                        *switcher_view.borrow_mut() = Some(view.downgrade());
                    }
                    #[cfg(feature = "trace")]
                    if matches!(
                        script,
                        Some(
                            Script::ShellFixture
                                | Script::CatalogFixture
                                | Script::CatalogGallery
                                | Script::ConnectionFixture
                                | Script::CatalogBench
                                | Script::LaunchFixture
                        )
                    ) {
                        *shell_view.borrow_mut() = Some(view.downgrade());
                    }
                    #[cfg(feature = "trace")]
                    if script == Some(Script::PostgresFixture) {
                        *postgres_pane.borrow_mut() = Some(view.update(cx, |view, cx| {
                            view.open_postgres_fixture(window, cx).downgrade()
                        }));
                    }
                    view
                }
            });
            cx.spawn(async move |cx| match task.await {
                Ok((handle, _)) => {
                    eprintln!("startup: window opened in {:?}", launched.elapsed());
                    cx.update(|cx| {
                        metrics::window_opened(&metrics, launched, handle, cx);
                        if metrics.script == Some(Script::Check)
                            && let Some(grid) = grid.borrow_mut().take()
                        {
                            grid::run_check(grid, handle, cx);
                        }
                        #[cfg(feature = "trace")]
                        if metrics.script == Some(Script::KeychainFixture) {
                            supabase::keychain::run_fixture(cx);
                        }
                        #[cfg(feature = "trace")]
                        if let Some((pane, app, api)) = supabase_pane.borrow_mut().take() {
                            supabase::pane::run_fixture(pane, app, api, handle, cx);
                        }
                        #[cfg(feature = "trace")]
                        if let Some(view) = switcher_view.borrow_mut().take() {
                            if metrics.script == Some(Script::SwitcherBench) {
                                switcher::run_bench(view, handle, cx);
                            } else {
                                switcher::run_fixture(view, handle, cx);
                            }
                        }
                        #[cfg(feature = "trace")]
                        if let Some(view) = shell_view.borrow_mut().take() {
                            if metrics.script == Some(Script::CatalogFixture) {
                                app::run_catalog_fixture(view, handle, cx);
                            } else if metrics.script == Some(Script::ConnectionFixture) {
                                app::run_connection_fixture(view, handle, cx);
                            } else if metrics.script == Some(Script::CatalogGallery) {
                                app::run_catalog_gallery(view, handle, cx);
                            } else if metrics.script == Some(Script::CatalogBench) {
                                app::run_catalog_bench(view, handle, cx);
                            } else if metrics.script == Some(Script::LaunchFixture) {
                                app::run_launch_fixture(view, handle, cx);
                            } else {
                                app::run_shell_fixture(view, handle, cx);
                            }
                        }
                        #[cfg(feature = "trace")]
                        if let Some(pane) = postgres_pane.borrow_mut().take() {
                            postgres::run_fixture(pane, handle, cx);
                        }
                    });
                }
                Err(err) => {
                    eprintln!("failed to open window: {err:#}");
                    #[cfg(feature = "trace")]
                    if metrics.script == Some(Script::PostgresFixture) {
                        std::process::exit(1);
                    }
                }
            })
            .detach();

            cx.activate(true);
        });
}
