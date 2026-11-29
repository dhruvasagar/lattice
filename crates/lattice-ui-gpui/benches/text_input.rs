//! What deciding where a key goes, and turning its text into chords, costs
//! per typed key.
//!
//! In the window, every character typed into a buffer, the `:` line, a
//! search, a prompt or a picker takes this path, on the UI thread, before
//! the editor sees it. It must stay far below the cost of dispatching the
//! key itself.
//!
//! - `route_*`: [`route_key`] alone, for a plain letter, a key GPUI gives a
//!   long name (`ssharp`), and a special key.
//! - `type_one`: a plain letter routed, then turned into its chord.
//!
//! Run:
//!
//!   cargo bench -p lattice-ui-gpui --bench text_input

use criterion::{Criterion, black_box, criterion_group, criterion_main};

use lattice_ui_gpui::text_input::{Composer, InputState, KeyRoute, chords_for_text, route_key};

const INSERT: InputState = InputState {
    text_entry: true,
    terminal: false,
    capture: false,
    composer: Composer::Xkb,
};

fn route(key: &str, text: Option<&str>) -> KeyRoute {
    route_key(
        black_box(INSERT),
        black_box(key),
        black_box(text),
        false,
        false,
        false,
        || false,
    )
}

fn bench_text_input(c: &mut Criterion) {
    let mut group = c.benchmark_group("text_input");
    group.bench_function("route_letter", |b| b.iter(|| route("a", Some("a"))));
    group.bench_function("route_named_letter", |b| {
        b.iter(|| route("ssharp", Some("ß")))
    });
    group.bench_function("route_special", |b| b.iter(|| route("backspace", None)));
    group.bench_function("type_one", |b| {
        b.iter(|| {
            let text = "a";
            match route("a", Some(text)) {
                KeyRoute::Platform => chords_for_text(black_box(text)),
                KeyRoute::Dispatch => Vec::new(),
            }
        })
    });
    group.finish();
}

criterion_group!(benches, bench_text_input);
criterion_main!(benches);
