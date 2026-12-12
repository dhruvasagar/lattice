//! `:history edits`: every file buffer's change list in one picker, newest
//! first. Registered as `edits-history`, declaring the `edits` kind, so
//! `:history edits` opens it and `:history <Tab>` offers it with no list kept
//! anywhere else.
//!
//! Buffers with no file are left out: what changes `*messages*` or a
//! generated view is a subsystem, not the user. The rows are read from the
//! documents' published snapshots when the picker opens.

use std::sync::Arc;

use lattice_completion::{AcceptAction, Annotation, CandidateKind, RawCandidate};
use lattice_picker::picker_sources::location_annotation;
use lattice_picker::{
    PickerAcceptOutcome, PickerContext, PickerInitResult, PickerSourceGenerator, PickerSourceSpec,
    RoutingPayload, SourceResult,
};

use crate::buffer_store::BufferStoreHandle;

/// The picker's id: `:history edits` opens `edits-history`.
pub const PICKER_SOURCE: &str = "edits-history";

/// One change, from whichever buffer.
struct Row {
    seq: u64,
    buffer_id: u32,
    label: String,
    line: u32,
    col: u32,
    text: String,
}

/// The picker over every file buffer's changes.
pub struct EditsHistorySource {
    spec: PickerSourceSpec,
    store: BufferStoreHandle,
}

impl EditsHistorySource {
    /// A source reading each buffer's change list through `store`.
    pub fn new(store: BufferStoreHandle) -> Self {
        Self {
            spec: PickerSourceSpec::no_args(
                PICKER_SOURCE,
                "Every change made to an open file, newest first (`g;` / `g,` walk one \
                 buffer's). `<CR>` jumps there.",
            )
            .with_history("edits"),
            store,
        }
    }

    fn rows(&self, ctx: &PickerContext<'_>) -> Vec<Row> {
        let mut rows = Vec::new();
        for entry in &ctx.buffers {
            let Some(path) = entry.path.as_ref() else {
                continue;
            };
            let Some(handle) = self.store.handle_for(lattice_core::BufferId(entry.id)) else {
                continue;
            };
            let snapshot = handle.snapshot();
            let label = path.display().to_string();
            for change in snapshot.change_list.iter() {
                let text = snapshot
                    .buffer
                    .line(change.position.line)
                    .map(|l| l.trim().to_string())
                    .unwrap_or_default();
                rows.push(Row {
                    seq: change.seq,
                    buffer_id: entry.id,
                    label: label.clone(),
                    line: change.position.line,
                    col: change.position.byte,
                    text,
                });
            }
        }
        rows.sort_by(|a, b| b.seq.cmp(&a.seq));
        rows
    }
}

impl PickerSourceGenerator for EditsHistorySource {
    fn spec(&self) -> &PickerSourceSpec {
        &self.spec
    }

    fn init(&self, ctx: &PickerContext<'_>, _args: &[String]) -> SourceResult<PickerInitResult> {
        let rows = self.rows(ctx);
        if rows.is_empty() {
            return Err("edits-history: no changes to any open file yet".into());
        }
        let pairs = rows
            .into_iter()
            .map(|row| {
                let mut candidate = RawCandidate::plain(row.label, CandidateKind::Plain);
                candidate.annotations = vec![
                    location_annotation(None, row.line + 1, Some(row.col + 1)),
                    Annotation::DocSnippet(row.text.into()),
                ];
                candidate.accept_action = Some(Box::new(AcceptAction::JumpInBuffer {
                    buffer_id: lattice_core::BufferId(row.buffer_id),
                    line: row.line,
                    col: row.col,
                }));
                (
                    candidate,
                    RoutingPayload::JumpInBuffer {
                        buffer_id: row.buffer_id,
                        line: row.line,
                        col: row.col,
                    },
                )
            })
            .collect();
        Ok(PickerInitResult::Inline(pairs))
    }

    fn accept(
        &self,
        _ctx: &PickerContext<'_>,
        routing: &RoutingPayload,
    ) -> SourceResult<PickerAcceptOutcome> {
        match routing {
            RoutingPayload::JumpInBuffer {
                buffer_id,
                line,
                col,
            } => Ok(PickerAcceptOutcome::JumpInBuffer {
                buffer_id: *buffer_id,
                line: *line,
                col: *col,
            }),
            other => Err(format!(
                "edits-history: unexpected routing payload {other:?}"
            )),
        }
    }
}

/// Register the `edits-history` picker.
pub fn register(picker_registry: &mut lattice_picker::PickerRegistry, store: BufferStoreHandle) {
    picker_registry.register_generator(Arc::new(EditsHistorySource::new(store)));
}
