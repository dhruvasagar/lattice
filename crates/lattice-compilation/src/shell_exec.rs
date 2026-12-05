//! `g!{motion}`: run the text a motion, text object or Visual selection
//! covers as a shell command, through the same run `:!cmd` starts.
//!
//! The text is one script: it goes to the shell whole, newlines included, so
//! a range of several lines runs as a terminal would run it pasted — one
//! shell, shared `cd` and variables, heredocs intact. Its output lands in
//! `*shell-command*`, with `<C-c>` to stop it and `gr` to run it again.
//!
//! `g!` and not `!`: vim's `!{motion}` is the filter operator, which
//! replaces lines with a command's output. Running text is a different job,
//! so it takes a key vim leaves free.
//!
//! The chord lives on `shell-exec-mode`, a universal minor mode, rather than in
//! the universal grammar: `g!` is this feature's, not vim's, so it is bound
//! in the mode's own keymap layer and goes when the mode does.

use std::sync::Arc;

use lattice_grammar::CommandError;
use lattice_grammar::app_effect::{AppEffect, RunTarget};
use lattice_grammar::effect::{EchoLevel, Effect};
use lattice_grammar::registry::{CommandRegistry, OperatorContext, OperatorId, OperatorSpec};
use lattice_mode::{
    ActivationPolicy, CapabilitySet, KeymapLayer, LifecycleFuture, Mode, ModeContext, ModeId,
    ModeKind, SubsystemBoot,
};

/// The operator's registered name.
pub const SHELL_EXECUTE_OPERATOR: &str = "operator:shell-execute";

/// The chord the operator is bound to. Its doubled form, `g!!`, runs the
/// cursor's line.
pub const SHELL_EXECUTE_CHORD: &str = "g!";

/// The minor mode that owns `g!`, on in every buffer.
pub struct ShellExecMode;

impl ShellExecMode {
    /// `"shell-exec-mode"`, the id [`Mode::id`] returns.
    pub fn mode_id() -> ModeId {
        ModeId::new("shell-exec-mode")
    }
}

impl Mode for ShellExecMode {
    type Guard = ();

    fn id(&self) -> ModeId {
        Self::mode_id()
    }

    fn kind(&self) -> ModeKind {
        ModeKind::Minor
    }

    /// Every buffer, synthetic ones included: text worth running turns up
    /// anywhere — a note, a README, a help page, a log. `Global` would stop
    /// at document buffers and leave `g!` dead in `:help`.
    fn activation_policy(&self) -> ActivationPolicy {
        ActivationPolicy::Universal
    }

    fn on_activate(&self, _ctx: ModeContext) -> LifecycleFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn required_capabilities(&self) -> CapabilitySet {
        CapabilitySet::empty()
    }
}

/// Register the operator and the mode, and bind `g!` in the mode's layer.
pub(crate) fn install(boot: &mut impl SubsystemBoot) {
    let op = register_shell_execute_operator(boot.commands_mut());
    if let Err(e) = boot.modes_mut().register(ShellExecMode) {
        tracing::error!(error = ?e, "shell-exec-mode did not register; g! is unbound");
        return;
    }
    boot.bind_operator(
        KeymapLayer::MinorMode(ShellExecMode::mode_id()),
        SHELL_EXECUTE_CHORD,
        op,
    );
}

/// Register `operator:shell-execute`.
pub fn register_shell_execute_operator(registry: &mut CommandRegistry) -> OperatorId {
    registry.register_operator(
        SHELL_EXECUTE_OPERATOR,
        "Run the text as a shell command, its output in *shell-command* (`g!{motion}`).",
        OperatorSpec {
            // It reads the text and changes nothing, so read-only buffers
            // (help, a log) run it too.
            mutates: false,
            // `.` repeats changes; running a command is not one.
            repeatable: false,
            // One script, never one per row: a block selection runs the
            // text from its start to its end, whole lines between, as `>`
            // and `gU` take a block.
            blockwise_per_row: false,
            post_motion_char: false,
            args_schema: vec![],
            apply: Arc::new(apply),
        },
    )
}

fn apply(ctx: &mut OperatorContext) -> Result<Effect, CommandError> {
    let text = ctx.document.buffer().slice(ctx.range)?;
    Ok(match script(&text, ctx.linewise) {
        Some(script) => Effect::AppAction(AppEffect::CompileRun {
            cmdline: Some(script),
            target: RunTarget::Shell,
        }),
        None => Effect::Echo {
            level: EchoLevel::Warn,
            text: "g!: nothing to run".to_string(),
        },
    })
}

/// The script `text` stands for: itself, less the line break a linewise
/// range ends on. `None` when there is nothing but whitespace to run.
fn script(text: &str, linewise: bool) -> Option<String> {
    let text = match linewise {
        true => text.strip_suffix('\n').unwrap_or(text),
        false => text,
    };
    (!text.trim().is_empty()).then(|| text.to_string())
}

#[cfg(test)]
mod tests {
    use super::script;

    #[test]
    fn a_linewise_range_drops_only_its_final_line_break() {
        assert_eq!(
            script("cd /tmp\nls\n", true).as_deref(),
            Some("cd /tmp\nls")
        );
        assert_eq!(script("ls\n\n", true).as_deref(), Some("ls\n"));
    }

    #[test]
    fn a_charwise_range_is_kept_as_it_is() {
        assert_eq!(script("echo hi\n", false).as_deref(), Some("echo hi\n"));
    }

    #[test]
    fn whitespace_runs_nothing() {
        assert_eq!(script(" \n\t\n", true), None);
        assert_eq!(script("", false), None);
    }
}
