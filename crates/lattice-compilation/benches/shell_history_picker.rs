#![allow(clippy::unwrap_used)]
//! Opening the `shell-history` picker (`q!`, `:history shell`) over a full
//! ring.
//!
//! `init` copies the ring and builds a row per entry, a script's first
//! line and line count included. It runs on the keystroke that opens the
//! picker, so it is benched at the ring's cap with a realistic mix of
//! one-line commands and the scripts `g!` over a paragraph records.

use std::path::PathBuf;
use std::sync::Arc;

use criterion::{Criterion, black_box, criterion_group, criterion_main};
use lattice_compilation::picker::ShellHistorySource;
use lattice_compilation::{SHELL_HISTORY_CAP, ShellHistory};
use lattice_core::Buffer;
use lattice_picker::{ActiveBufferSnapshot, PickerContext, PickerSourceGenerator};
use lattice_protocol::position::Position;

fn full_ring() -> Arc<ShellHistory> {
    let history = Arc::new(ShellHistory::default());
    for i in 0..SHELL_HISTORY_CAP {
        if i % 4 == 0 {
            history.push(&format!(
                "cd /tmp/work-{i}\nmake -j8 target-{i}\n./run --case {i}"
            ));
        } else {
            history.push(&format!("cargo test -p crate-{i} -- --nocapture"));
        }
    }
    history
}

fn context(buffer: &Buffer) -> PickerContext<'_> {
    PickerContext {
        active_buffer: ActiveBufferSnapshot {
            buffer_id: 0,
            path: None,
            language: None,
            cursor: Position::ZERO,
            selection: None,
            buffer,
            syntax_symbols: Vec::new(),
            syntax_highlights: Vec::new(),
        },
        workspace_root: PathBuf::from("/"),
        recent_files: &[],
        position_history: Vec::new(),
        buffers: Vec::new(),
        marks: Vec::new(),
        registers: Vec::new(),
        yank_ring: Vec::new(),
        active_modes: Vec::new(),
        command_history: Vec::new(),
        search_history: Vec::new(),
        filter_history: Vec::new(),
        pane_buffer_history: Vec::new(),
    }
}

fn bench(c: &mut Criterion) {
    let source = ShellHistorySource::new(full_ring());
    let buffer = Buffer::from_text("");
    let ctx = context(&buffer);
    c.bench_function("shell_history_picker_init_full_ring", |b| {
        b.iter(|| black_box(source.init(&ctx, &[]).unwrap()))
    });
}

criterion_group!(benches, bench);
criterion_main!(benches);
