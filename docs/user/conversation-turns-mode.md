---
summary: "conversation-turns-mode: ]] and [[ step between a chat's turns, in every chat buffer."
related: [llm-chat-mode, ai-conversation-mode, repl-mode]
---

# conversation-turns-mode

A minor mode that moves between the turns of a conversation: an `:llm`
chat or an `:opencode` conversation.

| Key | Does |
|---|---|
| `]]` | Go to the next turn's label. Past the last turn, go to the prompt |
| `[[` | Go to the previous turn's label. Before the first, go to the top |

Both take a count (`3]]` steps three turns) and are jumps, so `<C-o>`
returns to where you were.

The keys step to the turn labels the chat marks, the `you:` and model
lines on their bands. A line in a reply that happens to read `you:` is
not a turn, and the keys pass over it.

## Where you meet it

Both chat majors switch it on, and it goes when they do. You don't
toggle it yourself. Switched on in a buffer with no conversation, the
keys find no turns and go to the last line or the first, as vim's
`]]` and `[[` do with no section to find.

## Why a minor mode

The keys and what they do are the same in both chats. Declaring them
once, on a minor each chat switches on, means a third kind of chat
gets them by naming the mode, and neither chat can drift from the
other.

## See also

- [`llm-chat-mode`](help:llm-chat-mode) — the `:llm` chat.
- [`ai-conversation-mode`](help:ai-conversation-mode) — the `:opencode`
  conversation.
- [`modes`](help:modes) — majors, minors, and how a major switches a
  minor on.
