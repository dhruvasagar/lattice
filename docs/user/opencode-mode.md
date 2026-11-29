---
summary: ":opencode opens a conversation with the opencode agent in a lattice buffer, with its edits reviewed as diffs. :opencode-term runs opencode's own terminal interface instead, with opencode-mode on it."
related: [opencode, opencode-term, ai-prompt, ai-stop, ai-conversation-mode]
---

# opencode-mode

`:opencode` starts the **opencode** agent and opens a conversation with it in
a lattice buffer, `*ai:opencode*`. Lattice runs `opencode acp` in the
background and talks to it over the Agent Client Protocol (ACP). You type in a
prompt at the bottom of the buffer, and edits opencode asks to make open in
lattice's own diff view.

`:opencode-term` runs opencode's own terminal interface in a
[terminal buffer](help:terminal-mode) instead, with `opencode-mode` active on
it. **It may not draw correctly:** opencode's interface needs image and
capability features that lattice's terminal doesn't have yet. Use `:opencode`
unless you have a reason not to.

Both need the `opencode` program on your `PATH`.

---

## Quick reference

| Command / key | Behavior |
|---|---|
| `:opencode` | Start opencode and open its conversation buffer. If it is already running, this ends that session and starts a new one |
| `<CR>` (Insert) | Send the prompt |
| `<C-j>` (Insert) | Add a newline to the prompt |
| `<C-c>` (Insert) | Interrupt the current turn |
| `<C-t>` (Normal) | Turn trust on or off |
| `:ai-prompt <text>` | Send a prompt from any buffer |
| `:ai-permission` | Open the oldest question still waiting for an answer |
| `:ai-log` | Open the agent's log |
| `:ai-stop` | Stop opencode and end its session |
| `:opencode-term` | Run opencode's own interface in a terminal buffer |

---

## The conversation

The conversation is an ordinary buffer. It shows up in `:ls`, goes in any
split, and can be searched and yanked from while a reply is still arriving.
The transcript is read-only, and the prompt at the bottom is yours to edit: `i`
jumps to it from anywhere. A prompt sent during a turn waits for that turn to
finish. [`ai-conversation-mode`](help:ai-conversation-mode) covers the buffer
in full.

opencode's own interface isn't shown here, so its model picker and other
screens aren't available. Set its model and providers in opencode's own config
(`~/.config/opencode/`).

---

## Reviewing edits and commands

When opencode asks permission to do something, lattice decides like this:

| What opencode asks to do | What happens |
|---|---|
| Read, search or fetch | Allowed without asking |
| Make an edit, with a diff | The diff opens. `:diff-accept` allows the edit and `:diff-reject` refuses it |
| Make an edit, without a diff | Refused, because there is nothing to review |
| Anything else, such as running a command | A [permission menu](help:ai-permission-mode) asks you |

**Trust allows all of it.** `<C-t>` turns trust on, and from then on every
request is allowed without asking, **commands included**. This is broader than
trust in an [LLM chat](help:llm-chat-mode), which only covers edits. Every new
session starts with trust off.

**Lattice only sees what opencode asks about.** opencode's own permission
settings decide that. If they let it edit files or run commands without
asking, there is no diff or question here. Set them to ask for anything you
want to review.

---

## The terminal version

`:opencode-term` runs `opencode` in a terminal buffer, so its prompt, commands
and edit review are all opencode's own, and lattice doesn't review its edits.

`opencode-mode` only marks the buffer and adds no keys. The keys are
[`terminal-mode`](help:terminal-mode)'s, which also covers moving between
typing to opencode and searching its output.

---

## Related

- [`ai-conversation-mode`](help:ai-conversation-mode) — the conversation
  buffer.
- [`ai-permission-mode`](help:ai-permission-mode) — answering opencode's
  questions.
- [`llm-guide`](help:llm-guide) — calling a language model directly, with no
  agent in between, and how that compares with running one.
- [`claude-code-mode`](help:claude-code-mode) — Claude Code, which runs its own
  interface in a terminal buffer.
- [`diff-mode`](help:diff-mode) — the diff view that edits open in.
- [`docs/dev/architecture/agent-integration.md`](../dev/architecture/agent-integration.md)
  — how the agents share one design.
