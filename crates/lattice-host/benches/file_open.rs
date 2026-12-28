#![allow(clippy::unwrap_used, clippy::panic)]
//! What opening a file costs the editor actor, now that the read is not its.
//!
//! Three numbers per size:
//!
//! - `read`: `Document::open_or_new` alone, the read and the rope build.
//!   That is the work an open no longer does on the actor.
//! - `show_loading`: an open whose read has not landed, up to the loading
//!   buffer being shown. What the actor pays on the keystroke of a slow
//!   open.
//! - `fill`: the tick that moves a landed read into its loading buffer. What
//!   the actor pays when the read lands: the move, the fingerprint, and the
//!   syntax (a parse up to the synchronous-parse cap, a background one past
//!   it).
//!
//! The files are plain text, so `fill` holds no parse; a source file under
//! the cap adds the parse an open has always done. See
//! `docs/dev/architecture/async-open.md` §6.
//!
//! Run: `cargo bench -p lattice-host --bench file_open`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use criterion::{BatchSize, BenchmarkId, Criterion, black_box, criterion_group, criterion_main};

use lattice_core::Document as CoreDocument;
use lattice_host::editor::Editor;

const SIZES: [(&str, usize); 2] = [("1MiB", 1 << 20), ("8MiB", 8 << 20)];

/// A text file of about `bytes`, in 80-column lines.
fn file(dir: &Path, bytes: usize) -> PathBuf {
    let path = dir.join(format!("f{bytes}.txt"));
    let line = format!("{}\n", "x".repeat(79));
    std::fs::write(&path, line.repeat(bytes / line.len())).unwrap();
    path
}

fn editor(grace: Duration) -> Editor {
    let mut e = Editor::boot(CoreDocument::from_text(""));
    e.set_open_grace(grace);
    e
}

fn bench(c: &mut Criterion) {
    let dir = tempfile::tempdir().unwrap();
    let mut group = c.benchmark_group("file_open");
    group.sample_size(10);
    for (name, bytes) in SIZES {
        let path = file(dir.path(), bytes);

        group.bench_with_input(BenchmarkId::new("read", name), &path, |b, path| {
            b.iter(|| black_box(CoreDocument::open_or_new(path).unwrap()));
        });

        group.bench_with_input(BenchmarkId::new("show_loading", name), &path, |b, path| {
            b.iter_batched(
                || editor(Duration::ZERO),
                |mut e| {
                    black_box(e.do_edit(Some(path.clone()), false));
                    e
                },
                BatchSize::PerIteration,
            );
        });

        group.bench_with_input(BenchmarkId::new("fill", name), &path, |b, path| {
            b.iter_batched(
                || {
                    let mut e = editor(Duration::ZERO);
                    e.do_edit(Some(path.clone()), false);
                    let id = e.active_pane_buffer_id();
                    assert!(e.is_loading(id), "the open took the slow path");
                    // Untimed: long enough for the read to land.
                    std::thread::sleep(Duration::from_millis(400));
                    (e, id)
                },
                |(mut e, id)| {
                    black_box(e.drain_file_loads());
                    assert!(!e.is_loading(id), "the read had landed");
                    e
                },
                BatchSize::PerIteration,
            );
        });
    }
    group.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
