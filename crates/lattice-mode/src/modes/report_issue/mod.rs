//! `report-issue-mode` — `:report-issue` opens a draft, and writing it files
//! a GitHub issue on lattice's repository.
//!
//! The draft is `*report-issue*`, a markdown buffer this mode rides beside:
//! a guidance comment, the text `:report-issue` was given, and the
//! `:version` page, so a report arrives with the build it was written on. It
//! is a compose form, so `:w`, `:wq`, `C-c C-c`, `C-c C-k`, `:q` and `:q!`
//! are `form-mode`'s; this mode owns the commands, the draft's production
//! and the submit body.
//!
//! Filing opens GitHub's new-issue page in the browser, pre-filled from the
//! URL ([`browser`]); a report too long for the URL goes on the clipboard.
//! Lattice cannot know whether the page was submitted, so the draft stays
//! open until the user closes it. Nothing touches the disk, and lattice
//! never holds a GitHub credential.
//!
//! Design: `docs/dev/architecture/report-issue.md`.

pub mod browser;
pub mod draft;

use std::sync::Arc;

use lattice_grammar::registry::ActionSpec;
use lattice_grammar::{
    Args, EchoLevel, Effect, ExCommandSpec, FormOutcome, LatencyClass, Register, SurfaceForm,
    YankKind,
};

use crate::modes::version::version_page;
use crate::{
    ActionContext, ActionHandler, ActionHandlerContribution, BufferStoreHandle, CapabilitySet,
    FormSpec, LifecycleFuture, Mode, ModeContext, ModeId, ModeKind, SubsystemBoot,
};

/// The draft's buffer.
pub const DRAFT_NAME: &str = "*report-issue*";

/// The major the draft opens under. Named rather than imported: the
/// markdown mode lives in `lattice-syntax`, which this crate does not
/// depend on.
const MARKDOWN_MODE_ID: &str = "markdown-mode";

/// `:report-issue [text]`: open the draft, or show the one already open.
pub const OPEN_ACTION: &str = "action:report-issue-open";

/// The draft's submit: `:w` and `C-c C-c`.
pub const SUBMIT_ACTION: &str = "action:report-issue-submit";

/// `:report-issue-in-browser`: file the draft through the browser.
pub const BROWSER_ACTION: &str = "action:report-issue-browser";

/// Minor mode for the `*report-issue*` draft.
pub struct ReportIssueMode;

impl ReportIssueMode {
    /// `"report-issue-mode"`.
    pub fn mode_id() -> ModeId {
        ModeId::new("report-issue-mode")
    }
}

impl Mode for ReportIssueMode {
    type Guard = ();

    fn id(&self) -> ModeId {
        Self::mode_id()
    }

    fn kind(&self) -> ModeKind {
        ModeKind::Minor
    }

    fn required_capabilities(&self) -> CapabilitySet {
        CapabilitySet::empty()
    }

    /// A compose form with no discard body: discarding a draft is closing
    /// it, since nothing was written anywhere.
    fn form(&self) -> Option<FormSpec> {
        Some(FormSpec::compose(SUBMIT_ACTION))
    }

    fn action_handlers(&self) -> Vec<ActionHandlerContribution> {
        vec![
            ActionHandlerContribution {
                action_name: OPEN_ACTION,
                handler: open_handler(),
            },
            ActionHandlerContribution {
                action_name: SUBMIT_ACTION,
                handler: file_handler(),
            },
            ActionHandlerContribution {
                action_name: BROWSER_ACTION,
                handler: file_handler(),
            },
        ]
    }

    fn on_activate(&self, _ctx: ModeContext) -> LifecycleFuture<'_, Self::Guard> {
        Box::pin(async { Ok(()) })
    }
}

/// `:report-issue [text]`. One draft at a time: a second call shows the
/// draft already open without seeding it again, and says so when it was
/// given text that therefore was not added.
fn open_handler() -> ActionHandler {
    Arc::new(|ctx: &ActionContext<'_>| {
        let text = match &ctx.args {
            Args::String(text) => text.trim().to_string(),
            _ => String::new(),
        };
        let open = |content: Option<String>, line: Option<u32>| Effect::OpenSyntheticBuffer {
            name: DRAFT_NAME.to_string(),
            mode_id: MARKDOWN_MODE_ID.to_string(),
            content,
            cursor: line.map(|line| lattice_protocol::position::Position::new(line, 0)),
            activate_minor: Some(ReportIssueMode::mode_id().as_str().to_string()),
        };
        let already_open = ctx
            .services
            .get::<BufferStoreHandle>()
            .and_then(|store| store.find_by_name(DRAFT_NAME))
            .is_some();
        if already_open {
            let mut parts = vec![open(None, None)];
            if !text.is_empty() {
                parts.push(Effect::Echo {
                    level: EchoLevel::Warn,
                    text: "report-issue: a draft is already open; your text was not added to it"
                        .to_string(),
                });
            }
            return Some(Effect::Many(parts));
        }
        let (content, line) = draft::seed(&text, &version_page());
        Some(open(Some(content), Some(line)))
    })
}

/// `:w` in the draft, and `:report-issue-in-browser`: read the draft and
/// file it through the browser. Refused, with the draft kept, when there is
/// nothing to file or when run outside the draft.
fn file_handler() -> ActionHandler {
    Arc::new(|ctx: &ActionContext<'_>| {
        let Some(store) = ctx.services.get::<BufferStoreHandle>() else {
            return Some(refused(
                "report-issue: cannot read the draft (no buffer store)",
            ));
        };
        let me = lattice_core::BufferId(ctx.buffer_id.0 as u32);
        if store.name_for(me).as_deref() != Some(DRAFT_NAME) {
            return Some(refused(
                "report-issue: run this in the *report-issue* draft (:report-issue opens it)",
            ));
        }
        let Some(handle) = store.handle_for(me) else {
            return Some(refused("report-issue: cannot read the draft"));
        };
        let text = handle.snapshot().buffer.as_string();
        Some(match draft::parse_draft(&text) {
            Ok(draft) => file_in_browser(&draft),
            Err(e) => refused(&e.to_string()),
        })
    })
}

/// Open the pre-filled page, with the body on the clipboard when it does not
/// fit, and keep the draft: whether the page was submitted is the browser's
/// to know. The page opens after the echo, so a handler that cannot start
/// has the last word on the echo line.
pub fn file_in_browser(draft: &draft::Draft) -> Effect {
    let filing = browser::browser_filing(browser::repository(), draft);
    let mut parts = Vec::new();
    let said = match filing.clipboard {
        Some(body) => {
            parts.push(Effect::Yank {
                register: Register::System,
                content: body,
                kind: YankKind::Charwise,
                explicit_yank: true,
            });
            "report-issue: the report is on the clipboard (too long to pre-fill); paste it \
             into the page that opened, then :q! closes this draft"
        }
        None => {
            "report-issue: opened the new issue in your browser; once it is posted, :q! \
             closes this draft"
        }
    };
    parts.push(Effect::Echo {
        level: EchoLevel::Info,
        text: said.to_string(),
    });
    parts.push(Effect::OpenExternalUri { uri: filing.url });
    parts.push(Effect::Form(FormOutcome::Kept));
    Effect::Many(parts)
}

/// A refusal: said, and the draft kept with its text.
fn refused(text: &str) -> Effect {
    Effect::Many(vec![
        Effect::Echo {
            level: EchoLevel::Error,
            text: text.to_string(),
        },
        Effect::Form(FormOutcome::Kept),
    ])
}

/// Register `report-issue-mode`, its actions and the two ex-commands.
pub fn install(boot: &mut impl SubsystemBoot) {
    boot.modes_mut()
        .register(ReportIssueMode)
        .expect("report-issue-mode registers without conflict");
    // Dead bodies: the mode's handlers do the work; these make the names
    // resolve for the form declaration and `InvokeCommand`.
    for (name, doc) in [
        (OPEN_ACTION, "report-issue: open the draft (mode-owned)."),
        (SUBMIT_ACTION, "report-issue: file the draft (mode-owned)."),
        (
            BROWSER_ACTION,
            "report-issue: file the draft through the browser (mode-owned).",
        ),
    ] {
        boot.commands_mut().register_action(
            name,
            doc,
            ActionSpec {
                apply: Arc::new(|_| Ok(Effect::None)),
                args_schema: vec![],
            },
        );
    }
    // Ex-commands get no services, so both hand over to the mode's actions,
    // which can read the buffer store.
    boot.commands_mut().register_ex_command(
        "report-issue",
        "Open `*report-issue*`, a draft GitHub issue for lattice with the `:version` page \
         attached (`:report-issue [text]` starts it with `text`). `:w` files it; `:q!` \
         discards it.",
        ExCommandSpec {
            latency_class: LatencyClass::Reflex,
            accepts_bang: false,
            accepts_range: false,
            parse_args: Arc::new(|line: &str, _bang: bool| {
                Ok(match line.trim() {
                    "" => Args::None,
                    text => Args::String(text.to_string()),
                })
            }),
            apply: Arc::new(|ctx| {
                Ok(Effect::InvokeCommand {
                    id: OPEN_ACTION.to_string(),
                    args: ctx.args.clone(),
                })
            }),
            args_schema: Vec::new(),
            surface_form: SurfaceForm::Keyword,
        },
    );
    boot.commands_mut().register_ex_command(
        "report-issue-in-browser",
        "File the `*report-issue*` draft through GitHub's new-issue page in the browser.",
        ExCommandSpec {
            latency_class: LatencyClass::Reflex,
            accepts_bang: false,
            accepts_range: false,
            parse_args: Arc::new(|_line: &str, _bang: bool| Ok(Args::None)),
            apply: Arc::new(|_ctx| {
                Ok(Effect::InvokeCommand {
                    id: BROWSER_ACTION.to_string(),
                    args: Args::None,
                })
            }),
            args_schema: Vec::new(),
            surface_form: SurfaceForm::Keyword,
        },
    );
}

#[cfg(test)]
mod tests {
    #![allow(clippy::panic)]

    use super::*;

    #[test]
    fn the_draft_is_a_compose_form_with_no_discard_body() {
        let spec = ReportIssueMode.form().expect("a form");
        assert_eq!(spec.kind, crate::FormKind::Compose);
        assert_eq!(spec.submit, SUBMIT_ACTION);
        assert_eq!(spec.discard, None);
    }

    #[test]
    fn filing_opens_the_page_says_so_and_keeps_the_draft() {
        let draft = draft::Draft {
            title: "Crash".into(),
            body: "Steps".into(),
        };
        let Effect::Many(parts) = file_in_browser(&draft) else {
            panic!("a batch");
        };
        assert!(matches!(
            &parts[0],
            Effect::Echo {
                level: EchoLevel::Info,
                ..
            }
        ));
        assert!(matches!(
            &parts[1],
            Effect::OpenExternalUri { uri } if uri.contains("/issues/new?title=Crash&body=Steps")
        ));
        assert!(matches!(
            parts.last(),
            Some(Effect::Form(FormOutcome::Kept))
        ));
        assert!(!parts.iter().any(|p| matches!(p, Effect::Yank { .. })));
    }
}
