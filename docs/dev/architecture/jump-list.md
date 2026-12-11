# Jump list

**Status:** 🚧 in progress. Slice plan:
[`slice-plans/jump-list.md`](../operations/slice-plans/jump-list.md).

Vim's jump list, `<C-o>` back and `<C-i>` / `<Tab>` forward, and the picker
that lists it, `:history jumps`. Owned by **`jump-list-mode`**, a minor mode
active on every buffer. The change list ([`change-list.md`](change-list.md))
is its sibling: where you changed something rather than where you went.

---

## 1. Goal

The jump list is a feature set (a list, three keys, a walk, a picker), and
until this move the host owned all of it: the ring was two `Editor` fields,
the keys were Builtin bindings, the walk was `Editor::do_jump_history`, and
the picker read a copy of the ring the host pushed into every picker
context. The goal is the standing rule for a feature set: one mode owns the
keys, the handler bodies, the state and the picker, and the host keeps only
generic primitives any mode could use.

| | Before | After |
|---|---|---|
| The list | `Editor::position_history` + cursor | `JumpList`, a service the mode registers |
| Recording | `Editor::push_position_history`, ~20 call sites | the same funnel, writing to the service |
| `<C-o>` / `<C-i>` / `<Tab>` | Builtin bindings | `jump-list-mode`'s keymap, ranked below majors |
| The walk | `do_jump_history` / `do_walk_history`, branching on `BufferKind` | the mode's handlers; the host shows the result |
| The picker | `jumps`, in `lattice-picker` | `jumps-history`, the mode's; `:history jumps` |

---

## 2. The list is the mode's

`JumpList` (in `lattice-mode`, `modes/jump_list`) holds the entries and the
walk position, capped at 100. Each entry is a buffer id, a position, the
source that pushed it (`AutoJump`, `PluginPush`, `NamedMark`, `ExplicitMark`)
and a **view anchor** (§4). It carries no `BufferKind`: whether an entry can
still be reached is whether its buffer is still in the registry
(`BufferStore::contains_buffer`), which is true for help popups too, so the
walk has no kind branch.

The list stays one global ring with tagged sources (design.md §5.1.1): the
jump walk filters to jumps, the unbound mark walk to named marks. It is not
per buffer and not per pane; `<C-6>` / `<C-7>` are the per-pane trail.

## 3. Recording stays a host funnel

Jumps are recorded by host machinery that is generic, not by the mode:
`activate_buffer_only` (every "this pane now shows another buffer"), the
jump motions in `run_document_invocation`, search, `Effect::RecordJump`
from modes and plugins, picker jumps, help links. They all call
`Editor::push_position_history`, which now writes into the service. Moving
those twenty call sites into the mode would not move ownership, only
scatter the mode across the host; the funnel is the seam, like
`Document::record_change` is for the change list.

`gf` rolls the ring back when it opened nothing; the service offers a
snapshot / restore pair for that.

## 4. Showing a jump is a host primitive

Landing on an entry is not the mode's business: it means activating a
buffer of any kind into the pane, leaving a focused popup first, clamping
the cursor, opening folds, and for a terminal restoring the scrollback row
and the Normal-mode cursor mirror. That is host state, so it is an effect:

- **`Effect::ShowJump { target, position, anchor }`** shows `target` at
  `position` and restores the view anchor. The host resolves the buffer's
  kind itself; the mode never names one.
- **`Effect::ViewBack`** steps the focused view's own back history: today the
  help popup's link trail (`popup_back_stack`). `<C-o>` in a popup that has
  followed links walks back through them before the jump list.

The mode needs two facts about views it cannot read itself, so the host
registers a **`JumpViews`** service:

- `anchor(buffer)`: the view state a jump must restore beyond the cursor.
  A terminal's scrollback offset; `0` for every other buffer.
- `back_depth(buffer)`: how many steps of its own back history the view
  showing `buffer` has. The popup back stack's length for the popup buffer;
  `0` otherwise.

Both are generic (any future view with scroll state or a back trail fills
them), and neither names a kind to the mode.

Neither effect crosses the plugin boundary: a plugin moves through the jump
list with `AppEffect::JumpHistoryBack` / `Forward` (§6), and a plugin cannot
address a buffer for `ShowJump` without the buffer-handle seam, which
rejects it exactly as it rejects `CursorMoveIn`.

## 5. The keys rank below the major

A minor mode's layer sits above the buffer's major. For most minors that is
the point (a minor adds behaviour to whatever major it lands on), but the
jump keys are defaults: org binds `<Tab>` to cycle folds, foldable views and
magit sections to toggle, and each of those must keep winning. As an
ordinary minor, `jump-list-mode` would shadow all of them.

So a mode declares a **keymap rank**, `Mode::keymap_rank()`:
`AboveMajor` (the default, unchanged for every existing mode) or
`BelowMajor`. `ActiveModes::keymap_gated_ids` orders the gated layers as:
below-major minors, then the major, then the other minors, each group in
activation order. Option resolution keeps reading `minors()` in activation
order; only the keymap order changes. This is emacs's split between
`global-map` (below the major) and minor-mode maps (above it), and every
future mode that contributes defaults will need it.

A declining binding still falls through layer by layer
(`decline.rs`): table-mode's `<Tab>` outside a table declines past the
major to `jump-list-mode`, then to Builtin.

## 6. The plugin API is unchanged

`AppEffect::JumpHistoryBack` / `JumpHistoryForward` /
`WalkMarkHistoryBack` / `WalkMarkHistoryForward` and `Effect::RecordJump`
are in the WIT `app-effect` and `effect` enums. They stay. The host routes
each AppEffect to the mode's action of the same meaning, so a plugin that
asks for "jump back" gets exactly what `<C-o>` does. `PickerContext`'s
`position-history`, which plugins read, is still filled, from the service.

## 7. `:history jumps`

The picker moves into the mode and is renamed `jumps-history`, so
`:history jumps` opens it through the generic `<kind>` → `<kind>-history`
rule. `:picker jumps` goes away; pickers have no alias mechanism, and a
second registration would list the source twice.

---

## Rejected

- **Keep the keys Builtin, move only the list and the picker.** A
  half-migration: the mode would own data whose keys and walk live in the
  host, which is the shape the mode-ownership rule exists to prevent.
- **An ordinary minor that binds `<Tab>`, with every major re-asserting
  it.** Each major would have to know the jump list exists, and a major that
  forgot would lose `<Tab>` silently.
- **Let the mode drop `<Tab>`.** Terminals send `<C-i>` as `<Tab>`, so in
  the TUI `<Tab>` is the forward key; leaving it Builtin keeps half the
  surface in the host.
- **Help-mode owns `<C-o>` in a popup and declines to the jump list.** A
  mode action handler cannot decline (only grammar actions can), and the
  popup's minors are activated in an order that would let a Universal minor
  shadow help-mode. `back_depth` keeps the decision in one handler.
