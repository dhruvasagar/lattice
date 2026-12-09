//! Every chord a mode contributes names a command that exists.
//!
//! A mode's keymap names its commands by string (`cmd: "action:…"`). At boot
//! the host resolves each against the command registry, and one that does not
//! resolve is skipped with a `warn!` — by design, so one bad entry cannot fail
//! boot. The cost of that leniency is that the chord silently does nothing,
//! and the only trace is a log line nobody reads.
//!
//! Two of these had shipped: `*notifications*`'s `<CR>` / `d` named actions
//! that were never registered, and `claude-code-mode`'s `<C-c>` named
//! `ex:claude-interrupt` for a command registered as `claude-interrupt`. Each
//! mode's own test pinned its entry against itself, so both stayed green.
//! This asks the question once, for every mode, against the real registry.

#![allow(clippy::unwrap_used, clippy::panic)]

use lattice_core::Document as CoreDocument;
use lattice_host::editor::Editor;

#[test]
fn every_mode_keymap_command_is_registered() {
    let editor = Editor::boot(CoreDocument::from_text("x\n"));
    let commands = editor.registry.load();
    let modes = editor.mode_registry.load();

    let mut unresolved: Vec<String> = Vec::new();
    for (id, mode) in modes.iter() {
        for entry in &mode.keymap().entries {
            if let Some(cmd) = entry.command
                && commands.id_by_name(cmd).is_none()
            {
                unresolved.push(format!("{id}: `{}` -> `{cmd}`", entry.chord));
            }
        }
    }
    unresolved.sort();

    assert!(
        unresolved.is_empty(),
        "these chords name a command that is not registered, so boot skips \
         them and they do nothing:\n  {}\n\nRegister the command (a mode's \
         `action:*` names need a dead-body `register_action` beside the \
         mode), or fix the name.",
        unresolved.join("\n  ")
    );
}

/// No mode binds a chord that is the start of a chord a mode active on every
/// buffer binds, in the same binding-mode.
///
/// The keymap resolves a chord that is both bound and the start of a longer
/// one to the binding, at once: there is no `timeoutlen` wait for the next
/// key. So a mode binding `<C-c>` alone takes every `<C-c>…` chord away in
/// its buffers, and the universal modes are the ones whose chords a user
/// expects everywhere (magit's `<C-c>g`, which `claude-code-mode`'s bare
/// `<C-c>` once hid in every `:claude` buffer).
/// Shadowing that is meant, as `(mode, its chord, the universal mode whose
/// chords it hides)`. Each needs a reason a user would accept.
///
/// - A view's `q` closes it, the convention of magit, help and less. The
///   shell histories `q!` / `q|` open from where you edit, not from a view,
///   which is where `q:` already stops working too.
const MEANT: &[(&str, &str, &str)] = &[
    ("ai-permission-mode", "q", "shell-exec-mode"),
    ("magit-core-mode", "q", "shell-exec-mode"),
    ("viewer-mode", "q", "shell-exec-mode"),
];

#[test]
fn no_mode_hides_a_universal_chord_behind_its_first_keys() {
    use lattice_mode::{ActivationPolicy, ModeKind};
    use lattice_protocol::chord::parse_chord_sequence;

    let editor = Editor::boot(CoreDocument::from_text("x\n"));
    let modes = editor.mode_registry.load();
    // `<leader>` expanded as the host does before it parses a mode's chord.
    let parse = |chord: &str| parse_chord_sequence(&editor.keymap.expand_leader(chord));
    let universal: Vec<_> = modes
        .iter()
        .filter(|(_, m)| {
            m.kind() == ModeKind::Minor
                && matches!(m.activation_policy(), ActivationPolicy::Universal)
        })
        .flat_map(|(id, m)| {
            m.keymap()
                .entries
                .into_iter()
                .map(move |e| (id.to_string(), e))
        })
        .collect();
    assert!(
        universal.iter().any(|(id, _)| id == "magit-global-mode"),
        "magit-global-mode's `<C-c>g` is the chord this guards; without it the \
         check passes on nothing"
    );

    let mut hidden: Vec<String> = Vec::new();
    for (id, mode) in modes.iter() {
        for entry in &mode.keymap().entries {
            let short = parse(entry.chord)
                .unwrap_or_else(|e| panic!("{id}: `{}` does not parse: {e:?}", entry.chord));
            for (uid, wide) in &universal {
                if *uid == id.to_string()
                    || !entry.modes.iter().any(|m| wide.modes.contains(m))
                    || MEANT.contains(&(id.as_str(), entry.chord, uid.as_str()))
                {
                    continue;
                }
                let long = parse(wide.chord)
                    .unwrap_or_else(|e| panic!("{uid}: `{}` does not parse: {e:?}", wide.chord));
                if long.len() > short.len() && long.starts_with(&short) {
                    hidden.push(format!(
                        "{id}: `{}` hides {uid}'s `{}`",
                        entry.chord, wide.chord
                    ));
                }
            }
        }
    }
    hidden.sort();
    hidden.dedup();

    assert!(
        hidden.is_empty(),
        "these chords resolve before the universal chord they begin can be \
         typed, so it never works in their buffers:\n  {}\n\nBind a longer \
         chord (`<C-c><C-c>` rather than `<C-c>`).",
        hidden.join("\n  ")
    );
}
