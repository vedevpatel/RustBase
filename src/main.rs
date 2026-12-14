mod app;

use std::borrow::Cow;
use std::time::Instant;

use gpui_kit::*;

use app::RustBase;

// Icons outside the default component bundle.
gpui_kit::assets::icon_assets!(ExtraIcons, [Database, ScrollText, Table, Users, Zap]);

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

fn main() {
    let launched = Instant::now();

    gpui_kit::application()
        .with_assets(AppAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            app::bind_keys(cx);

            cx.on_action(|_: &app::Quit, cx| cx.quit());
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let options = WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("RustBase".into()),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1280.), px(800.)),
                    cx,
                ))),
                app_id: Some("rustbase".into()),
                ..Default::default()
            };

            let task = gpui_kit::open_window(options, cx, RustBase::view);
            cx.spawn(async move |_| match task.await {
                Ok(_) => eprintln!("startup: window opened in {:?}", launched.elapsed()),
                Err(err) => eprintln!("failed to open window: {err:#}"),
            })
            .detach();

            cx.activate(true);
        });
}
