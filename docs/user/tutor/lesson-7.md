# Lesson 7: Making It Yours — Themes, Options, the Modeline

You know how to edit. This last lesson is about making lattice yours: a colour
scheme, options, and the modeline at the bottom of each pane.

Every setting is a typed **option** with a name, a type, a default and a
description. `:set` changes one, `:options` lists them all, `:customize` edits
them in a form, and your config file makes a change stick.

---

## 7.1 Colour Schemes — :colorscheme

`:colorscheme` with no name opens a picker. Move through it with `j` and `k`
(or type to filter), and the whole editor recolours as you go, so you see each
theme on real text. `<Enter>` keeps one, `<Esc>` goes back to what you had.

**Exercise:** Open the theme picker, look through a few, and press `<Esc>`.

---> Run :colorscheme  with no argument to open the picker.

---

## 7.2 A Theme by Name

When you know the name, skip the picker: `:colorscheme gruvbox`, or the short
form `:colo gruvbox`. `<Tab>` after the space lists the names.

**Exercise:** Switch to gruvbox.

---> Run :colorscheme gruvbox  to switch themes directly.

---

## 7.3 Options On and Off — :set

A boolean option is on or off:

```
:set number          on
:set nonumber        off: the `no` prefix
:set number!         flip it
:set number?         show its value
```

Many have short names: `nu` for `number`, `rnu` for `relativenumber`.

**Exercise:** Line numbers are on. Turn them off, and watch the gutter go.
(`:set number` brings them back.)

---> Run :set nonumber  to turn off line numbers.

---

## 7.4 Options With a Value

Other options take a value, after an `=` with no spaces: `:set tabstop=8`,
`:set scrolloff=5`. The short name works here too: `:set ts=8`.

**Exercise:** The tab width is 4 columns. Make it 8.

---> Run :set tabstop=8  to set the tab width.

---

## 7.5 The Customize Form — :customize

You do not have to remember option names. `:customize GROUP` opens a group of
options as a form, each with its documentation and value: `:customize window`,
or a mode's options with `:customize rust-mode`. Change a value in place, and
`:w` applies it. `:customize-save` keeps it in your config file.

`:customize` on its own opens a picker over every group, to find the one you
want.

**Exercise:** Open the picker with `:customize`. Look through the groups, then
press `<Esc>`.

---> Run :customize  to pick a group of options.

---

## 7.6 The Modeline

The modeline is built from named **elements** set out in three zones: left,
center and right.

```
core.mode       NORMAL / INSERT / VISUAL …
core.path       the file's name
core.position   line and column
core.lang       the language
```

Each zone is `auto` until you name its elements, and then it shows exactly
those, in that order. On the `:` line, give the ids separated by commas:

**Exercise:** Put the position, then the language, on the right. Watch the
modeline change.

---> Run :set ui.modeline.right=core.position,core.lang  to lay out the right zone.

---

## 7.7 Separators

`ui.modeline.separator` is drawn between the elements of a zone, and
`ui.modeline.padding` is the blank margin at each end. In your config file the
zones take a list:

```toml
[ui.modeline]
left = ["core.mode", "core.path"]
right = ["core.position", "core.lang"]
separator = "|"
```

**Exercise:** Separate the elements with a `|`.

---> Run :set ui.modeline.separator=|  to separate modeline elements.

---

## The End

| Feature | Commands |
|---------|----------|
| **Themes** | `:colorscheme` (picker) · `:colorscheme NAME` · `:colo` |
| **Options** | `:set NAME` · `:set noNAME` · `:set NAME=VALUE` · `:set NAME?` |
| **Discover** | `:options` · `:customize` · `:customize GROUP` · `:apropos NAME` |
| **Modeline** | `:set ui.modeline.{left,center,right}=…` · `.separator` · `.padding` |

That is the whole tutor:

- **Lesson 1:** modes, motions, deleting, copying, changing, saving
- **Lesson 2:** the grammar: operators, text objects, counts, the dot
- **Lesson 3:** Visual mode, registers, search, substitution, macros, marks
- **Lesson 4:** modes and help: `<C-h>`, `:apropos`, events, `init.rs`
- **Lesson 5:** splits, buffers, project search, diff, language servers
- **Lesson 6:** code-aware editing: text objects, narrowing, folds, wrap
- **Lesson 7:** themes, options, the modeline

`:help` has the rest, `:apropos` finds what you cannot name, and `:tutor N`
replays any lesson for a better score.

*Happy editing.*
