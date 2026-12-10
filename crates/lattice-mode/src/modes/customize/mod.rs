//! `customize-mode`: a group of options as a buffer, `:customize <name>`.
//!
//! The view's text is `lattice.toml` (see [`view`]). The buffer's major is
//! `toml-mode`, because TOML is what it holds; `customize-mode` is the minor
//! that makes it a view: it owns `:customize`, the picker over views, the
//! refresh that re-reads the values, `:w`'s apply (see [`apply`]),
//! `:customize-reset`, `:customize-save` (see [`save`]), the rows beside the
//! text (see [`rows`]), one fold per option, each value marked as a field the
//! window peer draws a widget over (see [`fields`]), and completing a value
//! from the values its option allows (see [`complete`]).
//! Design: `docs/dev/architecture/customize.md`.
//!
//! Both entry points funnel into one action, [`OPEN_ACTION`]: `:customize`
//! hands it its argument, and accepting a picker row hands it the row's name.
//! The action is the mode's, so its body reads the registries from the
//! services it is handed; an ex-command's own body cannot reach them.

pub mod apply;
pub mod complete;
pub mod fields;
pub mod picker;
pub mod rows;
pub mod save;
pub mod view;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use lattice_config::{ConfigRegistry, ConfigValue};
use lattice_core::FoldOverlayServiceHandle;
use lattice_grammar::args::{ArgDefault, ArgKind, ArgSpec, Args};
use lattice_grammar::command::LatencyClass;
use lattice_grammar::effect::{EchoLevel, Effect};
use lattice_grammar::registry::{ActionSpec, CommandRegistry, ExCommandSpec, SurfaceForm};
use lattice_protocol::edit::Edit;
use lattice_protocol::event::{Event, EventKind};
use lattice_protocol::position::{Position, Range};
use lattice_runtime::{EventFilter, SubscriptionTarget};
use lattice_theme::ThemeRegistryHandle;

use crate::registry::ModeRegistryHandle;
use crate::subsystem_boot::SubsystemBoot;
use crate::{
    ActionContext, ActionHandlerContribution, ActivationPolicy, BufferStoreHandle, CapabilitySet,
    LifecycleFuture, Mode, ModeContext, ModeId, ModeKind, VirtualRowRegistrar,
};
use rows::{PROVIDER_ID, ViewMarks, ViewRows};

/// Open a view by name, or the picker over views with no name.
pub const OPEN_ACTION: &str = "action:customize-open";

/// Read the view's values again (`gr`, and every re-open).
pub const REFRESH_ACTION: &str = "action:customize-refresh";

/// Apply the view's text: a bare `:w` in the view.
pub const APPLY_ACTION: &str = "action:customize-apply";

/// Show an option's new value in each open view of it, after it changed
/// somewhere else.
pub const SYNC_ACTION: &str = "action:customize-sync";

/// Put the default back on the cursor's line (`:customize-reset`).
pub const RESET_ACTION: &str = "action:customize-reset";

/// Write the view's values to `lattice.toml` (`:customize-save`).
pub const SAVE_ACTION: &str = "action:customize-save";

/// The argument `:w` gives the refresh it queues after its `:set`s, which is
/// the one refresh that reports what was applied.
const AFTER_APPLY: &str = "after-apply";

/// [`REFRESH_ACTION`]'s argument once the user has agreed to lose the
/// view's unapplied edits.
const DISCARD: &str = "discard";

/// The id of the picker over views.
pub const PICKER_SOURCE: &str = "customize";

/// The completion generator for `:customize <name>`.
pub const NAME_GENERATOR: &str = "gen:customize";

/// The view's major: its text is TOML.
const TOML_MODE: &str = "toml-mode";

/// The refusals of each open view's last `:w`, by buffer. An entry lives
/// while `customize-mode` is active on its buffer.
type Marks = Arc<Mutex<HashMap<lattice_core::BufferId, Arc<ViewMarks>>>>;

/// The marks of the view in `id`. Only activation adds an entry; a handler
/// running in a buffer the mode has left gets marks that go nowhere.
fn marks_for(marks: &Marks, id: lattice_core::BufferId) -> Arc<ViewMarks> {
    marks
        .lock()
        .ok()
        .and_then(|all| all.get(&id).cloned())
        .unwrap_or_default()
}

/// Fresh marks for a view the mode is activating on, replacing any an
/// earlier activation left, so that activation's guard cannot remove them.
fn install_marks(marks: &Marks, id: lattice_core::BufferId) -> Arc<ViewMarks> {
    let fresh = Arc::new(ViewMarks::default());
    if let Ok(mut all) = marks.lock() {
        all.insert(id, Arc::clone(&fresh));
    }
    fresh
}

/// `customize-mode`. A minor on a `toml-mode` buffer.
#[derive(Default)]
pub struct CustomizeMode {
    marks: Marks,
    config: Option<Arc<ConfigRegistry>>,
    saver: Option<save::Saver>,
}

impl CustomizeMode {
    /// A mode with no open views, completing no values.
    pub fn new() -> Self {
        Self::default()
    }

    /// A mode whose views complete values from the options in `config`.
    pub fn with_config(config: Arc<ConfigRegistry>) -> Self {
        Self {
            config: Some(config),
            ..Self::default()
        }
    }

    /// The mode reading `lattice.toml` for `:customize-save` with `saver`.
    fn saving_with(mut self, saver: save::Saver) -> Self {
        self.saver = Some(saver);
        self
    }

    /// `"customize-mode"`.
    pub fn mode_id() -> ModeId {
        ModeId::new("customize-mode")
    }
}

/// Namespace of a view's fold source id, OR'd with its buffer id so two open
/// views register distinct sources.
const FOLD_NAMESPACE: u64 = 0xC057_0001_0000_0000;

/// A view's folds, one per option, read from its text.
///
/// Recomputed on the actor after each edit of the view, so it reads the
/// rope's lines (borrowed where a line is in one chunk) rather than copying
/// the text, and keeps its last answer for the text it was computed from.
struct OptionFolds {
    id: lattice_core::ProviderId,
    document: Arc<dyn lattice_runtime::Document>,
    last: Mutex<Option<(u64, Vec<lattice_core::Fold>)>>,
}

impl lattice_core::FoldSource for OptionFolds {
    fn id(&self) -> lattice_core::ProviderId {
        self.id
    }

    fn compute_folds(&self) -> Vec<lattice_core::Fold> {
        let snapshot = self.document.snapshot();
        let mut last = self.last.lock().ok();
        if let Some(Some((version, folds))) = last.as_deref()
            && *version == snapshot.text_version
        {
            return folds.clone();
        }
        let rope = snapshot.buffer.to_rope();
        let lines: Vec<std::borrow::Cow<'_, str>> = rope
            .lines()
            .map(|line| match std::borrow::Cow::from(line) {
                std::borrow::Cow::Borrowed(s) => {
                    std::borrow::Cow::Borrowed(s.trim_end_matches(['\n', '\r']))
                }
                std::borrow::Cow::Owned(s) => {
                    std::borrow::Cow::Owned(s.trim_end_matches(['\n', '\r']).to_string())
                }
            })
            .collect();
        let folds = view::option_folds(&lines);
        if let Some(held) = last.as_deref_mut() {
            *held = Some((snapshot.text_version, folds.clone()));
        }
        folds
    }
}

/// Removes what the mode put beside a view, its rows, its refusals, its folds
/// and its fields, when the mode leaves the buffer.
///
/// Only its own: if the mode was activated on the buffer again before this
/// guard dropped, the newer activation's marks replaced these, and its rows
/// and folds are left in place.
pub struct ViewRegistration {
    registrar: Arc<dyn VirtualRowRegistrar>,
    folds: Option<(FoldOverlayServiceHandle, lattice_core::ProviderId)>,
    fields: Option<(lattice_core::FieldSourcesHandle, u64)>,
    buffer: lattice_core::BufferId,
    marks: Marks,
    own: Arc<ViewMarks>,
}

impl Drop for ViewRegistration {
    fn drop(&mut self) {
        // The stamp is this activation's own, so a later one's source stays.
        if let Some((sources, stamp)) = &self.fields {
            sources.remove(self.buffer, *stamp);
        }
        let Ok(mut all) = self.marks.lock() else {
            return;
        };
        if all
            .get(&self.buffer)
            .is_some_and(|held| Arc::ptr_eq(held, &self.own))
        {
            all.remove(&self.buffer);
            self.registrar.unregister(self.buffer, PROVIDER_ID);
            if let Some((service, id)) = &self.folds {
                service.remove_source(*id);
            }
        }
    }
}

impl Mode for CustomizeMode {
    type Guard = Option<ViewRegistration>;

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

    /// The view is edited like any text and has no file: `:w` applies it.
    /// The sign column is always there, so a line `:w` would refuse is
    /// marked without moving the text beside it.
    fn options(&self) -> lattice_config::OptionOverrideSet {
        lattice_config::overrides! {
            lattice_config::NoFile = true,
            lattice_config::SignColumnOption = lattice_config::SignColumn::Yes,
        }
    }

    /// An error sign on each line `:w` would refuse in the text as it is
    /// now, checked off the render path by the view's rows provider.
    fn gutter_decorations(&self, ctx: &crate::DecorationCtx<'_>) -> Vec<crate::GutterDecoration> {
        let Some(ids) = ctx.service::<crate::BuiltinSignIds>() else {
            return Vec::new();
        };
        let Some(view_marks) = self
            .marks
            .lock()
            .ok()
            .and_then(|all| all.get(&ctx.buffer_id).cloned())
        else {
            return Vec::new();
        };
        view_marks
            .live()
            .iter()
            .map(|&line| crate::GutterDecoration::Sign {
                line,
                sign: ids.diagnostic_error,
            })
            .collect()
    }

    /// A view: `:w` and `C-c C-c` apply the text to the options it shows and
    /// leave it open; `C-c C-k` closes it, dropping what was not applied.
    fn form(&self) -> Option<crate::FormSpec> {
        Some(crate::FormSpec::view(APPLY_ACTION))
    }

    /// The view is text the user types values into, so Insert-mode
    /// completion is on in it, offering this mode's values.
    fn implies(&self) -> &[ModeId] {
        static IMPLIED: std::sync::OnceLock<Vec<ModeId>> = std::sync::OnceLock::new();
        IMPLIED.get_or_init(|| vec![crate::CompletionMode::mode_id()])
    }

    /// The values the option on the cursor's line allows, with their docs.
    fn completion_sources(&self) -> Vec<lattice_completion::CompletionSourceContribution> {
        let Some(config) = &self.config else {
            return Vec::new();
        };
        vec![lattice_completion::CompletionSourceContribution {
            id: lattice_completion::SourceId::new(complete::SOURCE_ID),
            default_priority: complete::DEFAULT_PRIORITY,
            auto_trigger: true,
            // Typing the opening quote of a value offers them all.
            trigger_chars: vec!['"'],
            popup_filter_chord: None,
            accepts_non_word_query: false,
            kind: lattice_completion::CompletionSourceKind::Sync(Arc::new(
                complete::ValueSource::new(Arc::clone(config)),
            )),
        }]
    }

    /// `<Tab>` folds the option at the cursor: its doc, leaving its value.
    fn fold_toggle_action(&self) -> Option<std::borrow::Cow<'static, str>> {
        Some(crate::FOLD_TOGGLE_DEFAULT_ACTION.into())
    }

    /// `gr` reads the values again.
    fn refresh_action(&self) -> Option<std::borrow::Cow<'static, str>> {
        Some(REFRESH_ACTION.into())
    }

    /// A view shows what the options hold, so opening it again shows what
    /// they hold now rather than what they held when it was first opened.
    fn refresh_on_open(&self) -> bool {
        true
    }

    fn action_handlers(&self) -> Vec<ActionHandlerContribution> {
        let (for_refresh, for_apply, for_sync) = (
            Arc::clone(&self.marks),
            Arc::clone(&self.marks),
            Arc::clone(&self.marks),
        );
        let saver = self.saver.clone();
        vec![
            ActionHandlerContribution {
                action_name: OPEN_ACTION,
                handler: Arc::new(|ctx| Some(open(ctx))),
            },
            ActionHandlerContribution {
                action_name: REFRESH_ACTION,
                handler: Arc::new(move |ctx| refresh(ctx, &for_refresh)),
            },
            ActionHandlerContribution {
                action_name: APPLY_ACTION,
                handler: Arc::new(move |ctx| apply(ctx, &for_apply)),
            },
            ActionHandlerContribution {
                action_name: SYNC_ACTION,
                handler: Arc::new(move |ctx| sync(ctx, &for_sync)),
            },
            ActionHandlerContribution {
                action_name: RESET_ACTION,
                handler: Arc::new(reset),
            },
            ActionHandlerContribution {
                action_name: SAVE_ACTION,
                handler: Arc::new(move |ctx| save_view(ctx, saver.as_ref())),
            },
        ]
    }

    /// Put the view's rows and folds beside it. Synchronous, so the
    /// headerline is there from the first frame.
    fn on_activate(&self, ctx: ModeContext) -> LifecycleFuture<'_, Self::Guard> {
        let registration = register_rows(&ctx, &self.marks);
        Box::pin(async move { Ok(registration) })
    }
}

/// Register the rows of the view `ctx` activates on. `None` in a harness with
/// no buffer store, registries or row registrar.
fn register_rows(ctx: &ModeContext, marks: &Marks) -> Option<ViewRegistration> {
    let id = lattice_core::BufferId(ctx.buffer_id().0 as u32);
    let store = ctx.service::<BufferStoreHandle>()?;
    let view_name = view::view_of_buffer(&store.name_for(id)?)?.to_string();
    let document = store.handle_for(id)?;
    let config = Arc::clone(&*ctx.service::<Arc<ConfigRegistry>>()?);
    let modes = Arc::clone(&*ctx.service::<ModeRegistryHandle>()?);
    let registrar: Arc<dyn VirtualRowRegistrar> =
        Arc::clone(&*ctx.service::<Arc<dyn VirtualRowRegistrar>>()?);
    let theme = ctx
        .service::<ThemeRegistryHandle>()
        .map(|t| Arc::clone(&*t));
    let own = install_marks(marks, id);
    let folds = ctx
        .service::<FoldOverlayServiceHandle>()
        .map(|outer| (*outer).clone())
        .map(|service| {
            let source = OptionFolds {
                id: lattice_core::ProviderId(FOLD_NAMESPACE | u64::from(id.0)),
                document: Arc::clone(&document),
                last: Mutex::new(None),
            };
            // Clear what an earlier activation left under the same id.
            service.remove_source(source.id);
            let id = service.add_source(Arc::new(source), id);
            (service, id)
        });
    let fields = ctx
        .service::<lattice_core::FieldSourcesHandle>()
        .map(|outer| (*outer).clone())
        .map(|sources| {
            let source = fields::ValueFields::new(Arc::clone(&config));
            let stamp = sources.set(id, Arc::new(source));
            (sources, stamp)
        });
    let rows = ViewRows::new(view_name, document, config, modes, Arc::clone(&own), theme);
    // `register` keeps a live id, so clear what an earlier activation left.
    registrar.unregister(id, PROVIDER_ID);
    registrar.register(id, Arc::new(rows));
    Some(ViewRegistration {
        registrar,
        folds,
        fields,
        buffer: id,
        marks: Arc::clone(marks),
        own,
    })
}

fn error(text: String) -> Effect {
    Effect::Echo {
        level: EchoLevel::Error,
        text,
    }
}

fn echo(level: EchoLevel, text: String) -> Effect {
    Effect::Echo { level, text }
}

/// The view the action's buffer shows: its buffer id, the store, and the
/// view resolved against the registries as they are now.
struct ViewHere {
    id: lattice_core::BufferId,
    store: Arc<BufferStoreHandle>,
    config: Arc<ConfigRegistry>,
    view: view::View,
}

fn view_here(ctx: &ActionContext<'_>) -> Option<Result<ViewHere, String>> {
    let store = ctx.services.get::<BufferStoreHandle>()?;
    let id = lattice_core::BufferId(ctx.buffer_id.0 as u32);
    let view_name = view::view_of_buffer(&store.name_for(id)?)?.to_string();
    let (config, modes) = registries(ctx)?;
    Some(
        view::resolve(&view_name, &config, &modes.load()).map(|view| ViewHere {
            id,
            store,
            config,
            view,
        }),
    )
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
        // Typed and then undone by hand: the text is the baseline again.
        if snapshot.dirty {
            let _ = lattice_runtime::block_on(handle.mark_clean());
        }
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
/// in. A view holding edits `:w` has not applied, which a re-read would
/// throw away, is not re-read until the user says to: `gr` asks, and the
/// yes comes back here with [`DISCARD`]. A re-open never reaches this with
/// edits (the host skips the re-read of a modified view), so the body stays
/// self-contained there, as `refresh_on_open` requires. The other effect it
/// returns is the report of a `:w` it completes.
fn refresh(ctx: &ActionContext<'_>, marks: &Marks) -> Option<Effect> {
    let here = match view_here(ctx)? {
        Ok(here) => here,
        Err(e) => return Some(error(e)),
    };
    let rendered = view::render(&here.view, &here.config);
    // Only the refresh a `:w` queues reports what it applied; `gr` and a
    // re-open never read a `:w`'s values, whatever is left in the marks.
    let after_apply = refresh_then(&ctx.args) == Some(AFTER_APPLY);
    let applied = after_apply
        .then(|| marks_for(marks, here.id).take_applied())
        .flatten();
    let discard = refresh_then(&ctx.args) == Some(DISCARD);
    if !after_apply && !discard && holds_unapplied(&here.store, here.id, &rendered) {
        return Some(ask_to_discard(&here));
    }
    write_text(&here.store, here.id, &rendered);
    applied.map(|applied| report_applied(&here.config, &applied))
}

/// [`REFRESH_ACTION`]'s `then` argument. A direct dispatch passes it bare;
/// a confirm's yes passes it as its schema's one-item list.
fn refresh_then(args: &Args) -> Option<&str> {
    match args {
        Args::String(then) => Some(then),
        Args::List(values) => values.first().and_then(|v| v.as_str()),
        _ => None,
    }
}

/// The question `gr` asks of a view holding edits `:w` has not applied.
/// Its yes reads the values again over them; no, `q` and Esc leave them.
fn ask_to_discard(here: &ViewHere) -> Effect {
    let changes = here
        .store
        .handle_for(here.id)
        .map(|h| {
            apply::check(&h.snapshot().buffer.as_string(), &here.view)
                .changes
                .len()
        })
        .unwrap_or(0);
    let prompt = match changes {
        0 => "Discard your edits and read the values again?".to_string(),
        1 => "Discard 1 change :w has not applied, and read the values again?".to_string(),
        n => format!("Discard {n} changes :w has not applied, and read the values again?"),
    };
    Effect::Confirm {
        prompt,
        yes_action: REFRESH_ACTION.to_string(),
        no_action: None,
        // Positional against the action's schema: a confirm seeds its
        // dialog from a list, and drops anything else.
        args: Args::List(vec![lattice_grammar::args::ArgValue::String(
            DISCARD.to_string(),
        )]),
    }
}

/// Whether the view in `id` holds text that differs from `rendered`, the
/// values as they are now: edits `:w` has not applied, which a re-read would
/// throw away. Text typed and then undone by hand is not that.
fn holds_unapplied(store: &BufferStoreHandle, id: lattice_core::BufferId, rendered: &str) -> bool {
    store.handle_for(id).is_some_and(|h| {
        let snapshot = h.snapshot();
        snapshot.dirty && snapshot.buffer.as_string() != rendered
    })
}

/// What a `:w` did, said once its `:set`s have run: each change is checked
/// against what the option holds now, so a `:set` that failed after the
/// check passed is reported rather than covered by a success message.
fn report_applied(config: &ConfigRegistry, applied: &[(String, ConfigValue)]) -> Effect {
    let missed: Vec<&str> = applied
        .iter()
        .filter(|(name, want)| {
            config
                .lookup(name)
                .is_none_or(|option| option.get_value() != *want)
        })
        .map(|(name, _)| name.as_str())
        .collect();
    if !missed.is_empty() {
        return error(format!(
            "customize: {} did not take the new value; the view shows what it holds \
             (see :messages)",
            missed.join(", ")
        ));
    }
    let names: Vec<&str> = applied.iter().map(|(n, _)| n.as_str()).collect();
    let restarts: Vec<String> = names
        .iter()
        .filter_map(|name| config.pending_restart(name))
        .map(|p| {
            if p.kept {
                format!("{} applies after a restart", p.name)
            } else {
                format!("{} needs a restart, and lattice.toml to keep it", p.name)
            }
        })
        .collect();
    if restarts.is_empty() {
        echo(
            EchoLevel::Info,
            format!("customize: applied {}", names.join(", ")),
        )
    } else {
        echo(
            EchoLevel::Warn,
            format!(
                "customize: applied {}; {}",
                names.join(", "),
                restarts.join("; ")
            ),
        )
    }
}

/// [`APPLY_ACTION`]'s body, a bare `:w`: read the text back, and either
/// refuse it whole, marking each line that cannot apply, or apply every
/// change through `:set` and read the values back into the view.
fn apply(ctx: &ActionContext<'_>, marks: &Marks) -> Option<Effect> {
    let here = match view_here(ctx)? {
        Ok(here) => here,
        Err(e) => return Some(kept(error(e))),
    };
    let handle = here.store.handle_for(here.id)?;
    let text = handle.snapshot().buffer.as_string();
    let report = apply::check(&text, &here.view);
    let view_marks = marks_for(marks, here.id);
    if let Some(first) = report.failures.first() {
        let count = report.failures.len();
        let what = first
            .key
            .as_deref()
            .map_or_else(String::new, |key| format!("{key}: "));
        let others = match count {
            1 => String::new(),
            n => format!(" (and {} more, each marked under its line)", n - 1),
        };
        let text = format!(
            "customize: nothing applied: {what}{}{others}",
            first.message
        );
        view_marks.set_failures(report.failures);
        return Some(kept(error(text)));
    }
    view_marks.set_failures(Vec::new());
    if report.changes.is_empty() {
        write_text(
            &here.store,
            here.id,
            &view::render(&here.view, &here.config),
        );
        return Some(Effect::Many(vec![
            echo(EchoLevel::Info, "customize: nothing to apply".to_string()),
            Effect::Form(lattice_grammar::FormOutcome::Done),
        ]));
    }
    // The text is accepted whole, so it is no longer an unapplied edit; the
    // refresh that follows the `:set`s writes what the options then hold.
    let expected: Vec<(String, ConfigValue)> = report
        .changes
        .iter()
        .filter_map(|change| {
            let option = here.config.lookup(&change.name)?;
            let (_, value) = change.spec.split_once('=')?;
            option.check(value).ok().map(|v| (change.name.clone(), v))
        })
        .collect();
    view_marks.set_applied(expected);
    let _ = lattice_runtime::block_on(handle.mark_clean());
    let mut effects: Vec<Effect> = report
        .changes
        .into_iter()
        .map(|change| Effect::SetOption { spec: change.spec })
        .collect();
    effects.push(Effect::InvokeCommand {
        id: REFRESH_ACTION.to_string(),
        args: Args::String(AFTER_APPLY.to_string()),
    });
    effects.push(Effect::Form(lattice_grammar::FormOutcome::Done));
    Some(Effect::Many(effects))
}

/// `effect`, reported to the form lifecycle as applying nothing: the view
/// stays open with the user's text, and a `:wq` does not quit.
fn kept(effect: Effect) -> Effect {
    Effect::Many(vec![
        effect,
        Effect::Form(lattice_grammar::FormOutcome::Kept),
    ])
}

/// [`SYNC_ACTION`]'s body: the option named in the arguments changed, so
/// each open view that shows it is read again. A view holding edits `:w` has
/// not applied keeps them; its headerline is asked to count again.
fn sync(ctx: &ActionContext<'_>, marks: &Marks) -> Option<Effect> {
    let Args::String(option) = &ctx.args else {
        return None;
    };
    let open: Vec<(lattice_core::BufferId, Arc<ViewMarks>)> = marks
        .lock()
        .ok()?
        .iter()
        .map(|(id, m)| (*id, Arc::clone(m)))
        .collect();
    if open.is_empty() {
        return None;
    }
    let store = ctx.services.get::<BufferStoreHandle>()?;
    let (config, modes) = registries(ctx)?;
    let modes = modes.load();
    for (id, view_marks) in open {
        let Some(view) = store
            .name_for(id)
            .and_then(|name| view::view_of_buffer(&name).map(str::to_string))
            .and_then(|name| view::resolve(&name, &config, &modes).ok())
        else {
            continue;
        };
        if !view.options.iter().any(|o| o.option.name() == option) {
            continue;
        }
        let rendered = view::render(&view, &config);
        if holds_unapplied(&store, id, &rendered) {
            view_marks.touch();
        } else {
            write_text(&store, id, &rendered);
        }
    }
    None
}

/// [`RESET_ACTION`]'s body, `:customize-reset`: write the default of the
/// option on the cursor's line into the text. Like any edit, `:w` applies it.
fn reset(ctx: &ActionContext<'_>) -> Option<Effect> {
    let here = match view_here(ctx)? {
        Ok(here) => here,
        Err(e) => return Some(error(e)),
    };
    let snapshot = here.store.handle_for(here.id)?.snapshot();
    let line = ctx.cursor.line;
    let text = snapshot.buffer.line(line).unwrap_or_default();
    let text = text.trim_end_matches(['\n', '\r']);
    let Some(entry) = apply::key_of_line(text)
        .and_then(|key| here.view.options.iter().find(|o| o.option.name() == key))
    else {
        return Some(error(
            "customize-reset: the cursor is not on an option's line".to_string(),
        ));
    };
    let option = &entry.option;
    let default = match option.check(option.default_formatted()) {
        Ok(value) => lattice_config::schema::config_value_to_toml(&value).to_string(),
        Err(e) => {
            return Some(error(format!(
                "customize-reset: {} has no default this view can write: {e}",
                option.name()
            )));
        }
    };
    let key = text.split_once('=').map_or(text, |(key, _)| key).trim_end();
    let range = Range::new(
        Position::new(line, 0),
        Position::new(line, snapshot.buffer.line_byte_len(line)),
    );
    Some(Effect::Many(vec![
        Effect::ApplyEdit {
            target: here.id,
            edit: Edit::replace(range, format!("{key} = {default}")),
            cursor: None,
        },
        echo(
            EchoLevel::Info,
            format!(
                "{} is back to its default here; :w applies it",
                option.name()
            ),
        ),
    ]))
}

/// [`SAVE_ACTION`]'s body, `:customize-save [file]`: read the file off the
/// editor thread, then write the view's values into it (see [`save`]).
///
/// Refused while the view holds edits `:w` has not applied, since the values
/// saved are what the options hold, not the text; and while the file is open
/// with unsaved changes, which writing it whole would bury in its undo.
fn save_view(ctx: &ActionContext<'_>, saver: Option<&save::Saver>) -> Option<Effect> {
    let here = match view_here(ctx)? {
        Ok(here) => here,
        Err(e) => return Some(error(e)),
    };
    let Some(saver) = saver else {
        return Some(error(
            "customize-save: no runtime to read lattice.toml on".to_string(),
        ));
    };
    if holds_unapplied(
        &here.store,
        here.id,
        &view::render(&here.view, &here.config),
    ) {
        return Some(error(
            "customize-save: the view has edits :w has not applied; \
             :w applies them, u undoes them"
                .to_string(),
        ));
    }
    let path = match &ctx.args {
        Args::String(path) if !path.trim().is_empty() => {
            // The file is read here and written by the host, which resolves a
            // relative path against the directory `:cd` set; this cannot see
            // that, and reading one file and writing another would replace
            // the second with only the changed values.
            let path = lattice_core::home::expand_tilde_path(std::path::Path::new(path.trim()));
            if !path.is_absolute() {
                return Some(error(format!(
                    "customize-save: give the file as an absolute path or under ~/, not {}",
                    path.display()
                )));
            }
            path
        }
        _ => match lattice_config::default_user_config_path() {
            Some(path) => path,
            None => {
                return Some(error(
                    "customize-save: no config directory to keep lattice.toml in".to_string(),
                ));
            }
        },
    };
    let open_dirty = here
        .store
        .find_by_path(&path)
        .or_else(|| {
            std::fs::canonicalize(&path)
                .ok()
                .and_then(|p| here.store.find_by_path(&p))
        })
        .and_then(|id| here.store.handle_for(id))
        .is_some_and(|h| h.snapshot().dirty);
    if open_dirty {
        return Some(error(format!(
            "customize-save: {} has unsaved changes in a buffer; write or undo them first",
            path.display()
        )));
    }
    let extended = view::extended_names(&here.config);
    let wanted = here
        .view
        .options
        .iter()
        .map(|entry| {
            let option = &entry.option;
            let name = option.name().to_string();
            save::Wanted {
                value: option.get_value(),
                default: option.check(option.default_formatted()).ok(),
                whole_key: extended.contains(&name),
                set_by_init: here.config.held_by(&name, lattice_config::HeldSource::Init),
                name,
            }
        })
        .collect();
    saver.load(path, wanted);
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
        (
            APPLY_ACTION,
            "customize: apply the view's text to its options, all or none (`:w`).",
        ),
        (
            SYNC_ACTION,
            "customize: show an option's new value in each open view of it.",
        ),
        (
            RESET_ACTION,
            "customize: put the default back on the cursor's line.",
        ),
        (
            SAVE_ACTION,
            "customize: write the view's values to lattice.toml (`:customize-save`).",
        ),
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
    // Declared, because a confirm carries its yes-action's arguments only
    // through the action's schema: `gr`'s "discard your edits?" reaches the
    // re-read through it.
    registry.register_action(
        REFRESH_ACTION,
        "customize: read the view's values again.",
        ActionSpec {
            apply: Arc::new(|_| Ok(Effect::None)),
            args_schema: vec![ArgSpec::optional(
                "then",
                ArgKind::String,
                "Why the view is read again: after a `:w`, or over edits the user \
                 agreed to discard. Empty for `gr` and a re-open.",
            )],
        },
    );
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
    register_reset_command(registry);
    register_save_command(registry);
}

/// `:customize-save`, registered beside `:customize` by
/// [`register_customize_commands`].
fn register_save_command(registry: &mut CommandRegistry) {
    registry.register_ex_command(
        "customize-save",
        "In a `:customize` view, keep the view's values in your `lattice.toml` \
         (`:customize-save [file]`, another file with one). Only values the file \
         does not already hold are written; its comments and layout are kept.",
        ExCommandSpec {
            latency_class: LatencyClass::Display,
            accepts_bang: false,
            accepts_range: false,
            parse_args: Arc::new(|line, _| {
                Ok(match line.trim() {
                    "" => Args::None,
                    path => Args::String(path.to_string()),
                })
            }),
            apply: Arc::new(|ctx| {
                Ok(Effect::InvokeCommand {
                    id: SAVE_ACTION.to_string(),
                    args: ctx.args.clone(),
                })
            }),
            args_schema: vec![ArgSpec {
                name: "file".into(),
                kind: ArgKind::String,
                doc: "The file to write; your `lattice.toml` without one.".into(),
                prompt: "save to:".into(),
                default: ArgDefault::None,
                completion: Some("gen:files".into()),
                picker: None,
            }],
            surface_form: SurfaceForm::Keyword,
        },
    );
}

/// `:customize-reset`, registered beside `:customize` by
/// [`register_customize_commands`].
fn register_reset_command(registry: &mut CommandRegistry) {
    registry.register_ex_command(
        "customize-reset",
        "In a `:customize` view, put the default value of the option on the \
         cursor's line back into the text. `:w` applies it, as it applies any \
         edit there.",
        ExCommandSpec {
            latency_class: LatencyClass::Display,
            accepts_bang: false,
            accepts_range: false,
            parse_args: Arc::new(|_, _| Ok(Args::None)),
            apply: Arc::new(|_| {
                Ok(Effect::InvokeCommand {
                    id: RESET_ACTION.to_string(),
                    args: Args::None,
                })
            }),
            args_schema: vec![],
            surface_form: SurfaceForm::Keyword,
        },
    );
}

/// Register `customize-mode` and its commands, and keep open views in step
/// with options changed elsewhere (`:set`, a plugin, `:reload-config`).
///
/// An option change reaches the views through the inbound primitive, so the
/// view shows it without waiting for a keypress.
pub fn install(boot: &mut impl SubsystemBoot) {
    let loaded = boot.inbound::<save::Loaded, _>(save::effects_for);
    let saver = save::Saver::new(boot.runtime_handle().clone(), loaded);
    let mode = match boot.service::<Arc<ConfigRegistry>>() {
        Some(config) => CustomizeMode::with_config(Arc::clone(&config)),
        None => CustomizeMode::new(),
    }
    .saving_with(saver);
    boot.modes_mut()
        .register(mode)
        .expect("customize-mode registers without conflict");
    register_customize_commands(boot.commands_mut());

    let changed = boot.inbound::<String, _>(|option| {
        vec![Effect::InvokeCommand {
            id: SYNC_ACTION.to_string(),
            args: Args::String(option),
        }]
    });
    // The bus delivers to unbounded channels only. What arrives is one name
    // per option change, drained as fast as it comes, so it does not grow.
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Event>();
    boot.event_bus().subscribe(
        EventFilter::kind(EventKind::OptionChanged),
        SubscriptionTarget::Channel(tx),
    );
    boot.runtime_handle().spawn(async move {
        while let Some(event) = rx.recv().await {
            if let Event::OptionChanged { name, .. } = event
                && changed.send(name).is_err()
            {
                break;
            }
        }
    });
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
