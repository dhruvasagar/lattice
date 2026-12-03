# Org babel — running source blocks, tangling, and blocks that talk to each other

> **Where the code is.** The babel *feature* lives in
> [`lattice-org-plugin`](https://github.com/dhruvasagar/lattice-org-plugin), a **separate repository**,
> as one mode (`org-babel-mode`). What lives in *this* tree is the generic
> host changes it forces (§4): option-bound **process** grants, option-bound
> grants that read a **list**, an events-seam path for **effects**, a whole-file
> `write-to-file` anchor (§7) and, last, **stdin** on jobs (§6.3). Org is their
> first consumer, not their owner — any user-installed plugin can use them.

Sequencing and status: [`slice-plans/org-babel.md`](../operations/slice-plans/org-babel.md). User documentation: [`org.md`](../../user/org.md)
and the plugin's own `doc/org.md`.

This reverses a cut. [`org-mode.md`](org-mode.md) §8 lists "babel / source
execution" as *out*, and §5.4 lists "source blocks (no babel)" among the
`C-c C-c` contexts with no arm. The cut was made because a user-installed
plugin could not run a program at all (`proc:spawn` is bundled-only); §4 is
the answer to that, and it is the reason the feature is now buildable.

## 0. Ownership — the host lends mechanisms, `org-babel-mode` owns babel

**Everything that is babel lives in `lattice-org-plugin`, inside one minor
mode, `org-babel-mode`.** The host's share is exactly the six generic
mechanisms in §4, §6.3 and §7, and each must be justifiable without the word
"org" (a REPL plugin, a test runner or a dotfiles manager would use the same
one). Nothing else crosses into lattice.

What the mode owns, all declared by the plugin:

- **Its own keymap layer.** Every babel chord — `<C-c><C-c>` in a src block
  and the whole `<C-c><C-v>` prefix — is bound at
  `KeymapLayer::MinorMode(org-babel-mode)`, never at `Builtin` and never in
  `org-mode`'s major layer. The layer sits above org's major, so babel's
  `C-c C-c` sees the key first and returns `Effect::Declined` outside a src
  block, falling through to org's dispatcher (§5.4).
- **Its activation.** An `ActivationPolicy` naming org's major mode, and an
  entry in the manifest's `default_modes` (an unlisted minor registers and
  never activates). Toggled by `org.babel.enabled`; turning it off removes
  the layer, the commands' effect and the decorations together. The switch
  is the host's, declared in the manifest's `mode_gates` (OB.3b,
  [`plugin-manager.md`](plugin-manager.md)): the plugin cannot disable its own
  default mode without racing the loader's `org.enabled` gate.
- **Every action handler body** — run, execute-buffer/-subtree, tangle,
  remove-result, cancel, the confirm's yes-action — registered as plugin
  actions bound to the mode's own `ActionId`s, and every `:org-babel-*`
  ex-command.
- **Every option** under `org.babel.*` (`enabled`, `confirm`, `languages`,
  `tangle-directories`, `min-lines-for-block-output`, `max-output-lines`).
- **Its events-seam handlers** (`job-output`, `job-finished`), its
  decorations (the running sign), its `*org-babel*` output buffer, its
  store keys, and its `:help org-babel` page.
- **Its code**, in its own modules (`src/babel/…`), not grown into
  `lib.rs`; its tests in the plugin repo; its user documentation in the
  plugin's `doc/`.

**The acid test**, the same one org itself passed: babel lands with **zero
`Editor::` methods, zero host `Action` variants, no `BufferKind`, no `Lang`
arm and no babel-specific code in lattice.** A host slice that would need an
org- or babel-shaped name is the wrong host slice.

## 1. The files have another reader

As with habits, these are the user's own org files and emacs opens them too.
So the source block, its header arguments and its `#+RESULTS:` block are
**byte-compatible with org-babel**, or the feature is a regression:

```org
#+NAME: disk
#+begin_src sh :results output :dir ~/src
	df -h .
#+end_src

#+RESULTS: disk
: Filesystem  Size  Used Avail Use% Mounted on
: /dev/disk1  460G  210G  250G  46% /
```

Same `#+NAME:`, same header-argument grammar (`:results`, `:dir`, `:var`,
`:tangle`, `:noweb`, `:session`), same `#+RESULTS:` shapes (`: ` lines, an
org table, an `#+begin_example` block for long output), same property
inheritance (`#+PROPERTY: header-args:sh :dir ~/src`, a headline's
`:header-args:` drawer). A block run here must produce a result emacs leaves
alone, and a result emacs wrote must be one lattice replaces cleanly.

**Not byte-compatible, deliberately:** nothing. Where lattice cannot do what
babel does (§7), the header argument is refused with a message, not
reinterpreted.

## 2. What the user does

| chord / command | does |
|---|---|
| `C-c C-c` in a src block | run it, replace its `#+RESULTS:` |
| `C-c C-v b` · `:org-babel-execute-buffer` | run every block in the buffer, in order |
| `C-c C-v s` · `:org-babel-execute-subtree` | run every block under the current headline |
| `C-c C-v t` · `:org-babel-tangle` | write every `:tangle` block to its file |
| `C-c C-v k` · `:org-babel-remove-result` | delete the block's `#+RESULTS:` |
| `:org-babel-cancel` | kill the running block(s) in this buffer |

The `C-c C-v` prefix and its letters are emacs's (`org-babel-key-prefix`).
Ex-commands are dashed and namespaced, per the naming rule.

**Running is asynchronous and visible.** `C-c C-c` returns at once; the
block's `#+begin_src` line gets a **gutter sign** (`org.babel-running`, through
org's existing `signs` and `decorations` seams) so the user sees *which* block
is working, and the output lands in `#+RESULTS:` when the job finishes — without
a keypress, because job events ride the plugin's event actor (lighthouse
§3.0). A sign and not end-of-line virtual text, which this fragment first
said: the decorations seam carries gutter signs only, and a virtual-text seam
would be a sixth host mechanism (§0) for a status marker. The gutter column
is already reserved, so the sign appearing shifts nothing. The pending marker is deliberately **not a buffer edit**: an edit would
be an undo step that leaves `: running…` behind when undone, would dirty the
file, and would be saved into what emacs reads if the user saved mid-run. The
result is one edit and one undo step. A block that is already running is not
started twice; `C-c C-c` on it echoes that it is running and how to cancel.

**Nothing runs without consent, twice over.** A language runs only if the
user configured it (§3), and each run asks `Run sh block "disk"? (y/n)` —
emacs's `org-confirm-babel-evaluate`, default on, an `org.babel.confirm`
option to turn it off. The prompt is the host's `effect.confirm`; `y`
dispatches a registered run action carrying the block's **key** (§5.3), not
its position — the user may edit while the prompt is open. The key travels
packed in ONE argument slot, because confirm args are truncated to the
action's declared arity. `execute-buffer` / `-subtree` ask once for the run
(`Run 4 blocks (sh ×3, python)? (y/n)`), not once per block. With
`org.babel.confirm = false` the prompt is skipped entirely and the run action
is invoked directly.

## 3. Configuration — the languages table

Emacs needs two things before a block runs: the language loaded
(`org-babel-load-languages`) and an interpreter on the path. Lattice
collapses them into one table, because here the table is also the
permission (§4):

```toml
[org.babel]
confirm = true
tangle-directories = ["~/dotfiles", "~/.config"]

[[org.babel.languages]]
name    = "sh"            # the word after #+begin_src
command = "sh"            # program, on PATH or by path
args    = ["{file}"]      # {file} = the block body, written to a script
ext     = "sh"

[[org.babel.languages]]
name    = "python"
command = "python3"
args    = ["{file}"]
ext     = "py"
value   = "python"        # see §5.2 — a built-in value wrapper
```

The default is **empty**: a fresh install runs nothing. `C-c C-c` on a block
in an unconfigured language answers
`org: no babel language "python" — add it to org.babel.languages`, never
silence. A language named but whose `command` is missing from `PATH` fails as
the job's outcome, with the spawn error in `#+RESULTS:` (§5.3).

`{file}` is the only placeholder in v1. The body is written to the plugin's
private data directory — the guest writes `/data/babel/<uuid>.<ext>` over
WASI, and `data-dir()` returns the matching host path that is substituted;
neither needs an `fs:` grant. **The write and the spawn happen in org's
events seam, not in the `C-c C-c` action:** a grammar action runs on the
host's synchronous linker, where a WASI filesystem call panics inside
wasmtime-wasi, and doing file I/O there would put it on the keystroke path
anyway. The action claims the block and hands org's own `on-event` the run
request (`emit-event`, the clock's route); the events seam writes the script
and calls `spawn-process`. A `new-uuid` name keeps concurrent jobs apart.
A script file and not `-c BODY` because it has no argument-length ceiling,
keeps the body out of `ps`, and is what babel itself does for most languages.
The file is deleted on `job-finished`, and `/data/babel/` is swept in
`register-events` so a crash or unload leaves nothing behind for long.

`:dir` is tilde-expanded and must be a directory (`spawn-process` refuses
otherwise). It is **not** checked against an `fs` grant: it is a working
directory, not a write, and the program can reach anywhere the user can
regardless — pretending otherwise would be a guarantee the design does not
give.

Two records may share a `command` with different `args` (`python3` for
`python` and for `jupyter-python`); the grant is the set of commands, and
`args` are not checked — a block body is arbitrary code already, so checking
arguments would narrow nothing.

**Editing the table reloads the plugin** (PMF.4, because the grant changed),
and a reload drops the `PluginState` that owns its jobs — so running blocks
and sessions are cancelled. Their blocks keep their old results; the echo
area says why.

## 4. The host change: grants that come from the user's config

This is lattice's half, and it is generic.

**Today.** `fs:write:{org.directory|~/org}` is an *option-bound* grant
(PMF.8): the path the plugin may write is read from an option in the
plugin's own namespace, re-read whenever the grant is built, and a change to
it reloads the plugin (PMF.4). The plugin cannot set that option itself
(PMF.5) — only the user can. But it binds **one path**, and `proc:spawn` is
not option-bindable at all: it is bundled-only, so a user-installed plugin
cannot run anything.

**The change has two parts, one mechanism.**

1. **Option-bound grants may read a list.** `{org.babel.tangle-directories}`
   names a `list<string>` option; each entry becomes one `FsGrant`. The
   existing scalar form is the one-element case. Each entry is reported as its
   own resolved grant naming the option, and a list that gains or loses an
   entry counts as a moved grant (PMF.4 reload). This is what lets tangling
   write outside `org.directory` without granting the plugin the whole disk.
2. **`proc:spawn:{option:field}` — an option-bound process grant.** The option is a
   list of records (the config seam's structured `schema-node`s already carry
   lists and records; `[[org.babel.languages]]` is that shape in TOML); the
   host reads each record's `command` field and grants spawning **exactly
   those programs**. `spawn-process` checks `command` against the set,
   host-side, in the call itself (where the `proc_spawn` check already sits —
   so it holds on the synchronous grammar seam too), and refuses anything else
   with an error naming the option. A user-installed plugin may declare it;
   the tier rule becomes "unbound `proc:spawn` is bundled-only".
   **It follows only a value the user wrote** — a config file, `init.rs`, or
   `:set` — never the default the plugin registered for the option. A
   directory grant may follow its default because the manifest states it in
   its own template (`{org.directory|~/org}`), visible before load; a process
   grant has no template default, and a plugin whose registered default listed
   `sh` would otherwise grant itself a shell. An option still at its registered
   default therefore grants no program, and is not remembered across a reload.
   A remembered value carries whether the user wrote it, so a directory grant
   bound to the same option cannot launder the default into a program either.
   (Both found by a security review during OB.2; pinned by
   `a_plugins_own_default_never_grants_a_program` and
   `a_default_remembered_for_a_directory_grant_is_no_program`.)
3. **Effects from the events seam.** `on-event` returns nothing, and the
   events world imports no effect sink — so a job that finishes on the events
   actor has no way to write `#+RESULTS:` (nor to read the buffer — item 4).
   The addition is a `host-services` import,
   `post-effects(effects: list<effect>)`, which hands the effects to the
   host's inbound path — the same one that wakes the actor off-keystroke, so
   the result paints without a keypress. Additive: no existing guest changes,
   and it is wired on both linkers like the rest of `host-services` (a guest
   importing it against an unwired linker fails instantiation outright). It is
   chosen over making `on-event` return `list<effect>` because that is an ABI
   break for every events guest for a capability most do not use. Effects
   posted this way pass the same capability checks as returned ones — a
   refused write is shown as a warning, as from a command — and `err` means
   only that no sink was wired.
4. **Reading the buffer back (OB.3c).** The same actor has to see the
   buffer as it is *now* to find the block and its `#+RESULTS:` — and it has
   no `document`. This fragment first said `source-line` would serve; it
   does not, because `source-line` answers only for a document a multibuffer
   view owns, and an org buffer is nobody's excerpt. The addition is
   `host-services.buffer-text(buffer) -> option<string>`: the whole text, one
   crossing, **readable only while one of the calling plugin's own modes is
   active on that buffer**, and only a mode scoped to buffers (`majors` or
   `manual`) counts. A `global` or `universal` mode is on in every buffer,
   so it would make the gate read everything, a hole review found. The gate
   is the reach the user already gave by turning the mode on, and it is
   generic — a REPL, a test runner or a
   formatter that finishes asynchronously needs the same read of the buffer
   it runs in, and none of them should read what the user has open
   elsewhere by guessing ids. The host learns which modes are active from its
   published render state (a frame stale at worst) and which plugin owns a
   mode from the modes it accepted at load. Rejected: finishing on the
   grammar seam through `invoke-command` (it runs against the *focused*
   buffer, so a result could not land once the user moved on), and a
   track-range-relative edit effect (org-shaped, and still blind to the
   existing `#+RESULTS:` extent).

Org's manifest gains:

```toml
capabilities = [
	"fs:write:{org.directory|~/org}",
	"fs:write:{org.roam-directory|~/org-roam}",
	"fs:write:{org.babel.tangle-directories}",
	"proc:spawn:{org.babel.languages:command}",
	"state:write",
]
mode_gates = { "org-babel-mode" = "org.babel.enabled" }
```

**What this protects and what it does not — said plainly.** The allowlist
bounds *which programs* run, not *what they do*: granting `sh` grants
everything `sh` can do, and a block body is arbitrary code by definition. The
real guarantees are (a) nothing runs until the user writes a language entry,
(b) the plugin cannot write that entry itself (PMF.5's rule, extended to the
new grant), (c) the grant is visible in `:plugins` like every other, and
(d) each run is confirmed unless the user turned that off. That is the same
trust emacs asks for, made explicit and default-off.

**Paramount goals.** Protects #2 (extensibility): a capability any external
plugin can use — a REPL plugin, a test runner — rather than an org special
case, and it closes the gap that forced the original cut. Protects #4
(asynchronicity): execution rides the existing `spawn-process` job, so
nothing about babel blocks the actor or the UI thread.

## 5. Execution

### 5.1 Finding the block and its arguments

The tree-sitter `block` node covers every `#+begin_X`; babel acts when
`name` matches `src` case-insensitively. The first `parameter` is the
language (the same anchor `injections.scm` already uses); the rest are
header arguments, parsed as `:key value…` pairs. Effective arguments are
merged in babel's order, later wins: built-in defaults → `#+PROPERTY:
header-args` → `header-args:<lang>` → the headline's `:header-args:` drawer
(inherited) → the block's own line. Pure guest-side text work, done on the
events seam (§5.5).

### 5.2 `:results`

Two axes, as in babel. **Collection:** `output` (what the program printed)
or `value` (the value of the last expression). **Insertion:** `replace`
(default), `append`, `prepend`, `silent` (echo only), `none`. **Format:**
`verbatim` (`: ` lines, or `#+begin_example` past
`org.babel.min-lines-for-block-output`, default 10 like emacs), `table` (the
output parsed as rows), `raw`, `drawer`, `code`.

`value` needs the body wrapped so the last expression is printed — babel
does this per language in elisp. Here it is a **named built-in wrapper**
selected by the language entry's `value` field (`python`, `ruby`, `node`,
`sh`); a language with no wrapper treats `value` as `output` and says so
once in the echo area. **Default collection is `output`** when the language
has no value wrapper, and babel's `value` when it does — the one place
lattice's defaulting is narrower than emacs's, and it is refused-visibly
rather than guessed.

### 5.3 Results, and the block that moved

The job reports output as batched lines and then one `job-finished`
(lighthouse §3.0). The events seam accumulates the lines per job id — capped
at `org.babel.max-output-lines` (default 10 000; past it, a final
`… N lines truncated` line) — and, on finish, posts (§4, part 3) one
`effect.apply-edit` that replaces the `#+RESULTS:` block.

**The buffer may have changed in between** — the user kept typing, or ran
another block above this one. So the result is never written at a remembered
line. Each run records a **block key**: the `#+NAME:` when there is one,
otherwise the language plus a hash of the body as it was when the run
started, plus the line it was on as a tie-breaker between identical blocks.
At finish the events seam re-reads the buffer (`buffer-text`, §4), finds the
block by key, computes the current `#+RESULTS:` range, and edits exactly
that. If the block is gone or its body changed (no key match), the output
goes to `*org-babel*` (an output buffer, `output-append`) and the echo area
says so, naming `:org-babel-output`; nothing is written to the org buffer.
The output buffer is never opened unprompted — a run finishing in the
background does not rearrange the window being typed in. Never an edit at a stale
offset.

**The outcome string is shown, not parsed.** `job-finished` is `ok` or an
`err(string)` — a non-zero exit, `"cancelled"`, and a program that could not
start all arrive as strings. Babel treats the first two alike (output
written, status echoed) and the third as an error whose message *is* the
result, which needs no parsing either: whatever output arrived is written,
and the `err` text is echoed verbatim. A structured exit status is not
needed for anything this fragment specifies.

**Job state crosses seams through the plugin store, not a `thread_local`.**
The grammar seam starts the job; the events seam hears it finish. They are
separate instances, so the job → (buffer, block key, merged arguments) map
is written with `state:write` at spawn and read at finish.

**A failing program is a result.** Non-zero exit: the output is written as
usual and the echo area names the status; `#+RESULTS:` is still replaced, as
babel does. stdout and stderr arrive interleaved (the host does not separate
them) — v1 accepts that and notes it; babel's separate error buffer is a
follow-up if it proves wanted.

### 5.4 `C-c C-c` is an arm on babel's mode, not a branch in org's

Per [`org-mode.md`](org-mode.md) §5.4 and the "a feature set is a mode"
rule: `org-babel-mode`'s layer binds `<C-c><C-c>` *above* org's major layer
and returns `Effect::Declined` outside a src block — exactly the shape
`org-table-mode` already uses. Org's `ctrl_c_ctrl_c` does not grow a
src-block branch, and org's major mode binds no babel chord at all. Babel is
`org.babel.enabled` (default on — inert anyway until a language is
configured). Ownership in full: §0.

`C-c C-c` is shared (table, checkbox, headline, babel), so declining is
right for it. The `<C-c><C-v>` prefix is babel's alone and its chords never
decline.

### 5.5 The key starts the work; the events seam does it

**Nothing a key does in babel grows with the file.** A grammar-seam call
runs while the editor waits for it, on a Reflex budget of about one frame
(`PluginBudget::grammar`, [`plugin-host.md`](plugin-host.md) §7). Planning a
run is not that size: it reads the whole buffer, merges every block's
header arguments, expands noweb, resolves `:var` and keys each block. Done
on the keypress, it was paid in typing latency. On a file of a dozen blocks
it also ran the grammar instance out of fuel. A trap quarantines that
instance, and every org key with it, until a reload.

So every babel key does a fixed amount of work and hands the rest to the
events seam:

| Key | On the keypress | On the events seam |
|---|---|---|
| `C-c C-c` | is the cursor in a src block? A line-at-a-time scan bounded by the nearest headline. Declines outside one (§5.4) | the plan, then the confirm or the run |
| `C-c C-v b` / `s` | nothing but the request | the same |
| the confirm's `y` | nothing but the request | the blocks found again by key, then the run |
| `C-c C-v t` | nothing but the request | the tangle plan, the grant checks and the writes (§7) |
| `C-c C-v k` | the edit, from the block and what follows it, read a window at a time with `get-text-range` until the result ends | a result the key cannot see (a named block's `#+RESULTS: <name>` elsewhere, or one longer than the 8,192 lines the key reads): found and removed in one call, for a file small enough to read in one |
| `:org-babel-cancel` | nothing but the request | the plans dropped, the jobs and sessions stopped, the claims let go of, and the echo saying what stopped |

The request is one plugin event naming the buffer, the cursor line and the
command. The events seam reads the text with `buffer-text`. It posts what a
key would have returned: the confirm, the run request, the tangle's writes,
the echo. A posted effect reaches the screen without a keypress (§4, part
3), so nothing waits for the next key.

**The plan reads the buffer as it is when the plan runs**, a moment after
the key. A key typed in between is in it. That needs no new rule: a run's
blocks are named by key (§5.3), so a moved or edited block is found again or
refused, as it is when the confirm is answered later.

**Planning is linear in the file.** The document is parsed once per plan,
and every step (the confirm's keys, the running check, noweb, `:var`, the
tangle) reads that parse. The events seam's budget is ten times the
keypress's, not unbounded. A trap there would end running jobs and
sessions, which is worse than losing the keys. A quadratic plan would only
move the cliff further out.

**A plan is stepped, always**, the way export is
([`org-export.md`](org-export.md) §7). Fuel is per call, so a plan done in
one call has a file size past which it traps, and a trap on the events seam
ends the running jobs and sessions. Measured through wasmtime at the
plugin's own `opt-level`, one call's 100M fuel held about 17,000 lines of a
block-dense file: splitting the text costs about 11 fuel a byte, reading a
line of prose about 130, and reading a block about 20,000 (its header merge
most of that). So a plan does a bounded share per call and emits an event
to itself for the next: split the text, about 1 MB a step and never more
than 60,000 lines (a line costs up to 270 fuel besides its bytes, so 1 MB
of blank lines was 283M); read it, about 20,000 lines a step; order, check and plan the blocks, 200 a step. Each step
is a few percent of the budget, so the size of the file sets how many steps
there are, not what any one costs. A 12 MB file of 4,000 blocks is tested;
its split alone is more than one call's fuel.

**A run's size is bounded per call the same way.** Every block a run holds
costs thousands of fuel wherever it is touched, so a run of thousands of
blocks is never handled in one call either. Its blocks are claimed a few
hundred a step (a claim is a store write: 20,000 in one call held the
events instance for 1.9 s, and at 50,000 would pass its 5 s deadline).
They are handed to the jobs side as they are, not serialized: the planner
and the jobs side are one instance, and serializing a run cost more than
10,000 fuel a block. A cancel, a run that does not start and a load's sweep
let go of claims a few hundred a step through one queue; while it is not
empty no plan reads the running blocks or claims, so a queued delete never
takes a claim made after it, and the last step wakes the editor to clear
the signs. Plans of one buffer claim one at a time, so a plan's check for
running blocks, made when it starts to claim, holds until it is done.
`:org-babel-cancel` counts what it stops on the events seam, from what that
side holds, not on the key: listing a large run's claims was more than a
key's fuel, and the cancel then silently did nothing.

The text and its lines stay in guest memory between steps. The lines borrow
from the text, which safe Rust can only hold together through a
self-referential cell (`self_cell`); rebuilding the lines each step instead
costs about 67 fuel a line of the whole file, a step cost that grows with the
file again.

The read in steps and the read in one go are the same code, the second being
one step with no limit, and a test reads a fixture at every step size and
compares.

**Finding one block by key reads no block in full.** Writing a result and
drawing the running signs each need a few blocks, not the index: a key is a
name, or a language and a body hash (§5.3), and neither needs header
arguments, which are most of a full read's cost. One pass pairs every
`#+begin_src` with its `#+end_src` exactly as the full read does, a byte
test telling each line which marker it could be; only the blocks a key
could name are hashed or have their names read, and only those found are
read whole. A test asks both reads for every key of a fixture, stale twin
counts included, and compares. Measured in the plugin's wasm, the find costs
a third of the full read on a 20,000-line file and a fifth on one that is
nothing but blocks, where the split and the marker tests are what is left:
about 360 fuel a line, and 1,200 more a `#+` line. A result is still
written in one call, for the reason the next paragraph gives, so `place`
reads a file of at most 70,000 lines, 3 MB and 20,000 `#+` lines (about
65M at worst, measured on a file of named blocks with results; at 100,000
lines that file was 84M. The markers are counted first, for a few fuel a
line). Prose
costs it little, so a long journal with a few blocks is read whole; past a
bound it says so and leaves the output in `*org-babel*`. The signs, on the decorations seam's ten times larger
budget, read ten times as much.

**What may be stepped is what names no line.** A plan posts a confirm,
an echo, claims and a run: blocks named by key, found again where they are
when used (§5.3). So the copy a plan read going stale over its steps is as
harmless as a key typed just before the plan. An edit is the opposite: it
names lines, and the events seam cannot check them against the buffer as it
is when the edit lands. So an edit is worked out and posted in the call
that read the text, as a run's result is, and `C-c C-v k`, whose edit the
key can work out from the lines it can see, does it on the key. Only a
result the key cannot see (a named block's, away from it, or one longer
than the most the key reads) needs the whole file, and that goes to the
events seam in one call, for a file up to 25,000 lines and 2 MB, whose
split and scan together stay under half the budget; past that the key
says the file is too large to search, rather than trap.

## 6. Cross-block features

### 6.1 `:var`

`:var x=disk` binds `x` to the **result** of the block named `disk`;
`:var n=5`, `:var s="text"` bind literals; `:var t=tbl` binds a named org
table as a list of rows. The value reaches the program as a prelude
generated into the script file — a per-language assignment (`x='…'` for sh,
`x = [...]` for python), from the same built-in table as the value
wrappers. A language with no prelude support refuses `:var` by name.
The prelude is a readable literal, not an encoding, because a tangled file
keeps it. Escaping in one encoder is what keeps a value inside its literal
(`#` too, for ruby's `#{…}`).

**A referenced block's result is read from its `#+RESULTS:`**, not re-run,
unless that result is absent — then it is run first, and the referring block
waits. Dependencies are a chain of jobs driven by `job-finished`, with
cycle detection over names; the running decoration shows on each block
in the chain as it runs.

### 6.2 noweb

`:noweb yes` expands `<<name>>` in the body to the body of the block named
`name` (recursively, cycle-checked) before running or tangling; `<<name()>>`
expands to its result. Pure text, guest-side. `:noweb tangle` / `no-export`
follow babel's meanings for when expansion applies.

### 6.3 `:session`

A session is a long-lived interpreter that successive blocks share. It needs
two things the host does not have: **stdin** on a spawned job, and a job
that outlives one block. The host addition is
`spawn-interactive` — `spawn-process`'s signature and gate, with stdin left
open — plus `write-job-stdin(id, bytes)` / `close-job-stdin(id)`.
`spawn-process` itself is unchanged (stdin stays null), so no existing guest
changes; the additions follow the WIT package's versioning rule like any
new import. Each block's output is delimited by an echoed sentinel line,
as babel does; sessions are listed in `*org-babel*` and killed by
`:org-babel-cancel`, by unload, or when their buffer closes. This is the last
slice because it is the only one that needs a new kind of job.

**Blocks go through a driver, not the interpreter's REPL.** A REPL prints
prompts, node's echoes the value of every expression, and a prompt without a
newline is glued onto the next output line. None of that is the block's
output. So each value wrapper (§5.2) carries a small **driver**, a loop that
reads one block per line and runs it in the interpreter's global scope.
`session-args` passes it as `{driver}`. Sh needs none, because a shell
reading a pipe already runs it command by command. A language has sessions
only when its record has `session-args` and a value wrapper.

**A block is delimited on both streams.** Its line ends by printing an end
sentinel on stdout and on stderr. Each stream is read on its own thread, so
a stderr line can arrive after a later stdout one. Once the sentinel has come
on both, everything the block wrote has. The line carries the body encoded,
never in the clear, as the value wrappers do. An error in the block is
printed rather than fatal: the session outlives a failing block.

**The end of a session is the end of its job.** `:org-babel-cancel` ends the
buffer's sessions, idle ones too, so it is also the reset; the grammar seam
finds idle ones through a store record, as it finds running blocks through
their claims. A closed buffer's sessions end, and a block that was running
has its output land in `*org-babel*`, as a script's does. An interpreter
that exits takes its queued blocks with it, and each says so.

## 7. Tangling

`:tangle path` (or `yes`, meaning the org file's name with the language's
`ext`) writes the block body — noweb-expanded — to `path`, relative to the
org file. Blocks tangling to the same file are concatenated in document
order, with `:padline` and `:shebang` honoured (a shebang also sets the
executable bit via `set-executable`). `#+PROPERTY: header-args :tangle …`
applies file-wide.

**Tangle replaces whole files**, which `effect.write-to-file` cannot do — it
inserts at an anchor. The tangle slice therefore adds a `whole` anchor to
`write-to-file` (replace the buffer's entire text, creating the file if
absent), gated on the same `fs:write` grant, and tangle sends it with
`save = true`. `write-to-file` goes through the document pipeline rather than
straight to disk, which is what tangle wants: a target the user has open gets
the new text as an undoable edit, and the save is what puts it on disk. A
target not already open is opened `nobuflisted` so tangling twenty files does
not fill `:ls`.

Every target is checked *before* any file is written, with the existing
`can-write-file` host call: a tangle with one disallowed target writes
nothing and names the target and the option to extend
(`org.babel.tangle-directories`).

**The tangle is planned and written from the events seam** (§5.5). The key
sends a request; the events seam reads the buffer and plans the targets in
steps, as it does a run: a batch of blocks a step, and fewer when noweb
makes their code large, since building a target costs fuel by the byte.
Then it asks every target's grant, a batch a step, and only when all are
granted posts every `write-to-file` in one batch: all or nothing still,
with the checks spread over calls and the writes in none of them. A
refusal is posted as the echo it was. `:org-babel-cancel` stops runs and
leaves a tangle to finish: it is a write the user asked for, not a run. The writes stay effects rather than
`write-file` calls because a target the user has open must change in place,
as an undoable edit; `write-file` would refuse a target with unsaved changes
and reload a clean one.

**The executable bit follows the save, not the plan.** The plan posts
effects. Until the editor applies them, the target may not exist, so
`set-executable` from the plan would race its own write. The target is
recorded in the plugin store instead. The events seam
calls `set-executable` when it sees that path's `document-saved`, the event
vim calls `BufWritePost`, which is the first moment the file is there with
its new text. A record a crash leaves behind is swept at load, as a run's
claim is.

Detangling (`org-babel-detangle`, writing edits back from the tangled file)
is out.

## 8. Not built, and why

- **`:exports`, export backends.** Lattice has no exporter; `:exports` is
  parsed and ignored (it changes nothing at execution time).
- **`:cache`.** Needs babel's hash in `#+RESULTS[hash]:`; deferred until
  someone wants it. The hash form is still *read* so an emacs-cached result
  is replaced cleanly.
- **Graphics results** (`:file plot.png`). The file is written by the
  program; lattice writes the `[[file:…]]` link. Inline display is the media
  seam's business and comes free when it renders links.
- **Languages babel evaluates inside emacs** (`emacs-lisp`, `org`, `calc`).
  There is no elisp; they are unconfigurable here and say so.
- **Remote `:dir`** (TRAMP). No remote filesystem.

## 9. Rejected alternatives

- **A user grant of full `proc:spawn`** in the `require` spec. Simpler, but
  the plugin could run any program, and the trust is recorded somewhere other
  than the config that enables babel. The option-bound form makes the
  enabling line and the permission the same line.
- **Make org a bundled plugin.** Reverses the decision that keeps 2.2 MB of
  generated `parser.c` out of every workspace build.
- **A host-native babel executor.** Puts a feature's handler bodies in the
  host — the mode-ownership half-migration the standing rules forbid.
- **`-c BODY` instead of a script file.** Argument-length ceiling, visible in
  `ps`, and not every interpreter has `-c`.
- **Branching org's `ctrl_c_ctrl_c`.** Grows a match in the major mode
  instead of giving babel's arm to the mode that owns babel (§5.4).

## 10. Order, and the two repositories

The slice plan sequences this; the constraint it must respect is that the
plugin cannot use a host change before a lattice release carries it, and the
plugin's `min_lattice` moves with each one it starts using. So the order is
host-first per phase:

1. **Execute** — host: list-valued + process option-bound grants, and
   `post-effects`. Plugin: `org-babel-mode`, the languages table, header
   arguments, `:results` (output; value wrappers), confirm, cancel,
   execute-buffer/-subtree.
2. **Tangle** — host: the `whole` anchor. Plugin: `:tangle`, `:padline`,
   `:shebang`, tangle directories.
3. **Cross-block** — plugin only: `:var`, noweb, named results, dependency
   chains.
4. **Sessions** — host: `spawn-interactive` and job stdin. Plugin:
   `:session`.

## 11. Performance and the UX contract

Nothing on the UI thread, and nothing proportional to the file on the
keypress (§5.5): a key sends a request, the events seam plans, the program
runs in a host job, and the result is one edit. The one exception is the
tangle's writes, which the editor applies and saves as it does a `:w`.
The keystroke contract holds — the only pixels that change are the block's
own `#+RESULTS:`, which the user asked to change. Benches: header-argument
merge on a 5 000-line file with deep `:header-args:` inheritance, and
result-block location after edits above it, and planning a run and a tangle
over 50, 200 and 1 000 blocks, which must grow linearly.
