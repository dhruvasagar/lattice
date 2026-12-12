//! VM.3a / VM.3b: `MotionSpec::jump` decides what a jump is, and `%` is a
//! motion.
//!
//! ## VM.3a
//!
//! `jump` had been declared on every motion since the grammar's first slice
//! and read by nobody. `run_document_invocation` decided what counted with
//!
//! ```ignore
//! if inv.command == self.builtins.goto_first_line.0
//!     || inv.command == self.builtins.goto_last_line.0
//! ```
//!
//! so `gg` and `G` were jumps and `}`, `{`, `(`, `)`, the sixteen tree-sitter
//! structural motions and every plugin motion were not — all of them setting
//! `jump: true` into a field that went nowhere. Org's headline motions say so
//! in their own source: a headline jump "is somewhere you want `<C-o>` to
//! bring you back from". It was not.
//!
//! ## VM.3b
//!
//! `%` was `action:match-bracket`. Actions do not compose with operators and
//! VM.1's derivation only mirrors motions into Visual, so `d%`, `y%` and `v%`
//! were all silently unbound — in vim every one of them works, and `%` is
//! listed under motions, not under commands.
//!
//! ## Why the operator half is not tested here
//!
//! `Editor::dispatch_chord` does not compose operator+motion: the absorb
//! effect pushes the operator's prefix into `Editor::partial_chord`, while
//! `dispatch_chord` resolves against the `&mut Vec` its CALLER threads, and
//! the two are different vectors. So `d%` driven through this harness silently
//! fires a bare `%` — which is exactly what it did while this file was being
//! written, and `edit.rs` already carries the warning in prose. `d%` and `y%`
//! are covered in `lattice-ui-tui`'s `motion_composition` module, over
//! `press_chars`, which is the real keystroke path.

#![allow(clippy::unwrap_used, clippy::panic)]

use lattice_core::Document as CoreDocument;
use lattice_host::chord::KeyChord;
use lattice_host::editor::Editor;
use lattice_host::keymap_trie::{KeymapLayer, LookupResult};
use lattice_keymap::BindingMode;
use lattice_protocol::ChordPattern;

fn press(editor: &mut Editor, chords: &[KeyChord]) {
    let mut partial = Vec::new();
    for c in chords {
        let _ = editor.dispatch_chord(*c, &mut partial);
    }
}

fn ch(c: char) -> KeyChord {
    KeyChord::char(c)
}

// ── VM.3a: what counts as a jump ──────────────────────────────────────────

/// `}` declares `jump: true`, so it records where the user was.
///
/// The assertion is on the jump list rather than on a round-trip through
/// `<C-o>`, because the ring is what the old hardcoded pair wrote to and the
/// ring is where the gap was.
#[test]
fn a_paragraph_motion_records_its_jump() {
    let mut editor = Editor::boot(CoreDocument::from_text(
        "alpha\nbeta\n\ngamma\ndelta\n\nepsilon\n",
    ));
    editor.cursor.line = 0;
    let before = editor.jump_list.lock().len();

    press(&mut editor, &[ch('}')]);

    assert!(
        editor.cursor.line > 0,
        "test premise: `}}` must have moved the cursor"
    );
    assert_eq!(
        editor.jump_list.lock().len(),
        before + 1,
        "`}}` declares jump: true and must push a position-history entry"
    );
    assert_eq!(
        editor
            .jump_list
            .lock()
            .entries()
            .last()
            .copied()
            .unwrap()
            .position
            .line,
        0,
        "the entry holds where the user WAS, not where the motion landed"
    );
}

/// The ring the editor records into is the one `jump-list-mode` registered
/// as a service, not a private copy: whatever reads the service (the walk,
/// the history picker) sees every jump the host records.
#[test]
fn the_editor_records_into_the_registered_jump_list() {
    let mut editor = Editor::boot(CoreDocument::from_text("alpha\nbeta\n\ngamma\ndelta\n"));
    let service = editor
        .services
        .get::<lattice_mode::modes::jump_list::JumpListHandle>()
        .expect("jump-list-mode registers its ring at boot");
    let before = service.lock().len();

    press(&mut editor, &[ch('}')]);

    assert_eq!(
        service.lock().len(),
        before + 1,
        "the jump landed in the service's ring"
    );
}

/// The negative half of the property: an ordinary motion declares
/// `jump: false` and must stay out of the ring, or `<C-o>` degenerates into
/// an undo of every keystroke.
#[test]
fn an_ordinary_motion_records_nothing() {
    let mut editor = Editor::boot(CoreDocument::from_text("alpha beta gamma delta\n"));
    let before = editor.jump_list.lock().len();

    press(&mut editor, &[ch('w'), ch('w')]);

    assert!(editor.cursor.byte > 0, "test premise: `w` must have moved");
    assert_eq!(
        editor.jump_list.lock().len(),
        before,
        "`w` is not a jump and must not push"
    );
}

// ── VM.3b: `%` is a motion ────────────────────────────────────────────────

#[test]
fn percent_jumps_to_the_matching_bracket() {
    let mut editor = Editor::boot(CoreDocument::from_text("fn main(a, b) {}\n"));
    editor.cursor.line = 0;
    editor.cursor.byte = 0;

    press(&mut editor, &[ch('%')]);

    // First bracket at or after the cursor is `(` at byte 7; its partner is
    // `)` at byte 12.
    assert_eq!(editor.cursor.byte, 12, "`%` must land on the partner");
}

/// Nesting is counted, not pattern-matched.
#[test]
fn percent_counts_nesting() {
    let mut editor = Editor::boot(CoreDocument::from_text("(a(b)c)\n"));
    editor.cursor.byte = 0;

    press(&mut editor, &[ch('%')]);

    assert_eq!(
        editor.cursor.byte, 6,
        "the partner of the outer `(` is the LAST `)`, not the first"
    );
}

/// And it extends a selection, via VM.1's derivation rather than any
/// `%`-specific Visual wiring.
#[test]
fn v_percent_extends_the_selection_to_the_match() {
    let mut editor = Editor::boot(CoreDocument::from_text("x(abc)y\n"));
    editor.cursor.byte = 1;

    press(&mut editor, &[ch('v'), ch('%')]);

    let region = editor
        .visual_selection_range()
        .expect("`v` then `%` leaves Visual live");
    assert_eq!(region.start.byte, 1);
    assert_eq!(
        region.end.byte, 6,
        "the extent is HALF-OPEN, so reaching the `)` at byte 5 reads as 6"
    );
}

/// `%` on a line with no bracket does not go hunting down the buffer — vim
/// stops at the newline. Returning the cursor unmoved rather than an error
/// matters for `d%`: a failed `%` must not delete something surprising.
#[test]
fn percent_does_not_leave_the_line_looking_for_a_bracket() {
    let mut editor = Editor::boot(CoreDocument::from_text("no brackets here\n(later)\n"));
    editor.cursor.line = 0;
    editor.cursor.byte = 0;

    press(&mut editor, &[ch('%')]);

    assert_eq!(editor.cursor.line, 0);
    assert_eq!(editor.cursor.byte, 0);
}

/// Being a motion is what puts it in the Visual trie at all: the keymap's
/// motion mirror writes it, not `keymap_visual`. Not in Select, where `%` is
/// typed text and overtypes the selection (VM.4).
#[test]
fn percent_is_a_motion_in_normal_and_visual() {
    let editor = Editor::boot(CoreDocument::from_text("(x)\n"));
    let commands = editor.registry.load();

    let bound = editor
        .keymap
        .layer_bindings(KeymapLayer::Builtin, BindingMode::Normal)
        .into_iter()
        .find(|(p, _)| p.as_slice() == [ChordPattern::Literal(ch('%'))])
        .map(|(_, b)| b)
        .expect("`%` is bound in Normal");
    let spec = commands
        .lookup(bound.command.command)
        .expect("`%` resolves");
    assert!(
        matches!(spec.kind, lattice_grammar::CommandKind::Motion),
        "`%` must be a Motion, got {:?} ({})",
        spec.kind,
        spec.name
    );

    assert!(
        matches!(
            editor.keymap.lookup(BindingMode::Visual, &[ch('%')]),
            LookupResult::Bound { .. }
        ),
        "`%` must be Bound in Visual"
    );
    assert!(
        matches!(
            editor.keymap.lookup(BindingMode::Select, &[ch('%')]),
            LookupResult::Unbound
        ),
        "`%` must stay Unbound in Select, so it overtypes"
    );
}

// ── VM.3c: `;` and `,` are motions ────────────────────────────────────────

/// `;` repeats the last `f` / `F` / `t` / `T`.
///
/// Driven through real chords so the `f`-then-char wildcard capture runs and
/// `last_find` is populated the way a keystroke populates it — asserting
/// against a hand-set `editor.last_find` would pass on a build where nothing
/// ever writes it.
#[test]
fn semicolon_repeats_the_last_find() {
    let mut editor = Editor::boot(CoreDocument::from_text("a.b.c.d\n"));
    let mut partial = Vec::new();
    let _ = editor.dispatch_chord(ch('f'), &mut partial);
    let _ = editor.dispatch_chord(ch('.'), &mut partial);
    assert_eq!(
        editor.cursor.byte, 1,
        "test premise: `f.` lands on the first dot"
    );

    let _ = editor.dispatch_chord(ch(';'), &mut partial);
    assert_eq!(editor.cursor.byte, 3, "`;` walks to the next dot");
    let _ = editor.dispatch_chord(ch(';'), &mut partial);
    assert_eq!(editor.cursor.byte, 5);
}

/// `,` repeats it the other way, and — unlike the old host-side action, which
/// re-dispatched a find-char invocation and so re-captured `last_find` — it
/// does not change what the NEXT `;` repeats. Vim agrees: `,` reverses the
/// travel, not the memory.
#[test]
fn comma_reverses_without_rewriting_the_memory() {
    let mut editor = Editor::boot(CoreDocument::from_text("a.b.c.d\n"));
    let mut partial = Vec::new();
    for c in ['f', '.', ';'] {
        let _ = editor.dispatch_chord(ch(c), &mut partial);
    }
    assert_eq!(editor.cursor.byte, 3);

    let _ = editor.dispatch_chord(ch(','), &mut partial);
    assert_eq!(editor.cursor.byte, 1, "`,` walks back to the previous dot");

    let _ = editor.dispatch_chord(ch(';'), &mut partial);
    assert_eq!(
        editor.cursor.byte, 3,
        "`;` still means forward — `,` must not have flipped the remembered kind"
    );
}

/// No previous find: the motion returns the cursor rather than erroring, so a
/// stray `;` is inert and `d;` deletes nothing.
#[test]
fn semicolon_with_no_previous_find_does_nothing() {
    let mut editor = Editor::boot(CoreDocument::from_text("a.b.c\n"));
    let mut partial = Vec::new();
    let _ = editor.dispatch_chord(ch(';'), &mut partial);
    assert_eq!(editor.cursor.byte, 0);
}

/// And, being motions, they are live in Visual without Visual naming them,
/// which is the whole point of the derivation. Select leaves them unbound, so
/// they overtype (VM.4).
#[test]
fn semicolon_and_comma_are_motions_in_normal_and_visual() {
    let editor = Editor::boot(CoreDocument::from_text("a.b\n"));
    let commands = editor.registry.load();

    for c in [';', ','] {
        let bound = editor
            .keymap
            .layer_bindings(KeymapLayer::Builtin, BindingMode::Normal)
            .into_iter()
            .find(|(p, _)| p.as_slice() == [ChordPattern::Literal(ch(c))])
            .map(|(_, b)| b)
            .unwrap_or_else(|| panic!("`{c}` is bound in Normal"));
        let spec = commands
            .lookup(bound.command.command)
            .unwrap_or_else(|| panic!("`{c}` resolves"));
        assert!(
            matches!(spec.kind, lattice_grammar::CommandKind::Motion),
            "`{c}` must be a Motion, got {:?} ({})",
            spec.kind,
            spec.name
        );
        assert!(
            matches!(
                editor.keymap.lookup(BindingMode::Visual, &[ch(c)]),
                LookupResult::Bound { .. }
            ),
            "`{c}` must be Bound in Visual"
        );
        assert!(
            matches!(
                editor.keymap.lookup(BindingMode::Select, &[ch(c)]),
                LookupResult::Unbound
            ),
            "`{c}` must stay Unbound in Select, so it overtypes"
        );
    }
}
