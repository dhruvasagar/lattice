//! `:history jumps`: the jump list as a picker, newest first. Registered as
//! `jumps-history`, declaring the `jumps` kind, so `:history jumps` opens it
//! and `:history <Tab>` offers it.
//!
//! The rows are the ring every source sees in its context
//! (`PickerContext::position_history`, built from this mode's
//! [`JumpListHandle`](super::JumpListHandle) when a picker opens): jumps and
//! marks alike, each tagged with what pushed it.

use std::sync::Arc;

use lattice_completion::{AcceptAction, Annotation, CandidateKind, RawCandidate};
use lattice_picker::picker_sources::location_annotation;
use lattice_picker::{
    PickerAcceptOutcome, PickerContext, PickerInitResult, PickerSourceGenerator, PickerSourceSpec,
    PositionSource, RoutingPayload, SourceResult,
};

/// The picker's id: `:history jumps` opens `jumps-history`.
pub const PICKER_SOURCE: &str = "jumps-history";

/// The picker over the jump list.
pub struct JumpsHistorySource {
    spec: PickerSourceSpec,
}

impl JumpsHistorySource {
    /// The `jumps` history.
    pub fn new() -> Self {
        Self {
            spec: PickerSourceSpec::no_args(
                PICKER_SOURCE,
                "Where the cursor was before each jump, and the marks set, newest first \
                 (`<C-o>` / `<C-i>` walk it). `<CR>` jumps there.",
            )
            .with_history("jumps"),
        }
    }
}

impl Default for JumpsHistorySource {
    fn default() -> Self {
        Self::new()
    }
}

/// What pushed an entry, as its row shows it.
fn source_tag(source: PositionSource) -> String {
    match source {
        PositionSource::AutoJump => "auto".to_string(),
        PositionSource::ExplicitMark => "mark".to_string(),
        PositionSource::PluginPush => "plugin".to_string(),
        PositionSource::NamedMark(c) => format!("'{c}"),
    }
}

impl PickerSourceGenerator for JumpsHistorySource {
    fn spec(&self) -> &PickerSourceSpec {
        &self.spec
    }

    fn init(&self, ctx: &PickerContext<'_>, _args: &[String]) -> SourceResult<PickerInitResult> {
        if ctx.position_history.is_empty() {
            return Err("jumps-history: no jumps yet".into());
        }
        // The ring is stored oldest first; every history lists newest first.
        let pairs = ctx
            .position_history
            .iter()
            .rev()
            .map(|entry| {
                // A buffer closed since the jump keeps its row, labelled by id.
                let label = ctx
                    .buffers
                    .iter()
                    .find(|b| b.id == entry.buffer_id)
                    .map(|b| {
                        b.path
                            .as_ref()
                            .map(|p| p.display().to_string())
                            .unwrap_or_else(|| b.title.clone())
                    })
                    .unwrap_or_else(|| format!("#{}", entry.buffer_id));
                let mut candidate = RawCandidate::plain(label, CandidateKind::Plain);
                candidate.annotations = vec![
                    Annotation::Source(source_tag(entry.source).into()),
                    location_annotation(None, entry.line + 1, Some(entry.col + 1)),
                ];
                candidate.accept_action = Some(Box::new(AcceptAction::JumpInBuffer {
                    buffer_id: lattice_core::BufferId(entry.buffer_id),
                    line: entry.line,
                    col: entry.col,
                }));
                (
                    candidate,
                    RoutingPayload::JumpInBuffer {
                        buffer_id: entry.buffer_id,
                        line: entry.line,
                        col: entry.col,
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
                "jumps-history: unexpected routing payload {other:?}"
            )),
        }
    }
}

/// Register the `jumps-history` picker.
pub fn register(picker_registry: &mut lattice_picker::PickerRegistry) {
    picker_registry.register_generator(Arc::new(JumpsHistorySource::new()));
}
