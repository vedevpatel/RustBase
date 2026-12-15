from pathlib import Path
import subprocess
root = Path('/tmp/rustbase-grid-review')
snippet = r'''
            if std::env::var_os("RUSTBASE_GRID_SMOKE").is_some() {
                for (schema, name) in [("app", "orders"), ("Demo Space", "Payloads")] {
                    act(cx, &|pane, window, cx| pane.fixture_open_table(schema, name, window, cx))?;
                    self.frames(12, cx).await;
                    let focus = cx.update(|cx| pane.read(cx).fixture_grid_focus(cx))
                        .ok_or("grid did not load")?;
                    self.update(cx, |_, window, cx| window.focus(&focus, cx))?;
                    metrics::mark(&format!("grid-smoke start {name}"));
                    for i in 0..110 {
                        cx.background_executor().timer(std::time::Duration::from_millis(25 + ((i * 47) % 52) as u64)).await;
                        self.key(["down", "right", "up", "left"][i % 4], cx)?;
                    }
                    metrics::mark(&format!("grid-smoke idle {name}"));
                    cx.background_executor().timer(std::time::Duration::from_secs(2)).await;
                    metrics::mark(&format!("grid-smoke end {name}"));
                }
                return Ok(0);
            }

            if std::env::var_os("RUSTBASE_GRID_GALLERY").is_some() {
                for (schema, table, shots) in [
                    ("app", "orders", vec![("orders", "right")]),
                    ("app", "users", vec![("users", "home")]),
                    ("app", "values", vec![("values", "right"), ("timezone", "right"), ("unicode-and-previews", "end")]),
                    ("Demo Space", "Payloads", vec![("large-json-and-bytea", "right")]),
                ] {
                    act(cx, &|pane, window, cx| pane.fixture_open_table(schema, table, window, cx))?;
                    self.frames(12, cx).await;
                    let focus = cx.update(|cx| pane.read(cx).fixture_grid_focus(cx))
                        .ok_or("grid did not load")?;
                    self.update(cx, |_, window, cx| window.focus(&focus, cx))?;
                    for (name, key) in shots {
                        if name == "orders" {
                            self.key("right", cx)?;
                        }
                        if name == "timezone" {
                            for _ in 0..4 { self.key("right", cx)?; }
                        }
                        self.key(key, cx)?;
                        self.shot(&dir, &format!("{tag}-{name}"), cx).await?;
                        count += 1;
                    }
                }
                if let Some(grid) = self.read(cx, |view, _, _| view.grid().cloned())? {
                    self.update(cx, |view, window, cx| {
                        view.shell.screen = Screen::Synthetic;
                        window.focus(&grid.read(cx).focus_handle(cx), cx);
                        cx.notify();
                    })?;
                    self.frames(6, cx).await;
                    self.key("end", cx)?;
                    self.shot(&dir, &format!("{tag}-wide-last-columns"), cx).await?;
                    count += 1;
                }
                continue;
            }
'''
for name, revision in (('baseline', 'origin/main'), ('feature', 'HEAD')):
    target = root / name
    target.mkdir(exist_ok=True)
    archive = subprocess.check_output(['git', 'archive', revision])
    subprocess.run(['tar', '-x', '-C', str(target)], input=archive, check=True)
    p = target / 'src/app/fixture/gallery.rs'
    s = p.read_text().replace('use super::*;', 'use super::*;\nuse crate::metrics;')
    i = s.index('            // Open a table so')
    p.write_text(s[:i] + snippet + s[i:])

    p = target / 'src/grid/view.rs'
    s = p.read_text()
    s = s.replace('    drawn: std::cell::Cell<u64>,', '    drawn: std::cell::Cell<u64>,\n    sampled: std::cell::Cell<u64>,')
    s = s.replace('            drawn: Default::default(),', '            drawn: Default::default(),\n            sampled: Default::default(),')
    i = s.index('        self.restore_columns_after_first_frame(window, cx);')
    i = s.index('\n', i)
    s = s[:i] + '\n        let trace_table = self.table.clone();\n' + s[i:]
    i = s.index('                    .relative()', s.index('impl Render for GridPane'))
    if name == 'feature':
        i = s.index('                    .id("grid-body")', s.index('impl Render for GridPane'))
    s = s[:i] + """
                    .on_children_prepainted(move |_, _, cx| {
                        let delegate = trace_table.read(cx).delegate();
                        let now = delegate.drawn.get();
                        let previous = delegate.sampled.replace(now);
                        crate::metrics::counter("grid cells built", now.saturating_sub(previous) as f64);
                    })
""" + s[i:]
    p.write_text(s)
