# Inline suggestions (`inline-suggestion-mode`)

**Status:** 🚧 snippets and the LLM source, the keys and both renderers are
built; plugin sources and LSP inline completion (§9) are not. Slice plan:
[`slice-plans/inline-suggestion.md`](../operations/slice-plans/inline-suggestion.md).

Ghost text: a dimmed proposal drawn at the cursor in Insert mode, which is
not in the buffer until it is accepted. Two sources supply it at first, the
LLM layer ([`llm-layer.md`](llm-layer.md)) and snippets. One mode owns how
it is shown, accepted and dismissed, so a third source needs no keys and no
drawing code.

---

## 1. Why a mode of its own

The insert-completion popup ([`insert-completion.md`](insert-completion.md))
is a list the user chooses from. A suggestion is a single proposal that
arrives unasked or late, and often spans lines. Three shapes were weighed:

| Shape | Verdict |
|---|---|
| The LLM as another popup source | Rejected. A late answer reorders rows being chosen from, the ghost needs the popup open, and a row cannot show several lines |
| Ghost text inside `llm-mode`, and again inside `snippet-mode` | Rejected. Two owners for one spot on screen and one `<Tab>`; every later source repeats the keys and the drawing |
| **One mode, fed by sources** | Chosen. It models what the feature is: one slot, many suppliers |

**Paramount goals.** Extensibility: a source is one registration. Performance:
renderers draw one published value and compute nothing. Asynchronicity: a slow
source runs off-thread and lands through the inbound primitive.

No new crate. The mode sits beside `completion-popup-mode` in `lattice-mode`;
it brings no dependency of its own.

## 2. The slot

There is one suggestion at a time, for the active buffer, held by the
`InlineSuggestions` service:

```rust
pub struct InlineSuggestion {
	/// The text proposed after `at`.
	pub text: String,
	/// What accepting does.
	pub accept: InlineAccept,
}

pub enum InlineAccept {
	/// Insert the text as shown. May be taken a word at a time.
	Insert,
	/// Apply this effect instead (a snippet expands). Taken whole.
	Run(Effect),
}
```

The slot remembers where the suggestion was made and the text of that line on
both sides of the cursor. After every dispatch, and after every asynchronous
landing, the mode **reconciles** the slot against the document:

- What was typed since is the next part of the suggestion: it shrinks by that
  much. Deleting back over it grows it again.
- Anything else ends it: other text, a cursor move, an edit elsewhere on the
  line, another buffer, leaving Insert. A request still in flight is cancelled.
- The completion popup is open: the suggestion is kept and followed but not
  shown. The popup's own preview (§5) has the spot.

Reconciling runs before the render state is published, so the ghost and the
typed character change in the same frame. There is no frame in which a typed
character shows beside the ghost's copy of it.

### Sources

A mode registers a source for a buffer from `on_activate` and keeps the
returned registration in its guard, the pattern
`lattice_mode::range_highlight` set. No `Mode` trait method is added and the
host knows no source.

- A **local** source is a function called on the editor actor after an edit in
  Insert mode, when nothing is showing. It must be cheap. Snippets are one.
- A **requested** suggestion comes later. The asker takes a ticket
  (`InlineSuggestions::begin`), works off-thread, and offers the answer against
  the ticket through `SubsystemBoot::inbound`. A ticket whose spot is gone is
  refused, so a late answer can never land on text it was not made for.
- An **automatic** asker needs to know when typing has stopped. The slot
  offers two generic hooks rather than a source kind: `on_typing` calls its
  listeners (outside the slot's lock) after an Insert edit left nothing
  showing and nothing asked for, and `idle_spot` says where a suggestion could
  be asked for now. The asker arms an idle gate from the first and checks the
  second when the gate fires; §7 is the one user.

## 3. Active only while something shows

`inline-suggestion-mode` is a session-backed minor, like
`active-snippet-mode`: on exactly while a suggestion is showing. Its keys
therefore exist only then, and every key keeps its ordinary meaning the rest
of the time.

| Insert key | Action |
|---|---|
| `<Tab>` | Accept |
| `<C-y>` | Accept |
| `<C-Right>` | Accept the next word (`Insert` suggestions only) |
| `<C-e>` | Dismiss |

### Who gets `<Tab>`

Several minors bind Insert `<Tab>`: a live snippet steps placeholders, a table
steps cells. Those are things the user is in the middle of; a suggestion is an
offer. So the mode's keymap ranks `KeymapRank::BelowMinors`: above the major,
the built-ins and the user's layer, below every other minor. A minor that
declines the key (a table with the cursor outside one) lets it through to the
suggestion. `<C-y>` accepts where `<Tab>` is taken. The completion popup's
layer sits above all of them and keeps its keys while it is open.

Rank is declared, not computed from activation order. Activation order would
make the answer depend on which appeared first.

## 4. Drawing

The host publishes one value, `CompletionRenderState::ghost`, and both
renderers draw it:

```rust
pub struct InlineGhost {
	pub line: u32,
	pub byte: u32,
	/// The first line, drawn at the cursor.
	pub first: Arc<str>,
}
```

Colour is the theme element `ghost.text`.

**Further lines** are virtual rows below the cursor's line, as deletion blocks
and excerpt headers are. The lines under them move down while the suggestion
shows and back when it goes. That departs from the rule that a keystroke
changes only the edited line, and it is deliberate (decided 2026-12-18): every
editor with multi-line suggestions does it, a suggestion that hides its second
line cannot be judged, and muscle memory decides for a common surface.

What keeps it from flickering is that the rows are published **with** the edit
that changes them. Virtual rows normally come from a worker, a frame or more
later; typing `<CR>` through a suggestion would then show the new line and the
old rows together and the text below would jump twice. So a provider may
declare itself `immediate`, and the host rebuilds the buffer's rows on the
actor when such a provider's version moved, before it publishes. Every other
provider keeps the worker path.

**Text after the cursor** stays on the cursor's line, after the first line of
the suggestion, and moves right while it shows, as Neovim's ghost text and
VS Code's inline suggestions do. The terminal composes the line with the ghost
spliced in; the window splits the shaped line at the cursor and draws the rest
after the ghost.

Rows belong to the buffer, not the window: a second window on the same buffer
shows the further lines too, without the first.

## 5. The popup's preview

With the popup open, the ghost previews the selected row instead of the slot:

- a snippet's body, under `snippet.ghost_text`;
- any other row's remaining text, under `completion.ghost_text`, off by
  default as before.

## 6. Snippets

Once the word before the cursor is a whole trigger and nothing follows it on
the line, the body is the suggestion. A body that begins with its trigger
shows the rest of it (`for` shows ` i in iter {`…); any other shows
`→` and the whole body, because the trigger will be replaced. Accepting
expands it with its placeholders, so it is taken whole.

`snippet.ghost_text` is `code` (the default), `all` or `off`. In prose,
triggers are ordinary words and a ghost on each would be noise.

## 7. LLM completion

`:llm-complete`, and `<C-x><C-a>` in Insert, ask the model for the text at the
cursor. `llm-mode` owns both.

- **Model.** `llm.complete.model`, else the buffer's chat model. A chat model
  is usually too slow and costly, so the guide says to set it.
- **What is sent.** The text around the cursor in the current buffer, capped by
  `llm.complete.context_bytes`, split before and after in the cursor's favour;
  the language; the file name. No other buffer, no chat context, no tools.
  `llm.exclude` refuses the request. `:llm-inspect` shows it.
- **How.** A fill-in-the-middle endpoint where the provider has one, else a
  chat request that asks for only the inserted text. The endpoint is a
  provider's `fim_url`, named in the user's own config and never guessed from
  a host name: providers that offer one disagree on the path (Mistral's
  `/v1/fim/completions`, DeepSeek's `/beta/completions`, Ollama's
  `/v1/completions`) but share the body (`prompt`, `suffix`, streamed
  `choices[].text`), so one OpenAI-compatible client serves them all. Only an
  OpenAI-compatible provider may have one, and like `base_url` a project's
  config cannot set it.
- **When.** On request. `llm.complete.auto`, off by default, also asks after a
  pause in typing. Automatic requests send code and cost money without a key
  being pressed, so they are opted into.

### Automatic requests follow convention

How long a pause is, and where a suggestion may be asked for, are UX
convention: users carry the feel of Copilot-style completion between editors.

- **The pause** is `llm.complete.delay`, 75 ms. That is Copilot's debounce in
  Zed and in copilot.lua; Zed waits 150 ms for Codestral and 0 for its own
  model, and copilot.el defaults to 0. A long pause (an earlier draft had
  500 ms) leaves the suggestion arriving after the user has already typed on.
  The cost of a short one is requests, which is bounded twice: a request in
  flight means no idle spot, so pauses cannot stack requests, and typing on
  cancels it. The guide tells users of paid models to raise it.
- **Room after the cursor.** A suggestion is asked for when the rest of the
  line is empty, or closing brackets and quotes followed by at most one `:`,
  `{`, `;` or `,` (`fn f(|) {`, `if (|):`). Anything else means a line is
  being edited, where a completion that only inserts would be wrong more
  often than right; that is the rule Copilot applies. Rewriting text after the
  cursor is a different feature (Zed's and Cursor's edit predictions), not
  this one.
- **Files only.** Never the command line, a chat's prompt or a scratch
  buffer, whose text is not code meant to be sent.

The answer is cleaned before it is shown: a code fence around it goes, and so
does text at its end that repeats what already follows the cursor.

## 8. Failure

A request that fails echoes why when it was asked for, and is silent (a debug
log) when it was automatic. An empty answer says "no suggestion". A panicking
source cannot reach the actor: requests run as tasks, and a local source
returns an `Option`.

## 9. Limits

- `.` repeats what was typed, not an accepted suggestion; the popup's accept
  has the same limit.
- A source cannot come from a plugin yet. The seam (a WIT `inline-source`) is
  its own plugin-API release.
- LSP `textDocument/inlineCompletion` is a natural later source. `lsp-types`
  0.97 does not carry its types.
- One `llm.complete.delay` for every provider. Zed keeps one per provider; a
  user switching between a local and a paid model sets it again.
