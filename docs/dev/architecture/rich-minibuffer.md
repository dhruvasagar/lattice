# Rich minibuffer

> **✅ Shipped (2026-07-24, MB.1–MB.5).** The `:` command line and `/`·`?`
> search line are **buffer-backed, readline-grade editing surfaces** with
> two independent history rings, `<C-x><C-e>` expand, live decorations, and
> fuzzy pickers. See the
> [slice plan](../operations/slice-plans/archive/rich-minibuffer.md) for the
> delivered slice catalogue.
>
> **✅ Also shipped: a generic third family member.** Rather than
> `git-commit-line`/`repl-input` as separate purpose-built kinds, a
> single generic `prompt-line-mode` (`Effect::OpenPrompt`) now exists —
> "ask for one line of text, then fire a named action with it," no
> history/completion. Magit's branch-create wizard is its first
> consumer. See §6. `git-commit-line`/`repl-input` themselves are still
> unbuilt — magit-commit-mode still opens a full multi-region buffer,
> not this prompt.

Authoritative design for Lattice's **rich minibuffer**: the `:` command
line and `/`·`?` search line are **readline-grade editing surfaces**
backed by real buffers, and `<C-x><C-e>` **expands** the prompt into a
full editing mini-buffer (the bash/zsh `edit-and-execute-command`
affordance) with the complete vim grammar. Command and search history
are walkable in-line and browsable through fuzzy **pickers**. This
builds out `design.md` §5.9.10.

The guiding principle stays the project's own — **everything is a
buffer** — but applied with progressive disclosure:

- The **`:` line** is a one-line buffer edited **readline-style** (insert
  only, faithful vim-insert / emacs / readline chords). No modal editing:
  most commands are short and want a fast, familiar prompt.
- **`<C-x><C-e>`** opens the command as a **full editing mini-buffer** —
  a regular buffer with the whole vim grammar and rich tooling — for the
  rare complex command. On quit, the edited text returns to the `:` line
  to execute. Exactly bash/zsh's "open the command in `$EDITOR`."

Companion to `design.md` (§5.2 modal engine, §5.9.10 minibuffer, §5.12
options), `mode-architecture.md` (mode-owned surfaces), `picker.md` (the
history picker), and `config` (the expand-layout option). Sequencing:
`../operations/slice-plans/archive/rich-minibuffer.md`.

## 1. The problem with the status quo

`Editor.command_line: String` is a dumb accumulator — append on keypress,
backspace on `<BS>`, submit on `<CR>`. **No cursor movement, no mid-line
editing, no registers.** You cannot fix a typo three words back without
deleting everything after it. History exists (`command_history: Vec<String>`,
`<Up>`/`<Down>`) but there is no picker, and no way to lay a long command
out and edit it comfortably.

The readline insert-mode chords (`<C-a>`/`<C-e>`/`<C-b>`/`<C-f>`/`<C-w>`/
`<C-u>`/`<C-k>`) already exist as **universal insert-mode grammar** in
`keymap_insert.rs`. The `:` line never sees them because it is a `String`
with a hand-rolled input path (`translate_command`), not a buffer flowing
through the normal insert dispatcher. That is the whole bug.

## 2. Tier 1 — the readline `:` line (a buffer, insert-only)

The command line becomes a **one-line synthetic `Document`**
(`*command-line*`, unlisted, `NoFile`) with major mode
**`command-line-mode`**, created through the mode-owned creation seam
(`ModeActivator::ensure_named_document`, `mode-architecture.md` §5.4) when
`:` is pressed, and focused while active.

**Why a buffer and not a `String`+cursor:** so the `:` line **reuses the
universal insert-mode readline grammar** rather than re-implementing it.
`<C-w>`/`<C-u>`/`<C-a>`/`<C-e>`/`<C-b>`/`<C-f>`/cursor-keys are the *same*
chords that edit any Insert-mode buffer — per the directive that readline
editing is universal grammar, not a minibuffer-only keymap. Completion (it
already exists on the cmdline) and a compact live error hint come along as
ordinary buffer decorations.

**`command-line-mode` constrains it to insert-only** — there is no
Normal-mode entry in the `:` line. The mode owns the small surface a
command line adds over a plain buffer (mode-ownership, `mode-architecture.md`
§5.3):

- **readline editing** — inherited (universal insert grammar); the mode
  adds nothing here.
- **`<CR>`** — **submit**: read the buffer text → the existing `:`-parser
  front-end → `CommandInvocation` → push onto `command_history` → close →
  restore the prior buffer → dispatch.
- **`<Esc>`** and **`<C-c>`** — **cancel**: abort, restore prior buffer,
  no history push. (`<Esc>` cancels cleanly *because* there is no
  Normal-mode to fall into — the collision that a full-modal `:` line
  would create simply does not arise.)
- **history walk** — `<C-p>`/`<C-n>` (and `<Up>`/`<Down>`) seed the buffer
  from `command_history`, preserving in-progress text as
  `command_history_pending` (exists today); prefix-filtered walk (type
  `:e ` then `<C-p>` → only `:e …`) is a polish.
- **`<C-x><C-e>`** — **expand** into the tier-2 mini-buffer (§3).

`ModalState::Command` becomes the "command-line buffer is focused" flag
rather than a bespoke typing mode; keys route through the normal Insert
dispatcher. The `command_line: String` field and `translate_command`
retire.

## 3. Tier 2 — `<C-x><C-e>` expand the command line *in place*

Tier 2 is **not a separate buffer or a new pane** — it is the **same
`*command-line*` surface expanding in place**. Only in
`command-line-mode`, **`<C-x><C-e>`** grows the one-row command line
**upward, pushing the mode-line (and the buffer content) above it**,
into a full-width multi-row **mini-buffer band** at the bottom of the
frame, and **enables full modal editing** on it. Modelled on bash/zsh's
`edit-and-execute-command`, but the "editor" is the command line itself
grown large:

- **Same buffer, now full-modal.** `<C-x><C-e>` toggles the buffer's
  `expanded` state: the presentation grows (echo row → band) and the
  *complete* vim grammar (Normal / Insert / Visual, motions, operators,
  `.`-repeat, registers, undo, multi-line) turns on. There is **one
  command being edited** the whole time — tier 1 and tier 2 are two
  sizes of one surface, not two buffers with copy-back.
- **Dedicated expanded mode.** Expanding activates
  **`command-line-expand-mode`** as the buffer's major (collapsing
  reactivates `command-line-mode`). The two modes have independent
  `ModeId`s so their option overrides (`Number = false`, `SignColumn =
  No`, `Wrap = false`, `CursorLine = false`) are correctly scoped per
  activation. The mode owns its own keymap surface (same Insert-layer
  chords as tier 1 plus Normal-layer `<C-x><C-e>` for collapse).
- **`:` is a no-op inside the mini-buffer.** Because you are *already in*
  the command line, the `:` "enter-command-line" chord does nothing
  here (it must not open a nested command line). In tier 1 (insert-only)
  this is automatic — `:` just inserts a literal colon while typing a
  command; in tier 2's Normal mode it is an **explicit no-op guard** the
  mode contributes. This is the one place the command line behaves
  *unlike* an ordinary buffer, and it is deliberate.
- **Rich tooling:** `command-line` grammar **syntax highlighting**, live
  **error highlighting** (unknown command / bad args, from the same
  parser that runs on submit), **parameter hints** (from `ArgSpec`
  metadata), and **completion** (the same completion source as the
  one-row line). §5.
- **Collapse returns to the one-row line for review, not auto-execute.**
  `<C-x><C-e>` again (or a mode chord) collapses the band back to the
  one-row readline `:` line with the edited text; the user presses
  `<CR>` to execute. `<C-c>` cancels (discards the expanded edits, keeps
  the pre-expand text). *(Bash executes on save-quit; we deliberately
  collapse-for-review — one execution point, `<CR>` in the `:` line.)*

## 4. History — walk + fuzzy picker

The history model is two independent rings, one per prompt kind:

- **`command_history`** — every `:` submit pushes here (oldest-first,
  dedup on consecutive identical, cap 100). Walked by `<C-p>`/`<C-n>` /
  `<Up>`/`<Down>` in the `:` line; browsed via `q:` / `:history` /
  `:history commands` / `:picker history`.
- **`search_history`** — every `/` / `?` submit pushes here (same dedup
  and cap). Walked by the same chords in the search line; browsed via
  `q/` / `q?` / `:history searches` / `:picker search-history`.

Two surfaces per ring:

- **Walk** (tier 1) — `<C-p>`/`<C-n>` + `<Up>`/`<Down>`, seeding the
  prompt line from history, pending text preserved. The first `<C-p>`
  saves the in-progress text; `<C-n>` walks back to it at the bottom of
  the ring.
- **Picker** — **`q:`**, **`q/`**, **`q?`** (Normal-mode chords, vim
  muscle memory) and the **`:history [commands|searches]`** ex-command
  open a **fuzzy picker** over the corresponding ring (newest-first,
  trait-driven via `CommandHistorySource` / `SearchHistorySource` in
  `lattice-picker`). The modern replacement for vim's command-line
  *window*: fuzzy-filter past entries instead of scrolling a scratch
  buffer. **Accept loads the picked entry into the editable prompt
  line — it does NOT execute** — so you tweak (or `<C-x><C-e>` expand)
  and `<CR>`.

The `q:` / `q/` / `q?` chords are exact-path bindings in the Normal
keymap, registered as literal `[q, ':']`, `[q, '/']`, `[q, '?']` so
they win over the `[q, <reg>]` macro wildcard. `:`, `/`, `?` are not
valid macro registers, so nothing is stolen from `qa`–`qz` recording.

`:history` accepts an optional kind argument for consistency with
`:picker` surface (`:picker buffers`, `:picker files`, etc.):

| Form | Source id | Picker |
|---|---|---|
| `:history` (no arg) | `history` | command-line |
| `:history commands` | `history` | command-line (explicit) |
| `:history searches` | `search-history` | search-line |
| `q:` | `history` | command-line |
| `q/` | `search-history` | search-line (forward direction) |
| `q?` | `search-history` | search-line (backward direction) |

## 5. Tooling / decorations

Because both tiers are buffers, decoration and highlighting runs off
the render thread (paramount #1) — the renderer reads published state.
Shipped status:

| Affordance | `:` line (tier 1) | Expanded band (tier 2) |
|---|---|---|
| Completion popup | ✅ `<Tab>` / `<S-Tab>` | ✅ same source (via `command-line-mode` keymap) |
| Live error indicator | ✅ trailing echo row text | 📝 (only echo row today) |
| Parameter hints (`ArgSpec`) | ✅ dim trailing text | 📝 (only echo row today) |
| Syntax highlighting | ✅ full `command-line` grammar | ✅ first line (via `cmdline_decorations`) |
| Registers / undo / Visual | — (insert-only) | ✅ full modal grammar |
| `:s///` substitution preview | ✅ live on target buffer | 📝 (only tier 1 today) |
| `/`·`?` incsearch | ✅ live `all_matches` on doc | ✅ same search engine |
| Incsearch cursor jump | ❌ (submit-only) | ❌ (submit-only) |

Tier 1 decorations are produced by `refresh_command_line_decorations()`
on the actor thread (tokenize the first line into typed spans). The
expanded band applies the same first-line spans via the published
`cmdline_decorations`. Full per-line decorations for multi-line
expanded commands are deferred.

Completions in the expanded band work via the same `command-line-mode`
Command-layer keymap that drives tier 1 — `<Tab>` triggers
`action:command-line-complete` which opens the completion popup. No
special casing; the expanded buffer has `command-line-mode` as its
major, so the keymap layer is active.

**`<Tab>` always makes progress.** Slot-aware, in order: expand a unique
prefix, insert the longest common prefix of ≥2 candidates, cycle an open
popup — and, when the command name under the cursor is *already complete*,
step right into its first argument slot (append the separating space and
open that arg's popup). Without that last rule, `auto_insert_single`
rewrites the identical text and returns, so `:describe-mode<Tab>` sits
frozen forever and the `gen:modes` candidates one slot to the right are
unreachable by `<Tab>` alone — reported as "`:describe-mode` has no
completions". The step-right is gated on the first arg advertising a
*registered* completion source, so arg-less commands (`:list-modes`),
chord args captured by the submit path (`:describe-key`), and delimiter
forms (`:s/…/…/`) never grow a stray trailing space.

The `/`·`?` search line also has live match highlighting:
`preview_search()` runs against the target document (via
`minibuffer_focus.prior_buffer_id`) on every edit; both renderers paint
`all_matches` overlays when `search_line_active` is true, regardless
of the pane's active/inactive status.

## 6. Unification (✅ shipped)

The substrate is prompt-agnostic. `/` `?` search (`search-line-mode`),
future `git-commit-line`, `repl-input`, and interactive `input()` prompts
become the same one-line-buffer + mode pattern, each with its own tier-2
expand and history ring.

Search-line unification (MB.5, shipped 2026-07-24):
- `/` `?` migrate to `*search-line*` buffer with `search-line-mode`
  major mode (insert-only readline, same shape as `command-line-mode`).
- `search_history` ring + `<C-p>`/`<C-n>` walk + `q/`/`q?` picker.
- `<C-x><C-e>` expand shares `MinibufferFocus.expanded` with `:` line.
- `preview_search()` reads pattern from buffer, runs against the target
  document (via `minibuffer_focus.prior_buffer_id`).
- The parallel search `String` is deleted; the input path is unified.

**Generic prompt unification (`prompt-line-mode`, shipped alongside the
magit branch-create wizard):** rather than building purpose-specific
kinds one at a time as predicted above (`git-commit-line`, `repl-input`),
the third member of the family generalizes the pattern once instead —
`prompt-line-mode` (`crates/lattice-host/src/prompt_line_mode.rs`) is a
single mode any caller can reuse for "ask for one line of text, then do
something with it," backed by `Effect::OpenPrompt { prompt, initial,
on_submit_action, buffer_name }`:

- Same one-line-buffer + `ModeContext::ensure_named_document` +
  `focus_editing_buffer`/`restore_editing_buffer` shape as
  `command-line-mode`/`search-line-mode`; new `ModalState::Prompt`.
  `<CR>` → `action:prompt-line-submit`, `<Esc>`/`<C-c>` →
  `action:prompt-line-cancel`, `<Tab>`/`<S-Tab>` → completion over a list
  the caller supplies (below) — no history ring and no purpose-specific
  logic (unlike tier 1's `:`/`/`, which own those).
- **Closure-free by design, matching `Effect::Confirm`'s convention**:
  `on_submit_action` names a registered `action:*` handler (resolved via
  `CommandRegistryHandle::id_by_name` + `ActionHandlerRegistry::lookup`),
  fired with the typed text available as the new
  `ActionContext::prompt_value: Option<&str>` field. No closure crosses
  from the caller into `Effect`/`Action`/`AppEffect` — those stay plain,
  serializable-shaped enums, same reasoning as `Effect::OpenTransient`'s
  name-only `source` field (`picker.md` §4bis.4).
- **Context passing via buffer name, not a new field**: a caller that
  needs the handler to know more than "the typed text" (e.g. magit's
  branch-create wizard needs the picked base branch, decided in an
  earlier step) passes `buffer_name` — the handler reads it back via
  `ctx.services.get::<BufferStoreHandle>()?.name_for(ctx.buffer_id)`,
  the exact trick magit's blame/rebase/revision modes already use to
  encode their target in a buffer's synthetic name. `ctx.buffer_id`/
  `ctx.cursor` inside the fired handler are the PROMPT buffer's own
  (captured before focus restores), not whatever was active before the
  prompt opened — a deliberate choice, not an oversight; see
  `Editor::do_prompt_line_submit`'s doc comment.
- Dispatched through the same native `AppEffect`→`Action`→
  `Editor::do_*` path as `command-line-submit`/`search-line-submit`
  (NOT `ActionHandlerRegistry`, which is how MAGIT's own per-buffer
  actions register — `prompt-line-mode` lives in `lattice-host` and
  needs full `&mut Editor` access no `ActionHandlerRegistry` closure
  gets).
- `PickerAcceptOutcome::OpenPrompt` (`picker.md` §4.4) is the
  picker-accept peer of the same mechanism, letting a picker source
  chain "pick an item, then prompt for a value" — magit's
  `BranchPickBaseSource` (`magit.md` §12.9) is the first consumer:
  pick a base branch via a real picker, then this prompt asks for the
  new branch's name.
- `Effect::OpenPrompt` crosses WIT as `effect::open-prompt`, so a plugin
  opens a prompt as a native caller does, and a plugin action can be its
  `on_submit_action` (the typed text arrives as the first argument, the
  smuggled `buffer_name` as the second). The completion list (§6.1) crosses
  as `open-prompt-payload.completion`. The key effects —
  `AppEffect::PromptLineSubmit` / `PromptLineCancel` / `PromptLineComplete`
  / `PromptLineCompletePrev` — stay host-internal, the carve-out every
  `*Line*` `AppEffect` gets in `lattice-plugin-host/src/boundary_app_effect.rs`:
  a plugin opens prompts, it does not drive their keys.

### 6.1 Prompt completion

`Effect::OpenPrompt { …, completion: Option<PromptCompletion> }` carries
the words `<Tab>` completes from: `values`, and `separators` — the
characters that end one word and start the next, so a prompt that takes
several (`:work:health:`) completes the word at the cursor, not the line.
Empty separators make the whole text before the cursor the word.

- **A list on the prompt, not a named source.** The words belong to the
  moment the prompt opens: a file's `#+TAGS:` vocabulary, the tags the
  buffer already uses, an entry's properties. A source registered once
  per load (`grammar.register-completion-values`, which serves the `:`
  line's arguments) cannot follow that, and a named source called on each
  `<Tab>` would put a guest call on the key. The list crosses once, with
  the prompt, and the host matches it natively through the same
  `CompletionPipeline::for_values` the `:` line uses for published value
  lists — so `<Tab>` and every narrowing keystroke stay in the host.
- **The `:` line's keys and display, not new ones.** The candidates live
  in the editor's one `completion_state`, which both renderers already
  draw for the `:` line whatever line is open; the prompt row adds only
  the `(n/m)` count, from the shared `cmdline_row::trailing_hints`.
  `<Tab>` inserts a single match outright (`completion.auto_insert_single`)
  or extends the word to what the candidates share; `<Tab>` / `<S-Tab>`
  move the selection; `<CR>` takes it and a second `<CR>` submits; `<Esc>`
  restores the typed text and cursor, and a second `<Esc>` cancels.
  Muscle memory from the `:` line carries over unchanged.
- **The shared part is taken over the candidates that start with the
  word.** Matching is fuzzy, so `the-end` matches `he`; it is shown, but
  it must not drag the extension of `he` → `heal` back to nothing. Every
  word a prompt completes is from a closed list, which is the same
  argument that made the `:` line take command names' shared part over
  the prefix pool.
- **The cursor can be anywhere.** Unlike the `:` line, which completes at
  its end, a prompt completes the word ending at the cursor and leaves the
  text after it in place; the candidates record the cursor at open so
  `<Esc>` puts it back. Narrowing is driven from `apply_edit_blocking`,
  the one chokepoint every prompt edit passes, at the edit's end
  position — the caller moves the cursor only after the edit returns.
- **A prompt without a list ignores `<Tab>`**, rather than inserting a
  literal tab into a one-line answer.

Rejected: **a WIT completion-source call per `<Tab>`.** It would let a list
change while the prompt is open, which no caller needs, at the cost of a
guest call on a key and a second source registry. **Matching in the
guest** was rejected for the same reason the picker does not: a WASM
crossing per narrowing keystroke (paramount #1).

## 7. Paramount-goal alignment

- **#1 Performance.** Both tiers are the already-benched buffer hot path;
  opening `:` is a focus swap, tier-2 is a split with a one/few-line
  buffer. Decorations/highlighting run off-thread. The `:` line stays on
  the keystroke→glyph path — the ratchet must not move.
- **#2 Extensibility.** New prompt kinds are a new mode on the same
  substrate — zero host change; plugins get rich prompts for free.
- **#3 Vim modal / grammar-is-the-API.** Tier 1 reuses universal insert
  grammar; tier 2 runs the *whole* grammar. The `:` parser is a front-end
  reading a buffer — the deepest form of "the vim grammar is the public
  command API."
- **#4 Async.** Decoration/highlight production is event-driven + off the
  actor thread.

## 8. Rejected alternatives

- **`String` + cursor + readline ops on the `:` line.** Rejected
  (heuristic #1 + the universal-grammar directive): re-implements the
  readline chords as cmdline-exclusive code, never gets completion /
  decorations / registers, and would be replaced by the buffer substrate.
- **Full modal editing *in* the one-row `:` line.** Rejected: collides
  with vim's `<Esc>`-cancels-`:` muscle memory and taxes the common
  (short) command with modal complexity. The two-tier model gives full
  modal where it belongs — the opt-in `<C-x><C-e>` *expanded* line.
- **Tier 2 as a separate split pane / new buffer.** Rejected: it is the
  **same** command-line surface grown in place (pushing the mode-line
  up), not a distinct buffer/pane you navigate to — so there is no
  copy-back, and the `:`-no-op / command-line semantics hold across both
  sizes. A separate pane would be "just another buffer" and would
  wrongly let `:` open a nested command line.
- **Execute-on-quit for `<C-x><C-e>` (bash-faithful).** Rejected in favour
  of return-to-`:`-line-for-review — one execution point (`<CR>`), and a
  final look before running a command you just heavily edited.
- **Vim's command-line *window*.** Superseded by the fuzzy picker (§4):
  same "edit a past command as text" power, fuzzy-filterable, consistent
  with every other Lattice list surface — and `<C-x><C-e>` already
  provides the full-buffer edit.

## 9. The expand size option

The expansion is **in place** by default — the command line grows into a
full-width bottom band, pushing the mode-line up (§3). A typed option
(§5.12), e.g. `command-line.expand-height`, controls how tall it grows
(`half` the frame default, or a fixed row count, or `full`). A `popup`
alternative (centered floating band) may be offered later, but the
default is the in-place upward expansion — *not* a separate split/pane
the user navigates to. Typed + `:set`/`:customize`-able like every
option; the mode reads it when expanding.

## 10. Impact surface (delivered)

- **Modes** (`lattice-host`): `command-line-mode` (`*command-line*` buffer,
  `command_line_mode.rs`), `command-line-expand-mode` (same buffer, tier-2
  expanded band, `command_line_expand_mode.rs`), and `search-line-mode`
  (`*search-line*` buffer, `search_line_mode.rs`). Tier 1 modes bind submit /
  cancel / history walk / expand in their OWN binding context —
  `BindingMode::Command` for the `:` line and its expanded band,
  `BindingMode::Search` for `/`·`?`, `BindingMode::Prompt` for the generic
  prompt — not in Insert.

  **They used to bind in Insert, and that was a bug.** `ModalState::Command`
  routed through `dispatch_insert`, which resolved against
  `BindingMode::Insert`, so a minibuffer borrowed the Insert table wholesale —
  and with it every globally-active minor's Insert bindings. auto-pair
  (`ActivationPolicy::Global`) binds `<BS>`, so on the `:` line its handler
  shadowed the builtin backspace and **backspace did nothing while typing a
  command**, in both renderers, for as long as the minibuffer has been a
  buffer. It cut the other way too: `BindingMode::Command` existed,
  `:describe-key` reported `c_` bindings against it, and the WIT layer mapped
  a plugin's `Command` binding onto it — and none of them could fire, because
  the live path asked the Insert table. The builtin readline set (`<BS>`,
  `<C-w>`, `<C-u>`, `<C-a>`/`<C-e>`/`<C-k>`, arrows, `<Home>`/`<End>`) is
  registered into each surface's table by `register_insert_bindings`, and
  `a_minibuffer_is_not_an_insert_buffer.rs` asserts every one resolves on every
  surface — miss one in a migration and that key dies there, which is the same
  failure with a different victim. Tier 2 (`command-line-expand-mode`) is full-modal (Normal / Insert
  / Visual) with its own `ModeId` for isolated option overrides — the
  buffer's major mode switches on expand/collapse via `activate_major_by_id`,
  scoping `Number=false`, `SignColumn=No`, etc. to the band only.
  The `MinibufferFocus` struct (shared by all prompts) stashes the prior
  editing buffer + cursor + modal; `Editor::open_command_line` /
  `open_search_line` create/focus the synthetic buffer through
  `ensure_named_synthetic_document`.
- **Modal / input** (`input.rs`): `ModalState::Command` and
  `ModalState::Search` both route through `dispatch_insert`. The old
  `translate_command` / `translate_search` / `command_line: String` /
  pattern-on-`SearchLine` are retired.
- **Render** (`lattice-ui-tui`, `lattice-ui-gpui`): echo-area row draws the
  tier-1 buffer's line + cursor with syntax-highlighted spans from
  `cmdline_decorations`. Expanded band draws `cmdline_full_text` as a
  multi-row `Paragraph` with the first line decorated. Both renderers gate
  active-pane rendering on `search_line_active` (same as
  `command_line_active` since MB.1) so the document stays visible during `/`
  typing. Incsearch overlays (`all_matches`) paint when `search_line_active`
  is true regardless of pane active/inactive status.
  `command-line.expand-height` sizes the band (`half` / `full` / fixed rows).
- **History** (`lattice-picker`): two picker sources —
  `CommandHistorySource` (`history`), `SearchHistorySource`
  (`search-history`). `PickerAcceptOutcome::LoadCommandLine` /
  `LoadSearchLine` → host `open_command_line` / `open_search_line +
  set_search_line_text`. `:history [commands|searches]` ex-command with
  optional kind arg. `q:` / `q/` / `q?` Normal-mode chords.
- **Completion**: `gen:history-kinds` generator wired for `:history <Tab>`
  (`[commands, searches]`).
