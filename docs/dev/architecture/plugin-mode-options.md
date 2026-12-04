# Mode option overrides across the plugin seam

> **Status:** built. A mode's options cross as name + string value, and plugin-declared options have their own key (§8). Sequencing and history: [slice plan](../operations/slice-plans/archive/plugin-mode-options.md).

Extends [`mode-architecture.md`](mode-architecture.md) §6 (the layered override
resolver) and [`plugin-host.md`](plugin-host.md) §5 (the `modes` seam).

## 1. The gap

A native mode says what options it needs:

```rust
fn options(&self) -> OptionOverrideSet {
    lattice_config::overrides! {
        ReadOnly = true,
        NoFile   = true,
        Number   = false,
    }
}
```

A **plugin** mode needs the same ability. `mode-declaration` (`wit/modes.wit`) carries `id`, `kind`, `activation-policy`, `capabilities`, `keymap`, `target-language` and `options: list<mode-option-override>` (§2, §7); the options list is what lets a plugin mode say what its buffers need.

**Without it, this is a mode-ownership hole, not a missing convenience.** The standing rule
is that a mode owns its full surface — keymap, lifecycle, handlers, and the
options its buffers need. A plugin mode owns everything except the last one,
and the part it cannot own is the part that decides how its buffer *behaves*:
whether it is writable, whether it wraps, whether it shows numbers, how it
folds.

The immediate consumer: org wants `foldmethod = syntax` in org buffers. If it
depends on the user setting it globally, org's folding is correct by coincidence
on one machine and wrong everywhere else. A native mode would simply declare it.

## 2. What has to cross

An `OptionOverride` is:

```rust
pub struct OptionOverride {
    pub option_type_id: TypeId,               // which option
    pub value: Arc<dyn Any + Send + Sync>,    // type-erased value
    pub priority: OverridePriority,           // Low | Normal | High
}
```

Two of those three have no WIT form. A `TypeId` is a Rust identity and a
plugin must not be able to forge one — the same rule as `CommandId`. An
`Arc<dyn Any>` is not data.

So a plugin sends the two things it *can* mean:

| WIT | Native |
|---|---|
| `name: string` | `TypeId`, resolved host-side via `ConfigRegistry::type_id_for_name` |
| `value: string` | coerced to the declaration's type through the same parser `:set name=value` uses |
| `priority` | `override-priority` enum — a straight mirror |

`overrides.rs` documents exactly this: direct `OptionOverride::new` is reserved
for the WIT plugin adapter, where declarations are runtime data and the key is
the only handle. The erased constructor exists for this caller.

### The crux: an option a plugin declared has no `TypeId`

`type_id_for_name` resolves a *native* option, because a native option is a
Rust `OptionDecl` type. An option registered through the **config seam**
(`register_plugin_option`) has no Rust type behind it, so it has no `TypeId` to
resolve — and a plugin overriding **its own** option is the obvious case (org's
`org.inline-images` in org buffers only).

This is the decision the design turns on, and §3's options differ mainly in how
they answer it.

## 3. Options

### (a) Name + string value, native options only — the first cut

`mode-declaration` carries `options: list<mode-option-override>` where the record
is `{ name, value, priority }`. The host resolves the name through
`type_id_for_name`, coerces the string, and builds an `OptionOverride`. A name
that does not resolve is **skipped with a warning naming it**.

> **UX (higher court):** org buffers fold correctly on a machine that never
> configured `foldmethod`. No flicker, no latency: overrides resolve at
> activation, which is already a layer-recompute point.
> **Paramount goals:** protects #2 (a plugin mode owns its options like a
> native one) and #3 (options stay a typed registry, not strings the mode
> interprets). Sacrifices nothing at #1; activation is not a hot path.
> **Standing-rule check (mode ownership):** satisfied for native options;
> declaration and effect both live with the mode. Not satisfied for a plugin's
> own options until (c).

### (b) Name + typed value variant — rejected

`value` as `option-value = bool | int | string` instead of a string coerced
host-side. Rejected: more WIT surface for a check the coercion already performs
(`parse_and_set` rejects a bad value and names the option either way), and the
config seam already registers options with **string** defaults, so a typed value
here would make one subsystem speak two dialects.

### (c) Name + string value, and plugin options get a key — built (§8)

As (a), plus the resolver keys on `OptionKey { Native(TypeId), Plugin(name) }`,
so a plugin can override its own options. This is the complete answer. It was
deferred behind (a) only because no consumer existed, and widening a key read per
option per buffer speculatively is abstraction for its own sake; the `refactor`
plugin supplied the consumer. The WIT record is the same under (a) and (c); only
what name resolution answers differs.

## 4. Decision

**(a) first, then (c)**, driven by heuristic #1: the smallest *correct* thing
until a consumer justifies the wider key. (a) leaves (c) reachable without
rework.

**The refusal must be loud.** A skipped override is exactly the class of
silent-nothing this codebase keeps getting bitten by (a chord that does not
fire, a menu that does not open, a language with no grammar). An unresolvable
name is a `warn!` naming the mode and the option, not a `debug!`.

## 5. Failure behaviour

- **Unknown option name** → that override is skipped, the rest of the set
  applies, and the skip is warned with the mode and name. One bad entry must
  not cost a mode its other options — the same rule the transient seam's rows
  and the capture template set follow.
- **Value that will not coerce** → same: skipped, warned, named. The coercion
  is `parse_and_set`'s, so the message is the one `:set` would have given.
- **Conflict with another mode's override** → unchanged. The existing resolver
  policy (`mode-architecture.md` §6.2) decides: last-activated among `Normal`
  wins and a `ModeEvent::OptionConflict` fires. A plugin mode is not special.
- **Conflict with the user's own `:set`** → unchanged, and worth stating
  because it is the question users ask: the layered resolver's precedence is
  what it already is. A mode override is a *layer*, not a write.

## 6. Paramount-goal alignment

**#2 Extensibility.** The goal this serves: a plugin mode becomes able to own
the last part of its surface it could not.

**#3 Vim modal editing.** Options stay a typed registry with one dispatcher.
A plugin declares an override in the same vocabulary `:set` uses; it does not
get a private settings channel.

**#1 Performance.** Overrides resolve at mode activation, which already
recomputes the layer stack. No per-keystroke or per-frame cost.

## 7. Tests the contract needs

A plugin mode's override reaches `ResolvedOptions` for its buffers and **not**
for others; an unknown name is skipped and warned with the rest applying; the
user's global setting is unaffected outside the mode; two modes overriding the
same option resolve by the existing conflict policy rather than a plugin-specific
one.

---

## 7a. User overrides for a mode you do not own

`mode-declaration.options` lets a mode declare options for **its own** buffers. It does not let a
*user* say "wrap in org buffers" — `mode-declaration.options` is a declaration,
so only whoever declares the mode can use it, and a user's `init.rs` does not
declare `org-mode`.

The mechanism for that is the **event bus**, not a second declaration seam, and
the reason is uniformity: the mode dispatcher publishes `MajorEntered` /
`MajorExiting` / `MinorActivated` / `MinorDeactivated` without knowing whether
the mode came from the built-in table, a core plugin, or an external one. A
subscription keys on the mode *id* at activation time, so it works the same for
all three by construction. This is `add-hook 'org-mode-hook` in this editor's
vocabulary, and design.md §5.10's "hooks ≡ autocmds ≡ typed event
subscriptions" is the claim it makes good on.

```rust
// init.rs
events::subscribe(&EventFilter {
    kinds: Some(vec![EventKind::MajorEntered]),
    major_modes: Some(vec!["org-mode".to_string()]),
    ..
}, ON_ORG);

fn on_event(handler: u32, ev: Event) {
    if let (ON_ORG, Event::MajorEntered(l)) = (handler, &ev) {
        config::set_option_in_buffer(l.buffer, "autowrap", "all");
    }
}
```

### 7a.1 Two seams this needs

**`minor_modes` on `EventFilter`.** `event_major_mode` answers `None` for the minor lifecycle, so a
`major_modes`-constrained subscription to `MinorActivated` would match *nothing*,
and an unconstrained one *everything*. A subscriber wanting one minor would have
to compare names in its own handler, which for a plugin is a WASM crossing per
activation per buffer to do nothing. `minor_modes` filters host-side.

Kept as a **separate field** rather than merged into one `modes` list: the two
ask different questions. `major_modes` means *the buffer is entering one of
these majors* (§7.4's minor-activation allowlist); `minor_modes` means *this
specific minor turned on*. A merged field answers both at once, so a
subscription meaning the second would also fire on a major sharing the name —
and mode ids are user-chosen strings, so that collision is available to anyone.
Constraining both matches nothing, since no event carries both names.

**`set-option-in-buffer` in the config seam.** WIT's `set-option` is the `:set`
path and writes the GLOBAL layer. A handler using it to wrap org buffers would
wrap every buffer in the editor, with nothing to unwrap on leaving. The
buffer-local layer is the scope the question actually has, and it lives on the
`Editor` (`buffer_local_overrides`) while a guest holds a `ConfigRegistry`
handle — hence a host-internal `BufferOptionOverrideRequested` bridge, the
shape `enable-mode` already uses for the same reason.

### 7a.2 Precedence, and the one place it stops

A user override **beats a mode's contribution**, which is what makes this worth
having: `recompute_options_for_buffer` ranks *Layer 1: modal-state, Layer 2:
buffer-local, Layers 3+: modes*, so buffer-local outranks every mode.

**Including against `OverridePriority::High`.** `Resolver::candidate_better`
makes `High` win *absolute* — ahead of layer rank, not within it — so a mode
declaring it was unoverridable from a user's config. That is right for the case
the rule was written for (`read-only-mode` declares `writable=false` at `High`
so no *other mode* can quietly flip it) and wrong as a general rule, because
any mode may declare `High` and a user has no way to know which did.

So `candidate_better` checks authorship first: a `BufferLocal` candidate
outranks a `ModeContribution` one, priority included. **Mode-versus-mode is
unaffected**: `read-only-mode` beats every other mode regardless of activation
order, which is the threat model `High` exists for. The person who owns the
editor can say otherwise about one buffer: a mode contribution is "a LAYER, not a
write", and a `:setlocal` in that buffer wins over it, so the user gets the last
word in their own buffer.

**`BufferLocal` only, not `GlobalConfig`.** Global config is the baseline a
mode is *supposed* to refine: org setting `foldmethod=syntax` over a global
`foldmethod=indent` is the seam working. If global config outranked modes,
`mode-declaration.options` would do nothing for any option the user had ever
set. A buffer-local value is a different act — it names one buffer, so there is
no reading under which the mode is the more specific answer.

All three directions are pinned in
`lattice-host/tests/buffer_scoped_option_override.rs`.

### 7a.3 Open: the override lands after the first paint

`MajorEntered` is published from a **spawned** cascade task, so a handler's
write arrives after the buffer has opened and rendered. For `autowrap` that is
invisible in practice; for an option that changes layout it would be a visible
re-flow of content the user did not edit, which the UX rules name as
unacceptable. `pre-plugin-loaded` sets the precedent for the fix: its delivery is
**awaited** so an `init.rs` handler can affect what the plugin then reads. The
same treatment here would cost a WASM round-trip on buffer-open (not a keystroke
path). It is not done: the flicker is predicted rather than observed, and should
be measured on a real option before event delivery semantics change for every
subscriber.

---

## 8. Plugin options get a key

§4 chose (a) and deferred (c) until a consumer existed. The consumer is the
`refactor` plugin's `refactor.declaration`, the declaration form extract writes,
which differs per language and so wants `:setlocal` in a Go buffer and a mode
override in a language's own mode. Without a key for plugin options, `:setlocal`
answers E518 and `get-option-in-buffer` can only return the global value.

**The key.** `lattice_config::OptionKey { Native(TypeId), Plugin(Arc<str>) }`,
the enum §3c named. A native option keeps its declaration `TypeId`. An option
registered through the `config` seam is keyed by its canonical name.
`ConfigRegistry::key_for_name` answers both, and resolves an alias to the
canonical name, so `:setlocal` by alias and a mode override by full name land
on one key.

**Where it is used.** `OptionOverride.key` replaces `option_type_id`.
`parse_for_buffer_local`, the parser `:setlocal`, `set-option-in-buffer` and
the plugin mode-override adapter share, returns it. The `Resolver` merges by
it.

**The per-frame read is unchanged.** §4's worry was a wider key on a path read
per option per buffer. `ResolvedOptions` keeps its `TypeId` map for native
options, so `get::<T>()` is the same single lookup it was. Plugin options a
layer overrode go in a separate map by name. That map is not seeded: a plugin
option absent from it has no override in that buffer and reads its global
value, which is what `format_resolved` (behind `get-option-in-buffer`) already
did for an option missing from the snapshot.

**What it is not.** It is not a second option system. The value is parsed and
validated by the option's own `parse_to_erased`, ranked by the same layers and
priorities, and cleared by `:setlocal name&`, as for a native option. Only
surfaces built from the compile-time declaration slices (`:customize`, the
`:options` listing) still list native options alone. `plugin_option_groups`
already covers plugin options there, by namespace.

**Rejected: a separate name-keyed store beside the resolver.** It would have
served `:setlocal` alone, with fewer touched sites. A mode overriding its own
option, the case §3c was about, would still have failed. Two override systems
with different precedence is the inferior primitive heuristic #1 forbids
keeping for the sake of a smaller diff.

> **UX (higher court):** a plugin option behaves like a native one under
> `:setlocal`, `:setlocal name?` and `name&`, and under a mode's override. No
> rendering change.
> **Paramount goals:** protects #2, since a plugin mode owns all its
> options, its own included. #1 is unchanged: the native typed read is the
> same lookup, and plugin options are read by name only on the guest's own
> `get-option-in-buffer` call.
> **Heuristic #1:** the complete answer §3c described, taken once a consumer
> existed. It was deferred because no consumer needed it, not because of the
> size of the change.
> **Heuristic #6:** no new crate. `lattice-config` widens a key it owns.

**Tests:**
- `lattice-config`: a runtime option is keyed by name, an alias resolves to
  it, its override resolves per buffer with its origin, and a snapshot
  without the override reads the global value.
- `mode_host`: a plugin mode's override of a plugin option
  crosses, keyed by name and coerced by the option's parser.
- End to end: `:setlocal refactor.declaration=…` changes what `cre` writes in
  that buffer only, leaves the global value alone, and `&` restores the
  default.

