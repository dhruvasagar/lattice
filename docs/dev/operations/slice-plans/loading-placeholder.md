# Loading placeholder (LP) — slice plan

Design: [`docs/dev/architecture/headerline.md`](../../architecture/headerline.md)
§8a. Asked for by Dhruva on 2026-12-28 (`C-x g` showed a blank buffer while
`git status` ran); option (B), the host placeholder, chosen the same day.
Built on `layouts`, beside the open-file loading row it shares a type with.

| Slice | What | Crates | Status |
|---|---|---|---|
| LP.1 | A placeholder headerline yields to any other sticky row | cells, host | ✅ |
| LP.2 | The cascade shows `loading <name>…` while a pathless buffer's major activates past the grace | mode, host | ✅ |
| LP.3 | Owners that fill after activation say they are loading: plugin views (a WIT signal), blame, the agent log and plugin trace | wit, plugin-host, mode | ⛔ |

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
  **Landed 2026-12-28.** `lattice_mode::loading_row::activating` wraps a
  major's `on_activate` in `spawn_cascade`; the race is a `poll_fn` over
  the activation and a `tokio::time::sleep` (the crate has no `macros`
  feature). Without a runtime, a `BufferStoreHandle` or a registrar it
  does nothing. Mutations: no row, a row that never comes down, no wake,
  no path check and no grace (caught by an activation shorter than the
  grace) each fail a test. Review (Sonnet) found two more: a timer created
  on the caller's runtime during the cascade's synchronous first poll would
  fail if that runtime shut down mid-grace (it is made on the shared
  runtime now); and a major replaced while it loaded either left its row
  over the new one or took the new one's row down (each buffer's row now
  belongs to its latest activation, claimed as it starts; two unit tests
  and two mutations). Review also showed plugin views are not covered:
  LP.3.
- **LP.3 ⛔ deferred:** wanted, not built. A plugin mode's `on_activate` is
  the host's and returns at once, so the guest's fill is invisible to the
  cascade; the guest needs a way to say "loading" and "done" (a WIT
  addition, so it ships with a plugin-API release). Blame is a minor on a
  file buffer, and the agent log and plugin trace seed from their own
  tasks: each needs the same signal from its owner. Comes back when a slow
  plugin view or blame is reported, or with the next plugin-API batch.
