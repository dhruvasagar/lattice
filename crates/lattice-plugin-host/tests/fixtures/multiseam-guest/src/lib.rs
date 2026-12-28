//! AP.1 spike guest — ONE `wasm32-wasip2` component providing three seams at
//! once (the `auto-pair` shape), built against the combined `multiseam-fixture`
//! world:
//!   - **grammar** — a `multiseam-read` action that reads the char at the cursor
//!     through the AP.0.1 `borrow<document>` handle (the SYNC seam),
//!   - **modes** — an `multiseam-mode` minor mode owning an insert-mode keymap
//!     binding to the plugin's own action (the async modes seam),
//!   - **config** — a `multiseam.style` option (the async config seam).
//!
//! The host instantiates this SAME artifact once per seam through each per-seam
//! world's bindings (grammar sync / modes+config async); the test asserts all
//! three register from the one component — proving a multi-seam plugin loads.

wit_bindgen::generate!({
    world: "multiseam-fixture",
    path: "../../../../lattice-wit/wit",
});

use exports::lattice::plugin_host::grammar_callbacks::Guest as GrammarCallbacks;
use lattice::plugin_host::buffer::Document;
use lattice::plugin_host::config::OptionType;
use lattice::plugin_host::tree_sitter::TreeSnapshot;
use lattice::plugin_host::modes::{
    ActivationPolicy, BindingMode, FormKind, FormSpec, ModeCapabilities, ModeDeclaration,
    ModeKeymapBinding, ModeKind,
};
use lattice::plugin_host::types::{
    ActionContext, ActionSpec, ApplyEditPayload, Args, EchoLevel, EchoPayload, Edit, EditKind,
    ExCommandSpec, FormOutcome, LatencyClass, SurfaceForm,
    Effect, ExCommandContext, MotionContext, MotionResult, MotionSpec, OperatorContext,
    OperatorSpec, Position,
    Range, TextObjectContext, TextObjectSpec,
};
use lattice::plugin_host::types::UiZone;
use lattice::plugin_host::{config, events, grammar, host_services, modes, tree_sitter, ui};

struct Component;

impl Guest for Component {
    /// grammar seam — the action the mode's keymap binds to, plus (AP.0.2) a
    /// `multiseam-declines` action that returns `Effect::Declined` to exercise
    /// fall-through.
    fn register_grammar() {
        let spec = || ActionSpec {
            args_schema: Vec::new(),
        };
        grammar::register_action("multiseam-read", "echo the char at the cursor", &spec(), 1);
        grammar::register_action("multiseam-declines", "always declines (AP.0.2)", &spec(), 2);
        // OT.2: parse a file that is NOT an open buffer. The path arrives via
        // `ctx.args` so one fixture proves the granted and every denied case.
        grammar::register_action(
            "multiseam-parse-file",
            "parse an off-buffer file via the tree-sitter seam (OT.2)",
            &spec(),
            22,
        );
        // OT.1: the tree reaches motions and text objects too, not only actions.
        // Both of these answer FROM THE TREE ALONE — a host that hands them
        // `none` (as every host did before OT.1) fails them loudly rather than
        // returning a plausible-looking position. That is the whole point:
        // org's `]]` / `[[` and `ir` / `ar` resolve `(section)` structure.
        grammar::register_motion(
            "multiseam-tree-motion",
            "jump to where the parse tree ends (OT.1)",
            &MotionSpec {
                jump: false,
                exclusive: false,
                args_schema: Vec::new(),
            },
            20,
        );
        // RF.4a: and operators, since plugin API 0.5.0.
        grammar::register_operator(
            "multiseam-tree-operator",
            "echo the parse tree's root kind (RF.4a)",
            &OperatorSpec {
                repeatable: false,
                args_schema: Vec::new(),
                blockwise_per_row: false,
                post_motion_char: false,
                chord: None,
                doubled: None,
            },
            23,
        );
        grammar::register_text_object(
            "multiseam-tree-object",
            "the span of the whole parse tree (OT.1)",
            &TextObjectSpec {
                args_schema: Vec::new(),
            },
            21,
        );
        // TS.1: echo the enclosing `block` scope through the tree-snapshot handle.
        grammar::register_action(
            "multiseam-enclosing",
            "echo the enclosing block via the tree-sitter seam (TS.1)",
            &spec(),
            3,
        );
        // TS.2: run a query, and walk with a cursor.
        grammar::register_action(
            "multiseam-query",
            "compile+run a query via the tree-sitter seam (TS.2)",
            &spec(),
            4,
        );
        // AP.0.2 two-hop: an action that HANDLES the chord by editing, so a
        // test can tell "the second layer ran" from "the builtin ran".
        grammar::register_action(
            "multiseam-handles",
            "replace line 0 with HANDLED (two-hop fall-through probe)",
            &spec(),
            6,
        );
        grammar::register_action(
            "multiseam-cursor",
            "walk the tree with a cursor via the tree-sitter seam (TS.2)",
            &spec(),
            5,
        );
        // OM.11: an action that calls `host-services`. The point is not what
        // it returns — an ungranted plugin's `walk` is an `err` — but that the
        // import RESOLVES on the sync grammar linker. A component providing
        // both `grammar` and `picker-source` (org's refile) declares this
        // import, and instantiation must satisfy every import a world declares,
        // not only the ones the seam being drained uses.
        grammar::register_action(
            "multiseam-walk",
            "call host-services::walk from the sync grammar seam (OM.11)",
            &spec(),
            7,
        );
        // OC.1: bridge a chord to the plugin's own async side. The action emits
        // a plugin event and nothing else — a `warn`-and-drop (what the host did
        // before OC.1) is indistinguishable from success on the guest side, so
        // this is only meaningful when a NATIVE subscriber asserts the delivery.
        grammar::register_action(
            "multiseam-emit",
            "emit a plugin event from the sync grammar seam (OC.1)",
            &spec(),
            8,
        );
        // OC.4: the wall-clock offset a guest cannot work out for itself —
        // `wasi:clocks` is UTC and there is no `TZ` in a plugin's environment.
        grammar::register_action(
            "multiseam-utc-offset",
            "echo the host's local UTC offset in seconds (OC.4)",
            &spec(),
            9,
        );
        // OC.3: the modeline calls, from the SYNC grammar seam, where they must
        // reach nothing. Echoes what `register-segment` answered so a test can
        // tell "refused" from "the action never ran".
        grammar::register_action(
            "multiseam-modeline",
            "try to reach the modeline from the sync grammar seam (OC.3)",
            &spec(),
            10,
        );
        // OC.6: arming a wake from the keystroke path must resolve and refuse.
        grammar::register_action(
            "multiseam-wake",
            "try to arm a wake from the sync grammar seam (OC.6)",
            &spec(),
            11,
        );
        // OR.1: the store, read from the SYNC grammar seam. The write happens
        // on the async config seam (`register_options` below), so a read that
        // sees it proves the two `wasmtime::Store`s share ONE store — which is
        // the entire claim of the slice, and the thing a single-instance test
        // would pass against a per-instance store.
        grammar::register_action(
            "multiseam-store-read",
            "read what another seam wrote to the plugin store (OR.1)",
            &spec(),
            12,
        );
        grammar::register_action(
            "multiseam-store-write",
            "write to the plugin store from the sync grammar seam (OR.1)",
            &spec(),
            13,
        );
        // OR.3: mint an id from the SYNC grammar seam. `:org-roam-id-create` is
        // a grammar action, and that is the entire reason `new-uuid` is
        // host-side — a guest minting through `wasi:random` would work on the
        // async picker path and take the plugin down here. A test that called
        // it from an async seam would not catch that.
        grammar::register_action(
            "multiseam-uuid",
            "mint an id from the sync grammar seam (OR.3)",
            &spec(),
            14,
        );
        // CD.3: delete a file from the SYNC grammar seam, which is the case
        // `delete-file` exists for — a guest `std::fs::remove_file` there goes
        // through WASI's sync shim and takes the plugin down. Echoes `deleted`
        // or the host's own error text.
        grammar::register_action(
            "multiseam-delete-file",
            "delete a file from the sync grammar seam (CD.3)",
            &spec(),
            50,
        );
        // CD.3b: ask whether a write would land, from the same seam.
        grammar::register_action(
            "multiseam-can-write-file",
            "check a write target from the sync grammar seam (CD.3b)",
            &spec(),
            51,
        );
        // CD.6b: clamp a position into a buffer, from the same seam — where a
        // capture's commit asks it. Args `"<buffer> <line> <byte>"`; echoes
        // `<line>:<byte>` or `none`.
        grammar::register_action(
            "multiseam-clamp-position",
            "clamp a position into a buffer from the sync grammar seam (CD.6b)",
            &spec(),
            52,
        );
        // OB.3c: read a buffer back, by id. Args `"<buffer>"`; echoes the text
        // or `none`.
        grammar::register_action(
            "multiseam-buffer-text",
            "read a buffer's text, gated on this plugin's modes (OB.3c)",
            &spec(),
            53,
        );
        // List a directory from the sync grammar seam. Args `"<dir>"`; echoes
        // the file names, `,`-joined, or the host's error text.
        grammar::register_action(
            "multiseam-list-dir",
            "list a directory's files from the sync grammar seam",
            &spec(),
            55,
        );
        // Defer work from the sync grammar seam. Args `"<payload>"`; echoes
        // `deferred` or the host's error text.
        grammar::register_action(
            "multiseam-defer",
            "hand work to this plugin's own event handler",
            &spec(),
            57,
        );
        // Make a directory from the sync grammar seam. Args `"<dir>"`;
        // echoes `made` or the host's error text.
        grammar::register_action(
            "multiseam-make-dir",
            "make a directory from the sync grammar seam",
            &spec(),
            56,
        );
        // Write a file from the sync grammar seam. Args `"<path>\n<text>"`;
        // echoes `wrote` or the host's error text.
        grammar::register_action(
            "multiseam-write-file",
            "write a file from the sync grammar seam",
            &spec(),
            54,
        );
        // HB.2b: what `excerpt-source` answers a guest standing on a multibuffer
        // row. Every other test of that seam supplies the resolver's arguments
        // itself; this one takes them from the context the HOST handed the
        // guest, which is the only version production runs — and the version
        // that answered `none` for every agenda row while each layer's own
        // tests passed.
        grammar::register_action(
            "multiseam-excerpt-source",
            "echo the source behind the row under the cursor (HB.2b)",
            &spec(),
            15,
        );
        // OC.10: an EX-COMMAND that edits the buffer at the cursor. Before that
        // slice this was not merely awkward, it was impossible: the guest got no
        // cursor to locate the edit and no buffer id to name as the target, so
        // there was no `apply-edit` it could construct at all.
        grammar::register_ex_command(
            "multiseam-ex-edit",
            "replace the cursor's line with EX (OC.10)",
            &ExCommandSpec {
                latency_class: LatencyClass::Reflex,
                accepts_bang: false,
                accepts_range: false,
                args_schema: Vec::new(),
                surface_form: SurfaceForm::Keyword,
            },
            30,
            31,
        );
        // OS.0: an action bound only in Insert mode (via
        // `multiseam-insert-mode` below), so a host test can tell "an
        // Insert-mode plugin chord reached apply-action" from "the chord did
        // nothing" — an echoed constant is loud in a way a silent success
        // is not.
        grammar::register_action(
            "multiseam-insert-fires",
            "echo a marker proving an Insert-mode chord reached apply-action (OS.0)",
            &spec(),
            40,
        );
        // A form's submit and its discard cleanup, declared by
        // `multiseam-form-mode` below. The submit reads the form's own text,
        // so a host test can tell it ran against the form rather than some
        // other buffer.
        grammar::register_action(
            "multiseam-form-submit",
            "submit the form: echo its first line, keep it when empty",
            &spec(),
            41,
        );
        grammar::register_action(
            "multiseam-form-cleanup",
            "a form's discard cleanup: echo a marker",
            &spec(),
            42,
        );
    }

    /// modes seam — a minor mode binding `x` (Normal) to the declining action, so
    /// a test can prove the chord falls through to the builtin `x` (delete char).
    fn register_modes() {
        modes::register_mode(&ModeDeclaration {
            id: "multiseam-mode".to_string(),
            kind: ModeKind::Minor,
            activation_policy: ActivationPolicy::Global,
            capabilities: ModeCapabilities::empty(),
            keymap: vec![ModeKeymapBinding {
                binding_mode: BindingMode::Normal,
                chord: "x".to_string(),
                command: "multiseam-declines".to_string(),
            }],
            // OM.2: majors claim a language; this is a minor, so `none`.
            target_language: None,
            // MO.1: this mode sets no options for its buffers.
            options: vec![],
            form: None,
            refresh_action: None,
            fold_toggle_action: None,
            implies: vec![],
        });
        // AP.0.2 two-hop: a SECOND mode binding the same chord to an action
        // that handles it. Whichever of the two layers the host orders higher,
        // a correct peel ends at `multiseam-handles` — with the old
        // drop-every-layer fall-through it ends at the builtin `x` half the
        // time, which is exactly the bug.
        modes::register_mode(&ModeDeclaration {
            id: "multiseam-second-mode".to_string(),
            kind: ModeKind::Minor,
            activation_policy: ActivationPolicy::Global,
            capabilities: ModeCapabilities::empty(),
            keymap: vec![ModeKeymapBinding {
                binding_mode: BindingMode::Normal,
                chord: "x".to_string(),
                command: "multiseam-handles".to_string(),
            }],
            target_language: None,
            // MO.1: this mode sets no options for its buffers.
            options: vec![],
            form: None,
            refresh_action: None,
            fold_toggle_action: None,
            implies: vec![],
        });
        // OB.3c: a mode scoped to a major, the only kind `buffer-text`'s gate
        // counts. The modes above are `global`, which reach every buffer and
        // so grant no read.
        modes::register_mode(&ModeDeclaration {
            id: "multiseam-scoped-mode".to_string(),
            kind: ModeKind::Minor,
            activation_policy: ActivationPolicy::Majors(vec!["text-mode".to_string()]),
            capabilities: ModeCapabilities::empty(),
            keymap: vec![],
            target_language: None,
            options: vec![],
            form: None,
            refresh_action: None,
            fold_toggle_action: None,
            implies: vec![],
        });
        // OS.0: a THIRD mode, owning Insert-mode bindings — the shape eight
        // later org bindings depend on. `<M-CR>` binds to an action that
        // fires (proves an Insert-mode plugin chord reaches apply-action);
        // `<C-t>` binds to the SAME declining action `multiseam-mode` uses
        // in Normal, but here in Insert, where a decline must fall through
        // to the builtin `<C-t>` (indent by shiftwidth) rather than the
        // builtin Normal `x`.
        modes::register_mode(&ModeDeclaration {
            id: "multiseam-insert-mode".to_string(),
            kind: ModeKind::Minor,
            activation_policy: ActivationPolicy::Global,
            capabilities: ModeCapabilities::empty(),
            keymap: vec![
                ModeKeymapBinding {
                    binding_mode: BindingMode::Insert,
                    chord: "<M-CR>".to_string(),
                    command: "multiseam-insert-fires".to_string(),
                },
                ModeKeymapBinding {
                    binding_mode: BindingMode::Insert,
                    chord: "<C-t>".to_string(),
                    command: "multiseam-declines".to_string(),
                },
            ],
            target_language: None,
            options: vec![],
            form: None,
            refresh_action: None,
            fold_toggle_action: None,
            implies: vec![],
        });
        // A compose form whose submit and cleanup are this plugin's own
        // grammar actions, and whose `gr` is one too: `form-mode` and
        // `refreshable-view-mode` arrive through the implies cascade, as
        // they do for a native mode.
        // @example modes.register-mode: Declare a mode whose buffers are forms, submitted and discarded through the plugin's own actions
        modes::register_mode(&ModeDeclaration {
            id: "multiseam-form-mode".to_string(),
            kind: ModeKind::Minor,
            activation_policy: ActivationPolicy::Manual,
            capabilities: ModeCapabilities::empty(),
            keymap: vec![],
            target_language: None,
            options: vec![],
            form: Some(FormSpec {
                kind: FormKind::Compose,
                submit: "multiseam-form-submit".to_string(),
                discard: Some("multiseam-form-cleanup".to_string()),
            }),
            refresh_action: Some("multiseam-read".to_string()),
            fold_toggle_action: None,
            implies: vec![],
        });
        // @end-example
        // Every command it names is unregistered: each declaration is
        // dropped, and the mode still registers.
        modes::register_mode(&ModeDeclaration {
            id: "multiseam-unknown-commands-mode".to_string(),
            kind: ModeKind::Minor,
            activation_policy: ActivationPolicy::Manual,
            capabilities: ModeCapabilities::empty(),
            keymap: vec![],
            target_language: None,
            options: vec![],
            form: Some(FormSpec {
                kind: FormKind::View,
                submit: "multiseam-no-such-submit".to_string(),
                discard: None,
            }),
            refresh_action: Some("multiseam-no-such-refresh".to_string()),
            fold_toggle_action: Some("multiseam-no-such-fold".to_string()),
            implies: vec![],
        });
    }

    /// config seam — register a typed option.
    fn register_options() {
        config::register_option(
            // Short name — the host auto-namespaces to `multiseam.style`.
            "style",
            OptionType::String,
            "auto",
            "spike option proving the config seam co-registers from one component",
        );
        // @example ui.register-segment: Register a right-zone modeline segment (namespaced to `multiseam.clock`) from an async seam
        // Register a modeline element from an ASYNC seam's registration
        // export. Short id — the host auto-namespaces it to
        // `multiseam.clock`, the same way it namespaces the option above.
        ui::register_segment("clock", UiZone::Right, 7);
        // @end-example
        // @example ui.emit-segment: Push new text into a modeline segment the plugin registered
        ui::emit_segment("clock", "\u{25f7} 0:14");
        // @end-example
        // @example ui.notify: Report the outcome of background work in `*messages*`, from an async seam
        ui::notify(&lattice::plugin_host::types::UiNotification {
            level: lattice::plugin_host::types::EchoLevel::Info,
            message: "multiseam: options registered".to_string(),
        });
        // @end-example
        // OR.1: write from the ASYNC seam. The grammar seam's
        // `multiseam-store-read` reads it back out of a different
        // `wasmtime::Store` — one plugin, one store, N instances.
        let _ = host_services::store_put("multiseam/probe", b"from-config");
    }
}

impl GrammarCallbacks for Component {
    fn apply_action(
        callback: u32,
        ctx: ActionContext,
        doc: &Document,
        tree: Option<&TreeSnapshot>,
    ) -> Result<Vec<Effect>, String> {
        match callback {
            1 => {
                let start = ctx.cursor;
                let end = Position {
                    line: start.line,
                    byte: start.byte + 1,
                };
                let text = doc.get_text_range(Range { start, end })?;
                Ok(vec![Effect::Echo(EchoPayload {
                    level: EchoLevel::Info,
                    text,
                })])
            }
            // AP.0.2: decline the chord — the dispatcher falls through.
            2 => Ok(vec![Effect::Declined]),
            // AP.0.2 two-hop: handle it, visibly.
            6 => Ok(vec![Effect::ApplyEdit(ApplyEditPayload {
                target: ctx.buffer_id,
                edit: Edit {
                    range: Range {
                        start: Position { line: 0, byte: 0 },
                        end: Position {
                            line: 0,
                            byte: doc.line(0).map(|l| l.len() as u32).unwrap_or(0),
                        },
                    },
                    kind: EditKind::Replace("HANDLED".to_string()),
                },
                cursor: None,
            })]),
            // TS.1: resolve the enclosing `block` scope through the tree-snapshot
            // handle and echo `<language>:<kind>:<named-child-count>` — proof the
            // seam crossed (handle received, `enclosing` walked host-side, node
            // projection returned). `err` when there's no tree (no grant / no
            // parse) or no enclosing block (graceful degradation).
            3 => {
                // @example tree-sitter.tree-snapshot.language: Report the tree's language with the enclosing block's kind and named-child count
                let tree = tree.ok_or("multiseam: no tree snapshot")?;
                let node = tree
                    .enclosing(ctx.cursor, &["block".to_string()])
                    .ok_or("multiseam: no enclosing block")?;
                Ok(vec![Effect::Echo(EchoPayload {
                    level: EchoLevel::Info,
                    text: format!(
                        "{}:{}:{}",
                        tree.language(),
                        node.kind(),
                        node.named_child_count()
                    ),
                })])
                // @end-example
            }
            // TS.2: compile + run a query through the seam; echo
            // `<count>:<first-capture-name>:<first-node-kind>` — proof the
            // compiled query crossed, ran host-side (predicates included), and the
            // capture nodes came back.
            4 => {
                // @example tree-sitter.tree-snapshot.run-query: Compile a query, run it over the whole tree, and read each capture's name and node
                let tree = tree.ok_or("multiseam: no tree snapshot")?;
                let query = tree.compile_query("(function_item name: (identifier) @fname)")?;
                let caps = tree.run_query(&query, None);
                let first = caps
                    .first()
                    .map(|c| format!("{}:{}", c.name, c.node.kind()))
                    .unwrap_or_default();
                Ok(vec![Effect::Echo(EchoPayload {
                    level: EchoLevel::Info,
                    text: format!("{}:{}", caps.len(), first),
                })])
                // @end-example
            }
            // TS.2: walk with a tree-cursor; echo `<moved>:<kind-after-descent>` —
            // proof the cursor crossed and its `goto-*` mutated host-side state.
            5 => {
                // @example tree-sitter.tree-cursor.goto-first-named-child: Walk the tree with a cursor: descend to the first named child and read its kind
                let tree = tree.ok_or("multiseam: no tree snapshot")?;
                let cursor = tree.root().walk();
                let moved = cursor.goto_first_named_child();
                let kind = cursor.current_node().kind();
                Ok(vec![Effect::Echo(EchoPayload {
                    level: EchoLevel::Info,
                    text: format!("{moved}:{kind}"),
                })])
                // @end-example
            }
            // OM.11: proof the `host-services` import is reachable here at
            // all. Ungranted, so `walk` answers `err`; echoing which way it
            // went distinguishes "the seam is wired" from "the seam is
            // missing", which an unresolved import would have turned into a
            // load failure long before this ran.
            7 => {
                // @example host-services.walk: Walk a directory, handling the `err` a plugin without an `fs` grant gets
                let text = match host_services::walk("/") {
                    Ok(paths) => format!("walked:{}", paths.len()),
                    Err(_) => "refused".to_string(),
                };
                // @end-example
                Ok(vec![Effect::Echo(EchoPayload {
                    level: EchoLevel::Info,
                    text,
                })])
            }
            // OC.1: emit onto the host's event bus from inside a grammar
            // callback. The payload is the cursor line so the subscriber can
            // prove the bytes crossed verbatim rather than matching on a
            // constant that a stub could also produce.
            8 => {
                host_services::emit_event(
                    "multiseam/pinged",
                    &[ctx.cursor.line as u8, ctx.cursor.byte as u8],
                );
                Ok(Vec::new())
            }
            // OC.3: the modeline must be unreachable here. Both calls are made
            // so the test covers register AND emit; the echo reports what
            // `register-segment` answered.
            10 => {
                let registered = ui::register_segment("grammar-clock", UiZone::Right, 7);
                ui::emit_segment("grammar-clock", "should not appear");
                Ok(vec![Effect::Echo(EchoPayload {
                    level: EchoLevel::Info,
                    text: format!("registered:{registered}"),
                })])
            }
            // OC.6: the `events` import must RESOLVE here — org declares it for
            // its clock and provides grammar too, so an absent import would fail
            // the whole component. And `wake-every` must refuse: the wake stays
            // off the keystroke path even though the import is reachable from
            // it. Echoing the id distinguishes the two.
            11 => {
                let id = events::wake_every(60_000);
                Ok(vec![Effect::Echo(EchoPayload {
                    level: EchoLevel::Info,
                    text: format!("wake:{id}"),
                })])
            }
            // OC.4: echo the host's offset AND what the guest's own clock says,
            // so a test can prove the two are different sources rather than one
            // value copied twice. `wasi:clocks` is UTC; the offset is not.
            9 => {
                // @example host-services.local-utc-offset-seconds: Read the host's local UTC offset; the guest's own clock (`wasi:clocks`) is UTC-only
                let utc = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                let offset = host_services::local_utc_offset_seconds();
                Ok(vec![Effect::Echo(EchoPayload {
                    level: EchoLevel::Info,
                    text: format!("{offset}:{utc}"),
                })])
                // @end-example
            }
            // OR.1: what does the sync grammar seam see of what the async
            // config seam wrote? Echoes `<generation>:<value|none>`, so a test
            // can tell "the store is shared" from "the store is empty" from
            // "the call was refused".
            12 => {
                // @example host-services.store-generation: Read a store key another seam wrote, alongside the store's generation counter
                let value = host_services::store_get("multiseam/probe")
                    .and_then(|b| String::from_utf8(b).ok())
                    .unwrap_or_else(|| "none".to_string());
                Ok(vec![Effect::Echo(EchoPayload {
                    level: EchoLevel::Info,
                    text: format!("{}:{}", host_services::store_generation(), value),
                })])
                // @end-example
            }
            // OR.1: the reverse direction plus `keys`. Echoes
            // `<put-result>:<comma-joined keys under "multiseam/">`.
            13 => {
                // @example host-services.store-keys: Write a key to the plugin store, then list every key under a prefix
                let put = match host_services::store_put("multiseam/from-grammar", b"g") {
                    Ok(()) => "ok".to_string(),
                    Err(e) => format!("err({e})"),
                };
                Ok(vec![Effect::Echo(EchoPayload {
                    level: EchoLevel::Info,
                    text: format!("{put}:{}", host_services::store_keys("multiseam/").join(",")),
                })])
                // @end-example
            }
            // HB.2b: the seam as the guest sees it, echoed rather than applied
            // as an edit so a `none` is as loud as a hit — the failure mode
            // here is the seam answering nothing, and an edit-shaped probe
            // reports that as silence.
            15 => {
                // @example host-services.excerpt-source: Resolve the multibuffer row under the cursor to its source file and line
                let answer = match host_services::excerpt_source(
                    u64::from(ctx.buffer_id),
                    ctx.cursor.line,
                ) {
                    Some(loc) => format!("{}@{} in {}", loc.path, loc.line, loc.buffer),
                    None => "none".to_string(),
                };
                Ok(vec![Effect::Echo(EchoPayload {
                    level: EchoLevel::Info,
                    text: format!(
                        "excerpt-source({},{})={answer}",
                        ctx.buffer_id, ctx.cursor.line
                    ),
                })])
                // @end-example
            }
            // OR.3: two ids from the sync grammar seam, echoed as `<a>|<b>`.
            // Two rather than one so a test can prove they differ — a stub
            // returning a constant would satisfy every shape assertion a single
            // id could carry.
            14 => {
                // @example host-services.new-uuid: Mint ids from the sync grammar seam, propagating an entropy failure as an err
                let a = host_services::new_uuid()?;
                let b = host_services::new_uuid()?;
                Ok(vec![Effect::Echo(EchoPayload {
                    level: EchoLevel::Info,
                    text: format!("{a}|{b}"),
                })])
                // @end-example
            }
            52 => {
                let spec = match &ctx.args {
                    Args::String(s) => s.clone(),
                    other => {
                        return Err(format!("multiseam: clamp-position wants numbers, got {other:?}"));
                    }
                };
                let n: Vec<u32> = spec.split_whitespace().filter_map(|w| w.parse().ok()).collect();
                let [buffer, line, byte] = n[..] else {
                    return Err(format!("multiseam: clamp-position wants three numbers, got {spec:?}"));
                };
                // @example host-services.clamp-position: Clamp a remembered position into a buffer's current bounds; `none` means the buffer closed
                let text = match host_services::clamp_position(buffer, Position { line, byte }) {
                    Some(p) => format!("{}:{}", p.line, p.byte),
                    None => "none".to_string(),
                };
                Ok(vec![Effect::Echo(EchoPayload {
                    level: EchoLevel::Info,
                    text,
                })])
                // @end-example
            }
            53 => {
                let buffer: u32 = match &ctx.args {
                    Args::String(s) => s
                        .trim()
                        .parse()
                        .map_err(|_| format!("multiseam: buffer-text wants a buffer id, got {s:?}"))?,
                    other => {
                        return Err(format!("multiseam: buffer-text wants a buffer id, got {other:?}"));
                    }
                };
                // @example host-services.buffer-text: Read back a buffer one of this plugin's modes runs in; `none` for any other
                let text = host_services::buffer_text(buffer).unwrap_or_else(|| "none".to_string());
                Ok(vec![Effect::Echo(EchoPayload {
                    level: EchoLevel::Info,
                    text,
                })])
                // @end-example
            }
            51 => {
                let path = match &ctx.args {
                    Args::String(s) => s.clone(),
                    other => {
                        return Err(format!("multiseam: can-write-file wants a path, got {other:?}"));
                    }
                };
                // @example host-services.can-write-file: Check whether a write to a path would land, before committing to it
                let text = match host_services::can_write_file(&path) {
                    Ok(()) => "writable".to_string(),
                    Err(e) => format!("error: {e}"),
                };
                Ok(vec![Effect::Echo(EchoPayload {
                    level: EchoLevel::Info,
                    text,
                })])
                // @end-example
            }
            54 => {
                let (path, body) = match &ctx.args {
                    Args::String(s) => s.split_once('\n').unwrap_or((s.as_str(), "")),
                    other => {
                        return Err(format!("multiseam: write-file wants a path, got {other:?}"));
                    }
                };
                // @example host-services.write-file: Write a file and know it is on disk before starting a process that reads it
                let text = match host_services::write_file(path, body) {
                    Ok(()) => "wrote".to_string(),
                    Err(e) => format!("error: {e}"),
                };
                Ok(vec![Effect::Echo(EchoPayload {
                    level: EchoLevel::Info,
                    text,
                })])
                // @end-example
            }
            55 => {
                let dir = match &ctx.args {
                    Args::String(s) => s.clone(),
                    other => {
                        return Err(format!("multiseam: list-dir wants a path, got {other:?}"));
                    }
                };
                // @example host-services.list-dir: List the files directly in a directory, by name
                let text = match host_services::list_dir(&dir) {
                    Ok(paths) => paths
                        .iter()
                        .filter_map(|p| p.rsplit(['/', '\\']).next())
                        .collect::<Vec<_>>()
                        .join(","),
                    Err(e) => format!("error: {e}"),
                };
                // @end-example
                Ok(vec![Effect::Echo(EchoPayload {
                    level: EchoLevel::Info,
                    text,
                })])
            }
            57 => {
                let payload = match &ctx.args {
                    Args::String(s) => s.clone(),
                    other => {
                        return Err(format!("multiseam: defer wants a payload, got {other:?}"));
                    }
                };
                // @example host-services.defer: Hand slow work from a keystroke's command to this plugin's own event handler
                let text = match host_services::defer(payload.as_bytes()) {
                    Ok(()) => "deferred".to_string(),
                    Err(e) => format!("error: {e}"),
                };
                // @end-example
                Ok(vec![Effect::Echo(EchoPayload {
                    level: EchoLevel::Info,
                    text,
                })])
            }
            56 => {
                let dir = match &ctx.args {
                    Args::String(s) => s.clone(),
                    other => {
                        return Err(format!("multiseam: make-dir wants a path, got {other:?}"));
                    }
                };
                // @example host-services.make-dir: Make a directory of the plugin's own before saving into it
                let text = match host_services::make_dir(&dir) {
                    Ok(()) => "made".to_string(),
                    Err(e) => format!("error: {e}"),
                };
                // @end-example
                Ok(vec![Effect::Echo(EchoPayload {
                    level: EchoLevel::Info,
                    text,
                })])
            }
            50 => {
                let path = match &ctx.args {
                    Args::String(s) => s.clone(),
                    other => {
                        return Err(format!("multiseam: delete-file wants a path, got {other:?}"));
                    }
                };
                // @example host-services.delete-file: Delete a file from the sync grammar seam, surfacing the host's error text
                let text = match host_services::delete_file(&path) {
                    Ok(()) => "deleted".to_string(),
                    Err(e) => format!("error: {e}"),
                };
                Ok(vec![Effect::Echo(EchoPayload {
                    level: EchoLevel::Info,
                    text,
                })])
                // @end-example
            }
            // OT.2: parse an off-buffer file and report what came back, so the
            // test can tell "the tree crossed" from "the host said none".
            // Echoes `<root-kind>:<named-child-count>`.
            22 => {
                // @example tree-sitter.parse-file: Parse a file that is not open in a buffer and inspect its root node
                let path = match &ctx.args {
                    Args::String(s) => s.clone(),
                    other => return Err(format!("multiseam: parse-file wants a path, got {other:?}")),
                };
                let snapshot = tree_sitter::parse_file(&path)
                    .ok_or_else(|| format!("multiseam: parse-file returned none for {path}"))?;
                let root = snapshot.root();
                Ok(vec![Effect::Echo(EchoPayload {
                    level: EchoLevel::Info,
                    text: format!("{}:{}", root.kind(), root.named_child_count()),
                })])
                // @end-example
            }
            // OS.0: bound only in Insert mode (`multiseam-insert-mode`). A
            // fixed marker, not a computed value — the point is only "did
            // apply-action run at all".
            40 => Ok(vec![Effect::Echo(EchoPayload {
                level: EchoLevel::Info,
                text: "multiseam-insert-fired".to_string(),
            })]),
            41 => {
                // @example grammar-callbacks.apply-action: A form's submit: read the form's text and report whether it was taken
                let first = doc.line(0).unwrap_or_default();
                let first = first.trim_end();
                if first.is_empty() {
                    return Ok(vec![
                        Effect::Echo(EchoPayload {
                            level: EchoLevel::Warn,
                            text: "multiseam-form: nothing to submit".to_string(),
                        }),
                        Effect::Form(FormOutcome::Kept),
                    ]);
                }
                Ok(vec![
                    Effect::Echo(EchoPayload {
                        level: EchoLevel::Info,
                        text: format!("multiseam-form submitted: {first}"),
                    }),
                    Effect::Form(FormOutcome::Done),
                ])
                // @end-example
            }
            42 => Ok(vec![
                Effect::Echo(EchoPayload {
                    level: EchoLevel::Info,
                    text: "multiseam-form-cleaned".to_string(),
                }),
                Effect::Form(FormOutcome::Done),
            ]),
            other => Err(format!("multiseam: unknown action callback {other}")),
        }
    }

    // @example grammar-callbacks.apply-motion: A motion answered from the parse tree: jump to where the tree's span ends
    fn apply_motion(
        c: u32,
        _ctx: MotionContext,
        _doc: &Document,
        tree: Option<&TreeSnapshot>,
    ) -> Result<MotionResult, String> {
        match c {
            // Target the end of the parse tree's own span. Unanswerable
            // without the tree, so `none` surfaces as a guest err rather than a
            // wrong-but-believable line.
            20 => {
                let tree = tree.ok_or_else(|| "multiseam: motion got no tree".to_string())?;
                Ok(MotionResult {
                    target: tree.root().byte_range().end,
                    linewise: true,
                })
            }
            other => Err(format!("multiseam: unknown motion callback {other}")),
        }
    }
    // @end-example
    fn apply_operator(
        c: u32,
        _ctx: OperatorContext,
        _doc: &Document,
        tree: Option<&TreeSnapshot>,
    ) -> Result<Vec<Effect>, String> {
        match c {
            // RF.4a: the operator peer of `multiseam-tree-motion` — answers
            // from the tree alone, so a host that stops minting it fails.
            23 => {
                let tree = tree.ok_or_else(|| "multiseam: operator got no tree".to_string())?;
                Ok(vec![Effect::Echo(EchoPayload {
                    level: EchoLevel::Info,
                    text: format!("tree-op|{}", tree.root().kind()),
                })])
            }
            other => Err(format!("multiseam: unknown operator callback {other}")),
        }
    }
    // @example tree-sitter.node.byte-range: Answer a text object with a tree node's `byte-range`, erring when there is no tree
    fn apply_text_object(
        c: u32,
        _ctx: TextObjectContext,
        _doc: &Document,
        tree: Option<&TreeSnapshot>,
    ) -> Result<Range, String> {
        match c {
            // The structural peer — org's `ir` / `ar` resolve a subtree,
            // which IS a tree node rather than a star count.
            21 => {
                let tree = tree.ok_or_else(|| "multiseam: text object got no tree".to_string())?;
                Ok(tree.root().byte_range())
            }
            other => Err(format!("multiseam: unknown text-object callback {other}")),
        }
    }
    // @end-example
    fn parse_ex_args(_c: u32, _rest: String, _bang: bool) -> Result<Args, String> {
        Err("multiseam: no ex-commands".into())
    }
    // @example grammar-callbacks.apply-ex-command: An ex-command that replaces the cursor's line, targeting the buffer the context names
    fn apply_ex_command(
        c: u32,
        ctx: ExCommandContext,
        doc: &Document,
        tree: Option<&TreeSnapshot>,
    ) -> Result<Vec<Effect>, String> {
        if c == 31 {
            // `ctx.cursor` says which line, `ctx.buffer_id` names the target,
            // `doc` proves the buffer is readable, and `tree` proves the parse
            // crossed too. The echo reports the last two so a regression in the
            // context fails loudly rather than editing the right line for the
            // wrong reason.
            let had_line = doc.line(ctx.cursor.line).is_some();
            let kind = tree.map(|t| t.root().kind()).unwrap_or_else(|| "none".into());
            let old = doc.line(ctx.cursor.line).unwrap_or_default();
            return Ok(vec![
                Effect::ApplyEdit(ApplyEditPayload {
                    target: ctx.buffer_id,
                    edit: Edit {
                        range: Range {
                            start: Position { line: ctx.cursor.line, byte: 0 },
                            end: Position {
                                line: ctx.cursor.line,
                                byte: old.len() as u32,
                            },
                        },
                        kind: EditKind::Replace(format!("EX:{had_line}:{kind}")),
                    },
                    cursor: None,
                }),
            ]);
        }
        Err("multiseam: no ex-commands".into())
    }
    // @end-example
}

export!(Component);
