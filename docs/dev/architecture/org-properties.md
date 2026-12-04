# Org properties and tags: allowed values, file level

Slice plan: [`slice-plans/org-pkos.md`](../operations/slice-plans/org-pkos.md).

## 1. Why this exists

A property's value and a tag are vocabulary. A note system that grades
evidence (`consensus` … `hypothesis`), ladders a status (`seed` → `teaching`)
and files notes by domain works only while every note uses the same words, and
typing them from memory is how `moderat` and `Health` get into a corpus.

Org already has the mechanism: a property's **allowed values**, declared as
`NAME_ALL`, and a **tag vocabulary**, declared in `org-tag-alist` or
`#+TAGS:`. `org-set-property` completes over the allowed values and
`org-property-next-allowed-value` steps through them; `org-set-tags-command`
completes over the vocabulary. This fragment brings those over as org has them.
None of it is specific to any note system: the vocabularies are the user's
config, and the plugin only honours them.

The second half is **where** the commands work. A roam note's metadata lives
above its first heading — the file's own `:PROPERTIES:` drawer and
`#+filetags:` — and `:org-set-property` / `:org-set-tags` were headline-only:
above the first heading one said "not inside a headline" and the other did
nothing at all. Org works on the file level there (`org-entry-put` on the
file's drawer, `#+FILETAGS:` for tags), and so must this.

## 2. Allowed values

### 2.1 Where they come from

In org's order, first found wins, for property `P`:

1. `:P_ALL:` on the entry or any ancestor heading (org's property inheritance
   applies to `_ALL` regardless of `org-use-property-inheritance`);
2. `:P_ALL:` in the file's own drawer;
3. `#+PROPERTY: P_ALL …` anywhere in the file;
4. `org.global-properties`, the config peer of `org-global-properties`.

`org.global-properties` is a list of strings in `#+PROPERTY:` syntax — each
element is what would follow the keyword:

```toml
[org]
global-properties = [
	"EVIDENCE_ALL consensus strong moderate weak expert hypothesis personal",
	"STATUS_ALL seed draft evergreen mature teaching",
]
```

The same reasoning as `org.todo-keywords`: org's own spelling is the public
syntax, a line pasted from an org file keeps its meaning, and a TOML map would
have to invent one. Values are split as org splits them — on whitespace, with
`"double quotes"` around a value that contains spaces.

### 2.2 Restricted, unless `:ETC`

Org restricts the value to the allowed set unless the set contains `:ETC`. The
same rule here: with allowed values, `:org-set-property` offers a **picker**
over them, and a value outside the set is accepted only when `:ETC` is present.
Without allowed values it is the free-text prompt it was.

The rule is enforced where the value is written, not only by what the picker
lists, so a value that arrives another way (a binding, an `init.rs` command
invoking the write with arguments) meets the same check.

For an `:ETC` set the picker's own **create row** takes the typed text. It is a
second picker source, identical but for that row: the create row is declared
per source, and a restricted set must not offer a row that would be refused. A
second prompt after an "other value" row was rejected because it is one more
step than typing the value where you are already typing. (An earlier revision
also said such a prompt would be dropped by the host. It would not: an effect
an async accept produces that the host does not apply itself is queued for the
renderer, which opens the prompt.)

### 2.3 Stepping

`:org-property-next-allowed-value [NAME]` and `-previous-` step `NAME` on the
entry at point — the file drawer above the first heading — through its allowed
values, wrapping at the end as org does. Without `NAME` they act on the
property on the cursor's line, which is what `S-<right>` / `S-<left>` do on a
property line in org, and are bound there. Off a property line those keys
decline, so they keep whatever meaning they have elsewhere. An unset property
steps to the first value going forward and the last going back. A property
with no allowed values says so rather than doing nothing.

### 2.4 Value notes

`org.property-value-notes` attaches a line of explanation to a value, shown
beside it in the picker:

```toml
[org]
property-value-notes = [
	{ property = "EVIDENCE", value = "consensus", note = "accepted by essentially all experts; replicated many times" },
	{ property = "EVIDENCE", value = "weak", note = "suggestive, few studies, or methodologically limited" },
]
```

**This one is not org's.** Org has no annotation for allowed values; a user who
wants them writes elisp around `completing-read`. It is here because a graded
vocabulary is only useful if the grades mean the same thing every time, and the
moment of choosing is when the definition is needed. It never affects what is
written or what is allowed — a note for a value outside the set is ignored, and
the set alone decides the picker's rows — so it changes nothing about the
files emacs reads.

## 3. Tags

`org.tag-alist` is the config peer of `org-tag-alist`, as a list of strings in
`#+TAGS:` syntax; a file's own `#+TAGS:` lines replace it for that file, as in
org.

```toml
[org]
tag-alist = [
	"{ @errand(e) @office(o) @home(H) }",
	"health psychology work relationships finance",
]
```

The tags prompt completes over the vocabulary and the tags already used in the
buffer — org's default when `org-complete-tags-always-offer-all-agenda-tags` is
off. An empty `#+TAGS:` is a declaration of no vocabulary, so the option does
not come back for that file.

The list travels with the prompt: `open-prompt-payload.completion` carries the
candidates and `": "` as the separators, and the host completes the tag at the
cursor itself (`rich-minibuffer.md` §6.1). The words are fixed for the life of
one prompt, which is what lets `<Tab>` and every narrowing key stay in the host
with no call back into org. Both prompts complete — a headline's tags and, above
the first heading, the file's `#+filetags:`. Fast-key characters `(e)` and group braces are parsed now, so a config
pasted from emacs is accepted whole. What they drive — org's single-key tag
selection, with `{ … }` groups mutually exclusive — is a separate slice (see
the slice plan), because it needs a transient that toggles rather than
dispatches.

## 4. File level

Above the first heading the entry is the file:

- **A property** is read from and written to the drawer that opens the file.
  When there is none, one is created at the very top — the only place org reads
  a file-level drawer from, and the place every roam note keeps its `:ID:`.
- **Tags** are `#+filetags:`. The line is edited in place, its case kept; when
  there is none, one is added after the file's leading keywords (or at the top
  when there are none).

## 5. Paramount-goal alignment

- **Performance (#1).** Nothing here is on the keystroke path. Each command
  resolves its entry on the grammar seam: the file drawer is the lines above the
  first heading, and inheritance walks the heading's ancestors. `#+PROPERTY:`
  and, for the tags prompt, `#+TAGS:` and the tags in use are read from the
  file's lines when the command runs — once per command, never per key. The
  picker's rows are the allowed values, and the prompt's candidates a list of
  tags, which the host matches natively.
- **Extensibility (#2).** A note system's vocabulary is config in org's own
  syntax, not code in the plugin and not a plugin of its own.
- **Modal grammar (#3).** Every action is an ex-command with arguments
  (`:org-set-property EVIDENCE`, `:org-property-next-allowed-value STATUS`), so
  a binding or an `init.rs` command reaches it as it would any other.

## 6. Rejected alternatives

- **A plugin option per note system** ("evidence grades", "status ladder"):
  the general mechanism already exists in org and covers every such
  vocabulary; a specific one would be a second way to say the same thing.
- **Notes inside `global-properties`** (`"EVIDENCE_ALL consensus:accepted…"`):
  it would change what `_ALL` means, so the same line would mean different
  things in emacs and here.
- **Enforcing exclusive tag groups on a typed tags line.** Org enforces groups
  only in single-key selection; a typed line is taken as written. Enforcing
  them on submit would silently drop a tag the user typed.
