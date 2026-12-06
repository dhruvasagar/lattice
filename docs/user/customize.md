---
summary: ":customize — a group's options as an editable view: change values as text or with a click, :w applies them, :customize-save keeps them in lattice.toml."
related: [customize, ex:customize, ex:customize-save, ex:customize-reset]
---

# Customize

`:customize <name>` opens the options of a group as a buffer you can edit.
Each option is one `key = value` line with its doc under it. Change the
values the way you change any text, or click them, then `:w` to apply
them. `:customize-save` keeps them in your `lattice.toml`.

## Opening a view

| Command                         | Shows                                                |
|---------------------------------|------------------------------------------------------|
| `:customize window`             | a group of options (`:help options` lists the groups) |
| `:customize treesitter-context` | a plugin's options                                   |
| `:customize rust-mode`          | the options a mode sets                              |
| `:customize`                    | a [picker](help:picker-customize) over every group and mode that has options |

The view is a buffer named `*customize:<name>*`. `:customize <Tab>`
completes the names.

## What the view shows

The text is `lattice.toml`: any line can be copied into the file as it
is. The comments under each value give the option's doc, its default,
where its value came from (`default`, `from lattice.toml`,
`set this session`), the values it allows, and whether it is read only at
startup.

```toml
ui.window.decorations = "full"
# OS window chrome (GPUI only; ignored by the terminal UI). ...
# default full · default · one of full | none | transparent
# read once, at startup: a change applies after a restart
```

Each option folds. `<Tab>` on its value hides the comments under it and
leaves the value; `<S-Tab>` folds them all, leaving only the values. A fold
stays as you left it when the view is read again.

Each value is coloured by what it holds: a switch that is on, one that is
off, a value from a fixed set, free text. In the window, a rounded box is
drawn under each value as well, outlined in its colour and covering
exactly its characters, so nothing moves when you switch between the
window and the terminal.

## Changing values

Edit a value as you edit any text (`ci"`, `cw`, `.`, `:s`), then `:w` to
apply them for this session.

- **`:w` applies all of them or none.** If one value is one its option
  refuses, a key is not an option of the view, or the text is not TOML,
  nothing changes. The echo says why, and each refused line gets a
  `✗ not applied: …` row under it until the next `:w`.
- **A value `:w` would refuse is marked as you type**: an error sign in the
  gutter on its line, and the headerline names the problem. The headerline
  also counts the values you have changed and not yet applied.
- **A deleted line changes nothing.** To put an option back to its default,
  write the default its comment names, or put the cursor on its line and
  run `:customize-reset`, then `:w`.
- **An option read only at startup says so.** After `:w` it reports that the
  new value waits for a restart, and its comment says it is read once.

In Insert mode, `<C-Space>` after a value's `=` offers the values its
option allows, each with its doc. With `completion.auto_trigger` on,
typing a value's opening quote offers them too. A string value picked
right after the `=`, before any quote is typed, gets its quotes.

### Clicking a value

- A click on a switch's `true` or `false` writes the other one.
- A click on an enum's value opens its values at the value, each with its
  doc. The one you pick replaces the old value whole; `<Esc>` leaves it as
  it was. Typing narrows the list.
- A click anywhere else only moves the cursor.

Both are edits like any other: `:w` applies them and `u` undoes them, and
they work the same in the terminal and the window.

### Reading the values again

`gr`, or opening the view again, reads the values again. In a view holding
changes `:w` has not applied, opening it again keeps them, and `gr` asks
first: `y` throws them away and reads the values, `n` or `Esc` keeps them. A
value changed elsewhere (`:set`, a plugin) shows in an open view without your
pressing a key, and leaves your unapplied changes as they are.

## Keeping values

`:w` lasts for this session. `:customize-save` keeps the view's values in
your `lattice.toml`:

- It writes each value the file does not already hold, and leaves out an
  option at its default that the file does not mention.
- A key the file sets is changed where it is, in the form the file wrote
  it (a dotted key, a `[table]`, a quoted name). A key it lacks is added
  above its first `[table]`. Comments and layout stay.
- `:customize-save <file>` writes another file, given as an absolute path
  or under `~/`.
- It refuses while the view holds edits `:w` has not applied, since it
  saves what the options hold: `:w` them first, or undo them with `u`. It
  also refuses while the file is open with unsaved changes.

Your `init.rs` runs after `lattice.toml` at every start. An option it sets
says so in the view, and saving one warns that `init.rs` wins.

An option that another option's name extends is written as one quoted key,
`"display.indent-guides" = true`, because TOML cannot hold a value at
`display.indent-guides` and a table there for
`display.indent-guides.char`. `lattice.toml` reads that spelling too.

## Keys and commands

| Key / command            | Does                                          |
|--------------------------|-----------------------------------------------|
| `:w`                     | apply every value, or none                    |
| `gr`                     | read the values again                         |
| `<Tab>` / `<S-Tab>`      | fold this option's doc / fold them all        |
| `<C-Space>` (Insert)     | offer the values this option allows           |
| click                    | toggle a switch, or offer an enum's values    |
| `:customize-reset`       | write the default on the cursor's line        |
| `:customize-save [file]` | keep the values in `lattice.toml` (or `file`) |

## Theming

The value colours and the window's box are theme elements:

```
:set theme.field.toggle.on.fg=#a6e3a1
:set theme.field.toggle.off.fg=#6c7086
:set theme.field.choice.fg=#89b4fa
:set theme.field.text.fg=#cdd6f4
:set theme.field.widget.bg=#313244
```

## See also

- `:help options` — what options are, groups, `:set`, and where to set what.
- `:help init` — `init.rs`, for settings that need code.
- `:describe-option <name>` — everything about one option.
