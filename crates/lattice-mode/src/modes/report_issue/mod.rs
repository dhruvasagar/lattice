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
//! Filing runs `gh issue create` on the runtime's blocking pool
//! ([`filer`]), and the outcome comes back on an inbound bus, so it reaches
//! the screen without a keypress; a filed issue closes the draft wherever it
//! is. Where `gh` certainly filed nothing (it is not installed, or not
//! signed in), GitHub's new-issue page opens in the browser instead,
//! pre-filled from the URL ([`browser`]). Where it may have filed (a
//! failure, a timeout) the draft is kept and nothing is retried, so a report
//! is never posted twice. Nothing touches the disk, and lattice never holds
//! a GitHub credential: `gh` and the browser use their own sign-ins.
//!
//! Design: `docs/dev/architecture/report-issue.md`.

pub mod browser;
pub mod draft;
pub mod filer;

use std::sync::Arc;

use tokio::runtime::Handle;

use lattice_grammar::registry::ActionSpec;
use lattice_grammar::{
    Args, EchoLevel, Effect, ExCommandSpec, FormOutcome, LatencyClass, Register, SurfaceForm,
    YankKind,
};

use crate::inbound::InboundBus;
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
pub struct ReportIssueMode {
    /// Where a filing's outcome comes back.
    landed: InboundBus<Landed>,
    /// The runtime whose blocking pool runs `gh`.
    runtime: Handle,
}

/// A filing that finished: the draft it came from and how it went.
pub struct Landed {
    /// The draft's buffer.
    pub buffer: lattice_core::BufferId,
    /// What was filed, for the browser fallback.
    pub draft: draft::Draft,
    /// How it went.
    pub outcome: filer::FileOutcome,
}

/// The draft's form: a compose form with no discard body, since discarding
/// a draft is closing it and nothing was written anywhere.
pub fn form_spec() -> FormSpec {
    FormSpec::compose(SUBMIT_ACTION)
}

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

    fn form(&self) -> Option<FormSpec> {
        Some(form_spec())
    }

    fn action_handlers(&self) -> Vec<ActionHandlerContribution> {
        vec![
            ActionHandlerContribution {
                action_name: OPEN_ACTION,
                handler: open_handler(),
            },
            ActionHandlerContribution {
                action_name: SUBMIT_ACTION,
                handler: submit_handler(self.landed.clone(), self.runtime.clone()),
            },
            ActionHandlerContribution {
                action_name: BROWSER_ACTION,
                handler: browser_handler(),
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

/// The draft `ctx` runs in, read and parsed: a snapshot, so text typed
/// after `:w` does not change what is sent. Err is the refusal to return
/// when there is nothing to file or `ctx` is not in the draft.
fn read_draft(ctx: &ActionContext<'_>) -> Result<(lattice_core::BufferId, draft::Draft), Effect> {
    let Some(store) = ctx.services.get::<BufferStoreHandle>() else {
        return Err(refused(
            "report-issue: cannot read the draft (no buffer store)",
        ));
    };
    let me = lattice_core::BufferId(ctx.buffer_id.0 as u32);
    if store.name_for(me).as_deref() != Some(DRAFT_NAME) {
        return Err(refused(
            "report-issue: run this in the *report-issue* draft (:report-issue opens it)",
        ));
    }
    let Some(handle) = store.handle_for(me) else {
        return Err(refused("report-issue: cannot read the draft"));
    };
    let text = handle.snapshot().buffer.as_string();
    draft::parse_draft(&text)
        .map(|draft| (me, draft))
        .map_err(|e| refused(&e.to_string()))
}

/// `:w` in the draft: file it through `gh`, off the actor. The form is
/// pending until the outcome lands; `form-mode` refuses a second submit
/// meanwhile, and a `:wq` waits for it.
fn submit_handler(landed: InboundBus<Landed>, runtime: Handle) -> ActionHandler {
    Arc::new(move |ctx: &ActionContext<'_>| {
        let (buffer, draft) = match read_draft(ctx) {
            Ok(read) => read,
            Err(refusal) => return Some(refusal),
        };
        let Some(slot) = ctx.services.get::<filer::IssueFilerHandle>() else {
            return Some(file_in_browser(&draft));
        };
        let filer = slot.current();
        let landed = landed.clone();
        runtime.spawn_blocking(move || {
            let outcome = filer::file_guarded(&*filer, browser::repository(), &draft);
            if landed
                .send(Landed {
                    buffer,
                    draft,
                    outcome,
                })
                .is_err()
            {
                tracing::debug!("report-issue: a filing landed after the editor stopped");
            }
        });
        Some(Effect::Many(vec![
            Effect::Echo {
                level: EchoLevel::Info,
                text: "report-issue: filing with gh…".to_string(),
            },
            Effect::Form(FormOutcome::Pending),
        ]))
    })
}

/// `:report-issue-in-browser`: file the draft through the browser, without
/// trying `gh`.
fn browser_handler() -> ActionHandler {
    Arc::new(|ctx: &ActionContext<'_>| {
        Some(match read_draft(ctx) {
            Ok((_, draft)) => file_in_browser(&draft),
            Err(refusal) => refusal,
        })
    })
}

/// What a filing's outcome does. Only outcomes where `gh` certainly filed
/// nothing fall back to the browser: after a failure or a timeout the issue
/// may exist already, and filing again would post it twice, so the draft is
/// kept for the user to decide. Nor does it fall back when the draft was
/// discarded while `gh` ran (`draft_open` false): the user has said they no
/// longer want it filed.
pub fn landed_effects(landed: Landed, draft_open: bool) -> Vec<Effect> {
    use filer::FileOutcome;
    let Landed {
        buffer,
        draft,
        outcome,
    } = landed;
    let settle = |outcome| Effect::FormSettled { buffer, outcome };
    let say = |level, text: String| Effect::Echo { level, text };
    let through_browser = |why: &str| {
        if !draft_open {
            return vec![say(
                EchoLevel::Info,
                format!("report-issue: {why}nothing was filed (the draft was discarded)"),
            )];
        }
        let mut parts = browser_parts(&draft, why);
        parts.push(settle(FormOutcome::Kept));
        parts
    };
    match outcome {
        FileOutcome::Filed { url } => vec![
            say(EchoLevel::Info, format!("report-issue: filed {url}")),
            settle(FormOutcome::Done),
        ],
        FileOutcome::NotInstalled => through_browser("gh is not installed, so "),
        FileOutcome::AuthRequired => {
            through_browser("gh is not signed in (`gh auth login` signs it in), so ")
        }
        FileOutcome::FiledWithoutUrl => vec![
            say(
                EchoLevel::Warn,
                "report-issue: gh finished without printing the issue's address; it may \
                 have been filed, so check before filing again"
                    .to_string(),
            ),
            settle(FormOutcome::Kept),
        ],
        FileOutcome::Failed { message } => vec![
            say(
                EchoLevel::Error,
                format!(
                    "report-issue: gh failed: {message}. It may have filed the issue \
                     anyway, so check before filing again (:w, or \
                     :report-issue-in-browser)"
                ),
            ),
            settle(FormOutcome::Kept),
        ],
        FileOutcome::TimedOut => vec![
            say(
                EchoLevel::Warn,
                format!(
                    "report-issue: gh did not finish within {} s and was stopped; the issue \
                     may have been filed, so check before filing again",
                    filer::GH_DEADLINE.as_secs()
                ),
            ),
            settle(FormOutcome::Kept),
        ],
    }
}

/// Open the pre-filled page, with the body on the clipboard when it does not
/// fit, and keep the draft: whether the page was submitted is the browser's
/// to know.
pub fn file_in_browser(draft: &draft::Draft) -> Effect {
    let mut parts = browser_parts(draft, "");
    parts.push(Effect::Form(FormOutcome::Kept));
    Effect::Many(parts)
}

/// The browser filing's effects, its echo opening with `why` (empty, or the
/// reason `gh` was not used, ending `so `). The page opens after the echo,
/// so a handler that cannot start has the last word on the echo line.
fn browser_parts(draft: &draft::Draft, why: &str) -> Vec<Effect> {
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
            "the report is on the clipboard (too long to pre-fill); paste it into the page \
             that opened, then :q! closes this draft"
        }
        None => "opened the new issue in your browser; once it is posted, :q! closes this draft",
    };
    parts.push(Effect::Echo {
        level: EchoLevel::Info,
        text: format!("report-issue: {why}{said}"),
    });
    parts.push(Effect::OpenExternalUri { uri: filing.url });
    parts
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

/// Register `report-issue-mode`, its actions, the two ex-commands, the
/// inbound bus filings land on, and the `gh` filer.
pub fn install(boot: &mut impl SubsystemBoot) {
    let store = boot.buffer_store().clone();
    let landed = boot.inbound(move |landed: Landed| {
        let open = store.name_for(landed.buffer).as_deref() == Some(DRAFT_NAME);
        landed_effects(landed, open)
    });
    let runtime = boot.runtime_handle().clone();
    boot.register_service::<filer::IssueFilerHandle>(Arc::new(filer::IssueFilerSlot::new(
        Arc::new(filer::GhFiler::default()),
    )));
    boot.modes_mut()
        .register(ReportIssueMode { landed, runtime })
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
        let spec = form_spec();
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

    fn landed(outcome: filer::FileOutcome) -> Vec<Effect> {
        landed_while(outcome, true)
    }

    fn landed_while(outcome: filer::FileOutcome, draft_open: bool) -> Vec<Effect> {
        landed_effects(
            Landed {
                buffer: lattice_core::BufferId(7),
                draft: draft::Draft {
                    title: "Crash".into(),
                    body: "Steps".into(),
                },
                outcome,
            },
            draft_open,
        )
    }

    #[test]
    fn a_draft_discarded_while_filing_does_not_open_the_browser() {
        for outcome in [
            filer::FileOutcome::NotInstalled,
            filer::FileOutcome::AuthRequired,
        ] {
            let parts = landed_while(outcome.clone(), false);
            assert!(!opens_browser(&parts), "{outcome:?}");
            assert!(echo(&parts).1.contains("the draft was discarded"));
        }
        let filed = landed_while(
            filer::FileOutcome::Filed {
                url: "https://github.com/o/r/issues/9".into(),
            },
            false,
        );
        assert!(
            echo(&filed).1.contains("issues/9"),
            "a filed issue is still said"
        );
    }

    fn settled(parts: &[Effect]) -> FormOutcome {
        match parts.last() {
            Some(Effect::FormSettled {
                buffer: lattice_core::BufferId(7),
                outcome,
            }) => *outcome,
            other => panic!("settles the draft last: {other:?}"),
        }
    }

    fn echo(parts: &[Effect]) -> (EchoLevel, String) {
        parts
            .iter()
            .find_map(|p| match p {
                Effect::Echo { level, text } => Some((*level, text.clone())),
                _ => None,
            })
            .expect("an echo")
    }

    fn opens_browser(parts: &[Effect]) -> bool {
        parts
            .iter()
            .any(|p| matches!(p, Effect::OpenExternalUri { .. }))
    }

    #[test]
    fn a_filed_issue_closes_the_draft_and_says_where() {
        let parts = landed(filer::FileOutcome::Filed {
            url: "https://github.com/o/r/issues/9".into(),
        });
        assert_eq!(settled(&parts), FormOutcome::Done);
        assert_eq!(
            echo(&parts),
            (
                EchoLevel::Info,
                "report-issue: filed https://github.com/o/r/issues/9".into()
            )
        );
        assert!(!opens_browser(&parts));
    }

    #[test]
    fn gh_missing_or_signed_out_falls_back_to_the_browser() {
        let missing = landed(filer::FileOutcome::NotInstalled);
        assert!(opens_browser(&missing));
        assert_eq!(settled(&missing), FormOutcome::Kept);
        assert!(echo(&missing).1.contains("gh is not installed, so opened"));

        let signed_out = landed(filer::FileOutcome::AuthRequired);
        assert!(opens_browser(&signed_out));
        assert_eq!(settled(&signed_out), FormOutcome::Kept);
        assert!(echo(&signed_out).1.contains("`gh auth login`"));
    }

    #[test]
    fn where_gh_may_have_filed_the_draft_is_kept_and_nothing_retried() {
        for (outcome, level, says) in [
            (
                filer::FileOutcome::FiledWithoutUrl,
                EchoLevel::Warn,
                "may have been filed",
            ),
            (filer::FileOutcome::TimedOut, EchoLevel::Warn, "within 60 s"),
            (
                filer::FileOutcome::Failed {
                    message: "HTTP 502".into(),
                },
                EchoLevel::Error,
                "gh failed: HTTP 502. It may have filed the issue anyway",
            ),
        ] {
            let parts = landed(outcome.clone());
            assert!(!opens_browser(&parts), "{outcome:?}");
            assert_eq!(settled(&parts), FormOutcome::Kept, "{outcome:?}");
            let (got_level, text) = echo(&parts);
            assert_eq!(got_level, level, "{outcome:?}");
            assert!(text.contains(says), "{outcome:?}: {text}");
        }
    }
}
