//! `shell-history`: a picker over every command run through the shell,
//! newest first, opened by `q!` and `:history shell`.
//!
//! `<CR>` puts `!<command>` on the `:` line to edit and does not run it, as
//! `q:` and `q/` do: a shell command is the last thing to run on a mis-key.
//! A script of several lines (what `g!` over a paragraph runs) is listed by
//! its first line with the count of the rest beside it, and loads whole.

use std::sync::Arc;

use lattice_completion::{Annotation, CandidateKind, RawCandidate};
use lattice_picker::{
    PickerAcceptOutcome, PickerContext, PickerInitResult, PickerSourceGenerator, PickerSourceSpec,
    RoutingPayload, SourceResult,
};

use crate::ShellHistoryHandle;

/// The source's id: what `:picker`, `:history shell` and `q!` open.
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
            ),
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
                let candidate = row(&command);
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

/// The row for `command`: its first line, and for a script how many lines
/// follow.
fn row(command: &str) -> RawCandidate {
    let mut lines = command.lines();
    let first = lines.next().unwrap_or("");
    let more = lines.count();
    let mut candidate = RawCandidate::plain(first.to_string(), CandidateKind::Plain);
    if more > 0 {
        let noun = if more == 1 { "line" } else { "lines" };
        candidate.annotations = vec![Annotation::Kind(format!("+{more} {noun}").into())];
    }
    candidate
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_is_listed_by_its_first_line_and_count() {
        let candidate = row("cd /tmp\nls\nmake");
        assert_eq!(candidate.text, "cd /tmp");
        assert_eq!(
            candidate.annotations,
            vec![Annotation::Kind("+2 lines".into())]
        );
    }

    #[test]
    fn a_one_line_command_has_no_count() {
        let candidate = row("ls -la");
        assert_eq!(candidate.text, "ls -la");
        assert!(candidate.annotations.is_empty());
    }
}
