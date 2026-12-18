//! Perf plan B.4: dispatch publish-path bench.
//!
//! Measures `Editor::publish_render_state` across several regimes:
//!
//! - `keystroke_publish_{2000,100000}` (I.5 ratchet) — the
//!   per-keystroke publish cost on a content-loaded document: the
//!   whole-world `build_render_state` (active-document rebuild +
//!   `build_cells_panes` + the B2.3 windowed sync `DisplayMatrix`
//!   rebuild) that slice I.5 retires in favour of per-substate
//!   publication. This is the bar the ratchet drives **down** as
//!   the active-document cell split lands; the 2k vs 100k rows
//!   prove the cost stays O(viewport), flat across file size.
//!   Enforced ceiling: `tests/keystroke_publish_ratchet.rs`.
//!
//! - `steady_state` — publish N times back-to-back with no
//!   intervening mutation. Every cached sub-state (`panes` /
//!   `modes` / `buffer_locals` / inner `pane_highlights` / inner
//!   `lsp.progress`) MUST be reused via Arc-identity on every
//!   tick after the first. Captures the post-B.4 floor cost of a
//!   no-op publish.
//!
//! - `mutated_modes` — publish, mutate `active_modes` once,
//!   publish. The `modes` cache miss rebuilds; the others stay
//!   cached. Captures the cost of a single targeted cache
//!   invalidation.
//!
//! - `mutated_all` — publish, dirty all five cached fields,
//!   publish. Worst case for the cache (every slot rebuilds).
//!   Note: this row also pays for the bench-loop mutation work
//!   (5 HashMap insert/remove ops per iteration) so it
//!   over-counts vs the true pre-B.4 cost. Use `unmemoised`
//!   below for the clean comparison.
//!
//! - `unmemoised` — publish, then clear the cache before the
//!   next publish so every slot misses. No per-iteration
//!   mutation work; this approximates the pre-B.4 cost of an
//!   unconditional rebuild as closely as the bench can without
//!   reverting the cache implementation.
//!
//! - `publish_2000_with_mode_highlights` (SI.12) — a no-op publish of
//!   the 2000-line document, with and without a mode range-highlight
//!   source on the active buffer returning eight ranges (a snippet with
//!   four stops and their mirrors). The difference is what a live
//!   snippet's placeholder tint adds to every publish.
//!
//! - `insert_keystroke_2000_{no_suggestion,typing_through_suggestion}` —
//!   a character typed and deleted again in Insert mode, each followed by
//!   the publish a keystroke ends in. Without a suggestion the slot is asked
//!   and finds nothing; with a three-line one showing, the typing follows
//!   it, and the ghost and its rows are redrawn in the same frame. The
//!   difference is what a suggestion adds to every keystroke.
//!
//! Run:
//!
//!   cargo bench -p lattice-host --bench dispatch_publish
//!
//! The `steady_state` row should be a small fraction of the
//! `mutated_all` row when the cache is doing its job. Compare
//! before/after by stashing baseline numbers in
//! `docs/dev/operations/gpui-perf-plan.md`.

use criterion::{Criterion, black_box, criterion_group, criterion_main};

use lattice_cells::EditDelta;
use lattice_core::BufferId;
use lattice_core::Document;
use lattice_core::ui::pane::{PaneState, PaneTree, SplitOrientation};
use lattice_host::editor::Editor;
use lattice_host::versioned::Versioned;
use lattice_mode::{ActiveModes, BufferLocals};

/// Build an editor with a populated state so per-publish costs are
/// non-trivial: a multi-pane tree, several buffers' worth of
/// active_modes + buffer_locals, a non-empty lsp_progress map,
/// plus B.4.b-relevant load: 20 `buffer_uris`
/// (matching the active_modes count — typical LSP-attached session)
/// and 4 open tabs. Mirrors a mid-size editing session.
fn populated_editor() -> Editor {
    let mut editor = Editor::default();
    let mut tree = PaneTree::single(PaneState::default());
    tree.split_active(SplitOrientation::Vertical);
    tree.split_active(SplitOrientation::Horizontal);
    editor.pane_tree = Versioned::new(tree);

    for i in 1..=20u32 {
        let id = BufferId(i);
        editor.active_modes.insert(id, ActiveModes::default());
        editor.buffer_locals.insert(id, BufferLocals::new());
        // B.4.b: realistic buffer_uris population. Skips the
        // synthetic / unnamed scratch buffers but covers any
        // file-backed buffer the LSP would attach to.
        let uri = <lattice_lsp::Uri as std::str::FromStr>::from_str(&format!(
            "file:///tmp/bench/file_{}.rs",
            i
        ))
        .expect("synthetic file URI parses");
        editor.buffer_uris.insert(id, uri);
    }

    // ML.3c: the `$/progress` publish-cache slot is gone — progress is
    // accumulated in the lattice-lsp `LspProgressStore`, not the host
    // render snapshot — so the bench no longer seeds `editor.lsp_progress`.

    // B.4.b: 4 tabs (1 default + 3 extras) so the `tabs` cache
    // saves the build_tabs_render_state walk on no-op publishes.
    for _ in 0..3 {
        editor.tabs.push(lattice_core::ui::tab::TabSlot::new());
    }

    editor
}

/// Generates `line_count` synthetic Rust-ish lines (~80 chars
/// each) so the active document the publisher snapshots + the
/// cell-builder windows over has realistic line lengths rather
/// than an empty buffer. Mirrors `cells_worker.rs`'s helper.
fn synthetic_rust_doc(line_count: usize) -> Document {
    let body: String = (0..line_count)
        .map(|i| format!("fn handler_{i:04}(input: &str) -> Result<Output, Error> {{ Ok(()) }}\n"))
        .collect();
    Document::from_text(&body)
}

/// A booted editor with a `line_count`-line active document, a
/// 60-line viewport scrolled to the document's interior (so
/// `build_cells_panes` windows a realistic mid-file region, not
/// the cheap top-of-file case), and the cursor on the middle line.
fn editor_with_doc(line_count: usize) -> Editor {
    let mut editor = Editor::boot(synthetic_rust_doc(line_count));
    editor.viewport_height = 60;
    let mid = (line_count as u32) / 2;
    editor.scroll = mid.saturating_sub(30);
    editor.cursor.line = mid;
    editor.cursor.byte = 0;
    editor
}

/// I.5 ratchet baseline — the per-keystroke `publish_render_state`
/// cost on a content-loaded document. This is the whole-world
/// `build_render_state` (active-document rebuild + `build_cells_panes` +
/// the B2.3 windowed sync `DisplayMatrix` rebuild) that I.5
/// retires in favour of per-substate publication; the number here
/// is the bar the ratchet drives **down** as the active-document
/// cell split lands.
///
/// Two sizes prove the property I.5 must protect: the cost stays
/// **O(viewport)**, flat from 2k to 100k lines — a regression that
/// reintroduces an O(file) term shows up as the 100k row diverging
/// from the 2k row (and trips `tests/keystroke_publish_ratchet.rs`).
fn keystroke_publish(c: &mut Criterion) {
    let mut group = c.benchmark_group("dispatch_publish");
    for &n in &[2_000usize, 100_000usize] {
        let mut editor = editor_with_doc(n);
        editor.publish_render_state(); // warm the sub-state caches
        let edit_line = editor.cursor.line;
        group.bench_function(format!("keystroke_publish_{n}"), |b| {
            b.iter(|| {
                // Mimic the per-keystroke publish: an intra-line edit on the
                // cursor line (`EditDelta {_, 0, 0}`) drives the B2.3 windowed
                // sync rebuild inside `publish_render_state`, alongside the
                // whole-world `build_render_state` the publish runs today.
                editor.last_edit_for_cells = Some(EditDelta {
                    start_line: edit_line,
                    lines_removed: 0,
                    lines_added: 0,
                    ..Default::default()
                });
                editor.publish_render_state();
                black_box(editor.render_state.load_full());
            });
        });
    }
    group.finish();
}

fn steady_state(c: &mut Criterion) {
    let mut group = c.benchmark_group("dispatch_publish");
    let mut editor = populated_editor();
    editor.publish_render_state();

    group.bench_function("steady_state", |b| {
        b.iter(|| {
            editor.publish_render_state();
            black_box(editor.render_state.load_full());
        });
    });
    group.finish();
}

fn publish_with_mode_highlights(c: &mut Criterion) {
    use lattice_mode::RangeHighlightRegistrar as _;
    let mut group = c.benchmark_group("dispatch_publish");
    for with in [false, true] {
        let mut editor = editor_with_doc(2_000);
        if with {
            // Eight ranges mid-file, on the lines the viewport shows.
            let base = editor.document.snapshot().buffer.byte_len() as usize / 2;
            let element = lattice_theme::ElementId(0);
            editor.range_highlights.register(
                editor.document_buffer_id,
                lattice_mode::ModeId::new("bench-mode"),
                std::sync::Arc::new(move |_| {
                    (0..8)
                        .map(|i| lattice_mode::RangeHighlight {
                            bytes: base + i * 40..base + i * 40 + 6,
                            element,
                        })
                        .collect()
                }),
            );
        }
        editor.publish_render_state();
        let name = if with {
            "publish_2000_with_mode_highlights"
        } else {
            "publish_2000_without_mode_highlights"
        };
        group.bench_function(name, |b| {
            b.iter(|| {
                editor.publish_render_state();
                black_box(editor.render_state.load_full());
            });
        });
    }
    group.finish();
}

fn press(editor: &mut Editor, keys: &str) {
    let mut partial = Vec::new();
    for chord in lattice_protocol::chord::parse_chord_sequence(keys).expect("keys") {
        let _ = editor.dispatch_chord(chord, &mut partial);
    }
}

fn insert_keystroke_with_suggestion(c: &mut Criterion) {
    let mut group = c.benchmark_group("dispatch_publish");
    for with in [false, true] {
        let mut editor = editor_with_doc(2_000);
        press(&mut editor, "A");
        if with {
            let text = editor.document.snapshot().buffer.clone();
            let ticket =
                editor
                    .inline_suggestions
                    .begin(editor.document_buffer_id, editor.cursor, &text);
            ticket.offer(
                lattice_mode::modes::inline_suggestion::InlineSuggestion::insert(
                    "xyz\n    more();\n}",
                ),
            );
            let _ = editor.run_tick_pending();
        }
        editor.publish_render_state();
        assert_eq!(
            editor.render_state.load_full().completion.ghost.is_some(),
            with,
            "the suggestion shows exactly when there is one"
        );
        let name = if with {
            "insert_keystroke_2000_typing_through_suggestion"
        } else {
            "insert_keystroke_2000_no_suggestion"
        };
        group.bench_function(name, |b| {
            b.iter(|| {
                press(&mut editor, "x");
                editor.publish_render_state();
                press(&mut editor, "<BS>");
                editor.publish_render_state();
                black_box(editor.render_state.load_full());
            });
        });
    }
    group.finish();
}

fn mutated_modes(c: &mut Criterion) {
    let mut group = c.benchmark_group("dispatch_publish");
    let mut editor = populated_editor();
    editor.publish_render_state();

    let toggle_id = BufferId(9_999);
    group.bench_function("mutated_modes", |b| {
        b.iter(|| {
            if let std::collections::hash_map::Entry::Vacant(e) =
                editor.active_modes.entry(toggle_id)
            {
                e.insert(ActiveModes::default());
            } else {
                editor.active_modes.remove(&toggle_id);
            }
            editor.publish_render_state();
            black_box(editor.render_state.load_full());
        });
    });
    group.finish();
}

fn mutated_all(c: &mut Criterion) {
    let mut group = c.benchmark_group("dispatch_publish");
    let mut editor = populated_editor();
    editor.publish_render_state();

    let toggle_id = BufferId(9_999);
    group.bench_function("mutated_all", |b| {
        b.iter(|| {
            // pane_tree: cheap version-bumping mutation that keeps
            // the tree shape stable.
            let leaves = editor.pane_tree.leaves().len();
            editor.pane_tree.set_active(leaves.saturating_sub(1));
            if let std::collections::hash_map::Entry::Vacant(e) =
                editor.active_modes.entry(toggle_id)
            {
                e.insert(ActiveModes::default());
            } else {
                editor.active_modes.remove(&toggle_id);
            }
            if let std::collections::hash_map::Entry::Vacant(e) =
                editor.buffer_locals.entry(toggle_id)
            {
                e.insert(BufferLocals::new());
            } else {
                editor.buffer_locals.remove(&toggle_id);
            }
            // ML.3c: progress no longer flows through publish, so the
            // per-iteration `$/progress` toggle is gone.
            editor.publish_render_state();
            black_box(editor.render_state.load_full());
        });
    });
    group.finish();
}

fn unmemoised(c: &mut Criterion) {
    let mut group = c.benchmark_group("dispatch_publish");
    let mut editor = populated_editor();
    editor.publish_render_state();

    group.bench_function("unmemoised", |b| {
        b.iter(|| {
            // Force every cached sub-state to miss without doing
            // any per-iteration mutation work — pre-B.4 equivalent.
            editor
                .publish_cache
                .lock()
                .expect("publish_cache mutex poisoned")
                .clear();
            editor.publish_render_state();
            black_box(editor.render_state.load_full());
        });
    });
    group.finish();
}

/// A typed key, start to publish, while a stream writes at the inline
/// sink's pacing (one append a frame, `lattice_ai::llm::sink::FRAME`). The
/// keystroke ratchet's bar, with sustained streaming beside it:
///
/// - `idle` — nothing streaming: the reference.
/// - `same_buffer` — inline output into the document being typed in: the
///   actor serializes the stream's writes with the key's, the key is rebased
///   over any it had not seen, and the caret adoption runs on the next key.
/// - `other_document` — a stream into another document (a chat beside the
///   file): contention for the CPU and the runtime only.
///
/// Each iteration types a character and deletes it, so the document keeps its
/// size; the number is the pair. A stream that stops writing fails the
/// benchmark: without its writes, the number is `idle` under another name.
fn keystroke_while_streaming(c: &mut Criterion) {
    use lattice_core::tracked::{AppendOutcome, Stickiness, TrackedRangeChange, TrackedRangeId};
    use lattice_host::action::Action;
    use std::sync::atomic::{AtomicBool, Ordering};
    const FRAME: std::time::Duration = std::time::Duration::from_millis(16);
    let mut group = c.benchmark_group("dispatch_publish::keystroke_while_streaming");
    for variant in ["idle", "same_buffer", "other_document"] {
        let mut editor = editor_with_doc(2_000);
        editor.publish_render_state();
        let target: Option<std::sync::Arc<dyn lattice_runtime::Document>> = match variant {
            "same_buffer" => Some(editor.document.as_arc()),
            "other_document" => {
                let registry: lattice_grammar::CommandRegistryHandle = std::sync::Arc::new(
                    arc_swap::ArcSwap::from_pointee(lattice_grammar::CommandRegistry::new()),
                );
                Some(std::sync::Arc::new(lattice_runtime::spawn_document(
                    BufferId(9_999),
                    Document::from_text("chat\n"),
                    registry,
                )))
            }
            _ => None,
        };
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let streamer = target.map(|doc| {
            let stop = stop.clone();
            let id = TrackedRangeId::next();
            // Near the top of the document typed in, or at the end of the chat.
            let at = (doc.snapshot().buffer.byte_len() as usize).min(10);
            lattice_runtime::block_on(doc.update_tracked_ranges(vec![TrackedRangeChange::Track {
                id,
                bytes: at..at,
                stickiness: Stickiness::NeverGrows,
            }]))
            .expect("the anchor is tracked");
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let wrote =
                        lattice_runtime::block_on(doc.append_to_tracked(id, "tok ".to_string()));
                    assert!(
                        matches!(wrote, Ok(AppendOutcome::Appended)),
                        "the stream stopped writing: {wrote:?}"
                    );
                    std::thread::sleep(FRAME);
                }
            })
        });
        let kind = editor.active_buffer;
        group.bench_function(variant, |b| {
            b.iter(|| {
                let _ = editor.dispatch_fused(Action::Insert("x".to_string()), kind, false, false);
                let _ = editor.dispatch_fused(Action::DeleteCharBackward, kind, false, false);
                editor.publish_render_state();
                black_box(editor.render_state.load_full());
            });
        });
        stop.store(true, Ordering::Relaxed);
        if let Some(t) = streamer {
            t.join().expect("the stream kept writing");
        }
    }
    group.finish();
}

criterion_group!(
    benches,
    keystroke_while_streaming,
    keystroke_publish,
    steady_state,
    publish_with_mode_highlights,
    insert_keystroke_with_suggestion,
    mutated_modes,
    mutated_all,
    unmemoised
);
criterion_main!(benches);
