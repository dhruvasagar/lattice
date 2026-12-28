# Loading placeholder (LP) — slice plan

Design: [`docs/dev/architecture/headerline.md`](../../architecture/headerline.md)
§8a. Asked for by Dhruva on 2026-12-28 (`C-x g` showed a blank buffer while
`git status` ran); option (B), the host placeholder, chosen the same day.
Built on `layouts`, beside the open-file loading row it shares a type with.

| Slice | What | Crates | Status |
|---|---|---|---|
| LP.1 | A placeholder headerline yields to any other sticky row | cells, host | ✅ |
| LP.2 | The cascade shows `loading <name>…` while a pathless buffer's major activates past the grace | mode, host | 📝 |

- **LP.1:** `VirtualRowProvider::placeholder()` (default `false`);
  `HeaderlineProvider::placeholder(id, inner)`. The virtual-rows worker
  keeps a placeholder's rows only when no other provider on the buffer drew
  a sticky row. `FixedHeaderline` moves from the host to `lattice-cells` so
  the open-file loading row and the placeholder are one type.
  **Landed 2026-12-28.** Review (Sonnet) found that `FixedHeaderline`'s
  version was a constant, so a text replaced under the same id (an open's
  `loading x…` becoming `could not read x…`) hit the worker's cache and
  stayed on screen; its version is the text's hash now, with a worker test.
  A form's key-hint row is sticky and so hides the placeholder: noted in
  the design as a known limit.
- **LP.2:** in `spawn_cascade`, a major's `on_activate` raced against the
  grace (150 ms) when its buffer has no path; past it, the placeholder is
  registered through the `VirtualRowRegistrar` service, named from the
  `BufferStore`, and removed (a guard's drop) when the activation resolves.
  Show and hide each publish `BufferLoadingChanged`, which the host boot
  wakes on. Tests: a test major gated on a channel shows the row past the
  grace, not before; the row goes when it resolves, worked or failed; an
  owner's headerline replaces it; a buffer with a file never gets it.
