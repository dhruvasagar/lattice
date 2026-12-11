#![allow(clippy::unwrap_used, clippy::panic)]
//! Criterion benchmarks for the keymap dispatch path
//! (audit slice 8 / M3).
//!
//! The keystroke path runs `KeyEvent → KeyChord → trie lookup
//! → CommandInvocation` at human typing rates (10s of events
//! per second on the input thread). Each stage has a budget:
//!
//! - **`KeyEvent → KeyChord`** -- input-thread normalisation;
//!   target sub-100ns.
//! - **`KeyChord → String`** -- `:describe-key`, macro
//!   recording, future config dump. Off the keystroke path
//!   per se but called for every key during chord-capture.
//!   Sub-microsecond is plenty.
//! - **`&str → KeyChord` / `&str → Vec<KeyChord>`** -- runs
//!   at startup (built-in catalog enumeration in slice 8.c)
//!   and on `:bind` invocations. Not hot, but catastrophic
//!   regression here would slow startup; bench so we notice.
//!
//! Slice 8.b will add trie-lookup benches once the
//! `KeymapTrie` type lands.

use std::sync::Arc;

use criterion::{Criterion, black_box, criterion_group, criterion_main};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};

use lattice_grammar::CommandInvocation;
use lattice_grammar::SourceLocation;
use lattice_mode::mode::ModeId;
use lattice_protocol::ids::CommandId;
use lattice_ui_tui::buffers::BufferKind;
use lattice_ui_tui::chord::{KeyChord, parse_chord_sequence};
use lattice_ui_tui::keymap::BindingMode;
use lattice_ui_tui::keymap_registry::{KeymapHandle, PushLayerKind};
use lattice_ui_tui::keymap_trie::{
    BoundCommand, CharArg, ChordPattern, KeymapLayer, KeymapTrie, LookupResult,
};
use lattice_ui_tui::{TranslateContext, translate};

fn ev(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
    KeyEvent {
        code,
        modifiers: mods,
        kind: KeyEventKind::Press,
        state: KeyEventState::NONE,
    }
}

/// `KeyEvent → KeyChord` for the most common case: a plain
/// printable letter (`j`, `w`, `a`...). Should be a few
/// register operations.
fn keychord_from_event_plain_letter(c: &mut Criterion) {
    let event = ev(KeyCode::Char('j'), KeyModifiers::NONE);
    c.bench_function("keychord_from_event_plain_letter", |b| {
        b.iter(|| {
            let chord = lattice_ui_tui::chord::from_event(black_box(&event));
            black_box(chord);
        });
    });
}

/// `KeyEvent → KeyChord` for a Ctrl-modified letter. The
/// canonicalisation step (lowercase the letter, strip
/// terminal-redundant shift) is the costliest in the
/// path; this bench guards against regression there.
fn keychord_from_event_ctrl_letter(c: &mut Criterion) {
    let event = ev(KeyCode::Char('c'), KeyModifiers::CONTROL);
    c.bench_function("keychord_from_event_ctrl_letter", |b| {
        b.iter(|| {
            let chord = lattice_ui_tui::chord::from_event(black_box(&event));
            black_box(chord);
        });
    });
}

/// `KeyEvent → KeyChord` for a special key with a modifier
/// (`<S-Tab>` via `BackTab`). Exercises the special-key
/// canonicalisation branch.
fn keychord_from_event_back_tab(c: &mut Criterion) {
    let event = ev(KeyCode::BackTab, KeyModifiers::NONE);
    c.bench_function("keychord_from_event_back_tab", |b| {
        b.iter(|| {
            let chord = lattice_ui_tui::chord::from_event(black_box(&event));
            black_box(chord);
        });
    });
}

/// `KeyChord → String` for a representative bare-letter chord.
fn keychord_to_string_plain_letter(c: &mut Criterion) {
    let chord = KeyChord::char('j');
    c.bench_function("keychord_to_string_plain_letter", |b| {
        b.iter(|| {
            let s = black_box(&chord).to_string();
            black_box(s);
        });
    });
}

/// `KeyChord → String` for a multi-modifier chord. Exercises
/// the `<C-S-c>`-shaped path that needs to allocate a small
/// String and write modifier prefixes.
fn keychord_to_string_ctrl_shift_letter(c: &mut Criterion) {
    let chord = lattice_ui_tui::chord::from_event(&ev(
        KeyCode::Char('c'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    ))
    .unwrap();
    c.bench_function("keychord_to_string_ctrl_shift_letter", |b| {
        b.iter(|| {
            let s = black_box(&chord).to_string();
            black_box(s);
        });
    });
}

/// `&str → KeyChord` for a single bare-letter chord.
fn keychord_parse_plain_letter(c: &mut Criterion) {
    c.bench_function("keychord_parse_plain_letter", |b| {
        b.iter(|| {
            let chord: KeyChord = black_box("a").parse().unwrap();
            black_box(chord);
        });
    });
}

/// `&str → KeyChord` for the busiest single-chord parse path
/// -- modifier-prefixed special key (`<C-S-Tab>`).
fn keychord_parse_modifier_special(c: &mut Criterion) {
    c.bench_function("keychord_parse_modifier_special", |b| {
        b.iter(|| {
            let chord: KeyChord = black_box("<C-S-Tab>").parse().unwrap();
            black_box(chord);
        });
    });
}

/// `parse_chord_sequence` for a typical multi-key chord. Runs
/// once per `KeymapEntry` at startup (slice 8.c), so total
/// startup cost = bindings × this bench.
fn parse_chord_sequence_multi_key(c: &mut Criterion) {
    c.bench_function("parse_chord_sequence_multi_key", |b| {
        b.iter(|| {
            let seq = parse_chord_sequence(black_box("<C-w>j")).unwrap();
            black_box(seq);
        });
    });
}

/// `parse_chord_sequence` for the canonical "two bare chars"
/// shape (`gg`, `dw`, `zt`).
fn parse_chord_sequence_two_letters(c: &mut Criterion) {
    c.bench_function("parse_chord_sequence_two_letters", |b| {
        b.iter(|| {
            let seq = parse_chord_sequence(black_box("gg")).unwrap();
            black_box(seq);
        });
    });
}

// ---------------------------------------------------------------
// KeymapTrie benches (audit slice 8.b)
//
// The trie sits behind the `Arc<ArcSwap<KeymapTrie>>` cell the
// registry handle (slice 8.c) exposes. These benches measure
// just the trie path -- ArcSwap load + lookup walk.
// ---------------------------------------------------------------

/// Build a representative trie containing the chord shapes we
/// care about: single-chord motions, two-chord prefix motions
/// (`gd`, `gg`), three-chord operator+motion (`d` `i` `w`),
/// and a wildcard for find-char (`f X`). Sized to ~16
/// bindings, which is roughly half a real mode's worth and
/// fits the lookup-path measurement we want.
fn populate_trie() -> KeymapTrie {
    let mut t = KeymapTrie::new();
    let bound = || -> Arc<BoundCommand> {
        Arc::new(BoundCommand::from_invocation(
            CommandInvocation::of(CommandId::new(0)),
            SourceLocation::synthetic("bench"),
            KeymapLayer::Builtin,
        ))
    };
    let lit = |c: char| ChordPattern::Literal(KeyChord::char(c));
    // single-chord
    for c in ['j', 'k', 'h', 'l', 'w', 'b', 'e'] {
        t.insert(&[lit(c)], bound());
    }
    // two-chord
    t.insert(&[lit('g'), lit('d')], bound());
    t.insert(&[lit('g'), lit('g')], bound());
    t.insert(&[lit('d'), lit('d')], bound());
    t.insert(&[lit('y'), lit('y')], bound());
    // three-chord (operator + i/a + text-object)
    t.insert(&[lit('d'), lit('i'), lit('w')], bound());
    t.insert(&[lit('c'), lit('i'), lit('w')], bound());
    // wildcard (find-char)
    t.insert(
        &[lit('f'), ChordPattern::CharLiteral(CharArg::Text)],
        bound(),
    );
    t.insert(
        &[lit('F'), ChordPattern::CharLiteral(CharArg::Text)],
        bound(),
    );
    t
}

/// Lookup a single-chord binding (`j`). The hot path: the
/// keystroke loop walks one descent and returns Bound.
fn keymap_trie_lookup_single(c: &mut Criterion) {
    let trie = populate_trie();
    let path = vec![KeyChord::char('j')];
    c.bench_function("keymap_trie_lookup_single", |b| {
        b.iter(|| {
            let r = trie.lookup(black_box(&path));
            black_box(r);
        });
    });
}

/// Lookup a two-chord binding (`gd`). Two descents.
fn keymap_trie_lookup_two_chord(c: &mut Criterion) {
    let trie = populate_trie();
    let path = vec![KeyChord::char('g'), KeyChord::char('d')];
    c.bench_function("keymap_trie_lookup_two_chord", |b| {
        b.iter(|| {
            let r = trie.lookup(black_box(&path));
            black_box(r);
        });
    });
}

/// Lookup a three-chord binding (`diw`). Three descents.
fn keymap_trie_lookup_three_chord(c: &mut Criterion) {
    let trie = populate_trie();
    let path = vec![
        KeyChord::char('d'),
        KeyChord::char('i'),
        KeyChord::char('w'),
    ];
    c.bench_function("keymap_trie_lookup_three_chord", |b| {
        b.iter(|| {
            let r = trie.lookup(black_box(&path));
            black_box(r);
        });
    });
}

/// Lookup that ends at a Partial (`g` -- wait for second).
/// Walks one descent; the input ends at an internal node.
fn keymap_trie_lookup_partial(c: &mut Criterion) {
    let trie = populate_trie();
    let path = vec![KeyChord::char('g')];
    c.bench_function("keymap_trie_lookup_partial", |b| {
        b.iter(|| {
            let r = trie.lookup(black_box(&path));
            black_box(r);
        });
    });
}

/// Lookup that ends at Unbound (`q` -- not in this trie).
/// Worst-case dispatch shape: HashMap miss at root, return.
fn keymap_trie_lookup_unbound(c: &mut Criterion) {
    let trie = populate_trie();
    let path = vec![KeyChord::char('q')];
    c.bench_function("keymap_trie_lookup_unbound", |b| {
        b.iter(|| {
            let r = trie.lookup(black_box(&path));
            black_box(r);
        });
    });
}

/// Lookup that crosses a wildcard (`f x` -> bound, captured
/// `['x']`). Branches to the `char_wildcard` slot after the
/// exact-match miss + allocates the small `Vec<char>` of
/// captures.
fn keymap_trie_lookup_wildcard(c: &mut Criterion) {
    let trie = populate_trie();
    let path = vec![KeyChord::char('f'), KeyChord::char('x')];
    c.bench_function("keymap_trie_lookup_wildcard", |b| {
        b.iter(|| {
            let r = trie.lookup(black_box(&path));
            // black_box the result variant so the optimizer
            // doesn't elide the captured-vec construction.
            match r {
                LookupResult::Bound { captured, .. } => {
                    black_box(captured);
                }
                _ => unreachable!("populated trie has wildcard f"),
            }
        });
    });
}

/// `merge_over` cost for a base trie + a small overlay.
/// Models the registry's layer-stack collapse on minor-mode
/// push -- happens off the keystroke path, but should stay
/// sub-millisecond.
fn keymap_trie_merge_overlay(c: &mut Criterion) {
    let base = populate_trie();
    let mut over = KeymapTrie::new();
    let bound = Arc::new(BoundCommand::from_invocation(
        CommandInvocation::of(CommandId::new(0)),
        SourceLocation::synthetic("bench-overlay"),
        KeymapLayer::User,
    ));
    let lit = |c: char| ChordPattern::Literal(KeyChord::char(c));
    over.insert(&[lit('d'), lit('d')], Arc::clone(&bound));
    over.insert(&[lit('y'), lit('y')], Arc::clone(&bound));
    c.bench_function("keymap_trie_merge_overlay", |b| {
        b.iter(|| {
            let mut merged = base.clone();
            merged.merge_over(black_box(&over));
            black_box(merged);
        });
    });
}

// ---------------------------------------------------------------
// KeymapRegistry benches (audit slice 8.c)
//
// End-to-end keystroke path: `ArcSwap::load` + per-mode trie
// lookup. This is the actual cost the input dispatcher will
// pay on every keypress -- everything below is a sub-step
// already benched separately.
// ---------------------------------------------------------------

fn populated_handle() -> KeymapHandle {
    let h = KeymapHandle::new();
    let lit = |c: char| ChordPattern::Literal(KeyChord::char(c));
    let invocation = || CommandInvocation::of(CommandId::new(0));
    let src = || SourceLocation::synthetic("bench");
    // Spread bindings across modes the way a real boot does:
    // some Normal, some Visual, some Insert. ~16 entries per
    // mode is below the eventual ~70 in real Normal but enough
    // to exercise HashMap lookup + ArcSwap load realistically.
    for c in [
        'j', 'k', 'h', 'l', 'w', 'b', 'e', 'g', 'd', 'y', 'c', 'p', 'P', 'u', 'r',
    ] {
        h.bind(
            KeymapLayer::Builtin,
            BindingMode::Normal,
            &[lit(c)],
            invocation(),
            src(),
        );
    }
    h.bind(
        KeymapLayer::Builtin,
        BindingMode::Normal,
        &[lit('g'), lit('d')],
        invocation(),
        src(),
    );
    h.bind(
        KeymapLayer::Builtin,
        BindingMode::Normal,
        &[lit('g'), lit('g')],
        invocation(),
        src(),
    );
    h.bind(
        KeymapLayer::Builtin,
        BindingMode::Normal,
        &[lit('d'), lit('i'), lit('w')],
        invocation(),
        src(),
    );
    for c in ['j', 'k', 'h', 'l', 'd', 'y', 'c', 'v'] {
        h.bind(
            KeymapLayer::Builtin,
            BindingMode::Visual,
            &[lit(c)],
            invocation(),
            src(),
        );
    }
    for c in ['<', '>'] {
        h.bind(
            KeymapLayer::Builtin,
            BindingMode::Insert,
            &[lit(c)],
            invocation(),
            src(),
        );
    }
    h
}

/// Hot path. Single-chord lookup through the registry handle:
/// `ArcSwap::load` + per-mode `HashMap::get` + the trie walk
/// from slice 8.b. The number a real keystroke pays.
fn keymap_handle_lookup_single(c: &mut Criterion) {
    let h = populated_handle();
    let path = vec![KeyChord::char('j')];
    c.bench_function("keymap_handle_lookup_single", |b| {
        b.iter(|| {
            let r = h.lookup(BindingMode::Normal, black_box(&path));
            black_box(r);
        });
    });
}

/// Hot path. Two-chord lookup through the handle (`gd`).
fn keymap_handle_lookup_two_chord(c: &mut Criterion) {
    let h = populated_handle();
    let path = vec![KeyChord::char('g'), KeyChord::char('d')];
    c.bench_function("keymap_handle_lookup_two_chord", |b| {
        b.iter(|| {
            let r = h.lookup(BindingMode::Normal, black_box(&path));
            black_box(r);
        });
    });
}

/// Hot path. Three-chord lookup through the handle (`diw`)
/// -- the deepest realistic lookup. End-to-end keystroke
/// path including ArcSwap load.
fn keymap_handle_lookup_three_chord(c: &mut Criterion) {
    let h = populated_handle();
    let path = vec![
        KeyChord::char('d'),
        KeyChord::char('i'),
        KeyChord::char('w'),
    ];
    c.bench_function("keymap_handle_lookup_three_chord", |b| {
        b.iter(|| {
            let r = h.lookup(BindingMode::Normal, black_box(&path));
            black_box(r);
        });
    });
}

// ---------------------------------------------------------------
// Slice 8.i.4 dispatcher end-to-end benches
//
// Slices 8.i.0-8.i.4 retired the per-`Pending` `match` body in
// `compute_normal_action` in favour of a `partial_chord` stack
// + trie lookup driven by the catalog's chord notation. The
// trie-lookup half is already covered above; these benches
// pin the **full `translate()` round-trip** -- i.e. the cost a
// real keystroke pays through the App's input thread, including
// the ArcSwap load, the per-mode dispatch fan-out, and any
// `AbsorbPartialChord` / `AbsorbOperatorPrefix` short-circuit
// that the new dispatch shape introduces. If a future slice
// regresses dispatch latency, these rows surface it before the
// trie-only rows do.
// ---------------------------------------------------------------

/// Build a `KeymapHandle` populated by the production
/// `register_*_bindings` calls -- same wiring `App::default`
/// runs at boot. Used by the `translate_*` benches below so
/// they exercise the actual catalog, not a synthetic stand-in.
fn production_keymap() -> (
    KeymapHandle,
    lattice_grammar::builtins::Builtins,
    lattice_ui_tui::actions::ActionIds,
) {
    let mut r = lattice_grammar::CommandRegistry::new();
    let b = lattice_grammar::builtins::populate(&mut r);
    let _ex = lattice_grammar::ex_commands::populate(&mut r);
    let a = lattice_ui_tui::actions::populate(&mut r, &b);
    let so = lattice_syntax::register_syntax_text_objects(&mut r);
    let sm = lattice_syntax::register_syntax_motions(&mut r);
    let h = KeymapHandle::new();
    // VM.4: as boot does, so the translate benches below dispatch against the
    // trie the editor actually builds, with motions mirrored into Visual.
    h.set_command_registry(Arc::new(arc_swap::ArcSwap::from_pointee(r.clone())));
    lattice_ui_tui::keymap_replace::register_replace_bindings(&h, &a);
    lattice_ui_tui::keymap_visual::register_visual_bindings(&h, &b, &a, &so);
    lattice_ui_tui::keymap_insert::register_insert_bindings(&h, &a);
    lattice_ui_tui::keymap_normal::register_normal_bindings(&h, &b, &a, &so, &sm);
    // VM.1: the operator-pending rows, derived as boot derives them, so the
    // bench measures the trie the editor actually dispatches against.
    lattice_ui_tui::keymap_normal::expand_grammar_rows(
        &h,
        &r,
        &b,
        lattice_host::keymap_trie::KeymapLayer::Builtin,
    );
    (h, b, a)
}

fn translate_ctx<'a>(
    keymap: &'a KeymapHandle,
    builtins: &'a lattice_grammar::builtins::Builtins,
    partial_chord: &'a [KeyChord],
) -> TranslateContext<'a> {
    TranslateContext {
        modal: lattice_grammar::ModalState::Normal,
        builtins,
        pending_count: 0,
        op_count: 0,
        recording_macro: false,
        active_buffer: BufferKind::Document,
        completion_open: false,
        chord_capture: false,
        picker_open: false,
        insert_completion_open: false,
        snippet_active: false,
        terminal_insert_active: false,
        terminal_esc_exits: false,
        terminal_app_cursor_keys: false,
        terminal_insert_exit_pending: false,
        terminal_visual_active: false,
        keymap,
        partial_chord,
        active_minor_modes: &[],
    }
}

/// Hot path. Full `translate()` for the second key of a
/// two-chord sequence (`g` already on the partial stack;
/// the bench resolves `gd`). Exercises the post-8.i.4
/// `partial_chord` dispatch shape: trie lookup with a
/// non-empty prefix, returning a resolved `Action::Invoke`
/// (or `AbsorbPartialChord` for an unbound second key).
fn dispatch_translate_full_two_chord(c: &mut Criterion) {
    let (h, b, _) = production_keymap();
    let partial: [KeyChord; 1] = [KeyChord::char('g')];
    let event = ev(KeyCode::Char('d'), KeyModifiers::NONE);
    c.bench_function("dispatch_translate_full_two_chord", |bench| {
        bench.iter(|| {
            let action = translate(translate_ctx(&h, &b, black_box(&partial)), black_box(event));
            black_box(action);
        });
    });
}

/// Hot path. Full `translate()` for the motion key of an
/// operator-motion (`d` already on the partial stack; the
/// bench resolves `dw`). Exercises the operator-prefix
/// dispatch shape: trie lookup with `d` prefix returning a
/// resolved invocation that latches via the operator-side
/// `op_count` flow that 8.i.4.c rebuilt.
fn dispatch_translate_full_operator_motion(c: &mut Criterion) {
    let (h, b, _) = production_keymap();
    let partial: [KeyChord; 1] = [KeyChord::char('d')];
    let event = ev(KeyCode::Char('w'), KeyModifiers::NONE);
    c.bench_function("dispatch_translate_full_operator_motion", |bench| {
        bench.iter(|| {
            let action = translate(translate_ctx(&h, &b, black_box(&partial)), black_box(event));
            black_box(action);
        });
    });
}

// ---------------------------------------------------------------
// `lookup_with_context` with active modes
//
// A lookup walks the always-on layer and each active mode's layer
// together. The `keymap_handle_lookup_*` rows above cover no active
// modes. These add 1 / 2 / 3 active minors at 1 / 3-chord depth on a
// small keymap, and `keymap_lookup_builtin` covers the real one.
// ---------------------------------------------------------------

/// Add `n` distinct synthetic minor-mode keymap layers to `h`.
/// Each layer binds 3 single-chord Normal-mode rows
/// (`m{i}-j`, `m{i}-k`, `m{i}-w`); the chords don't conflict
/// with `populated_handle`'s Normal-mode rows so the lookup
/// still resolves on the same `j` / `gd` / `diw` paths the
/// non-minor benches use, with every layer in the walk.
fn push_synthetic_minor_layers(h: &KeymapHandle, n: usize) -> Vec<ModeId> {
    let mut ids = Vec::with_capacity(n);
    for i in 0..n {
        let id = ModeId::new(format!("synth-minor-{i}").as_str());
        ids.push(id);
        let mut trie = KeymapTrie::new();
        let lit = |c: char| ChordPattern::Literal(KeyChord::char(c));
        let bound = Arc::new(BoundCommand::from_invocation(
            CommandInvocation::of(CommandId::new(0)),
            SourceLocation::synthetic("bench-minor"),
            KeymapLayer::MinorMode(id),
        ));
        // Three chord rows per minor layer; distinct from
        // Normal's `j` / `k` / `w` builtin so the lookup
        // still hits `always_on`.
        trie.insert(&[lit('M')], Arc::clone(&bound));
        trie.insert(&[lit('N')], Arc::clone(&bound));
        trie.insert(&[lit('Q')], Arc::clone(&bound));
        let mut by_mode: std::collections::HashMap<BindingMode, KeymapTrie> =
            std::collections::HashMap::new();
        by_mode.insert(BindingMode::Normal, trie);
        h.push_layer(
            PushLayerKind::MinorMode(id),
            format!("synth-minor-{i}"),
            by_mode,
        );
    }
    ids
}

/// Hot path with 1 active minor. Single-chord lookup.
fn keymap_handle_lookup_with_one_minor(c: &mut Criterion) {
    let h = populated_handle();
    let active = push_synthetic_minor_layers(&h, 1);
    let path = vec![KeyChord::char('j')];
    c.bench_function("keymap_handle_lookup_with_one_minor", |b| {
        b.iter(|| {
            let r =
                h.lookup_with_context(BindingMode::Normal, black_box(&path), black_box(&active));
            black_box(r);
        });
    });
}

/// Hot path with 2 active minors. Single-chord lookup.
fn keymap_handle_lookup_with_two_minors(c: &mut Criterion) {
    let h = populated_handle();
    let active = push_synthetic_minor_layers(&h, 2);
    let path = vec![KeyChord::char('j')];
    c.bench_function("keymap_handle_lookup_with_two_minors", |b| {
        b.iter(|| {
            let r =
                h.lookup_with_context(BindingMode::Normal, black_box(&path), black_box(&active));
            black_box(r);
        });
    });
}

/// Hot path with 3 active minors at 3-chord depth (`diw`).
fn keymap_handle_lookup_with_three_minors_three_chord(c: &mut Criterion) {
    let h = populated_handle();
    let active = push_synthetic_minor_layers(&h, 3);
    let path = vec![
        KeyChord::char('d'),
        KeyChord::char('i'),
        KeyChord::char('w'),
    ];
    c.bench_function("keymap_handle_lookup_with_three_minors_three_chord", |b| {
        b.iter(|| {
            let r =
                h.lookup_with_context(BindingMode::Normal, black_box(&path), black_box(&active));
            black_box(r);
        });
    });
}

/// Hot path with 3 active minors, one ranked beneath the always-on
/// layers (a mode contributing default keys, like the jump list), at
/// 3-chord depth. Measures the partition the rank costs every lookup.
fn keymap_handle_lookup_with_three_minors_one_beneath(c: &mut Criterion) {
    let h = populated_handle();
    let active = push_synthetic_minor_layers(&h, 3);
    h.rank_beneath_always_on(active[0], true);
    let path = vec![
        KeyChord::char('d'),
        KeyChord::char('i'),
        KeyChord::char('w'),
    ];
    c.bench_function("keymap_handle_lookup_with_three_minors_one_beneath", |b| {
        b.iter(|| {
            let r =
                h.lookup_with_context(BindingMode::Normal, black_box(&path), black_box(&active));
            black_box(r);
        });
    });
}

/// Hot path with 3 minors registered but `active_modes`
/// empty. Registered modes that aren't active must cost
/// nothing, and no `Vec` of layers is built.
fn keymap_handle_lookup_empty_minors_with_layers_registered(c: &mut Criterion) {
    let h = populated_handle();
    let _ = push_synthetic_minor_layers(&h, 3);
    let empty: Vec<ModeId> = Vec::new();
    let path = vec![KeyChord::char('j')];
    c.bench_function(
        "keymap_handle_lookup_empty_minors_with_layers_registered",
        |b| {
            b.iter(|| {
                let r =
                    h.lookup_with_context(BindingMode::Normal, black_box(&path), black_box(&empty));
                black_box(r);
            });
        },
    );
}

// ---- which-key ------------------------------------------------------
//
// Two of these track the resolver against the `keymap_handle_lookup_*`
// rows above (same walk, different question), and one the grid layout.
// `which_key_partial_chord_publish_unchanged` is the only row on the
// KEYSTROKE path, and the one that must stay in the low-ns range.

/// The resolver with no modes active — the always-on fast path.
fn which_key_continuations_no_modes(c: &mut Criterion) {
    let h = populated_handle();
    let empty: Vec<ModeId> = Vec::new();
    let path = vec![KeyChord::char('g')];
    c.bench_function("which_key_continuations_no_modes", |b| {
        b.iter(|| {
            let r = h.continuations_with_context(
                BindingMode::Normal,
                black_box(&path),
                black_box(&empty),
            );
            black_box(r);
        });
    });
}

/// …and with three active minors, which is the normal case once magit /
/// diff / snippet / emacs-keys are in play. It walks as a lookup does,
/// then merges and counts what is below the prefix.
fn which_key_continuations_three_minors(c: &mut Criterion) {
    let h = populated_handle();
    let active = push_synthetic_minor_layers(&h, 3);
    let path = vec![KeyChord::char('g')];
    c.bench_function("which_key_continuations_three_minors", |b| {
        b.iter(|| {
            let r = h.continuations_with_context(
                BindingMode::Normal,
                black_box(&path),
                black_box(&active),
            );
            black_box(r);
        });
    });
}

/// Grid layout at a realistic prefix size, 120 columns.
fn which_key_layout_grid_40(c: &mut Criterion) {
    use lattice_keymap::which_key::{GridOpts, WhichKeyModel, layout_grid};
    let model = WhichKeyModel {
        prefix: vec![KeyChord::char('g')],
        mode: BindingMode::Normal,
        entries: (0..40)
            .map(|i| lattice_keymap::which_key::Entry {
                chord: KeyChord::char((b'a' + (i as u8 % 26)) as char),
                label: format!("some command number {i}"),
                kind: lattice_keymap::which_key::EntryKind::Terminal,
                layer: None,
            })
            .collect(),
        wildcard: None,
        terminal_label: None,
    };
    c.bench_function("which_key_layout_grid_40", |b| {
        b.iter(|| {
            let grid = layout_grid(black_box(&model), 120, GridOpts::default());
            black_box(grid);
        });
    });
}

/// **The keystroke-path row.** Every ordinary keystroke runs the
/// pending-chord publisher's change check; with nothing pending before
/// or after it short-circuits on two empty slices and publishes nothing.
/// This must stay in the low-ns range — it is the entire cost which-key
/// adds to a keystroke that is not a prefix.
fn which_key_partial_chord_publish_unchanged(c: &mut Criterion) {
    let a = lattice_keymap::PartialChordPending {
        chords: Vec::new(),
        binding_mode: BindingMode::Normal,
        active_modes: Vec::new(),
        pane_width: 100,
    };
    let b_ev = a.clone();
    c.bench_function("which_key_partial_chord_publish_unchanged", |b| {
        b.iter(|| {
            let unchanged = black_box(&a) == black_box(&b_ev);
            black_box(unchanged);
        });
    });
}

/// VM.4: the startup registration burst, end to end: every production
/// `register_*_bindings` call, the operator-row pass, and the derived-state
/// rebuild that one lookup forces.
///
/// **Nothing measured this before.** `bind_bound`'s own comment records that
/// rebuilding derived state on every bind once made `register_normal_bindings`
/// alone cost 734.8 ms of a 1.4 s `Editor::boot`. A regression of that shape
/// would have shipped without any bench noticing.
///
/// **Two rows, with and without the motion mirror,** so the mirror's cost is
/// visible on its own instead of folded into a total nobody can attribute. The
/// rows aren't like-for-like catalogs, deliberately: without the mirror, Visual
/// lacks its motion rows. The difference between them is what the mirror
/// costs, which is what they're for.
///
/// **`sample_size(10)`.** One iteration builds the whole catalog, so criterion's
/// default of 100 samples would keep the machine busy for minutes and say
/// nothing ten samples don't.
fn keymap_register_production_catalog(c: &mut Criterion) {
    let mut r = lattice_grammar::CommandRegistry::new();
    let b = lattice_grammar::builtins::populate(&mut r);
    let _ex = lattice_grammar::ex_commands::populate(&mut r);
    let a = lattice_ui_tui::actions::populate(&mut r, &b);
    let so = lattice_syntax::register_syntax_text_objects(&mut r);
    let sm = lattice_syntax::register_syntax_motions(&mut r);
    let registry = Arc::new(arc_swap::ArcSwap::from_pointee(r.clone()));

    let build = |mirror: bool| {
        let h = KeymapHandle::new();
        if mirror {
            h.set_command_registry(registry.clone());
        }
        lattice_ui_tui::keymap_replace::register_replace_bindings(&h, &a);
        lattice_ui_tui::keymap_visual::register_visual_bindings(&h, &b, &a, &so);
        lattice_ui_tui::keymap_insert::register_insert_bindings(&h, &a);
        lattice_ui_tui::keymap_normal::register_normal_bindings(&h, &b, &a, &so, &sm);
        lattice_ui_tui::keymap_normal::expand_grammar_rows(
            &h,
            &r,
            &b,
            lattice_host::keymap_trie::KeymapLayer::Builtin,
        );
        // `bind_bound` defers the merged-trie rebuild to the next read, so
        // force it here, or the cost that once dominated startup would never
        // be measured.
        black_box(h.lookup(BindingMode::Normal, &[KeyChord::char('j')]));
        h
    };

    let mut group = c.benchmark_group("keymap_register_production_catalog");
    group.sample_size(10);
    group.bench_function("with_motion_mirror", |bench| {
        bench.iter(|| black_box(build(true)))
    });
    group.bench_function("without_motion_mirror", |bench| {
        bench.iter(|| black_box(build(false)))
    });
    group.finish();
}

/// What a publish adds to say what a half-typed command waits for
/// (`input::awaited_char`), on the built-in keymap: nothing half-typed, then
/// `d` `f` with no modes active and with three. `keymap_lookup_builtin`
/// resolves the next key with the same keymap and modes.
fn awaited_char_publish(c: &mut Criterion) {
    let (h, _, _) = production_keymap();
    let active = push_synthetic_minor_layers(&h, 3);
    let normal = lattice_grammar::ModalState::Normal;
    let prefix = [KeyChord::char('d'), KeyChord::char('f')];
    // A typo here would measure a miss.
    assert_eq!(
        lattice_host::input::awaited_char(normal, &h, &prefix, &active),
        Some(CharArg::Text)
    );

    let mut group = c.benchmark_group("awaited_char");
    for (name, prefix, active) in [
        ("nothing_half_typed", &[][..], &active[..]),
        ("no_modes", &prefix[..], &[][..]),
        ("three_minors", &prefix[..], &active[..]),
    ] {
        group.bench_function(name, |b| {
            b.iter(|| {
                black_box(lattice_host::input::awaited_char(
                    black_box(normal),
                    &h,
                    black_box(prefix),
                    black_box(active),
                ))
            });
        });
    }
    group.finish();
}

/// Lookups on the built-in keymap, where a cost that grows with the number
/// of bindings shows. The `keymap_handle_lookup_*` rows use a small keymap,
/// which hides it.
///
/// `j` and `dfx` with 0, 3 and 12 active modes, and which-key's query for
/// `g`. None of the modes binds those keys, as in most lookups.
fn keymap_lookup_builtin(c: &mut Criterion) {
    let (h, _, _) = production_keymap();
    let modes = push_synthetic_minor_layers(&h, 12);
    let j = [KeyChord::char('j')];
    let dfx = ['d', 'f', 'x'].map(KeyChord::char);
    let g = [KeyChord::char('g')];
    // A typo here would measure a miss.
    for path in [&j[..], &dfx] {
        assert!(matches!(
            h.lookup_with_context(BindingMode::Normal, path, &modes),
            LookupResult::Bound { .. }
        ));
    }

    let mut group = c.benchmark_group("keymap_lookup_builtin");
    for active in [&modes[..0], &modes[..3], &modes[..]] {
        for (keys, path) in [("j", &j[..]), ("dfx", &dfx)] {
            group.bench_function(format!("{keys}/{}_modes", active.len()), |b| {
                b.iter(|| {
                    black_box(h.lookup_with_context(
                        BindingMode::Normal,
                        black_box(path),
                        black_box(active),
                    ))
                });
            });
        }
        group.bench_function(format!("which_key_g/{}_modes", active.len()), |b| {
            b.iter(|| {
                black_box(h.continuations_with_context(
                    BindingMode::Normal,
                    black_box(&g),
                    black_box(active),
                ))
            });
        });
    }
    group.finish();
}

criterion_group!(
    benches,
    awaited_char_publish,
    keymap_lookup_builtin,
    which_key_continuations_no_modes,
    which_key_continuations_three_minors,
    which_key_layout_grid_40,
    which_key_partial_chord_publish_unchanged,
    keychord_from_event_plain_letter,
    keychord_from_event_ctrl_letter,
    keychord_from_event_back_tab,
    keychord_to_string_plain_letter,
    keychord_to_string_ctrl_shift_letter,
    keychord_parse_plain_letter,
    keychord_parse_modifier_special,
    parse_chord_sequence_multi_key,
    parse_chord_sequence_two_letters,
    keymap_trie_lookup_single,
    keymap_trie_lookup_two_chord,
    keymap_trie_lookup_three_chord,
    keymap_trie_lookup_partial,
    keymap_trie_lookup_unbound,
    keymap_trie_lookup_wildcard,
    keymap_trie_merge_overlay,
    keymap_register_production_catalog,
    keymap_handle_lookup_single,
    keymap_handle_lookup_two_chord,
    keymap_handle_lookup_three_chord,
    keymap_handle_lookup_with_one_minor,
    keymap_handle_lookup_with_two_minors,
    keymap_handle_lookup_with_three_minors_three_chord,
    keymap_handle_lookup_with_three_minors_one_beneath,
    keymap_handle_lookup_empty_minors_with_layers_registered,
    dispatch_translate_full_two_chord,
    dispatch_translate_full_operator_motion,
);
criterion_main!(benches);
