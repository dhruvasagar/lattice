//! `WitBoundary` mirrors for the `Effect` payload types (plugin-host.md §4.4).
//!
//! Slice PH7.3b1a: the ~12 nested payload records/enums the `effect` variant
//! (PH7.3b1b) composes — `Position`/`Range`/`Edit`/`EditDelta`/`AppliedEdit`,
//! the selection model (`Selection`/`SelectionSet`/`VisualMode`), the modal
//! model (`ModalState`/`VisualKind`/`SearchDirection`), `Register`, `YankKind`.
//! Each is pure data and its conversion is infallible, but still returns
//! `Result<_, String>` to satisfy the uniform [`WitBoundary`] contract.
//!
//! `SelectionSet` is reconstructed via `SelectionSet::from_parts` (added to
//! `lattice-protocol` for exactly this boundary-projection need — the
//! counterpart to its `all()` + `primary_index()` readers).

use std::path::PathBuf;

use crate::WitBoundary;
use crate::boundary::path_to_wit;
use crate::lattice::plugin_host::types::{
    AppliedEdit as WitAppliedEdit, ApplyEditPayload as WitApplyEditPayload,
    ApplyLayoutPayload as WitApplyLayoutPayload,
    CloseSessionDiffsPayload as WitCloseSessionDiffsPayload, ConfirmPayload as WitConfirmPayload,
    DescribeCommandPayload as WitDescribeCommandPayload, DiffsplitPayload as WitDiffsplitPayload,
    DisplayBufferPayload as WitDisplayBufferPayload, DisplayContent as WitDisplayContent,
    EchoLevel as WitEchoLevel, EchoPayload as WitEchoPayload, Edit as WitEdit,
    EditDelta as WitEditDelta, EditKind as WitEditKind, Effect as WitEffect,
    ExpandSnippetOverPayload as WitExpandSnippetOverPayload, FileAnchor as WitFileAnchor,
    FormOutcome as WitFormOutcome, FormSettledPayload as WitFormSettledPayload,
    LspRequest as WitLspRequest, ModalState as WitModalState,
    OpenBufferAtColumnPayload as WitOpenBufferAtColumnPayload,
    OpenBufferAtPayload as WitOpenBufferAtPayload, OpenBufferPayload as WitOpenBufferPayload,
    OpenPickerPayload as WitOpenPickerPayload, OpenPopupPayload as WitOpenPopupPayload,
    OpenPromptPayload as WitOpenPromptPayload,
    OpenSyntheticBufferPayload as WitOpenSyntheticBufferPayload,
    OpenTransientPayload as WitOpenTransientPayload, PopupFocus as WitPopupFocus,
    PopupPlacement as WitPopupPlacement, Position as WitPosition,
    PromptCompletion as WitPromptCompletion, QuitPayload as WitQuitPayload,
    QuitScope as WitQuitScope, Range as WitRange, Register as WitRegister,
    SearchDirection as WitSearchDirection, Selection as WitSelection,
    SelectionSet as WitSelectionSet, SetLspLogLevelPayload as WitSetLspLogLevelPayload,
    SetPlacementRulesPayload as WitSetPlacementRulesPayload,
    SpawnTerminalPayload as WitSpawnTerminalPayload, SubstitutePayload as WitSubstitutePayload,
    SubstituteScope as WitSubstituteScope, Utf16Pos as WitUtf16Pos, VisualKind as WitVisualKind,
    VisualMode as WitVisualMode, WriteToFilePayload as WitWriteToFilePayload,
    YankKind as WitYankKind, YankPayload as WitYankPayload,
};
use lattice_core::BufferId;
use lattice_core::buffer::AppliedEdit as NativeAppliedEdit;
use lattice_core::ui::popup::{
    PopupFocus as NativePopupFocus, PopupPlacement as NativePopupPlacement,
};
use lattice_grammar::app_effect::AppEffect as NativeAppEffect;
use lattice_grammar::args::Args as NativeArgs;
use lattice_grammar::effect::{
    EchoLevel as NativeEchoLevel, Effect as NativeEffect, LspRequest as NativeLspRequest,
    PromptCompletion as NativePromptCompletion, QuitScope as NativeQuitScope,
    SubstituteScope as NativeSubstituteScope, Utf16Pos as NativeUtf16Pos,
    YankKind as NativeYankKind,
};
use lattice_grammar::modal::{
    ModalState as NativeModalState, SearchDirection as NativeSearchDirection,
    VisualKind as NativeVisualKind,
};
use lattice_grammar::register::Register as NativeRegister;
use lattice_protocol::edit::{
    Edit as NativeEdit, EditDelta as NativeEditDelta, EditKind as NativeEditKind,
};
use lattice_protocol::position::{Position as NativePosition, Range as NativeRange};
use lattice_protocol::selection::{
    Selection as NativeSelection, SelectionSet as NativeSelectionSet,
    VisualMode as NativeVisualMode,
};

/// A synthetic buffer across the boundary, as `display-buffer` and a layout
/// pane both carry one.
pub(crate) fn synthetic_to_wit(
    buffer: &lattice_core::ui::display::SyntheticBuffer,
) -> WitOpenSyntheticBufferPayload {
    WitOpenSyntheticBufferPayload {
        name: buffer.name.clone(),
        mode_id: buffer.mode_id.clone(),
        content: buffer.content.clone(),
        cursor: buffer.cursor.map(|p| WitPosition {
            line: p.line,
            byte: p.byte,
        }),
        activate_minor: buffer.activate_minor.clone(),
    }
}

/// [`synthetic_to_wit`]'s inverse.
pub(crate) fn synthetic_from_wit(
    payload: WitOpenSyntheticBufferPayload,
) -> lattice_core::ui::display::SyntheticBuffer {
    lattice_core::ui::display::SyntheticBuffer {
        name: payload.name,
        mode_id: payload.mode_id,
        content: payload.content,
        cursor: payload.cursor.map(|p| NativePosition {
            line: p.line,
            byte: p.byte,
        }),
        activate_minor: payload.activate_minor,
    }
}

impl WitBoundary for NativePosition {
    type Wit = WitPosition;
    fn to_wit(&self) -> Result<WitPosition, String> {
        Ok(WitPosition {
            line: self.line,
            byte: self.byte,
        })
    }
    fn from_wit(w: WitPosition) -> Result<Self, String> {
        Ok(NativePosition {
            line: w.line,
            byte: w.byte,
        })
    }
}

impl WitBoundary for NativeRange {
    type Wit = WitRange;
    fn to_wit(&self) -> Result<WitRange, String> {
        Ok(WitRange {
            start: self.start.to_wit()?,
            end: self.end.to_wit()?,
        })
    }
    fn from_wit(w: WitRange) -> Result<Self, String> {
        Ok(NativeRange {
            start: NativePosition::from_wit(w.start)?,
            end: NativePosition::from_wit(w.end)?,
        })
    }
}

impl WitBoundary for NativeEditKind {
    type Wit = WitEditKind;
    fn to_wit(&self) -> Result<WitEditKind, String> {
        Ok(match self {
            NativeEditKind::Replace { text } => WitEditKind::Replace(text.clone()),
        })
    }
    fn from_wit(w: WitEditKind) -> Result<Self, String> {
        Ok(match w {
            WitEditKind::Replace(text) => NativeEditKind::Replace { text },
        })
    }
}

impl WitBoundary for NativeEdit {
    type Wit = WitEdit;
    fn to_wit(&self) -> Result<WitEdit, String> {
        Ok(WitEdit {
            range: self.range.to_wit()?,
            kind: self.kind.to_wit()?,
        })
    }
    fn from_wit(w: WitEdit) -> Result<Self, String> {
        Ok(NativeEdit {
            range: NativeRange::from_wit(w.range)?,
            kind: NativeEditKind::from_wit(w.kind)?,
        })
    }
}

impl WitBoundary for NativeEditDelta {
    type Wit = WitEditDelta;
    fn to_wit(&self) -> Result<WitEditDelta, String> {
        Ok(WitEditDelta {
            start_byte: self.start_byte,
            old_end_byte: self.old_end_byte,
            new_end_byte: self.new_end_byte,
            start_position: self.start_position.to_wit()?,
            old_end_position: self.old_end_position.to_wit()?,
            new_end_position: self.new_end_position.to_wit()?,
        })
    }
    fn from_wit(w: WitEditDelta) -> Result<Self, String> {
        Ok(NativeEditDelta {
            start_byte: w.start_byte,
            old_end_byte: w.old_end_byte,
            new_end_byte: w.new_end_byte,
            start_position: NativePosition::from_wit(w.start_position)?,
            old_end_position: NativePosition::from_wit(w.old_end_position)?,
            new_end_position: NativePosition::from_wit(w.new_end_position)?,
        })
    }
}

impl WitBoundary for NativeAppliedEdit {
    type Wit = WitAppliedEdit;
    fn to_wit(&self) -> Result<WitAppliedEdit, String> {
        Ok(WitAppliedEdit {
            original_range: self.original_range.to_wit()?,
            inserted_range: self.inserted_range.to_wit()?,
            replaced_text: self.replaced_text.clone(),
            inserted_text: self.inserted_text.clone(),
            delta: self.delta.to_wit()?,
        })
    }
    fn from_wit(w: WitAppliedEdit) -> Result<Self, String> {
        Ok(NativeAppliedEdit {
            original_range: NativeRange::from_wit(w.original_range)?,
            inserted_range: NativeRange::from_wit(w.inserted_range)?,
            replaced_text: w.replaced_text,
            inserted_text: w.inserted_text,
            delta: NativeEditDelta::from_wit(w.delta)?,
        })
    }
}

impl WitBoundary for NativeVisualMode {
    type Wit = WitVisualMode;
    fn to_wit(&self) -> Result<WitVisualMode, String> {
        Ok(match self {
            NativeVisualMode::Charwise => WitVisualMode::Charwise,
            NativeVisualMode::Linewise => WitVisualMode::Linewise,
            NativeVisualMode::Blockwise => WitVisualMode::Blockwise,
        })
    }
    fn from_wit(w: WitVisualMode) -> Result<Self, String> {
        Ok(match w {
            WitVisualMode::Charwise => NativeVisualMode::Charwise,
            WitVisualMode::Linewise => NativeVisualMode::Linewise,
            WitVisualMode::Blockwise => NativeVisualMode::Blockwise,
        })
    }
}

impl WitBoundary for NativeSelection {
    type Wit = WitSelection;
    fn to_wit(&self) -> Result<WitSelection, String> {
        Ok(WitSelection {
            anchor: self.anchor.to_wit()?,
            head: self.head.to_wit()?,
            visual: self.visual.map(|v| v.to_wit()).transpose()?,
        })
    }
    fn from_wit(w: WitSelection) -> Result<Self, String> {
        Ok(NativeSelection {
            anchor: NativePosition::from_wit(w.anchor)?,
            head: NativePosition::from_wit(w.head)?,
            visual: w.visual.map(NativeVisualMode::from_wit).transpose()?,
        })
    }
}

impl WitBoundary for NativeSelectionSet {
    type Wit = WitSelectionSet;
    fn to_wit(&self) -> Result<WitSelectionSet, String> {
        Ok(WitSelectionSet {
            selections: self
                .all()
                .iter()
                .map(WitBoundary::to_wit)
                .collect::<Result<Vec<_>, _>>()?,
            primary: self.primary_index() as u32,
        })
    }
    fn from_wit(w: WitSelectionSet) -> Result<Self, String> {
        let selections = w
            .selections
            .into_iter()
            .map(NativeSelection::from_wit)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(NativeSelectionSet::from_parts(
            selections,
            w.primary as usize,
        ))
    }
}

impl WitBoundary for NativeVisualKind {
    type Wit = WitVisualKind;
    fn to_wit(&self) -> Result<WitVisualKind, String> {
        Ok(match self {
            NativeVisualKind::Charwise => WitVisualKind::Charwise,
            NativeVisualKind::Linewise => WitVisualKind::Linewise,
            NativeVisualKind::Blockwise => WitVisualKind::Blockwise,
        })
    }
    fn from_wit(w: WitVisualKind) -> Result<Self, String> {
        Ok(match w {
            WitVisualKind::Charwise => NativeVisualKind::Charwise,
            WitVisualKind::Linewise => NativeVisualKind::Linewise,
            WitVisualKind::Blockwise => NativeVisualKind::Blockwise,
        })
    }
}

impl WitBoundary for NativeSearchDirection {
    type Wit = WitSearchDirection;
    fn to_wit(&self) -> Result<WitSearchDirection, String> {
        Ok(match self {
            NativeSearchDirection::Forward => WitSearchDirection::Forward,
            NativeSearchDirection::Backward => WitSearchDirection::Backward,
        })
    }
    fn from_wit(w: WitSearchDirection) -> Result<Self, String> {
        Ok(match w {
            WitSearchDirection::Forward => NativeSearchDirection::Forward,
            WitSearchDirection::Backward => NativeSearchDirection::Backward,
        })
    }
}

impl WitBoundary for NativeModalState {
    type Wit = WitModalState;
    fn to_wit(&self) -> Result<WitModalState, String> {
        Ok(match self {
            NativeModalState::Normal => WitModalState::Normal,
            NativeModalState::Insert => WitModalState::Insert,
            NativeModalState::Visual(k) => WitModalState::Visual(k.to_wit()?),
            NativeModalState::Select(k) => WitModalState::Select(k.to_wit()?),
            NativeModalState::OperatorPending => WitModalState::OperatorPending,
            NativeModalState::Command => WitModalState::Command,
            NativeModalState::Search(d) => WitModalState::Search(d.to_wit()?),
            NativeModalState::Replace => WitModalState::Replace,
            NativeModalState::Prompt => WitModalState::Prompt,
        })
    }
    fn from_wit(w: WitModalState) -> Result<Self, String> {
        Ok(match w {
            WitModalState::Normal => NativeModalState::Normal,
            WitModalState::Insert => NativeModalState::Insert,
            WitModalState::Visual(k) => NativeModalState::Visual(NativeVisualKind::from_wit(k)?),
            WitModalState::Select(k) => NativeModalState::Select(NativeVisualKind::from_wit(k)?),
            WitModalState::OperatorPending => NativeModalState::OperatorPending,
            WitModalState::Command => NativeModalState::Command,
            WitModalState::Search(d) => {
                NativeModalState::Search(NativeSearchDirection::from_wit(d)?)
            }
            WitModalState::Replace => NativeModalState::Replace,
            WitModalState::Prompt => NativeModalState::Prompt,
        })
    }
}

impl WitBoundary for NativeRegister {
    type Wit = WitRegister;
    fn to_wit(&self) -> Result<WitRegister, String> {
        Ok(match self {
            NativeRegister::Unnamed => WitRegister::Unnamed,
            NativeRegister::Named(c) => WitRegister::Named(*c),
            NativeRegister::System => WitRegister::System,
            NativeRegister::BlackHole => WitRegister::BlackHole,
            NativeRegister::Expression => WitRegister::Expression,
            NativeRegister::ReadOnly(c) => WitRegister::ReadOnly(*c),
            NativeRegister::Numbered(n) => WitRegister::Numbered(*n),
        })
    }
    fn from_wit(w: WitRegister) -> Result<Self, String> {
        Ok(match w {
            WitRegister::Unnamed => NativeRegister::Unnamed,
            WitRegister::Named(c) => NativeRegister::Named(c),
            WitRegister::System => NativeRegister::System,
            WitRegister::BlackHole => NativeRegister::BlackHole,
            WitRegister::Expression => NativeRegister::Expression,
            WitRegister::ReadOnly(c) => NativeRegister::ReadOnly(c),
            WitRegister::Numbered(n) => NativeRegister::Numbered(n),
        })
    }
}

impl WitBoundary for NativeYankKind {
    type Wit = WitYankKind;
    fn to_wit(&self) -> Result<WitYankKind, String> {
        Ok(match self {
            NativeYankKind::Charwise => WitYankKind::Charwise,
            NativeYankKind::Linewise => WitYankKind::Linewise,
            NativeYankKind::Blockwise => WitYankKind::Blockwise,
        })
    }
    fn from_wit(w: WitYankKind) -> Result<Self, String> {
        Ok(match w {
            WitYankKind::Charwise => NativeYankKind::Charwise,
            WitYankKind::Linewise => NativeYankKind::Linewise,
            WitYankKind::Blockwise => NativeYankKind::Blockwise,
        })
    }
}

// ---- The small `effect`-only helper enums/records (PH7.3b1b) ----

impl WitBoundary for NativeQuitScope {
    type Wit = WitQuitScope;
    fn to_wit(&self) -> Result<WitQuitScope, String> {
        Ok(match self {
            NativeQuitScope::Pane => WitQuitScope::Pane,
            NativeQuitScope::All => WitQuitScope::All,
        })
    }
    fn from_wit(w: WitQuitScope) -> Result<Self, String> {
        Ok(match w {
            WitQuitScope::Pane => NativeQuitScope::Pane,
            WitQuitScope::All => NativeQuitScope::All,
        })
    }
}

impl WitBoundary for NativeEchoLevel {
    type Wit = WitEchoLevel;
    fn to_wit(&self) -> Result<WitEchoLevel, String> {
        Ok(match self {
            NativeEchoLevel::Trace => WitEchoLevel::Trace,
            NativeEchoLevel::Debug => WitEchoLevel::Debug,
            NativeEchoLevel::Info => WitEchoLevel::Info,
            NativeEchoLevel::Warn => WitEchoLevel::Warn,
            NativeEchoLevel::Error => WitEchoLevel::Error,
        })
    }
    fn from_wit(w: WitEchoLevel) -> Result<Self, String> {
        Ok(match w {
            WitEchoLevel::Trace => NativeEchoLevel::Trace,
            WitEchoLevel::Debug => NativeEchoLevel::Debug,
            WitEchoLevel::Info => NativeEchoLevel::Info,
            WitEchoLevel::Warn => NativeEchoLevel::Warn,
            WitEchoLevel::Error => NativeEchoLevel::Error,
        })
    }
}

impl WitBoundary for NativeSubstituteScope {
    type Wit = WitSubstituteScope;
    fn to_wit(&self) -> Result<WitSubstituteScope, String> {
        Ok(match self {
            NativeSubstituteScope::CurrentLine => WitSubstituteScope::CurrentLine,
            NativeSubstituteScope::Whole => WitSubstituteScope::Whole,
            // A line run has no wire form yet: the WIT `substitute-scope`
            // is a two-case enum. Refused rather than widened to `Whole`,
            // which would substitute across lines nobody named.
            NativeSubstituteScope::Lines { .. } => {
                return Err(
                    "SubstituteScope::Lines (a `:5,10s` range) has no WIT form yet".to_string(),
                );
            }
        })
    }
    fn from_wit(w: WitSubstituteScope) -> Result<Self, String> {
        Ok(match w {
            WitSubstituteScope::CurrentLine => NativeSubstituteScope::CurrentLine,
            WitSubstituteScope::Whole => NativeSubstituteScope::Whole,
        })
    }
}

impl WitBoundary for NativeUtf16Pos {
    type Wit = WitUtf16Pos;
    fn to_wit(&self) -> Result<WitUtf16Pos, String> {
        Ok(WitUtf16Pos {
            line: self.line,
            col: self.col,
        })
    }
    fn from_wit(w: WitUtf16Pos) -> Result<Self, String> {
        Ok(NativeUtf16Pos {
            line: w.line,
            col: w.col,
        })
    }
}

impl WitBoundary for NativeLspRequest {
    type Wit = WitLspRequest;
    fn to_wit(&self) -> Result<WitLspRequest, String> {
        Ok(match self {
            NativeLspRequest::Hover => WitLspRequest::Hover,
            NativeLspRequest::Definition => WitLspRequest::Definition,
            NativeLspRequest::Declaration => WitLspRequest::Declaration,
            NativeLspRequest::TypeDefinition => WitLspRequest::TypeDefinition,
            NativeLspRequest::Implementation => WitLspRequest::Implementation,
            NativeLspRequest::References => WitLspRequest::References,
            NativeLspRequest::FollowLink => WitLspRequest::FollowLink,
            // LR.2: no WIT mirror yet. Adding one is a versioned
            // plugin-API change and deserves its own slice rather than
            // riding along with a host-side feature — the `BuryBuffer`
            // shape. Collapsing it to `References` would be lossy in
            // the direction that matters: the plugin would silently get
            // the picker when it asked for the editable view.
            NativeLspRequest::ReferencesView
            | NativeLspRequest::ReferencesViewRefresh
            | NativeLspRequest::ReferencesToErrorList => {
                return Err(
                    "LspRequest::ReferencesView (`:lsp-references`) has no WIT mirror yet; \
                     adding one is a versioned plugin-API change (lsp-architecture.md §17)"
                        .to_string(),
                );
            }
            // RF.3b: crosses as the `lsp-code-action` effect, which the
            // effect mapping matches before reaching here.
            NativeLspRequest::CodeActions { .. } => {
                return Err(
                    "LspRequest::CodeActions crosses as the `lsp-code-action` effect, \
                     not as an `lsp-request`"
                        .to_string(),
                );
            }
        })
    }
    fn from_wit(w: WitLspRequest) -> Result<Self, String> {
        Ok(match w {
            WitLspRequest::Hover => NativeLspRequest::Hover,
            WitLspRequest::Definition => NativeLspRequest::Definition,
            WitLspRequest::Declaration => NativeLspRequest::Declaration,
            WitLspRequest::TypeDefinition => NativeLspRequest::TypeDefinition,
            WitLspRequest::Implementation => NativeLspRequest::Implementation,
            WitLspRequest::References => NativeLspRequest::References,
            WitLspRequest::FollowLink => NativeLspRequest::FollowLink,
        })
    }
}

/// `Option<PathBuf>` → `option<string>` — each present path must be UTF-8
/// (§4.4); a non-UTF-8 path is a typed error, never lossy.
fn opt_path_to_wit(path: &Option<PathBuf>) -> Result<Option<String>, String> {
    path.as_ref().map(|p| path_to_wit(p)).transpose()
}

fn opt_path_from_wit(path: Option<String>) -> Option<PathBuf> {
    path.map(PathBuf::from)
}

// ---- `Effect` (§4.4): the whole closed enum crosses as `list<effect>` ----

impl WitBoundary for NativeEffect {
    /// `Effect` is *recursive* (`Many(Vec<Effect>)`), which WIT value types
    /// cannot express. The boundary crosses a **`list<effect>`** instead: a
    /// single effect is a one-element list, and `Many` (associative
    /// composition) is flattened. `from_wit` rebuilds `Many` when the list has
    /// more than one element; an empty list is `Effect::None`. A single-element
    /// `Many([x])` therefore normalises to `x` — a *semantic* identity, since
    /// `Many([x]) ≡ x`.
    type Wit = Vec<WitEffect>;

    fn to_wit(&self) -> Result<Vec<WitEffect>, String> {
        let mut out = Vec::new();
        flatten_effect(self, &mut out)?;
        Ok(out)
    }

    fn from_wit(wit: Vec<WitEffect>) -> Result<Self, String> {
        let mut effects = wit
            .into_iter()
            .map(effect_from_wit)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(if effects.is_empty() {
            NativeEffect::None
        } else if effects.len() == 1 {
            effects.remove(0)
        } else {
            NativeEffect::Many(effects)
        })
    }
}

/// Flatten `Many` (recursively — `Many` is associative) into a list of atoms.
/// A sub-effect that cannot cross (`Global`/`AppAction`) propagates its typed
/// error out of the whole conversion.
fn flatten_effect(e: &NativeEffect, out: &mut Vec<WitEffect>) -> Result<(), String> {
    match e {
        NativeEffect::Many(list) => {
            for sub in list {
                flatten_effect(sub, out)?;
            }
            Ok(())
        }
        atom => {
            out.push(effect_to_wit(atom)?);
            Ok(())
        }
    }
}

/// Map one non-`Many` `Effect` to its WIT mirror. `Global`/`AppAction` cross as
/// typed errors until their mirrors land (§4.1 / PH7.3b2); `Many` never reaches
/// here (flattened by [`flatten_effect`]) but is handled defensively.
fn effect_to_wit(e: &NativeEffect) -> Result<WitEffect, String> {
    Ok(match e {
        NativeEffect::None => WitEffect::None,
        NativeEffect::Declined => WitEffect::Declined,
        NativeEffect::Edits(edits) => WitEffect::Edits(
            edits
                .iter()
                .map(WitBoundary::to_wit)
                .collect::<Result<Vec<_>, _>>()?,
        ),
        NativeEffect::ApplyEdit {
            target,
            edit,
            cursor,
        } => WitEffect::ApplyEdit(WitApplyEditPayload {
            target: target.0,
            edit: edit.to_wit()?,
            cursor: cursor.as_ref().map(|p| p.to_wit()).transpose()?,
        }),
        NativeEffect::CursorMove(pos) => {
            let p = *pos;
            WitEffect::SelectionChange(
                NativeSelectionSet::single(NativeSelection {
                    anchor: p,
                    head: p,
                    visual: None,
                })
                .to_wit()?,
            )
        }
        // MG.18d: no WIT mirror yet, and the `CursorMove` fallback above
        // is NOT available to it — collapsing it to a selection would
        // drop the `target` buffer, which is the entire point of the
        // variant (an async producer's position is only meaningful in
        // the buffer it was computed in). A typed error keeps that
        // loud; the mirror lands with the WIT buffer-handle work.
        NativeEffect::CursorMoveIn { .. } => {
            return Err(
                "Effect::CursorMoveIn addresses a BufferId; it crosses with the buffer-handle \
                 mirror, and must not degrade to a target-less cursor move"
                    .to_string(),
            );
        }
        // The jump list's own landing, not plugin vocabulary: a plugin walks
        // the jump list with `AppEffect::JumpHistoryBack` / `Forward`, and
        // `ShowJump` addresses a BufferId the boundary has no handle for.
        NativeEffect::ShowJump { .. } | NativeEffect::ViewBack => {
            return Err(
                "Effect::ShowJump / ViewBack are the jump list's landing; a plugin walks the \
                 jump list with AppEffect::JumpHistoryBack / JumpHistoryForward"
                    .to_string(),
            );
        }
        NativeEffect::WriteToFile {
            path,
            anchor,
            text,
            cut,
            create_parents,
            save,
        } => WitEffect::WriteToFile(WitWriteToFilePayload {
            // Lossy only for a non-UTF-8 path, which cannot cross a WIT
            // `string` at all — refused rather than mangled, so a guest never
            // receives a path that names a different file than the host meant.
            path: path
                .to_str()
                .ok_or_else(|| {
                    format!("Effect::WriteToFile path is not UTF-8: {}", path.display())
                })?
                .to_string(),
            anchor: anchor_to_wit(*anchor),
            text: text.clone(),
            cut: cut.as_ref().map(|r| r.to_wit()).transpose()?,
            create_parents: *create_parents,
            save: *save,
        }),
        NativeEffect::SelectionChange(set) => WitEffect::SelectionChange(set.to_wit()?),
        NativeEffect::Yank {
            register,
            content,
            kind,
            explicit_yank,
        } => WitEffect::Yank(WitYankPayload {
            register: register.to_wit()?,
            content: content.clone(),
            kind: kind.to_wit()?,
            explicit_yank: *explicit_yank,
        }),
        NativeEffect::EnterMode(state) => WitEffect::EnterMode(state.to_wit()?),
        NativeEffect::SaveBuffer { path } => WitEffect::SaveBuffer(opt_path_to_wit(path)?),
        // WE.4: no WIT mirror yet; adding one is a versioned plugin-API
        // change and gets its own slice.
        NativeEffect::SaveAllBuffers => {
            return Err("Effect::SaveAllBuffers (`:wa`) has no WIT mirror yet".to_string());
        }
        NativeEffect::Form(outcome) => WitEffect::Form(form_outcome_to_wit(*outcome)),
        NativeEffect::FormSettled { buffer, outcome } => {
            WitEffect::FormSettled(WitFormSettledPayload {
                buffer: buffer.0,
                outcome: form_outcome_to_wit(*outcome),
            })
        }
        // `C-c C-c`'s own effect, produced by `form-mode`'s native action. A
        // plugin's submit is the command its form declares; it never needs to
        // raise this.
        NativeEffect::FormSubmit => {
            return Err(
                "Effect::FormSubmit is form-mode's own chord effect; a plugin declares its \
                 submit on its form-spec instead"
                    .to_string(),
            );
        }
        // `C-c C-k`'s own effect, produced by `form-mode`'s native action. A
        // plugin's discard is the cleanup its form declares, which reports
        // `form(..)` like a submit; it never needs to raise this.
        NativeEffect::FormDiscard => {
            return Err(
                "Effect::FormDiscard is form-mode's own chord effect; a plugin declares a \
                 discard cleanup on its form-spec instead"
                    .to_string(),
            );
        }
        NativeEffect::QuitEditor { force, scope } => WitEffect::QuitEditor(WitQuitPayload {
            force: *force,
            scope: scope.to_wit()?,
        }),
        NativeEffect::OpenBuffer { path, force } => WitEffect::OpenBuffer(WitOpenBufferPayload {
            path: opt_path_to_wit(path)?,
            force: *force,
        }),
        NativeEffect::OpenBufferAt {
            path,
            position,
            force,
            content,
            activate_minor,
        } => WitEffect::OpenBufferAt(WitOpenBufferAtPayload {
            path: opt_path_to_wit(path)?,
            position: position.to_wit()?,
            force: *force,
            content: content.clone(),
            activate_minor: activate_minor.clone(),
        }),
        NativeEffect::OpenExternalUri { uri } => WitEffect::OpenExternalUri(uri.clone()),
        NativeEffect::OpenBufferAtColumn {
            path,
            column,
            force,
        } => WitEffect::OpenBufferAtColumn(WitOpenBufferAtColumnPayload {
            path: opt_path_to_wit(path)?,
            column: column.map(|c| c.to_wit()).transpose()?,
            force: *force,
        }),
        NativeEffect::SpawnTerminal {
            cwd,
            cmd_line,
            env,
            activate_minor,
        } => WitEffect::SpawnTerminal(WitSpawnTerminalPayload {
            cwd: opt_path_to_wit(cwd)?,
            cmd_line: cmd_line.clone(),
            env: env.clone(),
            activate_minor: activate_minor.clone(),
        }),
        NativeEffect::TerminalInput(bytes) => WitEffect::TerminalInput(bytes.clone()),
        NativeEffect::SetOption { spec } => WitEffect::SetOption(spec.clone()),
        NativeEffect::SetLocalOption { spec } => WitEffect::SetLocalOption(spec.clone()),
        NativeEffect::SetGlobalOption { spec } => WitEffect::SetGlobalOption(spec.clone()),
        NativeEffect::ClearSearchHighlight => WitEffect::ClearSearchHighlight,
        NativeEffect::SetColorscheme(name) => WitEffect::SetColorscheme(name.clone()),
        NativeEffect::Echo { level, text } => WitEffect::Echo(WitEchoPayload {
            level: level.to_wit()?,
            text: text.clone(),
        }),
        NativeEffect::ShowDiagnosticsPopup { lines } => {
            WitEffect::ShowDiagnosticsPopup(lines.clone())
        }
        // RF.3b: the whole request crosses, filter, range and fallback
        // included. `:'<,'>` (`on_selection`) does not: an ex-command from
        // a plugin cannot see the selection (refactor.md §8), so the flag
        // stays native and is refused rather than dropped.
        NativeEffect::Lsp(NativeLspRequest::CodeActions {
            on_selection: true, ..
        }) => {
            return Err(
                "LspRequest::CodeActions { on_selection: true } (`:'<,'>lsp-code-action`) has \
                 no WIT form; a plugin passes the range instead (refactor.md §8)"
                    .to_string(),
            );
        }
        NativeEffect::Lsp(NativeLspRequest::CodeActions {
            only,
            on_selection: false,
            range,
            otherwise,
        }) => WitEffect::LspCodeAction(crate::lattice::plugin_host::types::CodeActionRequest {
            only: only.map(code_action_kind_to_wit),
            range: range.map(|r| r.to_wit()).transpose()?,
            otherwise: otherwise
                .as_ref()
                .map(|c| {
                    Ok::<_, String>(crate::lattice::plugin_host::types::CommandRef {
                        id: c.id.clone(),
                        args: c.args.to_wit()?,
                    })
                })
                .transpose()?,
        }),
        NativeEffect::Lsp(req) => WitEffect::Lsp(req.to_wit()?),
        NativeEffect::EchoRegisters => WitEffect::EchoRegisters,
        NativeEffect::EchoMarks => WitEffect::EchoMarks,
        NativeEffect::Substitute {
            scope,
            pattern,
            replacement,
            global,
        } => WitEffect::Substitute(WitSubstitutePayload {
            scope: scope.to_wit()?,
            pattern: pattern.clone(),
            replacement: replacement.clone(),
            global: *global,
        }),
        NativeEffect::Global { .. } => {
            return Err(
                "Effect::Global carries a Box<CommandInvocation>; it crosses with the \
                        command mirror (fragment §4.1)"
                    .to_string(),
            );
        }
        NativeEffect::DeleteCurrentLine => WitEffect::DeleteCurrentLine,
        NativeEffect::FilterLines { .. } => {
            return Err(
                "Effect::FilterLines runs a subprocess; it has no WIT form, and a plugin \
                 does not gain that capability by returning an effect"
                    .to_string(),
            );
        }
        NativeEffect::DescribeCommand { name, anchor } => {
            WitEffect::DescribeCommand(WitDescribeCommandPayload {
                name: name.clone(),
                anchor: anchor.clone(),
            })
        }
        NativeEffect::DescribeBuffer => WitEffect::DescribeBuffer,
        NativeEffect::Apropos { pattern } => WitEffect::Apropos(pattern.clone()),
        NativeEffect::DescribeKey { chord } => WitEffect::DescribeKey(chord.clone()),
        NativeEffect::ListKeymap => WitEffect::ListKeymap,
        NativeEffect::BufferNext => WitEffect::BufferNext,
        NativeEffect::BufferPrev => WitEffect::BufferPrev,
        NativeEffect::ListBuffers => WitEffect::ListBuffers,
        NativeEffect::OpenBufferPicker => WitEffect::OpenBufferPicker,
        NativeEffect::OpenPicker {
            source,
            args,
            root,
            fill_action,
            query,
        } => WitEffect::OpenPicker(WitOpenPickerPayload {
            source: source.clone(),
            args: args.clone(),
            root: opt_path_to_wit(root)?,
            fill_action: fill_action.clone(),
            query: query.clone(),
        }),
        NativeEffect::BufferDelete { force } => WitEffect::BufferDelete(*force),
        NativeEffect::FocusBuffer(id) => WitEffect::FocusBuffer(*id),
        NativeEffect::InvokeCommand { id, args } => {
            WitEffect::InvokeCommand(crate::lattice::plugin_host::types::CommandRef {
                id: id.clone(),
                args: args.to_wit()?,
            })
        }
        NativeEffect::TrackRange {
            target,
            id,
            range,
            element,
        } => WitEffect::TrackRange(crate::lattice::plugin_host::types::TrackRangePayload {
            target: target.0,
            id: crate::effect_authorizer::guest_range_id(*id),
            range: range.to_wit()?,
            element: element.clone(),
        }),
        NativeEffect::UntrackRange { target, id } => {
            WitEffect::UntrackRange(crate::lattice::plugin_host::types::UntrackRangePayload {
                target: target.0,
                id: crate::effect_authorizer::guest_range_id(*id),
            })
        }
        NativeEffect::OpenFileTree { root } => WitEffect::OpenFileTree(opt_path_to_wit(root)?),
        NativeEffect::CloseFileTree => WitEffect::CloseFileTree,
        NativeEffect::OpenOil { dir } => WitEffect::OpenOil(opt_path_to_wit(dir)?),
        NativeEffect::DescribeOption { name } => WitEffect::DescribeOption(name.clone()),
        NativeEffect::DescribeElement { name } => WitEffect::DescribeElement(name.clone()),
        NativeEffect::ListOptions => WitEffect::ListOptions,
        NativeEffect::DescribePluginApi { seam } => WitEffect::DescribePluginApi(seam.clone()),
        NativeEffect::ListPluginApis => WitEffect::ListPluginApis,
        NativeEffect::ExportPluginApi { format } => WitEffect::ExportPluginApi(format.clone()),
        NativeEffect::ListCommands => WitEffect::ListCommands,
        NativeEffect::DescribePlugin { name } => WitEffect::DescribePlugin(name.clone()),
        NativeEffect::ListPlugins => WitEffect::ListPlugins,
        NativeEffect::OpenHover { markdown } => WitEffect::OpenHover(markdown.clone()),
        NativeEffect::DismissPopup => WitEffect::DismissPopup,
        NativeEffect::DismissPopupNamed { name } => WitEffect::DismissPopupNamed(name.clone()),
        // Same pending-mirror shape as `BuryBuffer`, and for the same reason:
        // a WIT variant is a versioned plugin-API change with its own slice.
        NativeEffect::KillBuffer => {
            return Err(
                "Effect::KillBuffer has no WIT mirror yet — native-only until the \
                 plugin-API slice adds it"
                    .to_string(),
            );
        }
        NativeEffect::BuryBuffer => {
            // No WIT mirror yet. Adding one is a versioned plugin-API
            // change and deserves its own slice rather than riding
            // along with a bug fix; the native modes that need it
            // (magit's `q`) reach it directly. Same typed-error shape
            // `Effect::Global` uses while its mirror is pending.
            return Err(
                "Effect::BuryBuffer has no WIT mirror yet — native-only until the \
                 plugin-API slice adds it"
                    .to_string(),
            );
        }
        NativeEffect::OpenPopup {
            name,
            mode_id,
            placement,
            focus,
        } => WitEffect::OpenPopup(WitOpenPopupPayload {
            name: name.clone(),
            mode_id: mode_id.clone(),
            placement: match placement {
                NativePopupPlacement::Centered => WitPopupPlacement::Centered,
                NativePopupPlacement::CursorAnchored => WitPopupPlacement::CursorAnchored,
                NativePopupPlacement::MinibufferBand => WitPopupPlacement::MinibufferBand,
            },
            focus: match focus {
                NativePopupFocus::Steal => WitPopupFocus::Steal,
                NativePopupFocus::Passive => WitPopupFocus::Passive,
            },
        }),
        NativeEffect::OpenHelpTopic { topic } => WitEffect::OpenHelpTopic(topic.clone()),
        NativeEffect::ListDiagnostics => WitEffect::ListDiagnostics,
        NativeEffect::NextDiagnostic => WitEffect::NextDiagnostic,
        NativeEffect::PrevDiagnostic => WitEffect::PrevDiagnostic,
        NativeEffect::OpenLspLog { server_id } => WitEffect::OpenLspLog(server_id.clone()),
        NativeEffect::OpenMessages => WitEffect::OpenMessages,
        NativeEffect::OpenDashboard => WitEffect::OpenDashboard,
        NativeEffect::ToggleLspTrace { server_id } => WitEffect::ToggleLspTrace(server_id.clone()),
        NativeEffect::OpenLspTraceLog { server_id } => {
            WitEffect::OpenLspTraceLog(server_id.clone())
        }
        NativeEffect::LspStatus => WitEffect::LspStatus,
        // EP.4: `:lsp-diagnostics-to-error-list` writes core error
        // state from a native subsystem, exactly like
        // `AppEffect::SetErrorList` — whose plugin surface is
        // deliberately refused pending the plugin host. Same treatment
        // here: typed error, never lossy.
        NativeEffect::LspDiagnosticsToErrorList => {
            return Err(
                "Effect::LspDiagnosticsToErrorList feeds core error state from the native LSP \
                 subsystem; its plugin (WIT) surface is deferred with AppEffect::SetErrorList \
                 (error-list.md §3.2)"
                    .to_string(),
            );
        }
        NativeEffect::LspServerLogListing => WitEffect::LspServerLogListing,
        NativeEffect::LspRestart { server_id } => WitEffect::LspRestart(server_id.clone()),
        NativeEffect::LspProgressCancel { server_id } => {
            WitEffect::LspProgressCancel(server_id.clone())
        }
        NativeEffect::LspExpandRegion => WitEffect::LspExpandRegion,
        NativeEffect::LspShrinkRegion => WitEffect::LspShrinkRegion,
        NativeEffect::SetLspLogLevel { server_id, level } => {
            WitEffect::SetLspLogLevel(WitSetLspLogLevelPayload {
                server_id: server_id.clone(),
                level: level.clone(),
            })
        }
        NativeEffect::LspLogClear { server_id } => WitEffect::LspLogClear(server_id.clone()),
        NativeEffect::LspDocumentSymbol => WitEffect::LspDocumentSymbol,
        NativeEffect::LspWorkspaceSymbol { query } => WitEffect::LspWorkspaceSymbol(query.clone()),
        NativeEffect::LspIncomingCalls => WitEffect::LspIncomingCalls,
        NativeEffect::LspOutgoingCalls => WitEffect::LspOutgoingCalls,
        NativeEffect::LspSupertypes => WitEffect::LspSupertypes,
        NativeEffect::LspSubtypes => WitEffect::LspSubtypes,
        NativeEffect::LspMoniker => WitEffect::LspMoniker,
        NativeEffect::LspCodeLens => WitEffect::LspCodeLens,
        NativeEffect::LspColorPresentation => WitEffect::LspColorPresentation,
        // IN.8b: `:format` has no WIT mirror yet -- the plugin
        // effect surface is versioned, and adding a variant is an API
        // change that belongs with the next WIT revision rather than
        // smuggled into an editor slice. A plugin cannot request it
        // until then; nothing existing regresses.
        NativeEffect::Format => {
            return Err("Effect::Format has no WIT mirror yet (IN.8b)".to_string());
        }
        NativeEffect::LspFormat => WitEffect::LspFormat,
        NativeEffect::LspFormatRange => WitEffect::LspFormatRange,
        NativeEffect::LspSignatureHelp => WitEffect::LspSignatureHelp,
        NativeEffect::LspComplete => WitEffect::LspComplete,
        NativeEffect::LspRename { new_name } => WitEffect::LspRename(new_name.clone()),
        NativeEffect::ExpandSnippet { replace_range } => {
            WitEffect::ExpandSnippet(replace_range.to_wit()?)
        }
        // SI.10 (plugin API 0.4.0).
        NativeEffect::ExpandSnippetOver { snippet, range } => {
            WitEffect::ExpandSnippetOver(WitExpandSnippetOverPayload {
                snippet: snippet.clone(),
                range: range.to_wit()?,
            })
        }
        NativeEffect::InsertSnippet { range, body } => {
            WitEffect::InsertSnippet(crate::lattice::plugin_host::types::InsertSnippetPayload {
                range: range.to_wit()?,
                body: body.clone(),
            })
        }
        NativeEffect::ReloadSnippets => WitEffect::ReloadSnippets,
        NativeEffect::DescribeEvents => WitEffect::DescribeEvents,
        NativeEffect::DescribeDiff => WitEffect::DescribeDiff,
        NativeEffect::DiffOpen => WitEffect::DiffOpen,
        NativeEffect::DiffOff { force } => WitEffect::DiffOff(*force),
        NativeEffect::Diffthis => WitEffect::Diffthis,
        NativeEffect::Diffsplit { path, remote } => WitEffect::Diffsplit(WitDiffsplitPayload {
            path: path_to_wit(path)?,
            remote: opt_path_to_wit(remote)?,
        }),
        NativeEffect::DiffGetCmd { target } => WitEffect::DiffGetCmd(*target),
        NativeEffect::DiffPutCmd { target } => WitEffect::DiffPutCmd(*target),
        NativeEffect::DiffAccept => WitEffect::DiffAccept,
        NativeEffect::DiffReject => WitEffect::DiffReject,
        NativeEffect::DiffAcceptAll => WitEffect::DiffAcceptAll,
        NativeEffect::DiffRejectAll => WitEffect::DiffRejectAll,
        NativeEffect::CloseSessionDiffs {
            origin_session,
            tab_name,
        } => WitEffect::CloseSessionDiffs(WitCloseSessionDiffsPayload {
            origin_session: *origin_session,
            tab_name: tab_name.clone(),
        }),
        NativeEffect::CloseAllSessionDiffs { origin_session } => {
            WitEffect::CloseAllSessionDiffs(*origin_session)
        }
        NativeEffect::NextHunk => WitEffect::NextHunk,
        NativeEffect::PrevHunk => WitEffect::PrevHunk,
        NativeEffect::DescribeEvent { name } => WitEffect::DescribeEvent(name.clone()),
        NativeEffect::ListModes => WitEffect::ListModes,
        NativeEffect::DescribeMode { name } => WitEffect::DescribeMode(name.clone()),
        NativeEffect::DescribeActiveModes => WitEffect::DescribeActiveModes,
        NativeEffect::DescribeActiveBindings => WitEffect::DescribeActiveBindings,
        NativeEffect::DescribeOptionResolution { name } => {
            WitEffect::DescribeOptionResolution(name.clone())
        }
        NativeEffect::Customize { name } => WitEffect::Customize(name.clone()),
        NativeEffect::Tutor { lesson } => WitEffect::Tutor(*lesson),
        NativeEffect::ToggleMode { mode_name } => WitEffect::ToggleMode(mode_name.clone()),
        // PH7.3b2: the AppEffect mirror landed — AppAction now crosses (a
        // NarrowTrigger-carrying AppEffect still propagates its typed error).
        NativeEffect::AppAction(app) => WitEffect::AppAction(app.to_wit()?),
        NativeEffect::RecordJump => WitEffect::RecordJump,
        // Host-only ex-commands (no WIT mirror; plugins never see them).
        // CM.8: `:clist` — the error picker is a host-only surface.
        // IX.3: `confirm` has a mirror now — it no longer joins the
        // silently-dropped group below.
        NativeEffect::Confirm {
            prompt,
            yes_action,
            no_action,
            args,
        } => WitEffect::Confirm(WitConfirmPayload {
            prompt: prompt.clone(),
            yes_action: yes_action.clone(),
            no_action: no_action.clone(),
            args: args.to_wit()?,
        }),
        // IX.4: no WIT mirror yet — a **typed error**, not `None`.
        //
        // `None` is a lie with the same shape as success: the effect
        // arrives as "do nothing" and no one is told. `Effect::Global`
        // set the precedent of failing loudly instead, and these follow
        // it. `open-transient` and `open-prompt` are the two that most
        // want mirrors (a plugin that cannot prompt cannot collect
        // input at all) — IX.5 / IX.6.
        NativeEffect::OpenPrompt {
            prompt,
            initial,
            on_submit_action,
            buffer_name,
            completion,
        } => WitEffect::OpenPrompt(WitOpenPromptPayload {
            prompt: prompt.clone(),
            initial: initial.clone(),
            on_submit_action: on_submit_action.clone(),
            buffer_name: buffer_name.clone(),
            completion: completion.as_deref().map(|c| WitPromptCompletion {
                values: c.values.clone(),
                separators: c.separators.clone(),
            }),
        }),
        NativeEffect::OpenTransient { source, args } => {
            WitEffect::OpenTransient(WitOpenTransientPayload {
                source: source.clone(),
                args: args.to_wit()?,
            })
        }
        // Host-only surfaces: `:cd` / `:pwd` act on the editor process,
        // and `:clist`'s error picker is a host-owned view. They are not
        // blocked on a mirror so much as unmapped by intent; the error
        // still names them rather than pretending they crossed.
        NativeEffect::ChangeDir(_) => {
            return Err(
                "Effect::ChangeDir is host-only (`:cd` acts on the editor process)".to_string(),
            );
        }
        NativeEffect::PrintWorkingDir => {
            return Err("Effect::PrintWorkingDir is host-only (`:pwd`)".to_string());
        }
        // PR.2: host-only by intent, not pending a mirror. A plugin that
        // wants the project root reads it directly through the
        // `project` import (PR.6) rather than echoing it into the
        // host's message line.
        NativeEffect::PrintProjectRoot => {
            return Err("Effect::PrintProjectRoot is host-only (`:project-root`)".to_string());
        }
        NativeEffect::ListErrors => {
            return Err(
                "Effect::ListErrors is host-only (`:clist` opens a host-owned picker)".to_string(),
            );
        }
        // Host-only by intent: it follows a link in the host's per-buffer
        // help link table, which a plugin has no view of. A plugin opens
        // help by topic (`OpenHelpTopic`).
        NativeEffect::FollowHelpLink => {
            return Err(
                "Effect::FollowHelpLink is host-only (it reads the host's help link table)"
                    .to_string(),
            );
        }
        NativeEffect::OpenAiLog { session } => WitEffect::OpenAiLog(session.clone()),
        NativeEffect::OpenSyntheticBuffer { name, mode_id, .. } => {
            WitEffect::OpenSyntheticBuffer(WitOpenSyntheticBufferPayload {
                name: name.clone(),
                mode_id: mode_id.clone(),
                // OC.7a: host→guest carries only what a guest could act on.
                // These three are what a GUEST sends; a native emitter's
                // values have no guest-side meaning, so they cross as `none`
                // rather than as a shape the guest cannot use.
                content: None,
                cursor: None,
                activate_minor: None,
            })
        }
        // MG.50: no WIT mirror yet. Native-only, like `Global` /
        // `AppAction` — magit is the only emitter and it is a native
        // crate. A plugin that wants "open a synthetic buffer at a
        // line" gets a typed error naming the gap rather than a silently
        // dropped position, which is the failure mode the mirror-less
        // variants are deliberately loud about.
        // Native-only: only the loader's own `:reload-config` emits it. A
        // plugin reloading the user's configuration would be overriding the
        // user's choice of when their config changes.
        NativeEffect::ReloadConfig => {
            return Err("Effect::ReloadConfig has no WIT mirror \
                        (only `:reload-config` emits it)"
                .to_string());
        }
        NativeEffect::OpenSyntheticBufferAt { .. } => {
            return Err("Effect::OpenSyntheticBufferAt has no WIT mirror yet \
                        (native emitters only; add a payload to wit/types.wit \
                        when a plugin needs it)"
                .to_string());
        }
        // Native-only: `diff-mode`'s `dq` and `:diff-close` are the emitters.
        NativeEffect::DiffClose { .. } => {
            return Err("Effect::DiffClose has no WIT mirror yet \
                        (native emitters only; add a payload to wit/types.wit \
                        when a plugin needs to close a diff)"
                .to_string());
        }
        // 3W.3: native-only, like `OpenSyntheticBufferAt` — magit is the
        // only emitter. It names buffers the emitter opened, and a plugin
        // that wants to lay out a conflict is a deliberate WIT addition.
        NativeEffect::DiffResolve { .. } => {
            return Err("Effect::DiffResolve has no WIT mirror yet \
                        (native emitters only; add a payload to wit/types.wit \
                        when a plugin needs to open a conflict for resolution)"
                .to_string());
        }
        // LM.0: host/peer-only by intent. Opening in a split/vsplit/tab is
        // pane geometry the host owns; a plugin that wants it is a deliberate
        // future WIT addition, not a silent drop. Loud like the other
        // mirror-less variants.
        NativeEffect::OpenInTarget { .. } => {
            return Err("Effect::OpenInTarget has no WIT mirror yet \
                        (host-only pane targeting; add a payload to wit/types.wit \
                        when a plugin needs to open in a split)"
                .to_string());
        }
        // LM.2: host-only in-place listing re-list / toggle. A plugin
        // that wants to drive an oil re-list or a tree toggle is a
        // deliberate future WIT addition, not a silent drop.
        NativeEffect::OilNavigate { .. } => {
            return Err("Effect::OilNavigate has no WIT mirror yet \
                        (host-only oil re-list)"
                .to_string());
        }
        // LS.4: a listing source is registered natively (magit's git
        // trees); a plugin naming one is a deliberate future WIT addition.
        NativeEffect::OpenOilSource { .. } => {
            return Err("Effect::OpenOilSource has no WIT mirror yet \
                        (host-only oil listing from a registered source)"
                .to_string());
        }
        NativeEffect::DisplayBuffer {
            content,
            source,
            placement,
        } => WitEffect::DisplayBuffer(WitDisplayBufferPayload {
            content: match content.as_ref() {
                lattice_core::ui::display::DisplayContent::File(path) => {
                    WitDisplayContent::File(path.to_string_lossy().into_owned())
                }
                lattice_core::ui::display::DisplayContent::Synthetic(buffer) => {
                    WitDisplayContent::Synthetic(synthetic_to_wit(buffer))
                }
            },
            placement: crate::boundary_layout::placement_to_wit(*placement)?,
            source: (source.as_str() != PLUGIN_DISPLAY_SOURCE).then(|| source.as_str().to_string()),
        }),
        NativeEffect::ApplyLayout {
            spec,
            target,
            if_unchanged,
        } => WitEffect::ApplyLayout(WitApplyLayoutPayload {
            tabs: crate::boundary_layout::layout_to_wit(spec)?,
            target: crate::boundary_layout::apply_target_to_wit(*target),
            if_unchanged: if_unchanged.map(|v| crate::lattice::plugin_host::types::TabVersion {
                tab: v.tab.0,
                shape: v.shape,
            }),
        }),
        NativeEffect::SetPlacementRules { tier, rules, .. } => {
            WitEffect::SetPlacementRules(WitSetPlacementRulesPayload {
                tier: crate::boundary_layout::rule_tier_to_wit(tier)?,
                rules: rules
                    .iter()
                    .map(crate::boundary_layout::rule_to_wit)
                    .collect::<Result<_, _>>()?,
            })
        }
        NativeEffect::WithdrawPlacementRules { .. } => {
            return Err(
                "Effect::WithdrawPlacementRules is the host's own (a plugin's \
                        rules go when it unloads)"
                    .to_string(),
            );
        }
        NativeEffect::InTarget { .. } => {
            return Err("Effect::InTarget has no WIT mirror yet \
                        (host-only pane targeting, like OpenInTarget)"
                .to_string());
        }
        NativeEffect::FileTreeToggle { .. } => {
            return Err("Effect::FileTreeToggle has no WIT mirror yet \
                        (host-only file-tree expand/collapse)"
                .to_string());
        }
        NativeEffect::Many(_) => {
            return Err(
                "Effect::Many is flattened to list<effect> at the boundary and must not \
                        reach effect_to_wit"
                    .to_string(),
            );
        }
    })
}

/// Map one WIT `effect` mirror back to native. There is no `Many` arm (it is a
/// list-level concept), so this is a flat, total mapping over the ~101 arms.
/// XF.4: `FileAnchor` crosses as data with no host state behind it, so the
/// two directions are a plain mapping rather than a `WitBoundary` impl.
fn anchor_to_wit(a: lattice_grammar::FileAnchor) -> WitFileAnchor {
    match a {
        lattice_grammar::FileAnchor::End => WitFileAnchor::End,
        lattice_grammar::FileAnchor::Start => WitFileAnchor::Start,
        lattice_grammar::FileAnchor::Line(n) => WitFileAnchor::Line(n),
        lattice_grammar::FileAnchor::Whole => WitFileAnchor::Whole,
    }
}

fn anchor_from_wit(a: WitFileAnchor) -> lattice_grammar::FileAnchor {
    match a {
        WitFileAnchor::End => lattice_grammar::FileAnchor::End,
        WitFileAnchor::Start => lattice_grammar::FileAnchor::Start,
        WitFileAnchor::Line(n) => lattice_grammar::FileAnchor::Line(n),
        WitFileAnchor::Whole => lattice_grammar::FileAnchor::Whole,
    }
}

fn effect_from_wit(w: WitEffect) -> Result<NativeEffect, String> {
    Ok(match w {
        WitEffect::None => NativeEffect::None,
        WitEffect::Declined => NativeEffect::Declined,
        WitEffect::Edits(edits) => NativeEffect::Edits(
            edits
                .into_iter()
                .map(NativeAppliedEdit::from_wit)
                .collect::<Result<Vec<_>, _>>()?,
        ),
        // XF.4: a guest-returned cross-file write. Converted here; AUTHORISED
        // by `EffectAuthorizer` in the trampoline, which is the only place
        // that still knows which plugin this came from.
        WitEffect::WriteToFile(p) => NativeEffect::WriteToFile {
            path: std::path::PathBuf::from(p.path),
            anchor: anchor_from_wit(p.anchor),
            text: p.text,
            cut: p.cut.map(NativeRange::from_wit).transpose()?,
            create_parents: p.create_parents,
            save: p.save,
        },
        WitEffect::ApplyEdit(p) => NativeEffect::ApplyEdit {
            target: BufferId(p.target),
            edit: NativeEdit::from_wit(p.edit)?,
            cursor: p.cursor.map(NativePosition::from_wit).transpose()?,
        },
        WitEffect::SelectionChange(set) => {
            NativeEffect::SelectionChange(NativeSelectionSet::from_wit(set)?)
        }
        WitEffect::CursorMove(pos) => NativeEffect::CursorMove(NativePosition::from_wit(pos)?),
        // IX.3: a guest asks the user a yes/no question. The host
        // resolves `yes_action` through the command registry when the
        // answer comes back, so a plugin confirms its own registered
        // action by name exactly as a native mode does.
        WitEffect::Confirm(p) => NativeEffect::Confirm {
            prompt: p.prompt,
            yes_action: p.yes_action,
            no_action: p.no_action,
            args: NativeArgs::from_wit(p.args)?,
        },
        // IX.5: a guest asks for a line of text. The submitted value
        // reaches the action through its context's `prompt_value`, so
        // nothing about the payload needs to carry it back.
        WitEffect::OpenTransient(p) => NativeEffect::OpenTransient {
            source: p.source,
            args: lattice_grammar::Args::from_wit(p.args)?,
        },
        WitEffect::OpenPrompt(p) => NativeEffect::OpenPrompt {
            prompt: p.prompt,
            initial: p.initial,
            on_submit_action: p.on_submit_action,
            buffer_name: p.buffer_name,
            completion: p.completion.map(|c| {
                Box::new(NativePromptCompletion {
                    values: c.values,
                    separators: c.separators,
                })
            }),
        },
        WitEffect::Yank(p) => NativeEffect::Yank {
            register: NativeRegister::from_wit(p.register)?,
            content: p.content,
            kind: NativeYankKind::from_wit(p.kind)?,
            explicit_yank: p.explicit_yank,
        },
        WitEffect::EnterMode(state) => NativeEffect::EnterMode(NativeModalState::from_wit(state)?),
        WitEffect::SaveBuffer(path) => NativeEffect::SaveBuffer {
            path: opt_path_from_wit(path),
        },
        WitEffect::QuitEditor(p) => NativeEffect::QuitEditor {
            force: p.force,
            scope: NativeQuitScope::from_wit(p.scope)?,
        },
        WitEffect::OpenBuffer(p) => NativeEffect::OpenBuffer {
            path: opt_path_from_wit(p.path),
            force: p.force,
        },
        WitEffect::OpenBufferAt(p) => NativeEffect::OpenBufferAt {
            path: opt_path_from_wit(p.path),
            position: NativePosition::from_wit(p.position)?,
            force: p.force,
            // Guest→host: these fields ARE the feature. Defaulting either
            // here would hand the guest an empty buffer with no chords.
            content: p.content,
            activate_minor: p.activate_minor,
        },
        WitEffect::OpenExternalUri(uri) => NativeEffect::OpenExternalUri { uri },
        WitEffect::OpenBufferAtColumn(p) => NativeEffect::OpenBufferAtColumn {
            path: opt_path_from_wit(p.path),
            column: p.column.map(NativeUtf16Pos::from_wit).transpose()?,
            force: p.force,
        },
        WitEffect::SpawnTerminal(p) => NativeEffect::SpawnTerminal {
            cmd_line: p.cmd_line,
            env: p.env,
            activate_minor: p.activate_minor,
            cwd: opt_path_from_wit(p.cwd),
        },
        WitEffect::TerminalInput(bytes) => NativeEffect::TerminalInput(bytes),
        WitEffect::SetOption(spec) => NativeEffect::SetOption { spec },
        WitEffect::SetLocalOption(spec) => NativeEffect::SetLocalOption { spec },
        WitEffect::SetGlobalOption(spec) => NativeEffect::SetGlobalOption { spec },
        WitEffect::ClearSearchHighlight => NativeEffect::ClearSearchHighlight,
        WitEffect::SetColorscheme(name) => NativeEffect::SetColorscheme(name),
        WitEffect::Echo(p) => NativeEffect::Echo {
            level: NativeEchoLevel::from_wit(p.level)?,
            text: p.text,
        },
        WitEffect::ShowDiagnosticsPopup(lines) => NativeEffect::ShowDiagnosticsPopup { lines },
        WitEffect::Lsp(req) => NativeEffect::Lsp(NativeLspRequest::from_wit(req)?),
        WitEffect::EchoRegisters => NativeEffect::EchoRegisters,
        WitEffect::EchoMarks => NativeEffect::EchoMarks,
        WitEffect::Substitute(p) => NativeEffect::Substitute {
            scope: NativeSubstituteScope::from_wit(p.scope)?,
            pattern: p.pattern,
            replacement: p.replacement,
            global: p.global,
        },
        WitEffect::DeleteCurrentLine => NativeEffect::DeleteCurrentLine,
        WitEffect::DescribeCommand(p) => NativeEffect::DescribeCommand {
            name: p.name,
            anchor: p.anchor,
        },
        WitEffect::DescribeBuffer => NativeEffect::DescribeBuffer,
        WitEffect::Apropos(pattern) => NativeEffect::Apropos { pattern },
        WitEffect::DescribeKey(chord) => NativeEffect::DescribeKey { chord },
        WitEffect::ListKeymap => NativeEffect::ListKeymap,
        WitEffect::BufferNext => NativeEffect::BufferNext,
        WitEffect::BufferPrev => NativeEffect::BufferPrev,
        WitEffect::ListBuffers => NativeEffect::ListBuffers,
        WitEffect::OpenBufferPicker => NativeEffect::OpenBufferPicker,
        WitEffect::OpenPicker(p) => NativeEffect::OpenPicker {
            source: p.source,
            args: p.args,
            root: opt_path_from_wit(p.root),
            // PC.11: carried, not dropped. This is the guest→host direction,
            // so this field IS the feature — a `None` here would leave the
            // guest naming an action that never receives anything, which is
            // the shape `InvokeCommand`'s `args` had for two releases
            // (declared, populated, destructured away) and which two comments
            // recorded as "a dead end" rather than fixing.
            fill_action: p.fill_action,
            query: p.query,
        },
        WitEffect::BufferDelete(force) => NativeEffect::BufferDelete { force },
        WitEffect::FocusBuffer(id) => NativeEffect::FocusBuffer(id),
        WitEffect::Form(outcome) => NativeEffect::Form(form_outcome_from_wit(outcome)),
        WitEffect::FormSettled(p) => NativeEffect::FormSettled {
            buffer: BufferId(p.buffer),
            outcome: form_outcome_from_wit(p.outcome),
        },
        // RF.4d: minted in the UNASSIGNED space here, which no plugin and no
        // native caller uses; the trampoline's `EffectAuthorizer` moves it
        // into the calling plugin's own. So a seam that converted without
        // authorising could collide plugins with each other, never with a
        // range the editor tracks for itself.
        WitEffect::TrackRange(p) => NativeEffect::TrackRange {
            target: BufferId(p.target),
            id: crate::effect_authorizer::plugin_range_id(
                crate::effect_authorizer::UNASSIGNED_RANGE_SPACE,
                p.id,
            ),
            range: NativeRange::from_wit(p.range)?,
            element: p.element,
        },
        WitEffect::UntrackRange(p) => NativeEffect::UntrackRange {
            target: BufferId(p.target),
            id: crate::effect_authorizer::plugin_range_id(
                crate::effect_authorizer::UNASSIGNED_RANGE_SPACE,
                p.id,
            ),
        },
        WitEffect::InvokeCommand(c) => NativeEffect::InvokeCommand {
            id: c.id,
            args: NativeArgs::from_wit(c.args)?,
        },
        WitEffect::OpenFileTree(root) => NativeEffect::OpenFileTree {
            root: opt_path_from_wit(root),
        },
        WitEffect::CloseFileTree => NativeEffect::CloseFileTree,
        WitEffect::OpenOil(dir) => NativeEffect::OpenOil {
            dir: opt_path_from_wit(dir),
        },
        WitEffect::DescribeOption(name) => NativeEffect::DescribeOption { name },
        WitEffect::DescribeElement(name) => NativeEffect::DescribeElement { name },
        WitEffect::ListOptions => NativeEffect::ListOptions,
        WitEffect::DescribePluginApi(seam) => NativeEffect::DescribePluginApi { seam },
        WitEffect::ListPluginApis => NativeEffect::ListPluginApis,
        WitEffect::ExportPluginApi(format) => NativeEffect::ExportPluginApi { format },
        WitEffect::ListCommands => NativeEffect::ListCommands,
        WitEffect::DescribePlugin(name) => NativeEffect::DescribePlugin { name },
        WitEffect::ListPlugins => NativeEffect::ListPlugins,
        WitEffect::OpenHover(markdown) => NativeEffect::OpenHover { markdown },
        WitEffect::DismissPopup => NativeEffect::DismissPopup,
        WitEffect::DismissPopupNamed(name) => NativeEffect::DismissPopupNamed { name },
        WitEffect::OpenPopup(p) => NativeEffect::OpenPopup {
            name: p.name,
            mode_id: p.mode_id,
            placement: match p.placement {
                WitPopupPlacement::Centered => NativePopupPlacement::Centered,
                WitPopupPlacement::CursorAnchored => NativePopupPlacement::CursorAnchored,
                WitPopupPlacement::MinibufferBand => NativePopupPlacement::MinibufferBand,
            },
            focus: match p.focus {
                WitPopupFocus::Steal => NativePopupFocus::Steal,
                WitPopupFocus::Passive => NativePopupFocus::Passive,
            },
        },
        WitEffect::OpenHelpTopic(topic) => NativeEffect::OpenHelpTopic { topic },
        WitEffect::ListDiagnostics => NativeEffect::ListDiagnostics,
        WitEffect::NextDiagnostic => NativeEffect::NextDiagnostic,
        WitEffect::PrevDiagnostic => NativeEffect::PrevDiagnostic,
        WitEffect::OpenLspLog(server_id) => NativeEffect::OpenLspLog { server_id },
        WitEffect::OpenMessages => NativeEffect::OpenMessages,
        WitEffect::OpenDashboard => NativeEffect::OpenDashboard,
        WitEffect::ToggleLspTrace(server_id) => NativeEffect::ToggleLspTrace { server_id },
        WitEffect::OpenLspTraceLog(server_id) => NativeEffect::OpenLspTraceLog { server_id },
        WitEffect::LspStatus => NativeEffect::LspStatus,
        WitEffect::LspServerLogListing => NativeEffect::LspServerLogListing,
        WitEffect::LspRestart(server_id) => NativeEffect::LspRestart { server_id },
        WitEffect::LspProgressCancel(server_id) => NativeEffect::LspProgressCancel { server_id },
        WitEffect::LspExpandRegion => NativeEffect::LspExpandRegion,
        WitEffect::LspShrinkRegion => NativeEffect::LspShrinkRegion,
        WitEffect::SetLspLogLevel(p) => NativeEffect::SetLspLogLevel {
            server_id: p.server_id,
            level: p.level,
        },
        WitEffect::LspLogClear(server_id) => NativeEffect::LspLogClear { server_id },
        WitEffect::LspDocumentSymbol => NativeEffect::LspDocumentSymbol,
        WitEffect::LspWorkspaceSymbol(query) => NativeEffect::LspWorkspaceSymbol { query },
        WitEffect::LspIncomingCalls => NativeEffect::LspIncomingCalls,
        WitEffect::LspOutgoingCalls => NativeEffect::LspOutgoingCalls,
        WitEffect::LspSupertypes => NativeEffect::LspSupertypes,
        WitEffect::LspSubtypes => NativeEffect::LspSubtypes,
        WitEffect::LspMoniker => NativeEffect::LspMoniker,
        WitEffect::LspCodeLens => NativeEffect::LspCodeLens,
        WitEffect::LspColorPresentation => NativeEffect::LspColorPresentation,
        WitEffect::LspFormat => NativeEffect::LspFormat,
        WitEffect::LspFormatRange => NativeEffect::LspFormatRange,
        WitEffect::LspSignatureHelp => NativeEffect::LspSignatureHelp,
        WitEffect::LspComplete => NativeEffect::LspComplete,
        WitEffect::LspRename(new_name) => NativeEffect::LspRename { new_name },
        WitEffect::LspCodeAction(p) => NativeEffect::Lsp(NativeLspRequest::CodeActions {
            only: p.only.map(code_action_kind_from_wit),
            on_selection: false,
            range: p.range.map(NativeRange::from_wit).transpose()?,
            otherwise: p
                .otherwise
                .map(|c| {
                    Ok::<_, String>(lattice_grammar::CommandRef {
                        id: c.id,
                        args: NativeArgs::from_wit(c.args)?,
                    })
                })
                .transpose()?,
        }),
        WitEffect::ExpandSnippet(range) => NativeEffect::ExpandSnippet {
            replace_range: NativeRange::from_wit(range)?,
        },
        WitEffect::ExpandSnippetOver(p) => NativeEffect::ExpandSnippetOver {
            snippet: p.snippet,
            range: NativeRange::from_wit(p.range)?,
        },
        WitEffect::InsertSnippet(p) => NativeEffect::InsertSnippet {
            range: NativeRange::from_wit(p.range)?,
            body: p.body,
        },
        WitEffect::ReloadSnippets => NativeEffect::ReloadSnippets,
        WitEffect::DescribeEvents => NativeEffect::DescribeEvents,
        WitEffect::DescribeDiff => NativeEffect::DescribeDiff,
        WitEffect::DiffOpen => NativeEffect::DiffOpen,
        WitEffect::DiffOff(force) => NativeEffect::DiffOff { force },
        WitEffect::Diffthis => NativeEffect::Diffthis,
        WitEffect::Diffsplit(p) => NativeEffect::Diffsplit {
            path: PathBuf::from(p.path),
            remote: opt_path_from_wit(p.remote),
        },
        WitEffect::DiffGetCmd(target) => NativeEffect::DiffGetCmd { target },
        WitEffect::DiffPutCmd(target) => NativeEffect::DiffPutCmd { target },
        WitEffect::DiffAccept => NativeEffect::DiffAccept,
        WitEffect::DiffReject => NativeEffect::DiffReject,
        WitEffect::DiffAcceptAll => NativeEffect::DiffAcceptAll,
        WitEffect::DiffRejectAll => NativeEffect::DiffRejectAll,
        WitEffect::CloseSessionDiffs(p) => NativeEffect::CloseSessionDiffs {
            origin_session: p.origin_session,
            tab_name: p.tab_name,
        },
        WitEffect::CloseAllSessionDiffs(origin_session) => {
            NativeEffect::CloseAllSessionDiffs { origin_session }
        }
        WitEffect::NextHunk => NativeEffect::NextHunk,
        WitEffect::PrevHunk => NativeEffect::PrevHunk,
        WitEffect::DescribeEvent(name) => NativeEffect::DescribeEvent { name },
        WitEffect::ListModes => NativeEffect::ListModes,
        WitEffect::DescribeMode(name) => NativeEffect::DescribeMode { name },
        WitEffect::DescribeActiveModes => NativeEffect::DescribeActiveModes,
        WitEffect::DescribeActiveBindings => NativeEffect::DescribeActiveBindings,
        WitEffect::DescribeOptionResolution(name) => {
            NativeEffect::DescribeOptionResolution { name }
        }
        WitEffect::Customize(name) => NativeEffect::Customize { name },
        WitEffect::Tutor(lesson) => NativeEffect::Tutor { lesson },
        WitEffect::ToggleMode(mode_name) => NativeEffect::ToggleMode { mode_name },
        WitEffect::AppAction(app) => NativeEffect::AppAction(NativeAppEffect::from_wit(app)?),
        WitEffect::RecordJump => NativeEffect::RecordJump,
        WitEffect::OpenAiLog(session) => NativeEffect::OpenAiLog { session },
        // OC.7a: the direction that matters. Guest→host carries the seed
        // text, the caret and the minor, because a plugin mode has no
        // `on_activate` to do any of it — the `modes` seam is
        // declaration-only, so without this a guest opens a buffer it can
        // never write into.
        WitEffect::OpenSyntheticBuffer(p) => NativeEffect::OpenSyntheticBuffer {
            name: p.name,
            mode_id: p.mode_id,
            content: p.content,
            cursor: p.cursor.map(NativePosition::from_wit).transpose()?,
            activate_minor: p.activate_minor,
        },
        WitEffect::DisplayBuffer(p) => NativeEffect::DisplayBuffer {
            content: Box::new(match p.content {
                WitDisplayContent::File(path) => {
                    lattice_core::ui::display::DisplayContent::File(std::path::PathBuf::from(path))
                }
                WitDisplayContent::Synthetic(s) => {
                    lattice_core::ui::display::DisplayContent::Synthetic(synthetic_from_wit(s))
                }
            }),
            source: lattice_core::ui::display::DisplaySource::new(
                p.source
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| PLUGIN_DISPLAY_SOURCE.to_string()),
            ),
            placement: crate::boundary_layout::placement_from_wit(p.placement),
        },
        WitEffect::ApplyLayout(p) => NativeEffect::ApplyLayout {
            spec: Box::new(crate::boundary_layout::layout_from_wit(p.tabs)?),
            target: crate::boundary_layout::apply_target_from_wit(p.target),
            if_unchanged: p
                .if_unchanged
                .map(|v| lattice_core::ui::layout::TabVersion {
                    tab: lattice_core::ui::tab::TabId(v.tab),
                    shape: v.shape,
                }),
        },
        // The publisher is left for the effect authorizer to set to the
        // plugin's own id; a guest does not say whose rules these are.
        WitEffect::SetPlacementRules(p) => NativeEffect::SetPlacementRules {
            publisher: String::new(),
            tier: crate::boundary_layout::rule_tier_from_wit(p.tier)?,
            rules: p
                .rules
                .into_iter()
                .map(crate::boundary_layout::rule_from_wit)
                .collect(),
        },
    })
}

/// The [`DisplaySource`](lattice_core::ui::display::DisplaySource) id of a
/// display request that names none: placement rules see all such output, from
/// every plugin, as one source.
pub const PLUGIN_DISPLAY_SOURCE: &str = "plugin";

/// RF.3b: the code-action kind family across the boundary.
fn code_action_kind_to_wit(
    k: lattice_grammar::CodeActionKindFilter,
) -> crate::lattice::plugin_host::types::CodeActionKind {
    use crate::lattice::plugin_host::types::CodeActionKind as W;
    use lattice_grammar::CodeActionKindFilter as N;
    match k {
        N::Refactor => W::Refactor,
        N::Extract => W::Extract,
        N::Inline => W::Inline,
    }
}

/// RF.3b: the inverse of [`code_action_kind_to_wit`].
fn code_action_kind_from_wit(
    k: crate::lattice::plugin_host::types::CodeActionKind,
) -> lattice_grammar::CodeActionKindFilter {
    use crate::lattice::plugin_host::types::CodeActionKind as W;
    use lattice_grammar::CodeActionKindFilter as N;
    match k {
        W::Refactor => N::Refactor,
        W::Extract => N::Extract,
        W::Inline => N::Inline,
    }
}

fn form_outcome_to_wit(outcome: lattice_grammar::FormOutcome) -> WitFormOutcome {
    match outcome {
        lattice_grammar::FormOutcome::Done => WitFormOutcome::Done,
        lattice_grammar::FormOutcome::Kept => WitFormOutcome::Kept,
        lattice_grammar::FormOutcome::Pending => WitFormOutcome::Pending,
    }
}

fn form_outcome_from_wit(outcome: WitFormOutcome) -> lattice_grammar::FormOutcome {
    match outcome {
        WitFormOutcome::Done => lattice_grammar::FormOutcome::Done,
        WitFormOutcome::Kept => lattice_grammar::FormOutcome::Kept,
        WitFormOutcome::Pending => lattice_grammar::FormOutcome::Pending,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;

    fn pos(line: u32, byte: u32) -> NativePosition {
        NativePosition { line, byte }
    }

    /// IX.4: an effect with no mirror fails loudly, naming itself.
    ///
    /// `WitEffect::None` was the previous answer, and it is a lie with
    /// the same shape as success — the effect arrives as "do nothing"
    /// and nobody is told. The error text has to name the culprit,
    /// because the reader is a plugin author with no view of host
    /// internals.
    #[test]
    fn an_effect_with_no_mirror_fails_loudly_instead_of_becoming_none() {
        // `OpenPrompt` / `OpenTransient` were here until IX.5 / IX.6
        // gave them mirrors — the remaining three are host-only by
        // intent rather than pending one.
        let unmirrored = vec![
            (NativeEffect::PrintWorkingDir, "PrintWorkingDir"),
            (NativeEffect::PrintProjectRoot, "PrintProjectRoot"),
            (NativeEffect::ListErrors, "ListErrors"),
            (
                NativeEffect::ChangeDir(Some("/tmp".to_string())),
                "ChangeDir",
            ),
        ];
        for (effect, name) in unmirrored {
            let err = effect_to_wit(&effect)
                .expect_err("an unmirrored effect must not silently become `none`");
            assert!(
                err.contains(name),
                "the error must name the culprit for a plugin author who \
                 cannot see host internals: got {err:?}"
            );
        }
    }

    /// IX.3: a plugin can ask the user a yes/no question.
    ///
    /// Before this, `confirm` was mapped to `WitEffect::None` — a plugin
    /// returning one got no dialog and no error, which is the silent
    /// swallow the boundary is supposed to make impossible. The round
    /// trip is what proves the mirror is real in both directions.
    #[test]
    fn confirm_crosses_the_boundary_in_both_directions() {
        let native = NativeEffect::Confirm {
            prompt: "Delete src/main.rs?".to_string(),
            yes_action: "action:my-plugin-delete".to_string(),
            no_action: Some("action:my-plugin-keep".to_string()),
            args: NativeArgs::List(vec![lattice_grammar::args::ArgValue::String(
                "src/main.rs".to_string(),
            )]),
        };
        let back = effect_from_wit(effect_to_wit(&native).unwrap()).unwrap();
        match back {
            NativeEffect::Confirm {
                prompt,
                yes_action,
                no_action,
                args,
            } => {
                assert_eq!(prompt, "Delete src/main.rs?");
                assert_eq!(yes_action, "action:my-plugin-delete");
                assert_eq!(no_action.as_deref(), Some("action:my-plugin-keep"));
                // The carried target is the whole point: a confirm that
                // lost its args on the way across would ask about one
                // thing and act on another.
                let list = args.as_list().expect("the target survived");
                assert!(matches!(
                    &list[0],
                    lattice_grammar::args::ArgValue::String(p) if p == "src/main.rs"
                ));
            }
            other => panic!("expected Confirm, got {other:?}"),
        }
    }

    /// A confirm carrying nothing is still a confirm — the common case
    /// for a plugin that re-derives its own target.
    /// `display-buffer` crosses both ways with every field, for either source.
    #[test]
    fn display_buffer_crosses_the_boundary_in_both_directions() {
        use lattice_core::ui::display::{DisplayContent, DisplaySource, Placement};
        use lattice_core::ui::pane::SplitOrientation;
        for (content, placement) in [
            (
                DisplayContent::File(std::path::PathBuf::from("/notes/plan.html")),
                Placement::Split {
                    orientation: SplitOrientation::Vertical,
                },
            ),
            (
                DisplayContent::Synthetic(lattice_core::ui::display::SyntheticBuffer {
                    name: "*Org HTML Export*".to_string(),
                    mode_id: "html-mode".to_string(),
                    content: Some("<p>hi</p>".to_string()),
                    cursor: Some(NativePosition { line: 0, byte: 3 }),
                    activate_minor: Some("org-export-html-output-mode".to_string()),
                }),
                Placement::Tab,
            ),
            (
                DisplayContent::File(std::path::PathBuf::from("/notes/plan.html")),
                Placement::Split {
                    orientation: SplitOrientation::Horizontal,
                },
            ),
            (
                DisplayContent::File(std::path::PathBuf::from("/notes/plan.html")),
                Placement::Side {
                    edge: lattice_core::ui::display::Edge::Right,
                    size: Some(lattice_core::ui::layout::Size::Cells(40)),
                },
            ),
            (
                DisplayContent::File(std::path::PathBuf::from("/notes/plan.html")),
                Placement::ActivePane,
            ),
        ] {
            let native = NativeEffect::DisplayBuffer {
                content: Box::new(content.clone()),
                source: DisplaySource::new(PLUGIN_DISPLAY_SOURCE),
                placement,
            };
            match effect_from_wit(effect_to_wit(&native).unwrap()).unwrap() {
                NativeEffect::DisplayBuffer {
                    content: c,
                    source: s,
                    placement: p,
                } => {
                    assert_eq!(*c, content);
                    assert_eq!(s.as_str(), PLUGIN_DISPLAY_SOURCE);
                    assert_eq!(p, placement);
                }
                other => panic!("expected DisplayBuffer, got {other:?}"),
            }
        }
    }

    /// A source the plugin names reaches the rules as it wrote it; an empty
    /// one is the shared `plugin` source.
    #[test]
    fn a_display_source_crosses_as_named() {
        use lattice_core::ui::display::{DisplayContent, DisplaySource, Placement};
        let native = NativeEffect::DisplayBuffer {
            content: Box::new(DisplayContent::File("/notes/plan.html".into())),
            source: DisplaySource::new("org.export"),
            placement: Placement::Tab,
        };
        let WitEffect::DisplayBuffer(mut wit) = effect_to_wit(&native).unwrap() else {
            panic!("not a display-buffer");
        };
        assert_eq!(wit.source.as_deref(), Some("org.export"));
        wit.source = Some("  ".into());
        let NativeEffect::DisplayBuffer { source, .. } =
            effect_from_wit(WitEffect::DisplayBuffer(wit)).unwrap()
        else {
            panic!("not a display-buffer");
        };
        assert_eq!(source.as_str(), PLUGIN_DISPLAY_SOURCE);
    }

    #[test]
    fn apply_layout_crosses_the_boundary_in_both_directions() {
        use lattice_core::ui::layout::{
            ApplyTarget, LayoutSpec, NodeSpec, PaneContent, PaneSpec, SizedNode, TabSpec,
        };
        let spec = LayoutSpec {
            tabs: vec![TabSpec {
                label: Some("main".into()),
                root: NodeSpec::Split {
                    orientation: lattice_core::ui::pane::SplitOrientation::Horizontal,
                    children: vec![
                        SizedNode {
                            size: Some(lattice_core::ui::layout::Size::Fraction(0.6)),
                            node: NodeSpec::Pane(PaneSpec::new(PaneContent::Empty)),
                        },
                        SizedNode {
                            size: None,
                            node: NodeSpec::Pane(PaneSpec::new(PaneContent::Command(
                                "terminal".into(),
                            ))),
                        },
                    ],
                },
            }],
        };
        let version = lattice_core::ui::layout::TabVersion {
            tab: lattice_core::ui::tab::TabId(4),
            shape: 9,
        };
        let native = NativeEffect::ApplyLayout {
            spec: Box::new(spec.clone()),
            target: ApplyTarget::NewTab,
            if_unchanged: Some(version),
        };
        match effect_from_wit(effect_to_wit(&native).unwrap()).unwrap() {
            NativeEffect::ApplyLayout {
                spec: s,
                target,
                if_unchanged,
            } => {
                assert_eq!(*s, spec);
                assert_eq!(target, ApplyTarget::NewTab);
                assert_eq!(if_unchanged, Some(version));
            }
            other => panic!("expected ApplyLayout, got {other:?}"),
        }
    }

    /// A rule set crosses without a publisher, which the authorizer sets;
    /// withdrawing one is the host's own and never crosses.
    #[test]
    fn placement_rules_cross_and_withdrawing_them_does_not() {
        use lattice_core::ui::display::{Placement, PlacementRule, RuleMatch, RuleTier};
        let rules = vec![PlacementRule {
            matches: RuleMatch {
                source: Some("terminal".into()),
                ..RuleMatch::default()
            },
            place: Placement::Tab,
            focus: None,
            reuse: false,
        }];
        let root = std::env::temp_dir().join("repo");
        let native = NativeEffect::SetPlacementRules {
            publisher: "layout".into(),
            tier: RuleTier::Project(root.clone()),
            rules: rules.clone(),
        };
        let back = effect_from_wit(effect_to_wit(&native).unwrap()).unwrap();
        assert!(
            matches!(
                &back,
                NativeEffect::SetPlacementRules {
                    publisher,
                    tier: RuleTier::Project(crossed_root),
                    rules: crossed,
                } if publisher.is_empty() && *crossed == rules && *crossed_root == root
            ),
            "the rules cross, and the guest does not say whose they are: {back:?}"
        );
        assert!(
            effect_to_wit(&NativeEffect::WithdrawPlacementRules {
                publisher: "layout".into()
            })
            .is_err()
        );
    }

    /// The overlays are the host's own; a placement the WIT cannot carry is
    /// refused on the way out, never sent as some other placement.
    #[test]
    fn a_placement_the_wit_cannot_name_is_refused() {
        use lattice_core::ui::display::{DisplayContent, DisplaySource, Placement};
        let native = NativeEffect::DisplayBuffer {
            content: Box::new(DisplayContent::File("/notes/plan.html".into())),
            source: DisplaySource::new(PLUGIN_DISPLAY_SOURCE),
            placement: Placement::Popup(Default::default()),
        };
        let err = effect_to_wit(&native).unwrap_err();
        assert!(err.contains("no WIT mirror"), "{err}");
    }

    #[test]
    fn a_confirm_with_no_args_crosses_too() {
        let native = NativeEffect::Confirm {
            prompt: "Proceed?".to_string(),
            yes_action: "action:my-plugin-go".to_string(),
            no_action: None,
            args: NativeArgs::None,
        };
        let back = effect_from_wit(effect_to_wit(&native).unwrap()).unwrap();
        assert!(matches!(
            back,
            NativeEffect::Confirm {
                args: NativeArgs::None,
                ..
            }
        ));
    }

    // ── XF.4: the cross-file write crosses ──────────────────────────────

    fn write_effect(cut: Option<NativeRange>) -> NativeEffect {
        NativeEffect::WriteToFile {
            path: std::path::PathBuf::from("/tmp/archive.org"),
            anchor: lattice_grammar::FileAnchor::End,
            text: "* Archived\n".to_string(),
            cut,
            create_parents: false,
            save: false,
        }
    }

    /// CD.1: the id survives both directions unchanged — it is the only
    /// handle a guest has on the buffer it wants shown.
    #[test]
    fn focus_buffer_round_trips() {
        let wit = effect_to_wit(&NativeEffect::FocusBuffer(42)).unwrap();
        assert!(matches!(wit, WitEffect::FocusBuffer(42)));
        let back = effect_from_wit(wit).unwrap();
        assert!(matches!(back, NativeEffect::FocusBuffer(42)));
    }

    /// A form's outcome and a settle cross both ways; `C-c C-k`'s own effect
    /// does not, since a plugin's discard is the cleanup its form declares.
    #[test]
    fn form_effects_round_trip_and_form_discard_does_not_cross() {
        use lattice_grammar::FormOutcome;
        for outcome in [FormOutcome::Done, FormOutcome::Kept, FormOutcome::Pending] {
            let wit = effect_to_wit(&NativeEffect::Form(outcome)).unwrap();
            let back = effect_from_wit(wit).unwrap();
            assert!(matches!(back, NativeEffect::Form(o) if o == outcome));
        }
        let settled = NativeEffect::FormSettled {
            buffer: BufferId(7),
            outcome: FormOutcome::Kept,
        };
        let back = effect_from_wit(effect_to_wit(&settled).unwrap()).unwrap();
        assert!(matches!(
            back,
            NativeEffect::FormSettled {
                buffer: BufferId(7),
                outcome: FormOutcome::Kept
            }
        ));
        assert!(effect_to_wit(&NativeEffect::FormSubmit).is_err());
        assert!(effect_to_wit(&NativeEffect::FormDiscard).is_err());
    }

    /// The jump list's landing is not plugin vocabulary: a plugin walks the
    /// list with `AppEffect::JumpHistoryBack` / `Forward`, so neither effect
    /// crosses.
    #[test]
    fn the_jump_landing_effects_do_not_cross() {
        let show = NativeEffect::ShowJump {
            target: BufferId(3),
            position: NativePosition::new(1, 0),
            anchor: 0,
        };
        assert!(effect_to_wit(&show).is_err());
        assert!(effect_to_wit(&NativeEffect::ViewBack).is_err());
    }

    /// CD.3d: the name and the typed args survive both directions.
    #[test]
    fn invoke_command_round_trips() {
        let native = NativeEffect::InvokeCommand {
            id: "org-capture-cleanup".to_string(),
            args: NativeArgs::String("a3f9c1".to_string()),
        };
        match effect_from_wit(effect_to_wit(&native).unwrap()).unwrap() {
            NativeEffect::InvokeCommand { id, args } => {
                assert_eq!(id, "org-capture-cleanup");
                assert_eq!(args, NativeArgs::String("a3f9c1".to_string()));
            }
            other => panic!("expected InvokeCommand, got {other:?}"),
        }
    }

    /// A prompt's completion list crosses both ways, and a prompt without
    /// one stays without one: `none` must not become an empty list, which
    /// would make `<Tab>` show an empty candidate list on a free-text prompt.
    #[test]
    fn open_prompt_round_trips_with_and_without_completion() {
        let prompt = |completion| NativeEffect::OpenPrompt {
            prompt: "Tags: ".to_string(),
            initial: ":work:".to_string(),
            on_submit_action: "org-set-tags-submit".to_string(),
            buffer_name: Some("org-tags:7".to_string()),
            completion,
        };
        let listed = prompt(Some(Box::new(NativePromptCompletion {
            values: vec!["work".to_string(), "health".to_string()],
            separators: ": ".to_string(),
        })));
        let back = effect_from_wit(effect_to_wit(&listed).unwrap()).unwrap();
        assert_eq!(format!("{back:?}"), format!("{listed:?}"));

        let free = prompt(None);
        let back = effect_from_wit(effect_to_wit(&free).unwrap()).unwrap();
        assert_eq!(format!("{back:?}"), format!("{free:?}"));
    }

    #[test]
    fn write_to_file_round_trips() {
        let back = effect_from_wit(effect_to_wit(&write_effect(None)).unwrap()).unwrap();
        match back {
            NativeEffect::WriteToFile {
                path,
                anchor,
                text,
                cut,
                ..
            } => {
                assert_eq!(path, std::path::PathBuf::from("/tmp/archive.org"));
                assert_eq!(anchor, lattice_grammar::FileAnchor::End);
                assert_eq!(text, "* Archived\n");
                assert!(cut.is_none());
            }
            other => panic!("expected WriteToFile, got {other:?}"),
        }
    }

    /// The `cut` is what turns a copy into a move. Losing it across the
    /// boundary would leave the text in both places and look like a working
    /// archive until someone noticed the original was still there.
    #[test]
    fn the_cut_range_survives_the_crossing() {
        let range = NativeRange {
            start: pos(2, 0),
            end: pos(5, 0),
        };
        let back = effect_from_wit(effect_to_wit(&write_effect(Some(range))).unwrap()).unwrap();
        match back {
            NativeEffect::WriteToFile { cut: Some(got), .. } => assert_eq!(got, range),
            other => panic!("expected a cut, got {other:?}"),
        }
    }

    /// Every anchor, because a variant silently collapsing to `End` would
    /// file every capture at the bottom regardless of what the guest asked.
    #[test]
    fn every_anchor_round_trips() {
        for anchor in [
            lattice_grammar::FileAnchor::End,
            lattice_grammar::FileAnchor::Start,
            lattice_grammar::FileAnchor::Line(0),
            lattice_grammar::FileAnchor::Line(42),
            lattice_grammar::FileAnchor::Whole,
        ] {
            let native = NativeEffect::WriteToFile {
                path: std::path::PathBuf::from("/tmp/a.org"),
                anchor,
                text: "x".to_string(),
                cut: None,
                create_parents: false,
                save: false,
            };
            let back = effect_from_wit(effect_to_wit(&native).unwrap()).unwrap();
            match back {
                NativeEffect::WriteToFile { anchor: got, .. } => assert_eq!(got, anchor),
                other => panic!("expected WriteToFile, got {other:?}"),
            }
        }
    }

    /// A non-UTF-8 path cannot cross a WIT `string`. Refused rather than
    /// lossily converted — a mangled path names a *different file*, and this
    /// effect writes to it.
    #[test]
    fn a_non_utf8_path_is_refused_rather_than_mangled() {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let bad = std::path::PathBuf::from(std::ffi::OsStr::from_bytes(b"/tmp/\xff.org"));
            let native = NativeEffect::WriteToFile {
                path: bad,
                anchor: lattice_grammar::FileAnchor::End,
                text: "x".to_string(),
                cut: None,
                create_parents: false,
                save: false,
            };
            let err = effect_to_wit(&native).expect_err("must refuse");
            assert!(err.contains("not UTF-8"), "got {err}");
        }
    }

    #[test]
    fn position_and_range_round_trip() {
        let p = pos(3, 7);
        assert_eq!(p, NativePosition::from_wit(p.to_wit().unwrap()).unwrap());
        let r = NativeRange {
            start: pos(1, 0),
            end: pos(2, 5),
        };
        assert_eq!(r, NativeRange::from_wit(r.to_wit().unwrap()).unwrap());
    }

    #[test]
    fn plugin_api_help_effects_round_trip() {
        // PI.2: the `:describe-plugin-api` / `:list-plugin-apis` effects cross
        // the WIT boundary losslessly (the whole-enum mirror, §4.4). `Effect`
        // has no `PartialEq`, so match on the variant.
        let rt = |e: &NativeEffect| effect_from_wit(effect_to_wit(e).unwrap()).unwrap();
        match rt(&NativeEffect::DescribePluginApi {
            seam: Some("host-services".into()),
        }) {
            NativeEffect::DescribePluginApi { seam } => {
                assert_eq!(seam.as_deref(), Some("host-services"))
            }
            other => panic!("unexpected: {other:?}"),
        }
        match rt(&NativeEffect::DescribePluginApi { seam: None }) {
            NativeEffect::DescribePluginApi { seam } => assert!(seam.is_none()),
            other => panic!("unexpected: {other:?}"),
        }
        assert!(matches!(
            rt(&NativeEffect::ListPluginApis),
            NativeEffect::ListPluginApis
        ));
        match rt(&NativeEffect::ExportPluginApi {
            format: Some("json".into()),
        }) {
            NativeEffect::ExportPluginApi { format } => assert_eq!(format.as_deref(), Some("json")),
            other => panic!("unexpected: {other:?}"),
        }
        match rt(&NativeEffect::ExportPluginApi { format: None }) {
            NativeEffect::ExportPluginApi { format } => assert!(format.is_none()),
            other => panic!("unexpected: {other:?}"),
        }
        assert!(matches!(
            rt(&NativeEffect::ListCommands),
            NativeEffect::ListCommands
        ));
        match rt(&NativeEffect::DescribePlugin {
            name: "git-gutter".into(),
        }) {
            NativeEffect::DescribePlugin { name } => assert_eq!(name, "git-gutter"),
            other => panic!("unexpected: {other:?}"),
        }
        assert!(matches!(
            rt(&NativeEffect::ListPlugins),
            NativeEffect::ListPlugins
        ));
    }

    #[test]
    fn edit_and_applied_edit_round_trip() {
        let edit = NativeEdit {
            range: NativeRange {
                start: pos(0, 0),
                end: pos(0, 3),
            },
            kind: NativeEditKind::Replace { text: "abc".into() },
        };
        assert_eq!(edit, NativeEdit::from_wit(edit.to_wit().unwrap()).unwrap());

        let applied = NativeAppliedEdit {
            original_range: NativeRange {
                start: pos(0, 0),
                end: pos(0, 1),
            },
            inserted_range: NativeRange {
                start: pos(0, 0),
                end: pos(0, 3),
            },
            replaced_text: "x".into(),
            inserted_text: "abc".into(),
            delta: NativeEditDelta {
                start_byte: 0,
                old_end_byte: 1,
                new_end_byte: 3,
                start_position: pos(0, 0),
                old_end_position: pos(0, 1),
                new_end_position: pos(0, 3),
            },
        };
        // `AppliedEdit` is not `PartialEq`; assert round-trip fidelity at the
        // WIT level (bindgen derives `Debug`): to_wit(from_wit(to_wit(x))) must
        // equal to_wit(x).
        let wit = applied.to_wit().unwrap();
        let back = NativeAppliedEdit::from_wit(wit.clone()).unwrap();
        assert_eq!(format!("{:?}", back.to_wit().unwrap()), format!("{wit:?}"));
    }

    #[test]
    fn selection_set_round_trips_single_and_multi() {
        let single = NativeSelectionSet::single(NativeSelection {
            anchor: pos(0, 0),
            head: pos(0, 4),
            visual: Some(NativeVisualMode::Charwise),
        });
        assert_eq!(
            single,
            NativeSelectionSet::from_wit(single.to_wit().unwrap()).unwrap()
        );

        let multi = NativeSelectionSet::from_parts(
            vec![
                NativeSelection {
                    anchor: pos(0, 0),
                    head: pos(0, 1),
                    visual: None,
                },
                NativeSelection {
                    anchor: pos(2, 0),
                    head: pos(2, 3),
                    visual: Some(NativeVisualMode::Linewise),
                },
            ],
            1,
        );
        let back = NativeSelectionSet::from_wit(multi.to_wit().unwrap()).unwrap();
        assert_eq!(multi, back);
        assert_eq!(back.primary_index(), 1);
    }

    /// RF.4d: both tracked-range effects round-trip. A guest's id crosses in
    /// the unassigned space; the trampoline's authorizer moves it into the
    /// plugin's own (`effect_authorizer` tests).
    /// RF.3b: the whole code-action request crosses — filter, range and
    /// fallback — and the native-only `:'<,'>` flag is refused, not dropped.
    #[test]
    fn code_action_requests_round_trip() {
        let range = NativeRange::new(NativePosition::new(1, 2), NativePosition::new(1, 6));
        let full = NativeEffect::Lsp(NativeLspRequest::CodeActions {
            only: Some(lattice_grammar::CodeActionKindFilter::Extract),
            on_selection: false,
            range: Some(range),
            otherwise: Some(lattice_grammar::CommandRef {
                id: "refactor-extract-native".to_string(),
                args: NativeArgs::String("x".to_string()),
            }),
        });
        let bare = NativeEffect::Lsp(NativeLspRequest::CodeActions {
            only: None,
            on_selection: false,
            range: None,
            otherwise: None,
        });
        for e in [full, bare] {
            let back = NativeEffect::from_wit(e.to_wit().unwrap()).unwrap();
            assert_eq!(format!("{back:?}"), format!("{e:?}"));
        }
        let selection = NativeEffect::Lsp(NativeLspRequest::CodeActions {
            only: None,
            on_selection: true,
            range: None,
            otherwise: None,
        });
        assert!(selection.to_wit().is_err());
    }

    #[test]
    fn tracked_range_effects_round_trip() {
        use crate::effect_authorizer::{UNASSIGNED_RANGE_SPACE, plugin_range_id};
        let id = plugin_range_id(UNASSIGNED_RANGE_SPACE, 5);
        let range = NativeRange::new(NativePosition::new(1, 2), NativePosition::new(1, 6));
        let track = NativeEffect::TrackRange {
            target: BufferId(3),
            id,
            range,
            element: Some("search.current".to_string()),
        };
        let untrack = NativeEffect::UntrackRange {
            target: BufferId(3),
            id,
        };
        // RF.4e, the same shape.
        let snippet = NativeEffect::InsertSnippet {
            range,
            body: "let ${1:value} = 2;\n$1".to_string(),
        };
        // `Effect` is not `PartialEq`; its `Debug` names every field.
        for e in [track, untrack, snippet] {
            let back = NativeEffect::from_wit(e.to_wit().unwrap()).unwrap();
            assert_eq!(format!("{back:?}"), format!("{e:?}"));
        }
    }

    #[test]
    fn modal_state_round_trips_every_variant() {
        for s in [
            NativeModalState::Normal,
            NativeModalState::Insert,
            NativeModalState::Visual(NativeVisualKind::Blockwise),
            NativeModalState::Select(NativeVisualKind::Charwise),
            NativeModalState::OperatorPending,
            NativeModalState::Command,
            NativeModalState::Search(NativeSearchDirection::Backward),
            NativeModalState::Replace,
        ] {
            assert_eq!(s, NativeModalState::from_wit(s.to_wit().unwrap()).unwrap());
        }
    }

    #[test]
    fn register_round_trips_every_variant() {
        for r in [
            NativeRegister::Unnamed,
            NativeRegister::Named('a'),
            NativeRegister::System,
            NativeRegister::BlackHole,
            NativeRegister::Expression,
            NativeRegister::ReadOnly('%'),
            NativeRegister::Numbered(3),
        ] {
            assert_eq!(r, NativeRegister::from_wit(r.to_wit().unwrap()).unwrap());
        }
    }

    #[test]
    fn yank_kind_round_trips() {
        for k in [
            NativeYankKind::Charwise,
            NativeYankKind::Linewise,
            NativeYankKind::Blockwise,
        ] {
            assert_eq!(k, NativeYankKind::from_wit(k.to_wit().unwrap()).unwrap());
        }
    }

    // ---- Effect (PH7.3b1b) ----

    /// `Effect` is not `PartialEq`; compare structural `Debug`. Round-trip is
    /// native → `list<effect>` → native.
    fn assert_effect_round_trips(native: NativeEffect) {
        let wit = native.to_wit().expect("to_wit");
        let back = NativeEffect::from_wit(wit).expect("from_wit");
        assert_eq!(format!("{native:?}"), format!("{back:?}"));
    }

    fn sample_applied_edit() -> NativeAppliedEdit {
        NativeAppliedEdit {
            original_range: NativeRange {
                start: pos(0, 0),
                end: pos(0, 1),
            },
            inserted_range: NativeRange {
                start: pos(0, 0),
                end: pos(0, 3),
            },
            replaced_text: "x".into(),
            inserted_text: "abc".into(),
            delta: NativeEditDelta {
                start_byte: 0,
                old_end_byte: 1,
                new_end_byte: 3,
                start_position: pos(0, 0),
                old_end_position: pos(0, 1),
                new_end_position: pos(0, 3),
            },
        }
    }

    fn sample_edit() -> NativeEdit {
        NativeEdit {
            range: NativeRange {
                start: pos(1, 2),
                end: pos(1, 5),
            },
            kind: NativeEditKind::Replace { text: "yo".into() },
        }
    }

    /// Every payload-bearing arm (exercises all 14 payload records, the 5
    /// helper enums, the path/option/list arms). The unit arms are covered
    /// separately; the compiler already enforces that `effect_to_wit` /
    /// `effect_from_wit` handle *every* variant (both matches are exhaustive),
    /// so a new `Effect` arm cannot land without a mapping — that is the real
    /// exhaustiveness guarantee this test complements.
    #[test]
    fn effect_payload_arms_round_trip() {
        let cases = vec![
            NativeEffect::None,
            NativeEffect::Edits(vec![sample_applied_edit()]),
            NativeEffect::ApplyEdit {
                target: BufferId(2),
                edit: sample_edit(),
                cursor: Some(NativePosition::new(3, 0)),
            },
            NativeEffect::ApplyEdit {
                target: BufferId(0),
                edit: sample_edit(),
                cursor: None,
            },
            NativeEffect::SelectionChange(NativeSelectionSet::single(NativeSelection {
                anchor: pos(0, 0),
                head: pos(0, 4),
                visual: Some(NativeVisualMode::Charwise),
            })),
            NativeEffect::Yank {
                register: NativeRegister::Named('a'),
                content: "text".into(),
                kind: NativeYankKind::Linewise,
                explicit_yank: true,
            },
            NativeEffect::EnterMode(NativeModalState::Visual(NativeVisualKind::Blockwise)),
            NativeEffect::SaveBuffer {
                path: Some(PathBuf::from("/a/b.rs")),
            },
            NativeEffect::SaveBuffer { path: None },
            NativeEffect::QuitEditor {
                force: true,
                scope: NativeQuitScope::All,
            },
            NativeEffect::OpenBuffer {
                path: Some(PathBuf::from("/a/b.rs")),
                force: false,
            },
            NativeEffect::OpenBufferAt {
                path: None,
                position: pos(10, 4),
                force: true,
                content: None,
                activate_minor: None,
            },
            NativeEffect::OpenExternalUri {
                uri: "https://example.com".into(),
            },
            NativeEffect::OpenBufferAtColumn {
                path: Some(PathBuf::from("/a/b.rs")),
                column: Some(NativeUtf16Pos { line: 2, col: 8 }),
                force: false,
            },
            NativeEffect::OpenBufferAtColumn {
                path: None,
                column: None,
                force: false,
            },
            NativeEffect::SpawnTerminal {
                cmd_line: Some("claude".into()),
                env: vec![("CLAUDE_CODE_SSE_PORT".into(), "9000".into())],
                activate_minor: Some("claude-code-mode".into()),
                cwd: None,
            },
            // PC.2: a POPULATED cwd, not only the `None` above. A field that is
            // only ever round-tripped empty round-trips fine even when the
            // boundary drops it.
            NativeEffect::SpawnTerminal {
                cmd_line: None,
                env: Vec::new(),
                activate_minor: None,
                cwd: Some("/work/api".into()),
            },
            NativeEffect::TerminalInput(vec![0x1b]),
            NativeEffect::SetOption {
                spec: "wrap".into(),
            },
            NativeEffect::SetLocalOption {
                spec: "number".into(),
            },
            NativeEffect::SetGlobalOption {
                spec: "hlsearch".into(),
            },
            NativeEffect::SetColorscheme("nord".into()),
            NativeEffect::Echo {
                level: NativeEchoLevel::Warn,
                text: "careful".into(),
            },
            NativeEffect::ShowDiagnosticsPopup {
                lines: vec![("E0308: mismatched types".into(), 0), ("hint".into(), 3)],
            },
            NativeEffect::Lsp(NativeLspRequest::Definition),
            NativeEffect::Lsp(NativeLspRequest::FollowLink),
            NativeEffect::Substitute {
                scope: NativeSubstituteScope::Whole,
                pattern: "foo".into(),
                replacement: "bar".into(),
                global: true,
            },
            NativeEffect::DescribeCommand {
                name: "write".into(),
                anchor: Some("arg:path".into()),
            },
            NativeEffect::Apropos {
                pattern: "buf".into(),
            },
            NativeEffect::DescribeKey { chord: "gd".into() },
            NativeEffect::OpenPicker {
                source: "files".into(),
                args: vec!["src".into(), "*.rs".into()],
                root: None,
                fill_action: None,
                query: None,
            },
            // PC.1: a POPULATED root, for the reason above — the `None` case
            // alone cannot tell a carried field from a dropped one.
            NativeEffect::OpenPicker {
                source: "grep".into(),
                args: vec!["needle".into()],
                root: Some("/work/api".into()),
                fill_action: None,
                query: None,
            },
            // PC.11: a POPULATED fill action, for the same reason one line up
            // — and it is not hypothetical here. The mechanical pass that
            // added this field to every construction site put `None` on the
            // wit→native arm too, which is the direction where this field IS
            // the feature: the guest names an action, and a `None` there
            // would leave it naming one that never receives anything. That is
            // the shape `InvokeCommand`'s `args` had for two releases —
            // declared, populated, destructured away — with two comments
            // recording it as "a dead end" rather than fixing it.
            NativeEffect::OpenPicker {
                source: "dir-pick".into(),
                args: vec!["~".into()],
                root: None,
                fill_action: Some("project-remember-and-switch".into()),
                query: None,
            },
            // CD.6a: a POPULATED seed, for the same reason as the two above.
            NativeEffect::OpenPicker {
                source: "org-roam-insert".into(),
                args: Vec::new(),
                root: None,
                fill_action: None,
                query: Some("rust async".into()),
            },
            NativeEffect::BufferDelete { force: true },
            NativeEffect::OpenFileTree {
                root: Some(PathBuf::from("/proj")),
            },
            NativeEffect::OpenOil { dir: None },
            NativeEffect::DescribeOption {
                name: "wrap".into(),
            },
            NativeEffect::DescribeElement {
                name: "modeline.normal".into(),
            },
            NativeEffect::OpenHover {
                markdown: "**hi**".into(),
            },
            NativeEffect::OpenHelpTopic {
                topic: Some("motions".into()),
            },
            NativeEffect::OpenLspLog {
                server_id: Some("rust-analyzer".into()),
            },
            NativeEffect::ToggleLspTrace {
                server_id: "rust-analyzer".into(),
            },
            NativeEffect::OpenLspTraceLog { server_id: None },
            NativeEffect::LspRestart {
                server_id: "rust-analyzer".into(),
            },
            NativeEffect::LspProgressCancel { server_id: None },
            NativeEffect::SetLspLogLevel {
                server_id: Some("rust-analyzer".into()),
                level: "debug".into(),
            },
            NativeEffect::LspLogClear { server_id: None },
            NativeEffect::LspWorkspaceSymbol {
                query: "Foo".into(),
            },
            NativeEffect::LspRename {
                new_name: "renamed".into(),
            },
            NativeEffect::ExpandSnippet {
                replace_range: NativeRange {
                    start: pos(0, 0),
                    end: pos(0, 2),
                },
            },
            NativeEffect::ExpandSnippetOver {
                snippet: "rust\u{1f}if".into(),
                range: NativeRange {
                    start: pos(1, 4),
                    end: pos(3, 1),
                },
            },
            NativeEffect::DiffOff { force: true },
            NativeEffect::Diffsplit {
                path: PathBuf::from("/a/base.rs"),
                remote: Some(PathBuf::from("/a/remote.rs")),
            },
            NativeEffect::DiffGetCmd { target: Some(2) },
            NativeEffect::DiffPutCmd { target: None },
            NativeEffect::CloseSessionDiffs {
                origin_session: 7,
                tab_name: "/a/b.rs".into(),
            },
            NativeEffect::CloseAllSessionDiffs { origin_session: 7 },
            NativeEffect::DescribeEvent {
                name: "document-changed".into(),
            },
            NativeEffect::DescribeMode {
                name: "lsp-mode".into(),
            },
            NativeEffect::DescribeOptionResolution {
                name: "wrap".into(),
            },
            NativeEffect::Customize { name: None },
            NativeEffect::Tutor { lesson: Some(3) },
            NativeEffect::ToggleMode {
                mode_name: "diff-mode".into(),
            },
        ];
        for case in cases {
            assert_effect_round_trips(case);
        }
    }

    /// A representative sample of the unit (no-payload) arms.
    #[test]
    fn effect_unit_arms_round_trip() {
        for e in [
            NativeEffect::ClearSearchHighlight,
            NativeEffect::EchoRegisters,
            NativeEffect::EchoMarks,
            NativeEffect::DeleteCurrentLine,
            NativeEffect::DescribeBuffer,
            NativeEffect::ListKeymap,
            NativeEffect::BufferNext,
            NativeEffect::BufferPrev,
            NativeEffect::ListBuffers,
            NativeEffect::OpenBufferPicker,
            NativeEffect::CloseFileTree,
            NativeEffect::ListOptions,
            NativeEffect::DismissPopup,
            // WK.11: populated, not defaulted — the name IS the feature, and a
            // round-trip that carried an empty string would pass while losing
            // the only field that distinguishes this from `DismissPopup`.
            NativeEffect::DismissPopupNamed {
                name: "*which-key*".to_string(),
            },
            NativeEffect::OpenPopup {
                name: "*ai-permission*".to_string(),
                mode_id: "ai-permission-mode".to_string(),
                placement: NativePopupPlacement::Centered,
                focus: NativePopupFocus::Steal,
            },
            NativeEffect::OpenPopup {
                name: "hover".to_string(),
                mode_id: "hover-mode".to_string(),
                placement: NativePopupPlacement::CursorAnchored,
                focus: NativePopupFocus::Passive,
            },
            NativeEffect::ListDiagnostics,
            NativeEffect::NextDiagnostic,
            NativeEffect::PrevDiagnostic,
            NativeEffect::OpenMessages,
            NativeEffect::OpenDashboard,
            NativeEffect::LspStatus,
            NativeEffect::LspServerLogListing,
            NativeEffect::LspExpandRegion,
            NativeEffect::LspShrinkRegion,
            NativeEffect::LspDocumentSymbol,
            NativeEffect::LspIncomingCalls,
            NativeEffect::LspOutgoingCalls,
            NativeEffect::LspSupertypes,
            NativeEffect::LspSubtypes,
            NativeEffect::LspMoniker,
            NativeEffect::LspCodeLens,
            NativeEffect::LspColorPresentation,
            NativeEffect::LspFormat,
            NativeEffect::LspFormatRange,
            NativeEffect::LspSignatureHelp,
            NativeEffect::LspComplete,
            NativeEffect::Lsp(NativeLspRequest::CodeActions {
                only: None,
                on_selection: false,
                range: None,
                otherwise: None,
            }),
            NativeEffect::ReloadSnippets,
            NativeEffect::DescribeEvents,
            NativeEffect::DescribeDiff,
            NativeEffect::DiffOpen,
            NativeEffect::Diffthis,
            NativeEffect::DiffAccept,
            NativeEffect::DiffReject,
            NativeEffect::DiffAcceptAll,
            NativeEffect::DiffRejectAll,
            NativeEffect::NextHunk,
            NativeEffect::PrevHunk,
            NativeEffect::ListModes,
            NativeEffect::RecordJump,
        ] {
            assert_effect_round_trips(e);
        }
    }

    /// The 5 `effect`-only helper enums round-trip every variant.
    #[test]
    fn effect_helper_enums_round_trip() {
        for s in [NativeQuitScope::Pane, NativeQuitScope::All] {
            assert_eq!(s, NativeQuitScope::from_wit(s.to_wit().unwrap()).unwrap());
        }
        for l in [
            NativeEchoLevel::Trace,
            NativeEchoLevel::Debug,
            NativeEchoLevel::Info,
            NativeEchoLevel::Warn,
            NativeEchoLevel::Error,
        ] {
            assert_eq!(l, NativeEchoLevel::from_wit(l.to_wit().unwrap()).unwrap());
        }
        for s in [
            NativeSubstituteScope::CurrentLine,
            NativeSubstituteScope::Whole,
        ] {
            assert_eq!(
                s,
                NativeSubstituteScope::from_wit(s.to_wit().unwrap()).unwrap()
            );
        }
        let u = NativeUtf16Pos { line: 4, col: 9 };
        assert_eq!(u, NativeUtf16Pos::from_wit(u.to_wit().unwrap()).unwrap());
        for r in [
            NativeLspRequest::Hover,
            NativeLspRequest::Definition,
            NativeLspRequest::Declaration,
            NativeLspRequest::TypeDefinition,
            NativeLspRequest::Implementation,
            NativeLspRequest::References,
            NativeLspRequest::FollowLink,
        ] {
            assert_eq!(r, NativeLspRequest::from_wit(r.to_wit().unwrap()).unwrap());
        }
    }

    /// `Many` crosses as `list<effect>`: `to_wit` flattens, `from_wit` rebuilds
    /// `Many` when the list has >1 element. Nested `Many` flattens too
    /// (associativity), so `Many([a, Many([b, c])])` normalises to
    /// `Many([a, b, c])` — a semantic identity.
    #[test]
    fn many_flattens_and_rebuilds() {
        let many = NativeEffect::Many(vec![
            NativeEffect::RecordJump,
            NativeEffect::Many(vec![
                NativeEffect::BufferNext,
                NativeEffect::ClearSearchHighlight,
            ]),
        ]);
        let wit = many.to_wit().unwrap();
        assert_eq!(wit.len(), 3, "nested Many flattens to 3 atoms");
        let back = NativeEffect::from_wit(wit).unwrap();
        match back {
            NativeEffect::Many(list) => {
                assert_eq!(list.len(), 3);
                assert!(matches!(list[0], NativeEffect::RecordJump));
                assert!(matches!(list[1], NativeEffect::BufferNext));
                assert!(matches!(list[2], NativeEffect::ClearSearchHighlight));
            }
            other => panic!("expected Many, got {other:?}"),
        }
    }

    /// A single-element list reconstructs the atom (not a `Many`); an empty
    /// list is `Effect::None`.
    #[test]
    fn single_element_and_empty_list_normalise() {
        let one = NativeEffect::from_wit(vec![WitEffect::BufferNext]).unwrap();
        assert!(matches!(one, NativeEffect::BufferNext));
        let empty = NativeEffect::from_wit(Vec::new()).unwrap();
        assert!(matches!(empty, NativeEffect::None));
    }

    /// `Global` cannot cross yet (§4.1); it surfaces as a typed error, never a
    /// panic or a lossy encoding — even nested inside a `Many`, the error
    /// propagates out of the whole conversion.
    #[test]
    fn global_is_a_typed_error() {
        use lattice_grammar::CommandId;
        use lattice_grammar::command::CommandInvocation;

        let global = NativeEffect::Global {
            pattern: "TODO".into(),
            inverted: false,
            body: Box::new(CommandInvocation::of(CommandId::new(0))),
            lines: None,
        };
        let err = global.to_wit().expect_err("Global must not cross yet");
        assert!(err.contains("Global"), "error names the culprit: {err}");

        // Nested inside a Many, the error still propagates.
        let nested = NativeEffect::Many(vec![NativeEffect::RecordJump, global]);
        assert!(
            nested.to_wit().is_err(),
            "nested Global fails the whole list"
        );
    }

    /// PH7.3b2: `AppAction` now crosses (the `AppEffect` mirror landed). A
    /// representable `AppEffect` round-trips through the `effect` boundary; an
    /// `AppEffect::NarrowTrigger` (recursive `Range`) still propagates its typed
    /// error out of the `AppAction` arm.
    #[test]
    fn app_action_crosses_and_narrow_trigger_still_errors() {
        use lattice_grammar::app_effect::AppEffect;

        let app = NativeEffect::AppAction(AppEffect::SplitPaneVertical);
        assert_effect_round_trips(app);

        // A whole Many of AppActions round-trips too.
        assert_effect_round_trips(NativeEffect::Many(vec![
            NativeEffect::AppAction(AppEffect::Quit),
            NativeEffect::RecordJump,
            NativeEffect::AppAction(AppEffect::NextTab),
        ]));

        let narrow = NativeEffect::AppAction(AppEffect::NarrowTrigger { range: None });
        let err = narrow
            .to_wit()
            .expect_err("NarrowTrigger-carrying AppAction must not cross yet");
        assert!(
            err.contains("NarrowTrigger"),
            "error names the culprit: {err}"
        );
    }

    /// **OC.7a: the guest's seed text, caret and minor reach the native
    /// effect.**
    ///
    /// The direction that matters, and the one the feature is impossible
    /// without: a plugin mode has no `on_activate` (the `modes` seam exports
    /// `register-modes` and nothing else), so if these three do not cross, a
    /// guest opens a buffer it can never put a character into.
    ///
    /// Asserted per field rather than as a round-trip, because the reverse
    /// direction deliberately drops them — a native emitter's values have no
    /// guest-side meaning — so an equality test would be asserting the wrong
    /// thing.
    #[test]
    fn oc7a_guest_seed_reaches_the_native_open() {
        let wit = WitEffect::OpenSyntheticBuffer(WitOpenSyntheticBufferPayload {
            name: "*org-capture*".to_string(),
            mode_id: "org-mode".to_string(),
            content: Some("* TODO \n  body".to_string()),
            cursor: Some(WitPosition { line: 0, byte: 7 }),
            activate_minor: Some("org-capture-mode".to_string()),
        });
        match effect_from_wit(wit).expect("from_wit") {
            NativeEffect::OpenSyntheticBuffer {
                name,
                mode_id,
                content,
                cursor,
                activate_minor,
            } => {
                assert_eq!(name, "*org-capture*");
                assert_eq!(mode_id, "org-mode", "the capture buffer IS an org buffer");
                assert_eq!(content.as_deref(), Some("* TODO \n  body"));
                assert_eq!(cursor, Some(pos(0, 7)), "the `%?` point");
                assert_eq!(
                    activate_minor.as_deref(),
                    Some("org-capture-mode"),
                    "the minor carries C-c C-c / C-c C-k without putting them \
                     on every org buffer"
                );
            }
            other => panic!("wrong variant: {other:?}"),
        }
    }

    /// A guest that seeds nothing gets the pre-OC.7a effect exactly — the
    /// overwhelmingly common case must not have moved.
    #[test]
    fn oc7a_an_unseeded_open_is_unchanged() {
        let wit = WitEffect::OpenSyntheticBuffer(WitOpenSyntheticBufferPayload {
            name: "*plugins*".to_string(),
            mode_id: "plugin-manager-mode".to_string(),
            content: None,
            cursor: None,
            activate_minor: None,
        });
        match effect_from_wit(wit).expect("from_wit") {
            NativeEffect::OpenSyntheticBuffer {
                content,
                cursor,
                activate_minor,
                ..
            } => {
                assert!(content.is_none() && cursor.is_none() && activate_minor.is_none());
            }
            other => panic!("wrong variant: {other:?}"),
        }
    }
}
