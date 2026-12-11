//! `form-mode` — one lifecycle for every buffer that is a form to submit
//! rather than a file to keep.
//!
//! A commit message, a note, a rebase todo, an org capture, a system prompt,
//! an issue draft, the customize view and an oil listing are all forms. The
//! mode that owns one declares it with [`Mode::form`](crate::Mode::form): a
//! [`FormSpec`] naming the form's [`FormKind`], the action that submits and,
//! optionally, cleanup to run on discard. This mode owns everything else:
//! `C-c C-c` and `C-c C-k` here, and in the host `:w`, `:wq`, `:x`, `:q` and
//! `:q!`, closing the form, marking it clean and refusing to lose text.
//!
//! ## Why a shared minor
//!
//! Each form used to build part of the lifecycle by hand: magit's compose
//! buffers and org-capture copied `C-c C-c` / `C-c C-k`, the `:w` forms had
//! no chords, and each body closed its own buffer with a different hole for
//! `:wq`. That is the copied-keymap failure `foldable-view-mode` and
//! `refreshable-view-mode` closed for their chords, one verb wider.
//!
//! ## The chords are a submit and a discard
//!
//! `action:form-submit` evaluates to [`Effect::FormSubmit`] and
//! `action:form-discard` to [`Effect::FormDiscard`]. So the chords need no
//! interception of their own: they and the ex-commands meet in one place,
//! the host's form lifecycle. A bare `:w` submits too, except in a compose
//! form that is a file of its own (an org capture draft): there `:w` writes
//! the file, as it would anywhere, and only `C-c C-c` submits.
//!
//! ## Submits that finish later
//!
//! A submit whose work runs off the editor thread (a git commit, an issue
//! filed over the network) reports `Pending`, and sends the real outcome on
//! the [`FormSettleBus`] when the work ends. The bus is an inbound bus, so
//! the form closes, or stays open with its text, without a keypress.
//!
//! ## The hint row
//!
//! A form says how to leave it. On activation this mode puts a sticky row at
//! the top of the buffer naming the keys (`C-c C-c submit  C-c C-k discard`),
//! worded for the form it serves: a view applies, and a compose form that is
//! a file of its own saves with `:w`. It reads which form that is from the
//! mode that pulled it in ([`ModeContext::implied_by`]). The row never
//! changes as you type; `form.show-hints` turns it off.
//!
//! ## Activation
//!
//! Automatic: declaring a form pulls this minor in through the implies
//! cascade. [`ActivationPolicy::Manual`] so it never attaches to an ordinary
//! buffer.
//!
//! See `docs/dev/architecture/form-mode.md`.

use std::borrow::Cow;
use std::sync::{Arc, OnceLock};

use lattice_grammar::FormOutcome;
use lattice_grammar::effect::Effect;

use crate::SubsystemBoot;
use crate::inbound::InboundBus;

use lattice_cells::{AnchorPosition, Cell, ProviderId, VirtualRow, VirtualRowKind};
use lattice_config::ConfigRegistry;
use lattice_theme::{ElementName, ThemeRegistryHandle};

use crate::registry::{ModeRegistry, ModeRegistryHandle};
use crate::{
    ActivationPolicy, BufferStoreHandle, Keymap, KeymapEntry, LifecycleFuture, Mode, ModeContext,
    ModeId, ModeKind, VirtualRowRegistrar, keymap_entry,
};

lattice_config::groups! {
    /// Buffers that are forms to submit: a commit message, a capture, a
    /// `:customize` view, an oil listing.
    pub Form = "form";
}

lattice_config::options! {
    group = Form;

    /// Show the row at the top of every form that names its keys
    /// (`C-c C-c submit  C-c C-k discard`). Off once you know them.
    #[name("form.show-hints")]
    pub FormShowHints: bool = true;
}

/// `C-c C-c`: submit the form.
pub const FORM_SUBMIT_ACTION: &str = "action:form-submit";

/// `C-c C-k`: discard the form and close it.
pub const FORM_DISCARD_ACTION: &str = "action:form-discard";

/// What a submit does to a form afterwards, and what the quits mean in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormKind {
    /// Written once, then gone: a commit message, a note, a rebase todo, a
    /// capture, a system prompt, an issue draft. A submit closes it, and so
    /// does every quit; it never closes a pane or quits the editor.
    Compose,
    /// A view edited and applied repeatedly: customize, oil. A submit leaves
    /// it open and clean, and its quits are the ordinary ones.
    View,
}

/// A mode's declaration that its buffers are forms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormSpec {
    /// What a submit does to the buffer afterwards.
    pub kind: FormKind,
    /// The action that submits. Its effects report a
    /// [`FormOutcome`](lattice_grammar::FormOutcome) with
    /// [`Effect::Form`]; one that reports none counts as `Kept`.
    pub submit: Cow<'static, str>,
    /// Cleanup to run before a discard closes the form, or `None` when
    /// closing is all a discard takes. A discard always closes unless this
    /// reports `Kept` (it asked a question the user may decline).
    pub discard: Option<Cow<'static, str>>,
}

impl FormSpec {
    /// A compose form submitted by `submit`, with no discard cleanup.
    pub fn compose(submit: &'static str) -> Self {
        Self {
            kind: FormKind::Compose,
            submit: Cow::Borrowed(submit),
            discard: None,
        }
    }

    /// A view submitted by `submit`, with no discard cleanup.
    pub fn view(submit: &'static str) -> Self {
        Self {
            kind: FormKind::View,
            submit: Cow::Borrowed(submit),
            discard: None,
        }
    }

    /// The same form, running `discard` before a discard closes it.
    pub fn with_discard(mut self, discard: &'static str) -> Self {
        self.discard = Some(Cow::Borrowed(discard));
        self
    }
}

/// `form-mode` minor. Four keymap entries and no handler: the bodies belong
/// to each form's own mode, and the lifecycle to the host.
pub struct FormMode;

impl FormMode {
    /// The canonical id, `"form-mode"`.
    pub fn mode_id() -> ModeId {
        ModeId::new("form-mode")
    }
}

impl Mode for FormMode {
    type Guard = Option<HintRowGuard>;

    fn id(&self) -> ModeId {
        Self::mode_id()
    }

    fn kind(&self) -> ModeKind {
        ModeKind::Minor
    }

    /// Arrives through the implies cascade when a mode declares
    /// [`Mode::form`]; never by policy.
    fn activation_policy(&self) -> ActivationPolicy {
        ActivationPolicy::Manual
    }

    fn keymap(&self) -> Keymap {
        Keymap::from_entries(form_keymap_entries())
    }

    /// Put the hint row on the form. Synchronous, so it is there from the
    /// form's first frame.
    fn on_activate(&self, ctx: ModeContext) -> LifecycleFuture<'_, Self::Guard> {
        let row = install_hint_row(&ctx);
        Box::pin(async move { Ok(row) })
    }
}

/// The id the hint row registers under, one per buffer.
pub const HINT_ROW_PROVIDER_ID: ProviderId = 0x666f_726d_5f68_696e; // "form_hin"

/// What the hint row says: the keys and what each does in this form.
pub fn hint_pairs(kind: FormKind, is_file: bool) -> &'static [(&'static str, &'static str)] {
    match (kind, is_file) {
        (FormKind::Compose, false) => &[("C-c C-c", "submit"), ("C-c C-k", "discard")],
        (FormKind::Compose, true) => &[
            (":w", "save"),
            ("C-c C-c", "submit"),
            ("C-c C-k", "discard"),
        ],
        (FormKind::View, _) => &[("C-c C-c", "apply"), ("C-c C-k", "discard")],
    }
}

/// The sticky row naming a form's keys. Its words are fixed when the form
/// opens; what can change is whether it shows (`form.show-hints`) and the
/// theme's colour for keys, so those two are its version.
pub struct HintRow {
    pairs: &'static [(&'static str, &'static str)],
    config: Arc<ConfigRegistry>,
    theme: Option<ThemeRegistryHandle>,
}

impl std::fmt::Debug for HintRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HintRow")
            .field("pairs", &self.pairs)
            .finish_non_exhaustive()
    }
}

/// Used when the theme gives `help.key` no colour.
const FALLBACK_KEY_FG: u32 = 0x89b4fa;

impl HintRow {
    fn shown(&self) -> bool {
        self.config
            .get_typed::<FormShowHints>()
            .is_none_or(|on| *on)
    }

    fn key_fg(&self) -> u32 {
        self.theme
            .as_ref()
            .and_then(|theme| {
                let id = theme.id(&ElementName::from_static("help.key"))?;
                theme.resolved().get(id).fg
            })
            .map(|c| c.to_rgb_u32(0))
            .unwrap_or(FALLBACK_KEY_FG)
    }
}

/// The row's cells: each key in the key colour, its word in the row's own.
pub fn hint_cells(pairs: &[(&str, &str)], key_fg: u32) -> Arc<[Cell]> {
    let mut cells = Vec::new();
    let mut push = |text: &str, fg: u32| {
        cells.extend(text.chars().map(|c| Cell::new(c as u32, fg, 0, 0)));
    };
    for (i, (key, what)) in pairs.iter().enumerate() {
        push(if i == 0 { " " } else { "   " }, 0);
        push(key, key_fg);
        push(&format!(" {what}"), 0);
    }
    cells.into()
}

impl lattice_cells::VirtualRowProvider for HintRow {
    fn id(&self) -> ProviderId {
        HINT_ROW_PROVIDER_ID
    }

    fn version(&self) -> u64 {
        let theme = self
            .theme
            .as_ref()
            .map(|t| t.resolved().version())
            .unwrap_or(0);
        (theme << 1) | u64::from(self.shown())
    }

    fn collect(&self) -> Vec<VirtualRow> {
        if !self.shown() {
            return Vec::new();
        }
        vec![VirtualRow {
            media: None,
            anchor_line: 0,
            position: AnchorPosition::Above,
            cells: hint_cells(self.pairs, self.key_fg()),
            height: 1,
            kind: VirtualRowKind::Sticky,
            bg: None,
            scales: None,
            gutter_line: None,
            gutter_fg: None,
        }]
    }
}

/// Keeps the hint row on its form while `form-mode` is active there, and
/// takes it off when the mode goes.
pub struct HintRowGuard {
    registrar: Arc<dyn VirtualRowRegistrar>,
    buffer: lattice_core::BufferId,
}

impl std::fmt::Debug for HintRowGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HintRowGuard")
            .field("buffer", &self.buffer)
            .finish_non_exhaustive()
    }
}

impl Drop for HintRowGuard {
    fn drop(&mut self) {
        self.registrar.unregister(self.buffer, HINT_ROW_PROVIDER_ID);
    }
}

/// Register the hint row on the form `ctx` activates on. The form's kind
/// comes from the mode that declared it; a form that is also a file is one
/// whose buffer has a path. `None` in a harness with no row registrar.
fn install_hint_row(ctx: &ModeContext) -> Option<HintRowGuard> {
    let buffer = lattice_core::BufferId(ctx.buffer_id().0 as u32);
    let registrar: Arc<dyn VirtualRowRegistrar> =
        Arc::clone(&*ctx.service::<Arc<dyn VirtualRowRegistrar>>()?);
    let spec = ctx.implied_by().and_then(|by| {
        let modes = ctx.service::<ModeRegistryHandle>()?;
        modes.load().get(by)?.form()
    });
    let kind = spec.map_or(FormKind::Compose, |spec| spec.kind);
    let is_file = ctx
        .service::<BufferStoreHandle>()
        .and_then(|store| store.path_for(buffer))
        .is_some();
    let row = HintRow {
        pairs: hint_pairs(kind, is_file),
        config: ctx.config_handle(),
        theme: ctx
            .service::<ThemeRegistryHandle>()
            .map(|theme| Arc::clone(&*theme)),
    };
    // `register` keeps a live id, so clear what an earlier activation left.
    registrar.unregister(buffer, HINT_ROW_PROVIDER_ID);
    registrar.register(buffer, Arc::new(row));
    Some(HintRowGuard { registrar, buffer })
}

/// The chords, in Normal and in Insert. A form is often written in Insert,
/// and `<C-c>` is a prefix there rather than a terminal, so binding the pair
/// shadows nothing that already works.
fn form_keymap_entries() -> &'static [KeymapEntry] {
    static ENTRIES: OnceLock<Vec<KeymapEntry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        vec![
            keymap_entry! {
                mode: Normal, chord: "<C-c><C-c>",
                doc: "Submit this form",
                cmd: "action:form-submit"
            },
            keymap_entry! {
                mode: Normal, chord: "<C-c><C-k>",
                doc: "Discard this form and close it (as :q!)",
                cmd: "action:form-discard"
            },
            keymap_entry! {
                mode: Insert, chord: "<C-c><C-c>",
                doc: "Submit this form",
                cmd: "action:form-submit"
            },
            keymap_entry! {
                mode: Insert, chord: "<C-c><C-k>",
                doc: "Discard this form and close it (as :q!)",
                cmd: "action:form-discard"
            },
        ]
    })
}

/// Register [`FormMode`] in `registry`, so the implies cascade can pull it
/// in.
///
/// # Panics
///
/// If `form-mode` is already registered.
pub fn register_form_mode(registry: &mut ModeRegistry) {
    registry
        .register(FormMode)
        .expect("form-mode must register without conflict");
}

/// Register the two chord actions. Their bodies are the effects the host's
/// form lifecycle acts on, so they need no handler and no interception.
pub fn register_form_actions(registry: &mut lattice_grammar::CommandRegistry) {
    use lattice_grammar::registry::ActionSpec;
    registry.register_action(
        FORM_SUBMIT_ACTION,
        "Submit this form.",
        ActionSpec {
            apply: Arc::new(|_| Ok(Effect::FormSubmit)),
            args_schema: vec![],
        },
    );
    registry.register_action(
        FORM_DISCARD_ACTION,
        "Discard this form and close it.",
        ActionSpec {
            apply: Arc::new(|_| Ok(Effect::FormDiscard)),
            args_schema: vec![],
        },
    );
}

/// A pending submit's outcome, on its way back to the editor thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormSettle {
    /// The form whose submit reported `Pending`.
    pub buffer: lattice_core::BufferId,
    /// `Done` closes a compose form (or marks a view clean); `Kept` leaves
    /// it open with its text.
    pub outcome: FormOutcome,
}

/// The bus a pending submit settles on. Service alias: register and look
/// up through this exact type (`ServiceRegistry` keys on the type).
pub type FormSettleBus = Arc<InboundBus<FormSettle>>;

/// Install the settle bus and register it as a service. Each settle
/// becomes [`Effect::FormSettled`], drained off-keystroke: the send wakes
/// the editor, so a form closes the moment its work ends.
pub fn install_form_settle_bus(boot: &mut impl SubsystemBoot) -> FormSettleBus {
    let bus: FormSettleBus = Arc::new(boot.inbound::<FormSettle, _>(|settle| {
        vec![Effect::FormSettled {
            buffer: settle.buffer,
            outcome: settle.outcome,
        }]
    }));
    boot.register_service::<FormSettleBus>(bus.clone());
    bus
}

/// Send `buffer`'s outcome on `bus`.
///
/// A missing bus is a wiring bug, logged at `warn!`: the form would stay
/// pending and refuse every later submit. A closed bus means the editor is
/// going away, so there is no form left to settle.
pub fn settle(bus: Option<&FormSettleBus>, buffer: lattice_core::BufferId, outcome: FormOutcome) {
    let Some(bus) = bus else {
        tracing::warn!(
            buffer = buffer.0,
            ?outcome,
            "form: no settle bus is installed; the form stays pending"
        );
        return;
    };
    if bus.send(FormSettle { buffer, outcome }).is_err() {
        tracing::debug!(buffer = buffer.0, "form: settled after the editor stopped");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_a_manual_minor() {
        assert_eq!(FormMode::mode_id().as_str(), "form-mode");
        assert_eq!(FormMode.kind(), ModeKind::Minor);
        assert!(matches!(
            FormMode.activation_policy(),
            ActivationPolicy::Manual
        ));
    }

    #[test]
    fn binds_both_chords_in_normal_and_insert() {
        let entries = form_keymap_entries();
        let pairs: Vec<_> = entries.iter().map(|e| (e.chord, e.command)).collect();
        for cmd in [FORM_SUBMIT_ACTION, FORM_DISCARD_ACTION] {
            assert_eq!(
                pairs.iter().filter(|(_, c)| *c == Some(cmd)).count(),
                2,
                "{cmd} is bound in Normal and in Insert"
            );
        }
    }

    /// The row names what each key does in this kind of form, and `:w`
    /// only where it differs from `C-c C-c`.
    #[test]
    fn the_hint_row_is_worded_for_the_form() {
        let text = |kind, is_file| {
            hint_cells(hint_pairs(kind, is_file), 1)
                .iter()
                .filter_map(|c| char::from_u32(c.codepoint))
                .collect::<String>()
        };
        assert_eq!(
            text(FormKind::Compose, false),
            " C-c C-c submit   C-c C-k discard"
        );
        assert_eq!(
            text(FormKind::Compose, true),
            " :w save   C-c C-c submit   C-c C-k discard"
        );
        assert_eq!(
            text(FormKind::View, false),
            " C-c C-c apply   C-c C-k discard"
        );
        assert_eq!(
            text(FormKind::View, true),
            text(FormKind::View, false),
            "a view's path is a directory, not a file it saves"
        );
    }

    #[test]
    fn keys_take_the_key_colour_and_words_the_rows() {
        let cells = hint_cells(&[("C-c C-c", "submit")], 7);
        let fg: Vec<u32> = cells.iter().map(|c| c.fg).collect();
        // " " + "C-c C-c" + " submit"
        assert_eq!(fg[0], 0);
        assert!(fg[1..8].iter().all(|&f| f == 7));
        assert!(fg[8..].iter().all(|&f| f == 0));
    }

    /// The bodies belong to each form's mode; a handler here would be the
    /// copied-keymap problem in another shape.
    #[test]
    fn contributes_no_action_handler_and_is_not_a_form_itself() {
        assert!(FormMode.action_handlers().is_empty());
        assert!(FormMode.form().is_none());
    }
}
