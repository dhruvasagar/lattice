//! Every path that puts a buffer in a pane, on its side of the line
//! `docs/dev/architecture/layout.md` §8.5 draws.
//!
//! A host-chosen open (the producer names no pane) goes through
//! `Editor::display`: with no rule it lands where it always has, in the
//! active pane, and a matching rule moves it. An explicit open (the user
//! named the pane: `:e`, `:b`, `gf`, a jump, a picker's `<C-v>`) never
//! consults a rule. Each row of the table there is one test here, so a new
//! open path has to pick a side.

#![allow(clippy::unwrap_used, clippy::panic)]

use lattice_core::Document as CoreDocument;
use lattice_core::ui::display::{Placement, PlacementRule, RuleMatch, RuleTier};
use lattice_grammar::{AppEffect, Effect, RunTarget};
use lattice_host::dispatch::DispatchOutcome;
use lattice_host::editor::Editor;
use lattice_host::placement::source;
use lattice_protocol::position::Position;

const MODE: &str = "plugin-output-mode";

fn editor() -> Editor {
    Editor::boot(CoreDocument::from_text("fn main() {\n    work();\n}\n"))
}

/// A rule that sends whatever `matches` names to a tab of its own, which is
/// easy to see: a second tab.
fn send_to_a_tab(editor: &mut Editor, matches: RuleMatch) {
    editor
        .placement_rules
        .publish(
            RuleTier::User,
            "audit",
            vec![PlacementRule {
                matches,
                place: Placement::Tab,
                focus: None,
                reuse: false,
            }],
        )
        .unwrap();
}

fn by_source(id: &str) -> RuleMatch {
    RuleMatch {
        source: Some(id.to_string()),
        ..RuleMatch::default()
    }
}

fn by_path(glob: &str) -> RuleMatch {
    RuleMatch {
        path: Some(glob.to_string()),
        ..RuleMatch::default()
    }
}

fn by_major(major: &str) -> RuleMatch {
    RuleMatch {
        major: Some(major.to_string()),
        ..RuleMatch::default()
    }
}

fn active_name(editor: &Editor) -> String {
    editor
        .buffers
        .name_of(editor.active_pane_buffer_id())
        .unwrap_or_default()
}

/// Run a host-chosen `open` twice: on a fresh editor with no rule, where it
/// must land in the active pane of the only tab, and with `rule`, which must
/// move it to a tab of its own. `shown` names what should be on screen.
fn host_chosen(rule: RuleMatch, open: impl Fn(&mut Editor), shown: impl Fn(&Editor) -> bool) {
    let mut plain = editor();
    open(&mut plain);
    assert_eq!(plain.tabs.len(), 1, "no rule: no tab");
    assert_eq!(plain.pane_tree.leaves().len(), 1, "no rule: no split");
    assert!(shown(&plain), "no rule: in the active pane");

    let mut ruled = editor();
    send_to_a_tab(&mut ruled, rule);
    open(&mut ruled);
    assert_eq!(ruled.tabs.len(), 2, "the rule's tab");
    assert!(shown(&ruled), "shown, and focused, in the rule's tab");
}

/// Run an explicit `open` with `rule` in force: it must not move.
fn explicit(rule: RuleMatch, open: impl Fn(&mut Editor), shown: impl Fn(&Editor) -> bool) {
    let mut ruled = editor();
    send_to_a_tab(&mut ruled, rule);
    open(&mut ruled);
    assert_eq!(ruled.tabs.len(), 1, "an explicit open is not redirected");
    assert!(shown(&ruled), "in the pane the user chose");
}

fn ex(editor: &mut Editor, line: &str) {
    let mut out = DispatchOutcome::default();
    editor.execute_ex_line(line, &mut out);
    let _ = editor.absorb_async_display_signals(out.renderer_signals);
}

fn named(name: &'static str) -> impl Fn(&Editor) -> bool {
    move |e| active_name(e) == name
}

fn temp_file(name: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(name);
    std::fs::write(&path, "fn other() {}\n").unwrap();
    (dir, path)
}

fn shows_path(path: &std::path::Path) -> impl Fn(&Editor) -> bool + '_ {
    move |e| {
        e.path_for_buffer(e.active_pane_buffer_id())
            .and_then(|p| p.canonicalize().ok())
            == path.canonicalize().ok()
    }
}

// Host-chosen.

#[tokio::test]
async fn a_modes_synthetic_buffer_is_host_chosen() {
    host_chosen(
        by_major(MODE),
        |e| {
            e.handle_effect(Effect::OpenSyntheticBuffer {
                name: "*out*".to_string(),
                mode_id: MODE.to_string(),
                content: Some("body\n".to_string()),
                cursor: None,
                activate_minor: None,
            });
        },
        named("*out*"),
    );
}

#[tokio::test]
async fn a_synthetic_buffer_at_a_position_is_host_chosen_and_keeps_the_position() {
    let open = |e: &mut Editor| {
        e.handle_effect(Effect::OpenSyntheticBuffer {
            name: "*out*".to_string(),
            mode_id: MODE.to_string(),
            content: Some("one\ntwo\nthree\n".to_string()),
            cursor: None,
            activate_minor: None,
        });
        e.handle_effect(Effect::OpenSyntheticBufferAt {
            name: "*out*".to_string(),
            mode_id: MODE.to_string(),
            position: Position::new(2, 1),
        });
    };
    host_chosen(source_command(), open, named("*out*"));
    let mut ruled = editor();
    send_to_a_tab(&mut ruled, source_command());
    open(&mut ruled);
    assert_eq!(
        ruled.cursor,
        Position::new(2, 1),
        "the caret where it was sent"
    );
}

fn source_command() -> RuleMatch {
    by_source(source::COMMAND)
}

#[tokio::test]
async fn messages_is_host_chosen() {
    host_chosen(
        by_source(source::MESSAGES),
        |e| {
            let _ = e.do_open_messages();
        },
        named("*messages*"),
    );
}

#[tokio::test]
async fn the_lsp_log_is_host_chosen() {
    host_chosen(
        by_source(source::LSP_LOG),
        |e| e.do_open_lsp_log(None),
        |e| active_name(e) == lattice_lsp::LSP_SUBSYSTEM_LOG_NAME,
    );
}

#[tokio::test]
async fn a_servers_trace_log_is_host_chosen() {
    host_chosen(
        by_source(source::LSP_TRACE_LOG),
        |e| e.open_lsp_trace_log_in_pane("rust-analyzer"),
        |e| active_name(e).contains("rust-analyzer"),
    );
}

#[tokio::test]
async fn the_ai_log_is_host_chosen() {
    let key = lattice_ai::SessionKey::new("claude", 1);
    let name = lattice_ai::ai_log_name(&key);
    host_chosen(
        by_source(source::AI_LOG),
        |e| e.open_ai_log_in_pane(&key),
        |e| active_name(e) == name,
    );
}

#[tokio::test]
async fn compilation_is_host_chosen() {
    host_chosen(
        by_source(source::COMPILATION),
        |e| {
            e.apply_app_effect(
                AppEffect::CompileRun {
                    cmdline: Some("echo hello".to_string()),
                    target: RunTarget::Compilation,
                },
                &mut DispatchOutcome::default(),
            );
        },
        named("*compilation*"),
    );
}

#[tokio::test]
async fn a_shell_commands_output_is_host_chosen() {
    host_chosen(
        by_source(source::SHELL_COMMAND),
        |e| {
            e.apply_app_effect(
                AppEffect::CompileRun {
                    cmdline: Some("echo hello".to_string()),
                    target: RunTarget::Shell,
                },
                &mut DispatchOutcome::default(),
            );
        },
        |e| active_name(e) == lattice_compilation::buffer_name(RunTarget::Shell),
    );
}

#[tokio::test]
async fn the_file_tree_is_host_chosen() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "a\n").unwrap();
    let root = dir.path().to_path_buf();
    host_chosen(
        by_source(source::FILE_TREE),
        |e| {
            let _ = e.do_open_file_tree(Some(root.clone()));
        },
        |e| e.buffers.contains_file_tree(e.active_pane_buffer_id()),
    );
}

#[tokio::test]
async fn a_terminal_is_host_chosen() {
    host_chosen(
        by_source(source::TERMINAL),
        |e| {
            let _ = e.do_terminal_spawn(Some("sh".to_string()), Vec::new(), None);
        },
        |e| e.active_buffer == lattice_host::buffers::BufferKind::Terminal,
    );
}

#[tokio::test]
async fn a_producers_output_elsewhere_is_host_chosen() {
    // `Effect::DisplayBuffer` names its own fallback (a split here), so with
    // no rule it lands there; `display_buffer.rs` pins that half. The rule
    // half is the row's.
    let mut ruled = editor();
    send_to_a_tab(&mut ruled, by_source("llm.chat"));
    ruled.handle_effect(Effect::DisplayBuffer {
        content: Box::new(lattice_core::ui::display::DisplayContent::Synthetic(
            lattice_core::ui::display::SyntheticBuffer {
                name: "*chat*".to_string(),
                mode_id: MODE.to_string(),
                content: Some("hi\n".to_string()),
                cursor: None,
                activate_minor: None,
            },
        )),
        source: lattice_core::ui::display::DisplaySource::new("llm.chat"),
        placement: Placement::Split {
            orientation: lattice_core::ui::pane::SplitOrientation::Vertical,
        },
    });
    assert_eq!(ruled.tabs.len(), 2, "the rule's tab, not the split");
    assert_eq!(ruled.pane_tree.leaves().len(), 1);
}

// Explicit.

#[tokio::test]
async fn edit_is_explicit() {
    let (_dir, path) = temp_file("other.rs");
    // `:e` hands the peer `Effect::OpenBuffer`, which both peers finish with
    // `do_edit`.
    explicit(
        by_path("*.rs"),
        |e| {
            let _ = e.do_edit(Some(path.clone()), false);
        },
        shows_path(&path),
    );
}

#[tokio::test]
async fn switching_buffer_is_explicit() {
    let (_dir, path) = temp_file("other.rs");
    let mut e = editor();
    let first = e.active_pane_buffer_id();
    let _ = e.do_edit(Some(path.clone()), false);
    assert_ne!(e.active_pane_buffer_id(), first);
    e.activate_buffer(first);
    send_to_a_tab(&mut e, by_path("*.rs"));
    ex(&mut e, "bn");
    assert_eq!(e.tabs.len(), 1, "`:bn` is not redirected");
    assert!(shows_path(&path)(&e), "the next buffer, here");
}

#[tokio::test]
async fn goto_file_is_explicit() {
    let (dir, path) = temp_file("other.rs");
    let mut e = Editor::boot(CoreDocument::from_text("other.rs\n"));
    e.current_dir = Some(dir.path().to_path_buf());
    send_to_a_tab(&mut e, by_path("*.rs"));
    e.apply_app_effect(
        AppEffect::GotoFile(lattice_grammar::GotoFile::Here),
        &mut DispatchOutcome::default(),
    );
    assert_eq!(e.tabs.len(), 1, "`gf` is not redirected");
    assert!(shows_path(&path)(&e), "opened here");
}

#[tokio::test]
async fn a_jump_to_a_file_is_explicit() {
    let (_dir, path) = temp_file("other.rs");
    explicit(
        by_path("*.rs"),
        |e| {
            let _ = e.jump_to_file_line_col(&path, 0, 0);
        },
        shows_path(&path),
    );
}

#[tokio::test]
async fn an_open_in_a_chosen_pane_is_explicit() {
    // A picker's `<C-v>` readies the split, then runs the open in it. A rule
    // for the buffer must not send it on to a tab and leave the split empty.
    let mut e = editor();
    send_to_a_tab(&mut e, by_major(MODE));
    e.handle_effect(Effect::InTarget {
        target: lattice_picker::OpenTarget::VSplit,
        effect: Box::new(Effect::OpenSyntheticBuffer {
            name: "*out*".to_string(),
            mode_id: MODE.to_string(),
            content: Some("body\n".to_string()),
            cursor: None,
            activate_minor: None,
        }),
    });
    assert_eq!(e.tabs.len(), 1, "not redirected");
    assert_eq!(
        e.pane_tree.leaves().len(),
        2,
        "the split the user asked for"
    );
    assert_eq!(active_name(&e), "*out*", "in it");
}

#[tokio::test]
async fn a_terminal_in_a_new_tab_is_explicit() {
    let mut e = editor();
    send_to_a_tab(&mut e, by_source(source::TERMINAL));
    e.apply_app_effect(
        AppEffect::TerminalSpawnInNewTab(Some("sh".to_string())),
        &mut DispatchOutcome::default(),
    );
    assert_eq!(e.tabs.len(), 2, "the tab `:tabterminal` made, and no other");
    assert_eq!(e.pane_tree.leaves().len(), 1);
    assert_eq!(e.active_buffer, lattice_host::buffers::BufferKind::Terminal);
}

#[tokio::test]
async fn oil_is_explicit() {
    let dir = tempfile::tempdir().unwrap();
    explicit(
        by_major("oil-mode"),
        |e| {
            let _ = e.do_open_oil(Some(dir.path().to_path_buf()));
        },
        |e| e.buffers.contains_oil(e.active_pane_buffer_id()),
    );
}

#[tokio::test]
async fn the_dashboard_is_explicit() {
    explicit(
        by_major("dashboard-mode"),
        |e| {
            let _ = e.do_open_dashboard();
        },
        named("*dashboard*"),
    );
}

/// A terminal a rule puts beside the code is a terminal there: it has its
/// major, so its keys reach its scrollback, and a second one does not take
/// its pane, which would hide a running process.
#[tokio::test]
async fn a_terminal_in_a_side_pane_has_its_mode_and_keeps_its_pane() {
    let mut e = editor();
    e.placement_rules
        .publish(
            RuleTier::User,
            "audit",
            vec![PlacementRule {
                matches: by_source(source::TERMINAL),
                place: Placement::Side {
                    edge: lattice_core::ui::display::Edge::Bottom,
                    size: None,
                },
                focus: Some(false),
                reuse: false,
            }],
        )
        .unwrap();
    let first = e
        .do_terminal_spawn(Some("sh".to_string()), Vec::new(), None)
        .unwrap();
    assert_eq!(e.pane_tree.leaves().len(), 2);
    assert_ne!(e.active_pane_buffer_id(), first, "focus stayed");
    let major = e
        .active_modes
        .get(&first)
        .and_then(|m| m.major())
        .map(|m| m.as_str().to_owned());
    assert_eq!(major.as_deref(), Some("terminal-mode"));

    let second = e
        .do_terminal_spawn(Some("sh".to_string()), Vec::new(), None)
        .unwrap();
    let shown: Vec<_> = e.pane_tree.leaves().iter().map(|p| p.buffer_id).collect();
    assert!(
        shown.contains(&first) && shown.contains(&second),
        "both terminals on screen: {shown:?}"
    );
}
