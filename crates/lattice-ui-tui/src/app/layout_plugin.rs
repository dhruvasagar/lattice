//! The shipped `layout` plugin, driven through the real keystroke path.
//!
//! The presets are unit-tested as pure functions inside the plugin; this is
//! the chain around them: `:layout` and `<C-w><Space>` reach the guest, the
//! guest reads the published snapshot, and the host applies what it hands
//! back. It loads the shipped component, whose manifest turns `layout-mode`
//! on, and never enables the mode by hand, so a manifest that forgot
//! `default_modes` fails here.
//!
//! Skips when the component has not been built. Build it with
//! `cargo xtask build-core-plugins`, or any build of `lattice-plugin-host`.

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use std::sync::Arc;

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use lattice_config::ConfigRegistry;
    use lattice_core::ui::pane::PaneState;
    use lattice_plugin_host::{PluginHost, TrustTier};
    use lattice_plugin_loader::{LoaderServices, PluginLoader};

    use crate::app::App;
    use crate::app::test_helpers::*;

    const PLUGIN_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins/layout");

    fn layout_wasm() -> Option<Vec<u8>> {
        std::fs::read(format!(
            "{PLUGIN_DIR}/target/wasm32-wasip2/release/layout.wasm"
        ))
        .ok()
    }

    /// An `App` with the shipped layout plugin loaded and `layout-mode`
    /// active through its own `default_modes`. `None` when not built.
    async fn app_with_layout() -> Option<App> {
        let Some(wasm) = layout_wasm() else {
            eprintln!("SKIP: layout plugin not built (cargo xtask build-core-plugins)");
            return None;
        };
        lattice_host::disable_autoload();
        let base = unique_tempdir();
        let plugin_dir = base.join("plugins").join("layout");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(plugin_dir.join("component.wasm"), wasm).unwrap();

        let text: String = (0..60).map(|i| format!("line {i}\n")).collect();
        let mut app = app_with_path(&text, 20, base.join("main.rs"));
        let ed = &app.editor;
        let host = Arc::new(
            PluginHost::with_dirs(base.join("cache"), base.join("data")).expect("host builds"),
        );
        if let Some(query) = ed.services.get::<lattice_mode::LayoutQueryHandle>() {
            host.set_layout_query((*query).clone());
        }
        let loader = Arc::new(PluginLoader::with_services(
            host,
            LoaderServices {
                runtime: Some(tokio::runtime::Handle::current()),
                bus: Some(ed.event_bus.clone()),
                command_registry: Some(ed.registry.clone()),
                mode_registry: Some(ed.mode_registry.clone()),
                keymap: Some(ed.keymap.clone()),
                config_registry: ed
                    .services
                    .get::<Arc<ConfigRegistry>>()
                    .map(|h| (*h).clone()),
                help_topics: Some(ed.help_topics.clone()),
                ..Default::default()
            },
        ));
        // Production's `install` wires the `<id>.enabled` gate this way.
        loader.subscribe_mode_gates();
        let loaded = loader
            .discover_and_load(&base.join("plugins"), TrustTier::Bundled)
            .await;
        assert_eq!(loaded, 1, "the shipped layout plugin loads");
        assert!(
            settle_mode(&mut app, "layout-mode").await,
            "`layout-mode` activates from the manifest's `default_modes`"
        );
        // Held as production's `install` holds it: the gate keeps only a
        // `Weak` to the loader.
        Arc::get_mut(&mut app.editor.services)
            .expect("the harness's service registry is not shared yet")
            .register::<lattice_plugin_loader::PluginLoaderHandle>(loader);
        Some(app)
    }

    fn ctrl_w(app: &mut App) {
        press(
            app,
            KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL),
        );
    }

    fn ex(app: &mut App, line: &str) {
        press_chars(app, &format!(":{line}"));
        press(app, KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    }

    fn message(app: &App) -> String {
        app.editor
            .last_message
            .as_ref()
            .map(|m| m.text.clone())
            .unwrap_or_default()
    }

    /// Each pane's id with its cursor and scroll, sorted by id. The active
    /// pane's view lives on the editor until something stores it in the
    /// tree, so it is stored first.
    fn views(app: &mut App) -> Vec<(u64, (u32, u32), u32)> {
        app.editor.snapshot_active_pane();
        let mut out: Vec<_> = app
            .editor
            .pane_tree
            .leaves()
            .iter()
            .map(|p: &PaneState| (u64::from(p.id.0), (p.cursor.line, p.cursor.byte), p.scroll))
            .collect();
        out.sort_unstable();
        out
    }

    /// The panes' left edges and top edges, as sets.
    fn columns_and_rows(app: &App) -> (usize, usize) {
        let rects = app
            .editor
            .pane_tree
            .compute_rects(app.editor.buffer_area_rect());
        let mut xs: Vec<u16> = rects.iter().map(|(_, r)| r.x).collect();
        let mut ys: Vec<u16> = rects.iter().map(|(_, r)| r.y).collect();
        xs.sort_unstable();
        xs.dedup();
        ys.sort_unstable();
        ys.dedup();
        (xs.len(), ys.len())
    }

    /// Three panes side by side, each scrolled and moved somewhere of its
    /// own, re-tiled as a stack: the same three panes, the same views, the
    /// active one still focused.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_preset_re_tiles_the_panes_and_keeps_every_view() {
        let Some(mut app) = app_with_layout().await else {
            return;
        };
        ctrl_w(&mut app);
        press_chars(&mut app, "v");
        press_chars(&mut app, "30Gzt");
        ctrl_w(&mut app);
        press_chars(&mut app, "v");
        press_chars(&mut app, "10G");
        assert_eq!(columns_and_rows(&app), (3, 1));
        let before = views(&mut app);
        let active = app.editor.pane_tree.active().id;

        ex(&mut app, "layout even-vertical");
        assert_eq!(columns_and_rows(&app), (1, 3), "stacked: {}", message(&app));
        assert_eq!(
            views(&mut app),
            before,
            "every pane keeps its cursor and scroll"
        );
        assert_eq!(app.editor.pane_tree.active().id, active);

        ex(&mut app, "layout main-left");
        assert_eq!(columns_and_rows(&app), (2, 2));
        let rects = app
            .editor
            .pane_tree
            .compute_rects(app.editor.buffer_area_rect());
        let main = rects
            .iter()
            .find(|(i, _)| app.editor.pane_tree.leaves()[*i].id == active)
            .map(|(_, r)| *r)
            .unwrap();
        assert_eq!(main.x, 0, "the active pane is the main one, on the left");
        assert_eq!(views(&mut app), before);
    }

    /// `<C-w><Space>` steps through `layout.cycle` from the layout the tab
    /// was last given, and says where it landed.
    #[tokio::test(flavor = "multi_thread")]
    async fn ctrl_w_space_cycles_from_the_last_layout() {
        let Some(mut app) = app_with_layout().await else {
            return;
        };
        ctrl_w(&mut app);
        press_chars(&mut app, "v");
        ctrl_w(&mut app);
        press_chars(&mut app, "s");
        ex(&mut app, "layout even-vertical");
        assert_eq!(columns_and_rows(&app), (1, 3));

        ctrl_w(&mut app);
        press_chars(&mut app, " ");
        assert_eq!(message(&app), "layout: main-left");
        assert_eq!(columns_and_rows(&app), (2, 2));

        ex(&mut app, "layout-prev");
        assert_eq!(message(&app), "layout: even-vertical");
        assert_eq!(columns_and_rows(&app), (1, 3));
    }

    /// An unknown name changes nothing and names the presets.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_unknown_layout_is_refused_by_name() {
        let Some(mut app) = app_with_layout().await else {
            return;
        };
        ctrl_w(&mut app);
        press_chars(&mut app, "v");
        ex(&mut app, "layout tiled");
        assert_eq!(columns_and_rows(&app), (2, 1));
        assert!(
            message(&app).starts_with("layout: no layout called `tiled`"),
            "{}",
            message(&app)
        );
    }

    /// The key belongs to `layout-mode`, and the commands follow its switch:
    /// with the mode off neither re-tiles.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_key_is_gone_with_the_mode_off() {
        let Some(mut app) = app_with_layout().await else {
            return;
        };
        ctrl_w(&mut app);
        press_chars(&mut app, "v");
        ex(&mut app, "set layout.enabled=false");
        let off = settle(&mut app, |a| {
            !a.editor
                .active_modes
                .get(&a.editor.document_buffer_id)
                .is_some_and(|m| m.is_active(lattice_mode::ModeId::new("layout-mode")))
        })
        .await;
        assert!(off, "`layout.enabled=false` turns the mode off");
        ctrl_w(&mut app);
        press_chars(&mut app, " ");
        assert_eq!(columns_and_rows(&app), (2, 1), "nothing re-tiled");
        // And the commands, which say why.
        ex(&mut app, "layout even-vertical");
        assert_eq!(columns_and_rows(&app), (2, 1), "nothing re-tiled");
        assert!(
            message(&app).contains("layout-mode is off"),
            "{}",
            message(&app)
        );
    }
}
