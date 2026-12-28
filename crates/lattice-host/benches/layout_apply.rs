#![allow(clippy::unwrap_used, clippy::panic)]
//! What applying a layout costs: a 12-pane spec over three tabs, every pane
//! an open buffer, so the number is the apply itself and not file reads.
//!
//! An apply runs once per layout command (`:layout`, a preset, a history
//! step), never per keystroke, so there is no frame budget to hold it to.
//! It is benched so that an apply which went quadratic in panes or tabs, or
//! started publishing per pane, shows here. See
//! `docs/dev/architecture/layout.md` §5.1.
//!
//! Run: `cargo bench -p lattice-host --bench layout_apply`.

use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};

use lattice_core::BufferId;
use lattice_core::Document as CoreDocument;
use lattice_core::ui::layout::{
    ApplyTarget, BufferRef, LayoutSpec, NodeSpec, PaneContent, PaneSpec, SizedNode, TabSpec,
};
use lattice_core::ui::pane::SplitOrientation;
use lattice_host::editor::Editor;

/// An editor with twelve files open, and their buffer ids.
fn editor_with_twelve_buffers(dir: &std::path::Path) -> (Editor, Vec<BufferId>) {
    let mut e = Editor::boot(CoreDocument::from_text(""));
    let ids = (0..12)
        .map(|i| {
            let path = dir.join(format!("f{i}.rs"));
            std::fs::write(&path, format!("fn f{i}() {{}}\n")).unwrap();
            e.do_edit(Some(path), false);
            e.active_pane_buffer_id()
        })
        .collect();
    (e, ids)
}

/// Three tabs, each a main pane beside a column of three.
fn spec(ids: &[BufferId]) -> LayoutSpec {
    let leaf = |id: BufferId| SizedNode {
        size: None,
        node: NodeSpec::Pane(PaneSpec::new(PaneContent::Buffer(BufferRef::Id(id)))),
    };
    let tabs = ids
        .chunks(4)
        .map(|four| TabSpec {
            label: None,
            root: NodeSpec::Split {
                orientation: SplitOrientation::Vertical,
                children: vec![
                    leaf(four[0]),
                    SizedNode {
                        size: None,
                        node: NodeSpec::Split {
                            orientation: SplitOrientation::Horizontal,
                            children: four[1..].iter().copied().map(leaf).collect(),
                        },
                    },
                ],
            },
        })
        .collect();
    LayoutSpec { tabs }
}

fn apply_twelve_panes_three_tabs(c: &mut Criterion) {
    let dir = tempfile::tempdir().unwrap();
    c.bench_function("layout::apply/12-panes-3-tabs", |b| {
        b.iter_batched(
            || {
                let (e, ids) = editor_with_twelve_buffers(dir.path());
                let spec = spec(&ids);
                (e, spec)
            },
            |(mut e, spec)| {
                let report = e
                    .apply_layout(black_box(&spec), ApplyTarget::CurrentTab)
                    .unwrap();
                (e, report)
            },
            BatchSize::LargeInput,
        )
    });
}

criterion_group!(benches, apply_twelve_panes_three_tabs);
criterion_main!(benches);
