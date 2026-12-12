//! `jump-list-mode`: where the cursor was before each big move, walked with
//! `<C-o>` / `<C-i>` (and `<Tab>`, which a terminal cannot tell from
//! `<C-i>`). Design: `docs/dev/architecture/jump-list.md`.
//!
//! One global ring of [`PositionEntry`]s tagged with the [`PositionSource`]
//! that pushed them (design.md §5.1.1): the jump walk reads the jumps, the
//! mark walk the named marks. The ring is a service ([`JumpListHandle`]),
//! registered by [`install`]; the host's recording funnel writes to it, and
//! this mode owns everything that reads it: the keys, their handlers and the
//! two mark-walk actions.
//!
//! The handlers answer with [`Effect::ShowJump`] (land on an entry, in a
//! buffer of any kind) or [`Effect::ViewBack`] (step a popup's trail of
//! followed links first), and learn what they cannot read themselves from
//! the host's [`JumpViews`]. The mode's keys rank beneath the major and the
//! user's bindings ([`KeymapRank::BelowMajor`]): they are defaults, and org's
//! `<Tab>` or a user's `<C-o>` win over them.

pub mod picker;

use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use lattice_core::BufferId;
use lattice_grammar::effect::{EchoLevel, Effect};
use lattice_grammar::registry::{ActionSpec, CommandRegistry};
use lattice_protocol::position::Position;

use crate::action_handler_registry::{ActionContext, ActionHandlerContribution};
use crate::buffer_store::BufferStoreHandle;
use crate::mode::{ActivationPolicy, KeymapRank};
use crate::{
    CapabilitySet, Keymap, KeymapEntry, LifecycleFuture, Mode, ModeContext, ModeId, ModeKind,
    keymap_entry,
};

/// `<C-o>`: back to an older jump. The name plugins reach it by
/// (`AppEffect::JumpHistoryBack`) too.
pub const BACK_ACTION: &str = "action:jump-history-back";
/// `<C-i>` / `<Tab>`: forward to a newer jump.
pub const FORWARD_ACTION: &str = "action:jump-history-forward";
/// Back through the named marks, in the order they were set. Unbound.
pub const MARKS_BACK_ACTION: &str = "action:walk-mark-history-back";
/// Forward through the named marks. Unbound.
pub const MARKS_FORWARD_ACTION: &str = "action:walk-mark-history-forward";

/// How many entries the ring keeps; the oldest goes first.
pub const JUMP_LIST_CAP: usize = 100;

/// Why an entry was pushed onto the ring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PositionSource {
    /// Pushed by "big motions": `gg`, `G`, search, `*`, `#`, `%`, a mark
    /// jump, switching buffers.
    AutoJump,
    /// Reserved: an explicit "remember here" (emacs `set-mark`). Nothing
    /// pushes it yet.
    ExplicitMark,
    /// Pushed on a plugin's or a picker's behalf (go-to-definition, a
    /// picker jump). Walked like [`Self::AutoJump`].
    PluginPush,
    /// `mX`: a named mark. Walked by the mark walk, not the jump walk.
    NamedMark(char),
}

/// One place the cursor was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PositionEntry {
    /// The buffer it was in. Whether the entry can still be reached is
    /// whether this buffer is still in the registry.
    pub buffer_id: BufferId,
    /// The cursor.
    pub position: Position,
    /// What pushed it.
    pub source: PositionSource,
    /// The view state a jump back must restore beyond the cursor: a
    /// terminal's scrollback offset (`0` is the live edge); `0` for every
    /// other buffer.
    pub anchor: u32,
}

impl PositionEntry {
    /// True for the entries `<C-o>` / `<C-i>` walk.
    pub fn is_jump(&self) -> bool {
        matches!(
            self.source,
            PositionSource::AutoJump | PositionSource::PluginPush
        )
    }

    /// True for the entries the mark walk reads.
    pub fn is_named_mark(&self) -> bool {
        matches!(self.source, PositionSource::NamedMark(_))
    }
}

/// The ring and the walk position in it.
///
/// `cursor == len` means "not walking": the next push appends. A walk moves
/// it to the entry it landed on, and a push made mid-walk drops the entries
/// after it, as vim does, so `<C-i>` cannot return to a future the user
/// branched away from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JumpList {
    entries: Vec<PositionEntry>,
    cursor: usize,
}

impl JumpList {
    /// An empty ring.
    pub fn new() -> Self {
        Self::default()
    }

    /// Record `entry`. A repeat of the newest entry (same buffer, position
    /// and source; the anchor is not compared, so scrolling a terminal does
    /// not make a new stop) is dropped; a push made mid-walk drops the
    /// entries after the walk position first; past [`JUMP_LIST_CAP`] the
    /// oldest goes. Leaves the walk at the end.
    pub fn push(&mut self, entry: PositionEntry) {
        if self.entries.last().is_some_and(|last| {
            last.buffer_id == entry.buffer_id
                && last.position == entry.position
                && last.source == entry.source
        }) {
            return;
        }
        if self.cursor < self.entries.len() {
            self.entries.truncate(self.cursor);
        }
        self.entries.push(entry);
        if self.entries.len() > JUMP_LIST_CAP {
            self.entries.remove(0);
        }
        self.cursor = self.entries.len();
    }

    /// Every entry, oldest first.
    pub fn entries(&self) -> &[PositionEntry] {
        &self.entries
    }

    /// The walk position: an index into [`Self::entries`], or its length
    /// when not walking.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Move the walk position; clamped to the length.
    pub fn set_cursor(&mut self, cursor: usize) {
        self.cursor = cursor.min(self.entries.len());
    }

    /// How many entries the ring holds.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True when nothing has been recorded.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Step `count` entries that satisfy `keep` from the walk position,
    /// towards older entries (`older`) or newer ones, and return the one
    /// landed on; the walk position moves to it. A count past the end stops
    /// at the last entry that qualifies. [`WalkEnd::AtStart`] /
    /// [`WalkEnd::AtEnd`] when not one step can be taken; the position is
    /// then left where it was.
    pub fn walk(
        &mut self,
        older: bool,
        count: u32,
        keep: impl Fn(&PositionEntry) -> bool,
    ) -> Result<PositionEntry, WalkEnd> {
        let mut at = None;
        let mut from = self.cursor;
        for _ in 0..count.max(1) {
            let next = if older {
                self.entries[..from].iter().rposition(&keep)
            } else {
                let start = from.saturating_add(1).min(self.entries.len());
                self.entries[start..]
                    .iter()
                    .position(&keep)
                    .map(|i| i + start)
            };
            let Some(index) = next else { break };
            at = Some(index);
            from = index;
        }
        let index = at.ok_or(if older {
            WalkEnd::AtStart
        } else {
            WalkEnd::AtEnd
        })?;
        self.cursor = index;
        Ok(self.entries[index])
    }
}

/// Why a walk took no step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalkEnd {
    /// Nothing older qualifies.
    AtStart,
    /// Nothing newer qualifies.
    AtEnd,
}

/// The shared ring, registered as a service by [`install`]. A `Mutex`
/// rather than an `ArcSwap`: every access is a short read-modify-write on
/// the editor's thread, and a picker that lists it copies what it needs.
#[derive(Debug, Clone, Default)]
pub struct JumpListHandle(Arc<Mutex<JumpList>>);

impl JumpListHandle {
    /// A handle over an empty ring.
    pub fn new() -> Self {
        Self::default()
    }

    /// Lock the ring. A panic while it was held cannot leave it
    /// inconsistent (every mutation is a single `Vec` operation and a
    /// cursor store), so a poisoned lock is taken as is.
    pub fn lock(&self) -> MutexGuard<'_, JumpList> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// What the jump list needs to know about the views it lands in, which only
/// the host can read. Registered by the host as a [`JumpViewsHandle`].
///
/// Both questions are about view state in general, not about a kind of
/// buffer: any view with scroll state worth restoring, or a back trail of
/// its own, answers them.
pub trait JumpViews: Send + Sync {
    /// The view state a jump to `buffer` must restore beyond the cursor: a
    /// terminal's scrollback offset (`0` is the live edge); `0` for every
    /// other buffer.
    fn anchor(&self, buffer: BufferId) -> u32;

    /// How many steps of its own back history the view showing `buffer`
    /// has: the help popup's trail of followed links for the popup buffer,
    /// `0` otherwise. `<C-o>` walks these before the jump list.
    fn back_depth(&self, buffer: BufferId) -> usize;
}

/// The service handle the host registers [`JumpViews`] under. Register and
/// look up this exact type: the service registry keys on it.
pub type JumpViewsHandle = Arc<dyn JumpViews>;

/// The minor mode owning `<C-o>`, `<C-i>`, `<Tab>` and the mark walk in
/// every buffer.
#[derive(Default)]
pub struct JumpListMode;

impl JumpListMode {
    /// The mode's id.
    pub fn mode_id() -> ModeId {
        ModeId::new("jump-list-mode")
    }
}

fn keymap_entries() -> &'static [KeymapEntry] {
    static ENTRIES: OnceLock<Vec<KeymapEntry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        vec![
            keymap_entry!(
                mode: Normal,
                chord: "<C-o>",
                doc: "Go to [count] older position in the jump list.",
                cmd: "action:jump-history-back"
            ),
            keymap_entry!(
                mode: Normal,
                chord: "<C-i>",
                doc: "Go to [count] newer position in the jump list.",
                cmd: "action:jump-history-forward"
            ),
            keymap_entry!(
                mode: Normal,
                chord: "<Tab>",
                doc: "Go to [count] newer position in the jump list (a terminal sends `<C-i>` as `<Tab>`).",
                cmd: "action:jump-history-forward"
            ),
        ]
    })
}

fn echo_error(text: impl Into<String>) -> Option<Effect> {
    Some(Effect::Echo {
        level: EchoLevel::Error,
        text: text.into(),
    })
}

/// One `<C-o>` (`older`) or `<C-i>` in the buffer `ctx` describes.
///
/// Going back from the end of the list first records where the cursor is,
/// so `<C-i>` can return to it, as vim does. A popup with a trail of
/// followed links steps that trail before the list.
fn walk_jumps(ctx: &ActionContext<'_>, older: bool) -> Option<Effect> {
    let list = ctx.services.get::<JumpListHandle>()?;
    let store = ctx.services.get::<BufferStoreHandle>()?;
    let views = ctx.services.get::<JumpViewsHandle>();
    let here = BufferId(ctx.buffer_id.0 as u32);
    if older && views.as_ref().is_some_and(|v| v.back_depth(here) > 0) {
        return Some(Effect::ViewBack);
    }
    // The view is read before the list is locked. The walk does read the
    // buffer registry under the list's lock (`land`'s reachability check);
    // that is safe because the host never holds the registry while it takes
    // the list.
    let anchor = views.as_ref().map_or(0, |v| v.anchor(here));
    let mut list = list.lock();
    if !list.entries().iter().any(PositionEntry::is_jump) {
        return echo_error("no jumps");
    }
    if older && list.cursor() == list.len() {
        let already_there = list
            .entries()
            .last()
            .is_some_and(|e| e.buffer_id == here && e.position == ctx.cursor);
        if !already_there {
            list.push(PositionEntry {
                buffer_id: here,
                position: ctx.cursor,
                source: PositionSource::AutoJump,
                anchor,
            });
            let newest = list.len().saturating_sub(1);
            list.set_cursor(newest);
        }
    }
    land(
        &mut list,
        &store,
        ctx,
        older,
        PositionEntry::is_jump,
        "jump list",
    )
}

/// One step of the mark walk: the named marks, in the order they were set.
fn walk_marks(ctx: &ActionContext<'_>, older: bool) -> Option<Effect> {
    let list = ctx.services.get::<JumpListHandle>()?;
    let store = ctx.services.get::<BufferStoreHandle>()?;
    let mut list = list.lock();
    if !list.entries().iter().any(PositionEntry::is_named_mark) {
        return echo_error("no marks");
    }
    land(
        &mut list,
        &store,
        ctx,
        older,
        PositionEntry::is_named_mark,
        "mark history",
    )
}

/// Walk to the next entry of the kind `keep` selects whose buffer is still
/// open, and show it.
fn land(
    list: &mut JumpList,
    store: &BufferStoreHandle,
    ctx: &ActionContext<'_>,
    older: bool,
    keep: fn(&PositionEntry) -> bool,
    label: &str,
) -> Option<Effect> {
    let count = ctx.count.map_or(1, |c| c.get());
    match list.walk(older, count, |e| {
        keep(e) && store.contains_buffer(e.buffer_id)
    }) {
        Ok(entry) => Some(Effect::ShowJump {
            target: entry.buffer_id,
            position: entry.position,
            anchor: entry.anchor,
        }),
        Err(WalkEnd::AtStart) => echo_error(format!("at start of {label}")),
        Err(WalkEnd::AtEnd) => echo_error(format!("at end of {label}")),
    }
}

impl Mode for JumpListMode {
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

    /// Every buffer, of every kind: a jump can be taken from anywhere.
    fn activation_policy(&self) -> ActivationPolicy {
        ActivationPolicy::Universal
    }

    /// The keys are vim's defaults: org's `<Tab>`, a foldable view's, and a
    /// user's own rebinding of any of them win.
    fn keymap_rank(&self) -> KeymapRank {
        KeymapRank::BelowMajor
    }

    fn keymap(&self) -> Keymap {
        Keymap::from_entries(keymap_entries())
    }

    fn action_handlers(&self) -> Vec<ActionHandlerContribution> {
        vec![
            ActionHandlerContribution {
                action_name: BACK_ACTION,
                handler: Arc::new(|ctx| walk_jumps(ctx, true)),
            },
            ActionHandlerContribution {
                action_name: FORWARD_ACTION,
                handler: Arc::new(|ctx| walk_jumps(ctx, false)),
            },
            ActionHandlerContribution {
                action_name: MARKS_BACK_ACTION,
                handler: Arc::new(|ctx| walk_marks(ctx, true)),
            },
            ActionHandlerContribution {
                action_name: MARKS_FORWARD_ACTION,
                handler: Arc::new(|ctx| walk_marks(ctx, false)),
            },
        ]
    }

    fn on_activate(&self, _ctx: ModeContext) -> LifecycleFuture<'_, Self::Guard> {
        Box::pin(async { Ok(()) })
    }
}

/// Declare the mode's four actions, so its keymap, its handlers and a
/// plugin's `AppEffect::JumpHistoryBack` (which the host runs by name)
/// resolve them. Their bodies are the handlers; the spec's own `apply` is
/// the no-op reached only when the mode is off.
pub fn register_jump_list_commands(registry: &mut CommandRegistry) {
    for (name, doc) in [
        (
            BACK_ACTION,
            "Vim's `<C-o>`: go to [count] older position in the jump list.",
        ),
        (
            FORWARD_ACTION,
            "Vim's `<C-i>` / `<Tab>`: go to [count] newer position in the jump list.",
        ),
        (
            MARKS_BACK_ACTION,
            "Walk backward through the named marks, in the order they were set. Unbound: \
             `g;` walks the change list.",
        ),
        (
            MARKS_FORWARD_ACTION,
            "Walk forward through the named marks, in the order they were set. Unbound: \
             `g,` walks the change list.",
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

/// Register the jump list's service, `jump-list-mode` and its actions.
pub fn install(boot: &mut impl crate::subsystem_boot::SubsystemBoot) {
    boot.register_service(JumpListHandle::new());
    boot.modes_mut()
        .register(JumpListMode)
        .expect("jump-list-mode registers without conflict");
    register_jump_list_commands(boot.commands_mut());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: u32) -> PositionEntry {
        PositionEntry {
            buffer_id: BufferId(1),
            position: Position::new(line, 0),
            source: PositionSource::AutoJump,
            anchor: 0,
        }
    }

    #[test]
    fn a_repeat_of_the_newest_entry_is_dropped() {
        let mut l = JumpList::new();
        l.push(at(1));
        l.push(at(1));
        assert_eq!(l.len(), 1);
        assert_eq!(l.cursor(), 1);
    }

    #[test]
    fn a_push_mid_walk_drops_the_entries_after_it() {
        let mut l = JumpList::new();
        for line in [1, 2, 3] {
            l.push(at(line));
        }
        l.set_cursor(1);
        l.push(at(9));
        let lines: Vec<u32> = l.entries().iter().map(|e| e.position.line).collect();
        assert_eq!(lines, vec![1, 9]);
        assert_eq!(l.cursor(), 2);
    }

    #[test]
    fn the_oldest_entry_goes_past_the_cap() {
        let mut l = JumpList::new();
        for line in 0..=JUMP_LIST_CAP as u32 {
            l.push(at(line));
        }
        assert_eq!(l.len(), JUMP_LIST_CAP);
        assert_eq!(l.entries()[0].position.line, 1);
        assert_eq!(l.cursor(), JUMP_LIST_CAP);
    }

    fn lines(l: &JumpList) -> Vec<u32> {
        l.entries().iter().map(|e| e.position.line).collect()
    }

    #[test]
    fn the_walk_steps_over_entries_it_does_not_keep() {
        let mut l = JumpList::new();
        for line in [1, 2, 3, 4] {
            l.push(at(line));
        }
        let even = |e: &PositionEntry| e.position.line.is_multiple_of(2);
        assert_eq!(l.walk(true, 1, even).map(|e| e.position.line), Ok(4));
        assert_eq!(l.walk(true, 1, even).map(|e| e.position.line), Ok(2));
        assert_eq!(l.walk(true, 1, even), Err(WalkEnd::AtStart));
        assert_eq!(l.cursor(), 1, "a failed step leaves the walk where it was");
        assert_eq!(l.walk(false, 1, even).map(|e| e.position.line), Ok(4));
        assert_eq!(l.walk(false, 1, even), Err(WalkEnd::AtEnd));
        assert_eq!(lines(&l), vec![1, 2, 3, 4], "walking never edits the list");
    }

    #[test]
    fn a_count_past_the_end_stops_at_the_last_entry() {
        let mut l = JumpList::new();
        for line in [1, 2, 3] {
            l.push(at(line));
        }
        assert_eq!(l.walk(true, 2, |_| true).map(|e| e.position.line), Ok(2));
        assert_eq!(l.walk(true, 9, |_| true).map(|e| e.position.line), Ok(1));
    }

    #[test]
    fn jump_list_mode_is_a_universal_minor_below_the_major() {
        assert_eq!(JumpListMode::mode_id().as_str(), "jump-list-mode");
        assert_eq!(JumpListMode.kind(), ModeKind::Minor);
        assert!(matches!(
            JumpListMode.activation_policy(),
            ActivationPolicy::Universal
        ));
        assert_eq!(JumpListMode.keymap_rank(), KeymapRank::BelowMajor);
    }

    #[test]
    fn jumps_and_marks_are_told_apart() {
        let mark = PositionEntry {
            source: PositionSource::NamedMark('a'),
            ..at(1)
        };
        assert!(at(1).is_jump() && !at(1).is_named_mark());
        assert!(mark.is_named_mark() && !mark.is_jump());
    }
}
