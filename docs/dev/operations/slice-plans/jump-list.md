# Jump list — slice plan

Design: [`architecture/jump-list.md`](../../architecture/jump-list.md).
Branch `edit-history`, after the change list
([`archive/change-list.md`](archive/change-list.md)).

| Slice | What | Status |
|---|---|---|
| JL.1 | Keymap rank: `Mode::keymap_rank()` (`AboveMajor` default, `BelowMajor`); `ActiveModes::keymap_gated_ids` orders below-major minors before the major. No mode uses it yet. | ✅ |
| JL.2 | `JumpList` service in `lattice-mode`: entries keyed by buffer id with a view anchor, no `BufferKind`. `Editor::position_history` / `_cursor` go; the push funnel, `gf`'s rollback, the picker context and `:describe-buffer` use the service. No behaviour change. | ✅ |
| JL.3 | `Effect::ShowJump` + `Effect::ViewBack` + the `JumpViews` service (`anchor`, `back_depth`); the host's walk lands entries through them. Both effects refused at the plugin boundary. No behaviour change. | 📝 |
| JL.4 | `jump-list-mode` (Universal, `BelowMajor`) owns `<C-o>`, `<C-i>`, `<Tab>` and the mark walk; its handlers walk the service and return the JL.3 effects. Builtin bindings, `do_jump_history`, `do_walk_history`, `do_mark_history` and the `Action` variants go; the AppEffects route to the mode's actions. Peer conformance scenarios (popup back trail, terminal anchor, a major's `<Tab>` winning). `:help jump-list-mode`; design.md §5.1.1 and CLAUDE.md updated. | 📝 |
| JL.5 | `jumps-history` picker in the mode; `:history jumps`; `jumps` and `:picker jumps` removed (a history belongs to `:history`, not the generic picker). Help page renamed. A dedicated `:help history` page: `:history <kind>`, every kind with its keys, what it records and what `<CR>` does, and the rule every history keeps (newest first, oldest last); `:help picker`'s history section points to it. | 📝 |
