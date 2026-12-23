#![allow(clippy::unwrap_used, clippy::panic)]
//! Criterion benchmarks for pane-tree layout (ZP.5).
//!
//! `PaneTree::compute_rects` is on the per-frame path in both
//! renderers' peers — the TUI draw path calls it, and so does the
//! per-pane viewport-sizing loop. Zoom (`<C-w>z`) adds a branch at its
//! head, so the number that matters is not "how fast is zoom" but
//! **zoomed vs. unzoomed on the same tree**: zoom should be strictly
//! cheaper, because it returns one rect instead of walking N leaves.
//! A zoomed measurement that came out *slower* would mean the branch
//! is costing more than the walk it replaces.
//!
//! See `docs/dev/architecture/pane-zoom.md` §8.

use criterion::{BenchmarkId, Criterion, black_box, criterion_group, criterion_main};

use lattice_core::ui::pane::{PaneRect, PaneState, PaneTree, SplitOrientation};

/// An `n`-leaf tree, alternating split orientations so both recursion
/// arms are exercised rather than one deep spine of the same kind.
fn tree_with(n: usize) -> PaneTree {
    let mut t = PaneTree::single(PaneState::default());
    for i in 1..n {
        let orientation = if i % 2 == 0 {
            SplitOrientation::Horizontal
        } else {
            SplitOrientation::Vertical
        };
        let new_idx = t.split_active(orientation);
        t.set_active(new_idx);
    }
    t
}

fn area() -> PaneRect {
    PaneRect {
        x: 0,
        y: 0,
        width: 200,
        height: 60,
    }
}

fn compute_rects_unzoomed(c: &mut Criterion) {
    let mut g = c.benchmark_group("pane::compute_rects_unzoomed");
    for n in [1usize, 2, 4, 8] {
        let t = tree_with(n);
        g.bench_with_input(BenchmarkId::from_parameter(n), &t, |b, t| {
            b.iter(|| black_box(t.compute_rects(black_box(area()))));
        });
    }
    g.finish();
}

/// The same trees as `compute_rects_unzoomed`, with the outermost split
/// pinned, as a sidebar layout has. A pin is sized by arithmetic on its
/// cells instead of a ratio, so it should cost what a ratio split costs.
fn compute_rects_pinned(c: &mut Criterion) {
    use lattice_core::ui::layout::{
        NodeSpec, PaneContent, PaneSpec, Size, SizedNode, capture, lower,
    };
    let mut g = c.benchmark_group("pane::compute_rects_pinned");
    for n in [2usize, 4, 8] {
        let rest = capture(&tree_with(n - 1));
        let spec = NodeSpec::Split {
            orientation: SplitOrientation::Vertical,
            children: vec![
                SizedNode {
                    size: Some(Size::Cells(30)),
                    node: NodeSpec::Pane(PaneSpec::new(PaneContent::Empty)),
                },
                SizedNode {
                    size: None,
                    node: rest,
                },
            ],
        };
        let lowered = lower(&spec, area()).unwrap();
        let panes = lowered.panes.iter().map(|_| PaneState::default()).collect();
        let t = PaneTree::from_parts(lowered.root, panes, 0).unwrap();
        g.bench_with_input(BenchmarkId::from_parameter(n), &t, |b, t| {
            b.iter(|| black_box(t.compute_rects(black_box(area()))));
        });
    }
    g.finish();
}

fn compute_rects_zoomed(c: &mut Criterion) {
    let mut g = c.benchmark_group("pane::compute_rects_zoomed");
    for n in [2usize, 4, 8] {
        let mut t = tree_with(n);
        assert!(t.toggle_zoom(), "{n}-leaf tree must be zoomable");
        g.bench_with_input(BenchmarkId::from_parameter(n), &t, |b, t| {
            b.iter(|| black_box(t.compute_rects(black_box(area()))));
        });
    }
    g.finish();
}

/// The GPUI peer's entry point — it recurses over `PaneNode` itself
/// rather than calling `compute_rects`, and reaches zoom through
/// `render_root`. Benched so a future change that made the zoomed arm
/// allocate (it returns a `Cow`, and the owned arm is a bare `Leaf`
/// with no boxed children today) shows up here.
fn render_root(c: &mut Criterion) {
    let mut g = c.benchmark_group("pane::render_root");
    for n in [2usize, 8] {
        let mut t = tree_with(n);
        g.bench_with_input(BenchmarkId::new("unzoomed", n), &t, |b, t| {
            b.iter(|| black_box(t.render_root()));
        });
        t.toggle_zoom();
        g.bench_with_input(BenchmarkId::new("zoomed", n), &t, |b, t| {
            b.iter(|| black_box(t.render_root()));
        });
    }
    g.finish();
}

/// Lowering a layout and capturing one, both run once per layout apply or
/// save, never per frame. Benched at 12 panes, the size of a large
/// hand-written layout, so a lowering that went quadratic shows up.
fn layout_lower_and_capture(c: &mut Criterion) {
    use lattice_core::ui::layout::{capture, lower};
    let mut g = c.benchmark_group("layout");
    let t = tree_with(12);
    let spec = capture(&t);
    g.bench_function("capture/12", |b| {
        b.iter(|| black_box(capture(black_box(&t))))
    });
    g.bench_function("lower/12", |b| {
        b.iter(|| black_box(lower(black_box(&spec), area())))
    });
    g.finish();
}

criterion_group!(
    benches,
    compute_rects_unzoomed,
    compute_rects_pinned,
    compute_rects_zoomed,
    render_root,
    layout_lower_and_capture
);
criterion_main!(benches);
