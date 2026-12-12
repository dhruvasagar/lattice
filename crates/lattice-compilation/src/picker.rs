//! `shell-history`: a picker over every command run through the shell,
//! newest first, opened by `q!` and `:history shell`.
//!
//! `<CR>` puts `!<command>` on the `:` line to edit and does not run it, as
//! `q:` and `q/` do: a shell command is the last thing to run on a mis-key.
//! A script of several lines (what `g!` over a paragraph runs) is listed by
//! its first line with the count of the rest beside it, and loads whole.

use std::sync::Arc;

use lattice_picker::{
    PickerAcceptOutcome, PickerContext, PickerInitResult, PickerSourceGenerator, PickerSourceSpec,
    RoutingPayload, SourceResult,
};

use crate::ShellHistoryHandle;

/// The source's id: what `:history shell` and `q!` open.
pub const SHELL_HISTORY_SOURCE: &str = "shell-history";

/// The picker over the shell history.
pub struct ShellHistorySource {
    spec: PickerSourceSpec,
    history: ShellHistoryHandle,
}

impl ShellHistorySource {
    /// A source listing `history` when it opens.
    pub fn new(history: ShellHistoryHandle) -> Self {
        Self {
            spec: PickerSourceSpec::no_args(
                SHELL_HISTORY_SOURCE,
                "Every command run through the shell (`:!`, `g!`), newest first. `<CR>` \
                 puts it on the `:` line to edit; it does not run it.",
            )
            .with_history("shell"),
            history,
        }
    }
}

/// Register the shell-history picker over `history`.
pub fn register(picker_registry: &mut lattice_picker::PickerRegistry, history: ShellHistoryHandle) {
    picker_registry.register_generator(Arc::new(ShellHistorySource::new(history)));
}

impl PickerSourceGenerator for ShellHistorySource {
    fn spec(&self) -> &PickerSourceSpec {
        &self.spec
    }

    fn init(&self, _ctx: &PickerContext<'_>, _args: &[String]) -> SourceResult<PickerInitResult> {
        let entries = self.history.entries();
        if entries.is_empty() {
            return Err("shell-history: no shell command run yet".into());
        }
        let rows = entries
            .into_iter()
            .rev()
            .map(|command| {
                let candidate = lattice_picker::picker_sources::history_row(&command);
                (
                    candidate,
                    RoutingPayload::LoadCommandLine {
                        text: format!("!{command}"),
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
            RoutingPayload::LoadCommandLine { text } => {
                Ok(PickerAcceptOutcome::LoadCommandLine { text: text.clone() })
            }
            other => Err(format!(
                "shell-history: unexpected routing payload {other:?}"
            )),
        }
    }
}
