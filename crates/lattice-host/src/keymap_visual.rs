//! Visual-mode binding registration + drift-test helpers.
//!
//! Audit slice 8.e. The second mode migrated off `input::translate`'s
//! hand-rolled match table; follows the [slice 8.d
//! template][crate::keymap_replace] (`register_<mode>_bindings` +
//! `dispatch_<mode>` + drift test against a frozen reference body
//! of the legacy translator).
//!
//! ## Surface
//!
//! Visual mode is the same chord table for charwise / linewise /
//! blockwise -- the kind only changes how `Range::Selection`
//! resolves at operator-dispatch time (see
//! `lattice-grammar::dispatcher` §5.2.3). Two block-only
//! exceptions land before the trie lookup:
//!
//! - `I` -> [`Action::EnterBlockVisualInsert`] (blockwise only)
//! - `A` -> [`Action::EnterBlockVisualAppend`] (blockwise only)
//!
//! These are pre-dispatch overrides rather than a separate
//! `BindingMode::VisualBlock` -- the architecture's eventual model
//! is a minor-mode layer pushed at blockwise entry / popped at
//! exit (see `docs/dev/architecture/keymap-architecture.md` §5.3); slice 8.e keeps
//! the surgical pre-check until that layer machinery lands. The
//! drift test below pins the kind branch so a future graduation
//! to `push_layer` is mechanical.
//!
//! Common-to-all-kinds bindings registered by
//! [`register_visual_bindings`]:
//!
//! - **Exits**: `<Esc>` / `v` / `V` -> `ExitVisual`.
//! - **Motions** (extend the selection): `h` / `<Left>` /
//!   `j` / `<Down>` / `k` / `<Up>` / `l` / `<Right>` /
//!   `0` / `<Home>` / `$` / `<End>` / `^` / `w` / `b` / `e` /
//!   `W` / `B` / `E` / `}` / `{` / `)` / `(` / `G`. Each binds
//!   to `CommandInvocation::of(motion.0)` -- the
//!   non-`legacy_action` path; the dispatcher returns
//!   `Action::Invoke(command.command.clone())`.
//! - **Operators on selection**: an operator acts on the active
//!   selection BY DESIGN, so its Visual binding is generated once at
//!   operator registration, NOT hand-listed here. Every operator
//!   ([`crate::keymap_normal::register_operator_bindings`] -- builtin `d` / `c`
//!   / `y` / `>` / `<`, case `gU` / `gu` / `g~`, contributed `zn`, ...)
//!   binds its trigger chord to
//!   `CommandInvocation::of(op.0).with_range(Range::Selection)`; the
//!   operator dispatcher's range walker resolves `Range::Selection`
//!   against the active visual selection. The ONLY operator entries
//!   that remain in [`register_visual_bindings`] are the two
//!   Visual-only ALIASES `x` -> delete and `s` -> change (in Normal
//!   `x` / `s` are different commands, so they are not the operators'
//!   trigger chord and cannot come from the registration).
//! - **Text objects** (set the selection to the object's span):
//!   `i<obj>` / `a<obj>` for every object in the SHARED
//!   [`crate::keymap_normal::text_object_rows`] table -- `viw`,
//!   `vaw`, `vi{`, `vap`, `vaf` (function), `vac` (class),
//!   `vaC` (comment), ... These are TWO-key chords resolved by
//!   the same partial-chord machinery Normal mode uses (`i` / `a`
//!   absorbs into the host's `partial_chord`, the object char
//!   resolves the pair); see [`dispatch_visual`]. Each binds to a
//!   bare `CommandInvocation::of(tobj.0)`, which the grammar's
//!   `execute_text_object` turns into an `Effect::SelectionChange`
//!   spanning the object. There is ZERO per-object code: the
//!   binder iterates the shared table, so Visual and the Normal
//!   operator-pending resolver can never drift.
//!
//! Slice 8.e's net win: every motion / operator binding moves
//! off the `legacy_action` bridge and onto a real
//! `CommandInvocation`. Only the three `ExitVisual` shapes plus
//! the two block-only `Enter*` paths still carry a `legacy_action`
//! -- they don't have a `CommandInvocation` peer today.

use lattice_grammar::SourceLocation;
use lattice_grammar::VisualKind;
use lattice_grammar::builtins::Builtins;
use lattice_grammar::command::CommandInvocation;
use lattice_syntax::SyntaxTextObjectIds;

use crate::action::Action;
use crate::actions::ActionIds;
use crate::chord::{KeyChord, KeyMods, SpecialKey};
use crate::keymap::BindingMode;
use crate::keymap_registry::KeymapHandle;
use crate::keymap_trie::{CharArg, ChordPattern, KeymapLayer, LookupResult};

/// Register every chord the legacy `input::translate_visual`
/// recognised into the supplied handle's `Builtin` layer under
/// `BindingMode::Visual`. Called at App startup; the registration
/// captures `builtins`'s motion / operator ids by value, so the
/// resulting `BoundCommand`s never re-resolve at lookup time.
///
/// Sources are tagged at this file + line so `:describe-key`
/// shows e.g.
/// `h -> motion:char-left  (builtin, keymap_visual.rs:NN)`.
pub fn register_visual_bindings(
    handle: &KeymapHandle,
    builtins: &Builtins,
    actions: &ActionIds,
    syntax_textobjects: &SyntaxTextObjectIds,
) {
    let layer = KeymapLayer::Builtin;
    let mode = BindingMode::Visual;

    // Exit: <Esc>. Promoted to typed `ExitVisual` action in slice 8.i.1.h.
    handle.bind(
        layer,
        mode,
        &[ChordPattern::Literal(KeyChord::special(SpecialKey::Esc))],
        CommandInvocation::of(actions.exit_visual),
        source(),
    );
    // `v` / `V` / `<C-v>` (and `<C-q>`, its terminal-safe twin) are vim's
    // kind keys: the CURRENT kind's key leaves Visual, another kind's key
    // switches the selection to that kind in place (`vV` is linewise over
    // the same anchor and head). Bound to the entry actions, whose handler
    // (`Editor::do_enter_visual`) already does exactly that. They were bound
    // to `exit_visual`, so `vV` left Visual, and `<C-v>` was unbound here.
    for (chord, action) in [
        (KeyChord::char('v'), actions.enter_visual_charwise),
        (KeyChord::char('V'), actions.enter_visual_linewise),
        (KeyChord::ctrl('v'), actions.enter_visual_blockwise),
        (KeyChord::ctrl('q'), actions.enter_visual_blockwise),
    ] {
        handle.bind(
            layer,
            mode,
            &[ChordPattern::Literal(chord)],
            CommandInvocation::of(action),
            source(),
        );
    }

    // `:` -- enter the command line from Visual (vim's `:'<,'>`). The
    // `EnterCommandLine` handler is Visual-aware: it captures the
    // selection into `last_visual` (so `'<` / `'>` and `Range::Selection`
    // resolve to it) and prefills the cmdline with `'<,'>`. Without this
    // binding `:` was unbound in Visual → `dispatch_visual` returned
    // `Action::None`, so you could not invoke ANY command (`:s`,
    // `:narrow`, `:w`, …) from a selection.
    handle.bind(
        layer,
        mode,
        &[ChordPattern::Literal(KeyChord::char(':'))],
        CommandInvocation::of(actions.enter_command_line),
        source(),
    );

    // `o` -- swap the cursor to the other end of the selection so the
    // next motion / text object alters that end (vim's Visual `o`).
    handle.bind(
        layer,
        mode,
        &[ChordPattern::Literal(KeyChord::char('o'))],
        CommandInvocation::of(actions.swap_visual_ends),
        source(),
    );

    // VM.1 (2026-09-15): motions are NOT listed here any more, neither the
    // builtin ones nor TSM.4's sixteen structural ones. They are DERIVED from
    // each binding's command kind: since VM.4 the keymap mirrors every
    // `CommandKind::Motion` Normal binding into Visual at the write
    // (keymap-architecture.md §15), and `keymap_normal::expand_grammar_rows`
    // adds the operator-pending peers.
    //
    // The list that used to live here was a re-registration of
    // `keymap_normal::motion_rows`, and its doc comment claimed to be a single
    // source of truth for three surfaces. It was not: `gg`, `f` / `F` / `t` /
    // `T`, `<C-d>` / `<C-u>` and `<PageUp>` / `<PageDown>` all entered the
    // Normal binder by other doors and so were dead in Visual. A second copy
    // of a list cannot notice what the first one never had, and a plugin motion
    // had no route into either copy — org's `[[` moved the cursor in Normal and
    // did nothing here.
    //
    // What remains below is what is genuinely Visual-SPECIFIC: chords that mean
    // something different here than in Normal.

    // Visual-only operator ALIASES. The canonical operator trigger
    // chords (`d` / `c` / `y` / `>` / `<`, case `gU` / `gu` / `g~`,
    // contributed `zn`, ...) are deliberately NOT listed here: every
    // operator gets its Visual selection-bind intrinsically from
    // [`crate::keymap_normal::register_operator_bindings`] -- an operator acts on
    // the active selection BY DESIGN, so the binding is generated once
    // per operator at registration, uniformly across builtin and
    // contributed operators. What remains here are the two chords that
    // are operators ONLY in Visual: in Normal `x` is delete-char and `s`
    // is substitute, so they are not the delete / change operators'
    // trigger chord and cannot be derived from the operator registration.
    // `Range::Selection` resolves at dispatch time to the active visual
    // region.
    let operator_aliases: &[(ChordPattern, lattice_grammar::registry::OperatorId)] = &[
        (literal(KeyChord::char('x')), builtins.delete),
        (literal(KeyChord::char('s')), builtins.change),
    ];
    for (chord, op) in operator_aliases {
        handle.bind(
            layer,
            mode,
            std::slice::from_ref(chord),
            CommandInvocation::of(op.0).with_range(lattice_grammar::Range::Selection),
            source(),
        );
    }

    // `p` / `P` over a selection replace it with the register. Not the
    // Normal bindings mirrored: in Normal they put beside the cursor; here
    // the selection goes first.
    for (key, action) in [
        ('p', actions.put_over_selection),
        ('P', actions.put_over_selection_keep),
    ] {
        handle.bind(
            layer,
            mode,
            &[literal(KeyChord::char(key))],
            CommandInvocation::of(action),
            source(),
        );
    }

    // `r<X>` -- replace every selected char with X (vim's Visual `r`).
    // A two-key wildcard: `[r]` alone returns Partial, so `dispatch_visual`
    // absorbs it into `partial_chord`; `[r, CharLiteral]` then folds the
    // captured char into the operator's `Args::Char` via
    // `action_from_bound_with_capture`. `Range::Selection` resolves to the
    // active region at dispatch time; the `replace-char` operator overwrites
    // every non-newline char in it and the host auto-exits Visual after the
    // operator, exactly as `d` / `c` / `y` do. Unlike the Normal-mode `r`
    // binding there is no target motion, so the captured char routes
    // straight to the operator's args.
    handle.bind(
        layer,
        mode,
        &[
            literal(KeyChord::char('r')),
            ChordPattern::CharLiteral(CharArg::Text),
        ],
        CommandInvocation::of(builtins.replace_char.0)
            .with_range(lattice_grammar::Range::Selection),
        source(),
    );

    // Text objects: `i<obj>` (inner) / `a<obj>` (around) set the
    // selection to the object's span -- `viw`, `vaf`, `vaC`, `vi{`,
    // ... Rows come from the SHARED
    // [`crate::keymap_normal::text_object_rows`] table, the exact
    // same table the Normal-mode operator-pending resolver consumes,
    // so `viw` / `vaf` and `diw` / `daf` can never drift and there is
    // ZERO per-object code here. A bare text-object invocation
    // dispatches through the grammar's `execute_text_object`, which
    // returns `Effect::SelectionChange` spanning the object; the host
    // adopts both endpoints (see the `Effect::SelectionChange` arm in
    // `dispatch.rs`). The two-key chord (`[i, w]`) resolves via the
    // same partial-chord machinery Normal uses -- see `dispatch_visual`.
    for (chord_aliases, inner_id, around_id) in
        crate::keymap_normal::text_object_rows(builtins, syntax_textobjects)
    {
        for (prefix_char, tobj) in [('i', inner_id), ('a', around_id)] {
            for chord in &chord_aliases {
                handle.bind(
                    layer,
                    mode,
                    &[literal(KeyChord::char(prefix_char)), chord.clone()],
                    CommandInvocation::of(tobj.0),
                    source(),
                );
            }
        }
    }
}

fn literal(chord: KeyChord) -> ChordPattern {
    ChordPattern::Literal(chord)
}

fn source() -> SourceLocation {
    // Per-row file + caller line would require a macro; the
    // line-of-this-helper is fine for slice 8.e -- the motion /
    // operator id in the bound command already disambiguates the
    // entry to `:describe-key`. A row-precise capture lands when
    // the catalog enumeration replaces these inline calls (slice
    // 8.i).
    SourceLocation::builtin_file(file!(), line!())
}

/// Strip SHIFT / ALT / SUPER for the Visual trie lookup -- the
/// catalog binds bare chords only (SHIFT on bare letters is already
/// folded into the case by `KeyChord::from_event`). CTRL is filtered
/// by the caller before this runs. Same treatment as Normal /
/// Replace mode -- legacy `translate_visual` matched on `event.code`
/// alone after the CONTROL guard, so non-CONTROL modifiers are
/// transparent.
/// What [`lookup_visual_chord`] matched with, and the chord that produced it.
struct VisualLookup {
    result: LookupResult,
    resolved: KeyChord,
}

/// Look `path` up RAW first, falling back to the normalized form.
///
/// OS.0d, and the third and last copy of the defect OS.0b found in Insert and
/// OS.0c found in Normal. `normalize_for_visual_lookup` strips ALT and SUPER —
/// and, unlike its two siblings, SHIFT as well — off every incoming chord
/// before any lookup, so a mode declaring `binding-mode: visual` on
/// `<M-Right>` or `<M-S-Right>` registers correctly and can never fire.
///
/// The extra SHIFT strip is why this needed its own helper rather than reusing
/// Normal's: `<M-S-Right>` differs from `<M-Right>` only in SHIFT, so a
/// normalize-first lookup collapses the two org verbs onto one. Raw-first
/// separates them and the fallback still answers for every bare-chord binding
/// the Visual catalog has always relied on — `V` then `d` is unaffected,
/// because raw and normalized are the same chord there.
fn lookup_visual_chord(
    handle: &KeymapHandle,
    path: &[KeyChord],
    chord: KeyChord,
    active_minor_modes: &[lattice_mode::ModeId],
) -> VisualLookup {
    let mut raw_path: Vec<KeyChord> = path.to_vec();
    raw_path.push(chord);
    let raw = handle.lookup_with_context(BindingMode::Visual, &raw_path, active_minor_modes);
    if matches!(raw, LookupResult::Bound { .. } | LookupResult::Partial) {
        return VisualLookup {
            result: raw,
            resolved: chord,
        };
    }
    let normalized = normalize_for_visual_lookup(chord);
    if normalized == chord {
        return VisualLookup {
            result: raw,
            resolved: chord,
        };
    }
    let mut normalized_path: Vec<KeyChord> = path.to_vec();
    normalized_path.push(normalized);
    VisualLookup {
        result: handle.lookup_with_context(
            BindingMode::Visual,
            &normalized_path,
            active_minor_modes,
        ),
        resolved: normalized,
    }
}

fn normalize_for_visual_lookup(chord: KeyChord) -> KeyChord {
    KeyChord {
        key: chord.key,
        mods: chord
            .mods
            .without(KeyMods::SHIFT)
            .without(KeyMods::ALT)
            .without(KeyMods::SUPER),
    }
}

/// Dispatch a Visual-mode key event through the keymap registry.
///
/// 1. CONTROL-bearing key -> `Action::None`. (Legacy short-
///    circuited `CONTROL` and only `CONTROL`.)
/// 2. Mid-sequence (a text-object prefix `i` / `a` already in
///    `partial_chord`): resolve `[partial_chord..., chord]` against
///    the Visual catalog. This is the SAME partial-chord machinery
///    Normal mode uses -- `viw` is `v` then the two-key chord
///    `[i, w]`, `vaf` is `[a, f]`, etc. There is NO per-object code:
///    every text object in [`crate::keymap_normal::text_object_rows`]
///    works automatically, exactly as the user asked ("we shouldn't
///    have to do any custom handling of any text objects").
/// 3. Fresh keystroke. Blockwise overlay: `Char('I')` / `Char('A')`
///    go to `EnterBlockVisualInsert` / `EnterBlockVisualAppend`
///    before lookup. Charwise / linewise fall through.
/// 4. Single-chord lookup. `Bound` -> `Invoke` (folding any wildcard
///    capture); `Partial` -> `AbsorbPartialChord` (a bare `i` / `a`
///    starts a text object -- absorb it so the next key resolves the
///    pair); `Unbound` -> `Action::None`.
///
/// `partial_chord` is the host's running multi-key prefix (the same
/// `Editor::partial_chord` the Normal path threads); it is empty on a
/// fresh chord and holds the absorbed `[i]` / `[a]` mid-text-object.
pub fn dispatch_visual(
    handle: &KeymapHandle,
    chord: &KeyChord,
    kind: VisualKind,
    partial_chord: &[KeyChord],
    active_minor_modes: &[lattice_mode::ModeId],
) -> Action {
    // SN.3d.2: `<C-g>` toggles Visual → Select (reserved in both modes
    // for the toggle; select-mode.md §4). Must precede the CONTROL
    // short-circuit below — symmetric with `translate_select`, which
    // handles `<C-g>` as a hardcoded mode-control chord on the Select
    // side. `<C-g>` is otherwise unbound in Visual today.
    if chord.mods.ctrl() && matches!(chord.key, crate::chord::KeyKind::Char('g')) {
        return Action::ToggleVisualSelect;
    }
    // CG.1 (2026-08-07): the blanket `if chord.mods.ctrl() { return
    // Action::None }` that used to sit here is GONE. It short-circuited
    // every CONTROL chord before the trie was consulted, so a binding
    // registered under `BindingMode::Visual` with a CTRL chord could
    // never fire — the same defect PBH.3 fixed in Normal, where the
    // count-digit guard made every `<C-digit>` chord unreachable.
    //
    // It was invisible because the Visual catalog registers no CTRL
    // chords, so nothing in-tree noticed. Plugins can: `keymap_host.rs`
    // maps WIT `Visual` / `Select` straight through, so a plugin binding
    // `<C-x>` in Visual got silent nothing — an extensibility hole
    // (paramount goal #2), not just a missing feature.
    //
    // The trie is authoritative now. `<C-g>` above stays a hardcoded
    // arm because SN.3d's toggle is mode *control* (it changes which
    // dispatcher runs), not a command lookup.

    // Mid-sequence: a text-object prefix was absorbed last keystroke.
    // Resolve the full path; the blockwise `I` / `A` overlay does not
    // apply here (it is a fresh-chord-only shortcut).
    if !partial_chord.is_empty() {
        let found = lookup_visual_chord(handle, partial_chord, *chord, active_minor_modes);
        return match found.result {
            LookupResult::Bound { command, captured } => {
                crate::keymap_normal::action_from_bound_with_capture(&command, &captured)
            }
            LookupResult::Partial => Action::AbsorbPartialChord(found.resolved),
            LookupResult::Unbound => Action::None,
        };
    }

    if matches!(kind, VisualKind::Blockwise) {
        match chord.key {
            crate::chord::KeyKind::Char('I') => return Action::EnterBlockVisualInsert,
            crate::chord::KeyKind::Char('A') => return Action::EnterBlockVisualAppend,
            _ => {}
        }
    }
    let found = lookup_visual_chord(handle, &[], *chord, active_minor_modes);
    let chord = found.resolved;
    match found.result {
        LookupResult::Bound { command, captured } => {
            crate::keymap_normal::action_from_bound_with_capture(&command, &captured)
        }
        // A bare `i` / `a` is a text-object prefix: absorb it so the
        // next key resolves `[i / a, obj]`. (Before text objects
        // landed, Visual had no multi-key chords and this returned
        // `Action::None`.)
        LookupResult::Partial => Action::AbsorbPartialChord(chord),
        LookupResult::Unbound => Action::None,
    }
}

/// OS.0d regression tests: the Visual peer of `keymap_insert::os0b_tests` and
/// `keymap_normal::os0c_tests`.
///
/// Visual's normalize strips SHIFT as well as ALT and SUPER, which is why it
/// needed its own helper: `<M-S-Right>` differs from `<M-Right>` only in SHIFT,
/// so normalizing first collapses two distinct org verbs onto one binding.
#[cfg(test)]
mod os0d_tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;
    use crate::chord::{KeyKind, SpecialKey};
    use crate::keymap_trie::{ChordPattern, KeymapLayer};
    use lattice_grammar::SourceLocation;
    use lattice_grammar::command::CommandInvocation;
    use lattice_mode::ModeId;
    use lattice_protocol::ids::CommandId;

    fn source() -> SourceLocation {
        SourceLocation::builtin_file(file!(), line!())
    }

    fn lit(chord: KeyChord) -> ChordPattern {
        ChordPattern::Literal(chord)
    }

    fn bound_command(result: &LookupResult) -> CommandId {
        match result {
            LookupResult::Bound { command, .. } => command.command.command,
            other => panic!("expected Bound, got {other:?}"),
        }
    }

    fn bind_visual(h: &KeymapHandle, mode: ModeId, chord: KeyChord, id: CommandId) {
        h.bind(
            KeymapLayer::MajorMode(mode),
            BindingMode::Visual,
            &[lit(chord)],
            CommandInvocation::of(id),
            source(),
        );
    }

    /// An ALT-bearing Visual binding must reach the trie as pressed.
    #[test]
    fn an_alt_bearing_visual_binding_is_reachable() {
        let h = KeymapHandle::new();
        let mode = ModeId::new("os0d-alt-mode");
        let id = CommandId::new(u64::MAX - 21);
        let chord = KeyChord::new(KeyKind::Special(SpecialKey::Right), KeyMods::ALT);
        bind_visual(&h, mode, chord, id);

        let found = lookup_visual_chord(&h, &[], chord, &[mode]);
        assert_eq!(bound_command(&found.result), id);
        assert_eq!(found.resolved, chord);
    }

    /// The `&[mode]` on every lookup below is load-bearing, not boilerplate:
    /// `bind_visual` binds into `KeymapLayer::MajorMode(mode)`, and since the
    /// Visual dispatcher started gating on the active-mode slice a binding is
    /// only reachable when its mode is active. These read `&[]` until then —
    /// and passed, because the lookup ignored activation for every mode in the
    /// editor. That is the bug they now have to be correct about.
    ///
    /// **The reason this needed its own helper.** `<M-S-Right>` and `<M-Right>`
    /// differ only in SHIFT, which Visual's normalize strips — so a
    /// normalize-first lookup would collapse OS.6's two verbs onto one.
    #[test]
    fn shift_alt_and_alt_are_different_bindings() {
        let h = KeymapHandle::new();
        let mode = ModeId::new("os0d-shift-mode");
        let plain = CommandId::new(u64::MAX - 22);
        let shifted = CommandId::new(u64::MAX - 23);
        let alt_right = KeyChord::new(KeyKind::Special(SpecialKey::Right), KeyMods::ALT);
        let shift_alt_right = KeyChord::new(
            KeyKind::Special(SpecialKey::Right),
            KeyMods::ALT | KeyMods::SHIFT,
        );
        bind_visual(&h, mode, alt_right, plain);
        bind_visual(&h, mode, shift_alt_right, shifted);

        assert_eq!(
            bound_command(&lookup_visual_chord(&h, &[], alt_right, &[mode]).result),
            plain
        );
        assert_eq!(
            bound_command(&lookup_visual_chord(&h, &[], shift_alt_right, &[mode]).result),
            shifted,
            "<M-S-Right> must not collapse onto <M-Right>"
        );
    }

    /// What must NOT change: the Visual catalog binds bare chords, and an
    /// incoming SHIFT-bearing chord still falls back to the bare binding.
    #[test]
    fn a_bare_binding_is_still_reached_through_the_fallback() {
        let h = KeymapHandle::new();
        let mode = ModeId::new("os0d-bare-mode");
        let id = CommandId::new(u64::MAX - 24);
        let bare = KeyChord::new(KeyKind::Special(SpecialKey::Right), KeyMods::NONE);
        bind_visual(&h, mode, bare, id);

        let shifted = KeyChord::new(KeyKind::Special(SpecialKey::Right), KeyMods::SHIFT);
        let found = lookup_visual_chord(&h, &[], shifted, &[mode]);
        assert_eq!(
            bound_command(&found.result),
            id,
            "<S-Right> with nothing claiming it still falls back to <Right>"
        );
        assert_eq!(
            found.resolved, bare,
            "and that is the form a Partial absorbs"
        );
    }
}
