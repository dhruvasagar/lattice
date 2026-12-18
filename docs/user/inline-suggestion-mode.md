---
summary: "inline-suggestion-mode: ghost text at the cursor in Insert mode — Tab takes it, C-Right takes a word, C-e drops it, and typing it shortens it."
related: [completion, completion-popup-mode, snippet-completion-mode]
---

# inline-suggestion-mode

A suggestion is dimmed text shown at the cursor in Insert mode. It is not in
the buffer until you take it. The mode is on **only while one is showing**, so
its keys mean what they always did the rest of the time.

## Keybindings

| Insert key | |
|---|---|
| `<Tab>` | take the suggestion |
| `<C-y>` | take the suggestion |
| `<C-Right>` | take its next word and keep the rest showing |
| `<C-e>` | dismiss it |

Or carry on typing. Typing what is suggested shortens it, and deleting back
brings it back. Typing anything else, moving the cursor or leaving Insert ends
it.

`<Tab>` steps aside for what you are in the middle of: in a live snippet it
goes to the next placeholder, and in a table to the next cell. `<C-y>` takes
the suggestion there.

While the completion popup is open the suggestion waits behind it, and comes
back when the popup closes.

## Colour

The theme element `ghost.text`.

## Options

None of its own.

## See also

- [`completion-popup-mode`](help:completion-popup-mode): the other thing that
  completes, a list you choose from.
- [`completion`](help:completion): completion in Insert mode.
