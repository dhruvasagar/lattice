//! `customize-mode`: a group of options as a buffer, `:customize <name>`.
//!
//! The view's text is `lattice.toml` (see [`view`]). The buffer's major is
//! `toml-mode`, because TOML is what it holds; `customize-mode` is the minor
//! that makes it a view: it owns `:customize`, the picker over views, the
//! refresh that re-reads the values, and (as later slices land) `:w`'s apply.
//! Design: `docs/dev/architecture/customize.md`.
//!
//! Both entry points funnel into one action, [`OPEN_ACTION`]: `:customize`
//! hands it its argument, and accepting a picker row hands it the row's name.
//! The action is the mode's, so its body reads the registries from the
//! services it is handed; an ex-command's own body cannot reach them.

pub mod picker;
pub mod view;

use std::sync::Arc;

use lattice_config::ConfigRegistry;
use lattice_grammar::args::{ArgDefault, ArgKind, ArgSpec, Args};
use lattice_grammar::command::LatencyClass;
use lattice_grammar::effect::{EchoLevel, Effect};
use lattice_grammar::registry::{ActionSpec, CommandRegistry, ExCommandSpec, SurfaceForm};
use lattice_protocol::edit::Edit;
use lattice_protocol::position::{Position, Range};

use crate::registry::ModeRegistryHandle;
use crate::subsystem_boot::SubsystemBoot;
use crate::{
    ActionContext, ActionHandlerContribution, ActivationPolicy, BufferStoreHandle, CapabilitySet,
    LifecycleFuture, Mode, ModeContext, ModeId, ModeKind,
};

/// Open a view by name, or the picker over views with no name.
pub const OPEN_ACTION: &str = "action:customize-open";

/// Read the view's values again (`gr`, and every re-open).
pub const REFRESH_ACTION: &str = "action:customize-refresh";

/// The id of the picker over views.
pub const PICKER_SOURCE: &str = "customize";

/// The completion generator for `:customize <name>`.
pub const NAME_GENERATOR: &str = "gen:customize";

/// The view's major: its text is TOML.
const TOML_MODE: &str = "toml-mode";

/// `customize-mode`. A minor on a `toml-mode` buffer.
pub struct CustomizeMode;

impl CustomizeMode {
    /// `"customize-mode"`.
    pub fn mode_id() -> ModeId {
        ModeId::new("customize-mode")
    }
}

impl Mode for CustomizeMode {
    type Guard = ();

    fn id(&self) -> ModeId {
        Self::mode_id()
    }

    fn kind(&self) -> ModeKind {
        ModeKind::Minor
    }

    fn activation_policy(&self) -> ActivationPolicy {
        ActivationPolicy::Manual
    }

    fn required_capabilities(&self) -> CapabilitySet {
        CapabilitySet::empty()
    }

    /// Not editable until `:w` applies what is typed here: an edit that
    /// nothing would apply is worse than none. Both declarations, because
    /// `ReadOnly` stops typing and `read-only-mode` stops operators.
    fn options(&self) -> lattice_config::OptionOverrideSet {
        lattice_config::overrides! {
            lattice_config::ReadOnly = true,
            lattice_config::NoFile = true,
        }
    }

    fn implies(&self) -> &[ModeId] {
        static IMPLIED: std::sync::OnceLock<Vec<ModeId>> = std::sync::OnceLock::new();
        IMPLIED.get_or_init(|| vec![crate::modes::ReadOnlyMode::mode_id()])
    }

    /// `gr` reads the values again.
    fn refresh_action(&self) -> Option<&'static str> {
        Some(REFRESH_ACTION)
    }

    /// A view shows what the options hold, so opening it again shows what
    /// they hold now rather than what they held when it was first opened.
    fn refresh_on_open(&self) -> bool {
        true
    }

    fn action_handlers(&self) -> Vec<ActionHandlerContribution> {
        vec![
            ActionHandlerContribution {
                action_name: OPEN_ACTION,
                handler: Arc::new(|ctx| Some(open(ctx))),
            },
            ActionHandlerContribution {
                action_name: REFRESH_ACTION,
                handler: Arc::new(refresh),
            },
        ]
    }

    fn on_activate(&self, _ctx: ModeContext) -> LifecycleFuture<'_, Self::Guard> {
        Box::pin(async { Ok(()) })
    }
}

fn error(text: String) -> Effect {
    Effect::Echo {
        level: EchoLevel::Error,
        text,
    }
}

/// The two registries a view is read from.
fn registries(ctx: &ActionContext<'_>) -> Option<(Arc<ConfigRegistry>, ModeRegistryHandle)> {
    let config = ctx.services.get::<Arc<ConfigRegistry>>()?;
    let modes = ctx.services.get::<ModeRegistryHandle>()?;
    Some((Arc::clone(&config), Arc::clone(&modes)))
}

/// [`OPEN_ACTION`]'s body.
fn open(ctx: &ActionContext<'_>) -> Effect {
    let name = match &ctx.args {
        Args::None => {
            return Effect::OpenPicker {
                source: PICKER_SOURCE.to_string(),
                args: Vec::new(),
                root: None,
                fill_action: None,
                query: None,
            };
        }
        Args::String(name) if !name.trim().is_empty() => name.trim().to_string(),
        other => {
            return error(format!(
                "customize: expected a group or mode name, got {other:?}"
            ));
        }
    };
    let Some((config, modes)) = registries(ctx) else {
        return error("customize: the option registry is not available".to_string());
    };
    let view = match view::resolve(&name, &config, &modes.load()) {
        Ok(view) => view,
        Err(e) => return error(e),
    };
    let text = view::render(&view, &config);
    let buffer = view::buffer_name(&name);
    // A new view starts on the first value. A view opened again keeps its
    // cursor, and is re-rendered by the refresh `refresh_on_open` runs, since
    // the seed below fills a new buffer only.
    let open = ctx
        .services
        .get::<BufferStoreHandle>()
        .is_some_and(|store| store.find_by_name(&buffer).is_some());
    let cursor = view::first_value_line(&text)
        .filter(|_| !open)
        .map(|line| Position::new(line, 0));
    Effect::OpenSyntheticBuffer {
        name: buffer,
        mode_id: TOML_MODE.to_string(),
        content: Some(text),
        cursor,
        activate_minor: Some(CustomizeMode::mode_id().as_str().to_string()),
    }
}

/// Make `id`'s text `text`, as its owner: through the document, past the
/// read-only gate that stops the user's edits, and marked clean afterwards,
/// because what the view's owner writes is its baseline rather than an edit.
/// Nothing is written when the text is already that.
fn write_text(store: &BufferStoreHandle, id: lattice_core::BufferId, text: &str) {
    let Some(handle) = store.handle_for(id) else {
        return;
    };
    let snapshot = handle.snapshot();
    if snapshot.buffer.as_string() == text {
        return;
    }
    let last = snapshot.buffer.rope_line_count().saturating_sub(1);
    let end = Position::new(last, snapshot.buffer.line_byte_len(last));
    let edit = Edit::replace(Range::new(Position::ZERO, end), text.to_string());
    if let Err(e) = lattice_runtime::block_on(handle.apply_edit_batch(vec![edit])) {
        tracing::warn!(?id, %e, "customize: the view could not be re-rendered");
        return;
    }
    let _ = lattice_runtime::block_on(handle.mark_clean());
}

/// [`REFRESH_ACTION`]'s body: render the view this buffer shows and write it
/// in. Self-contained, as a body `refresh_on_open` runs must be: it returns
/// nothing for the host to apply, except an error to echo.
fn refresh(ctx: &ActionContext<'_>) -> Option<Effect> {
    let store = ctx.services.get::<BufferStoreHandle>()?;
    let id = lattice_core::BufferId(ctx.buffer_id.0 as u32);
    let name = store.name_for(id)?;
    let view_name = view::view_of_buffer(&name)?;
    let (config, modes) = registries(ctx)?;
    let view = match view::resolve(view_name, &config, &modes.load()) {
        Ok(view) => view,
        Err(e) => return Some(error(e)),
    };
    write_text(&store, id, &view::render(&view, &config));
    None
}

/// Parse `:customize`'s argument: nothing, or one name.
fn parse_name(line: &str, _bang: bool) -> lattice_grammar::GrammarResult<Args> {
    let name = line.trim();
    if name.is_empty() {
        Ok(Args::None)
    } else if name.split_whitespace().count() > 1 {
        Err(lattice_grammar::CommandError::BadArgs(
            "expected at most one group or mode name".into(),
        ))
    } else {
        Ok(Args::String(name.into()))
    }
}

/// `:customize` and the mode's actions.
pub fn register_customize_commands(registry: &mut CommandRegistry) {
    for (name, doc) in [
        (
            OPEN_ACTION,
            "customize: open a view by name, or the picker over views with no name.",
        ),
        (REFRESH_ACTION, "customize: read the view's values again."),
    ] {
        registry.register_action(
            name,
            doc,
            ActionSpec {
                apply: Arc::new(|_| Ok(Effect::None)),
                args_schema: vec![],
            },
        );
    }
    registry.register_ex_command(
        "customize",
        "Show a group of options, or the options a mode sets, as a buffer \
         (`:customize [name]`): each option's value, default, doc and where the \
         value came from. With no name, a picker over every group and mode with \
         options to show.",
        ExCommandSpec {
            latency_class: LatencyClass::Display,
            accepts_bang: false,
            accepts_range: false,
            parse_args: Arc::new(parse_name),
            apply: Arc::new(|ctx| {
                Ok(Effect::InvokeCommand {
                    id: OPEN_ACTION.to_string(),
                    args: ctx.args.clone(),
                })
            }),
            args_schema: vec![ArgSpec {
                name: "name".into(),
                kind: ArgKind::String,
                doc: "A group (`window`, `lsp`), a plugin's namespace, or a mode \
                      (`rust-mode`)."
                    .into(),
                prompt: "customize:".into(),
                default: ArgDefault::None,
                completion: Some(NAME_GENERATOR.into()),
                picker: None,
            }],
            surface_form: SurfaceForm::Keyword,
        },
    );
}

/// Register `customize-mode` and its commands.
pub fn install(boot: &mut impl SubsystemBoot) {
    boot.modes_mut()
        .register(CustomizeMode)
        .expect("customize-mode registers without conflict");
    register_customize_commands(boot.commands_mut());
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn the_argument_is_nothing_or_one_name() {
        assert!(matches!(parse_name("  ", false), Ok(Args::None)));
        assert!(matches!(parse_name(" window ", false), Ok(Args::String(n)) if n == "window"));
        assert!(parse_name("window lsp", false).is_err());
    }
}
