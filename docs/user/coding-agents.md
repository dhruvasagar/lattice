---
summary: "Coding agents in lattice: opencode, Claude Code and pi each run in a buffer, an agent's edits open as diffs you accept or reject, and lattice --mcp hands any agent the plugins' tools."
related: [opencode, claude, pi, ai-prompt, ai-stop, ai-log, llm-guide]
---

# Coding agents

A coding agent runs its own loop: it reads your project, plans, edits and
runs commands, with its own tools and its own model settings. Lattice runs
three of them, and each one lives in a buffer. It goes in any split, `:ls`
lists it, and the vim grammar searches and yanks from it as from any other
buffer.

This is the other half of lattice's AI support. In the
[LLM layer](help:llm-guide), lattice runs the loop itself: you pick the
model, write the system prompt, see every request and decide what each
tool may do. Pick an agent when you want *that agent*: its loop, its
tools, its way of working.

| Agent | Start it with | What you see | Its edits | Needs |
|---|---|---|---|---|
| opencode | `:opencode` | A lattice conversation buffer, `*ai:opencode*` | Diffs you accept or reject; anything else asks first | `opencode` on `PATH` |
| opencode, its own interface | `:opencode-term` | opencode's terminal UI in a terminal buffer | opencode's own review | `opencode` on `PATH` |
| Claude Code | `:claude` | Claude Code's terminal UI, attached to this editor as its IDE | Side-by-side diffs you accept or reject | `claude` on `PATH`, logged in |
| pi | `:pi` | pi's terminal UI in a terminal buffer | pi's own review | `pi` on `PATH` |

The agent's account, login and model choice are the agent's own: set them
in its config, not in `lattice.toml`.

## Two shapes

**A conversation buffer.** `:opencode` starts `opencode acp` and talks to
it over the Agent Client Protocol (ACP). The transcript is a read-only
buffer with an editable prompt at the bottom: `i` jumps to the prompt,
`<CR>` sends, `<C-j>` adds a newline and `<C-c>` interrupts the turn.
`:ai-prompt <text>` sends a prompt from any buffer.
[`ai-conversation-mode`](help:ai-conversation-mode) covers the buffer.

**The agent's own interface.** `:claude`, `:pi` and `:opencode-term` run the
agent's terminal UI in a [terminal buffer](help:terminal-mode). You type to
the agent there, and `<Esc>` drops to Normal mode so you can scroll, search
and yank its output with motions. `:claude` also starts a loopback server
that Claude Code connects back to, so it can read your selection and open
buffers and send its edits here as diffs.
[`claude-code-mode`](help:claude-code-mode) covers it.

## Reviewing what an agent does

An agent that asks before it acts asks lattice, and lattice answers like
this:

- **An edit opens as a diff.** The file as it is goes on one side and the
  proposal on the other. `:diff-accept` takes it and `:diff-reject` refuses
  it. Nothing is written until you accept. An ACP agent that proposes an
  edit with no diff is refused, because there is nothing to review.
- **Anything else asks.** Running a command opens a
  [permission menu](help:ai-permission-mode) listing the options the agent
  offers. `<CR>` picks one. `<Esc>` or `q` puts the question aside without
  answering it, and `:ai-permission` brings it back.
- **Reads are allowed without asking.**
- **Trust is off.** `<C-t>` in a conversation buffer turns trust on, and
  then everything the agent asks is allowed, commands included. That is
  wider than trust in an LLM chat, which lifts the diff for edits and never
  covers commands. Every new session starts with trust off.

Lattice sees only what the agent asks about. An agent whose own settings
let it edit or run commands without asking does so without a diff or a
question here, so set the agent to ask for anything you want to review.

## The plugins' tools, in any agent

With `:set llm.serve_tools` on, `lattice --mcp` serves the loaded plugins'
tools to an agent as an MCP server, such as org's agenda and notes. A change
one of those tools proposes opens a diff in the editor, whichever agent
asked for it.

- An ACP agent lattice starts, such as `:opencode`, is handed the server
  when its session opens. Turn the option on before starting the agent.
- Any other MCP client takes the same command:

  ```sh
  claude mcp add lattice -- lattice --mcp
  ```

`lattice --mcp` opens no editor. It relays to the running one, the one in
this project if there is one, and exits saying so when none is serving.
"In other agents" in [`llm-tools-mode`](help:llm-tools-mode) has the
detail.

## When an agent misbehaves

- `:ai-log` opens the agent process's log, streamed live. With more than one
  session running, it asks which ([`picker-ai-sessions`](help:picker-ai-sessions)).
  [`ai-log-mode`](help:ai-log-mode) is the log buffer.
- `:ai-stop` ends an ACP session, and `:opencode` run again starts a fresh one.
- `:claude-interrupt`, or `<Esc><Esc>` while typing, stops Claude Code
  mid-turn. `:claude-code-stop` disconnects it.

## Related

- [`llm-guide`](help:llm-guide): the LLM layer, where lattice runs the loop.
- [`opencode-mode`](help:opencode-mode), [`claude-code-mode`](help:claude-code-mode),
  [`pi-mode`](help:pi-mode): one page per agent.
- [`ai-conversation-mode`](help:ai-conversation-mode),
  [`ai-permission-mode`](help:ai-permission-mode): the conversation buffer and the
  permission menu.
- [`diff-mode`](help:diff-mode): the diff review every proposed edit opens in.
