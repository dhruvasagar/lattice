#![allow(clippy::unwrap_used, clippy::panic)]
//! M.-0 (2026-05-31): `Document` hot-path baseline.
//!
//! Two bench groups capture the per-frame and per-keystroke cost
//! `Document` is on today. M.0 (the trait + ArcSwap refactor) must
//! keep both within noise of these numbers — the slice plan's
//! no-regression gate.
//!
//! - `document_read_p99_us` — what the renderer hits every frame:
//!   per-line rope access over a viewport-sized window plus
//!   selections / version reads. M.0 moves this through the trait
//!   method `rope_snapshot()` returning `Arc<Rope>`.
//!
//! - `document_edit_p99_us` — what the dispatcher hits every
//!   keystroke: `apply_edit` (insert / delete) plus
//!   `set_selections` at motion cadence. M.0 moves these to `&self`
//!   methods that allocate a new `Arc<Rope>` / `Arc<SelectionSet>`
//!   on commit; the Arc-churn cost must show up here if it
//!   regresses.
//!
//! Each group runs at three document sizes (10 / 1k / 100k lines)
//! so the linear part of the per-line read scales separately from
//! the per-edit constant.
//!
//! Run:
//!
//!   cargo bench -p lattice-core --bench document_hotpath
//!
//! Baseline numbers land in
//! `docs/dev/operations/benchmarks.md` once M.-0 is merged; M.0's
//! PR description quotes the before/after delta.

use criterion::{BenchmarkId, Criterion, Throughput, black_box, criterion_group, criterion_main};

use lattice_core::Document;
use lattice_protocol::edit::Edit;
use lattice_protocol::position::Position;
use lattice_protocol::selection::{Selection, SelectionSet};

/// Build a `Document` with `n_lines` lines of synthetic but
/// non-trivial content. Mirrors `buffer.rs`'s fixture so the two
/// benches are directly comparable on rope cost.
fn build_doc(n_lines: usize) -> Document {
    let mut s = String::with_capacity(n_lines * 64);
    for i in 0..n_lines {
        s.push_str(&format!("line {i}: the quick brown fox jumps over\n"));
    }
    Document::from_text(s)
}

/// Build a `SelectionSet` with a single collapsed cursor at
/// `(line, 0)`. Motion-cadence writes replace this with a new set
/// pointing at the next line.
fn cursor_at(line: u32) -> SelectionSet {
    SelectionSet::single(Selection::cursor(Position::new(line, 0)))
}

// ─────────────────────────────────────────────────────────────────
// document_read_p99_us — renderer hot path
// ─────────────────────────────────────────────────────────────────

/// Walk a 50-line viewport — what the renderer does once per
/// frame for each visible pane. Reads each line via Buffer's
/// public `line()` API, then reads selections + version (every
/// render needs these for cursor placement + cache invalidation).
fn viewport_walk(c: &mut Criterion) {
    let mut g = c.benchmark_group("document_read_p99_us::viewport_walk");
    for size in [10usize, 1_000, 100_000] {
        let doc = build_doc(size);
        // Viewport: 50 lines starting at row min(size/2, size-50).
        let start = size.saturating_sub(50).min(size / 2) as u32;
        let line_count = doc.buffer().content_line_count();
        g.throughput(Throughput::Elements(50));
        g.bench_with_input(BenchmarkId::from_parameter(size), &doc, |bencher, d| {
            bencher.iter(|| {
                let buf = d.buffer();
                let mut chars = 0usize;
                for row in 0..50u32 {
                    let line_idx = start + row;
                    if line_idx < line_count
                        && let Some(s) = buf.line(line_idx)
                    {
                        chars += s.len();
                    }
                }
                let _ = black_box(d.selections());
                let _ = black_box(d.version());
                let _ = black_box(d.text_version());
                black_box(chars);
            });
        });
    }
    g.finish();
}

// ─────────────────────────────────────────────────────────────────
// document_edit_p99_us — dispatcher hot path
// ─────────────────────────────────────────────────────────────────

/// Single-char insert at the document's midpoint. The typical
/// typing-cadence edit shape.
fn insert_at_middle(c: &mut Criterion) {
    let mut g = c.benchmark_group("document_edit_p99_us::insert_at_middle");
    for size in [10usize, 1_000, 100_000] {
        let mid = (size / 2) as u32;
        g.throughput(Throughput::Elements(1));
        g.bench_with_input(BenchmarkId::from_parameter(size), &size, |bencher, &sz| {
            bencher.iter_with_setup(
                || build_doc(sz),
                |mut d| {
                    d.apply_edit(Edit::insert(black_box(Position::new(mid, 0)), "x"))
                        .unwrap();
                },
            );
        });
    }
    g.finish();
}

/// Single-char delete at the document's midpoint. The symmetric
/// keystroke-cadence write.
fn delete_at_middle(c: &mut Criterion) {
    use lattice_protocol::position::Range;
    let mut g = c.benchmark_group("document_edit_p99_us::delete_at_middle");
    for size in [10usize, 1_000, 100_000] {
        let mid = (size / 2) as u32;
        g.throughput(Throughput::Elements(1));
        g.bench_with_input(BenchmarkId::from_parameter(size), &size, |bencher, &sz| {
            bencher.iter_with_setup(
                || build_doc(sz),
                |mut d| {
                    let range = Range::new(Position::new(mid, 0), Position::new(mid, 1));
                    d.apply_edit(Edit::delete(black_box(range))).unwrap();
                },
            );
        });
    }
    g.finish();
}

/// `set_selections` at motion cadence — every `hjkl` keystroke
/// fires one. M.0 routes this through `ArcSwap::store(Arc::new(...))`
/// so each call allocates. Bench detects regression if that path
/// grows materially.
fn set_selections_motion(c: &mut Criterion) {
    let mut g = c.benchmark_group("document_edit_p99_us::set_selections_motion");
    for size in [10usize, 1_000, 100_000] {
        g.throughput(Throughput::Elements(1));
        g.bench_with_input(BenchmarkId::from_parameter(size), &size, |bencher, &sz| {
            let mut d = build_doc(sz);
            let mut row = 0u32;
            bencher.iter(|| {
                row = (row + 1) % sz as u32;
                d.set_selections(cursor_at(black_box(row)));
            });
        });
    }
    g.finish();
}

/// A keystroke insert in a 1k-line document while `n` ranges are tracked
/// (snippet-integrity SI.2: a snippet's placeholders). The document moves
/// each tracked range across the edit. A published snapshot shares the set,
/// so the edit also copies it — the bench holds a clone, as the actor's
/// last-published snapshot does, to price that copy in. `n = 0` is the
/// no-snippet case and must sit within noise of `insert_at_middle/1000`.
fn insert_with_tracked_ranges(c: &mut Criterion) {
    use lattice_core::tracked::{Stickiness, TrackedRangeId};
    let mut g = c.benchmark_group("document_edit_p99_us::insert_with_tracked_ranges");
    for n in [0usize, 8, 64] {
        g.throughput(Throughput::Elements(1));
        g.bench_with_input(BenchmarkId::from_parameter(n), &n, |bencher, &n| {
            bencher.iter_with_setup(
                || {
                    let mut d = build_doc(1_000);
                    // Ranges after the edit point, so every one shifts.
                    let base = d.buffer().position_to_byte(Position::new(600, 0)).unwrap();
                    d.update_tracked_ranges(|t| {
                        for i in 0..n {
                            let at = base + i * 8;
                            t.insert(TrackedRangeId::next(), at..at + 4, Stickiness::NeverGrows);
                        }
                    });
                    let held = std::sync::Arc::clone(d.tracked_ranges());
                    (d, held)
                },
                |(mut d, held)| {
                    d.apply_edit(Edit::insert(black_box(Position::new(500, 0)), "x"))
                        .unwrap();
                    black_box(held);
                },
            );
        });
    }
    g.finish();
}

/// A keystroke insert in a 1k-line document whose change list holds `n`
/// entries (vim's change list, `lattice_core::change_list`). The document
/// moves each entry across the edit and records the keystroke's own; the
/// actor's last-published snapshot shares the list, so the edit also copies
/// it, and the bench holds a clone to price that copy in. `n = 100` is the
/// cap, the most a document ever carries. `n = 0` is a document's first
/// edit and must sit within noise of `insert_at_middle/1000`.
fn insert_with_change_list(c: &mut Criterion) {
    let mut g = c.benchmark_group("document_edit_p99_us::insert_with_change_list");
    for n in [0usize, 100] {
        g.throughput(Throughput::Elements(1));
        g.bench_with_input(BenchmarkId::from_parameter(n), &n, |bencher, &n| {
            bencher.iter_with_setup(
                || {
                    let mut d = build_doc(1_000);
                    // One change every ten lines, so half sit below the
                    // keystroke and shift.
                    for i in 0..n {
                        let line = (i * 10) as u32 % 1_000;
                        d.apply_edit(Edit::insert(Position::new(line, 0), "c"))
                            .unwrap();
                    }
                    let held = std::sync::Arc::clone(d.change_list());
                    (d, held)
                },
                |(mut d, held)| {
                    d.apply_edit(Edit::insert(black_box(Position::new(505, 0)), "x"))
                        .unwrap();
                    black_box(held);
                },
            );
        });
    }
    g.finish();
}

/// A keystroke typed into a linked range (snippet-integrity SI.7: a
/// placeholder with mirrors) in a 1k-line document: the document applies the
/// edit and then copies the range's text into each of `copies` siblings.
/// `copies = 0` is a linked-free insert with the same tracked set, the
/// baseline the mirroring cost sits on.
fn insert_into_linked_range(c: &mut Criterion) {
    use lattice_core::tracked::{Stickiness, TrackedRangeChange, TrackedRangeId};
    let mut g = c.benchmark_group("document_edit_p99_us::insert_into_linked_range");
    for copies in [0usize, 1, 3, 8] {
        g.throughput(Throughput::Elements(1));
        g.bench_with_input(
            BenchmarkId::from_parameter(copies),
            &copies,
            |bencher, &copies| {
                bencher.iter_with_setup(
                    || {
                        let mut d = build_doc(1_000);
                        // The source on line 500, its copies on the lines after.
                        let ids: Vec<TrackedRangeId> =
                            (0..=copies).map(|_| TrackedRangeId::next()).collect();
                        let starts: Vec<usize> = (0..=copies)
                            .map(|i| {
                                d.buffer()
                                    .position_to_byte(Position::new(500 + i as u32, 5))
                                    .unwrap()
                            })
                            .collect();
                        d.update_tracked_ranges(|t| {
                            for (id, at) in ids.iter().zip(&starts) {
                                t.insert(*id, *at..*at + 3, Stickiness::GrowsAtEdges);
                            }
                            if copies > 0 {
                                t.apply(TrackedRangeChange::Link(ids.clone()));
                            }
                        });
                        let held = std::sync::Arc::clone(d.tracked_ranges());
                        (d, held)
                    },
                    |(mut d, held)| {
                        d.apply_edit(Edit::insert(black_box(Position::new(500, 6)), "x"))
                            .unwrap();
                        black_box(held);
                    },
                );
            },
        );
    }
    g.finish();
}

/// LL.12: one streamed chunk appended at a tracked anchor mid-document, on
/// the amend path a stream takes after its first write (the entry is still
/// the top of the undo stack). Compare with `insert_at_middle` at the same
/// size: the anchor is resolved by id, not by scanning, so an append should
/// cost what a typed character does and nothing more.
fn append_to_tracked(c: &mut Criterion) {
    use lattice_core::tracked::{Stickiness, TrackedRangeId};
    let mut g = c.benchmark_group("document_edit_p99_us::append_to_tracked");
    for size in [10usize, 1_000, 100_000] {
        g.throughput(Throughput::Elements(1));
        g.bench_with_input(BenchmarkId::from_parameter(size), &size, |bencher, &sz| {
            bencher.iter_with_setup(
                || {
                    let mut d = build_doc(sz);
                    let at = (d.buffer().byte_len() / 2) as usize;
                    let id = TrackedRangeId::next();
                    d.update_tracked_ranges(|t| t.insert(id, at..at, Stickiness::NeverGrows));
                    d.append_to_tracked(id, "warm ").unwrap();
                    (d, id)
                },
                |(mut d, id)| {
                    d.append_to_tracked(id, black_box("token ")).unwrap();
                },
            );
        });
    }
    g.finish();
}

/// LL.13a: a typed character positioned before `k` appends it had not seen,
/// rebased over them in the turn that applies it. `k = 0` is the cost every
/// key now pays for the check; one append is the case a stream produces.
fn rebase_over_appends(c: &mut Criterion) {
    use lattice_core::tracked::{Stickiness, TrackedRangeId};
    let mut g = c.benchmark_group("document_edit_p99_us::rebase_over_appends");
    for k in [0usize, 1, 8] {
        g.throughput(Throughput::Elements(1));
        g.bench_with_input(BenchmarkId::from_parameter(k), &k, |bencher, &k| {
            bencher.iter_with_setup(
                || {
                    let mut d = build_doc(1_000);
                    let at = (d.buffer().byte_len() / 2) as usize;
                    let id = TrackedRangeId::next();
                    d.update_tracked_ranges(|t| t.insert(id, at..at, Stickiness::NeverGrows));
                    let base = d.text_version();
                    for _ in 0..k {
                        d.append_to_tracked(id, "token ").unwrap();
                    }
                    (d, base)
                },
                |(mut d, base)| {
                    d.apply_edit_based_on(
                        Edit::insert(black_box(Position::new(900, 0)), "x"),
                        base,
                    )
                    .unwrap();
                },
            );
        });
    }
    g.finish();
}

/// A two-edit batch (an operator's shape) positioned before `k` appends and
/// rebased over them in the turn that applies it. `k = 0` is what every
/// operator now pays for the check; compare `rebase_over_appends`.
fn rebase_batch_over_appends(c: &mut Criterion) {
    use lattice_core::document::BaseMismatch;
    use lattice_core::tracked::{Stickiness, TrackedRangeId};
    use lattice_protocol::position::Range;
    let mut g = c.benchmark_group("document_edit_p99_us::rebase_batch_over_appends");
    for k in [0usize, 1, 8] {
        g.throughput(Throughput::Elements(1));
        g.bench_with_input(BenchmarkId::from_parameter(k), &k, |bencher, &k| {
            bencher.iter_with_setup(
                || {
                    let mut d = build_doc(1_000);
                    let at = (d.buffer().byte_len() / 2) as usize;
                    let id = TrackedRangeId::next();
                    d.update_tracked_ranges(|t| t.insert(id, at..at, Stickiness::NeverGrows));
                    let base = d.text_version();
                    for _ in 0..k {
                        d.append_to_tracked(id, "token\n").unwrap();
                    }
                    (d, base)
                },
                |(mut d, base)| {
                    d.apply_edit_batch_based_on(
                        black_box(vec![
                            Edit::delete(Range::new(Position::new(900, 0), Position::new(901, 0))),
                            Edit::insert(Position::new(900, 0), "x\n"),
                        ]),
                        base,
                        BaseMismatch::UseAsGiven,
                    )
                    .unwrap();
                },
            );
        });
    }
    g.finish();
}

criterion_group!(
    benches,
    rebase_over_appends,
    rebase_batch_over_appends,
    append_to_tracked,
    viewport_walk,
    insert_at_middle,
    delete_at_middle,
    set_selections_motion,
    insert_with_tracked_ranges,
    insert_with_change_list,
    insert_into_linked_range
);
criterion_main!(benches);
