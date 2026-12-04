# Slice plan — org: capture into a node, and vocabularies

Design: [`org-roam.md`](../../architecture/org-roam.md) §6.4–6.5 and
[`org-properties.md`](../../architecture/org-properties.md).

Status icons: ✅ done · 🚧 in progress · 📝 planned · ⛔ deferred (not yet) · ❌ dropped (not at all).

These came out of porting a typed-note system (concept / framework / source
notes, graded evidence, a status ladder, domain tags) from emacs org-roam.
The slices are general org features; the note system itself stays the user's
config.

| Slice | Description | Status |
|---|---|---|
| PK.1 | Roam `kind = "node"` target: capture into the node at point, found again by `:ID:` when filed **(plugin)** | ✅ org `106e82f` (branch `pkos`) |
| PK.2 | `:org-roam-capture [key]`, template first; `C-c n c` and `C-c n b` **(plugin)** | ✅ org `4cb6445` (branch `pkos`) |
| PK.3 | `:org-set-property` / `:org-set-tags` above the first heading: the file drawer and `#+filetags:` **(plugin)** | ✅ org `b2e9b95` (branch `pkos`) |
| PK.4 | Allowed values: `_ALL` from entry, ancestors, file and `org.global-properties`; the value picker; `:org-property-next-allowed-value` / `-previous-` **(plugin)** | ✅ org `0a1f93c` (branch `pkos`) |
| PK.4b | `org.property-value-notes`, shown beside values in the picker **(plugin)** | ✅ org `37ea420` (branch `pkos`) |
| PK.5a | Prompt completion: `Effect::OpenPrompt.completion`, `<Tab>` / `<S-Tab>` in `prompt-line-mode`, the `(n/m)` count on the prompt row ([`rich-minibuffer.md`](../../architecture/rich-minibuffer.md) §6.1) **(host)** | ✅ `320e9bc4` (branch `prompt-completion`) |
| PK.5w | Plugin API 0.8.0: `open-prompt-payload.completion` — breaking, every plugin rebuilds and re-pins **(WIT)** | ✅ `b39a3bfe` (branch `prompt-completion`); publish pending |
| PK.5 | `org.tag-alist` / `#+TAGS:`: completion in the tags prompt **(plugin)** | ✅ org `ee542a2` (branch `pkos`; builds through a temporary patch until 0.8.0 is published) |
| PK.5b | Single-key tag selection with exclusive `{ }` groups | ⛔ needs a toggling transient; revisit after PK.5 |
| PK.6 | The user's `init.rs` commands over these (`C-c n C/M/s/e/g`) **(config, not committed here)** | 📝 |

**Order.** PK.1 and PK.2 are one surface and land first. PK.3 is what makes
PK.4 and PK.5 reach a roam note's metadata at all, so it precedes them. PK.5
needs a prompt that completes, which the host did not have: PK.5a adds it
natively and PK.5w carries it over WIT, so org builds against a lattice
carrying both (a temporary `[patch.crates-io]` until 0.8.0 is published).
PK.6 waits for an org release carrying PK.1–PK.5.

**Not here, from the same gap list:** a spaced-repetition review (org-fc) —
declined; the `:UPDATED:` stamp on save, forward links, full-text search over
the roam directory, and a timestamped journal capture — not scheduled.
