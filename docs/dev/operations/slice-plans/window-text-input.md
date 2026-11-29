# Window text input (TI) — slice plan

Design: [`docs/dev/architecture/gui-default.md`](../../architecture/gui-default.md),
"Text input in the window". macOS text input shipped in the GUI-default plan
([archived](archive/gui-default.md)), which left Linux and Windows open.

## Why

Found 2026-11-29. On Linux the window dispatched GPUI's `key` and ignored
`key_char`, so it typed the wrong text or nothing, dead keys aside. These
come from running GPUI 0.2.2's key naming and compose step over the real xkb
layouts, then our chord conversion. No window was opened.

| Layout and key | `key` | `key_char` | The window typed |
|---|---|---|---|
| German `ö` | `;` | `ö` | `;` |
| German `ß` | `ssharp` | `ß` | nothing |
| German AltGr+E | `e` | `€` | `e` |
| French `é` | `eacute` | `é` | nothing |
| Russian `о` | `j` | `о` | `j` |
| Greek `α` | `a` | `α` | `a` |
| US, Caps Lock, `a` | `a` | `A` | `a` |
| Keypad `+` | `add` | `+` | nothing |
| German dead `´` | `dead_acute` | none | nothing |
| US International dead `´` | `'` | none | `'` |
| …then `e` | `eacute` | `é` | nothing |

## Slices

| Slice | Status | What |
|---|---|---|
| TI.1 | ✅ | Linux: where text is entered, GPUI's text handler types what the layout types. Covers letters, AltGr, Caps Lock, the keypad, dead keys, Compose sequences, and text from input methods, in terminals too. |
| TI.2 | ✅ | Linux, Normal mode and everywhere else keys are taken as pressed: a dead key or a Compose sequence waits for its result, so on US International `"` then Space gives one `"`. A key with no name the editor knows (the keypad's operators, a composed `~`) is the character it types. |
| TI.3 | 📝 | Windows: capture real key presses first (dead keys, AltGr, a non-US layout, an input method, `Alt` chords), then route them. Needs a Windows machine. |
| TI.4 | 📝 | Check TI.1 in a real Linux window, on Wayland and X11, with a real input method (IBus or Fcitx). There is none on the machine TI.1 was built on. |
| TI.5 | ✅ | Linux: a command waiting for text (`f`, `t`, `r`, surround) takes the character typed, composed or not, so `f` finds `о` on a Russian layout. One waiting for a name (a mark, a register including Insert's `<C-r>`, a macro) takes the key as pressed, so `mj` sets mark `j`. Each `{char}` binding says which it wants (`CharArg`), and the editor publishes what is awaited. The plugin API is unchanged: a `post_motion_char` operator gets text. |
| TI.6 | 📝 | Check dead keys in Normal mode on a Mac. GPUI offers those to the system before the window sees them. Also check a command waiting for a character, which TI.5 leaves as it was there. |
| TI.7 | ✅ | Linux, where keys are taken as pressed: Caps Lock changes an ASCII letter's case, as in a terminal. `j` is `J`, and with Shift it is `j` again. |

## Open

- GPUI 0.2.2 turns an input method on when the window gets focus, and has no
  per-mode switch. One left on can take Normal-mode keys, as it did before
  TI.1. Check whether a newer GPUI can turn it off.
- Terminals on macOS still take keys as pressed: no text from the emoji panel
  or an input method. Counting one as text entry would risk `Option` dead
  keys, which a shell needs as Meta. It needs checking on a Mac.
- In a terminal, the in-progress text is at the program's cursor, but the
  input method's candidate list is placed from the editor's cursor.
- Pressing Escape after a dead key types the accent before leaving Insert:
  GPUI commits the cancelled accent before it sends the key.
