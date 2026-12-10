---
summary: "Claude Code IDE integration: :claude launches the agent wired to this editor, it reads/edits via reviewable side-by-side diffs you accept or reject with :diff-accept / :diff-reject."
related: [claude, claude-send, claude-interrupt, claude-code-start, claude-code-stop]
---

# claude-code-mode

Lattice can act as the **IDE side** of Anthropic's Claude Code agent.
An external `claude` CLI attaches to the editor over a loopback
WebSocket and drives it: reading your selection, open buffers, and
diagnostics, opening and saving files, and proposing edits as
interactive side-by-side diffs you review and accept or reject. The
point is to develop lattice *from within lattice* — the agent edits
your code through the same diff UI you already drive by hand.

This is a **network peer**, not an in-process plugin. Architecturally
it works like the LSP client: a JSON-RPC connection to an external
process. No agent runs inside the editor, and no third-party code
executes in lattice's address space.

> **Two agents, opposite topologies.** Claude Code is the *server* side —
> the `claude` CLI dials into lattice and runs its own TUI in a terminal
> buffer. Lattice's other agent, [opencode](help:opencode-mode), is the reverse:
> lattice *drives* `opencode acp` as a child and owns the conversation as a
> buffer. The edit-via-reviewable-diff workflow is the same in both; pick by
> which agent you want. See
> [agent-integration.md](../dev/architecture/agent-integration.md) for why
> they share one capability surface.

> **Status:** The full launch → read → edit-via-diff → accept/reject
> loop is implemented. The on-the-wire reply and notification shapes
> are **provisional** until validated against a live `claude` CLI —
> see [Provisional status](#provisional-status) below. This doc
> describes the user workflow, which is stable.

---

## Quick reference

| Command | Behavior |
|---|---|
| `:claude` | Start the IDE server (if needed) and launch the `claude` CLI in a terminal buffer wired to this editor |
| `:claude-send` | Send the current file + selection to the attached agent as an `@`-mention (adds it to the agent's context) |
| `:claude-interrupt` (or `<C-g>` in Normal-in-terminal) | Interrupt the agent mid-turn — forwards `<Esc>` to the running `claude` CLI |
| `:claude-code-start` | Start the IDE server explicitly (no terminal) |
| `:claude-code-stop` | Stop the IDE server and disconnect the agent |

---

## Quick start

```
:claude
```

`:claude` does three things in one step:

1. Starts the IDE server (a loopback WebSocket the agent connects
   back to), binding a fresh port on `127.0.0.1`.
2. Spawns the `claude` CLI in a [terminal buffer](help:terminal-mode), with
   `CLAUDE_CODE_SSE_PORT` and `ENABLE_IDE_INTEGRATION` injected into
   its environment so the agent discovers and attaches to *this*
   editor.
3. Activates `claude-code-mode` on that terminal buffer — the minor
   mode that carries the protocol status and diff affordances.

The agent runs inside a normal terminal buffer, so everything from
[Terminal Mode](help:terminal-mode) applies: type your prompt to the agent
in Terminal-Insert (`i` / `a`), scroll its output with vim motions in
Normal-in-terminal, exit Insert with `<C-\><C-n>` or `<Esc>`.

For a **multi-line prompt**, press `<C-j>` to insert a newline without
submitting — `<Enter>` submits the turn, `<C-j>` (line feed) breaks the
line. See [Terminal Mode](help:terminal-mode) for the full input model.

If you only want the server running (for example, to attach a `claude`
process you started yourself), use `:claude-code-start` and
`:claude-code-stop` instead — they manage the server without spawning
a terminal.

---

## What the agent can do

Once attached, the agent drives the editor through three kinds of
operation.

### Reads

The agent can ask the editor for context without changing anything:

- the **current selection** and the file it's in,
- the **open editors** (which buffers you have open and their paths),
- **diagnostics** for a file (errors / warnings from the LSP),
- whether a document has **unsaved changes**,
- the **workspace folders**.

These reads answer from a snapshot — they never block your typing.

### Edits via diff

When the agent wants to change a file, it does **not** mutate the
buffer behind your back. It opens an interactive **side-by-side diff**
that you review (see the next section). This is the agent's only edit
path for in-place changes — nothing is written until you accept.

### Opens / saves

The agent can open a file (jumping you to a specific line/column),
save a buffer, or close one. These reuse the editor's normal open /
save / close paths.

### Push context to the agent

The reverse direction: `:claude-send` takes the current file plus your
selection and sends it to the attached agent as an `@`-mention,
adding it to the agent's context. Use it when you want the agent to
look at the lines you're staring at without describing them in prose.

---

## Reviewing proposed edits

When the agent proposes a change, lattice opens it as a **side-by-side
two-pane diff** — the original file on the **left** and the agent's
proposed change on the **right** — in fresh splits to the right of the
`:claude` terminal, which stays put. This is the same diff engine
described in [Diff & merge](help:diff-mode), so the sign column, both-pane
hunk tints, and `]c` / `[c` hunk navigation all work as usual. Within a
changed line, the words that changed are marked more strongly: added
words on the right, removed words on the left, so a one-word edit does not
read as two copies of the same line.

Each pane has a header line: the left says `README.md as it is`, the right
`proposed: :diff-accept keeps, :diff-reject discards`. The echo area says
the same when the diff opens. Until you run one of the two, **the agent is
waiting**: its edit is neither applied nor refused.

To keep review fast, the diff opens **folded to just the changes**
(unchanged code collapsed, both panes in lockstep) with the cursor
already on the **first change** — see
[Folding the unchanged code](help:diff-mode#folding-the-unchanged-code). `zR`
shows the whole file; `ui.diff.fold-unchanged` / `ui.diff.context` tune
or disable it.

You resolve the proposal with:

| Command | Outcome |
|---|---|
| `:diff-accept` | Accept the proposed change — it's **written to disk**, and the agent sees the file as saved |
| `:diff-reject` | Discard the proposal — nothing is written, and the agent is told the diff was rejected |

The agent's request blocks until you resolve it; there's no timeout —
review at your own pace. Closing the diff mid-review counts as a
reject, and so does the **agent** abandoning the proposal — if you tell
`claude` "no" in the terminal, it withdraws the edit and lattice tears
the diff down for you (same outcome as `:diff-reject`). That teardown is
**scoped to the agent session that opened the diff**: if you have more
than one `claude` running, one session closing its diff never touches
another's.

**Both sides are editable.** Just like `:diffsplit`, neither pane is
read-only. You can tweak the agent's proposal on the right (or adjust
the baseline on the left) before accepting — accept writes the
proposed side's **live** content, so your edits to the proposal
persist. The review *is* the save: there's no separate write step.

---

## Interrupting the agent

To stop the agent mid-turn — it's heading down the wrong path, or
you've seen enough — you have two ways:

- **`<C-g>` in Normal-in-terminal.** Press `<Esc>` to leave
  Terminal-Insert (dropping into Normal-in-terminal), then `<C-g>`, the
  editor's [cancel](help:cancellation), interrupts the running turn and
  then cancels anything else you started, as it does everywhere. The
  interrupt is contributed by `claude-code-mode`, so it only fires on
  the `:claude` buffer, and `<C-c>` stays free for the global chords
  (magit's `<C-c>g` and `<C-c>f`) there as anywhere.
- **`:claude-interrupt`** — the explicit ex-command, usable from
  anywhere.

Both forward an interrupt (`<Esc>`, `0x1b`) to the running `claude`
CLI — the signal Claude Code uses to cancel the current turn.

Why not just press `<Esc>`? The agent runs in a [terminal
buffer](help:terminal-mode), and there `<Esc>` is **modal** — it leaves
Terminal-Insert and drops you into Normal-in-terminal (so you can
scroll the agent's output with vim motions). That first `<Esc>` never
reaches the agent, so it can't interrupt on its own. `<C-g>` (in
Normal-in-terminal) and `:claude-interrupt` are the explicit ways to
forward the signal. Note the scope: `<C-g>` interrupts only in
Normal-in-terminal — while you're typing in Terminal-Insert, every key
goes to the agent's terminal, `<C-c>` included, as in any terminal.

---

## Server lifecycle and security

The IDE server is what the agent connects to. It starts on `:claude`
or `:claude-code-start` and stops on `:claude-code-stop`. Stopping it
**disconnects the attached agent** — the connection is closed, not
left dangling.

Security is enforced at two layers:

- **Loopback only.** The server binds `127.0.0.1`, so nothing off the
  local machine can reach it.
- **Token auth.** On start, the server writes a discovery lockfile at
  `~/.claude/ide/<port>.lock` containing an auth token. The agent
  reads the lockfile to find the port and present the token; a
  connection without the right token is rejected. The lockfile is
  removed when the server stops.

## The status segment

While the server is running, `claude-code-mode` shows a status segment
on the agent terminal's [modeline](help:modeline). It reads at a glance
and is hidden entirely when the server is stopped:

```
● claude · lattice :8123 · 1 conn · ◆ review · @sent
```

| Part | Meaning |
|------|---------|
| `●` / `○` | An agent is **attached** (`●`) vs the server is up but **waiting** for one (`○`) |
| `claude · lattice` | The agent and the **project** it's running for (the workspace folder name) |
| `:8123` | The loopback port the server bound |
| `· N conn(s)` | How many agents are attached (omitted when none) |
| `· ◆ review` | An openDiff is **awaiting your accept/reject** — the agent is blocked on you (`◆ N reviews` for several) |
| `· @sent` | Briefly shown after `:claude-send` pushes context to the agent |

The segment updates off-keystroke (it never costs you typing latency),
and the `◆ review` / `@sent` indicators clear themselves when the review
resolves or the echo times out.

---

## Provisional status

The integration speaks the **same WebSocket + MCP contract** as the
VS Code, JetBrains, and `claude-code-ide.el` (Emacs) integrations, so
the same `claude` CLI attaches to any of them. The exact reply and
notification payload shapes lattice sends back are **provisional**
until validated against a live `claude` CLI — they're modeled on the
VS Code contract but not yet confirmed end-to-end. The user-facing
workflow (launch the agent, it proposes edits as reviewable diffs, you
accept or reject) is stable; only the wire details may still shift.

---

## Related

- [`opencode-mode`](help:opencode-mode) — the other agent integration (lattice drives
  `opencode acp` and owns the conversation as a buffer).
- [`llm-guide`](help:llm-guide) — calling a language model directly, with no
  agent in between, and how that compares with running one.
- [`terminal-mode`](help:terminal-mode) — the terminal buffer the agent runs in.
- [`diff-mode`](help:diff-mode) — the side-by-side diff UI used to review edits.
- [`docs/dev/architecture/ide-protocol.md`](../dev/architecture/ide-protocol.md)
  — developer reference (protocol, mode ownership, data paths).
- [`docs/dev/architecture/agent-integration.md`](../dev/architecture/agent-integration.md)
  — why the two agents share one capability surface.
