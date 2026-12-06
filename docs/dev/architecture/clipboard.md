# System clipboard integration (CB)

**Status:** ✅ complete (2026-07-03). CB.0–CB.5 all landed: the `Clipboard` trait +
shared native `arboard` backend + OSC52 fallback, the `clipboard` bool option with
yank-only sync, terminal PTY paste, and both renderer peers wired. Yank/paste use the
OS clipboard as the default target across all buffer kinds incl. terminal. Slice plan:
`docs/dev/operations/slice-plans/archive/clipboard.md` (CB series). The yank-ring / kill-ring
picker (`yank-ring.md`, to be written) builds on the register layer this defines.

## 1. Current state (verified 2026-07-03)

The **internal register core works**. A yank→paste roundtrip through the real
dispatch pipeline succeeds:

```
operator:yank motion:word-forward  → UnnamedRegister { content: "hello ", Charwise }
p                                  → buffer "hello worldhello "
```

`store_yank` (`lattice-host/src/dispatch.rs:15032`) populates the unnamed register;
`do_paste` (`:18210`) / `read_register` (`:18316`) read it back. Not broken.

> **Corrected 2026-08-03.** This line used to read "populates the unnamed register +
> `"0`". It does not, and never did: `store_yank`'s register arm is
> `Register::Unnamed | Register::BlackHole => {}`, so a plain `y` writes only the
> unnamed slot. There is no `"0`, and no `"1` → `"2` shift on delete — the numbered
> ring is unimplemented, not merely unmirrored. Written from vim's model rather than
> from this code. See [`yank-ring.md`](yank-ring.md), which builds the ring.

**What is missing — the OS clipboard is entirely unwired:**

- `Register::System` (`"+` / `"*`, `lattice-grammar/src/register.rs:13`) stores into an
  **in-memory `HashMap`** (`store_yank`'s `other =>` arm), never the OS clipboard.
  `read_register(System)` reads the same in-memory slot.
- **No clipboard backend exists** — no `arboard` / `copypasta` / OSC52 in the dep tree;
  gpui's native clipboard is unused. The only "clipboard" code is terminal
  *bracketed-paste* handling (`lattice-ui-tui/src/runtime.rs:122`), unrelated.
- **Default yank never reaches the clipboard.** So a clipboard workflow (yank in
  lattice → paste in another app, or the reverse) does nothing — the reported
  "can't yank/paste anything."
- **Terminal buffers:** `do_paste` applies a document `Edit`. For a terminal (claude)
  buffer that is wrong — paste must write to the PTY stdin (`do_terminal_input`,
  `:19231`) bracketed-paste-wrapped; yank must read the terminal selection/scrollback.

## 2. Vision

Yank copies to the system clipboard by default; paste reads it by default; both work in
every buffer kind, terminals included. Vim-pure register behavior stays one option away.

## 3. Paramount-goal alignment

| Goal | This feature |
|---|---|
| #1 perf | **Load-bearing.** Clipboard read/write is an OS round-trip (X11/Wayland can be slow, a Windows helper under WSL slower). Yank enqueues a clipboard write and returns. A paste reads **synchronously, on the editor actor** (never the render thread), so the text lands before the next key runs; each backend bounds its wait (`arboard` 500 ms, the WSL helper 1 s) as a guard against a hang, not as a latency budget, and a read that outlasts it is reported to the user rather than replaced by the register (CW.2). The cost is the backend's own read time on an explicit paste: sub-5 ms natively, ≈40–150 ms through win32yank. An asynchronous paste — the text arriving after keys typed later — was rejected as confusing (CW.2), and it could not land sooner than the read anyway. |
| #2 extensibility | The register layer stays the single seam; the clipboard is a backend behind it, so a future WIT/plugin register source composes the same way. |
| #3 grammar | Neutral — `"+` / `"*` already parse (`register.rs`); this only gives them real backing. |
| #4 async | Clipboard I/O is async by construction (host clipboard service on the runtime), matching the three-layer model. |

**UX (higher court):** clipboard-as-default is a deliberate deviation from Vim
(which is opt-in via `set clipboard=unnamedplus`) toward the Helix/Zed/VSCode default.
Honored per the user's explicit ask, but behind a `clipboard` **boolean** (default
`true`) so muscle-memory vim users set `clipboard=false` for pure registers. lattice
rejects vim's `unnamed`/`unnamedplus` string names as crude/non-obvious (§5); the
boolean is the self-documenting UX. No perf cost (§3 #1).

## 4. Backend

A host **clipboard service** (registered per the ServiceRegistry Arc/TypeId rule as
`ClipboardHandle = Arc<dyn Clipboard>`) with:

```rust
pub trait Clipboard: Send + Sync {
    fn read(&self) -> Option<String>;      // called on spawn_blocking
    fn write(&self, text: String);         // fire-and-forget; backend may spawn_blocking internally
}
```

- **TUI native:** `arboard` (macOS / X11 / Wayland / Windows) — robust read *and* write.
  **On by default on macOS / Windows** (a plain `cargo run` gets a working OS clipboard):
  `arboard` links the always-present system frameworks there (AppKit `NSPasteboard` /
  Win32), so there is no extra system-lib or headless concern. `lattice-cli` enables
  `lattice-ui-tui/system-clipboard` for those targets via a `cfg(target_os)`-gated
  dependency. **On Linux it stays opt-in** (`cargo run --features clipboard`) because
  `arboard` there pulls X11/Wayland link libs that break headless CI/build images.
- **TUI headless / SSH fallback:** OSC52 escape write when there's no display
  (`$SSH_TTY` set / `arboard` init fails / Linux build without the `clipboard` feature).
  OSC52 read is unreliable across terminals, so read falls back to the in-memory register
  there (documented degradation).
- **WSL (both peers, CW.1 / CW.2):** inside WSL, reads and writes go to the *Windows* clipboard through a
  Windows helper run over WSL interop: `win32yank.exe` when it is on `PATH` (≈40–150 ms),
  else `powershell.exe Set-Clipboard` (≈350 ms, every Windows has it). `clip.exe` is not
  used: it decodes in the console code page and garbles non-ASCII text. It takes
  precedence over OSC52 and `arboard` because neither reliably reaches Windows. OSC52
  needs the terminal and every multiplexer in between to pass it on; in a Windows
  Terminal + tmux session it reached Windows neither through tmux nor written to the
  terminal directly. `arboard` reaches Windows only through WSLg's X11 bridge, which
  older Windows lacks. The backend is `std::process` only, so it is not feature-gated
  and the Linux TUI release build has it too. Writes run on one worker thread, in order,
  coalescing a burst to its newest text. Reads run the same helper (`win32yank -o --lf`
  or `Get-Clipboard -Raw`), bounded at 1 s. While a write of ours is still on its way, a
  read returns that text instead of asking Windows, which would answer with the text it
  replaces (`yy` then `p` pasting the old clipboard). Reading through `arboard` and WSLg
  was rejected for the same reason: the X11 copy lags a helper's write by up to ≈0.3 s.
  SSH still wins: a WSL box reached over SSH has its user's clipboard on the far
  end. See `docs/dev/operations/slice-plans/archive/clipboard-wsl.md`.
- **GPUI peer:** gpui's own `read_from_clipboard` / `write_to_clipboard` (gpui 0.2.2),
  wrapped in the same trait so the host stays renderer-neutral.
- **Test/CI:** an in-memory `FakeClipboard` so headless CI exercises the roundtrip
  without a real display. **Binding rule: a test build never binds a real backend.**
  Both renderer boot seams select on `cfg(test)` — the TUI's
  `clipboard::boot_backend` returns the fake, the GPUI peer's `arboard` override is
  `not(test)`-gated — so `cargo test` cannot clobber the developer's system clipboard
  (`arboard`, which is on by default on macOS / Windows) nor spray OSC52 escapes at the
  test runner's stdout. The fake is per-`App`, so a yank in one test is invisible to the
  next. Each peer pins this with a boot-level guard test (fresh handle reads `None`,
  then round-trips) — a real backend fails both halves. (The TUI's `app_with` fixture
  still sets `clipboard=false` on top. That predates the structural fix and is no longer
  load-bearing for hermeticity; turning it back on is a deliberate, full-suite-verified
  change to every fixture's paste semantics, not a side effect of backend work.)

**Threading:** the trait's `write` is fire-and-forget (backend spawns its own blocking
task); `read` is only ever called from a `spawn_blocking` context in the paste path.
No clipboard call sits on the render or synchronous-keystroke path.

## 5. Semantics — the `clipboard` boolean

Vim's `clipboard=unnamed,unnamedplus` string names are crude and non-self-documenting;
lattice uses a plain **boolean** instead. This is a deliberate, named UX deviation from
vim (paramount #3): the *behavior* — default yank targets the clipboard — stays
opt-outable, it's just spelled clearly.

New typed option `clipboard` (**bool**, default `true`):

- `true` — **yank targets the clipboard by default.** The yank operator (`y`, `yy`,
  Visual `y`) mirrors to the unnamed register **and** the system clipboard; paste of
  the unnamed register reads the clipboard, falling back to the in-memory register when
  it is empty/unavailable. **Delete / change / `x` do NOT touch the clipboard** — they
  stay in the registers. This *yank-only* rule is the deliberate improvement over vim's
  `unnamedplus`, whose chief UX wart is that an incidental `x`/`dd` silently clobbers
  the system clipboard. (Fork-2 resolution: yank-only sync, boolean-gated.)
- `false` — registers only; nothing syncs to the clipboard implicitly.

**Independent of the boolean, `"+` / `"*` always map to the system clipboard** — the
explicit, manual push/pull, available regardless of the default (the way to hit the
clipboard when `clipboard=false`, and redundant-but-harmless when `true`). All other
registers (`"a`–`"z`, `"0`–`"9`, unnamed) stay in-memory as today — **registers are
fully supported**, the clipboard is an additional mirror, not a replacement.

`store_yank` mirrors to the clipboard service on a **yank** when `clipboard=true`, and
always when the target register is `System`. `read_register` prefers the live clipboard
for the unnamed register under `clipboard=true`, and always for `System`; it falls back
to the in-memory entry when the clipboard is empty/unavailable.

## 6. Terminal buffers

Terminal yank/paste is NOT a `BufferKind` branch in the host `do_paste` — it routes
through `Editor::run_terminal_invocation`, the pre-existing registered
`InvocationRunnerFn` extension point that intercepts terminal-active invocations before
the generic vim-grammar `Action` gate:

- **Paste into a terminal:** route the register/clipboard text to the PTY via
  `do_terminal_input`, wrapped in bracketed paste (`\x1b[200~` … `\x1b[201~`) when the
  child enabled it (DEC private mode 2004) — never a document `Edit`.
- **Yank from a terminal:** copy the terminal selection (or scrollback range) to the
  clipboard + unnamed register; the terminal buffer is a read-only yank *source*.
  (Pre-existing before this doc; CB.1 added the clipboard mirror.)

**Correction to the mode-ownership framing (CB.3 implementation finding):**
`lattice-terminal` has no keymap layer of its own — `p`/`P`, motions, operators, and
visual-yank for terminal buffers dispatch through the SAME generic vim grammar every
Document buffer uses; `run_terminal_invocation` intercepts them BEFORE the central gate.
It is necessarily host-resident (`fn(&mut Editor, CommandInvocation) -> bool` needs the
concrete `Editor` type; moving it into `lattice-terminal` would invert the crate's
current dependency on `lattice-host`, which doesn't exist today). "Terminal-mode owns
its surface" here means: the runner is the mode-scoped extension point (registered
against terminal's `ModeId`), and `lattice-terminal` publishes the one primitive the
host needs (`SharedTerm::bracketed_paste()`, since the alacritty `Term` handle is
crate-private) — not that the handler bodies live in the `lattice-terminal` crate.

## 6b. Where a bracketed paste goes (2026-08-03)

`Action::PasteText` is the terminal's own paste shortcut arriving as one burst, so it
has to land wherever the keyboard is currently pointed. `do_paste_text` dispatches on
that, in order:

| Destination | When |
|---|---|
| PTY | a terminal buffer is active and we are not on the `:` / `/` line |
| the open **picker's query** | `self.picker.is_some()` and it is not a transient |
| the `*command-line*` buffer | `ModalState::Command` |
| the `*search-line*` buffer | `ModalState::Search(_)` |
| the document, at the cursor | otherwise |

**The picker arm closes a data-loss bug rather than adding a feature.** A picker is not
a `ModalState`, so before this nothing matched it and a paste with a picker open fell
through to the document arm: the query stayed empty, the picker looked inert, and the
file *behind* the picker silently gained the clipboard's contents. Verified by probe
before the fix — `"hi"` became `"PASTEDhi"` with the query untouched — and the
regression test asserts the document is unchanged, not merely that the query is filled,
so a future re-route back to the buffer fails at the right place.

**A transient swallows the paste.** Its rows are single-key actions and it renders no
query, so filling one would be exactly the invisibility this arm removes.

**Newlines flatten to spaces; other control characters drop.** The query is one line, so
a multi-line paste must become one — and joining with nothing would weld `foo.rs` to
`bar.rs` and match neither. Control characters cannot be typed into a query, so they
cannot be meant in one, and a stray `\t` or `ESC` surviving a terminal round-trip would
make the filter match nothing for no visible reason.

**This is not the yank picker.** `M-y`-style *pick from history* is §11's yank ring and
needs a picker that returns a value into its caller — a primitive that does not exist
yet. This section is only about where an OS-clipboard burst lands.

## 7. Cross-renderer parity

TUI and GPUI move in lockstep behind the same `ClipboardHandle`, both overriding CB.0's
default `FakeClipboard` at boot (production builds only — see the binding rule in §4);
no renderer reads the clipboard directly.

**The native backend is shared, not per-peer (CB.4 finding).** Fork 1 named
"gpui-native" for the GPUI peer, but gpui's clipboard is reachable only through `&App`
on the main thread (`AsyncApp` holds `Weak<AppCell>` = `Rc`/`RefCell`, not `Send`), and
the `Clipboard` trait is `Send + Sync` with a **synchronous `read` on the editor actor
thread** (`Editor::read_register`). A main-thread-only gpui context cannot satisfy that
synchronous cross-thread read except via a stale main-thread-refreshed cache. `arboard`
is `Send + Sync` and reads synchronously (bounded, §4), so it is the sound resolution —
and since the GPUI peer always links display libs (its `window` feature), `arboard` is
always available in a real GUI build with no extra system-dep cost.

So a **single** `ArboardClipboard` (in `lattice-host`, behind `system-clipboard`) serves
both peers — the load-bearing bounded-read (paramount #1) exists once, can't drift. The
TUI composes it with its own OSC52 write-only fallback (`Osc52Clipboard`, TUI-specific
since it writes terminal escape codes to stdout) for headless / SSH; the GPUI peer uses
`ArboardClipboard` directly (a GUI is never a headless terminal, so no OSC52 fallback).
The trade-off accepted: on Wayland, arboard's own connection is marginally less reliable
for *writes* than a window-owned selection would be — acceptable given arboard 3.x's
`wl-clipboard-rs` handling, and far outweighed by keeping the synchronous-read contract
and one shared impl (heuristic #1).

## 8. Rejected alternatives

- **OSC52-only backend.** Works over SSH with no native dep, but read-back is blocked
  by many terminals → unreliable paste. Kept only as the *fallback write* path (§4).
- **Shell out to `pbcopy`/`xclip`/`wl-copy`.** Per-op process spawn + platform
  detection; fragile, slower, more failure modes than `arboard`. Rejected.
- **Default yank stays vim-pure.** Contradicts the explicit requirement; the `clipboard`
  option still offers it as opt-out.

## 9. Open questions (resolve during slicing)

1. **arboard on Wayland/Linux CI:** arboard pulls X11/Wayland libs; confirm it's
   optional/feature-gated so headless CI and the TUI-only build don't hard-require them
   (mirror the gpui optional-dep pattern). Fallback = OSC52 + in-memory.
2. **Clipboard ownership on exit (X11):** arboard on X11 needs a live process to serve
   the selection; decide whether to flush to a clipboard manager on quit or accept X11's
   lose-on-exit semantics (OSC52 write sidesteps it).
3. **Large yanks / images:** cap text size for OSC52 (base64 escape length limits);
   images/other MIME are out of scope (text only for v1).
4. ~~`clipboard` option shape~~ — **resolved:** a plain `bool` (default `true`), NOT
   vim's `unnamed`/`unnamedplus` strings (rejected as crude / non-self-documenting).
   `true` = yank-only clipboard sync; `false` = pure registers; `"+`/`"*` are always the
   explicit manual clipboard registers regardless.

## 10. Deliverables (heuristic #5)

Four artefacts: this design fragment, the slice plan, tests (roundtrip via
`FakeClipboard`; `clipboard=false` opt-out; `x`/`dd` under `clipboard=true` leave the
clipboard untouched; terminal paste routes to PTY not the doc), a per-keystroke bench
proving yank stays off the blocking path, and graceful degradation
(no backend / clipboard error → in-memory register, log + skip, never panic).

## 11. Relationship to the yank ring

The kill-ring / yank-ring picker ([`yank-ring.md`](yank-ring.md), written 2026-08-03)
extends the **register layer**, not the clipboard backend. Its picker unifies **two
sources into one history view** (per the user's design intent):

- **yank history** — a bounded, capped ring, and
- **named registers** — the live `"a`–`"z` contents (and `"+` when populated),

so from one list the user picks either a past yank or an explicitly-stashed register.
This doc's `store_yank` / `read_register` seam is where the ring hooks in; the clipboard
stays orthogonal (the ring holds internal history; under `clipboard=true` the clipboard
mirror still applies to the newest yank at the top of the ring).

> **Corrected 2026-08-03.** This section used to describe the ring as "vim's `"0`–`"9`
> numbered ring grown into a longer history". That ring does not exist (see §1's
> correction), so there is nothing to grow. `yank-ring.md` inverts it instead: the ring
> becomes the source of truth and `"0`–`"9` become a *view* over it — which is what
> vim's registers semantically are, and which removes the possibility of the two
> disagreeing.
>
> It also settles a question this section left open: **deletes do enter the ring**,
> while the clipboard mirror stays yank-only per §5. The two stores have different
> blast radii — an accidental `x` reaching the OS clipboard destroys something the
> editor never owned, whereas one reaching a bounded internal ring costs a slot.
