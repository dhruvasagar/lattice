# Change list — slice plan

Design: [`architecture/change-list.md`](../../../architecture/change-list.md).
Branch `edit-history`, shared with the jump-list mode.

| Slice | What | Status |
|---|---|---|
| CL.1 | `ChangeList` on `Document`: record one entry per undo unit, move entries across every edit / undo / redo, cap 100, publish on `DocumentSnapshot`. Bench `insert_with_change_list`. | ✅ |
| CL.2 | `ActionContext::count`: a mode handler sees the invocation's count (`3g;`). | ✅ |
| CL.3 | `change-list-mode`: `g;` / `g,` walk the buffer's list. Unbinds the named-mark walk from `g;` / `g,` (the `action:walk-mark-history-*` actions stay, unbound: their `AppEffect`s are in the plugin API) and updates design.md §5.1.1. `:help change-list-mode`; keystroke scenarios in the peer conformance suite, so both renderers carry the count. | ✅ |
| CL.4 | `edits-history` picker: `:history edits` over every buffer visiting a file, newest first; `<CR>` jumps. `:help picker-edits-history`. | ✅ |
