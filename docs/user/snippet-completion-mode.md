---
summary: "snippet-completion-mode: puts snippet triggers into the completion popup alongside buffer words, tree-sitter symbols, and LSP candidates, and shows a typed trigger's body as ghost text."
related: [snippet, completion, inline-suggestion-mode]
---

# snippet-completion-mode

Makes your snippets show up as **completion candidates**. Type a
trigger prefix and the popup offers the snippet next to the other
sources; accept it and it expands.

You never turn this on yourself. It rides with
[`snippet-mode`](help:snippet-mode) — activating that brings this,
because "snippets are enabled here" and "snippet candidates appear in
the popup" should never disagree.

## What it contributes

Two things: a completion source, and a suggestion at the cursor.

**Ghost text.** Once you have typed a whole trigger, with nothing after
it on the line, the snippet's body shows dimmed after the cursor, the way
[`inline-suggestion-mode`](help:inline-suggestion-mode) shows any
suggestion: its first line there, the rest as rows below. `<Tab>` or
`<C-y>` expands it, with its placeholders live, exactly as `<C-x><C-s>`
would; typing on, or anything else, leaves the trigger as the word you
typed. When the body does not start with the trigger, it shows after an
arrow, `→`, since expanding replaces the trigger. In the completion popup
the same preview follows the snippet row you are on, as one line with `…`
when the body has more.

Variables are filled in as they would be on expansion, except
`$CLIPBOARD`, which shows as `…`: reading the clipboard could stall
typing.

`snippet.ghost_text` says where this happens: `code` (the default) in
every buffer but prose (markdown, org, plain text and the like, and
buffers with no language), where a trigger is more often just a word;
`all` everywhere; `off` nowhere.

It has no chords of its own: `<Tab>` and `<C-y>` are
`inline-suggestion-mode`'s.

The rest is deliberately elsewhere. Expansion is
[`snippet-mode`](help:snippet-mode)'s job, in-flight placeholder
navigation is [`active-snippet-mode`](help:active-snippet-mode)'s, and
this one only answers "what snippets could complete what's been
typed?". Each piece can then be reasoned about — and switched off — on
its own.

## Ranking and display

Candidates flow through the same matcher, ranker, and annotation
pipeline as every other source, so snippets aren't privileged in the
popup — they compete on match quality like anything else. See
[`completion`](help:completion) for how sources combine and how to
tune what appears.

## See also

- [`snippet-mode`](help:snippet-mode) — the gate and direct expansion.
- [`completion`](help:completion) — the popup, its keymap, and its
  other sources.
