//! `C-c C-c` and `C-c C-k` are bound by `form-mode`, and by `table-mode`
//! for its realign, and nowhere else.
//!
//! Design: `docs/dev/architecture/form-mode.md` §5.
//!
//! ## Why a source-grep test
//!
//! Before `form-mode`, magit's commit, notes and rebase buffers each
//! copied the pair, `llm-system` and `customize` had neither, and every
//! copy closed its buffer in its own way. Each copy worked, so no
//! behavioural test failed; the gap was a buffer that should have had
//! the chord and did not. What needs pinning is the source property
//! "a form declares `Mode::form()` instead of binding the chords", the
//! same way `gr_is_declared_once.rs` pins `gr`.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::{Path, PathBuf};

/// The only files allowed to bind either chord.
///
/// - `form-mode` owns both for every form.
/// - `table-mode` binds `C-c C-c` in Normal to realign the table at the
///   cursor, and declines outside a table, so the chord falls through to
///   the form's submit below it.
const ALLOWED: &[&str] = &[
    "crates/lattice-mode/src/form_mode.rs",
    "crates/lattice-mode/src/modes/table/mode.rs",
];

const CHORDS: &[&str] = &[r#""<C-c><C-c>""#, r#""<C-c><C-k>""#];

fn workspace_root() -> PathBuf {
    // `CARGO_MANIFEST_DIR` is `<root>/crates/lattice-host`.
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crate is two levels below the workspace root")
        .to_path_buf()
}

fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            // Skip build artefacts; `target` can be enormous.
            if path.file_name().is_some_and(|n| n == "target") {
                continue;
            }
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Does `text` bind one of [`CHORDS`]? A binding names the chord as a
/// string of its own, whatever declares it (`keymap_entry!`'s `chord:`, a
/// plugin keymap); a comment, or prose quoting the chord inside a longer
/// string, does not count.
fn binds_a_form_chord(text: &str) -> bool {
    text.lines().any(|line| {
        let code = line.trim_start();
        !code.starts_with("//") && CHORDS.iter().any(|chord| code.contains(chord))
    })
}

#[test]
fn the_form_chords_are_bound_only_by_form_mode_and_table_mode() {
    let root = workspace_root();
    let mut files = Vec::new();
    rust_sources(&root.join("crates"), &mut files);
    rust_sources(&root.join("plugins"), &mut files);
    assert!(!files.is_empty(), "found no sources — walker is broken");

    let mut offenders: Vec<String> = Vec::new();
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        if !binds_a_form_chord(&text) {
            continue;
        }
        let rel = file
            .strip_prefix(&root)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        // Tests, and the peer-conformance scenarios every renderer runs,
        // press the chords or construct bindings to exercise dispatch;
        // only production declarations are constrained.
        if ALLOWED.contains(&rel.as_str())
            || rel.contains("/tests/")
            || rel.starts_with("crates/lattice-host/src/peer_conformance/")
        {
            continue;
        }
        offenders.push(rel);
    }
    offenders.sort();

    assert!(
        offenders.is_empty(),
        "`C-c C-c` / `C-c C-k` belong to `form-mode`.\n\
         These files bind one directly: {offenders:?}\n\n\
         A form does NOT bind the chords. It declares\n\
         `fn form(&self) -> Option<FormSpec>` naming its submit (and any\n\
         discard cleanup), and `form-mode` arrives through the implies\n\
         cascade. See docs/dev/architecture/form-mode.md."
    );
}

#[test]
fn the_guard_sees_a_keymap_entry_and_ignores_a_comment() {
    assert!(binds_a_form_chord(
        r#"keymap_entry! { mode: Insert, chord: "<C-c><C-k>", doc: "x", cmd: "y" },"#
    ));
    assert!(!binds_a_form_chord(
        r#"// keymap_entry! { mode: Insert, chord: "<C-c><C-c>", doc: "x", cmd: "y" },"#
    ));
    assert!(!binds_a_form_chord("/// press <C-c><C-c> to submit"));
    assert!(!binds_a_form_chord(
        r#"panic!("a prefix (<C-c>g, <C-c><C-c>, …) shadows");"#
    ));
}
