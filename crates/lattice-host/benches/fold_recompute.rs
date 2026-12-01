//! D.3.f.2 (2026-05-29) / DX.3-C7 (2026-06-24): fold-recompute hot-path bench.
//!
//! Five workloads back the §6.5 / `fold-architecture.md`
//! claims that the registry indirection + hunk-overlay
//! emission stays well inside the one-frame keystroke→glyph ceiling (8.3 ms at 120 Hz) at
//! the v1 expected scales (N hunks ≤ 100 typical, ≤ 1000
//! pathological).
//!
//! - **`overlay_only_at_n_hunks`** — `Editor::recompute_folds`
//!   with foldmethod=Manual (primary returns `vec![]`),
//!   a published `HunkIndex` of N hunks, and the mode-owned
//!   `HunkFoldSource` overlay (registered by
//!   `diff-mode::on_activate` via the `FoldOverlayService`).
//!   Measures the registry dispatch + overlay emission +
//!   carry-over loop cost end-to-end against the production
//!   hot-path entry.
//!
//! - **`hunk_source_compute_pure`** — direct
//!   [`HunkFoldSource::compute_folds`] call over a session
//!   carrying N published hunks. Isolates the per-hunk
//!   allocation + identity-hash cost from the Editor seam
//!   and the carry-over merge. Establishes the source's
//!   inherent floor so changes in the integration cost can
//!   be attributed to either the registry plumbing or the
//!   source itself.
//!
//! - **`fold_identity_hash`** — raw `hunk_fold_identity`
//!   cost. Sanity check that the `DefaultHasher` salt is
//!   cheap enough to amortise per-hunk in the source's
//!   per-emit loop.
//!
//! - **`carry_closed_state`** — matching rebuilt folds to the ones
//!   they replace, at the fold counts of a small, a large and a very
//!   large file. `same_lines` is typing within a line. `moved` is a
//!   rebuild that finds every fold a line away from where it was.
//!
//! - **`fold_levels`** — nesting depths, which `foldlevel` needs
//!   when a rebuild finds new folds, at the same fold counts.
//!
//! - **`syntax_folds`** — finding a Rust file's folds in its tree,
//!   which each parse is followed by. Each function is 20 lines,
//!   and most of its nodes are inside a single line, as in real
//!   code.
//!
//! Run:
//!
//!   cargo bench -p lattice-host --bench fold_recompute
//!
//! Backs paramount goal #1 (sub-frame keystroke→glyph). CI
//! gate enforcement deferred until either the bench falls
//! into a CI runner with stable wall-clock guarantees or a
//! visual regression motivates an absolute ceiling. The
//! recorded baselines live in
//! `docs/dev/operations/benchmarks.md`.

use std::sync::Arc;

use criterion::{BatchSize, BenchmarkId, Criterion, black_box, criterion_group, criterion_main};
use smallvec::smallvec;

use lattice_core::{BufferId, Fold, FoldSource};
use lattice_diff::{DiffAlgorithm, Hunk, HunkIndex, HunkKind, LineRange};
use lattice_host::diff::fold::{HUNK_FOLD_NAMESPACE, HunkFoldSource, hunk_fold_identity};
use lattice_host::diff::subsystem::DiffSession;
use lattice_host::editor::Editor;
use lattice_host::folds::{carry_closed_state, compute_syntax_folds, fold_levels};

/// Build a synthetic `HunkIndex` with `n` Add hunks of 4
/// current-side lines each, spaced 16 lines apart. Matches
/// the "many small hunks scattered through a file" shape
/// that drives the real keystroke budget — the pathological
/// case isn't huge hunks (those are uncommon) but lots of
/// them.
fn make_hunks(n: u32) -> Arc<HunkIndex> {
    let mut hunks = Vec::with_capacity(n as usize);
    for i in 0..n {
        let start = i * 16;
        let end = start + 4;
        hunks.push(Hunk {
            kind: HunkKind::Add,
            ranges: smallvec![LineRange::new(start, start), LineRange::new(start, end)],
            refine: Default::default(),
        });
    }
    Arc::new(HunkIndex {
        hunks,
        algorithm: DiffAlgorithm::Histogram,
        revision: 1,
    })
}

fn bench_overlay_only_at_n_hunks(c: &mut Criterion) {
    let mut group = c.benchmark_group("overlay_only_at_n_hunks");
    for &n in &[0u32, 10, 100, 1_000] {
        // DX.3-C7: hunk folds are mode-owned. Boot a real editor (wires
        // the fold-overlay + diff-subsystem services), register a session
        // + activate diff-mode so `on_activate` registers the
        // `HunkFoldSource`, then measure steady-state `recompute_folds`
        // (idempotent for a fixed `HunkIndex`). Setup is per-N, outside
        // the measured loop.
        let mut editor = Editor::boot(lattice_core::Document::from_text("x\n"));
        let bid = editor.document_buffer_id;
        let session = editor
            .diff_subsystem
            .register(bid, DiffAlgorithm::Histogram);
        if n > 0 {
            session.publish(make_hunks(n));
        }
        editor
            .diff_subsystem
            .mode_bridge()
            .note_session_opened(bid, &[bid]);
        editor.apply_pending_diff_mode_changes();
        group.bench_with_input(BenchmarkId::new("hunks", n), &(), |b, _| {
            b.iter(|| {
                editor.recompute_folds();
                black_box(&editor.folds);
            });
        });
    }
    group.finish();
}

fn bench_hunk_source_compute_pure(c: &mut Criterion) {
    let mut group = c.benchmark_group("hunk_source_compute_pure");
    for &n in &[0u32, 10, 100, 1_000] {
        let session = Arc::new(DiffSession::new(BufferId(1), DiffAlgorithm::Histogram));
        if n > 0 {
            session.publish(make_hunks(n));
        }
        // D-fix.5: `HunkFoldSource` is slot-aware; slot 1 = current side
        // (the pre-D-fix.5 hard-coded behaviour the bench measured).
        let source = HunkFoldSource::new(session, BufferId(1), 1);
        group.bench_with_input(BenchmarkId::new("hunks", n), &(), |b, _| {
            b.iter(|| {
                let out: Vec<Fold> = black_box(&source).compute_folds();
                black_box(out);
            });
        });
    }
    group.finish();
}

fn bench_fold_identity_hash(c: &mut Criterion) {
    c.bench_function("fold_identity_hash", |b| {
        b.iter(|| black_box(hunk_fold_identity(black_box(42), black_box(58))));
    });
}

/// `n` folds of which each ten share an identity, as blocks with the same
/// first line do, all `shift` lines down.
fn folds_with_shared_identities(n: u32, shift: u32) -> Vec<Fold> {
    (0..n)
        .map(|i| Fold {
            start_line: i * 6 + shift,
            end_line: i * 6 + 4 + shift,
            closed: i % 3 == 0,
            identity: Some(u64::from(i / 10)),
        })
        .collect()
}

fn bench_carry_closed_state(c: &mut Criterion) {
    let mut group = c.benchmark_group("carry_closed_state");
    for &n in &[100u32, 1_000, 10_000] {
        let prev = folds_with_shared_identities(n, 0);
        for (name, shift) in [("same_lines", 0), ("moved", 1)] {
            let next = folds_with_shared_identities(n, shift);
            group.bench_with_input(BenchmarkId::new(name, n), &(), |b, _| {
                b.iter_batched_ref(
                    || next.clone(),
                    |next| carry_closed_state(black_box(next), black_box(&prev), &[]),
                    BatchSize::LargeInput,
                );
            });
        }
    }
    group.finish();
}

/// Blocks of five folds nested three deep.
fn bench_fold_levels(c: &mut Criterion) {
    let mut group = c.benchmark_group("fold_levels");
    for &n in &[100u32, 1_000, 10_000] {
        let folds: Vec<Fold> = (0..n)
            .map(|i| {
                let (from, to) = [(0, 9), (1, 8), (2, 4), (5, 7), (6, 7)][i as usize % 5];
                let block = i / 5 * 10;
                Fold {
                    start_line: block + from,
                    end_line: block + to,
                    closed: false,
                    identity: Some(u64::from(i)),
                }
            })
            .collect();
        group.bench_with_input(BenchmarkId::new("folds", n), &(), |b, _| {
            b.iter(|| fold_levels(black_box(&folds)));
        });
    }
    group.finish();
}

fn bench_syntax_folds(c: &mut Criterion) {
    let mut group = c.benchmark_group("syntax_folds");
    for &lines in &[1_000u32, 10_000, 60_000] {
        let text: String = (0..lines / 20)
            .map(|i| {
                format!(
                    "/// Number {i}.\nfn f{i}(a: &str, b: Option<u32>) -> Result<u32, String> {{\n{}    match b {{\n        Some(n) if n > {i} => {{\n            Ok(n + 1)\n        }}\n        _ => Err(a.to_string()),\n    }}\n}}\n\n",
                    "    let x = a.len().saturating_sub(b.unwrap_or(1) as usize);\n".repeat(10),
                )
            })
            .collect();
        let mut syntax = lattice_syntax::Syntax::for_language(lattice_syntax::Lang::Rust)
            .expect("the Rust grammar loads")
            .expect("Rust has a grammar");
        syntax.parse(&text);
        group.bench_with_input(BenchmarkId::new("lines", lines), &(), |b, _| {
            b.iter(|| compute_syntax_folds(black_box(syntax.snapshot())));
        });
    }
    group.finish();
}

// Sanity: the per-buffer hunk-fold id namespace is the constant we
// expect (would fail to compile if the API drifted).
#[allow(dead_code)]
const _ASSERT_OVERLAY_NS: u64 = HUNK_FOLD_NAMESPACE;

criterion_group!(
    benches,
    bench_overlay_only_at_n_hunks,
    bench_hunk_source_compute_pure,
    bench_fold_identity_hash,
    bench_carry_closed_state,
    bench_fold_levels,
    bench_syntax_folds
);
criterion_main!(benches);
