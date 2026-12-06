---
summary: "customize-mode: the major mode of a *customize:<name>* view — :w applies its values, gr reads them again, <Tab> folds an option's doc, and typing a value completes from what the option allows."
related: [customize, picker-customize, refreshable-view-mode, foldable-view-mode, ex:customize, ex:customize-save]
---

# customize-mode

The major mode of the buffer [`:customize`](help:customize) opens, named
`*customize:<name>*`. Every way the view differs from a file is this mode's:

| Key / command | Does |
|---|---|
| `:w` | applies the view's values to the options, all or none; nothing reaches an option before it |
| `gr` | reads the values again; over edits `:w` has not applied it asks first |
| `<Tab>` | folds the option under the cursor: its doc, leaving its value |
| typing a value | completes from the values the option allows (`"` offers them all) |
| a click on a value | changes it |
| `:customize-save` | keeps the view's values in `lattice.toml` |

Opening the same view again reads the values again too, unless it holds
edits `:w` has not applied.

How the view is laid out, and what each line means, is under
[`:help customize`](help:customize).
