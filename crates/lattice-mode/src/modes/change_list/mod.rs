//! `change-list-mode`: vim's `g;` / `g,` over the buffer's change list.
//!
//! The document records where it was changed
//! ([`lattice_core::change_list`]); this mode owns everything that reads it:
//! the two chords, their handlers, the per-buffer walk position, and the
//! `edits-history` picker ([`picker`]) that `:history edits` opens. Design:
//! `docs/dev/architecture/change-list.md`.
//!
//! The handlers read the buffer's published snapshot and answer with
//! [`Effect::CursorMoveIn`], so the walk adds nothing to the host.

pub mod picker;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use lattice_core::change_list::WalkEnd;
use lattice_grammar::effect::{EchoLevel, Effect};
use lattice_grammar::registry::{ActionSpec, CommandRegistry};

use crate::action_handler_registry::{ActionContext, ActionHandlerContribution};
use crate::buffer_store::BufferStoreHandle;
use crate::mode::{ActivationPolicy, KeymapRank};
use crate::subsystem_boot::SubsystemBoot;
use crate::{
    CapabilitySet, Keymap, KeymapEntry, LifecycleFuture, Mode, ModeContext, ModeId, ModeKind,
    keymap_entry,
};

/// `g;`: step to an older change.
pub const OLDER_ACTION: &str = "action:change-list-older";
/// `g,`: step to a newer change.
pub const NEWER_ACTION: &str = "action:change-list-newer";

/// Where the last walk in a buffer landed: the entry's index, and the
/// sequence of the buffer's newest change when it did. A newer change than
/// that means the list moved on and the walk starts over, as in vim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WalkAt {
    index: usize,
    newest_seq: u64,
}

/// Each buffer's walk position, keyed by buffer id. Shared by the two
/// handlers. An entry is a few bytes and buffer ids are not reused, so a
/// closed buffer's entry is left in place rather than tracked out.
type Walks = Arc<Mutex<HashMap<u64, WalkAt>>>;

/// The minor mode owning `g;` / `g,` in every document.
#[derive(Default)]
pub struct ChangeListMode {
    walks: Walks,
}

impl ChangeListMode {
    /// The mode's id.
    pub fn mode_id() -> ModeId {
        ModeId::new("change-list-mode")
    }
}

fn keymap_entries() -> &'static [KeymapEntry] {
    static ENTRIES: OnceLock<Vec<KeymapEntry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        vec![
            keymap_entry!(
                mode: Normal,
                chord: "g;",
                doc: "Go to [count] older position in the change list.",
                cmd: "action:change-list-older"
            ),
            keymap_entry!(
                mode: Normal,
                chord: "g,",
                doc: "Go to [count] newer position in the change list.",
                cmd: "action:change-list-newer"
            ),
        ]
    })
}

/// One step of `g;` (`older`) or `g,` in the buffer `ctx` describes.
fn walk(walks: &Walks, ctx: &ActionContext<'_>, older: bool) -> Option<Effect> {
    let store = ctx.services.get::<BufferStoreHandle>()?;
    let buffer = lattice_core::BufferId(ctx.buffer_id.0 as u32);
    let snapshot = store.handle_for(buffer)?.snapshot();
    let changes = Arc::clone(&snapshot.change_list);
    let text = &snapshot.buffer;
    let newest_seq = changes.newest().map_or(0, |c| c.seq);
    let count = ctx.count.map_or(1, |c| c.get());

    let mut walks = walks
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let from = walks
        .get(&ctx.buffer_id.0)
        .filter(|at| at.newest_seq == newest_seq)
        .map(|at| at.index);
    let on_newest = changes
        .newest()
        .is_some_and(|c| resting(text, c.position) == ctx.cursor);
    match changes.walk(from, on_newest, count, older) {
        Ok(index) => {
            walks.insert(ctx.buffer_id.0, WalkAt { index, newest_seq });
            let change = changes.get(index)?;
            Some(Effect::CursorMoveIn {
                target: buffer,
                position: resting(text, change.position),
            })
        }
        Err(end) => Some(Effect::Echo {
            level: EchoLevel::Error,
            text: match end {
                WalkEnd::Empty => "change list is empty",
                WalkEnd::AtStart => "at start of change list",
                WalkEnd::AtEnd => "at end of change list",
            }
            .to_string(),
        }),
    }
}

/// Where a Normal-mode cursor rests for a change at `at`: on the line's last
/// character when the change was recorded past it (an `x` at the end of a
/// line records the column after the text it left), and on the last line
/// when the position is past the end of the text. Mirrors the host's
/// `rest_normal_cursor_on_a_character`, so the walk compares and lands on the
/// positions the cursor can actually hold.
fn resting(
    text: &lattice_core::Buffer,
    at: lattice_protocol::position::Position,
) -> lattice_protocol::position::Position {
    let last_line = text.content_line_count().saturating_sub(1);
    let line = at.line.min(last_line);
    let byte = if at.byte < text.line_byte_len(line) {
        at.byte
    } else {
        let content = text.line(line).unwrap_or_default();
        let content = content.strip_suffix('\n').unwrap_or(&content);
        let content = content.strip_suffix('\r').unwrap_or(content);
        content
            .char_indices()
            .next_back()
            .map_or(0, |(start, _)| start as u32)
    };
    lattice_protocol::position::Position::new(line, byte)
}

impl Mode for ChangeListMode {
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

    /// Every document: a change list is a document's.
    fn activation_policy(&self) -> ActivationPolicy {
        ActivationPolicy::Global
    }

    /// `g;` / `g,` are vim's defaults: a major that binds either keeps it,
    /// and so does a user who rebinds it.
    fn keymap_rank(&self) -> KeymapRank {
        KeymapRank::BelowMajor
    }

    fn keymap(&self) -> Keymap {
        Keymap::from_entries(keymap_entries())
    }

    fn action_handlers(&self) -> Vec<ActionHandlerContribution> {
        let older = Arc::clone(&self.walks);
        let newer = Arc::clone(&self.walks);
        vec![
            ActionHandlerContribution {
                action_name: OLDER_ACTION,
                handler: Arc::new(move |ctx| walk(&older, ctx, true)),
            },
            ActionHandlerContribution {
                action_name: NEWER_ACTION,
                handler: Arc::new(move |ctx| walk(&newer, ctx, false)),
            },
        ]
    }

    fn on_activate(&self, _ctx: ModeContext) -> LifecycleFuture<'_, Self::Guard> {
        Box::pin(async { Ok(()) })
    }
}

/// Declare the mode's two actions, so its keymap and handlers resolve them
/// by name. Their bodies are the handlers; the spec's own `apply` is the
/// no-op reached only when the mode is off.
pub fn register_change_list_commands(registry: &mut CommandRegistry) {
    for (name, doc) in [
        (
            OLDER_ACTION,
            "Vim's `g;`: go to [count] older position in the change list.",
        ),
        (
            NEWER_ACTION,
            "Vim's `g,`: go to [count] newer position in the change list.",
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
}

/// Register `change-list-mode` and its actions. The picker joins the picker
/// registry separately ([`picker::register`]), once boot builds it.
pub fn install(boot: &mut impl SubsystemBoot) {
    boot.modes_mut()
        .register(ChangeListMode::default())
        .expect("change-list-mode registers without conflict");
    register_change_list_commands(boot.commands_mut());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn change_list_mode_is_a_global_minor() {
        assert_eq!(ChangeListMode::mode_id().as_str(), "change-list-mode");
        assert_eq!(ChangeListMode::default().kind(), ModeKind::Minor);
        assert!(matches!(
            ChangeListMode::default().activation_policy(),
            ActivationPolicy::Global
        ));
        assert_eq!(
            ChangeListMode::default().keymap_rank(),
            KeymapRank::BelowMajor
        );
    }
}
