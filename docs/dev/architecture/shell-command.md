---
title: Shell commands
related: [shell-command, shell-command-mode, ex:shell-command, g!, history]
---

# Shell commands — run text from the buffer, and remember what ran

Slice plan: [`shell-command.md`](../operations/slice-plans/archive/shell-command.md).
Builds on [`compilation-mode.md`](compilation-mode.md) §8d, which runs a
command off-thread into `*shell-command*`; this page adds three things on
top of that run: an operator that runs buffer text, a history of what ran
and one of what filtered, and `:!!`. It changes the `:` line so a script of
several lines can be submitted whole ([`rich-minibuffer.md`](rich-minibuffer.md)).

## 1. What it is for

`:!cmd` runs a command you type. Often the command is already on screen: a
line in a README, a block in a note, an example in a help page. `g!{motion}`
runs that text as it stands, through the same path, so its output lands in
`*shell-command*` with `<C-g>` to stop it and `gr` to run it again.

What ran is worth keeping. The shell history lists every command run,
newest first; picking one puts it back on the `:` line to edit, and `:!!`
runs the last one again. Filters (`:{range}!cmd`) keep a history of their
own: a filter rewrites lines and a run shows output, so the two are
different jobs, and a list mixing them would offer `sort` where a command to
run was wanted and `make` where a filter was.

## 2. The operator: `g!{motion}`

`g!` takes any motion, text object or Visual selection, as every operator
does: `g!ip` runs a paragraph, `g!i"` the string under the cursor, `g!!` the
current line (the doubled form, the prefix's last key repeated), and `g!` in
Visual mode the selection.

- **The text is one script.** The range's text goes to the shell as one
  command line (`sh -c`, as every `:!` run), newlines included, so a
  multi-line range runs as a terminal would run it pasted: one shell, shared
  state (`cd`, variables), heredocs and `\` continuations intact. A linewise
  range is its lines without the final line break.
- **It runs as `:!cmd` runs.** The operator's effect is the same
  `AppEffect::CompileRun { target: Shell }` that `:shell-command` returns, so
  there is one run path, one buffer, one refusal for a command already
  running.
- **It changes nothing.** `mutates: false`, so it works in a read-only buffer
  (help, a log); `repeatable: false`, as `.` repeats changes only.
- **A block selection is one script too**: the text from its start to its
  end, whole lines between, as `>` and `gU` take a block, not its columns.
- **Empty text runs nothing**; the echo says so.
- **The headerline shows a script's first line** and how many more follow;
  the buffer's `$` header shows it whole.

`g!` and not `!`: vim's `!{motion}` is the *filter* operator, which pipes
lines through a command and replaces them. Lattice keeps vim's meaning for
`!` (paramount #3), and `g!` is unbound in vim.

## 3. Two histories

Running and filtering are different jobs, so each keeps its own ring. Both
follow the `:` history's rules: newest last, capped at 100, a command
repeated back to back stored once.

| History | Records | Owner | Picker | Opened by | `<CR>` loads |
|---|---|---|---|---|---|
| Shell | `:!cmd`, `:shell-command`, `g!` (a `gr` / `:!!` re-run resolves to the newest entry, so adds none) | `lattice-compilation`, recorded where the shell service resolves the command it runs | `shell-history` | `q!`, `:history shell` | `!cmd` |
| Filter | `:{range}!cmd`, `:{range}!!` | the host, recorded in `do_filter_lines` beside the `:` and `/` rings | `filter-history` | `q\|`, `:history filter` | `.!cmd`, the cursor at its end |

- **Each is recorded where its runs start**, so no entry point can forget it:
  every run, whatever started it, reaches the shell service's `run`, which
  is also where `gr` and `:!!` turn "the last command" into a command; every
  filter goes through `do_filter_lines`.
- **The keys are vim's `q:` and `q/` extended.** `q!` for runs, `q|` for
  filters (a filter pipes lines through a command). Neither `!` nor `|` is
  a macro register, so `qa`–`qz` recording loses nothing; `qf` was rejected
  for exactly that, `f` being a register. `q!` belongs to `shell-exec-mode`
  with `g!`; `q|` is bound beside `q:` and `q/`, where the filter and the
  other histories already live.
- **`:history` names each store**: `:history` alone stays the `:` history,
  as in vim, and `shell` and `filter` join `searches` and `pane-buffers`.
  No mixed `all` list: each picker's `<CR>` loads into its own line, which
  a mixed list would have to decide per row.
  `:history` keeps no list of who has a history: `commands`, `searches` and
  `pane-buffers` name the editor's own, and any other kind opens the picker
  `<kind>-history`. `:history <Tab>` reads the picker registry for every
  `-history` source, so a plugin that registers `notes-history` is offered
  as `notes` with nothing added here.
- **Picking loads, never runs**, as `q:` and `q/` do: a shell command is the
  last thing to run on a mis-key. A filter loads as `.!cmd` so that `<CR>`
  as it stands still filters (the cursor line) rather than running the
  command. The cursor sits at the end, as for every history pick: the `:`
  line opens in Insert, where a cursor before the `.` would put a typed
  range beside it (`%.!cmd`, which is no range), and replacing the `.`
  is `<Home><Del>` from either end.
- A multi-line entry (only `g!` makes them) shows its first line with the
  line count beside it, in the picker and on the one-row `:` line once
  loaded: the `:` line shows `+N lines` after the first line in both
  renderers, so `<CR>` never runs lines nobody could see. `<C-x><C-e>`
  expands it to read or edit them all.
- **Session-only**, like the `:` and `/` histories. When the global store of
  [`session-persistence.md`](session-persistence.md) is built, both rings are
  among the histories it keeps; until then a restart forgets them.

## 4. `:!!`

`:!!` runs the last command run again: `CompileRun { cmdline: None, target:
Shell }`, what `gr` in `*shell-command*` already sends. `:{range}!!` filters
the range through the last *filter*, read from the filter ring. Each reads
its own history, so a run between two filters does not change what
`:{range}!!` repeats. With an empty ring either is `E34: No previous
command`, vim's message. (vim shares one "last command" between the two;
here they are separate jobs with separate histories.)

Where each resolves follows from who owns the ring. `:!!` is
`:shell-command-rerun`, registered by `lattice-compilation` with the shell
history in hand, so the `E34` check sits beside the ring and no empty
`*shell-command*` opens to report it. `:{range}!!` is `ex:filter` with no
command (`Effect::FilterLines { command: None }`); the host fills it from
its filter ring in `do_filter_lines`. The `:` parser reads neither ring.

vim appends whatever follows `!!` to the last command. Here `!!` takes
nothing after it and anything more is refused: the shell would otherwise be
handed `!x`, a command of its own, and a filter through that replaces the
lines with its empty output.

## 5. A script on the `:` line

The `:` line read only its first line on submit, so a script of several
lines lost all but its first, silently: one loaded from a history, or one
written in the expanded band (`<C-x><C-e>`), which has always allowed
several lines. Submit now reads every line of the `:` line buffer, less a
final line break.

Which commands take a script is the registry's to say, not the host's: the
crate that registers an ex-command tags it
(`CommandRegistry::tag_multi_line_ex_command`), as `lattice-compilation`
tags `shell-command`, which `:!cmd` becomes. Any other command given text of
more than one line refuses it, `:substitute takes one line; only :! runs
several`, rather than running a line it was not meant to or reading the
whole text as its argument. The history keeps the text as it was submitted,
refused or not.

Writing the `:` line's text is two operations, by intent. Loading a whole
entry (the history walk, a history picker's `<CR>`, a prefill) replaces
every line, so walking past a script leaves none of its tail behind and a
draft put back comes back whole. Editing the line being typed (append,
backspace, `<C-w>`, completion accept) rewrites only the first line and
keeps the lines after it. A bare command arms its missing-argument prompt
only when the text is one line; text of several lines runs or is refused
whole.

## 6. Ownership

Running is the shell-command feature's, in `lattice-compilation`, the crate
that runs `:!`: the operator, its chord, the shell ring, its picker source
and `:!!`. Filtering stays the host's, where `:{range}!` already lives
(`shell_filter.rs`): its ring sits beside the filter and the `:` and `/`
rings, and its picker source reads it through `PickerContext` as theirs do.
No new crate (heuristic #6): nothing here needs a dependency its owner
lacks, apart from `lattice-picker` for the shell source.

The chord must work in every buffer, help pages and logs included, so it
lives on a **minor mode on in every buffer**, `shell-exec-mode`
(`ActivationPolicy::Universal`; `Global` stops at document buffers), at
`KeymapLayer::MinorMode`, not `Builtin`: `Builtin` is vim's own grammar, and
`g!` is not vim's. The mode owns the chord and the operator body.

The shell ring is a service registered by the crate (`ShellHistoryHandle`),
read by its picker source and by `:!!`'s run. `:history shell` and
`:history filter` reach their sources by name: the `:history` command maps
a kind to `<kind>-history` for any kind it does not name itself, so it holds
no list of who has a history.

The `:` line change is the host's: the command line is host machinery, and
the rule (submit reads every line; only a command that takes a script
accepts more than one) is generic.

## 7. Paramount goals

- **#1 Performance.** Nothing here is on a keystroke's path. The run is
  already off-thread; recording is a push onto a capped ring; the picker
  reads at most 100 entries when it opens.
- **#2 Extensibility.** The operator is an ordinary registered operator, so a
  plugin can bind it, and the ring is a service a plugin's host seam could
  read.
- **#3 Vim grammar.** `g!` composes with every motion and text object; `!`
  keeps vim's filter meaning; `:!!` and `E34` are vim's. One deliberate
  departure: vim's single "last command" is two here, one per job.
- **#4 Asynchronicity.** Unchanged: runs stay off the UI thread.

## 8. Rejected

- **`!{motion}` for running.** One key, but it takes vim's filter operator
  away.
- **One run per line.** Loses the shell state a multi-line script relies on,
  and leaves N outputs and no one buffer to show them.
- **Joining a range's lines with `;`.** No `:` line change needed, but a `#`
  comment swallows the rest, and heredocs and continuations break.
- **Running a multi-line history entry directly from the picker.** Works
  without the `:` line change, but makes one kind of entry run on `<CR>` where
  every other history only loads.
- **A history file of its own now.** Persists today, but is a one-off store
  the global store would replace.
- **One history for runs and filters**, as vim's shared last command. A run
  and a filter are different jobs; one list would offer each where the other
  was wanted, and `:{range}!!` would repeat a run that happened in between.
