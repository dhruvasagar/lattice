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
        app_with_layouts(&[]).await
    }

    /// [`app_with_layout`], editing `main.rs` in a project whose
    /// `.lattice/layouts/` holds `layouts` (`(name, toml)`), beside a
    /// `notes.txt`. `.lattice` is a root marker, so the project is the
    /// temporary directory and nothing outside it.
    async fn app_with_layouts(layouts: &[(&str, &str)]) -> Option<App> {
        let Some(wasm) = layout_wasm() else {
            eprintln!("SKIP: layout plugin not built (cargo xtask build-core-plugins)");
            return None;
        };
        lattice_host::disable_autoload();
        let base = unique_tempdir();
        let dir = base.join(".lattice").join("layouts");
        std::fs::create_dir_all(&dir).unwrap();
        for (name, toml) in layouts {
            std::fs::write(dir.join(format!("{name}.toml")), toml).unwrap();
        }
        std::fs::write(base.join("notes.txt"), "hello\n").unwrap();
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
        // As production's `install` wires it: the `{project}` grant and the
        // `project` seam both resolve through it.
        if let (Some(resolver), Some(buffers)) = (
            ed.services.get::<lattice_core::ProjectResolverHandle>(),
            ed.services.get::<lattice_mode::BufferStoreHandle>(),
        ) {
            host.set_project_context((*resolver).clone(), (*buffers).clone());
        }
        // Where the events seam's `post-effects` lands, as production's
        // `install` wires it: an inbound bus whose send wakes the editor, so
        // a deferred save's echo arrives without a keypress.
        let ticks = ed
            .services
            .get::<lattice_mode::TickCallbackRegistryHandle>()
            .expect("the editor registers its tick callbacks");
        let (posted, drain) = lattice_mode::inbound::make_inbound::<lattice_grammar::Effect, _>(
            ed.async_landed.clone(),
            |effect| vec![effect],
        );
        let drain = ticks.register(drain);
        host.set_effect_sink(Arc::new(move |effect| {
            let _ = posted.send(effect);
        }));
        // The store `output-append` writes `*layout-rules*` into, as
        // production's `install` wires it: its pushes reach the buffer
        // through the bus, and `plugin-output-mode` seeds from the service.
        let output: lattice_plugin_host::output::PluginOutputHandle =
            Arc::new(lattice_plugin_host::output::PluginOutput::new());
        let output_bus = ed.event_bus.clone();
        output.set_event_publisher(Box::new(move |pushed| {
            output_bus.publish_typed(pushed);
        }));
        host.set_plugin_output(output.clone());
        let loader = Arc::new(PluginLoader::with_services(
            host,
            LoaderServices {
                runtime: Some(tokio::runtime::Handle::current()),
                bus: Some(ed.event_bus.clone()),
                // The `layouts` picker is a picker source.
                picker_registry: Some(ed.picker_registry.clone()),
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
        assert_eq!(
            loaded,
            1,
            "the shipped layout plugin loads: {:?}",
            loader.failed_loads()
        );
        assert!(
            settle_mode(&mut app, "layout-mode").await,
            "`layout-mode` activates from the manifest's `default_modes`"
        );
        // Boot's own tasks hold the registry until they finish; it is the
        // harness's to change once they have let go.
        assert!(
            settle(&mut app, |a| Arc::strong_count(&a.editor.services) == 1
                && Arc::weak_count(&a.editor.services) == 0)
            .await,
            "boot's tasks let go of the service registry"
        );
        // Held as production's `install` holds it: the gate keeps only a
        // `Weak` to the loader.
        Arc::get_mut(&mut app.editor.services)
            .expect("the harness's service registry is not shared yet")
            .register::<lattice_plugin_loader::PluginLoaderHandle>(loader);
        // Kept for the app's life: dropping it stops the drain.
        Arc::get_mut(&mut app.editor.services)
            .expect("the harness's service registry is not shared yet")
            .register::<lattice_mode::TickCallbackRegistration>(drain);
        Arc::get_mut(&mut app.editor.services)
            .expect("the harness's service registry is not shared yet")
            .register::<lattice_plugin_host::output::PluginOutputHandle>(output);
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
        assert_eq!(columns_and_rows(&app), (1, 3), "{}", message(&app));

        ctrl_w(&mut app);
        press_chars(&mut app, " ");
        assert_eq!(message(&app), "layout: main-left");
        assert_eq!(columns_and_rows(&app), (2, 2));

        ex(&mut app, "layout-prev");
        assert_eq!(message(&app), "layout: even-vertical");
        assert_eq!(columns_and_rows(&app), (1, 3), "{}", message(&app));
    }

    /// A layout in the cycle that does not read is stepped over with a
    /// warning naming it, both ways, rather than holding the cycle in place.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_cycle_steps_over_a_file_that_does_not_read() {
        let bad = "[root]\nsplit = \"sideways\"\nchildren = [{}, {}]\n";
        let Some(mut app) = app_with_layouts(&[("main-left", bad)]).await else {
            return;
        };
        ctrl_w(&mut app);
        press_chars(&mut app, "v");
        ctrl_w(&mut app);
        press_chars(&mut app, "s");
        ex(&mut app, "layout even-vertical");
        assert_eq!(columns_and_rows(&app), (1, 3), "{}", message(&app));

        ctrl_w(&mut app);
        press_chars(&mut app, " ");
        let text = message(&app);
        assert!(
            text.contains("main-left.toml") && text.contains("line 1"),
            "{text}"
        );
        assert_eq!(columns_and_rows(&app), (2, 2), "on to main-top");

        ex(&mut app, "layout-prev");
        assert!(
            message(&app).contains("main-left.toml"),
            "{}",
            message(&app)
        );
        assert_eq!(
            columns_and_rows(&app),
            (1, 3),
            "back past it to even-vertical"
        );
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

    /// The file each pane shows, left to right, by name; `None` for a pane
    /// with no file.
    fn pane_files(app: &App) -> Vec<Option<String>> {
        app.editor
            .pane_tree
            .leaves()
            .iter()
            .map(|p| {
                app.editor
                    .buffers
                    .document_path(p.buffer_id)
                    .and_then(|path| path.file_name().map(|n| n.to_string_lossy().into_owned()))
            })
            .collect()
    }

    const DEV: &str = r#"
[root]
split = "vertical"
children = [
    { file = "notes.txt" },
    { focus = true },
    { size = 30, command = "Tree" },
]
"#;

    /// A project's layout file opens what it names, relative to the
    /// project, and focuses its `focus` pane. Its command pane waits: a
    /// read-only buffer saying what it would run, until `<CR>` in it runs
    /// the command there, every other pane kept.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_project_layout_holds_its_commands_until_enter() {
        let Some(mut app) = app_with_layouts(&[("dev", DEV)]).await else {
            return;
        };
        ex(&mut app, "layout dev");
        assert_eq!(columns_and_rows(&app), (3, 1), "{}", message(&app));
        let files = pane_files(&app);
        assert_eq!(files[0].as_deref(), Some("notes.txt"), "{files:?}");
        assert_eq!(app.editor.pane_tree.active_index(), 1, "the `focus` pane");
        assert!(message(&app).contains("`Tree`"), "{}", message(&app));

        let held = app.editor.buffers.by_name("*layout: Tree*").expect("held");
        app.editor.snapshot_active_pane();
        let leaves = app.editor.pane_tree.leaves().to_vec();
        assert_eq!(leaves[2].buffer_id, held, "the command pane holds it");
        let text = app
            .editor
            .buffers
            .document_handle(held)
            .unwrap()
            .snapshot()
            .text()
            .to_string();
        assert!(text.contains("    Tree\n"), "{text}");

        // `<CR>` elsewhere is vim's; nothing runs, and no pane changes.
        let shown = |app: &mut App| {
            app.editor.snapshot_active_pane();
            app.editor
                .pane_tree
                .leaves()
                .iter()
                .map(|p| p.buffer_id)
                .collect::<Vec<_>>()
        };
        let before = shown(&mut app);
        press(&mut app, KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(shown(&mut app), before);

        ctrl_w(&mut app);
        press_chars(&mut app, "l");
        assert_eq!(app.editor.active_pane_buffer_id(), held);
        // Read-only: the text cannot change under the key that runs it.
        press_chars(&mut app, "dd");
        let after = app
            .editor
            .buffers
            .document_handle(held)
            .unwrap()
            .snapshot()
            .text()
            .to_string();
        assert_eq!(after, text, "`dd` changed nothing");
        press(&mut app, KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(columns_and_rows(&app), (3, 1), "{}", message(&app));
        assert_eq!(app.editor.pane_tree.active_index(), 2, "{}", message(&app));
        assert_eq!(
            app.editor
                .buffers
                .kind_of(app.editor.active_pane_buffer_id()),
            Some(lattice_core::buffers::BufferKind::FileTree),
            "{}",
            message(&app)
        );
        assert_eq!(pane_files(&app)[0].as_deref(), Some("notes.txt"), "kept");
    }

    /// A layout file takes the name from a preset, and the project's file
    /// is read when asked: no reload, no watch.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_layout_file_wins_a_presets_name_and_is_read_when_asked() {
        let Some(mut app) = app_with_layouts(&[]).await else {
            return;
        };
        ctrl_w(&mut app);
        press_chars(&mut app, "v");
        let dir = app
            .editor
            .buffers
            .document_path(app.editor.pane_tree.active().buffer_id)
            .and_then(|p| p.parent().map(|d| d.join(".lattice").join("layouts")))
            .unwrap();
        std::fs::write(dir.join("grid.toml"), "[root]\nfile = \"notes.txt\"\n").unwrap();
        ex(&mut app, "layout grid");
        assert_eq!(columns_and_rows(&app), (1, 1), "{}", message(&app));
        assert_eq!(pane_files(&app), vec![Some("notes.txt".to_string())]);
    }

    /// A file that does not read changes nothing, and says which file and
    /// which line; the `:layout` picker still lists it, beside the presets.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_file_that_does_not_read_names_its_file_and_line() {
        let bad = "[root]\nsplit = \"vertical\"\nchildren = [{}]\n";
        let Some(mut app) = app_with_layouts(&[("bad", bad), ("dev", DEV)]).await else {
            return;
        };
        ctrl_w(&mut app);
        press_chars(&mut app, "v");
        ex(&mut app, "layout bad");
        assert_eq!(columns_and_rows(&app), (2, 1));
        let text = message(&app);
        assert!(
            text.contains("bad.toml") && text.contains("line 1") && text.contains("two children"),
            "{text}"
        );
        ex(&mut app, "layout");
        // Not the whole list: the user's own layouts directory may add to it.
        let names = picker_names(&mut app, "layouts").await;
        for name in ["even-horizontal", "grid", "bad", "dev"] {
            assert!(names.iter().any(|n| n == name), "{name} in {names:?}");
        }
        let about = picker_about(&app, "bad");
        assert!(about.starts_with("does not read: line 1:"), "{about}");
    }

    /// The annotation the open picker shows beside `name`.
    fn picker_about(app: &App, name: &str) -> String {
        let picker = app.editor.picker.as_ref().expect("a picker");
        picker
            .candidates
            .iter()
            .find(|c| c.raw.display == name)
            .and_then(|c| {
                c.annotations.iter().find_map(|a| match a {
                    lattice_completion::candidate::Annotation::Custom { text, .. } => {
                        Some(text.to_string())
                    }
                    _ => None,
                })
            })
            .unwrap_or_default()
    }

    /// The project's `.lattice/layouts`, beside the file the app opened.
    fn project_layouts(app: &App) -> std::path::PathBuf {
        app.editor
            .buffers
            .document_path(app.editor.pane_tree.active().buffer_id)
            .and_then(|p| p.parent().map(|d| d.join(".lattice").join("layouts")))
            .expect("the app's file has a directory")
    }

    /// `:layout-save-project` writes the tab as a layout file, making the
    /// layouts directory when it is not there, that reads back as the same
    /// panes; one already saved is replaced only with `!`. A held pane is
    /// saved as the command it holds, since the project's layouts hold it
    /// again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_saved_project_layout_reads_back_as_the_tab() {
        let Some(mut app) = app_with_layouts(&[("dev", DEV)]).await else {
            return;
        };
        let dir = project_layouts(&app);
        ex(&mut app, "layout dev");
        assert_eq!(columns_and_rows(&app), (3, 1), "{}", message(&app));
        let before = pane_files(&app);
        std::fs::remove_dir_all(&dir).unwrap();
        // From the file's pane: the empty one the layout focused is in
        // whatever project the working directory is.
        ctrl_w(&mut app);
        press_chars(&mut app, "h");

        ex(&mut app, "layout-save-project mine");
        // Written off the keystroke, by the plugin's events task: the echo
        // arrives with no further key.
        assert!(
            settle(&mut app, |app| message(app).contains("saved `mine`")).await,
            "{}",
            message(&app)
        );
        let text = std::fs::read_to_string(dir.join("mine.toml"))
            .unwrap_or_else(|e| panic!("{e}: {}", message(&app)));
        assert!(
            text.contains("file = \"notes.txt\""),
            "relative to the project:\n{text}"
        );
        assert!(
            text.contains("command = \"Tree\""),
            "the held command:\n{text}"
        );

        std::fs::write(dir.join("mine.toml"), "[root]\n").unwrap();
        ex(&mut app, "layout-save-project mine");
        assert!(message(&app).contains("already saved"), "{}", message(&app));
        assert_eq!(
            std::fs::read_to_string(dir.join("mine.toml")).unwrap(),
            "[root]\n"
        );
        ex(&mut app, "layout-save-project! mine");
        assert!(
            settle(&mut app, |_| {
                std::fs::read_to_string(dir.join("mine.toml")).is_ok_and(|t| t == text)
            })
            .await,
            "replaced: {}",
            message(&app)
        );

        ex(&mut app, "layout even-vertical");
        assert_eq!(columns_and_rows(&app), (1, 3), "{}", message(&app));
        ex(&mut app, "layout mine");
        assert_eq!(columns_and_rows(&app), (3, 1), "{}", message(&app));
        assert_eq!(pane_files(&app), before);
    }

    /// `:layout-delete` asks first, naming the file: `n` keeps it, `y`
    /// deletes it. A preset has no file to delete.
    #[tokio::test(flavor = "multi_thread")]
    async fn deleting_a_layout_asks_first() {
        let Some(mut app) = app_with_layouts(&[("dev", DEV)]).await else {
            return;
        };
        let file = project_layouts(&app).join("dev.toml");
        let title = |app: &App| {
            app.editor
                .picker
                .as_ref()
                .map(|p| p.title.clone())
                .unwrap_or_default()
        };
        ex(&mut app, "layout-delete dev");
        assert!(
            title(&app).contains("dev.toml"),
            "{:?} {}",
            title(&app),
            message(&app)
        );
        press_chars(&mut app, "n");
        assert!(file.exists(), "kept on no");
        assert!(app.editor.picker.is_none());

        ex(&mut app, "layout-delete dev");
        press_chars(&mut app, "y");
        assert!(
            settle(&mut app, |app| message(app).contains("deleted `dev`")).await,
            "{}",
            message(&app)
        );
        assert!(!file.exists(), "deleted on yes");

        ex(&mut app, "layout-delete grid");
        assert!(message(&app).contains("is a preset"), "{}", message(&app));
    }

    /// A bare `:layout-delete` picks the file to delete, then asks as the
    /// named form does.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_delete_picker_asks_then_deletes() {
        let Some(mut app) = app_with_layouts(&[("dev", DEV)]).await else {
            return;
        };
        let file = project_layouts(&app).join("dev.toml");
        ex(&mut app, "layout-delete");
        let names = picker_names(&mut app, "layouts").await;
        assert!(names.iter().any(|n| n == "dev"), "{names:?}");
        press_chars(&mut app, "dev");
        press(&mut app, KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let asking = |app: &App| {
            app.editor
                .picker
                .as_ref()
                .is_some_and(|p| p.title.contains("dev.toml"))
        };
        assert!(settle(&mut app, asking).await, "{}", message(&app));
        assert!(file.exists(), "nothing deleted before the answer");
        press_chars(&mut app, "y");
        assert!(
            settle(&mut app, |app| message(app).contains("deleted `dev`")).await,
            "{}",
            message(&app)
        );
        assert!(!file.exists());
    }

    /// The commands the open picker's rows run, as `<command> <name>`, once
    /// the plugin's rows have landed.
    async fn picker_names(app: &mut App, source: &str) -> Vec<String> {
        let rows = |app: &App| -> Vec<String> {
            app.editor
                .picker
                .as_ref()
                .filter(|p| p.source_id.as_deref() == Some(source))
                .map(|p| {
                    p.filtered_routing()
                        .into_iter()
                        .filter_map(|r| match r {
                            lattice_picker::RoutingPayload::InvokeCommand {
                                args: lattice_grammar::args::Args::String(name),
                                ..
                            } => Some(name.clone()),
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        settle(app, |app| !rows(app).is_empty()).await;
        rows(app)
    }

    /// A bare `:layout-tab` opens the picker over layout files only, and
    /// accepting a row opens it in a new tab.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_layout_tab_picker_opens_a_file_in_a_new_tab() {
        let Some(mut app) = app_with_layouts(&[("dev", DEV)]).await else {
            return;
        };
        ex(&mut app, "layout-tab");
        let names = picker_names(&mut app, "layouts").await;
        assert!(names.iter().any(|n| n == "dev"), "{names:?}");
        // No preset rows (a user's own file may be named as one, so by the
        // annotation, not by name).
        assert!(
            !names
                .iter()
                .any(|n| picker_about(&app, n).starts_with("every pane")),
            "no presets: {names:?}"
        );
        let tabs = app.editor.tabs.len();
        press_chars(&mut app, "dev");
        press(&mut app, KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        settle(&mut app, |app| app.editor.tabs.len() == tabs + 1).await;
        assert_eq!(app.editor.tabs.len(), tabs + 1, "{}", message(&app));
        assert_eq!(columns_and_rows(&app), (3, 1));
    }

    /// `:layout-tab` opens a layout file in a new tab, leaving this one; a
    /// preset arranges a tab's own panes, so it is refused there.
    #[tokio::test(flavor = "multi_thread")]
    async fn layout_tab_opens_a_file_in_a_new_tab() {
        let Some(mut app) = app_with_layouts(&[("dev", DEV)]).await else {
            return;
        };
        let tabs = app.editor.tabs.len();
        ex(&mut app, "layout-tab dev");
        assert_eq!(app.editor.tabs.len(), tabs + 1, "{}", message(&app));
        assert_eq!(columns_and_rows(&app), (3, 1));
        ex(&mut app, "layout-tab main-left");
        assert_eq!(app.editor.tabs.len(), tabs + 1);
        assert!(
            message(&app).contains("a new tab has none"),
            "{}",
            message(&app)
        );
    }

    const RULES: &str = r#"
[[rule]]
major = "file-tree-mode"
place = "side"
edge = "left"
size = 30
reuse = true

[[rule]]
name = "*compilation*"
place = "side"
edge = "bottom"
focus = false
"#;

    /// Whether the editor holds placement rules for some project, which
    /// only the plugin publishes here.
    fn has_project_rules(app: &App) -> bool {
        app.editor.placement_rules.has_project_rules()
    }

    /// The width of the pane at the tab's left edge, and its buffer kind.
    fn leftmost(app: &mut App) -> (u16, lattice_core::buffers::BufferKind) {
        app.editor.snapshot_active_pane();
        let leaves = app.editor.pane_tree.leaves().to_vec();
        let rects = app
            .editor
            .pane_tree
            .compute_rects(app.editor.buffer_area_rect());
        let (index, rect) = rects
            .iter()
            .min_by_key(|(_, r)| (r.x, r.y))
            .copied()
            .expect("a pane");
        (rect.width, leaves[index].buffer)
    }

    /// A project's `rules.toml` is read as the plugin loads, with no key,
    /// and places what opens in the project: the file tree pinned at the
    /// left, 30 columns wide, and opened again into the same pane; and
    /// `*compilation*` along the bottom, focus staying in the file.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_projects_rules_place_its_buffers() {
        let Some(mut app) = app_with_layouts(&[("rules", RULES)]).await else {
            return;
        };
        assert!(
            settle(&mut app, has_project_rules).await,
            "published off the load: {}",
            message(&app)
        );

        ex(&mut app, "Tree");
        assert_eq!(
            leftmost(&mut app),
            (30, lattice_core::buffers::BufferKind::FileTree),
            "{}",
            message(&app)
        );
        let panes = app.editor.pane_tree.leaves().len();
        ctrl_w(&mut app);
        press_chars(&mut app, "l");
        ex(&mut app, "Tree");
        assert_eq!(
            app.editor.pane_tree.leaves().len(),
            panes,
            "opened again, it takes the same pane"
        );
        ctrl_w(&mut app);
        press_chars(&mut app, "l");

        let file = app.editor.active_buffer_id();
        ex(&mut app, "compile true");
        let compilation = app
            .editor
            .buffers
            .by_name("*compilation*")
            .expect("`:compile` made its buffer");
        app.editor.snapshot_active_pane();
        let rects = app
            .editor
            .pane_tree
            .compute_rects(app.editor.buffer_area_rect());
        let leaves = app.editor.pane_tree.leaves().to_vec();
        let bottom = rects
            .iter()
            .max_by_key(|(_, r)| (r.y, r.x))
            .map(|(i, _)| leaves[*i].buffer_id);
        assert_eq!(bottom, Some(compilation), "along the bottom");
        assert_eq!(
            app.editor.active_buffer_id(),
            file,
            "focus stays in the file"
        );
    }

    /// An edit that does not read is refused, naming the file and the
    /// line, and the rules the file had before stay in force; an edit
    /// that reads replaces them. Both are picked up from the disk, with
    /// no key.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_bad_edit_to_the_rules_keeps_the_ones_before() {
        let Some(mut app) = app_with_layouts(&[("rules", RULES)]).await else {
            return;
        };
        assert!(
            settle(&mut app, has_project_rules).await,
            "{}",
            message(&app)
        );
        let file = project_layouts(&app).join("rules.toml");

        std::fs::write(&file, "[[rule]]\nsource = \"x\"\nplace = \"side\"\n").unwrap();
        assert!(
            settle(&mut app, |app| message(app)
                .contains("placement rules not changed"))
            .await,
            "{}",
            message(&app)
        );
        let text = message(&app);
        assert!(
            text.contains("rules.toml") && text.contains("line 1") && text.contains("`edge`"),
            "{text}"
        );
        ex(&mut app, "Tree");
        assert_eq!(
            leftmost(&mut app),
            (30, lattice_core::buffers::BufferKind::FileTree),
            "the rules before stay: {}",
            message(&app)
        );

        std::fs::remove_file(&file).unwrap();
        assert!(
            settle(&mut app, |app| !has_project_rules(app)).await,
            "a removed file leaves the project no rules: {}",
            message(&app)
        );
    }

    /// `:layout-rules` lists the project's rules with their lines, then
    /// says the user's and init.rs's follow, in a buffer of its own.
    #[tokio::test(flavor = "multi_thread")]
    async fn layout_rules_lists_the_rules_in_force() {
        let Some(mut app) = app_with_layouts(&[("rules", RULES)]).await else {
            return;
        };
        ex(&mut app, "layout-rules");
        let listing = app
            .editor
            .buffers
            .by_name("*layout-rules*")
            .unwrap_or_else(|| panic!("the listing opens: {}", message(&app)));
        assert_eq!(app.editor.active_buffer_id(), listing);
        let text = || {
            app.editor
                .buffers
                .document_handle(listing)
                .unwrap()
                .snapshot()
                .text()
                .to_string()
        };
        let text = text();
        for want in [
            "This project's",
            "rules.toml",
            "line 2    major = \"file-tree-mode\"  ->  side left, 30 cells, reuse",
            "line 9    name = \"*compilation*\"  ->  side bottom, no focus",
            "Yours:",
            "Then the rules your init.rs publishes",
        ] {
            assert!(text.contains(want), "{want:?} in:\n{text}");
        }
        assert!(has_project_rules(&app), "what it lists is published");
    }

    /// Every pane's id and where it sits, sorted by id.
    fn arrangement(app: &mut App) -> Vec<(u64, (u16, u16, u16, u16))> {
        app.editor.snapshot_active_pane();
        let leaves = app.editor.pane_tree.leaves().to_vec();
        let mut out: Vec<_> = app
            .editor
            .pane_tree
            .compute_rects(app.editor.buffer_area_rect())
            .into_iter()
            .map(|(i, r)| (u64::from(leaves[i].id.0), (r.x, r.y, r.width, r.height)))
            .collect();
        out.sort_unstable();
        out
    }

    /// Let the plugin's event handler hear the change just made: it keeps
    /// the history, off the keystroke.
    async fn heard(app: &mut App) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(300);
        settle(app, |_| std::time::Instant::now() >= deadline).await;
    }

    /// `:layout-undo` after a preset puts the panes back exactly, the same
    /// panes in the same places; `:layout-redo` takes the preset again.
    #[tokio::test(flavor = "multi_thread")]
    async fn undo_after_a_preset_restores_the_panes_exactly() {
        let Some(mut app) = app_with_layout().await else {
            return;
        };
        ctrl_w(&mut app);
        press_chars(&mut app, "v");
        heard(&mut app).await;
        ctrl_w(&mut app);
        press_chars(&mut app, "s");
        heard(&mut app).await;
        let before = arrangement(&mut app);
        assert_eq!(columns_and_rows(&app), (2, 2));

        ex(&mut app, "layout even-vertical");
        assert_eq!(columns_and_rows(&app), (1, 3), "{}", message(&app));
        heard(&mut app).await;
        let preset = arrangement(&mut app);

        ex(&mut app, "layout-undo");
        assert!(
            settle(&mut app, |a| columns_and_rows(a) == (2, 2)).await,
            "undone with no key: {}",
            message(&app)
        );
        assert_eq!(
            arrangement(&mut app),
            before,
            "the same panes, where they were"
        );
        heard(&mut app).await;

        ex(&mut app, "layout-redo");
        assert!(
            settle(&mut app, |a| columns_and_rows(a) == (1, 3)).await,
            "{}",
            message(&app)
        );
        assert_eq!(arrangement(&mut app), preset);
    }

    /// A pane closed since comes back with its buffer while that is open;
    /// once the buffer is gone too, the pane is left out.
    #[tokio::test(flavor = "multi_thread")]
    async fn undo_brings_a_closed_pane_back_with_its_buffer() {
        let Some(mut app) = app_with_layout().await else {
            return;
        };
        let notes = project_layouts(&app)
            .parent()
            .and_then(|d| d.parent())
            .unwrap()
            .join("notes.txt");
        ctrl_w(&mut app);
        press_chars(&mut app, "v");
        ex(&mut app, &format!("e {}", notes.display()));
        let notes_id = app.editor.active_buffer_id();
        heard(&mut app).await;
        ctrl_w(&mut app);
        press_chars(&mut app, "c");
        assert_eq!(app.editor.pane_tree.leaves().len(), 1);
        heard(&mut app).await;

        ex(&mut app, "layout-undo");
        assert!(
            settle(&mut app, |a| a.editor.pane_tree.leaves().len() == 2).await,
            "{}",
            message(&app)
        );
        app.editor.snapshot_active_pane();
        assert!(
            app.editor
                .pane_tree
                .leaves()
                .iter()
                .any(|p| p.buffer_id == notes_id),
            "the pane shows its buffer again"
        );
        heard(&mut app).await;

        // Closed again, with the buffer gone this time.
        ctrl_w(&mut app);
        press_chars(&mut app, "c");
        heard(&mut app).await;
        ex(&mut app, &format!("e {}", notes.display()));
        ex(&mut app, "bd");
        assert!(!app.editor.buffers.contains(notes_id), "{}", message(&app));
        heard(&mut app).await;
        ex(&mut app, "layout-undo");
        heard(&mut app).await;
        assert_eq!(
            app.editor.pane_tree.leaves().len(),
            1,
            "nothing to bring back: {}",
            message(&app)
        );
    }

    /// A new change after an undo starts a new future: there is nothing to
    /// redo.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_change_after_undo_clears_redo() {
        let Some(mut app) = app_with_layout().await else {
            return;
        };
        ctrl_w(&mut app);
        press_chars(&mut app, "v");
        heard(&mut app).await;
        ex(&mut app, "layout even-vertical");
        heard(&mut app).await;
        ex(&mut app, "layout-undo");
        assert!(
            settle(&mut app, |a| columns_and_rows(a) == (2, 1)).await,
            "{}",
            message(&app)
        );
        heard(&mut app).await;
        ctrl_w(&mut app);
        press_chars(&mut app, "s");
        heard(&mut app).await;

        ex(&mut app, "layout-redo");
        assert!(
            settle(&mut app, |a| message(a).contains("nothing to redo")).await,
            "{}",
            message(&app)
        );
    }

    /// A tab opened after the plugin loaded has a history from its first
    /// arrangement: its first split can be undone.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_new_tabs_first_change_can_be_undone() {
        let Some(mut app) = app_with_layout().await else {
            return;
        };
        ex(&mut app, "tabnew");
        heard(&mut app).await;
        ctrl_w(&mut app);
        press_chars(&mut app, "v");
        heard(&mut app).await;
        assert_eq!(app.editor.pane_tree.leaves().len(), 2);
        ex(&mut app, "layout-undo");
        assert!(
            settle(&mut app, |a| a.editor.pane_tree.leaves().len() == 1).await,
            "{}",
            message(&app)
        );
    }
}
