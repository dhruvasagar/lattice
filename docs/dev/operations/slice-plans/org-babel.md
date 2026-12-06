# Slice plan — org babel

Design: [`org-babel.md`](../../architecture/org-babel.md). Read it first; this
plan argues from it and does not repeat it.

Status icons: ✅ done · 🚧 in progress · 📝 planned · ⛔ deferred (not yet) · ❌ dropped (not at all).

Two repositories. **(lattice)** slices land in this tree and ship in a lattice
release before any **(plugin)** slice may use them. **(plugin)** slices land in
[`lattice-org-plugin`](https://github.com/dhruvasagar/lattice-org-plugin), all
of them inside `org-babel-mode` (design §0).

| Slice                     | Description                                                                | Status |
|---------------------------|----------------------------------------------------------------------------|--------|
| **Phase 1 — execute**     |                                                                            |        |
| OB.1                      | Option-bound grants may read a list **(lattice)**                          | ✅     |
| OB.2                      | `proc:spawn:{option:field}` — the option-bound process grant **(lattice)** | ✅     |
| OB.3                      | `post-effects` — effects from the events seam **(lattice)**                | ✅     |
| OB.3a                     | Security follow-ups to OB.2/OB.3 — **blocks OB.R1** **(lattice)**          | ✅     |
| OB.3b                     | Per-mode switch `mode_gates` for `org.babel.enabled` **(lattice)**         | ✅     |
| OB.3c                     | `buffer-text`, gated on the plugin's own modes **(lattice)**               | ✅     |
| OB.R1                     | lattice release carrying OB.1–OB.3c, OB.9, OB.14 **(lattice)**             | 🚧     |
| OB.4                      | `org-babel-mode`: the mode, its layer, its options **(plugin)**            | ✅     |
| OB.5                      | Src blocks and header arguments, parsed and merged **(plugin)**            | ✅     |
| OB.6                      | `C-c C-c` runs a block; output lands in `#+RESULTS:` **(plugin)**          | ✅     |
| OB.7                      | Confirm, cancel, execute-buffer / -subtree, remove-result **(plugin)**     | ✅     |
| OB.8                      | `:results` — insertion, format, `value` wrappers, `:dir` **(plugin)**      | ✅     |
| **Phase 2 — tangle**      |                                                                            |        |
| OB.9                      | `write-to-file` gains a `whole` anchor **(lattice)**                       | ✅     |
| OB.10                     | `:tangle` **(plugin)**                                                     | ✅     |
| **Phase 3 — cross-block** |                                                                            |        |
| OB.11                     | `:var` — literals, named results, named tables **(plugin)**                | ✅     |
| OB.12                     | Dependency chains — a missing result is run first **(plugin)**             | ✅     |
| OB.13                     | noweb **(plugin)**                                                         | ✅     |
| **Phase 4 — sessions**    |                                                                            |        |
| OB.14                     | `spawn-interactive` + job stdin **(lattice)**                              | ✅     |
| OB.15                     | `:session` **(plugin)**                                                    | ✅     |
| **Phase 5 — off the keystroke** |                                                                      |        |
| OB.16                     | One parse per plan **(plugin)**                                            | ✅     |
| OB.17                     | Runs are planned on the events seam **(plugin)**                           | ✅     |
| OB.18                     | Tangles are planned on the events seam **(plugin)**                        | ✅     |
| OB.19                     | Export plans its blocks by the bench, not by a guess **(plugin)**          | ✅     |
| OB.20                     | A plan too big for one call is stepped **(plugin)**                        | ✅     |
| OB.21                     | `PluginBudget::grammar`'s stale strike-count comment **(lattice)**         | ✅     |
| OB.22                     | A result is written, and a sign placed, without reading every block **(plugin)** | ✅ |

## Where this stands (2026-11-23)

**Every build slice is ✅: OB.1–OB.15, in both repositories**, on branch
`org-babel-phase-1` in each, unpushed. What is left is **OB.R1**, the
release, which is Dhruva's: it needs `main`, a push and crates.io
credentials. Before it, the gates listed below are owed, plus the
whole-crate suites for the crates touched since: `lattice-host`
(`write_to_file_effect`), `lattice-plugin-sdk` and
`lattice-plugin-sdk-derive` (a derive fix OB.15 surfaced, `83d6c2fc`), and
the org plugin's own integration suite (its `org_babel` file, 74 tests,
passes). A whole-branch review of both branches is owed too.

*The rest of this section is as it stood on 2026-11-22, when Phase 1's
lattice half had just landed.*

**Phase 1's lattice half is done: OB.1–OB.3 ✅, on branch `org-babel-phase-1`**
(not yet merged to `main`, not pushed when this was written):

| Commit | Slice |
|---|---|
| `7601db92` | design fragment + this plan |
| `00fd3690` | OB.1 — list-valued option-bound grants |
| `f21e2d5a` | OB.2 — `proc:spawn:{option:field}` |
| `1cd970e5` | OB.3 — `post-effects` |

**Verified per slice:** the slice's own tests, `cargo clippy --lib --bins`
(zero production warnings), rustdoc + doc coverage, and the site build — the
commands and counts are in each slice's *As built* block below.
**Not yet run, and owed before merging:**

1. The whole-crate suites for the crates touched — `lattice-config`,
   `lattice-plugin-host`, `lattice-plugin-loader`, `lattice-wit`,
   `lattice-plugin-api`, `lattice-grammar`, `lattice-ai` (OB.3a.2) — and
   `lattice-host` (targeted runs only). OB.3a.2 changed what every plugin may
   invoke, so these suites matter more than usual: a harness that wires no
   command registry now refuses every command its guest names. One
   crate at a time, throttled (`CARGO_BUILD_JOBS=3 nice`), when the machine is
   free.
2. A fresh whole-branch code review of `7601db92..HEAD`, with the Review
   focus list above and the decision log below as its brief.

**OB.3a ✅** (2026-11-22, `OB.3a.1` + `OB.3a.2`): the three review findings
plus a fourth, critical one it turned up — any plugin could run any ex
command, `shell-command` included. **Next: OB.R1** (the release — see its
section for what it must bump; the whole-crate gates below are owed first),
then the plugin slices from OB.4 in `lattice-org-plugin`.

**Toolchain note:** `scripts/docs-check.sh` runs rustdoc on `stable`; on the
machine this was built on that was rustc 1.93, which some dependencies refuse.
Run it with `DOCS_CHECK_TOOLCHAIN=1.94.0` (the pinned toolchain) until `stable`
is updated — the failure is environmental, not the branch's.

## Decision log

Every call made while building, beyond what the design states, with what it
costs if it turns out wrong. Design-level decisions are also in
[`org-babel.md`](../../architecture/org-babel.md); this is the complete list.

| Slice | Decision | Why | Cost if wrong |
|---|---|---|---|
| OB.1 | Each entry of a list grant is its own `OptionBoundGrant` (same `option`), not a `Vec` on one | No consumer type changes; `:plugins`, refusals and the loader read it as before | `:plugins` shows one line per directory |
| OB.1 | `announce_moved_grants` compares per option over all entries (`moved_grant_options`) | Pairing entries one-for-one missed a list that GAINED an entry, so the plugin never reloaded onto it | none |
| OB.1 | The grant reads the option as a `ConfigValue`, and a held value whole (`ConfigRegistry::held_config_value`) | A list flattened to text loses its entries | none |
| OB.2 | Syntax `proc:spawn:{option:field}` / `{option}`, not `{option.field}` | Option names contain dots | a manifest string to change before org ships |
| OB.2 | No `\|default` on a process grant | Nothing runs until the user configures it | none |
| OB.2 | Commands compared as written, no `PATH` resolution | `sh` must not silently permit `/bin/sh` or another `sh` | a user writing `/usr/bin/python3` in config must request exactly that |
| OB.2 | **A process grant follows only user-authored values** (`Authorship::UserOnly`): an option still at the default the plugin registered grants nothing | Security review: a plugin defaulting its list to `sh` would grant itself a shell | a user who sets the option to exactly the plugin's default is ignored (no provenance on option values) |
| OB.2 | **Remembered values carry whether the user wrote them** (`GrantGuard::remembered: (ConfigValue, bool)`) | Security review: a directory grant on the same option remembered the default and laundered it into the process grant after a reload | none |
| OB.2 | `register-server` still needs unbound `proc:spawn` | An option-bound grant was not given to register language servers | none |
| OB.2 | `:plugins` shows the template (`proc:spawn:{org.babel.languages:command}`), not the resolved commands | Smallest change; the option is what the user edits | the user sees the option, not the list |
| OB.2 | The grammar-seam spawn is covered by the shared `process_host::prepare` check, not a grammar fixture; cancel-on-reload by the existing `PluginState`-owned job teardown | Both seams reach the same check; teardown is already tested | a seam-specific regression shows only in `prepare`'s tests |
| OB.3 | A refused posted effect becomes the usual warning and the call answers `ok`; `err` only when no sink is wired | Same as a returned effect; the plan's "err names the first refused" would have made posting differ from returning | a guest cannot branch on a refusal — the user sees it instead |
| OB.3 | The sink is wired in `lattice-plugin-loader::install` from `boot.inbound`; no `LoaderServices` field; `lattice-host` untouched | The loader already owns plugin seam wiring; `WiredSeams.effect_sink` is the boot pin | none |
| OB.3 | "Without a keypress" proven by composition, not a new full-editor plugin test | Each link already had a test: the post (`post_effects_seam.rs`), the inbound wake (`lattice-mode`), a drained `ApplyEdit` (`off_keystroke_applies_edits.rs`), the wire (boot pin) | a break where the links meet is caught only by the boot pin |
| OB.3 | No WIT package version bump | Additive; the ABI fingerprint already marks built plugins stale | OB.R1 must bump the published crates before org can use it |
| OB.3a | Three security findings recorded, not fixed (phase 1 had been stopped) | See OB.3a | until fixed, a plugin can grant itself programs via a set-option effect |
| OB.3a | Posted path is an allowlist; a refusal ends the batch and names the variant, not the payload | A post is unsolicited; what follows a refused effect may presume it (CD.3c); the payload is the plugin's to fill | a babel need outside the list is refused until widened here |
| OB.3a | Events-seam range space is stamped, not refused | One line, same as the grammar path, keeps `track-range` usable | none |
| OB.3a | **Default-deny command gate** (finding 4), chosen by Dhruva over declared authority and a denylist | Fails closed: a native command that forgets to opt in is refused visibly, not reachable silently | a plugin using another native command breaks until its owner opens it |
| OB.3a | Exact registered names; the host runs a registered name as that command, never re-parsed | A name checked and a line parsed can be different commands (`g/x/d` was `:global`) | a plugin calling a native by alias is refused |
| OB.3a | `llm` opened | Org's workflows need it; its tool calls ask the user unless the user's own `llm.allow` spares them | a user `llm.allow` rule also spares a plugin-prompted chat |
| OB.3a | A picker's `delete-command` checked at registration; an UNREGISTERED name is kept | The host reads it from the registered spec; natives register at boot, so an unknown name can only become a plugin's own | a native command registered after a plugin's picker would be reachable as its delete verb |
| OB.3a | Mode keymap bindings not gated | No args, fired by the user's key — cannot carry a command line | revisit if bindings gain args |
| OB.3a | Picker rows naming a refused command are dropped, not the batch | One bad row must not blank the picker | a plugin author sees only a `warn!` |
| OB.3b | `org.babel.enabled` is a host `mode_gates` entry, chosen by Dhruva | The guest cannot disable its own default mode without racing `org.enabled`'s gate | a manifest key, and `min_lattice` 0.10.3 |
| OB.3c | The finish reads the buffer with a new `buffer-text`, gated on the caller's own active modes, chosen by Dhruva | `source-line` answers only for multibuffer sources, so the plan's finish path could not read an org buffer | a WIT function, an active-modes query service, mode provenance in the plugin host |
| OB.6 | The script write and the spawn run in org's events seam, reached by `emit-event` from `C-c C-c` | WASI fs panics on the grammar seam's sync linker, and the write would be keystroke-path I/O | the run request crosses as one plugin event |
| OB.7 | A confirm's keys ride in ONE argument, one key per line | a confirm's args are cut to the yes-action's arity; a key cannot hold a newline | `org-babel-run-confirmed` has one `blocks` slot |
| OB.7 | `execute-buffer` refuses the whole run on one unconfigured language or running block; a FAILED block does not stop the batch, one that cannot START does | emacs's order of refusal; a later block may depend on an earlier one having started | checked before the confirm |
| OB.7 | `*org-babel*` opens only on `:org-babel-output`; the fallback echo names the command (Dhruva, 2026-11-23) | a background run finishing must not change the layout of the file being typed in — UX outranks emacs's display-buffer convention | `output-append` creates no buffer, which the OB.6 echo had assumed; rejected: a WIT mirror of `display-synthetic-buffer` |
| OB.9 | The breaking `whole` anchor ships in OB.R1, the release already queued, as plugin API 0.6.0 (Dhruva, 2026-11-23) | one release cycle instead of two; org ships execute and tangle together | the recommendation was Phase 3 first and one later 0.6.0 bump with OB.14; 0.5.1's "plugins keep loading" is withdrawn |
| OB.6 | The running marker is a gutter sign, chosen by Dhruva | The decorations seam is gutter-only; virtual text would be a new host mechanism for a status marker | not the `⧗ running` text the design first described |
| OB.3 | "Both linkers" is structural — one bindgen `host-services` interface, one `PluginState` impl | Adding a function to the interface adds it to both | none |

## Global constraints

- **Mode ownership (design §0).** Every plugin slice's code is under
  `src/babel/` in the plugin, registered by `org-babel-mode`. No babel chord in
  org's major layer; no branch in `ctrl_c_ctrl_c`. A lattice slice whose diff
  contains "org" or "babel" outside docs and test fixtures is wrong.
- **Lattice acid test:** zero `Editor::` methods, zero host `Action` variants,
  no `BufferKind`, no `Lang` arm.
- **Byte-compatibility with org-babel** (design §1): `#+RESULTS:` shapes,
  header-argument grammar and property inheritance as emacs writes them.
- **Default-off execution:** `org.babel.languages` defaults to empty;
  `org.babel.confirm` defaults to `true`; `org.babel.enabled` defaults to
  `true`; `org.babel.min-lines-for-block-output` defaults to `10`;
  `org.babel.max-output-lines` defaults to `10000`.
- **Ex-commands** are `org-babel-execute`, `org-babel-execute-buffer`,
  `org-babel-execute-subtree`, `org-babel-tangle`, `org-babel-remove-result`,
  `org-babel-cancel`. Chords: `<C-c><C-c>`, `<C-c><C-v>b`, `<C-c><C-v>s`,
  `<C-c><C-v>t`, `<C-c><C-v>k`.
- **Async results reach the screen without a keypress.** Every test of a
  result asserts it is visible *without dispatching another action*.
- **Production code: zero warnings**, `unwrap`-free, per the precommit gate.
  Each lattice slice runs `scripts/precommit.sh lattice-plugin-host` (plus
  `lattice-wit` where WIT changes); each plugin slice runs the plugin's own CI
  script. Whole-crate gates once per batch, not per slice.
- **Four artefacts per non-trivial slice**: the design (already written —
  update it only if the design changes), tests including failure modes, a
  bench where a hot path is added, graceful errors (log + skip, never panic).
- **Docs land on the site.** User-facing changes update the plugin's
  `doc/org.md` and `:help org-babel`, and lattice's `docs/user/org.md`.

## Review focus

Input classes the design implies but no happy-path test would hit. Each has a
test in the slice that owns it.

1. **Output that looks like org.** A line of program output beginning with
   `*` or `#+` would become a headline or a keyword. Verbatim results prefix
   `: `; inside `#+begin_example` such lines are comma-escaped (`,*`, `,#+`)
   exactly as org does (OB.6, OB.8).
2. **The block changed or vanished while running.** Body edited, block
   deleted, buffer closed, or two identical unnamed blocks — the result must
   go to `*org-babel*` or to the right block, never to a stale offset (OB.6).
3. **The configured command and the spawned string differ.** `python3` in the
   table and `/usr/bin/python3` requested: refused, with the option named.
   Matching is the exact string as configured (OB.2).
4. **A program that never exits, or floods.** No timeout exists; cancel must
   kill the tree and still produce exactly one finish. Output past the cap is
   truncated with a count, not buffered unbounded (OB.6, OB.7).
5. **The user edits `org.babel.languages` mid-run.** Grant change ⇒ reload ⇒
   jobs cancelled; the block keeps its old result and the echo says why
   (OB.2, OB.6).

---

## Phase 1 — execute

### OB.1 — option-bound grants may read a list ✅ *(lattice)*

`fs:write:{opt}` binds one path. Let the option be a `list<string>`, each
entry one `FsGrant`; the scalar form is the one-element case.

**Files:** `crates/lattice-plugin-host/src/capability.rs` (`grant_with`, ~l.146),
`crates/lattice-plugin-host/src/manifest.rs` (`OptionPath`, ~l.110),
`crates/lattice-plugin-host/src/lib.rs` (`grant_for` ~l.4933; PMF.4/5 tracking
~l.1020–1120).

**Interface change:** the `option_value` closure handed to `grant_with` returns
the option's *values*, `Option<Vec<String>>`, not one string — a list option
yields its entries, a scalar yields one. `OptionBoundGrant` records the
values it resolved, so PMF.4's "grant changed ⇒ reload" compares lists.

**Tests** (`capability.rs` unit tests, plus one in
`crates/lattice-plugin-host/tests/` that reloads):
- `a_list_option_grants_each_entry` — `["~/a", "/b"]` ⇒ two `FsGrant`s, tilde
  expanded.
- `an_empty_list_grants_nothing` — and no fallback to the default.
- `a_scalar_option_still_grants_one` — the existing tests stay green unchanged.
- `changing_a_list_entry_reloads_the_plugin` — PMF.4 over a list.
- `a_plugin_cannot_set_its_own_list_grant_option` — PMF.5 refuses `set-option`.


**As built** (`00fd3690`): `grant_with`'s closure returns
`Option<ConfigValue>` and resolves through `option_paths`; a registered option
is read with `get_value()`, an unregistered one from
`ConfigRegistry::held_config_value` (new) or the remembered value. Tests:
`a_list_option_grants_each_entry`, `an_empty_list_grants_nothing_and_does_not_fall_back`,
`blank_and_non_string_list_entries_grant_nothing`, `a_record_value_grants_no_path`
(`capability.rs`); `a_held_list_is_in_the_first_grant_entry_by_entry`,
`a_registered_list_option_grants_its_entries_and_tracks_changes`,
`a_plugin_cannot_set_its_own_list_grant_option` (`lib.rs`);
`held_config_value_keeps_a_list_whole_and_a_scalar_as_a_string`
(`lattice-config`); `moved_grant_tests` ×3 (`lattice-plugin-loader`). The
reload test the plan named is the loader's existing `grant_follows_option.rs`,
which now compares per option.

### OB.2 — `proc:spawn:{option:field}` ✅ *(lattice)*

**Manifest form:** `proc:spawn:{org.babel.languages:command}` — an option name,
a colon, and a field name, resolving to the `command` field of each record in a
list-of-records option. A colon, not a dot, because option names already
contain dots (`org.babel.languages.command` could be an option of its own).
`proc:spawn:{opt}` with no field reads a list of strings. Parsed into a new `Capability::ProcSpawnOption {
option, field }` in `manifest.rs`; the option must be in the plugin's own
namespace (the same check as `FsWriteOption`).

**Grant:** `Grant` gains `spawn_commands: BTreeSet<String>`. Both tiers may
receive it. Unbound `proc:spawn` stays bundled-only and still sets
`proc_spawn = true`, which permits any command.

**Check:** in `spawn_process` (`lib.rs` ~l.1663) and in
`process_host::prepare` (~l.68): allowed iff `proc_spawn` or
`spawn_commands.contains(command)`. Exact string comparison, no `PATH`
resolution. The refusal is
`err("'<command>' is not in <option>; add it there to allow it")`.
`register-server` keeps requiring unbound `proc_spawn` — a language-server
registration is not what this grant was given for.

**Only user-authored values (security, found in review).** The grant ignores
the default the plugin registered: an option still at it grants no program and
is not remembered across a reload (`capability::Authorship::UserOnly`). A value
the user sets equal to that default is therefore ignored too — the price of
having no provenance on option values; set any other value, or hold it in
`lattice.toml`, where it counts.

**As built** (`f21e2d5a`): `Capability::ProcSpawnOption(SpawnOption)` in
`manifest.rs`; `CapabilityGrant { spawn_commands, spawn_options }` +
`may_spawn`, `GrantOutcome::spawn_bound` (`SpawnBoundGrant`) and
`option_commands` in `capability.rs`; the check in `process_host::prepare`; the
loader records `spawn_bound` and reloads on it. Tests: the OB.2 block in
`capability.rs`; `a_plugins_own_default_never_grants_a_program`,
`a_default_is_not_remembered_into_a_spawn_grant`,
`a_default_remembered_for_a_directory_grant_is_no_program`,
`a_held_languages_list_grants_its_programs` (`lib.rs`); two `prepare` tests in
`process_host.rs`; `tests/spawn_option_grant.rs` ×4; the loader's
`the_plugin_reloads_when_its_spawn_option_moves`.

**Beyond the plan:** the grammar-seam test is covered by the shared
check in `process_host::prepare` (unit-tested), not a grammar fixture;
`register-server` needs unbound `proc_spawn`, pinned by
`a_user_plugin_is_granted_exactly_the_configured_commands`; job cancel on
reload is the existing `PluginState`-owned-job teardown, not re-tested here.

**Reading a record list:** extend OB.1's closure so a `field` projection
over a list-of-records option yields that field's string from each record.
PMF.4 and PMF.5 cover the option exactly as in OB.1.

**Tests:**
- `a_user_plugin_spawns_a_listed_command` — a user-tier fixture whose option
  lists `sh` runs `sh -c 'echo hi'`, and `job-output` carries `hi`.
- `an_unlisted_command_is_refused_naming_the_option`.
- `an_absolute_path_does_not_match_a_bare_name` — Review focus #3.
- `the_default_empty_list_permits_nothing`.
- `unbound_proc_spawn_is_still_denied_to_user_plugins` — the old tier test.
- `register_server_still_needs_unbound_proc_spawn`.
- `editing_the_list_reloads_and_cancels_running_jobs` — a job outstanding at
  reload reports `job-finished(err("cancelled"))` (Review focus #5).
- Also on the grammar seam: `spawn_from_the_grammar_seam_obeys_the_option_grant`.

**Docs:** `docs/dev/architecture/plugin-host.md`'s capability table and the
generated plugin-API reference (`scripts/docs-check.sh` regenerates both).

### OB.3 — `post-effects` ✅ *(lattice)*

**WIT** (`crates/lattice-wit/wit/host-services.wit`):

```wit
/// Hand effects to the host from a seam that cannot return them — the
/// events seam's `on-event` and `on-wake`. They go through the host's
/// inbound path, which wakes the actor, so they paint without a keypress.
/// The same capability checks apply as to returned effects. `err` names
/// the first effect refused; effects before it were applied.
post-effects: func(effects: list<effect>) -> result<_, string>;
```

**Host:** implement on the host-services impl in `lattice-plugin-host`; route
through the inbound-bus primitive (`SubsystemBoot::inbound`'s plugin peer),
**not** a tick callback. Wire on both linkers. Additive to the package
(no guest that does not import it changes).

**Tests** (`crates/lattice-plugin-host/tests/`, with an events-guest
fixture):
- `posted_edit_is_visible_without_a_keypress` — the guest posts an
  `apply-edit` from `on-event(job-finished)`; assert the buffer text after
  settling the actor and with **no** dispatched action.
- `posted_effects_obey_the_grant` — a `write-to-file` outside `fs:write` is
  refused and nothing is written.
- `posting_to_a_closed_buffer_is_an_err_not_a_panic`.
- `a_guest_importing_post_effects_instantiates_on_both_linkers` — guards the
  unwired-import failure.

**As built** (`1cd970e5`): refused effects become a warning echo (as returned ones do) and
the call still answers `ok`; `err` means no sink was wired. The sink is set in
`lattice-plugin-loader::install` from `boot.inbound`, and `WiredSeams.effect_sink`
is the boot pin. "Without a keypress" is proven by composition — the post
reaching the sink (`post_effects_seam.rs`), the inbound wake (`lattice-mode`),
a drained `ApplyEdit` applying (`off_keystroke_applies_edits.rs`) — not by a new
full-editor plugin test. No WIT version bump here; OB.R1 decides crate versions.
Also: `PluginHost::set_effect_sink` / `effect_sink_wired`,
`PluginEffectSinkHandle`, `effect_from_guest` made `pub(crate)`; the events
fixture gained a `post-request` trigger and the `@example` for
`host-services.post-effects`; the plugin-API reference was regenerated
(`UPDATE_SITE_REFERENCE=1 cargo test -p lattice-plugin-api`).

### OB.3a — security follow-ups to OB.2 / OB.3 📝 *(lattice)* — blocks OB.R1

Found by an automated security review of the committed `f21e2d5a` / `1cd970e5`,
after phase 1 stopped. All three verified against source; none fixed yet.

1. **HIGH — effects can set a grant-bearing option, bypassing PMF.5.** The WIT
   `effect` has `set-option(string)` / `set-global-option(string)` arms (and
   native `SetOption` / `SetLocalOption` / `SetGlobalOption`), and
   `EffectAuthorizer` does not check them — PMF.5 guards only the config
   seam's `set-option` call (`GrantGuard::refuses`). So a plugin can return,
   or now post, an effect setting `org.babel.languages`; and since OB.2 treats
   any non-default value as user-authored, that grants it programs. The hole
   predates this branch for returned effects (it could move `org.directory`),
   but OB.2 makes it an escalation to code execution. **Fix in the shared
   `EffectAuthorizer`**, so returned and posted effects get one gate: a
   set-option effect naming an option `GrantGuard::refuses` for that plugin
   becomes the usual warning `Echo`. Test both a returned and a posted one,
   for a directory grant and a process grant.
2. **HIGH — posted effects are unsolicited.** A returned effect answers a
   keystroke; a posted one can arrive at any time, so `post-effects` currently
   lets a plugin's events seam quit the editor, open an external URI, invoke a
   command, set global options or spawn a terminal unprompted. **Fix:** an
   allowlist for the posted path — the effects OB.6+ need (`apply-edit`,
   `echo`, decoration / tracked-range effects, `write-to-file` under the grant,
   `open-synthetic-buffer` for `*org-babel*`) — with everything else replaced
   by a warning naming the effect. Widen it only when a consumer needs it, with
   the reason recorded here.
3. **MEDIUM — tracked ranges on the events seam share one id space.**
   `spawn_event_plugin` never sets `PluginState::range_space`, so every events
   instance posts with `UNASSIGNED_RANGE_SPACE` and two plugins' tracked-range
   ids can collide. **Fix:** stamp `range_space` with the plugin's allocated id
   in `spawn_event_plugin`, as the grammar path does (`grammar_trampoline.rs`
   ~l.890) — or refuse `track-range` / `untrack-range` from `post-effects`
   while unassigned. Note OB.6 locates results by block key, not by tracked
   range, so babel itself does not need ranges from this seam.
4. **CRITICAL — `invoke-command` runs any ex line, so any plugin has a
   shell.** Found while fixing 1. `Editor::invoke_command_named` dispatches a
   registered `Action` directly and renders anything else as an ex line, so
   a plugin with no `proc:spawn` can return
   `invoke-command { id: "shell-command", args: "…" }` (or `!…`, or a ranged
   `!` filter) and run a program; `set …` moves a grant-bearing option the
   same way. `spawn-terminal { cmd-line }` is unchecked too. Predates this
   branch and affects every plugin; the posted path is closed by 2, the
   returned path is not. Dhruva chose (2026-11-22) **default-deny** over
   per-command declared authority (fails open when a command forgets to
   declare) and a name denylist (drifts), and to land it here, in OB.R1.

**As built (2 and 3), `OB.3a.1`:**

- 3: `spawn_event_plugin` stamps `PluginState::range_space` with the
  instance's allocated id. Stamping, not refusing: it is one line, matches
  the grammar path, and leaves `track-range` usable by a future consumer.
- 2: `EffectAuthorizer::restrict_posted`, run in `post_effects` after the
  usual conversion + `authorize`. Allowed: `none`, `apply-edit`,
  `write-to-file` (still under `fs:write`), `track-range`, `untrack-range`,
  `open-synthetic-buffer`, `echo`. Anything else becomes a `Warn` echo naming
  the variant — never its payload — and ends the batch (CD.3c's rule).
- Tests: `effect_authorizer` unit tests (kept set, refusal by name and
  truncation, payload not echoed); `tests/post_effects_seam.rs`
  `posted_ranges_from_two_plugins_do_not_collide` and
  `a_posted_effect_outside_the_background_set_is_refused` (quit, set-option,
  set-global-option, invoke-command `shell-command`, spawn-terminal — each
  posted from the events fixture through the WIT conversion). 5/5 seam, 21/21
  authorizer.
- Gates: fmt; clippy `--lib --bins` and `--all-targets` clean in touched
  files; `docs-check.sh lattice-plugin-host` clean
  (`DOCS_CHECK_TOOLCHAIN=1.94.0`).

**As built (1 and 4), `OB.3a.2`** — design in
[`plugin-host.md`](../../architecture/plugin-host.md) §6:

- `CommandGate` (`effect_authorizer.rs`), on every `EffectAuthorizer` and on
  the picker and transient clients, built per instance from its grant, the
  editor's `CommandRegistry` (newly handed to the host:
  `PluginHost::set_command_registry`, wired in `PluginLoader::with_services`)
  and the `GrantGuard`. A plugin may name a command a plugin registered, or a
  native one opened with `CommandRegistry::allow_plugin_invocation`
  (`CommandSpec::plugin_invokable`); exact registered names only; `init.rs`
  exempt. Gated: `invoke-command`, `confirm`, `open-prompt`, `open-picker`'s
  `fill-action`, a code action's `otherwise`, picker accept outcomes, picker
  row routing (the row is dropped), a picker's `delete-command` (dropped when
  it names a closed native), transient rows (dropped).
- 1: `set-option` / `-local-` / `-global-` effects naming a guarded option —
  directly, as `no<name>`, or by an alias resolved through the
  `ConfigRegistry` — are refused. `spawn-terminal` with a `cmd-line` needs
  unbound `proc:spawn`.
- Host half: `Editor::invoke_command_named` runs a registered name as that
  command (`excommand::parse_named`); only an unregistered name (a native
  caller's alias) still goes through the line parser.
- Opened: `llm` only (org's planning workflows).
- Tests: 8 gate unit tests in `effect_authorizer` (closed native, plugin's own
  + opened, unregistered and syntax names, unwired registry, every
  command-naming effect, set-option incl. alias / reset, `init.rs` exempt,
  terminal); `lattice-grammar` `plugins_may_invoke_their_own_and_opened_natives_only`;
  transient `a_row_naming_a_closed_native_command_is_dropped`;
  `lattice-host/tests/invoke_command_runs_the_named_command.rs` (3 — two fail
  on the old host: a command named `g/drop/d` ran `:global`, one named `%d`
  emptied the buffer). Harnesses that had wired no command registry or had
  registered a plugin's command as native were corrected
  (`project_plugin_picker.rs`, `transient_drain.rs`, `transient_source.rs`).
- Targeted runs green: plugin-host `picker_actor`, `project_plugin_picker`,
  `download_seam`, `tree_seam`, `utc_offset_seam`, `scanned_excerpt_source`,
  `transient_source`, `post_effects_seam`, `grammar_source`; loader
  `grammar_drain`, `picker_drain`, `transient_drain`, `project_plugin_modes`,
  `project_picker_help`, `init_config`, `grant_follows_option`,
  `ex_command_surface`; host — 12 picker / prompt / invoke / llm targets.
- Gates: fmt; clippy `--lib --bins` zero over the five touched crates;
  `--all-targets` adds nothing in touched files; docs-check clean after
  regenerating the plugin-API reference (the WIT gained doc comments).

### OB.3b — a per-mode switch: `mode_gates` ✅ *(lattice)*

Found while starting OB.4: `org.babel.enabled` had no mechanism. The loader's
PM.3 gate is per PLUGIN (`org.enabled`) and re-enables every default mode on
load and on each change, so the plugin's own `modes.disable-mode` would be
undone by it. Dhruva chose (2026-11-22) a host mechanism over handler-level
checks (the layer would stay, `:describe-key` would lie) and over
guest-side enable/disable (relies on bus ordering beating the loader).

**As built:** `PluginManifest::mode_gates` (`mode_gates = { "<mode>" =
"<id>.<opt>" }`), refused at parse unless the mode is a default mode and the
option is the plugin's own and not `<id>.enabled`. The loader registers the
option (boolean, default true) if the plugin did not, and every
`ModeEnablementRequested` it publishes — at load, on `<id>.enabled`, on the
gate option — is computed from both switches (the changed one read from the
event). `LoadedRecord::default_modes` went: the record's manifest carries it.
Tests: `mode_gates_parse_and_are_validated` (manifest unit);
`a_gated_mode_follows_its_own_option_and_the_plugins` (loader, real
auto-pair component — re-enabling the plugin does not re-enable a feature
switched off). Docs: `plugin-manager.md`, `plugin-authoring.md` manifest
table, design §0. No WIT change.

### OB.3c — reading a buffer back: `buffer-text` ✅ *(lattice)*

Found while starting OB.6: the finish path reads the buffer "with
`source-line`", and `source-line` answers only for documents a multibuffer
view owns — an org buffer reads as `none`. Dhruva chose (2026-11-22) a
generic, ownership-gated read over finishing on the grammar seam (lands only
in the focused buffer) and over a tracked-range edit effect (org-shaped).

**As built:** `host-services.buffer-text(buffer) -> option<string>`, the
whole text in one call. Readable while a mode the CALLER registered is active
on the buffer: `lattice_mode::ActiveModesQuery` (ids active on a buffer) is
implemented host-side over the published render state
(`HostActiveModesQuery`, a boot service), and the plugin host records each
mode's owner in `spawn_mode_plugin` for modes the registry accepted
(`ModeOwnersHandle`, `owns_an_active_mode`). Loader `install` wires the query;
`WiredSeams::active_modes` pins it. Tests:
`only_a_mode_the_caller_registered_opens_the_buffer` (unit);
`buffer_text_gate.rs` (multiseam fixture, real component: readable, other
plugins' modes, closed buffer, unwired host);
`active_modes_query_answers_from_the_published_state` (boot pin — the query
sees a mode only after a publish). Docs: `plugin-host.md` §6, design §0/§3/§4,
the generated reference. WIT function added within `@0.5.0`, in the 0.5.1
crates OB.R1 has not yet published.

### OB.R1 — lattice release 🚧 *(lattice)*

**Prepared on the branch (2026-11-22, re-cut 2026-11-23):** the plugin API
is **0.6.0, WIT package `@0.6.0`**. It was 0.5.1 / `@0.5.0` (all additive)
until Dhruva folded OB.9's breaking `whole` anchor into this release rather
than spending a second bump later (decision log, OB.9), so OB.R1 now carries
OB.1–OB.3c **and OB.9**, and OB.14 (additive within the unpublished
`@0.6.0`), and the `ConfigShape` derive fix (`83d6c2fc`) in
`lattice-plugin-sdk-derive`. The workspace is 0.10.3 ahead of the release so
org's `min_lattice` can name it (the 0.9.11 precedent), the bundled plugins'
and fixtures' lockfiles follow, and `## Unreleased` carries the Added,
Security and `Plugin API 0.6.0 — breaking` entries.

**Release blocker — the user's `init.wit`.** `refresh_wit_package`
(`lattice-plugin-loader/src/build.rs`) rewrites only the canonical files. It
never moves the package line of the user-owned worlds (`wit/init.wit`,
`user-plugin.wit`), and never prunes files the package no longer has. After
this bump every scaffolded `init.rs` fails with "package identifier … does
not match", as at 0.5.0, when it was fixed by hand. Either fix that first
(rewrite a stale `package lattice:plugin-host@X;` line in non-canonical
files; pruning needs a decision about what counts as ours) or ship with the
CHANGELOG's manual step, which it now states. *Resolved since by the
plugin-api-versions plan ([`archive/plugin-api-versions.md`](archive/plugin-api-versions.md)):
WP.1 removes the version from the user's worlds, and WP.1b prunes what the
API dropped, keyed on the generated `wit/.gitignore`.* **Left for Dhruva**, because each
needs `main`, a push or crates.io credentials: the owed gates below, merge,
`scripts/publish-plugin-api.sh --publish`, `scripts/release.sh patch`, push
the tag. The plugin slices are built meanwhile against the local crates (an
uncommitted `[patch.crates-io]` in the plugin's `.cargo/config.toml`); its
commits name `0.6.0` (from OB.9 on; `0.5.1` before) and so build for others
only once that is published.

A release carrying OB.1–OB.3, via `docs/dev/operations/releasing.md`. What it
must take care of, beyond the usual:

- **The plugin API crates.** OB.3 added `post-effects` to `host-services` and
  bumped nothing. `lattice-org-plugin` builds against the *published*
  `lattice-wit` / `lattice-plugin-sdk` / `lattice-plugin-sdk-derive`, so those
  must be published with the new WIT before OB.4 can call it. Choose the
  version per `crates/lattice-wit/README.md` (crate `major.minor` = the WIT
  package's); `the_crate_versions_track_the_wit_package_version` pins them
  together, so bump all three at once if the package version moves.
- **Built plugins go stale.** Any WIT edit moves `lattice_wit::ABI_FINGERPRINT`,
  so every plugin built against the old WIT is flagged stale until rebuilt —
  the bundled ones by `cargo xtask build-core-plugins`, user plugins on their
  next build. Say so in the release notes.
- **Release notes** name the user-visible change: user-installed plugins may
  now run programs you list in their options (`docs/user/plugins.md`,
  "What a plugin may run").

The plugin's `min_lattice` moves to this release in OB.4.

### OB.4 — `org-babel-mode` ✅ *(plugin)*

**Files:** create `src/babel/mod.rs` (mode registration, keymap, options);
modify `src/lib.rs` only to call `babel::register_*` from the existing
registration functions and to extend the `manifest!` (`provides` unchanged;
`default_modes` gains `"org-babel-mode"`; `capabilities` gains
`"fs:write:{org.babel.tangle-directories}"` and
`"proc:spawn:{org.babel.languages:command}"`; `min_lattice` to OB.R1).

**Mode:** a minor, `ActivationPolicy` naming org's major, keymap at its own
`MinorMode` layer, modelled on `org-table-mode` (lib.rs ~l.3131). Bindings
(design §2) registered against the mode's own action ids. `<C-c><C-c>`
returns `Effect::Declined` outside a `block` node whose `name` is `src`
(case-insensitive); the `<C-c><C-v>` chords never decline.

**Options** (`org.babel.*`): `enabled`, `confirm`, `languages` (list of
records `{ name, command, args: list<string>, ext, value: option<string> }`
through `config_shape::register_option`), `tangle-directories`
(`Vec<String>`), `min-lines-for-block-output`, `max-output-lines`.

In this slice the run action only echoes
`org: no babel language "<lang>" — add it to org.babel.languages` or
`org: running blocks lands in OB.6`, so the layer can be tested alone.

**Tests** (`integration/tests/org_babel.rs`, new):
- `babel_mode_is_active_in_an_org_buffer_by_default`.
- `ctrl_c_ctrl_c_outside_a_src_block_falls_through` — on a checkbox it still
  toggles; in a `#+begin_quote` block it reaches org's echo.
- `ctrl_c_ctrl_c_in_a_src_block_is_babels` — an unconfigured language echoes
  the "add it to org.babel.languages" message.
- `disabling_babel_removes_its_layer` — `org.babel.enabled = false`, then
  `C-c C-c` in a src block reaches org's "nothing to do here".
- `the_manifest_declares_babels_grants` — extend `org_manifest.rs`.

**Docs:** `:help org-babel` page stub through the help seam; `doc/org.md`
gains a Babel section listing the options.

**As built (org `b7a7528`, 2026-11-22):** as planned, plus `mode_gates` in
the manifest (OB.3b) and `min_lattice = "0.10.3"`. `C-c C-c` outside a block
declines (org's checkbox still toggles); every `:org-babel-*` command echoes
"babel is off" while `org.babel.enabled = false`. The integration harness
must HOLD the `PluginLoader` — `subscribe_mode_gates` keeps a `Weak` — or the
gate test never settles. Found here and fixed in lattice `74cac5c4`: a list
option's registered default was compared as its TOML text.

### OB.5 — src blocks and header arguments ✅ *(plugin)*

**Files:** `src/babel/block.rs`, `src/babel/header_args.rs`.

**Interfaces (produced):**
- `SrcBlock { lang: String, name: Option<String>, header: HeaderArgs,
  body: String, begin_line: u32, end_line: u32, results: Option<LineRange> }`
  and `fn src_block_at(text, tree, line) -> Option<SrcBlock>` /
  `fn src_blocks(text, tree) -> Vec<SrcBlock>`.
- `HeaderArgs` — an ordered `key → Vec<String>` map with typed accessors for
  `results`, `dir`, `var`, `tangle`, `noweb`, `session`, `padline`, `shebang`.
- `fn effective_header_args(text, tree, block) -> HeaderArgs` — the merge
  order in design §5.1 (later wins).
- `fn block_key(block) -> BlockKey` — `#+NAME:` or `(lang, body hash,
  begin_line)` (design §5.3).

Results location: the `#+RESULTS:` (or `#+RESULTS[hash]:`) line after the
block, separated only by blank lines, or after `#+NAME:`-matched results
elsewhere; its extent is the following `: ` lines, table, drawer or
`#+begin_example…#+end_example`.

**Tests** (unit, in-module):
- header arguments parse `:results output table`, quoted values with spaces,
  repeated `:var`.
- the merge honours `#+PROPERTY: header-args`, `header-args:<lang>`, an
  inherited `:header-args:` drawer two headlines up, and the block line, in
  that order.
- results extent for each shape, including an emacs-written
  `#+RESULTS[3f2a…]:` (design §8, `:cache` read-only).
- `block_key` distinguishes two identical unnamed blocks by line.

**Bench:** `benches/babel_header_args.rs` — merge on a 5 000-line file with
the drawer six levels up; record in the plugin's bench notes and lattice's
`benchmarks.md` org section.

**As built (org `01d3abb`, with OB.6 — alone it was dead code, so not
warning-clean):** the parser takes the buffer's lines, read in ONE
`get-text-range` / `buffer-text` crossing rather than per-line calls. A
plain `header-args` property REPLACES what was inherited and `header-args+`
appends — org's property rule, which the plan's flat list did not say. An
unnamed block's key is lang + body hash + its ordinal among identical twins
(falling back to the nearest line when the twin count changed): the plan's
"line as tie-breaker" alone sent a result to the wrong twin after an edit
above both. The named accessors (`:dir`, `:var` …) were cut until a slice
reads them. **Bench deviation:** the crate is a cdylib, which `benches/`
cannot link, so the measurement is an ignored timing test
(`block_merge_timing`): 5 000 lines, drawer six levels up, split + find +
merge = **202 µs native** per `C-c C-c` (`benchmarks.md`, OB.5).

### OB.6 — `C-c C-c` runs a block ✅ *(plugin)*

**Files:** `src/babel/run.rs` (grammar-seam start), `src/babel/jobs.rs`
(events-seam accumulation and finish), `src/babel/results.rs` (formatting +
the edit).

**Start (grammar seam):** resolve the language record; write the body to
`/data/babel/<new-uuid>.<ext>`; substitute `{file}` with
`data-dir()/babel/<uuid>.<ext>`; `spawn-process`; store
`babel/job/<id>` → `{ buffer, block_key, header, script }` with `store-put`;
place the running sign (`refresh-decorations`). Refuse a block whose key
already has a live job, with an echo naming `:org-babel-cancel`.

**Finish (events seam):** subscribe to `job-output` and `job-finished` in
`register-events`. Accumulate lines per id, capped at `max-output-lines` with
`… N lines truncated`. On finish: read the store entry, re-read the buffer
with `buffer-text` (OB.3c), re-find the block by key, format, `post-effects([apply-edit])`
replacing the results extent (or inserting after `#+end_src`), clear the
sign, delete the script and the store entry. Echo the `err` text
verbatim for a non-`ok` outcome. No key match ⇒ `output-append("*org-babel*",
…)` and an echo. `register-events` sweeps `/data/babel/`.

**Format (this slice):** verbatim only — `: ` lines below
`min-lines-for-block-output`, else `#+begin_example`, with `,`-escaping of
lines starting `*` or `#+` inside it.

**Tests** (`integration/tests/org_babel.rs`, with a configured `sh`):
- `a_block_runs_and_its_output_appears_without_a_keypress`.
- `existing_results_are_replaced_not_appended`.
- `output_that_looks_like_a_headline_cannot_become_one` — Review focus #1.
- `ten_lines_become_an_example_block`.
- `a_failing_program_still_writes_its_output_and_echoes_the_status`.
- `a_missing_interpreter_reports_the_spawn_error`.
- `editing_above_the_block_while_it_runs_still_lands_on_it`.
- `editing_the_block_body_while_it_runs_sends_output_to_org_babel` — Review
  focus #2; also `deleting_the_block…` and `closing_the_buffer…`.
- `two_identical_unnamed_blocks_each_get_their_own_result`.
- `a_running_block_is_not_started_twice`.
- `output_past_the_cap_is_truncated_with_a_count` — Review focus #4.
- `the_result_is_one_undo_step` — `u` restores the previous results exactly.
- `the_script_file_is_removed_after_the_run`.

**As built (org `01d3abb`):**
- **The start moved to the events seam.** `C-c C-c` claims the block
  (`babel/run/<buffer>/<key>` in the store) and `emit-event`s a MessagePack
  `RunRequest` to org's own `on-event`, which writes the script and spawns.
  A grammar action's WASI fs call panics on the sync linker (decision log).
- **The finish reads with `buffer-text`** (OB.3c), not `source-line`.
- The job table is the events instance's memory; the store holds only the
  claim, which the refusal check and the sign producer read (re-finding the
  block by key, so the sign follows edits).
- **Running sign:** `org.babel-running`, `▶` in both palettes.
- Error texts: `org: the sh block failed: <err>`, `org: the sh block is
  already running — :org-babel-cancel stops it`, `org: the block changed
  while it ran — the sh block's output is in *org-babel*`.

Tests: all on the plan's list except `closing_the_buffer…` (deferred to
OB.7's cancel work, which owns buffer-close), plus
`a_running_block_carries_a_sign_until_it_finishes`. The harness wires the
effect sink as an inbound bus and settles on `async_landed`.

### OB.7 — confirm, cancel, buffer and subtree ✅ *(plugin)*

**Files:** `src/babel/run.rs`, `src/babel/mod.rs`.

- Confirm: `effect.confirm { prompt, yes-action: "org-babel-run-confirmed",
  args: [<packed keys>] }` — keys packed into ONE slot. Skipped when
  `org.babel.confirm = false`. `execute-buffer` / `-subtree` ask once:
  `Run N blocks (sh ×3, python)? (y/n)`. Blocks run in document order, one
  after another (each waits for the previous `job-finished`), as babel does.
- `org-babel-cancel`: `cancel-job` for every live job of this buffer;
  their finish clears the decoration and leaves results untouched.
- `org-babel-remove-result`: one edit deleting the results extent.

**Tests:** `confirm_yes_runs_and_no_does_nothing`;
`confirm_carries_the_key_across_an_edit_made_while_the_prompt_is_open`;
`confirm_off_runs_at_once`; `execute_buffer_asks_once_and_runs_in_order`;
`execute_subtree_runs_only_its_blocks`; `cancel_kills_a_never_ending_block` —
`sleep 1000`, one finish, sign gone (Review focus #4);
`remove_result_deletes_exactly_the_results`;
`closing_the_buffer_while_it_runs_sends_output_to_org_babel` (carried from
OB.6 — the finish already handles a `none` from `buffer-text`; the test
needs a buffer close in the harness).

**As built (org `e19a77e`, `f69c560`):** as planned. `:org-babel-cancel`
reaches the jobs by `emit-event` (`org/babel-cancel`), as the run does; a
cancelled finish writes nothing and echoes `org: the sh block was
cancelled`. A confirmed run whose block changed while the prompt was open runs
nothing and says so. **Found here, fixed in `f69c560`:** OB.6's fallback named
a `*org-babel*` that `output-append` never creates — now
`:org-babel-output` opens it, and a failed append says the output was lost
instead of pointing at an empty buffer.

### OB.8 — `:results`, `value`, `:dir` ✅ *(plugin)*

**Files:** `src/babel/results.rs`, `src/babel/wrappers.rs`.

- Insertion: `replace`, `append`, `prepend`, `silent` (echo only), `none`.
- Format: `verbatim`, `table` (split on tabs, else runs of whitespace),
  `raw`, `drawer` (`:RESULTS:` … `:END:`), `code` (`#+begin_src <lang>`).
- `value`: built-in wrappers `python`, `ruby`, `node`, `sh`, selected by the
  language record's `value`; the wrapper prints the last expression's value
  after a sentinel line, and only what follows the sentinel is the result.
  No wrapper ⇒ `output`, with one echo per session saying so (design §5.2).
- `:dir`: tilde-expanded, passed as `cwd`; a non-directory is the spawn's
  error, surfaced as in OB.6.

**Tests:** one per insertion mode and per format; `value` for each wrapper
(skipped with a printed reason when the interpreter is absent on the CI
host); `value_without_a_wrapper_falls_back_to_output_and_says_so`;
`dir_with_a_tilde_runs_there`.

**Docs:** complete the Babel section of `doc/org.md`, `:help org-babel`, and
lattice's `docs/user/org.md`. Plugin release (`min_lattice` = OB.R1).

**As built (org `bdc83a0`):** as planned, plus `org` (a `#+begin_src org`)
and babel's synonyms (`scalar`, `vector`, `discard`). `:results` words babel
has and this does not (`file`, `list`, `html`, `latex`, `link`, `graphics`,
`pp`) REFUSE the run before the confirm, by name — not written verbatim.
Tables align as `org-table-align` (numeric columns right). Wrappers embed the
body as hex so it cannot break out of a literal, and cut at the LAST
sentinel (the run's uuid); no sentinel ⇒ the whole output (the traceback) is
the result. Python accepts a trailing expression or a `return`. A block with
no `:dir` runs in its file's directory (`doc.path()`), as emacs's
`default-directory`. The `value`-without-wrapper echo is once per guest
instance. Lattice's `docs/user/org.md` gained a babel row and "where org may
run programs"; `:help org.babel` is `doc/babel.md`.

## Phase 2 — tangle

### OB.9 — `write-to-file` gains a `whole` anchor ✅ *(lattice)*

`file-anchor` (`types.wit` ~l.504) gains `whole`: replace the target buffer's
entire text as one edit, creating the file if absent. Same `fs:write` check;
`save` honoured as today. A target not already open is opened
`nobuflisted`. Adding a variant arm is an ABI break for guests that match
on `file-anchor` — follow the WIT versioning rule and say which version moves
in the commit.

**Tests:** `whole_replaces_an_open_buffer_as_one_undo_step`;
`whole_creates_an_absent_file`; `whole_with_save_reaches_disk`;
`whole_outside_the_grant_is_refused`; `an_unopened_target_is_not_listed`.
Then a lattice release (OB.R2).

**As built:** as planned, plus `whole_writes_exactly_the_text_over_a_file_with_no_final_newline`.
An append supplies a line break, and `whole` must not. The ABI moved to
**0.6.0 / `@0.6.0`** (`cargo xtask bump-plugin-api 0.6.0`, plus the hand-kept
pins: READMEs, authoring guide, distribution doc, `version-mode.md`, and the
guests' and bundled plugins' locks). It ships in **OB.R1**, not OB.R2: Dhruva
folded it in (decision log). Design: `cross-file-writes.md` §4.1.

### OB.10 — `:tangle` ✅ *(plugin)*

**Files:** `src/babel/tangle.rs`.

`:tangle yes` ⇒ the org file's stem + the language's `ext`; a path is
relative to the org file. Blocks to one target concatenate in document order;
`:padline no` drops the blank line between them; `:shebang` prefixes and then
`set-executable` on the target. **All-or-nothing:** `can-write-file` on every
target first; one refusal writes nothing and names the target and
`org.babel.tangle-directories`. Bound to `<C-c><C-v>t` and
`:org-babel-tangle`; echoes `Tangled N blocks to M files`.

**Tests:** `tangle_yes_names_the_file_after_the_org_file`;
`blocks_to_one_file_concatenate_in_order`; `padline_no`;
`shebang_sets_the_executable_bit`;
`one_disallowed_target_writes_nothing`;
`tangle_into_an_open_buffer_is_undoable`;
`file_wide_property_tangle_applies`.

**As built** (org `851c68c` re-pin to 0.6.0, `22c7ea7` the slice): as
planned, with two decisions the plan left open.
- **The executable bit is set on the target's `document-saved`,** not from
  the action. The action's write has not been applied when it returns, so
  the file may not exist yet. Design §7 has the reasoning.
- **No `:mkdirp`.** `create_parents` is false, so a missing directory fails
  the all-or-nothing check like a refused one.

`yes` uses the language record's `ext`, then babel's
`org-babel-tangle-lang-exts` names, then the language itself. Tests: the
plan's seven, run from the chord and from `:`, plus four unit tests on the
planner. org_babel: 53. The shebang test polls the file's mode with a
deadline. Setting the bit changes only the disk, so the editor has no wake
to settle on: an exception to settling on `async_landed` that this test
states and does not hide.

## Phase 3 — cross-block

### OB.11 — `:var` ✅ *(plugin)*

**Files:** `src/babel/vars.rs`, `src/babel/wrappers.rs` (preludes).

Literals (`n=5`, `s="text"`), a named block's `#+RESULTS:` (verbatim ⇒ a
string, table ⇒ rows), and a named org table ⇒ rows. Preludes for `sh`
(strings; tables as newline/tab text), `python`, `ruby`, `node`. A language
without a prelude refuses `:var` by name. A reference to a name that does not
exist is an echoed error and nothing runs.

**Tests:** one per value kind per prelude language; quoting survives `'`,
`"`, `$` and newlines; `unknown_reference_runs_nothing`.

**As built** (org `9a5113c`). The prelude is chosen by the language record's
`value`, the field that already names its wrapper, so "the same built-in
table" is literal. A record with no `value` refuses `:var` and names the
field. The prelude is prepended to the body *before* the wrapper wraps it,
so `:results value` sees the variables. Values cross as hex-encoded JSON
(python, ruby, node) or a single-quoted string (sh). A name bound at two
inheritance levels takes the innermost value. A named block with no result
refuses ("run it first"), which OB.12 replaces with running it. Indexing
(`x[0]`), calls (`x()`) and other files are refused by name. Tests: one per
prelude language, each reading all four value kinds with `'`, `"`, `$` and
a newline in them, plus `var_is_seen_by_a_value_wrapper`, the plan's
`unknown_reference_runs_nothing`, and refusal in a language without a
prelude. Seven unit tests. All four interpreters ran; nothing skipped.

**Not done here, then done:** a tangled block's `:var` was not written
into the tangled file. Babel writes it (`org-babel-expand-body`). It landed
after OB.13 (org `1751aa8`), and the prelude became readable literals for
it.

### OB.12 — dependency chains ✅ *(plugin)*

A `:var` reference whose block has no results runs that block first; the
referring block starts on its `job-finished`. The chain is a store-backed
state machine (crosses seams, design §5.3). Cycles over names are detected
before anything runs and echoed with the cycle. One confirm covers the chain.

**Tests:** `a_missing_result_is_computed_first`; `a_three_block_chain`;
`a_cycle_is_refused_before_anything_runs`;
`a_failing_dependency_stops_the_chain_and_says_where`.

**As built** (org `5f15a94`). **No store.** The plan called the chain
store-backed, but a batch already travels job to job in the events
instance's `Job.rest`. A chain is just a batch in dependency order, so
it got that for free, along with cancel dropping it whole. The split:
- **The grammar seam orders.** `run::expand` puts a block before the block
  naming it when it has no result, or when it is in this run anyway (so
  `C-c C-v b` gives the later block a fresh value, not the file's old one),
  and refuses a cycle with its path.
- **The events seam fills values.** A reference to a block earlier in the
  chain is `Binding::After(name)` in the request. When that job exits 0,
  its output is formatted as `#+RESULTS:` will hold it and read back by
  the function that reads a stored result, so the two cannot disagree. A
  failed run fills nothing, and what waits on it is skipped with an echo
  naming both blocks. Independent blocks in the batch still run.

The prelude moved from planning to `start_next`, once every binding is
known. Tests: the plan's four (the first with the confirm on, asking once
for both blocks), plus five unit tests. org_babel: 64.

### OB.13 — noweb ✅ *(plugin)*

**Files:** `src/babel/noweb.rs`.

`<<name>>` ⇒ the named block's body (recursive, cycle-checked);
`<<name()>>` ⇒ its result. `:noweb yes | no | tangle | no-export`, with
`tangle` expanding only when tangling. Applied in OB.6's start and OB.10's
tangle.

**Tests:** expansion, recursion, a cycle refused, indentation of the
reference line prefixed to every expanded line (as babel does),
`noweb_tangle_expands_only_when_tangling`.

**As built** (org `69fae07`, follow-up `1751aa8`). Babel's rules, all of
them:
- `:noweb-ref` blocks are the second source for a name.
- A referenced body expands in turn only when its own `:noweb` allows the
  same context, so the recursion is bounded by what the user marked.
- `eval` expands only when running. `no-export` and `strip-export` act as
  `yes`.
- A reference naming nothing is left as written (`cat <<EOF`).
- `<<name()>>` reads the result as `:var` does; arguments are refused.

The follow-up closes OB.11's open item. A tangled block's `:var`s are
written into its file. To make that readable, the prelude changed from
hex-decoded JSON to escaped literals (`n = 5`, `rows = [["web",1]]`), which
are valid python and JS, and ruby once `#` is escaped, and it is used for
runs too, so the two cannot disagree. The `:var` tests now carry `#{x}`
through ruby. org_babel: 68.

## Phase 4 — sessions

### OB.14 — `spawn-interactive` and job stdin ✅ *(lattice)*

`host-services` gains `spawn-interactive` (same signature and gate as
`spawn-process`, stdin left open), `write-job-stdin(id, data: list<u8>) ->
result<_, string>` and `close-job-stdin(id)`. `spawn-process` is unchanged.
Writes to a finished or foreign job are `err`.

**Tests:** round-trip through `cat`; `write_after_exit_is_an_err`;
`another_plugins_job_is_not_writable`; cancel kills an interactive job's
tree. Then a lattice release (OB.R3).

**As built.** The plan's four tests are unit tests in `process_host.rs`.
The round trip also writes *before* the job starts: the input channel is
registered when the job is prepared (`PendingJob::new_with_id`), because a
session sends its first block as soon as it holds the id. Registering when
the child started was a race that guest would lose. Added:
`a_guest_feeds_an_interactive_process_through_stdin` (`spawn_seam.rs`),
the three calls through a real component, plus fixture examples for the
reference's coverage guard. A foreign job's `err` is byte-for-byte a
missing job's, which a test pins. Design: `lighthouse.md` §3.3.

**No OB.R3.** The functions are additive and `@0.6.0` is not published, so
they ride OB.R1 with OB.9. A release cut from before this commit would
simply lack them. Cutting it is Dhruva's.

### OB.15 — `:session` ✅ *(plugin)*

**Files:** `src/babel/session.rs`.

One interactive job per `(buffer, lang, session name)`, started on first use
via the language record (sessions need the interpreter in REPL mode, so the
record gains an optional `session-args`; a language without it refuses
`:session`). Each block is written to stdin followed by a per-language
sentinel echo; output up to the sentinel is that block's result. Sessions
are listed in `*org-babel*`, killed by `:org-babel-cancel`, on unload, and
when their buffer closes.

**Tests:** `state_persists_between_blocks_in_a_session`;
`two_sessions_are_independent`; `closing_the_buffer_ends_its_sessions`;
`a_block_that_never_prints_the_sentinel_can_be_cancelled`.

**As built** (org `7b7dd90`):
- **Not REPL mode.** A REPL prints prompts, and node's echoes every value,
  so each value wrapper has a small built-in **driver** instead.
  `session-args` passes it as `{driver}`: python `["-u", "-c", "{driver}"]`,
  ruby and node `["-e", "{driver}"]`. Sh needs none (`[]`), since sh reads
  stdin.
- **A block is one line on stdin**, the body never in the clear. It prints
  the block's end sentinel on stdout and on stderr. The host reads the two
  streams on separate threads, so only both sentinels together mean the
  block's output is all in.
- **A session needs a wrapper.** `:session` is refused at plan time
  without `session-args` or a value wrapper, and when `{driver}` is missing
  where one is needed, or named where there is none.
- **An error in a block is printed, and the session survives.** Sh uses
  `command eval`, since a plain `eval` exits a non-interactive shell on a
  syntax error.
- **Cancel ends idle sessions too**, which is how a session is reset. The
  grammar seam counts them from a store record.
- **A closed buffer's running block goes to `*org-babel*`**, as a script's
  output does.
- **The finish is shared.** `jobs::complete` is the one finish path for
  scripts and session blocks alike.

Tests:
- The plan's four, as integration tests.
- `a_python_session_keeps_state_and_gives_values` and
  `a_language_without_session_args_refuses_a_session`.
- `each_driver_keeps_state_across_blocks_and_survives_an_error`, a unit test
  through the real sh, python, ruby and node.

A field after `value` in the languages record broke the `ConfigShape`
derive (its locals shadowed `from_value`'s `value` parameter), fixed in
lattice at `83d6c2fc`. Org puts `session-args` first, so it builds either
way.

## Phase 5 — off the keystroke

Design: [`org-babel.md`](../../architecture/org-babel.md) §5.5, §7, §11.

**Why.** Planning ran on the grammar seam, while the editor waited, and it
was quadratic: every block's key, running check, noweb expansion and `:var`
resolution re-parsed every block, and header arguments were merged by a scan
of the file per block. The demo script, 674 lines and ten blocks, ran
org's grammar instance out of its 10M fuel on `C-c C-v b` and again on the
confirm's `y` (2026-12-03), which quarantines every org key until a reload.

**No host change and no WIT change.** Every piece exists and org already
uses it: `emit-event` to its own events, `buffer-text`, `post-effects` with
a posted `confirm` and posted `write-to-file`, the `fs:write` grant on
`org.babel.tangle-directories`. The plugin keeps its 0.7 API pin. Export
already has this shape (`export/pipeline.rs`), so babel follows it.

**Order.** OB.16 first: it removes the trap risk wherever the plan runs and
its bench decides OB.20. OB.17 and OB.18 move the work. OB.19 lets export
use what OB.16 bought. OB.21 is independent.

### OB.16 — one parse per plan ✅ *(plugin)*

A `Parsed` view of the document, built once per plan: the lines, every src
block with its bounds, name and body hash, and an index of the
`#+PROPERTY:` lines and headline `:header-args:` drawers so a block's
effective arguments are a walk up its own ancestors, not a scan of the
file. `BlockKey::of` / `find`, `run::request`, `run::unpack`, the running
check, `noweb::expand`, `vars::resolve` and `tangle::plan` take it instead
of `&[&str]`.

Behaviour does not change; the existing `org_babel` suite is the
regression net and must pass untouched.

Tests:
- Unit: a block's key, effective arguments, noweb expansion and `:var`
  resolution read from `Parsed` equal what the line-slice versions gave,
  over the fixture files the suite already uses.
- Timing (the plugin is a cdylib, so a `#[ignore]`d timing test, not
  `cargo bench`): plan a run over 50, 200 and 1 000 blocks. Time must grow
  linearly.

**As built** (org `e5629cd`, 2026-12-03). `Parsed` in `babel/block.rs`
holds the blocks, each block's merged header arguments (one pass down a
headline stack, each drawer read once), body hashes, and indexes of names,
twins and named results. The running check lists the store once per plan
instead of once per block, and the gutter's running signs parse once per
call. A block `Parsed` did not read (a stray `SrcBlock`) is merged by the
old walk, so a caller cannot get a wrong answer by passing one in.

| Blocks | Lines | Before, per block | After, per block |
|---|---|---|---|
| 50 | 521 | 88 µs | 3.5 µs |
| 200 | 2 081 | 330 µs | 3.4 µs |
| 1 000 | 10 401 | 1.8 ms | 3.5 µs |

(`plan_timing`, release, native; "before" is the same scenario on `b93d686`.)

Tests: `the_one_pass_merge_is_the_walk_up_from_each_block` and
`the_results_index_finds_what_the_scan_finds` (each proven by breaking the
code they cover), `a_block_from_elsewhere_is_merged_by_the_walk`, and the
integration test `fifty_blocks_plan_and_run_without_running_out_of_fuel`,
which fails with no confirm on `b93d686`. Gates: unit tests (1 050), the
`org_babel` (79) and `org_export` (27) integration suites, wasm clippy (no
new warnings), rustfmt. OB.20's measurement is a large-file integration
test through the real component, not a native number: native time does not
convert to fuel.

### OB.17 — runs are planned on the events seam ✅ *(plugin)*

`C-c C-c` keeps only the in-block check (`src_bounds_at`, a line-at-a-time
scan bounded by the nearest headline) so it can still decline outside a
block. It, `C-c C-v b` / `s`, `:org-babel-execute*` and the confirm's `y`
each emit one request (buffer, cursor line, command, and for `y` the
keys). The events seam reads `buffer-text`, plans over `Parsed`, and posts
the confirm or starts the jobs. A refusal (an unconfigured language, a
running block) is posted as the echo it was.

`C-c C-v k` stays on the keypress, since it is one edit to the block the
cursor is in, but reads that block and its result through `doc.line`
instead of copying the whole file first. No babel key calls
`run::whole_text` after this slice.

Tests:
- A 50-block file runs with `C-c C-v b` and `y`, every result lands, and
  no instance is quarantined.
- The confirm appears and the results land **without another key**
  (the global constraint).
- A key typed between the request and the plan is in the plan: a block
  edited in between runs its new body.
- The keypress does a fixed amount of work: the grammar call's fuel for
  `C-c C-v b` is the same on a 10-block and a 500-block file
  (`PluginHost` exposes consumed fuel to the integration harness;
  if it does not, assert on a 5 000-block file that nothing traps).

**As built** (org `079a197`, 2026-12-03). `run::PlanRequest` carries the
buffer, the file's directory (only the key can read the document's path)
and a `Planned` — `Block`, `Buffer`, `Subtree`, `Confirmed` or
`RemoveResult`. `run::on_plan` reads `buffer-text`, plans and posts.
`C-c C-v k` moved to the events seam too rather than reading line by line
(reversed in OB.20):
a named block's result may be anywhere in the file, so a line-by-line read
is not bounded either, and a posted edit is placed exactly as a run's
result is.

Deviations from the tests listed above, and why:
- *A key typed between the request and the plan is in the plan* is not
  tested. The plan runs as soon as the events actor takes the event, so a
  test cannot place an edit before it without a hook in the guest. The
  property is the same one the confirm already relies on (blocks named by
  key), and `confirm_carries_the_key_across_an_edit_made_while_the_prompt_is_open`
  covers that.
- *Fixed keypress work* is structural rather than measured: the harness
  has no fuel reading, and no babel key except tangle calls
  `run::whole_text` any more.
- The running sign is waited for through `async_landed`
  (`settle_signs`), which is the "without a keypress" proof. Posting a
  `none` to wake the editor was tried and removed: the test passes without
  it, because the run's own event wakes the editor.

**Measured: the whole-file plan does not fit one events call past about
17,000 lines.** Through the real component, `org-babel-execute-buffer` on
files of `n` blocks, 20 lines each:

| Blocks | Lines | Result |
|---|---|---|
| 100 | 2 041 | confirm in 2 ms |
| 400 | 8 161 | confirm in 7 ms |
| 800 | 16 321 | confirm in 10 ms |
| 900 | 18 361 | no confirm; the events instance is dead (a later request runs nothing) |

Natively the 900-block plan takes 3 ms, so the limit is fuel (wasm
instructions), not time. The harness's `plugin_status()` still read
`Healthy` after it; the loader's health is not updated on this hand-built
editor, so it was confirmed by the dead instance instead. That settles
OB.20: it is required.

### OB.18 — tangles are planned on the events seam ✅ *(plugin)*

`C-c C-v t` and `:org-babel-tangle` emit a request. The events seam plans
every target, checks every grant with `can-write-file` (all before any
write, as now), and posts the `write-to-file` effects and the echo. The
writes stay effects so an open target changes in place, undoably; the
executable bit still follows `document-saved`.

Tests:
- A 50-block tangle into 10 files writes every file, with nothing
  quarantined and no key pressed after the chord.
- A tangle with one disallowed target writes nothing (the existing test,
  now through the event).
- An open, modified target gets the tangle as one undoable edit.

Known limit, accepted: the editor applies each `write-to-file` with a
blocking open and save, as it does a `:w`. Making saves async is a host
change for every save, not babel's.

**As built.** The tangle is a planner request, `Planned::Tangle { file }`
(the key sends `doc.path()`, which only it can read), so the read is
OB.20's stepped one. `Stage::Tangle` feeds `tangle::Planning` a block at a
time, up to `PLAN_BLOCKS` blocks or `TANGLE_BYTES` (1 MB) of code a step:
noweb can make a block's tangled code far larger than the block.
`Stage::TangleCheck` asks `can-write-file` for `PLAN_BLOCKS` targets a step,
after `tangle::precheck` (nothing to tangle; a target that is the file
itself); `tangle::write` then builds every effect, moving each target's
text, and the planner posts them in one batch. `run::whole_text`, the last
read of the whole buffer on a key, is gone.

The review found the last step's grant checks one host call per target, a
tangle of thousands of targets in one call, and a batch of noweb-heavy
blocks unbounded in bytes; both are stepped as above. It also found
`:org-babel-cancel` dropping a pending tangle and saying it cancelled "a
run before it started": cancel now skips tangle plans.

Tests:
- `the_plan_in_steps_is_the_plan_in_one` (unit): every batch size, over
  interleaved targets, a late shebang, padlines and noweb.
- `a_twenty_thousand_line_file_tangles_in_steps` (fails on the key's
  read), `fifty_blocks_tangle_into_ten_files_in_the_background`,
  `a_refusal_after_hundreds_of_targets_writes_nothing` (450 targets, the
  last refused), `a_cancel_leaves_a_tangle_to_finish` (fails with cancel
  dropping it).
- Every tangle test now settles on the tangle's echo, which is posted
  after its writes. The open-target test is the undoable-edit one.

Found on the way, and fixed in its own commit: `C-c C-c` sent the cursor's
line, and text landing above the block before the plan read the buffer
moved it, so the plan ran whichever block was now on that line or said it
had moved. `editing_above_the_block_while_it_runs_still_lands_on_it` failed
about one suite run in three from it. The key now sends `BlockAt` (the
begin line, language and body hash), and the plan runs the block of that
language and body nearest where it was (`Index::near`); one whose body
changed is not run. Subtree sends its line's text and finds it within
10,000 lines (`line_near`); remove-result sends `BlockAt`. The four
"while it runs" tests now wait for the running sign, so they test what
they name; `a_block_moved_before_the_plan_reads_is_the_one_run` and
`a_block_changed_before_the_plan_reads_is_not_run` test the earlier window
(both fail on the line lookup).

The review of it found the key read lines with the `\r` a CRLF file keeps,
which `str::lines` on the events seam drops, so the body hashes would never
have matched; and that `C-c C-c` had never worked in a CRLF file, because
`#+end_src\r` is no end marker. Every key-side line read now drops it
(`a_block_in_a_crlf_file_runs`).

Known limits, accepted: the events seam has no buffer version, so identity
is by content. Two identical blocks closer together than twice the lines
landing above them in the milliseconds before the read can swap; a subtree
key on a blank line can find another blank; an earlier unterminated
`#+begin_src` makes a later block read as changed. Whether a result written
into a CRLF file keeps CRLF is not checked.

### OB.19 — export plans its blocks by the bench ✅ *(plugin)*

Export sizes each babel-planning step as `PLAN_LINES / lines` blocks
because a block's plan read the file several times. With OB.16 a step plans
over one `Parsed`, so the step is sized by the measured fuel per line
instead, and a large file stops taking one step per block.

Tests: the existing `a_file_too_large_for_one_call_is_exported_in_steps`,
plus the same file with 200 `:exports results` blocks.

**As built** (org, 2026-12-04). The 200-block file (40,000 lines, 500 KB)
failed before: no export, a fuel trap. The meter located three costs, not
one:

| Per events call, on that file | Before | After |
|---|---|---|
| a planning step | `Parsed::new` 70M + split 17M, every step | one read in babel's steps, then 200 blocks |
| a result's splice | split 17M + find 13M + `byte_at` 2 × ~16M | split + find 30M (67M at the bounds) |
| the last result's settle | the splice, then `reparse` | the splice; `reparse` is the next step |

- `planner::Reading`: babel's split-then-index steps for a walk that holds
  its own text. Export's `Eval::Planning` holds one over a clone of its
  copy (unchanged until the runs settle) and plans `PLAN_BLOCKS` a step.
- `Eval::Settled`: the last settle marks the run, the next step re-parses.
- `splice` maps positions to bytes from its line slices, and is bounded as
  `jobs::place` is (`FIND_LINES`, `FIND_BYTES`, `FIND_MARKERS`).
- A file past those bounds runs nothing for the export (checked in
  `Eval::Unread`, before the plan), exports the results it has and says
  so once. A file that grows past them as results go in keeps the rest of
  its old results, with the same note. The copy is parsed again only when
  a result went in.

The review found the bound checked only at the splice, after the blocks
had run, so a too-large file ran its programs for nothing; and the
re-parse ran when nothing had changed. Metering the bound it shares with
`place` at its bytes limit gave 84M at 100,000 lines, so `FIND_LINES` is
70,000 (60M at 1.4 MB, 65M at 2.5 MB).

Found on the way: the split step was bounded by bytes only, and a short
line costs up to 270 fuel besides its bytes. 1 MB of blank lines metered
at 283M, so a file with a long run of them trapped the planner's first
step and with it every running job. `split` now also stops at
`SPLIT_LINES` (60,000).

Tests:
- `a_file_too_large_for_one_call_runs_its_blocks_and_exports_in_steps`
  (fails before; exports in about 1.1 s after).
- `a_file_too_large_for_fresh_results_runs_nothing` (unit; fails with the
  check skipped), `a_file_too_large_for_fresh_results_exports_the_old_ones`
  (unit, the grown file; fails unbounded).
- `a_reading_in_steps_is_the_reading_in_one` (unit: past the split's line
  cap, its lines and blocks are the whole read's).
- `a_file_of_a_million_blank_lines_plans_in_steps`,
  `a_split_step_is_bounded_by_lines`, and the split equivalence test over
  line caps too (all fail with the cap off).

Known limits, not this slice's: export's own `chunks()` (at the start and
in the re-parse) and `Eval::Unread`'s split each walk the whole copy in
one call, about 33 fuel a byte on short lines, so an export of a file of
several MB can still trap whether or not it runs blocks.

### OB.20 — a plan too big for one call is stepped ✅ *(plugin)*

Required: OB.17's measurement puts the one-call limit at about 17,000
lines. The plan is a walk over self-emitted steps, as export's is: the
read of the file a chunk of lines at a time (cut at headlines, where no
block can continue), then the blocks a batch at a time, with the run's
state in guest memory between steps. A failure there kills the events
instance, which holds every running job and session, so the bound per step
must leave the budget wide margin.

Tests: the parked `a_twenty_thousand_line_file_plans_in_the_background`
(1,000 blocks, 20,401 lines; fails on `079a197`), the same for a tangle,
and a 100,000-line file.

**As built** (org, 2026-12-03). Fuel was measured, not inferred: a small
wasmtime 36 host with `consume_fuel` runs org's own `block.rs` built for
wasm at the plugin's `opt-level = "s"` (the events seam's trace records
`fuel_delta: 0`, so the host gives no reading). For 1,000 blocks in 20,401
lines the old read was 80M fuel of the call's 100M. Of that, 41M was the
inherited-header merge, 23M of it re-parsing babel's default header
string per block.

| Read of a file | Before | After |
|---|---|---|
| 20,000 lines of prose | 26.5M | 15.2M |
| 1,000 blocks in 20,401 lines | 80.5M | 34.4M |
| a line of prose, beyond the split | ~700 | ~130 |
| a block | ~55,000 | ~20,000 |

Splitting text into lines is ~11 fuel a byte however it is written (a
word-at-a-time scan saved 10%): wasmtime charges every wasm operator,
`local.get` included.

What changed:
- `block.rs`: `Index` (what a read finds, owned), `IndexBuild` (the read,
  resumable at any line: keywords pass, then blocks pass with the
  headline stack), `Parsed` = lines + `Cow<Index>`. `Parsed::new` is one
  step with no limit. The header merge parses each distinct
  `(header-args, header-args:<lang>)` inheritance once and shares it with
  every block that adds nothing; babel's defaults are parsed once;
  `keyword_value` no longer allocates; a first-byte test skips prose.
- `planner.rs`: the plan as stages kept in guest memory (split 1 MB, read
  20,000 lines, order / check / plan 200 blocks a step), text and lines
  held together by `self_cell` (new dependency: rebuilding the lines each
  step costs ~67 fuel a line of the file). Claims are checked again in the
  call that makes them, since two plans of a buffer now interleave.
  `:org-babel-cancel` drops the buffer's plans.
- `run.rs`: `expand` is `Expansion`, linear (it was quadratic in
  `order.iter().any`) and resumable a root at a time.
- `C-c C-v k` is back on the key, reversing OB.17's move. On the events
  seam it computed an edit from a copy that could be stale when the edit
  landed, and stepping would have widened that window. The key reads the
  block and what follows it with `get-text-range`, doubling the window
  until the result's end is inside it (capped at 8,192 lines). A result
  the key cannot see (a named block's, elsewhere; or one past the cap)
  goes to the events seam in one call, only for a file of at most 25,000
  lines and 2 MB; past that the key echoes that the file is too large to
  search.

The review then found per-call work still proportional to the file or
the run, and the slice bounds it:
- the subtree's bounds (`SubtreeSearch`), the confirm's keys packed and
  unpacked, the block under `C-c C-c` (`Index::block_containing`, not a
  line scan), a long `:var` chain (`Expansion` is an explicit stack,
  walked a budget at a time), the search for a block's `#+end_src` and the
  headline walk (a line at a time in the read), and a very long line (the
  split looks at a window and cuts after its last newline);
- the start: serializing the run for `EV_RUN` cost more than 10,000 fuel
  a block (10,000 blocks trapped before a claim was made). `EV_RUN` and
  `on_run` are gone; the planner calls `start_next`, the same instance.
  Claims are made 200 a step, one plan of a buffer at a time (20,000 in
  one call fit the fuel but held the events instance 1.9 s, against a 5 s
  deadline);
- the cancel: the key listed the buffer's claims to count them, which at
  20,000 was more than the key's fuel, so it emitted nothing and the run
  went on. The key now only sends; the events seam counts from what it
  holds and echoes. Releases (cancel, `not_started`, the load's sweep) go
  through a queue deleting 200 a step; runs are moved into it and their
  keys made as deleted. While it is not empty a plan neither reads the
  running blocks nor claims, so a queued delete never takes a newer
  claim. The last step posts nothing, which is what wakes the editor to
  clear the signs (a decoration refresh alone does not).

A second review found three more, fixed:
- which blocks are running was read from every claim of the buffer in
  one call, so a plan started beside a 20,000-block run would trap. It is
  read 1,000 claims a step; a plan reads again before claiming only if
  another plan has finished claiming since (`CLAIMS_MADE`);
- `Parsed::key` searched a block's twin group for its place, quadratic
  over thousands of identical anonymous blocks; the read records each
  block's rank;
- the split looked at a long line twice, once while searching for its
  newline and again splitting it; what earlier steps looked at is known to
  hold no newline.

Known limits, not taken (each needs input far from real files):
- one block of hundreds of thousands of lines is read whole in a step;
  the key reads a block longer than its 8,192-line cap whole;
- a `:var` chain checks `scheduled` linearly, so a chain of ~20,000
  blocks overruns a step;
- plans of every buffer wait while any buffer's claims are being let go
  of (about a second for 20,000);
- a nested `#+begin_src` (malformed) is one block from its outer begin,
  where `src_bounds_at` saw the inner one.

Tests:
- block unit: `the_read_in_steps_is_the_read_in_one` (every step size
  over `NESTED` plus twins and an unterminated block; caught a headline
  stack cleared between steps).
- planner unit: `the_split_in_steps_is_the_split_in_one` (`\r\n`,
  multibyte, no final newline, at step sizes 1, 2, 3, 7).
- `a_long_var_chain_is_ordered_in_steps` (5,000 blocks, step size 3),
  `the_subtree_search_in_steps_is_the_search_in_one`.
- integration:
  - `a_twenty_thousand_line_file_plans_in_steps`;
  - `a_twenty_thousand_block_run_starts` (20,000 identical blocks:
    claims, signs, cancel; fails with the releases in one call, and with
    no wake after the last);
  - `a_second_run_of_the_same_blocks_is_refused` (fails without the
    recheck before claiming);
  - `a_subtree_of_a_large_file_plans_in_steps`,
    `a_block_at_the_end_of_a_large_file_plans_in_steps`;
  - `remove_result_takes_a_result_longer_than_the_key_reads` (failed
    with the window cap answering "no result");
  - `a_file_too_large_to_read_in_one_call_plans_in_steps` (12 MB, 4,000
    blocks: fails with the read and split each in one step);
  - `the_yes_to_a_large_file_starts_its_run` (claims, signs, cancel);
  - `remove_result_takes_a_long_result_whole` (fails with the window's
    growth off);
  - `remove_result_finds_a_named_result_away_from_its_block`;
  - `a_named_result_in_a_very_large_file_is_left_with_a_reason`.
- The tangle's large-file test moves to OB.18, which moves the tangle.

**Found on the way, for OB.22.** Writing a result reads every block of the
file (`jobs::place`, one call on the events seam), and so do the running
signs (`jobs::running_signs`, on the decorations seam's 1G budget). A
block-dense file of about 5,000 blocks traps the events seam on its first
result (seen in the probes at 5,000 and 10,000); the signs reach the
decorations budget at a few tens of thousands.

### OB.22 — a result is written, and a sign placed, without reading every block ✅ *(plugin)*

`place` and `running_signs` find one block by key, and do it by reading
every block in full: header merges, bodies, names. A key needs much less:
a named key, the first block under that `#+NAME:`; an anonymous one, the
language and body hash of the blocks that could be its twins. Find the
block from the keyword pass and a light scan of `#+begin_src` lines, then
read that one block whole. The read stays one call, since the edit must be
worked out from the text it lands on (design §5.5), so a file past what one
call can read is refused with an echo, not trapped.

Tests: a result written into a 100,000-line block-dense file; signs on the
same; the fuel of `place` on the 20,000-line file measured before and
after.

**As built.** `block::find_by_keys(lines, keys)` answers what
`Parsed::new(lines).find(key)` does for each key. Fuel per call, in the
plugin's wasm, split included:

| File | full read | find |
|---|---|---|
| 20,000 lines, 1,000 blocks | 35M | 12M |
| 60,000 lines, 20,000 identical blocks | 220M | 58M |
| 99,000 lines, 33,000 blocks | 430M | 102M |

Getting there took more than skipping header arguments: a first cut that
only did that cost 280M on the last file. Every byte- or char-wise helper
costs tens of fuel a byte at the plugin's `opt-level = "s"` (`opt-level =
3` saves only 15%), so:
- `starts_with_ci`, a byte loop, replaces `eq_ignore_ascii_case` in the
  marker and keyword tests (about a quarter of the fuel; the planner's read
  gains too);
- `keyword_initial` tells a line which `#+` test it could pass from the
  byte after `#+`, so each line meets at most one;
- `lang_of` takes an ASCII fast path, `split_whitespace` only on non-ASCII;
- only a key's languages are hashed, only a key's hashes grouped (by a
  `Prehashed` map: an FNV hash is its own hash), and names are read only
  for those, or when a key is a name.

A word-at-a-time newline search was tried and was slower: its bounds checks
cost more than it saved. memchr saves 20% of the split; not taken.

The 100,000-line block-dense target is not met in one call: the split and
the find cost about 360 fuel a line and 1,200 more a `#+` line. `place`
reads at most `FIND_LINES` = 100,000 lines, `FIND_BYTES` = 3 MB and
`FIND_MARKERS` = 20,000 `#+` lines, counted by `markers_within` before the
find (`lines_within` stops splitting at its bounds, so a larger file costs
no more than one at them). The worst file within all three, measured, is
about 60M plus the count. (OB.19 metered the bytes bound too: a file of
named blocks with results at 100,000 lines was 84M, so `FIND_LINES` is
now 70,000, about 65M.) A first cut bounded lines alone, at 50,000, which
the review caught refusing a long prose file the full read could handle;
bounding the markers separately lets prose through. Past a bound the result
is refused with an echo and the output kept in `*org-babel*`. The running signs read ten times as much on
the decorations seam's ten times larger budget. The export's `splice` uses
the same find, unbounded: it edits its own copy, and its size is OB.19's.

What would lift the bound is a host call reading a line range (`place`
needs only the block and its result), an ABI change this series does not
make.

Tests:
- `finding_by_key_is_the_full_reads_find`: every key of a fixture (shared
  names, twins, escapes, a named result elsewhere, Unicode indentation and
  whitespace, an unclosed block), each also with a stale twin count, found
  by both reads; fails with the last name winning, and with a body hashed
  unescaped;
- `the_byte_compare_is_eq_ignore_ascii_case` (every ASCII byte against
  every pattern byte), `the_language_is_the_first_word_unless_an_argument`;
- integration: `a_result_is_written_into_a_file_of_nine_thousand_blocks`
  and `a_running_sign_is_placed_in_a_file_of_eighty_thousand_blocks`, each
  failing on the full read; `a_result_is_written_at_the_end_of_a_long_file_of_prose`
  (60,000 lines, failing with the lines bound at 50,000);
  `a_result_too_large_to_place_is_kept_in_the_output`.

Not taken from the review: `buffer_text` copies the whole buffer before the
bound can refuse it (no host call reads less); the signs of a buffer past
their bound are silently absent; `results_extent` and `find_results` scan
to the end of the file for an unclosed result, which the bounds already
cap.

### OB.21 — `PluginBudget::grammar`'s stale comment ✅ *(lattice)*

The rustdoc on `PluginBudget::grammar()` still describes a strike count
that `Quarantine::trip` says was removed. Correct it to what a trap does.

**As built.** The rustdoc said a trap made "the contribution a no-op with
a warn" and that "one overrun costs that call rather than the plugin". It
now says what the code does: the trampoline returns
`CommandError::Plugin`, trips the instance's `Quarantine`, `PluginCrashed`
fires once, and every later grammar call answers "plugin quarantined"
until `:plugin-reload`; hence the generous deadline, and file-sized work
on the events seam in steps. Slice IDs in the paragraphs touched were
dropped. Comment only: rustdoc and fmt are the gates.
