# Jump list — slice plan

Design: [`architecture/jump-list.md`](../../architecture/jump-list.md).
Branch `edit-history`, after the change list
([`archive/change-list.md`](archive/change-list.md)).

| Slice | What | Status |
|---|---|---|
| JL.1 | Keymap rank: `Mode::keymap_rank()` (`AboveMajor` default, `BelowMajor`); `ActiveModes::keymap_gated_ids` orders below-major minors before the major. No mode uses it yet. | ✅ |
| JL.1b | Default keys rank beneath the user too: a `BelowMajor` minor's layer sits under the always-on layers (`KeymapHandle::rank_beneath_always_on`, set where a mode's keymap installs), so an `init.rs` binding of `<C-o>` / `<Tab>` / `g;` wins. `change-list-mode` takes the rank. `keymap-architecture.md` §2's table corrected (it put User above the modes, which the code never did). Bench `keymap_handle_lookup_with_three_minors_one_beneath`. | ✅ |
| JL.2 | `JumpList` service in `lattice-mode`: entries keyed by buffer id with a view anchor, no `BufferKind`. `Editor::position_history` / `_cursor` go; the push funnel, `gf`'s rollback, the picker context and `:describe-buffer` use the service. No behaviour change. | ✅ |
| JL.3 | `Effect::ShowJump` + `Effect::ViewBack` + the `JumpViews` service (`anchor`, `back_depth`); the host's walk lands entries through them. Both effects refused at the plugin boundary. No behaviour change. | ✅ |
| JL.4 | `jump-list-mode` (Universal, `BelowMajor`) owns `<C-o>`, `<C-i>`, `<Tab>` and the mark walk; its handlers walk the service and return the JL.3 effects. Builtin bindings, `do_jump_history`, `do_walk_history`, `do_mark_history` and the `Action` variants go; the AppEffects route to the mode's actions. Peer conformance scenarios (popup back trail, terminal anchor, a major's `<Tab>` winning). `:help jump-list-mode`; design.md §5.1.1 and CLAUDE.md updated. | ✅ |
| JL.5 | History sources declare themselves: `PickerSourceSpec::history: Option<Cow<str>>` and WIT `picker-source-spec.history: option<string>` (plugin API 0.10.0, `xtask bump-plugin-api`). `:history <kind>` and its completion read the declared kinds (the `<kind>-history` naming rule and the commands / searches / pane-buffers table go); `:picker` neither lists nor opens a history and says where it is. Every native history declares its kind. Documented in the picker-source rustdoc, the WIT doc, the plugin authoring guide and `:help picker`. | 📝 |
| JL.6 | `jumps-history` picker in the mode, declaring kind `jumps`; `:history jumps`; `jumps` and `:picker jumps` removed. Help page renamed. A dedicated `:help history` page: `:history <kind>`, every kind with its keys, what it records and what `<CR>` does, and the rule every history keeps (newest first, oldest last); `:help picker`'s history section points to it. | 📝 |
