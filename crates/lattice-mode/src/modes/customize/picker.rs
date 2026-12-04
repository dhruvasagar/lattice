//! `:customize` with no name: a picker over every view, each row's kind,
//! option count and doc as marginalia. Accepting a row runs the same action
//! `:customize <name>` does, so the two cannot open different things.

use std::sync::Arc;

use lattice_completion::{Annotation, CandidateKind, RawCandidate};
use lattice_config::ConfigRegistry;
use lattice_grammar::args::Args;
use lattice_picker::{
    PickerAcceptOutcome, PickerContext, PickerInitResult, PickerSourceGenerator, PickerSourceSpec,
    RoutingPayload, SourceResult,
};

use super::view::{self, ViewKind};
use super::{OPEN_ACTION, PICKER_SOURCE};
use crate::registry::ModeRegistryHandle;

/// The picker over customize views.
pub struct CustomizeViewsSource {
    spec: PickerSourceSpec,
    config: Arc<ConfigRegistry>,
    modes: ModeRegistryHandle,
}

impl CustomizeViewsSource {
    /// A source reading views from these registries when it opens.
    pub fn new(config: Arc<ConfigRegistry>, modes: ModeRegistryHandle) -> Self {
        Self {
            spec: PickerSourceSpec::no_args(
                PICKER_SOURCE,
                "Every group of options and every mode that sets options. `<CR>` \
                 opens its view (`:customize <name>`).",
            ),
            config,
            modes,
        }
    }
}

impl PickerSourceGenerator for CustomizeViewsSource {
    fn spec(&self) -> &PickerSourceSpec {
        &self.spec
    }

    fn init(&self, _ctx: &PickerContext<'_>, _args: &[String]) -> SourceResult<PickerInitResult> {
        let rows = view::entries(&self.config, &self.modes.load())
            .into_iter()
            .map(|entry| {
                let kind = match entry.kind {
                    ViewKind::Group => "group",
                    ViewKind::Mode => "mode",
                };
                let mut candidate = RawCandidate::plain(entry.name.clone(), CandidateKind::Plain);
                candidate.annotations = vec![
                    Annotation::Kind(format!("{kind} · {}", entry.count).into()),
                    Annotation::DocSnippet(entry.doc.into()),
                ];
                (
                    candidate,
                    RoutingPayload::InvokeCommand {
                        id: OPEN_ACTION.to_string(),
                        args: Args::String(entry.name),
                    },
                )
            })
            .collect();
        Ok(PickerInitResult::Inline(rows))
    }

    fn accept(
        &self,
        _ctx: &PickerContext<'_>,
        routing: &RoutingPayload,
    ) -> SourceResult<PickerAcceptOutcome> {
        match routing {
            RoutingPayload::InvokeCommand { id, args } => Ok(PickerAcceptOutcome::InvokeCommand {
                id: id.clone(),
                args: args.clone(),
            }),
            other => Err(format!("customize: unexpected routing payload {other:?}")),
        }
    }
}

/// Register the picker over views.
pub fn register(
    picker_registry: &mut lattice_picker::PickerRegistry,
    config: Arc<ConfigRegistry>,
    modes: ModeRegistryHandle,
) {
    picker_registry.register_generator(Arc::new(CustomizeViewsSource::new(config, modes)));
}
