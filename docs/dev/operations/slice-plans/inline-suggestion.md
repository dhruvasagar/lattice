# Inline suggestions — slice plan (GT series)

Design: [`../../architecture/inline-suggestion.md`](../../architecture/inline-suggestion.md).
Decided 2026-12-18: one shared mode fed by sources; the LLM asks on request
and automatically only by opt-in; multi-line suggestions show in full and move
the lines below.

| Slice | What | Status |
|---|---|---|
| GT.1 | Design and this plan | ✅ |
| GT.2 | `InlineSuggestions`, `inline-suggestion-mode`, `KeymapRank::BelowMinors`, one-line ghost in both renderers | ✅ |
| GT.3 | Further lines as virtual rows, published with the edit | ✅ |
| GT.4 | Snippets: the body as a suggestion, and as the popup's preview | ✅ |
| GT.5 | `:llm-complete` and `<C-x><C-a>` over the chat endpoint | ✅ |
| GT.6 | Mid-line ghost in the GPUI window | ✅ |
| GT.7 | Fill-in-the-middle endpoints (Mistral, DeepSeek, Ollama) via a provider's `fim_url` | ✅ |
| GT.8 | `llm.complete.auto` and `llm.complete.delay`; files only | ✅ |
| GT.9 | Plugin sources (WIT `inline-source`) | ⛔ its own plugin-API release |
| GT.10 | LSP `textDocument/inlineCompletion` | ⛔ until `lsp-types` carries it |

## Tests each slice owes

- **GT.2** Type-through, grow-back, mismatch, cursor move, popup open, buffer
  switch, leaving Insert. A late offer is refused. An offer reaches the screen
  with no keypress. `<Tab>` yields to another minor. Both renderers draw it.
- **GT.3** `<CR>` typed through a suggestion leaves every line below where it
  was, in the same publish.
- **GT.4** Trigger at end of line only; prose languages off; accept expands
  with live placeholders.
- **GT.5** Excluded file refused; payload holds only the current buffer; fences
  and repeated suffix trimmed; cancel on edit; failure echoed.
- **GT.6** Column arithmetic of caret and text after the ghost.
- **GT.7** Request shape and stream decoding from recorded bodies; live check
  only where a key is at hand, and say so.
- **GT.8** Off by default; 75 ms pause and the rest-of-line rule as Copilot
  does them (design §7); no request while one is in flight; typing cancels.

Bench: the keystroke publish with a source registered and nothing to suggest,
and with a suggestion being typed through (`dispatch_publish`). ✅ with GT.8,
debug-build numbers in `benchmarks.md`; release numbers owed.
