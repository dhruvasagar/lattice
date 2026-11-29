//! Every `{char}` binding says whether it wants text or a name ([`CharArg`]),
//! and a window uses that to choose between the character a key types and the
//! key itself. These check what the booted editor's bindings say. That the
//! editor publishes it as keys are pressed is a `peer_conformance` scenario,
//! which both UIs run.

use std::collections::{BTreeSet, HashSet};

use lattice_core::Document;
use lattice_host::chord::KeyChord;
use lattice_host::editor::Editor;
use lattice_host::keymap_trie::{CharArg, ChordPattern, KeymapLayer};
use lattice_keymap::{BindingMode, ModeId};

fn lit(c: char) -> ChordPattern {
    ChordPattern::Literal(KeyChord::char(c))
}

fn editor() -> Editor {
    Editor::boot(Document::from_text("one two\nthree\n"))
}

const MODES: [BindingMode; 5] = [
    BindingMode::Normal,
    BindingMode::Visual,
    BindingMode::Select,
    BindingMode::Insert,
    BindingMode::Replace,
];

/// Every binding in `mode` from the built-in layer and surround-mode's.
fn bindings(editor: &Editor, mode: BindingMode) -> Vec<Vec<ChordPattern>> {
    [
        KeymapLayer::Builtin,
        KeymapLayer::MinorMode(ModeId::new("surround-mode")),
    ]
    .into_iter()
    .flat_map(|layer| editor.keymap.layer_bindings(layer, mode))
    .map(|(path, _)| path)
    .collect()
}

/// Every binding that waits for a name. Anything else with a `{char}` is
/// text, so a new one that is a name has to be added here.
#[test]
fn only_marks_registers_and_macros_are_names() {
    let editor = editor();
    let mut names = BTreeSet::new();
    let mut texts = BTreeSet::new();
    let mut surround = 0;
    for path in MODES.iter().flat_map(|mode| bindings(&editor, *mode)) {
        // `ys{motion}{char}`: any motion's key can come before the pair.
        let wraps = path.starts_with(&[lit('y'), lit('s')]);
        // The key just before the character is the one that asks for it.
        for pair in path.windows(2) {
            match pair {
                [_, ChordPattern::CharLiteral(CharArg::Text)] if wraps => surround += 1,
                [ChordPattern::Literal(key), ChordPattern::CharLiteral(arg)] => {
                    match arg {
                        CharArg::Name => names.insert(key.to_string()),
                        CharArg::Text => texts.insert(key.to_string()),
                    };
                }
                _ => {}
            }
        }
    }
    let set = |keys: &[&str]| keys.iter().map(|k| k.to_string()).collect::<BTreeSet<_>>();
    assert_eq!(names, set(&["\"", "'", "`", "m", "q", "@", "<C-r>"]));
    // `s` is surround's `ds` and `cs`, and `S` its Visual key.
    assert_eq!(texts, set(&["f", "F", "t", "T", "r", "s", "S"]));
    assert!(surround > 0, "`ys` takes a pair");
}

/// Where a command waits for text, every key is text: a chord bound at the
/// same point would be unreachable on a layout that types something else.
#[test]
fn no_chord_is_bound_where_a_command_waits_for_text() {
    let editor = editor();
    for mode in MODES {
        let paths = bindings(&editor, mode);
        let waits: HashSet<&[ChordPattern]> = paths
            .iter()
            .flat_map(|path| (1..path.len()).map(move |at| path.split_at(at)))
            .filter(|(_, rest)| rest[0] == ChordPattern::CharLiteral(CharArg::Text))
            .map(|(before, _)| before)
            .collect();
        if matches!(mode, BindingMode::Normal | BindingMode::Visual) {
            assert!(!waits.is_empty(), "{mode:?} has `f`");
        }
        for path in &paths {
            for at in 1..path.len() {
                let clashes =
                    matches!(path[at], ChordPattern::Literal(_)) && waits.contains(&path[..at]);
                assert!(!clashes, "{mode:?}: {path:?} at {at}");
            }
        }
    }
}
