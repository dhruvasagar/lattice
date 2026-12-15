# Lesson 4: Modes and Help

Lessons 1–3 covered vim's editing model.

This lesson covers what lattice adds on top: a mode system borrowed from Emacs,
and help for everything, built in. Each exercise opens a help page. Read it,
press `<Esc>` (or `q`) to come back, and the tutor counts it.

---

## 4.1 Two Kinds of Mode

Lattice has two kinds of mode, and they never mix.

**The vim state** is how your keys behave: Normal, Insert, Visual, Replace,
the `:` line and the `/` prompt. Lessons 1–3 were about it.

**Content modes** say what the buffer is and what it can do:

- the **major mode** is the buffer's identity, one per buffer: `rust-mode`,
  `markdown-mode`, `help-mode`. The file type decides it.
- **minor modes** are features layered on top, as many as you like:
  `lsp-mode`, `narrow-mode`, and `tutor-mode`, which is running this lesson.

Modes bring their own keys, completions, decorations and options. A key that
only makes sense in one kind of buffer lives in that buffer's mode, so it
never fires anywhere else.

**Exercise:** See the modes live in this buffer: press `<C-h>` then `m`. Look
for `tutor-mode`, then press `<Esc>` to come back.

---> Press <C-h> m  to see this buffer's modes.

---

## 4.2 The Help Map — <C-h>

Emacs has documented itself since 1985: `C-h` and one more key asks it about
anything. Lattice keeps the convention, in Normal mode:

```
<C-h> k   :describe-key        what does this key do?
<C-h> c   :describe-command    a command's documentation
<C-h> o   :describe-option     an option and its current value
<C-h> e   :describe-event      an event and what it carries
<C-h> m   :describe-active-modes   the modes live here
<C-h> M   :describe-mode       one mode, by name
<C-h> K   :describe-bindings   every key that works in this buffer
<C-h> a   :apropos             search all of the above
<C-h> ?   :help-for-help       this list
```

**Exercise:** What does `J` do? Press `<C-h>`, `k`, then `J`. Then `<Esc>`.

---> Press <C-h> k J  to see what J does.

---

## 4.3 What Works Here — <C-h> K

`<C-h> k` answers for one key. `<C-h> K` lists every key that fires in the
buffer you are in, the vim grammar and every mode's keys together, so it is
the quickest way to learn a new kind of buffer.

To ask about a key in one vim state only, prefix it: `:describe-key n_J` for
Normal, `i_<C-n>` for Insert, `v_>` for Visual.

**Exercise:** List the keys that work in this lesson: `<C-h> K`. Look for
`<C-j>`, then `<Esc>`.

---> Press <C-h> K  to list this buffer's keys.

---

## 4.4 Apropos — when you don't know the name

`:apropos WORD` searches the names and descriptions of every command, option,
event, mode and help topic at once. The results link to their pages.

**Exercise:** Find everything about folding: `:apropos fold`.

---> Run :apropos fold  and browse the results.

---

## 4.5 Options — :options

Every option is typed (a boolean, a number, a choice) and documented. Set one
for this session with `:set` (lesson 7), or for good in your config file:

```toml
[editor]
wrap = true
tabstop = 4
```

Or browse them all in a form: `:options` lists every option with its value.
Edit one in place, and `:w` writes it to your config file.

**Exercise:** Open `:options` and look around. `<Esc>` comes back.

---> Run :options  to see every option.

---

## 4.6 Events

Lattice announces what happens as typed events: a document opened or saved,
the vim state changed, an option was set, a plugin loaded. Plugins and your
own config subscribe to them, which is how lattice does what vim calls
autocommands and Emacs calls hooks.

**Exercise:** List the events and what each one carries: `:describe-events`.

---> Run :describe-events  to list the events.

---

## 4.7 Your Config Is Code — init.rs

Settings go in `lattice.toml`. Anything programmable (a key binding, a
command, an event handler) goes in `init.rs`, Rust compiled to WebAssembly and
loaded at startup, sandboxed like any plugin:

```rust
impl Guest for Component {
    fn register_keymap() {
        // <C-s> in Normal mode saves.
        keymap::register_binding(BindingMode::Normal, "<C-s>", "ex:write");
    }
}
```

There is no separate config language to learn. If you can write a plugin, you
can configure lattice, and the other way round.

**Exercise:** Open the init guide: `:help init`. `<Esc>` comes back.

---> Run :help init  to open the init.rs guide.

---

## Summary

```
Two kinds of mode:  the vim state (Normal, Insert, Visual, …)
                    major mode (what the buffer is) + minor modes (features)

<C-h> k  key     <C-h> c  command   <C-h> o  option   <C-h> e  event
<C-h> m  modes here                 <C-h> K  keys here
<C-h> a  apropos                    <C-h> ?  this list

:options          every option, in a form
:describe-events  every event
:help init        programmable config
```

Press `<CR>` on the lesson card for lesson 5: windows, buffers and the
multibuffer.
