//! `KeymapRegistry` -- the public, layered keymap engine the
//! input dispatcher consults. Audit slice 8.c of the M3
//! refactor; see `docs/dev/architecture/keymap-architecture.md` for the design.
//!
//! ## Five-layer model (DESIGN.md §5.2.3)
//!
//! Bindings live in five layers, in priority order
//! (`Builtin < MajorMode < MinorMode(_) < User < Buffer`):
//!
//! 1. **Builtin** -- the default vim keymap, registered at
//!    startup from the existing `KeymapEntry` catalog.
//! 2. **MajorMode** -- per-major-mode (rust, markdown, ...)
//!    additions / overrides.
//! 3. **MinorMode** -- pushed/popped layers
//!    (active-snippet, completion-popup, picker, chord-capture).
//!    One layer per [`ModeId`]: re-pushing the same mode replaces
//!    that layer's bindings rather than stacking a sibling.
//! 4. **User** -- compiled `init.rs` bindings.
//! 5. **Buffer** -- per-buffer ad-hoc bindings (`:nmap <buffer>`).
//!
//! ## Wait-free reads, mailbox-style writes (in spirit)
//!
//! Reads (`lookup`) walk one merged trie per `BindingMode` --
//! the layers are physically merged into the read structure on
//! every write. Read cost is one `ArcSwap::load` + the trie
//! walk (audit slice 8.b: ~17ns single-chord, ~43ns three-chord).
//!
//! Writes (`bind` / `unbind` / `push_layer` / `pop_layer`)
//! take a brief mutex on the layer stack, mutate the affected
//! per-mode tries, rebuild the merged structure for every mode
//! that changed, and `ArcSwap::store` it. The mutex covers
//! pure in-memory work (no I/O); typical write completes in
//! sub-millisecond per the slice 8.b merge bench (~444 ns per
//! layer-merge × 6 modes = ~3 µs worst case).
//!
//! Writes are infrequent (startup catalog enumeration; minor-
//! mode push/pop on UI events; user `:bind` / `:unmap`); the
//! brief lock has no correctness exposure to the keystroke
//! path because reads never touch it.
//!
//! ## Gating: always-on vs. mode layers
//!
//! `Builtin`, `User` and `Buffer` are always on. `MajorMode(id)` and
//! `MinorMode(id)` layers fire only when the caller names `id` in the
//! `active_modes` slice passed to [`KeymapHandle::lookup_with_context`]
//! (active major first, then minors in activation order). A gated layer
//! overlays the always-on merge, so an active mode's chord wins even over
//! a `User` rebind of the same chord.
//!
//! # Examples
//!
//! ```
//! use lattice_grammar::{CommandId, CommandInvocation, SourceLocation};
//! use lattice_keymap::{BindingMode, KeymapHandle, KeymapLayer, LookupResult, ModeId};
//! use lattice_keymap::{KeymapCapability, KeymapError};
//! use lattice_protocol::KeyChord;
//!
//! let keymap = KeymapHandle::new();
//! let cap = KeymapCapability::Full;
//! let src = || SourceLocation::synthetic("doc");
//! let (builtin_w, diff_w) = (CommandId::new(1), CommandId::new(2));
//!
//! keymap.try_bind_chord_string(cap, KeymapLayer::Builtin, BindingMode::Normal, "w",
//!     CommandInvocation::of(builtin_w), src()).unwrap();
//! let diff = ModeId::new("diff-mode");
//! keymap.try_bind_chord_string(cap, KeymapLayer::MinorMode(diff), BindingMode::Normal, "w",
//!     CommandInvocation::of(diff_w), src()).unwrap();
//!
//! let fired = |active: &[ModeId]| match keymap.lookup_with_context(
//!     BindingMode::Normal, &[KeyChord::char('w')], active,
//! ) {
//!     LookupResult::Bound { command, .. } => Some(command.command.command),
//!     _ => None,
//! };
//! assert_eq!(fired(&[]), Some(builtin_w)); // diff-mode not active here
//! assert_eq!(fired(&[diff]), Some(diff_w)); // active mode shadows the builtin
//!
//! // Capabilities scope writes: user config cannot touch the builtin layer.
//! let denied = keymap.try_bind_chord_string(KeymapCapability::User, KeymapLayer::Builtin,
//!     BindingMode::Normal, "x", CommandInvocation::of(builtin_w), src());
//! assert!(matches!(denied, Err(KeymapError::CapabilityDenied { .. })));
//! ```

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use arc_swap::ArcSwap;
use lattice_grammar::{CommandId, CommandInvocation, SourceLocation};
use lattice_protocol::chord::{ChordParseError, KeyChord, parse_chord_sequence};

use crate::resolution::{Continuation, KeymapResolution, LayerHit};
use crate::{
    BindingMode, BoundCommand, CharArg, ChordPattern, KeymapLayer, KeymapTrie, LookupResult, ModeId,
};

/// Privilege bundle a writer presents when calling
/// capability-gated bind APIs (slice 8.h). Mirrors the WIT
/// `keymap-write` capability variants in DESIGN.md §5.5: the
/// host hands one of these to every caller of the registry --
/// built-in startup, the user's compiled `init.rs`, each loaded
/// plugin -- and the registry enforces the layer scope before
/// committing any write.
///
/// Today the enforcement runs purely in-process (no WASM host
/// has landed yet). When the plugin host is built, the WIT
/// `bind` / `unbind` / `push-layer` / `pop-layer` host functions
/// translate the caller's manifest-declared capability into one
/// of these variants and call through `try_*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeymapCapability {
    /// Unrestricted: write to any layer. Reserved for the host's
    /// startup pass that registers the built-in catalog.
    Full,
    /// Write only to [`KeymapLayer::User`]. The compiled
    /// `init.rs` runs with this capability at boot. Mirror of
    /// the WIT "user" capability; denies writes to `Builtin`,
    /// `MajorMode`, `MinorMode(_)`, and `Buffer`.
    User,
    /// Write to any [`KeymapLayer::MinorMode`] or
    /// [`KeymapLayer::Buffer`] layer. Plugins receive this when
    /// their manifest declares `keymap-write:minor-mode` --
    /// permits transient overlays (custom modes, popup
    /// overrides) but denies writes to `Builtin` / `MajorMode` /
    /// `User`.
    MinorMode,
    /// Write only to a single specified [`KeymapLayer::MinorMode`]
    /// identified by its [`ModeId`]. Mirror of the WIT
    /// `keymap-write:plugin-layer` variant: each subsystem
    /// (plugin, user init.rs extending an existing mode) gets
    /// a capability scoped to one specific mode's keymap layer
    /// — e.g. `OwnedLayer { mode_id: ModeId::new("diff-mode") }`
    /// authorises writes only to the `diff-mode` layer.
    ///
    /// K.1.b (2026-05-30): re-keyed from opaque `LayerId` to
    /// `ModeId` so the capability names the mode it targets
    /// directly. Matches emacs's `(:map foo-mode-map ...)`
    /// shape: the binding is scoped to the mode, lives + dies
    /// with the mode's activation lifecycle.
    OwnedLayer {
        /// The one mode whose layer (`MinorMode(mode_id)` or
        /// `MajorMode(mode_id)`) this capability may write.
        mode_id: ModeId,
    },
}

/// Errors returned by the capability-gated bind APIs.
/// Slice 8.h.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeymapError {
    /// The supplied capability doesn't authorise writes to the
    /// requested layer. Surfaced to the host so it can echo
    /// `:bind` / `:unmap` errors and so plugin manifests that
    /// claim the wrong scope fail loudly at first registration.
    CapabilityDenied {
        /// The capability the caller presented.
        capability: KeymapCapability,
        /// The layer it tried to write (for `try_push_layer`, the layer
        /// the push would have created).
        layer: KeymapLayer,
    },
    /// The supplied chord string couldn't be parsed.
    InvalidChord(ChordParseError),
}

impl std::fmt::Display for KeymapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KeymapError::CapabilityDenied { capability, layer } => write!(
                f,
                "keymap capability {capability:?} cannot write to {layer:?}",
            ),
            KeymapError::InvalidChord(e) => write!(f, "invalid chord: {e:?}"),
        }
    }
}

impl std::error::Error for KeymapError {}

/// OM.2b: what `<leader>` expands to unless the host sets otherwise.
///
/// `<Space>` rather than vim's historical `\\`. Vim's default is an artifact of
/// `\\` being one of the few unbound keys in 1991; the modern vim world
/// overwhelmingly maps leader to space, and nvim-orgmode's documented bindings
/// assume it. Convention beats historical accuracy on a surface this
/// muscle-memory-bound (the standing "UX follows convention" rule).
pub const DEFAULT_LEADER: &str = "<Space>";

/// Expand every `<leader>` / `<Leader>` token in `chord_str` to `leader`.
///
/// Textual, before parsing, and everywhere in the sequence rather than only at
/// the front — vim expands `<Leader>` wherever it appears, and a chord like
/// `g<leader>x` is legal there.
///
/// A `leader` value that does not itself parse is not this function's problem:
/// the expanded string goes through `parse_chord_sequence` like any other, so a
/// malformed `keymap.leader` surfaces as an ordinary `InvalidChord` on each
/// binding that used it — skipped and logged, never a panic.
///
/// Only the exact spellings `<leader>` and `<Leader>` are recognised (not
/// `<LEADER>`). Most callers want [`KeymapHandle::expand_leader`], which
/// supplies the registry's configured leader.
///
/// # Examples
///
/// ```
/// use lattice_keymap::{DEFAULT_LEADER, expand_leader};
///
/// assert_eq!(expand_leader("<leader>ff", DEFAULT_LEADER), "<Space>ff");
/// assert_eq!(expand_leader("g<Leader>x", ","), "g,x");
/// assert_eq!(expand_leader("gd", ","), "gd");
/// ```
pub fn expand_leader(chord_str: &str, leader: &str) -> String {
    if !chord_str.contains("<leader>") && !chord_str.contains("<Leader>") {
        // The overwhelmingly common case: no allocation, no scan cost beyond
        // the two `contains`.
        return chord_str.to_string();
    }
    chord_str
        .replace("<leader>", leader)
        .replace("<Leader>", leader)
}

/// Returns `true` when `capability` authorises writes to
/// `layer`. The check is the only place layer scope is
/// enforced -- every capability-gated API funnels through here.
fn capability_allows(capability: KeymapCapability, layer: KeymapLayer) -> bool {
    match (capability, layer) {
        (KeymapCapability::Full, _) => true,
        (KeymapCapability::User, KeymapLayer::User) => true,
        (KeymapCapability::MinorMode, KeymapLayer::MinorMode(_) | KeymapLayer::Buffer) => true,
        // OM.2: `OwnedLayer` authorises the named mode's OWN layer, whichever
        // kind the mode is. A plugin-declared MAJOR (`org-mode`) writes to
        // `MajorMode(org-mode)` under exactly the same gate a plugin minor
        // writes to `MinorMode(...)` — the capability names a mode, and a mode
        // has one layer. Restricting it to minors would have meant handing a
        // plugin major a broader capability to do a narrower thing.
        (
            KeymapCapability::OwnedLayer { mode_id: cap_mode },
            KeymapLayer::MinorMode(layer_mode) | KeymapLayer::MajorMode(layer_mode),
        ) => cap_mode == layer_mode,
        _ => false,
    }
}

/// Stable id for a registered layer. Issued by
/// [`KeymapHandle::push_layer`] (minor-mode overlays, per-buffer
/// bindings); the caller passes it to [`KeymapHandle::pop_layer`] to
/// remove the layer. Layers created implicitly by a `bind` also get one
/// internally, but it is never handed out — remove those with
/// [`KeymapHandle::remove_layer`].
///
/// Ids are allocated from a per-registry counter starting at 1 and are
/// never reused within that registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LayerId(u32);

impl LayerId {
    /// The underlying counter value — for logging and diagnostics only; it
    /// carries no priority or ordering meaning between layers.
    pub fn raw(self) -> u32 {
        self.0
    }
}

/// One layer in the registry's stack. Per-layer bindings are
/// keyed by `BindingMode` so the merge can route a `Normal` ->
/// `Normal` (and not bleed `Visual` bindings into Normal lookup).
#[derive(Debug, Clone)]
struct RegistryLayer {
    /// Where this layer sits in priority order. The vec is
    /// sorted ascending by this; merges run lowest -> highest.
    layer: KeymapLayer,
    /// Stable id (only meaningful for `MinorMode` and `Buffer`
    /// layers that the caller may want to pop later).
    id: LayerId,
    /// Human-readable label for `:describe-key` provenance.
    /// "builtin", "major:rust", "minor:completion-popup", ...
    label: String,
    /// Per-mode tries.
    modes: HashMap<BindingMode, KeymapTrie>,
}

/// One mode's layer as the lookup reads it: its tries, and whether it ranks
/// beneath the always-on layers ([`KeymapHandle::rank_beneath_always_on`]).
#[derive(Debug, Clone)]
struct GatedLayer {
    tries: Arc<HashMap<BindingMode, KeymapTrie>>,
    beneath: bool,
}

/// Per-mode layers, keyed by the mode that gates them, and whether any of
/// them ranks beneath the always-on layers: when none does, a lookup reads
/// the layers in one pass.
#[derive(Debug, Clone, Default)]
struct GatedModeTries {
    by_mode: HashMap<ModeId, GatedLayer>,
    any_beneath: bool,
}

/// Normal-mode chords per command, with the layer each came from (MARG.2).
pub type ReverseCache = HashMap<CommandId, Vec<(KeyChord, KeymapLayer)>>;

/// Wait-free read cell. The current merged-across-layers
/// per-mode trie set. Rebuilt by writers; read by every
/// keystroke.
#[derive(Debug, Default, Clone)]
struct MergedKeymap {
    by_mode: HashMap<BindingMode, KeymapTrie>,
}

/// Internal registry state, behind the registry's mutex.
/// Holds the per-layer trie tables; the merged cell is
/// rebuilt from this on every write.
struct RegistryInner {
    layers: Vec<RegistryLayer>,
    next_layer_id: u32,
    /// The modes ranked beneath the always-on layers. Kept here rather than
    /// on a layer, so a rank set before the mode's layer is pushed (or kept
    /// across a re-push) still holds.
    beneath_always_on: std::collections::HashSet<ModeId>,
}

impl RegistryInner {
    fn new() -> Self {
        Self {
            layers: Vec::new(),
            next_layer_id: 1,
            beneath_always_on: std::collections::HashSet::new(),
        }
    }

    /// Mutate (insert if absent) the per-layer trie for
    /// `(layer, mode)`. Returns a mutable reference. Maintains
    /// the layer-vec sort.
    fn layer_mut(&mut self, layer: KeymapLayer, label_for_new: &str) -> &mut RegistryLayer {
        if let Some(pos) = self.layers.iter().position(|l| l.layer == layer) {
            return &mut self.layers[pos];
        }
        let id = LayerId(self.next_layer_id);
        self.next_layer_id += 1;
        let new = RegistryLayer {
            layer,
            id,
            label: label_for_new.to_string(),
            modes: HashMap::new(),
        };
        // Insert sorted ascending by KeymapLayer.
        let pos = self
            .layers
            .iter()
            .position(|l| l.layer > layer)
            .unwrap_or(self.layers.len());
        self.layers.insert(pos, new);
        &mut self.layers[pos]
    }

    /// Merge **only** the always-on layers (Builtin + User +
    /// Buffer). Both `MajorMode` and `MinorMode` layers are
    /// excluded: a lookup adds the ones active in its buffer (see
    /// [`KeymapHandle::lookup_with_context`]).
    ///
    /// A major-mode keymap must be gated by the active major exactly
    /// as a minor-mode keymap is gated by active minors. Merged here,
    /// its chords would fire in EVERY buffer: `ai-conversation`'s `i`
    /// would enter Insert from the read-only dashboard.
    fn build_always_on_merged(&self) -> MergedKeymap {
        let mut merged = MergedKeymap::default();
        for layer in &self.layers {
            if matches!(
                layer.layer,
                KeymapLayer::MinorMode(_) | KeymapLayer::MajorMode(_)
            ) {
                continue;
            }
            for (mode, trie) in &layer.modes {
                let target = merged.by_mode.entry(*mode).or_default();
                target.merge_over(trie);
            }
        }
        merged
    }

    /// Snapshot the per-`ModeId` gated tries for the read-side
    /// cache — both `MajorMode` and `MinorMode` layers, keyed by
    /// their `ModeId`. Each value is the full per-`BindingMode`
    /// trie set for that mode's keymap layer. The keystroke path
    /// consults this map for each entry of the active-mode slice
    /// (the active major first, then minors in activation order —
    /// last-wins). A `ModeId`
    /// identifies exactly one registered mode, which has exactly
    /// one kind, so major and minor entries never collide.
    fn build_gated_mode_tries(&self) -> GatedModeTries {
        let mut out = GatedModeTries::default();
        for layer in &self.layers {
            let mode_id = match layer.layer {
                KeymapLayer::MajorMode(id) | KeymapLayer::MinorMode(id) => id,
                _ => continue,
            };
            let beneath = self.beneath_always_on.contains(&mode_id);
            out.any_beneath |= beneath;
            out.by_mode.insert(
                mode_id,
                GatedLayer {
                    tries: Arc::new(layer.modes.clone()),
                    beneath,
                },
            );
        }
        out
    }
}

/// Keymap registry. Cheap to clone (`Arc`-backed); every
/// caller (App, plugins, the future WIT host) holds a
/// [`KeymapHandle`] that wraps the same underlying registry.
///
/// Construction: [`KeymapRegistry::new`] returns an empty
/// registry; the App's startup pass enumerates the
/// `KeymapEntry` catalog and calls `bind` for each entry into
/// `KeymapLayer::Builtin`.
pub struct KeymapRegistry {
    inner: Mutex<RegistryInner>,
    /// OM.2b: the chord `<leader>` expands to when a binding is
    /// REGISTERED by string. Default [`DEFAULT_LEADER`]; the host sets
    /// it from the `keymap.leader` option at boot.
    ///
    /// Expansion happens at bind time, never at lookup time — the
    /// keystroke path must not learn a new concept for this, and a
    /// binding that has landed is an ordinary chord sequence with no
    /// memory of how it was spelled. The consequence, stated rather
    /// than hidden: changing `keymap.leader` after boot does not move
    /// bindings that already landed (`emacs-keys-prefix` had the same
    /// shape before it was made live).
    leader: ArcSwap<String>,
    /// Cached merge of the **always-on** layers only
    /// (`Builtin + User + Buffer`). Wait-free read; rebuilt by
    /// writers. Mode layers are in `gated_mode_tries`.
    merged: Arc<ArcSwap<MergedKeymap>>,
    /// The tries of each major and minor mode. Wait-free read;
    /// consulted per-keystroke for each mode active in the buffer
    /// by [`KeymapHandle::lookup_with_context`]. Rebuilt by
    /// writers alongside `merged`.
    gated_mode_tries: Arc<ArcSwap<GatedModeTries>>,
    /// (C′) Set by a write that only touched its own layer's trie,
    /// cleared by [`Self::ensure_derived_fresh`] on the next read.
    /// See that method for the measurement that motivated it.
    derived_dirty: std::sync::atomic::AtomicBool,
    /// VM.4: the command registry the motion mirror asks "is this a motion?".
    ///
    /// `None` until the host sets it, and harmless while `None`: nothing is
    /// mirrored, which is what a bare `KeymapHandle::new()` in a unit test
    /// wants. Setting it RESCANS every existing layer, so it doesn't matter
    /// when boot sets it relative to the first bind. The guarantee this exists
    /// for must not depend on one line staying above another.
    ///
    /// Held as the live `ArcSwap` handle rather than a snapshot, so a motion a
    /// plugin registers at runtime is visible to the next bind of its keymap.
    commands: arc_swap::ArcSwapOption<lattice_grammar::CommandRegistryHandle>,
    /// MARG.2 (2026-06-03): reverse cache for the keybinding
    /// annotator surface. Indexes Normal-mode bindings by
    /// [`CommandId`] so `:` line command completion can show
    /// `<C-w>v` next to `:split-pane-vertical` (see
    /// `docs/dev/architecture/marginalia.md` §6). Rebuilt
    /// alongside `merged` at every bind / unbind / push /
    /// pop. Wait-free read.
    ///
    /// Coverage limits (v1):
    /// - **Normal mode only.** The `:` line completion picker
    ///   surfaces "what keybinding fires this command" — the
    ///   useful answer is Normal-mode chord (where operators /
    ///   motions / window commands live). Insert-mode
    ///   bindings (`<C-x><C-o>` etc.) get their own annotator
    ///   slice if/when needed.
    /// - **Literal-only paths.** Bindings whose chord path
    ///   contains `ChordPattern::CharLiteral` (e.g.
    ///   `f<char>`, `m<char>`) are skipped: the marginalia
    ///   column wants a clean chord-only sequence, not a
    ///   placeholder. Such commands still show in
    ///   `:describe-command`; the annotator just doesn't
    ///   prepend the chord.
    /// - **First-binding-wins.** When multiple chords bind
    ///   the same command, the first one encountered during
    ///   the trie walk is stored. Alternates remain
    ///   reachable via `:describe-command`. MRU-influenced
    ///   "pick the chord the user actually uses" is a
    ///   post-v1 follow-up flagged in marginalia.md §8.
    /// - **Layer provenance.** Each entry now carries the
    ///   [`KeymapLayer`] alongside the chord so the completion
    ///   margin can show which mode provides the binding and
    ///   filter by active modes (MARG.3).
    pub(crate) reverse_cache: Arc<ArcSwap<ReverseCache>>,
}

impl KeymapRegistry {
    /// An empty registry (no layers, leader [`DEFAULT_LEADER`], no command
    /// registry — so no motion mirroring until
    /// [`KeymapHandle::set_command_registry`]). Callers normally use
    /// [`KeymapHandle::new`], which wraps exactly this.
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(RegistryInner::new()),
            derived_dirty: std::sync::atomic::AtomicBool::new(false),
            commands: arc_swap::ArcSwapOption::empty(),
            leader: ArcSwap::from_pointee(DEFAULT_LEADER.to_string()),
            merged: Arc::new(ArcSwap::from_pointee(MergedKeymap::default())),
            gated_mode_tries: Arc::new(ArcSwap::from_pointee(GatedModeTries::default())),
            reverse_cache: Arc::new(ArcSwap::from_pointee(HashMap::new())),
        })
    }

    /// MARG.2 (2026-06-03): rebuild + store the Normal-mode
    /// reverse cache. Called by every write site after the
    /// `merged` ArcSwap has been stored. Cheap: walks the
    /// Normal-mode trie once (O(N) over bound chords).
    ///
    /// Also walks the gated mode tries (`MinorMode` / `MajorMode`
    /// layers) that the always-on merged trie excludes — most
    /// notably emacs-keys-mode chords, which are registered at
    /// `KeymapLayer::MinorMode(emacs-keys-mode)` and would
    /// otherwise be invisible to the completion margin's
    /// `KeybindingAnnotator`.
    /// (C′) Rebuild the derived state IF a write marked it stale.
    ///
    /// `merged`, `gated_mode_tries` and `reverse_cache` are all pure
    /// functions of the layer set. Rebuilding them on every `bind` made
    /// a burst of N bindings O(N²) — three full rebuilds per binding —
    /// which measured at **734.8 ms for `register_normal_bindings`
    /// alone** and ~1.1 s of a 1.4 s `Editor::boot`, paid at every real
    /// editor start, not just in tests.
    ///
    /// So writes now only touch their own layer's trie and set the
    /// flag; the rebuild happens once, here, on the next read. Boot's
    /// ~1000 bindings become ~1000 cheap inserts and ONE rebuild.
    ///
    /// `push_layer` / `pop_layer` still rebuild eagerly, so activating
    /// a mode never leaves a keystroke to pay for it — the residual
    /// exposure is a keystroke immediately after a direct `bind()`,
    /// which is `:map` and plugin binds only.
    fn ensure_derived_fresh(&self) {
        // The flag is cleared AFTER the stores, never before.
        //
        // Clearing first is a race, and a real one: a second thread
        // reads `false`, takes the fast path, and loads an `ArcSwap`
        // the first thread has not published yet. It surfaced as three
        // `input::tests` chord tests that passed alone and failed in
        // the full parallel run — exactly the shape of this bug.
        if !self
            .derived_dirty
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return;
        }
        let inner = self.inner.lock().expect("registry mutex");
        // Re-check under the lock: another rebuilder may have finished
        // while we waited, in which case its `Release` store already
        // published everything we would rebuild.
        if !self
            .derived_dirty
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return;
        }
        let merged = inner.build_always_on_merged();
        let minors = inner.build_gated_mode_tries();
        self.merged.store(Arc::new(merged));
        self.gated_mode_tries.store(Arc::new(minors));
        self.rebuild_reverse_cache();
        // Release: a reader observing `false` through the Acquire load
        // above is guaranteed to see these stores.
        self.derived_dirty
            .store(false, std::sync::atomic::Ordering::Release);
        drop(inner);
    }

    fn rebuild_reverse_cache(&self) {
        let merged = self.merged.load();
        let mut cache = build_reverse_cache_from_merged(&merged);
        // K.1.c (2026-05-30): also walk gated mode tries so
        // MinorMode/MajorMode bindings (e.g. emacs-keys-mode's
        // <C-x><C-f> → ex:files) appear in the command
        // completion margin's keybinding annotation column.
        // MARG.3 (2026-07-15): preserves bound.layer for mode
        // provenance.
        let gated = self.gated_mode_tries.load();
        for per_mode in gated.by_mode.values() {
            if let Some(trie) = per_mode.tries.get(&BindingMode::Normal) {
                trie.walk_bindings(|path, bound| {
                    let mut chords: Vec<KeyChord> = Vec::with_capacity(path.len());
                    for seg in path {
                        match seg {
                            ChordPattern::Literal(c) => chords.push(*c),
                            ChordPattern::CharLiteral(_) => return,
                        }
                    }
                    if chords.is_empty() {
                        return;
                    }
                    let layer = bound.layer;
                    // First-binding-wins: the always-on pass was
                    // processed first, so a command bound at User
                    // or Buffer level retains its higher-priority
                    // chord in the display.
                    cache
                        .entry(bound.command.command)
                        .or_insert_with(|| chords.into_iter().map(|c| (c, layer)).collect());
                });
            }
        }
        self.reverse_cache.store(Arc::new(cache));
    }
}

impl Default for KeymapRegistry {
    fn default() -> Self {
        // Allow `KeymapRegistry::default()` for tests without
        // forcing the Arc wrap. Consumers should still go
        // through `KeymapHandle`.
        Self {
            inner: Mutex::new(RegistryInner::new()),
            leader: ArcSwap::from_pointee(DEFAULT_LEADER.to_string()),
            derived_dirty: std::sync::atomic::AtomicBool::new(false),
            commands: arc_swap::ArcSwapOption::empty(),
            merged: Arc::new(ArcSwap::from_pointee(MergedKeymap::default())),
            gated_mode_tries: Arc::new(ArcSwap::from_pointee(GatedModeTries::default())),
            reverse_cache: Arc::new(ArcSwap::from_pointee(HashMap::new())),
        }
    }
}

/// MARG.2 (2026-06-03): walk the merged Normal-mode trie and
/// produce a `CommandId → Vec<(KeyChord, KeymapLayer)>` map for
/// the keybinding annotator. Skips bindings whose chord path
/// contains `ChordPattern::CharLiteral` (wildcard) since the
/// marginalia column wants a clean chord-only sequence.
/// First-binding-wins on collisions. The [`KeymapLayer`] from
/// each [`BoundCommand`](crate::BoundCommand) is preserved for
/// MARG.3 mode-aware filtering and provenance display.
fn build_reverse_cache_from_merged(merged: &MergedKeymap) -> ReverseCache {
    let mut out: ReverseCache = HashMap::new();
    let Some(trie) = merged.by_mode.get(&BindingMode::Normal) else {
        return out;
    };
    trie.walk_bindings(|path, bound| {
        let mut chords: Vec<KeyChord> = Vec::with_capacity(path.len());
        for seg in path {
            match seg {
                ChordPattern::Literal(c) => chords.push(*c),
                // Skip the whole binding when any segment is
                // a wildcard. Returning from the closure
                // skips THIS binding; the walker continues
                // with the next one.
                ChordPattern::CharLiteral(_) => return,
            }
        }
        if chords.is_empty() {
            return;
        }
        let layer = bound.layer;
        out.entry(bound.command.command)
            .or_insert_with(|| chords.into_iter().map(|c| (c, layer)).collect());
    });
    out
}

/// Is a binding in `layer` active on a buffer whose gated modes are
/// `active_modes`? Shared by [`KeymapHandle::resolve_trace`] and
/// [`KeymapHandle::continuations`] so the two never drift.
///
/// - Builtin / User / Buffer are always-on (they live in the always-on
///   merged trie `lookup_with_context` starts from).
/// - K.1.c fix (210da76c): a `MajorMode` layer is NOT always-on —
///   `build_always_on_merged` excludes it, and `lookup_with_context` folds it
///   in only when the buffer's active-mode slice names it. So a major-mode
///   binding is active iff it is THIS buffer's active major. Gate it exactly
///   like a minor (callers pass `ActiveModes::keymap_gated_ids()` — active
///   major first, then active minors). Hard-coding `MajorMode → true` made
///   `:describe-key` report every major's chords as firing in every buffer
///   (`i` → ai-conv-focus-prompt shown globally) — the introspection half of
///   the same bug 210da76c fixed on the dispatch side.
///
/// **Invariant:** this must agree with `lookup_with_context` for the same
/// `(layer, active_modes)` pair, or introspection contradicts dispatch.
fn layer_is_active(layer: KeymapLayer, active_modes: &[ModeId]) -> bool {
    match layer {
        KeymapLayer::Builtin | KeymapLayer::User | KeymapLayer::Buffer => true,
        KeymapLayer::MajorMode(id) | KeymapLayer::MinorMode(id) => active_modes.contains(&id),
    }
}

/// Render a trie path for display: literals through `Display for KeyChord`
/// (which escapes `<` and a bare space), wildcard descents as `{char}` —
/// the spelling `:describe-key` and `:keymap` already use for `f{char}` /
/// `'{mark}` style bindings.
fn render_chord_path(path: &[ChordPattern]) -> String {
    let mut out = String::new();
    for seg in path {
        match seg {
            ChordPattern::Literal(c) => out.push_str(&c.to_string()),
            ChordPattern::CharLiteral(_) => out.push_str("{char}"),
        }
    }
    out
}

/// Position of `mode` in [`BindingMode::all`] — the declaration order the
/// help output groups by, so continuation listings read Normal-first rather
/// than in `HashMap` order.
fn mode_order(mode: BindingMode) -> usize {
    BindingMode::all()
        .iter()
        .position(|&m| m == mode)
        .unwrap_or(usize::MAX)
}

/// Does `chord` overtype a Select-mode selection when nothing binds it?
///
/// The ONE definition of the rule. Select's overtype fallback calls it, and so
/// does the motion mirror when deciding what may be bound in Select. Two copies
/// of "what counts as typing" would drift apart, and a keymap that disagrees
/// with its dispatcher is exactly the bug VM.4 fixed.
///
/// Vim's rule (visual.txt, Select mode): "Printable characters, <NL> and <CR>
/// cause the selection to be deleted, and Vim enters Insert mode."
///
/// - A bare `Char` overtypes: any character, space and non-ASCII included.
/// - `<CR>` is `Special(Enter)`.
/// - `<NL>` has no key of its own; a terminal sends it as Ctrl-J.
///
/// Ctrl, Alt or Super otherwise make it a chord, not typing. Shift doesn't
/// count: Select strips it before the lookup, and a shifted letter arrives as
/// its uppercase `Char` anyway.
///
/// # Examples
///
/// ```
/// use lattice_keymap::overtypes_in_select;
/// use lattice_protocol::KeyChord;
/// use lattice_protocol::chord::SpecialKey;
///
/// assert!(overtypes_in_select(&KeyChord::char('x')));
/// assert!(overtypes_in_select(&KeyChord::special(SpecialKey::Enter)));
/// assert!(overtypes_in_select(&KeyChord::ctrl('j'))); // <NL>
/// assert!(!overtypes_in_select(&KeyChord::ctrl('d')));
/// assert!(!overtypes_in_select(&KeyChord::special(SpecialKey::Down)));
/// ```
pub fn overtypes_in_select(chord: &KeyChord) -> bool {
    use lattice_protocol::chord::{KeyKind, SpecialKey};
    let (ctrl, alt, super_) = (chord.mods.ctrl(), chord.mods.alt(), chord.mods.super_());
    match chord.key {
        KeyKind::Char(_) | KeyKind::Special(SpecialKey::Enter) if !ctrl && !alt && !super_ => true,
        KeyKind::Char('j') => ctrl && !alt && !super_,
        _ => false,
    }
}

/// May a binding at `path` live in Select without stealing typed text?
///
/// In Select a key that overtypes replaces the selection (select-mode.md §1,
/// §4), but the dispatcher consults the trie first, and a bound key, or the
/// prefix of a binding, takes the keystroke instead. Only the FIRST chord
/// matters, because that's the one looked up on a fresh keystroke. A `{char}`
/// wildcard in first position matches every printable, so it's never safe.
fn select_safe(path: &[ChordPattern]) -> bool {
    match path.first() {
        None | Some(ChordPattern::CharLiteral(_)) => false,
        Some(ChordPattern::Literal(chord)) => !overtypes_in_select(chord),
    }
}

// ── VM.4: a motion is live in Visual (and, when it can't be typed, Select) ──
//
// THE INVARIANT: in a layer's Visual or Select trie, a binding shares the
// Normal row's `Arc` at the same path IF AND ONLY IF it is the motion mirror.
//
// Identity is how the mirror recognises its own rows, so every write that
// would otherwise share an `Arc` gives the explicit copy its own allocation:
// an explicit Visual/Select write reusing the Normal row, a Normal write whose
// `Arc` an explicit Visual/Select row already holds, `bind_modes` naming Normal
// with a mirror mode, and a caller-built trie handed to `push_layer`.

/// The binding-modes a motion is live in beyond Normal.
///
/// Operator-pending is deliberately NOT here. A motion's operator rows are
/// `<op-prefix><chord>` expansions over the operator vocabulary (`Builtins`),
/// which lives downstream of this crate, so the host's `expand_grammar_rows`
/// applies it. Visual and Select need only the command's KIND, which this crate
/// can ask for, so they are a property of the keymap.
const MOTION_MIRROR_MODES: [BindingMode; 2] = [BindingMode::Visual, BindingMode::Select];

fn is_motion(commands: &lattice_grammar::CommandRegistry, bound: &BoundCommand) -> bool {
    commands
        .lookup(bound.command.command)
        .is_some_and(|spec| matches!(spec.kind, lattice_grammar::CommandKind::Motion))
}

/// Reconcile the Visual and Select mirrors of ONE Normal path after its Normal
/// binding changed from `old` to `new`.
///
/// Three rules, and each is something a naive "insert if absent" gets wrong:
///
/// 1. **A mirror follows its source.** A slot holding `old` BY IDENTITY is our
///    mirror, so it's replaced by `new` when `new` is a motion and removed
///    otherwise. Bind-if-absent alone would see the slot occupied and leave a
///    stale mirror pointing at a motion the Normal row no longer binds.
/// 2. **A deliberate binding is never touched.** A slot holding anything else
///    was written on purpose (Visual's `x` / `s` aliases, a mode's own Visual
///    override) and survives.
/// 3. **An empty slot is filled** when `new` is a motion, and, for Select,
///    when the path's first chord wouldn't overtype.
fn reconcile_motion_mirrors(
    layer: &mut RegistryLayer,
    commands: &lattice_grammar::CommandRegistry,
    path: &[ChordPattern],
    old: Option<&Arc<BoundCommand>>,
    new: Option<&Arc<BoundCommand>>,
) {
    let new_motion = new.filter(|b| is_motion(commands, b));
    for mode in MOTION_MIRROR_MODES {
        // Select only takes a motion whose first chord wouldn't overtype:
        // `w`, `f{char}`, `%` and `[[` stay Visual-only, while arrows,
        // Home/End, PageUp/PageDown and `<C-d>` / `<C-u>` extend in Select too.
        let mirrored = new_motion.filter(|_| mode != BindingMode::Select || select_safe(path));
        let (occupied, ours) = match layer.modes.get(&mode).and_then(|t| t.get(path)) {
            Some(held) => (true, old.is_some_and(|o| Arc::ptr_eq(held, o))),
            None => (false, false),
        };
        match (occupied, ours, mirrored) {
            (true, true, Some(n)) | (false, _, Some(n)) => {
                layer
                    .modes
                    .entry(mode)
                    .or_default()
                    .insert(path, Arc::clone(n));
            }
            (true, true, None) => {
                if let Some(trie) = layer.modes.get_mut(&mode) {
                    trie.remove(path);
                }
            }
            (true, false, _) | (false, _, None) => {}
        }
    }
}

/// Mirror every motion in a layer's Normal trie. For `push_layer`, which
/// installs caller-built tries without passing through `bind`, and for
/// `set_command_registry`'s rescan.
fn mirror_layer_motions(layer: &mut RegistryLayer, commands: &lattice_grammar::CommandRegistry) {
    let Some(normal) = layer.modes.get(&BindingMode::Normal) else {
        return;
    };
    let mut motions: Vec<(Vec<ChordPattern>, Arc<BoundCommand>)> = Vec::new();
    normal.walk_bindings(|path, bound| {
        if is_motion(commands, bound) {
            motions.push((path.to_vec(), Arc::clone(bound)));
        }
    });
    for (path, bound) in &motions {
        reconcile_motion_mirrors(layer, commands, path, None, Some(bound));
    }
}

/// An explicit Visual / Select write gets its own allocation when it would
/// otherwise share the Normal row's `Arc` (see THE INVARIANT above).
fn distinct_from_normal(
    layer: &RegistryLayer,
    path: &[ChordPattern],
    bound: &Arc<BoundCommand>,
) -> Arc<BoundCommand> {
    let shares = layer
        .modes
        .get(&BindingMode::Normal)
        .and_then(|t| t.get(path))
        .is_some_and(|normal| Arc::ptr_eq(normal, bound));
    if shares {
        Arc::new(BoundCommand::clone(bound))
    } else {
        Arc::clone(bound)
    }
}

/// A Normal write of `bound` at `path`: any Visual / Select row already holding
/// that same `Arc` got there by an explicit earlier write, not by the mirror,
/// so it gets its own allocation before the mirror looks at identity.
fn unshare_explicit_at(
    layer: &mut RegistryLayer,
    path: &[ChordPattern],
    bound: &Arc<BoundCommand>,
) {
    for mode in MOTION_MIRROR_MODES {
        let Some(trie) = layer.modes.get_mut(&mode) else {
            continue;
        };
        if trie.get(path).is_some_and(|held| Arc::ptr_eq(held, bound)) {
            trie.insert(path, Arc::new(BoundCommand::clone(bound)));
        }
    }
}

/// `push_layer`: a caller-built trie set contains no registry mirrors, because
/// the mirror only ever runs inside this registry. So any Visual / Select row
/// sharing its Normal row's `Arc` is an explicit multi-mode declaration, and is
/// unshared before the mirror runs.
fn unshare_explicit_mirror_modes(layer: &mut RegistryLayer) {
    let Some(normal) = layer.modes.get(&BindingMode::Normal) else {
        return;
    };
    let mut shared: Vec<(BindingMode, Vec<ChordPattern>, Arc<BoundCommand>)> = Vec::new();
    for mode in MOTION_MIRROR_MODES {
        let Some(trie) = layer.modes.get(&mode) else {
            continue;
        };
        trie.walk_bindings(|path, bound| {
            if normal.get(path).is_some_and(|n| Arc::ptr_eq(n, bound)) {
                shared.push((mode, path.to_vec(), Arc::new(BoundCommand::clone(bound))));
            }
        });
    }
    for (mode, path, fresh) in shared {
        layer.modes.entry(mode).or_default().insert(&path, fresh);
    }
}

/// Editor-facing handle to the keymap registry.
///
/// **Reads are wait-free.** [`Self::lookup`] does one
/// `ArcSwap::load` + one trie walk. The keystroke path holds
/// the returned `Arc<MergedKeymap>` only for the duration of
/// the lookup; concurrent writes (mode push/pop, user `:bind`,
/// plugin registration) cannot stall it.
///
/// **Writes are mutex-routed.** [`Self::bind`] / [`Self::unbind`]
/// / [`Self::push_layer`] / [`Self::pop_layer`] take a brief
/// mutex on the layer stack, mutate the affected per-mode
/// tries, rebuild the merged cell, and `ArcSwap::store` it.
/// Writes are infrequent (startup; mode transitions; user
/// commands), so the lock is uncontended in practice.
#[derive(Clone)]
pub struct KeymapHandle {
    pub(crate) registry: Arc<KeymapRegistry>,
}

impl std::fmt::Debug for KeymapHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeymapHandle").finish_non_exhaustive()
    }
}

impl KeymapHandle {
    /// A handle on a fresh, empty [`KeymapRegistry`]. Clone the handle to
    /// share the registry; a second `new()` is an unrelated registry.
    pub fn new() -> Self {
        Self {
            registry: KeymapRegistry::new(),
        }
    }

    /// Reverse-lookup entries for `id`: the chord sequence that fires it,
    /// each chord paired with the layer providing the binding. Empty when
    /// nothing binds `id`. Freshens the derived state first.
    ///
    /// Coverage is deliberately narrow (it feeds the `:` completion
    /// margin): **Normal mode only**, **literal-only paths** (a binding
    /// through a `{char}` wildcard is skipped), and **first binding wins**
    /// when several chords bind the same command. Both the always-on
    /// layers and every gated mode layer are indexed.
    ///
    /// (C′) Prefer this over [`Self::reverse_cache_arc`]: a raw handle
    /// on the `ArcSwap` bypasses the registry's lazy derived-state
    /// refresh and can read a cache that a pending `bind` has invalidated.
    /// Cold path (the command palette and the completion margin's
    /// keybinding column), so paying a rebuild here is free where paying
    /// it per write was not.
    pub fn reverse_entries(&self, id: CommandId) -> Vec<(KeyChord, KeymapLayer)> {
        self.registry.ensure_derived_fresh();
        self.registry
            .reverse_cache
            .load()
            .get(&id)
            .cloned()
            .unwrap_or_default()
    }

    /// The raw reverse-cache cell behind [`Self::reverse_entries`].
    ///
    /// Exists for `lattice-host`, which builds a `KeymapReverseLookupHandle`
    /// from it: `lattice-keymap` cannot depend on `lattice-completion`
    /// (circular dependency), so that type lives downstream and takes the
    /// cache through this accessor. Reads through it skip the lazy
    /// derived-state refresh, so they can lag a `bind` until the next
    /// lookup-style call freshens it.
    pub fn reverse_cache_arc(&self) -> Arc<ArcSwap<ReverseCache>> {
        Arc::clone(&self.registry.reverse_cache)
    }

    /// Look up the typed binding for `chords` in `mode`.
    /// Wait-free.
    ///
    /// K.1.c (2026-05-30): preserves pre-K.1.c semantics by
    /// treating **every registered mode layer — major and minor — as
    /// active** (overlaid in `ModeId`-alphabetical order, matching K.1.b's
    /// sorted-layers-vec merge order). Legacy callers (the
    /// translate dispatcher's completion-popup / snippet
    /// keystroke path) continue to work unchanged — their
    /// mode lifecycle already gates at push/pop, so
    /// "everything always active" matches the push/pop
    /// surface.
    ///
    /// For per-buffer-gated lookup (the emacs-style
    /// composability story — `do` in diff-mode only fires
    /// when the active buffer has diff-mode active) use
    /// [`Self::lookup_with_context`] with the buffer's
    /// `active_modes`. D.5 wires diff-mode through that
    /// path; other modes migrate as their consumers care.
    pub fn lookup(&self, mode: BindingMode, chords: &[KeyChord]) -> LookupResult {
        self.registry.ensure_derived_fresh();
        let minors = self.registry.gated_mode_tries.load();
        let mut sorted: Vec<ModeId> = minors.by_mode.keys().copied().collect();
        sorted.sort();
        self.lookup_with_context(mode, chords, &sorted)
    }

    /// Mode-aware lookup, against these layers, lowest priority first:
    ///
    /// 1. The always-on layers (`Builtin + User + Buffer`), kept merged.
    /// 2. The `MajorMode` / `MinorMode` layer of each `mode_id` in
    ///    `active_modes`, in slice order. Callers pass the active major
    ///    first, then minors in activation order, so **later entries
    ///    win**: a minor beats the major and the last-activated minor wins.
    ///
    /// So an active mode's layer sits *above* `User` / `Buffer`. Mode-scoped
    /// chords (`do` in `diff-mode`, `M-d` in `corfu-popupinfo-map`)
    /// intentionally claim their chord while the mode is active, even over
    /// the user's global rebinds. To override one mode's binding, bind inside
    /// that mode's layer with the `OwnedLayer { mode_id }` capability, where
    /// same-layer last-write-wins applies. This matches emacs's
    /// minor-mode-precedence-over-global semantics.
    ///
    /// The exception is a mode ranked
    /// [beneath the always-on layers](Self::rank_beneath_always_on): a mode
    /// contributing default keys (the jump list's `<C-o>` / `<Tab>`), the layer
    /// emacs calls `global-map`. Its layer is read first, lowest of all, so the
    /// user's own binding of one of its keys wins.
    ///
    /// The answer is the one a merge of those layers would give, but nothing
    /// is merged here: a merge copies every binding of the built-in keymap,
    /// on every key. The layers are walked together instead, so the cost
    /// depends on the number of keys and active modes, not of bindings.
    ///
    /// Wait-free: two `ArcSwap::load` calls. A `ModeId` with no registered
    /// layer is skipped.
    ///
    /// # Examples
    ///
    /// ```
    /// use lattice_grammar::{CommandId, CommandInvocation, SourceLocation};
    /// use lattice_keymap::{BindingMode, ChordPattern, KeymapHandle, KeymapLayer, LookupResult, ModeId};
    /// use lattice_protocol::KeyChord;
    ///
    /// let keymap = KeymapHandle::new();
    /// let path = [ChordPattern::Literal(KeyChord::char('g')), ChordPattern::Literal(KeyChord::char('d'))];
    /// keymap.bind(KeymapLayer::MajorMode(ModeId::new("rust-mode")), BindingMode::Normal, &path,
    ///     CommandInvocation::of(CommandId::new(9)), SourceLocation::synthetic("doc"));
    ///
    /// let rust = [ModeId::new("rust-mode")];
    /// let g = KeyChord::char('g');
    /// assert!(matches!(keymap.lookup_with_context(BindingMode::Normal, &[g], &rust), LookupResult::Partial));
    /// assert!(matches!(
    ///     keymap.lookup_with_context(BindingMode::Normal, &[g, KeyChord::char('d')], &rust),
    ///     LookupResult::Bound { .. },
    /// ));
    /// // Not this buffer's major: the layer is invisible.
    /// assert!(matches!(keymap.lookup_with_context(BindingMode::Normal, &[g], &[]), LookupResult::Unbound));
    /// ```
    pub fn lookup_with_context(
        &self,
        mode: BindingMode,
        chords: &[KeyChord],
        active_modes: &[ModeId],
    ) -> LookupResult {
        self.with_layers(mode, active_modes, |layers| {
            KeymapTrie::lookup_in(layers, chords)
        })
    }

    /// What the next character is for, if a command after `chords` waits for
    /// one, in the **same layers** [`Self::lookup_with_context`] resolves
    /// against, walked the same way. See [`KeymapTrie::char_arg`].
    pub fn char_arg_with_context(
        &self,
        mode: BindingMode,
        chords: &[KeyChord],
        active_modes: &[ModeId],
    ) -> Option<CharArg> {
        self.with_layers(mode, active_modes, |layers| {
            KeymapTrie::char_arg_in(layers, chords)
        })
    }

    /// Run `query` on the layers `active_modes` see in `mode`, lowest
    /// priority first. Every query that must agree on which binding wins
    /// takes its layers from here.
    ///
    /// Always-on (Builtin + User + Buffer) comes first, then each gated mode
    /// in `active_modes` order. The caller gives the active major first, then
    /// minors in activation order, so a minor wins over the major and later
    /// minors win over earlier ones.
    fn with_layers<R>(
        &self,
        mode: BindingMode,
        active_modes: &[ModeId],
        query: impl FnOnce(&[&KeymapTrie]) -> R,
    ) -> R {
        self.registry.ensure_derived_fresh();
        let always_on = self.registry.merged.load();
        let always_on = always_on.by_mode.get(&mode);
        if active_modes.is_empty() {
            return query(always_on.as_slice());
        }
        let gated = self.registry.gated_mode_tries.load();
        let layer_of = |id: &ModeId, beneath: Option<bool>| {
            let layer = gated.by_mode.get(id)?;
            if beneath.is_some_and(|b| b != layer.beneath) {
                return None;
            }
            layer.tries.get(&mode)
        };
        let mut layers: Vec<&KeymapTrie> = Vec::with_capacity(1 + active_modes.len());
        if gated.any_beneath {
            layers.extend(
                active_modes
                    .iter()
                    .filter_map(|id| layer_of(id, Some(true))),
            );
            layers.extend(always_on);
            layers.extend(
                active_modes
                    .iter()
                    .filter_map(|id| layer_of(id, Some(false))),
            );
        } else {
            layers.extend(always_on);
            layers.extend(active_modes.iter().filter_map(|id| layer_of(id, None)));
        }
        query(&layers)
    }

    /// Rank `mode`'s layer beneath the always-on layers (`beneath`) or above
    /// them (the default). A mode that contributes default keys ranks
    /// beneath, so a user binding of the same key replaces it, as a
    /// `global-set-key` replaces a `global-map` entry in emacs; the active
    /// modes ranked beneath keep their slice order among themselves. Read on
    /// every lookup, set once when the mode's keymap is installed.
    pub fn rank_beneath_always_on(&self, mode: ModeId, beneath: bool) {
        let mut inner = self.registry.inner.lock().expect("registry mutex");
        let changed = if beneath {
            inner.beneath_always_on.insert(mode)
        } else {
            inner.beneath_always_on.remove(&mode)
        };
        if changed {
            let gated = inner.build_gated_mode_tries();
            self.registry.gated_mode_tries.store(Arc::new(gated));
            // A writer that built its snapshot before this rank was set may
            // still store it; the next read rebuilds from `inner` regardless.
            self.registry
                .derived_dirty
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }

    /// The immediate continuations of `chords` in the **same layers**
    /// [`Self::lookup_with_context`] resolves against.
    ///
    /// This is which-key's source of truth, and its one correctness
    /// property: the popup comes from the layers the dispatcher walks, never
    /// from the static catalog (`which-key.md`, "The one correctness
    /// property"). Both reach a prefix with the same walk and differ only in
    /// the question: that one resolves a binding and this one reports a
    /// node's children. Otherwise a mode that shadows a built-in chord could
    /// be left out, and the popup would advertise a binding that will not
    /// fire.
    ///
    /// **Not** [`Self::continuations`], which is `:describe-key`'s query:
    /// activation-agnostic, all-layers, one row per registration. That
    /// one answers "does this chord exist anywhere"; this one answers
    /// "what can I press next, here". Same trie, opposite contexts.
    ///
    /// `None` when the prefix leaves the trie. Telemetry path — runs on
    /// the actor thread after the idle delay, never per keystroke.
    pub fn continuations_with_context(
        &self,
        mode: BindingMode,
        chords: &[KeyChord],
        active_modes: &[ModeId],
    ) -> Option<crate::trie::NodeView> {
        self.with_layers(mode, active_modes, |layers| {
            KeymapTrie::node_view_in(layers, chords)
        })
    }

    /// Register a binding at `(layer, mode, path)`. Replaces
    /// any prior binding at the exact same triple within the
    /// same layer (last-bind-wins per layer); higher-priority
    /// layers shadow lower-priority ones automatically via the
    /// merged-trie rebuild.
    pub fn bind(
        &self,
        layer: KeymapLayer,
        mode: BindingMode,
        path: &[ChordPattern],
        command: CommandInvocation,
        source: SourceLocation,
    ) {
        let bound = Arc::new(BoundCommand::from_invocation(command, source, layer));
        self.bind_bound(layer, mode, path, bound);
    }

    /// Register one binding across SEVERAL modes in a single call.
    /// Equivalent to calling [`Self::bind`] once per mode, but inserts
    /// into every mode's trie under one lock and rebuilds the merged
    /// trie + reverse cache ONCE (not per mode). The same
    /// `Arc<BoundCommand>` is shared across the modes' tries, except that a
    /// Visual or Select entry named alongside Normal gets its own copy: it's
    /// an explicit declaration, and the motion mirror tells its own rows apart
    /// by identity (VM.4).
    ///
    /// This is the imperative multi-mode primitive `init.rs` / plugins /
    /// host helpers use directly (the declarative peer is
    /// [`crate::Keymap::bind_chord_modes`] and the `keymap_entry!`
    /// `mode: [..]` form). `modes` must be non-empty; an empty slice is
    /// a no-op.
    pub fn bind_modes(
        &self,
        layer: KeymapLayer,
        modes: &[BindingMode],
        path: &[ChordPattern],
        command: CommandInvocation,
        source: SourceLocation,
    ) {
        if modes.is_empty() {
            return;
        }
        let bound = Arc::new(BoundCommand::from_invocation(command, source, layer));
        let label = default_label(layer);
        let commands = self.registry.commands.load_full();
        let binds_normal = modes.contains(&BindingMode::Normal);
        let (merged, minors) = {
            let mut inner = self.registry.inner.lock().expect("registry mutex");
            let layer_ref = inner.layer_mut(layer, &label);
            let old_normal = layer_ref
                .modes
                .get(&BindingMode::Normal)
                .and_then(|t| t.get(path))
                .cloned()
                .filter(|_| binds_normal);
            for &mode in modes {
                // VM.4: one `Arc` across the named modes, EXCEPT a mirror mode
                // named alongside Normal. That's an explicit declaration, so it
                // gets its own allocation and identity keeps meaning "mirror".
                let entry = if binds_normal && MOTION_MIRROR_MODES.contains(&mode) {
                    Arc::new(BoundCommand::clone(&bound))
                } else {
                    Arc::clone(&bound)
                };
                layer_ref.modes.entry(mode).or_default().insert(path, entry);
            }
            if binds_normal && let Some(commands) = commands.as_deref() {
                reconcile_motion_mirrors(
                    layer_ref,
                    &commands.load(),
                    path,
                    old_normal.as_ref(),
                    Some(&bound),
                );
            }
            (
                inner.build_always_on_merged(),
                inner.build_gated_mode_tries(),
            )
        };
        self.registry.merged.store(Arc::new(merged));
        self.registry.gated_mode_tries.store(Arc::new(minors));
        self.registry.rebuild_reverse_cache();
    }

    /// Lower-level binder: register a pre-built
    /// `Arc<BoundCommand>` directly, e.g. one built with
    /// [`BoundCommand::with_fall_through`] or shared across several
    /// paths. Used by the per-mode registration helpers
    /// (`lattice_ui_tui::keymap_replace::register_replace_bindings` and
    /// siblings). [`Self::bind`] is this plus `BoundCommand::from_invocation`.
    ///
    /// Same semantics as [`Self::bind`]: last write wins at the exact
    /// `(layer, mode, path)`; with a command registry set, a Normal-mode
    /// motion is mirrored into Visual (and Select when its first chord
    /// cannot be typed). The binding's own `layer` field is not
    /// consulted — `layer` decides where it goes.
    pub fn bind_bound(
        &self,
        layer: KeymapLayer,
        mode: BindingMode,
        path: &[ChordPattern],
        bound: Arc<BoundCommand>,
    ) {
        let label = default_label(layer);
        // VM.4: loaded before the lock. `ArcSwap` reads are wait-free, so the
        // mutex still covers nothing but trie writes.
        let commands = self.registry.commands.load_full();
        {
            let mut inner = self.registry.inner.lock().expect("registry mutex");
            let layer_ref = inner.layer_mut(layer, &label);
            if MOTION_MIRROR_MODES.contains(&mode) {
                // An explicit Visual / Select write must not pass for the mirror
                // by reusing the Normal row's allocation.
                let own = distinct_from_normal(layer_ref, path, &bound);
                layer_ref.modes.entry(mode).or_default().insert(path, own);
            } else if mode == BindingMode::Normal {
                let old = layer_ref
                    .modes
                    .get(&mode)
                    .and_then(|t| t.get(path))
                    .cloned();
                layer_ref
                    .modes
                    .entry(mode)
                    .or_default()
                    .insert(path, Arc::clone(&bound));
                // Re-binding the identical `Arc` is the one case where a Visual /
                // Select row holding it genuinely IS the mirror.
                if !old.as_ref().is_some_and(|o| Arc::ptr_eq(o, &bound)) {
                    unshare_explicit_at(layer_ref, path, &bound);
                }
                if let Some(commands) = commands.as_deref() {
                    reconcile_motion_mirrors(
                        layer_ref,
                        &commands.load(),
                        path,
                        old.as_ref(),
                        Some(&bound),
                    );
                }
            } else {
                layer_ref.modes.entry(mode).or_default().insert(path, bound);
            }
        }
        // (C′) Touch only this layer's trie and mark the derived state
        // stale; `ensure_derived_fresh` rebuilds once on the next read.
        // Rebuilding all three here made a burst of N bindings O(N²) —
        // 734.8 ms in `register_normal_bindings` alone. The reverse
        // cache is still rebuilt wholesale (never incrementally), so
        // its `or_insert_with` first-in-walk-order semantics are
        // bit-identical to before; only WHEN it happens changed.
        self.registry
            .derived_dirty
            .store(true, std::sync::atomic::Ordering::Release);
    }

    /// Remove the binding at `(layer, mode, path)`. No-op if
    /// nothing was registered there. Returns the dropped
    /// binding so callers can echo provenance ("unbound `dd`
    /// from user, init.rs:42").
    pub fn unbind(
        &self,
        layer: KeymapLayer,
        mode: BindingMode,
        path: &[ChordPattern],
    ) -> Option<Arc<BoundCommand>> {
        let commands = self.registry.commands.load_full();
        let (dropped, merged, minors) = {
            let mut inner = self.registry.inner.lock().expect("registry mutex");
            let pos = inner.layers.iter().position(|l| l.layer == layer)?;
            let layer_ref = &mut inner.layers[pos];
            let dropped = layer_ref.modes.get_mut(&mode)?.remove(path);
            // VM.4: the mirror follows its source out. `new = None` removes only
            // the Visual / Select rows that are this binding BY IDENTITY; a
            // deliberate binding at the same path stays.
            if mode == BindingMode::Normal
                && let Some(gone) = dropped.as_ref()
                && let Some(commands) = commands.as_deref()
            {
                reconcile_motion_mirrors(layer_ref, &commands.load(), path, Some(gone), None);
            }
            (
                dropped,
                inner.build_always_on_merged(),
                inner.build_gated_mode_tries(),
            )
        };
        self.registry.merged.store(Arc::new(merged));
        self.registry.gated_mode_tries.store(Arc::new(minors));
        // MARG.2: keep the reverse-cache in lockstep with the
        // merged trie. Every site that stores `merged` /
        // `gated_mode_tries` must also rebuild the reverse
        // cache or the keybinding annotator will surface
        // stale chord text.
        self.registry.rebuild_reverse_cache();
        dropped
    }

    /// Install a minor-mode or buffer layer.
    ///
    /// K.1.b (2026-05-30): for `PushLayerKind::MinorMode(mode_id)`,
    /// the layer's identity is the `mode_id` — pushing for the
    /// same mode_id is **idempotent on the layer**: the
    /// existing layer's bindings are replaced, no sibling layer
    /// is minted. The same holds for `MajorMode(mode_id)` and for
    /// `Buffer`: the registry finds an existing layer by its
    /// [`KeymapLayer`] key, so a second `Buffer` push replaces the
    /// first's bindings and returns the same `LayerId`.
    ///
    /// A replacing push also replaces the layer's label, and discards any
    /// bindings previously added to that layer with [`Self::bind`].
    ///
    /// `bindings` is the layer's full per-mode binding set --
    /// computed by the caller (e.g. completion-popup wires its
    /// overrides at activation time). The registry copies the
    /// tries in; the caller's `KeymapTrie` instances are no
    /// longer needed after the call returns.
    ///
    /// Returns the `LayerId` of the installed layer (whether
    /// freshly minted or pre-existing for the same `mode_id`).
    /// For `MinorMode`, prefer popping via
    /// [`Self::pop_minor_mode_layer`] (by `mode_id`) over
    /// [`Self::pop_layer`] (by `LayerId`); both work but the
    /// former is what matches the install signature.
    pub fn push_layer(
        &self,
        kind: PushLayerKind,
        label: impl Into<String>,
        bindings: HashMap<BindingMode, KeymapTrie>,
    ) -> LayerId {
        let label = label.into();
        let commands = self.registry.commands.load_full();
        let (id, merged, minors) = {
            let mut inner = self.registry.inner.lock().expect("registry mutex");
            let layer = match kind {
                PushLayerKind::MajorMode(mode_id) => KeymapLayer::MajorMode(mode_id),
                PushLayerKind::MinorMode(mode_id) => KeymapLayer::MinorMode(mode_id),
                PushLayerKind::Buffer => KeymapLayer::Buffer,
            };
            // K.1.b: idempotent-on-identity for MinorMode —
            // re-pushing the same mode_id replaces bindings on
            // the existing layer rather than minting a new one.
            // Buffer always mints fresh (Buffer layer is a
            // singleton in practice but we don't enforce that
            // here).
            let (id, pos) = if let Some(pos) = inner.layers.iter().position(|l| l.layer == layer) {
                let existing_id = inner.layers[pos].id;
                inner.layers[pos].label = label;
                inner.layers[pos].modes = bindings;
                (existing_id, pos)
            } else {
                let id = LayerId(inner.next_layer_id);
                inner.next_layer_id += 1;
                let new = RegistryLayer {
                    layer,
                    id,
                    label,
                    modes: bindings,
                };
                let pos = inner
                    .layers
                    .iter()
                    .position(|l| l.layer > layer)
                    .unwrap_or(inner.layers.len());
                inner.layers.insert(pos, new);
                (id, pos)
            };
            // VM.4: `push_layer` installs caller-built tries without passing
            // through `bind`. That's why a mirror hung only on `bind` would miss
            // every mode layer, and why a RE-push used to drop a plugin's Visual
            // motions until something re-ran a host pass.
            let layer_ref = &mut inner.layers[pos];
            unshare_explicit_mirror_modes(layer_ref);
            if let Some(commands) = commands.as_deref() {
                mirror_layer_motions(layer_ref, &commands.load());
            }
            (
                id,
                inner.build_always_on_merged(),
                inner.build_gated_mode_tries(),
            )
        };
        self.registry.merged.store(Arc::new(merged));
        self.registry.gated_mode_tries.store(Arc::new(minors));
        // MARG.2: keep the reverse-cache in lockstep with the
        // merged trie. Every site that stores `merged` /
        // `gated_mode_tries` must also rebuild the reverse
        // cache or the keybinding annotator will surface
        // stale chord text.
        self.registry.rebuild_reverse_cache();
        id
    }

    /// Pop the layer issued by an earlier `push_layer`.
    /// No-op if the id is unknown (caller may double-pop on
    /// the way out of an error path; defensive).
    pub fn pop_layer(&self, id: LayerId) {
        let (merged, minors) = {
            let mut inner = self.registry.inner.lock().expect("registry mutex");
            let pos = inner.layers.iter().position(|l| l.id == id);
            if let Some(pos) = pos {
                inner.layers.remove(pos);
            }
            (
                inner.build_always_on_merged(),
                inner.build_gated_mode_tries(),
            )
        };
        self.registry.merged.store(Arc::new(merged));
        self.registry.gated_mode_tries.store(Arc::new(minors));
        // MARG.2: keep the reverse-cache in lockstep with the
        // merged trie. Every site that stores `merged` /
        // `gated_mode_tries` must also rebuild the reverse
        // cache or the keybinding annotator will surface
        // stale chord text.
        self.registry.rebuild_reverse_cache();
    }

    /// Remove an entire layer by its [`KeymapLayer`] identity, dropping every
    /// binding it holds across all binding-modes, then rebuild the merged /
    /// gated / reverse caches. The teardown seam for a plugin mode's keymap
    /// (PH7.12b): `lattice-plugin-host`'s `bind_mode_keymap` binds a plugin mode's chords into
    /// `KeymapLayer::MinorMode(mode_id)` via [`Self::try_bind_chord_string`] —
    /// an *implicitly-created* layer, so the host never holds a [`LayerId`] to
    /// [`pop_layer`](Self::pop_layer) with. This removes it by the layer key
    /// the host *does* know (the mode's own `MinorMode(mode_id)`). No-op if no
    /// such layer exists (idempotent second unload / a mode that bound nothing).
    /// Mirrors `pop_layer`'s rebuild exactly — every site that stores `merged` /
    /// `gated_mode_tries` must also rebuild the reverse cache.
    pub fn remove_layer(&self, layer: KeymapLayer) {
        let (merged, minors) = {
            let mut inner = self.registry.inner.lock().expect("registry mutex");
            if let Some(pos) = inner.layers.iter().position(|l| l.layer == layer) {
                inner.layers.remove(pos);
            }
            (
                inner.build_always_on_merged(),
                inner.build_gated_mode_tries(),
            )
        };
        self.registry.merged.store(Arc::new(merged));
        self.registry.gated_mode_tries.store(Arc::new(minors));
        self.registry.rebuild_reverse_cache();
    }

    /// VM.4: give the keymap the command registry it asks "is this a motion?".
    ///
    /// From here on every write mirrors motions into Visual, and into Select
    /// when their first chord can't be typed (keymap-architecture.md §15).
    /// Rescans every existing layer, so calling this after bindings have landed
    /// is exactly as good as calling it first. Boot calls it the moment the
    /// handle exists.
    pub fn set_command_registry(&self, commands: lattice_grammar::CommandRegistryHandle) {
        let snapshot = commands.load_full();
        self.registry.commands.store(Some(Arc::new(commands)));
        {
            let mut inner = self.registry.inner.lock().expect("registry mutex");
            for layer in inner.layers.iter_mut() {
                mirror_layer_motions(layer, &snapshot);
            }
        }
        self.registry
            .derived_dirty
            .store(true, std::sync::atomic::Ordering::Release);
    }

    /// VM.4: every registered layer, lowest priority first.
    ///
    /// Exists so an invariant can be asserted across ALL layers rather than
    /// the one a test happens to name. The "a motion is live in Visual" drift
    /// test used to check `Builtin` only, so it could never have noticed a
    /// re-pushed mode layer losing its mirror.
    pub fn layers(&self) -> Vec<KeymapLayer> {
        let inner = self
            .registry
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        inner.layers.iter().map(|l| l.layer).collect()
    }

    /// Total binding count across all layers. Telemetry +
    /// tests; not on the hot path.
    pub fn binding_count(&self) -> usize {
        let inner = self.registry.inner.lock().expect("registry mutex");
        inner
            .layers
            .iter()
            .flat_map(|l| l.modes.values())
            .map(|t| t.binding_count())
            .sum()
    }

    /// K.1.d (2026-05-30): enumerate every binding registered
    /// for `chords` in `mode` across all layers, returning the
    /// layer + binding pair for each. Telemetry path (drives
    /// `:describe-key`'s mode-aware section); not on the
    /// keystroke hot path. Order: layer-priority ascending
    /// (Builtin first, then MajorMode, then MinorMode layers
    /// in ModeId-alphabetical order, then User, then Buffer).
    /// Callers cross-reference the layers' MinorMode entries
    /// against the active buffer's `ActiveModes` to mark
    /// which would actually fire right now.
    pub fn enumerate_chord_bindings(
        &self,
        mode: BindingMode,
        chords: &[KeyChord],
    ) -> Vec<(KeymapLayer, Arc<BoundCommand>)> {
        let inner = self.registry.inner.lock().expect("registry mutex");
        let mut hits = Vec::new();
        for layer in &inner.layers {
            if let Some(trie) = layer.modes.get(&mode)
                && let LookupResult::Bound { command, .. } = trie.lookup(chords)
            {
                hits.push((layer.layer, command));
            }
        }
        hits
    }

    /// Full per-layer trace for `chords` in `mode`.
    ///
    /// Returns a [`KeymapResolution`] whose `hits` list every registered
    /// layer that has a terminal binding at the given chord path, in
    /// priority order ascending (Builtin first, Buffer last). The `active`
    /// flag on each hit is set by crossing the layer against `active_modes`:
    /// - `Builtin`, `User`, `Buffer` are always active.
    /// - `MajorMode(id)` and `MinorMode(id)` are active iff `id` is
    ///   contained in `active_modes`.
    ///
    /// Telemetry path; not on the keystroke hot path.
    pub fn resolve_trace(
        &self,
        mode: BindingMode,
        chords: &[KeyChord],
        active_modes: &[ModeId],
    ) -> KeymapResolution {
        let pairs = self.enumerate_chord_bindings(mode, chords);
        let hits = pairs
            .into_iter()
            .map(|(layer, command)| LayerHit {
                layer,
                command,
                active: layer_is_active(layer, active_modes),
            })
            .collect();
        KeymapResolution { mode, hits }
    }

    /// Run [`Self::resolve_trace`] for every `BindingMode` variant.
    ///
    /// Returns only the modes that have at least one registered binding
    /// for `chords` (i.e. non-empty `hits`). Callers that want to display
    /// `:describe-key` with all modes iterate the returned vec; modes with
    /// no bindings are omitted to keep output compact.
    ///
    /// Telemetry path; not on the keystroke hot path.
    pub fn resolve_trace_all_modes(
        &self,
        chords: &[KeyChord],
        active_modes: &[ModeId],
    ) -> Vec<KeymapResolution> {
        BindingMode::all()
            .iter()
            .map(|&mode| self.resolve_trace(mode, chords, active_modes))
            .filter(|r| !r.hits.is_empty())
            .collect()
    }

    /// Is `chords` still an INCOMPLETE prefix of some REGISTERED binding —
    /// in any binding mode, in any layer, active here or not?
    ///
    /// This is the question that lets `:describe-key`'s chord capture end a
    /// sequence without reserving a terminator key. A chord argument is a
    /// sequence (`gg`, `<C-w>v`, `<leader>fz`), so capture cannot submit on the
    /// first keystroke; but the trie already distinguishes "waiting for more"
    /// from "this is the answer" on every keystroke of ordinary dispatch, and
    /// that is exactly the distinction capture needs. Asking here is what frees
    /// `<CR>` / `<Esc>` / `<BS>` to be describable keys rather than controls.
    ///
    /// **Any LAYER, not the active ones (DK.4).** This deliberately does not
    /// take an `active_modes` slice, and the omission is the fix for a
    /// user-reported truncation: capture runs while the `*command-line*`
    /// buffer is focused, so an activation-gated query resolves against the
    /// MINIBUFFER's modes — which are never the org / magit / plugin modes
    /// whose chords the user is asking about. `<C-c><C-x><C-b>` submitted
    /// after two chords and described `<C-c><C-x>`, because org-mode's
    /// `MajorMode` layer was invisible to the question. No multi-chord
    /// binding owned by a major mode or a plugin could be captured at all.
    ///
    /// The rule that replaces it: `:describe-key` answers for EVERY key, not
    /// only the keys active where you stand — so capture keeps reading while
    /// any registered binding anywhere could extend the sequence, and the
    /// rendered answer marks each layer `[active]` / `[inactive]` for the
    /// buffer the prompt was opened from. Sequence SHAPE is a property of the
    /// keymap; what FIRES is a property of the buffer. Only the second one is
    /// contextual.
    ///
    /// **Any mode, not the current one**, for the same reason: an
    /// Insert-mode-only prefix must not submit early mid-sequence.
    ///
    /// `Unbound` deliberately terminates. "This key does nothing" is a first-
    /// class answer — it is the one a user asking why `<M-k>` did nothing
    /// needs — and treating it as "keep waiting" would hang capture on exactly
    /// the query that motivated it. A chord that is BOUND at this depth also
    /// terminates, matching dispatch: the trie stops at the first binding, so
    /// anything grown beneath it can never fire (the continuations are still
    /// listed in the answer, flagged as unreachable).
    ///
    /// Telemetry path; not on the keystroke hot path.
    pub fn any_layer_expects_more(&self, chords: &[KeyChord]) -> bool {
        let inner = self.registry.inner.lock().expect("registry mutex");
        inner.layers.iter().any(|layer| {
            layer
                .modes
                .values()
                .any(|trie| matches!(trie.lookup(chords), LookupResult::Partial))
        })
    }

    /// DK.4: every binding registered strictly BELOW `chords`, across all
    /// layers and all binding modes, annotated with whether its layer is
    /// active on the buffer described by `active_modes`.
    ///
    /// The prefix half of "`:describe-key` answers for every key". A prefix
    /// has no binding of its own, so the layer trace is empty and the honest
    /// answer is its subtree: what can follow, what each continuation runs,
    /// and which of them can fire here.
    ///
    /// Results are sorted by binding mode (declaration order), then by
    /// rendered chord suffix, so the output is stable across runs.
    /// Continuations whose path crosses a `CharLiteral` wildcard (`f{char}`,
    /// `'{mark}`) are included with the wildcard rendered as `{char}`.
    ///
    /// Telemetry path; not on the keystroke hot path.
    pub fn continuations(&self, chords: &[KeyChord], active_modes: &[ModeId]) -> Vec<Continuation> {
        let inner = self.registry.inner.lock().expect("registry mutex");
        let mut out: Vec<Continuation> = Vec::new();
        for layer in &inner.layers {
            for (&mode, trie) in &layer.modes {
                trie.walk_continuations(chords, |suffix, bound| {
                    out.push(Continuation {
                        mode,
                        suffix: render_chord_path(suffix),
                        layer: layer.layer,
                        command: Arc::clone(bound),
                        active: layer_is_active(layer.layer, active_modes),
                    });
                });
            }
        }
        drop(inner);
        out.sort_by(|a, b| {
            mode_order(a.mode)
                .cmp(&mode_order(b.mode))
                .then_with(|| a.suffix.cmp(&b.suffix))
                .then_with(|| a.layer.cmp(&b.layer))
        });
        out
    }

    /// Human-readable label for a `KeymapLayer`, derived from the layer's
    /// registered label string (set at `push_layer` / `bind` time). Falls
    /// back to `default_label` when the layer hasn't been explicitly named.
    /// Used by `:describe-key` output.
    pub fn layer_label_string(&self, layer: KeymapLayer) -> String {
        let inner = self.registry.inner.lock().expect("registry mutex");
        inner
            .layers
            .iter()
            .find(|l| l.layer == layer)
            .map(|l| l.label.clone())
            .unwrap_or_else(|| default_label(layer))
    }

    /// Human-readable label for the layer carrying `id`, if any.
    /// Drives `:describe-key`'s provenance row ("user, init.rs:42";
    /// "minor-mode:completion-popup"). Telemetry path; not on the
    /// hot path.
    pub fn layer_label(&self, id: LayerId) -> Option<String> {
        let inner = self.registry.inner.lock().expect("registry mutex");
        inner
            .layers
            .iter()
            .find(|l| l.id == id)
            .map(|l| l.label.clone())
    }

    // ---- Slice 8.h: capability-gated WIT-shaped API.

    /// Capability-gated [`Self::bind`]. The host hands every
    /// caller a [`KeymapCapability`] derived from its manifest;
    /// this entry point checks the capability before committing
    /// the write so plugins / `init.rs` can't escape their
    /// declared scope.
    ///
    /// Scope: `Full` → any layer; `User` → `User` only; `MinorMode` →
    /// any `MinorMode(_)` or `Buffer`; `OwnedLayer { mode_id }` → that
    /// mode's own `MinorMode(mode_id)` or `MajorMode(mode_id)`.
    ///
    /// # Errors
    ///
    /// [`KeymapError::CapabilityDenied`] when the capability does not
    /// cover `layer`; nothing is written.
    pub fn try_bind(
        &self,
        capability: KeymapCapability,
        layer: KeymapLayer,
        mode: BindingMode,
        path: &[ChordPattern],
        command: CommandInvocation,
        source: SourceLocation,
    ) -> Result<(), KeymapError> {
        if !capability_allows(capability, layer) {
            return Err(KeymapError::CapabilityDenied { capability, layer });
        }
        self.bind(layer, mode, path, command, source);
        Ok(())
    }

    /// Capability-gated convenience that parses `chord_str`
    /// (`"<leader>w"`, `"gd"`, `"<C-w>j"`) into a
    /// `Vec<ChordPattern::Literal>` before delegating to
    /// [`Self::try_bind`]. The host's WIT `bind` host-fn calls
    /// this; user `init.rs` calls a thin wrapper around it.
    ///
    /// `chord_str` must round-trip through
    /// [`lattice_protocol::chord::parse_chord_sequence`]; wildcards
    /// (`<CharLiteral>`) aren't expressible from chord strings
    /// today and require [`Self::try_bind`] with a hand-built
    /// `&[ChordPattern]`. `<leader>` / `<Leader>` is expanded first
    /// against [`Self::leader`].
    ///
    /// # Errors
    ///
    /// [`KeymapError::InvalidChord`] when the (leader-expanded) string does
    /// not parse; otherwise as [`Self::try_bind`]. The chord is parsed
    /// before the capability is checked.
    ///
    /// # Examples
    ///
    /// ```
    /// use lattice_grammar::{CommandId, CommandInvocation, SourceLocation};
    /// use lattice_keymap::{BindingMode, KeymapCapability, KeymapError, KeymapHandle, KeymapLayer, LookupResult};
    /// use lattice_protocol::KeyChord;
    ///
    /// let keymap = KeymapHandle::new();
    /// keymap.set_leader(",");
    /// let cmd = CommandInvocation::of(CommandId::new(3));
    /// keymap.try_bind_chord_string(KeymapCapability::User, KeymapLayer::User, BindingMode::Normal,
    ///     "<leader>w", cmd.clone(), SourceLocation::synthetic("init.rs")).unwrap();
    ///
    /// let hit = keymap.lookup(BindingMode::Normal, &[KeyChord::char(','), KeyChord::char('w')]);
    /// assert!(matches!(hit, LookupResult::Bound { command, .. } if command.command == cmd));
    ///
    /// let bad = keymap.try_bind_chord_string(KeymapCapability::User, KeymapLayer::User,
    ///     BindingMode::Normal, "<Nope>", cmd, SourceLocation::synthetic("init.rs"));
    /// assert!(matches!(bad, Err(KeymapError::InvalidChord(_))));
    /// ```
    pub fn try_bind_chord_string(
        &self,
        capability: KeymapCapability,
        layer: KeymapLayer,
        mode: BindingMode,
        chord_str: &str,
        command: CommandInvocation,
        source: SourceLocation,
    ) -> Result<(), KeymapError> {
        // OM.2b: `<leader>` is expanded here, at the single choke point every
        // string-bound binding funnels through — plugin modes, plugin
        // `register-binding`, and the user's init.rs all arrive by this route.
        let chord_str = &self.expand_leader(chord_str);
        let chords = parse_chord_sequence(chord_str).map_err(KeymapError::InvalidChord)?;
        let path: Vec<ChordPattern> = chords.into_iter().map(ChordPattern::Literal).collect();
        self.try_bind(capability, layer, mode, &path, command, source)
    }

    /// Every trie `layer` holds now, one per binding mode: empty when the
    /// layer does not exist. A copy, so a caller can lay new bindings over
    /// what is there and push the result without erasing it.
    ///
    /// The copy includes the Visual / Select rows mirrored from Normal
    /// motions. Pushed back, [`Self::push_layer`] reads a mirrored row as an
    /// explicit one and stops it following a later Normal rebind; harmless
    /// while what callers lay over is operators, which are not mirrored.
    pub fn layer_tries(&self, layer: KeymapLayer) -> HashMap<BindingMode, KeymapTrie> {
        let inner = self
            .registry
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        inner
            .layers
            .iter()
            .find(|l| l.layer == layer)
            .map(|l| l.modes.clone())
            .unwrap_or_default()
    }

    /// OM.4b: every terminal binding in ONE layer's `mode` trie, as
    /// `(chord path, bound command)` pairs.
    ///
    /// The existing walks are either global (`merged`, every layer folded
    /// together) or per-`CommandId` (the reverse cache). Neither answers "what
    /// did *this* layer bind", which is what a caller expanding a mode's
    /// contributions needs: the chord comes from the layer, the command's kind
    /// comes from the `CommandRegistry`, and only the pairing identifies e.g. a
    /// text object that needs operator-pending rows generating.
    ///
    /// Snapshots into a `Vec` rather than lending an iterator, because the
    /// caller's next move is to *write* bindings into the same registry and it
    /// must not be holding the lock while doing so. `O(bindings in one layer)`,
    /// off any hot path — this runs at plugin load, not per keystroke.
    pub fn layer_bindings(
        &self,
        layer: KeymapLayer,
        mode: BindingMode,
    ) -> Vec<(Vec<ChordPattern>, Arc<BoundCommand>)> {
        let inner = self
            .registry
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(entry) = inner.layers.iter().find(|l| l.layer == layer) else {
            return Vec::new();
        };
        let Some(trie) = entry.modes.get(&mode) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        trie.walk_bindings(|path, bound| out.push((path.to_vec(), Arc::clone(bound))));
        out
    }

    /// OM.2b: the chord `<leader>` expands to at bind time.
    pub fn leader(&self) -> Arc<String> {
        self.registry.leader.load_full()
    }

    /// Set what `<leader>` expands to. The host calls this at boot from the
    /// `keymap.leader` option, BEFORE any subsystem or plugin registers its
    /// bindings — expansion is bind-time, so a leader set afterwards does not
    /// move bindings that already landed.
    pub fn set_leader(&self, leader: &str) {
        self.registry.leader.store(Arc::new(leader.to_string()));
    }

    /// Expand `<leader>` in `chord_str` against the current leader.
    /// Exposed so a caller that must parse a binding string itself
    /// (`:describe-key`) resolves it the same way binding did.
    pub fn expand_leader(&self, chord_str: &str) -> String {
        expand_leader(chord_str, &self.registry.leader.load())
    }

    /// Capability-gated [`Self::unbind`] from a vim-notation chord
    /// **string** — the symmetric counterpart to
    /// [`try_bind_chord_string`](Self::try_bind_chord_string), so a
    /// caller that bound by string (a plugin's `register-binding`,
    /// PL8.D) can reverse it by the same string on unload without
    /// re-parsing to `ChordPattern`s itself. An unparseable chord is
    /// [`KeymapError::InvalidChord`]; a capability denial is
    /// [`KeymapError::CapabilityDenied`]; `Ok(None)` means the path
    /// wasn't bound (idempotent re-unbind).
    pub fn try_unbind_chord_string(
        &self,
        capability: KeymapCapability,
        layer: KeymapLayer,
        mode: BindingMode,
        chord_str: &str,
    ) -> Result<Option<Arc<BoundCommand>>, KeymapError> {
        // Expand on the way out too, or a binding registered as `<leader>x`
        // could never be reversed by the string that created it — the
        // symmetry this method exists for.
        let chord_str = &self.expand_leader(chord_str);
        let chords = parse_chord_sequence(chord_str).map_err(KeymapError::InvalidChord)?;
        let path: Vec<ChordPattern> = chords.into_iter().map(ChordPattern::Literal).collect();
        self.try_unbind(capability, layer, mode, &path)
    }

    /// Capability-gated [`Self::unbind`]. Returns the dropped
    /// binding (or `None` when the path wasn't bound) so the
    /// host can echo "unbound `dd` (was: delete-line)".
    pub fn try_unbind(
        &self,
        capability: KeymapCapability,
        layer: KeymapLayer,
        mode: BindingMode,
        path: &[ChordPattern],
    ) -> Result<Option<Arc<BoundCommand>>, KeymapError> {
        if !capability_allows(capability, layer) {
            return Err(KeymapError::CapabilityDenied { capability, layer });
        }
        Ok(self.unbind(layer, mode, path))
    }

    /// Capability-gated [`Self::push_layer`]. Permitted for every
    /// capability except `User`, whatever `kind` names: `MinorMode` and
    /// `OwnedLayer { mode_id }` are NOT checked against the pushed
    /// layer's kind or mode id here, unlike [`Self::try_bind`]. The `User`
    /// capability can't push runtime layers -- user config writes live
    /// in the static `User` layer registered at boot.
    ///
    /// # Errors
    ///
    /// [`KeymapError::CapabilityDenied`] for `User`, naming the layer the
    /// push would have created.
    pub fn try_push_layer(
        &self,
        capability: KeymapCapability,
        kind: PushLayerKind,
        label: impl Into<String>,
        bindings: HashMap<BindingMode, KeymapTrie>,
    ) -> Result<LayerId, KeymapError> {
        // `User` capability cannot push minor-mode layers --
        // it's the only one denied here. Every other capability
        // either has full reach (`Full`) or is scoped to
        // minor-mode-style layers anyway.
        if matches!(capability, KeymapCapability::User) {
            // Synthesise a `KeymapLayer` tag for the error so
            // the message is consistent with `try_bind`'s
            // denials. The actual layer hasn't been installed;
            // the synthesised tag reflects the layer *kind* the
            // caller tried to write to.
            let placeholder = match kind {
                PushLayerKind::MajorMode(mode_id) => KeymapLayer::MajorMode(mode_id),
                PushLayerKind::MinorMode(mode_id) => KeymapLayer::MinorMode(mode_id),
                PushLayerKind::Buffer => KeymapLayer::Buffer,
            };
            return Err(KeymapError::CapabilityDenied {
                capability,
                layer: placeholder,
            });
        }
        Ok(self.push_layer(kind, label, bindings))
    }

    /// K.1.b (2026-05-30): pop a minor-mode layer by its
    /// `ModeId`. The natural complement to
    /// `push_layer(PushLayerKind::MinorMode(mode_id), …)` —
    /// callers don't have to thread a separate `LayerId`
    /// through teardown when the mode id is what they already
    /// know. No-op if no layer for `mode_id` is currently
    /// installed (defensive against double-pop on error paths).
    /// Returns `true` iff a layer was removed.
    pub fn pop_minor_mode_layer(&self, mode_id: ModeId) -> bool {
        let (removed, merged, minors) = {
            let mut inner = self.registry.inner.lock().expect("registry mutex");
            let pos = inner
                .layers
                .iter()
                .position(|l| l.layer == KeymapLayer::MinorMode(mode_id));
            let removed = if let Some(pos) = pos {
                inner.layers.remove(pos);
                true
            } else {
                false
            };
            (
                removed,
                inner.build_always_on_merged(),
                inner.build_gated_mode_tries(),
            )
        };
        self.registry.merged.store(Arc::new(merged));
        self.registry.gated_mode_tries.store(Arc::new(minors));
        // MARG.2: keep the reverse-cache in lockstep with the
        // merged trie. Every site that stores `merged` /
        // `gated_mode_tries` must also rebuild the reverse
        // cache or the keybinding annotator will surface
        // stale chord text.
        self.registry.rebuild_reverse_cache();
        removed
    }
}

impl Default for KeymapHandle {
    fn default() -> Self {
        Self::new()
    }
}

/// What kind of runtime-pushed layer to install.
///
/// K.1.b (2026-05-30): `MinorMode` now carries a typed
/// [`ModeId`] — the layer's identity = the mode's identity.
/// Pushing for the same `mode_id` is idempotent on the layer
/// (replaces bindings; no sibling layer minted). `Buffer`
/// stays opaque (a future K.1.x slice will type it on
/// `lattice_core::BufferId` for symmetry).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushLayerKind {
    /// Install / replace the [`KeymapLayer::MajorMode`] layer for this mode.
    MajorMode(ModeId),
    /// Install / replace the [`KeymapLayer::MinorMode`] layer for this mode.
    MinorMode(ModeId),
    /// Install / replace the single [`KeymapLayer::Buffer`] layer. There is
    /// one `Buffer` layer per registry, not one per buffer: a second push
    /// replaces the first's bindings and returns the same [`LayerId`].
    Buffer,
}

fn default_label(layer: KeymapLayer) -> String {
    match layer {
        // K.2.4.A.2: user-facing friendly labels, not Debug slugs.
        KeymapLayer::Builtin => "Built-in".into(),
        KeymapLayer::MajorMode(mode_id) => format!("Major mode: {mode_id}"),
        // K.1.b: label derives from ModeId so `:describe-key`
        // provenance reads `Minor mode: diff-mode` without drift.
        KeymapLayer::MinorMode(mode_id) => format!("Minor mode: {mode_id}"),
        KeymapLayer::User => "User config".into(),
        KeymapLayer::Buffer => "Buffer".into(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;
    use lattice_protocol::chord::SpecialKey;
    use lattice_protocol::ids::CommandId;

    fn invocation(n: u64) -> CommandInvocation {
        CommandInvocation::of(CommandId::new(n))
    }

    fn src(label: &'static str) -> SourceLocation {
        let _ = label;
        SourceLocation::synthetic("test")
    }

    fn lit(c: char) -> ChordPattern {
        ChordPattern::Literal(KeyChord::char(c))
    }

    fn pressed(c: char) -> KeyChord {
        KeyChord::char(c)
    }

    fn ctrl(c: char) -> KeyChord {
        KeyChord::ctrl(c)
    }

    #[test]
    fn lookup_returns_bound_after_bind() {
        let h = KeymapHandle::new();
        h.bind(
            KeymapLayer::Builtin,
            BindingMode::Normal,
            &[lit('d'), lit('d')],
            invocation(1),
            src("dd"),
        );
        let r = h.lookup(BindingMode::Normal, &[pressed('d'), pressed('d')]);
        match r {
            LookupResult::Bound { command, .. } => {
                assert_eq!(command.command.command, CommandId::new(1));
            }
            other => panic!("expected Bound, got {other:?}"),
        }
    }

    #[test]
    fn bind_modes_registers_in_every_named_mode() {
        let h = KeymapHandle::new();
        h.bind_modes(
            KeymapLayer::Builtin,
            &[BindingMode::Normal, BindingMode::Visual],
            &[lit('z'), lit('n')],
            invocation(7),
            src("zn"),
        );
        for mode in [BindingMode::Normal, BindingMode::Visual] {
            match h.lookup(mode, &[pressed('z'), pressed('n')]) {
                LookupResult::Bound { command, .. } => {
                    assert_eq!(command.command.command, CommandId::new(7));
                }
                other => panic!("expected Bound in {mode:?}, got {other:?}"),
            }
        }
        // A mode that was NOT named stays unbound.
        assert!(matches!(
            h.lookup(BindingMode::Insert, &[pressed('z'), pressed('n')]),
            LookupResult::Unbound
        ));
    }

    #[test]
    fn bind_modes_empty_slice_is_a_noop() {
        let h = KeymapHandle::new();
        h.bind_modes(
            KeymapLayer::Builtin,
            &[],
            &[lit('x')],
            invocation(1),
            src("x"),
        );
        assert!(matches!(
            h.lookup(BindingMode::Normal, &[pressed('x')]),
            LookupResult::Unbound
        ));
    }

    #[test]
    fn higher_layer_shadows_lower() {
        let h = KeymapHandle::new();
        h.bind(
            KeymapLayer::Builtin,
            BindingMode::Normal,
            &[lit('d'), lit('d')],
            invocation(100),
            src("builtin.dd"),
        );
        h.bind(
            KeymapLayer::User,
            BindingMode::Normal,
            &[lit('d'), lit('d')],
            invocation(200),
            src("user.dd"),
        );
        let r = h.lookup(BindingMode::Normal, &[pressed('d'), pressed('d')]);
        match r {
            LookupResult::Bound { command, .. } => {
                assert_eq!(
                    command.command.command,
                    CommandId::new(200),
                    "user layer must win over builtin"
                );
                assert_eq!(command.layer, KeymapLayer::User);
            }
            other => panic!("expected Bound, got {other:?}"),
        }
    }

    #[test]
    fn unbinding_user_layer_uncovers_builtin() {
        let h = KeymapHandle::new();
        h.bind(
            KeymapLayer::Builtin,
            BindingMode::Normal,
            &[lit('d'), lit('d')],
            invocation(100),
            src("builtin.dd"),
        );
        h.bind(
            KeymapLayer::User,
            BindingMode::Normal,
            &[lit('d'), lit('d')],
            invocation(200),
            src("user.dd"),
        );
        // Unbind user.dd -> builtin.dd should resurface.
        let dropped = h
            .unbind(
                KeymapLayer::User,
                BindingMode::Normal,
                &[lit('d'), lit('d')],
            )
            .expect("user binding existed");
        assert_eq!(dropped.command.command, CommandId::new(200));
        let r = h.lookup(BindingMode::Normal, &[pressed('d'), pressed('d')]);
        match r {
            LookupResult::Bound { command, .. } => {
                assert_eq!(command.command.command, CommandId::new(100));
                assert_eq!(command.layer, KeymapLayer::Builtin);
            }
            other => panic!("expected Bound, got {other:?}"),
        }
    }

    #[test]
    fn modes_are_independent() {
        let h = KeymapHandle::new();
        h.bind(
            KeymapLayer::Builtin,
            BindingMode::Normal,
            &[lit('j')],
            invocation(1),
            src("normal.j"),
        );
        h.bind(
            KeymapLayer::Builtin,
            BindingMode::Visual,
            &[lit('j')],
            invocation(2),
            src("visual.j"),
        );
        // Same chord, different mode -> distinct bindings.
        let normal = h.lookup(BindingMode::Normal, &[pressed('j')]);
        let visual = h.lookup(BindingMode::Visual, &[pressed('j')]);
        match (normal, visual) {
            (LookupResult::Bound { command: nb, .. }, LookupResult::Bound { command: vb, .. }) => {
                assert_eq!(nb.command.command, CommandId::new(1));
                assert_eq!(vb.command.command, CommandId::new(2));
            }
            other => panic!("expected two Bound results, got {other:?}"),
        }
    }

    #[test]
    fn unrelated_mode_lookup_is_unbound() {
        let h = KeymapHandle::new();
        h.bind(
            KeymapLayer::Builtin,
            BindingMode::Normal,
            &[lit('j')],
            invocation(1),
            src("normal.j"),
        );
        let r = h.lookup(BindingMode::Insert, &[pressed('j')]);
        assert!(matches!(r, LookupResult::Unbound), "got {r:?}");
    }

    #[test]
    fn push_minor_mode_shadows_builtins_then_pop_restores() {
        let h = KeymapHandle::new();
        h.bind(
            KeymapLayer::Builtin,
            BindingMode::Insert,
            &[ChordPattern::Literal(KeyChord::special(SpecialKey::Tab))],
            invocation(1),
            src("builtin.tab"),
        );

        // Active-snippet minor mode wants <Tab> for placeholder
        // navigation. Push a minor-mode layer with its own
        // <Tab> binding.
        let snippet_mode = ModeId::new("snippet");
        let mut minor_modes = HashMap::new();
        let mut t = KeymapTrie::new();
        let bound = Arc::new(BoundCommand::from_invocation(
            invocation(99),
            src("snippet.tab"),
            KeymapLayer::MinorMode(snippet_mode),
        ));
        t.insert(
            &[ChordPattern::Literal(KeyChord::special(SpecialKey::Tab))],
            bound,
        );
        minor_modes.insert(BindingMode::Insert, t);
        let id = h.push_layer(
            PushLayerKind::MinorMode(snippet_mode),
            "snippet",
            minor_modes,
        );

        // <Tab> -> snippet.tab.
        let r = h.lookup(BindingMode::Insert, &[KeyChord::special(SpecialKey::Tab)]);
        match r {
            LookupResult::Bound { command, .. } => {
                assert_eq!(command.command.command, CommandId::new(99));
            }
            other => panic!("expected Bound (snippet), got {other:?}"),
        }

        // Pop the layer -> builtin.tab resurfaces.
        h.pop_layer(id);
        let r = h.lookup(BindingMode::Insert, &[KeyChord::special(SpecialKey::Tab)]);
        match r {
            LookupResult::Bound { command, .. } => {
                assert_eq!(command.command.command, CommandId::new(1));
            }
            other => panic!("expected Bound (builtin), got {other:?}"),
        }
    }

    #[test]
    fn pop_unknown_id_is_noop() {
        let h = KeymapHandle::new();
        h.pop_layer(LayerId(9999));
        // No panic, no state change.
        assert_eq!(h.binding_count(), 0);
    }

    #[test]
    fn binding_count_tallies_across_layers() {
        let h = KeymapHandle::new();
        h.bind(
            KeymapLayer::Builtin,
            BindingMode::Normal,
            &[lit('j')],
            invocation(1),
            src("j"),
        );
        h.bind(
            KeymapLayer::Builtin,
            BindingMode::Normal,
            &[lit('k')],
            invocation(2),
            src("k"),
        );
        h.bind(
            KeymapLayer::User,
            BindingMode::Normal,
            &[lit('j')],
            invocation(3),
            src("user.j"),
        );
        // Count is per-binding-per-layer (3 entries: 2 builtin
        // + 1 user), not the merged-deduped count.
        assert_eq!(h.binding_count(), 3);
    }

    #[test]
    fn lookup_partial_then_complete() {
        let h = KeymapHandle::new();
        h.bind(
            KeymapLayer::Builtin,
            BindingMode::Normal,
            &[lit('g'), lit('d')],
            invocation(1),
            src("gd"),
        );
        let r = h.lookup(BindingMode::Normal, &[pressed('g')]);
        assert!(matches!(r, LookupResult::Partial), "got {r:?}");
        let r = h.lookup(BindingMode::Normal, &[pressed('g'), pressed('d')]);
        assert!(matches!(r, LookupResult::Bound { .. }), "got {r:?}");
    }

    #[test]
    fn lookup_against_empty_registry_is_unbound() {
        let h = KeymapHandle::new();
        let r = h.lookup(BindingMode::Normal, &[pressed('j')]);
        assert!(matches!(r, LookupResult::Unbound), "got {r:?}");
    }

    // ---- DK.4: sequence SHAPE is activation-agnostic ----------------
    //
    // `:describe-key` answers for every key, not only the keys active where
    // the user stands. These pin the two halves of that: capture keeps
    // reading while any REGISTERED layer can extend the sequence, and a
    // prefix reports its subtree with each continuation flagged
    // active/inactive for the buffer described.

    /// A three-chord binding owned by a MAJOR mode (org's
    /// `<C-c><C-x><C-b>`), asked about with NO modes active — which is
    /// exactly the context chord capture runs in, because the focused
    /// buffer while the prompt is open is `*command-line*`.
    ///
    /// The activation-gated question answers "nothing follows `<C-c><C-x>`"
    /// and capture submits two chords early. The shape question answers
    /// "org can still extend this", which is the truth about the keymap.
    #[test]
    fn expects_more_sees_layers_that_are_not_active() {
        let h = KeymapHandle::new();
        let org = ModeId::new("org-mode");
        h.bind(
            KeymapLayer::MajorMode(org),
            BindingMode::Normal,
            &[
                ChordPattern::Literal(ctrl('c')),
                ChordPattern::Literal(ctrl('x')),
                ChordPattern::Literal(ctrl('b')),
            ],
            invocation(1),
            src("org"),
        );
        let prefix = [ctrl('c'), ctrl('x')];
        // The old activation-gated query, with the minibuffer's (empty)
        // mode set — this is the truncation the user reported.
        assert!(
            !matches!(
                h.lookup_with_context(BindingMode::Normal, &prefix, &[]),
                LookupResult::Partial
            ),
            "precondition: an inactive major is invisible to a gated lookup"
        );
        assert!(
            h.any_layer_expects_more(&prefix),
            "capture must keep reading: org's layer can still extend <C-c><C-x>"
        );
        assert!(
            h.any_layer_expects_more(&[ctrl('c')]),
            "…and at every shorter depth of the same sequence"
        );
        assert!(
            !h.any_layer_expects_more(&[ctrl('c'), ctrl('x'), ctrl('b')]),
            "the complete sequence terminates — nothing is grown beneath it"
        );
        assert!(
            !h.any_layer_expects_more(&[ctrl('q')]),
            "an unregistered chord terminates immediately ('it does nothing' \
             is the answer that motivated capture)"
        );
    }

    /// A chord that is BOUND at this depth terminates capture even though
    /// longer chords exist beneath it — matching dispatch, which stops at
    /// the first binding and never consults children. The continuations are
    /// still reported (flagged unreachable by the caller), because a chord
    /// silently killing the family below it is precisely what a user needs
    /// `:describe-key` to tell them.
    #[test]
    fn a_bound_prefix_terminates_capture_but_keeps_its_subtree_visible() {
        let h = KeymapHandle::new();
        let mode = ModeId::new("some-mode");
        h.bind(
            KeymapLayer::MinorMode(mode),
            BindingMode::Normal,
            &[lit('g'), lit('D')],
            invocation(1),
            src("bound-prefix"),
        );
        h.bind(
            KeymapLayer::MinorMode(mode),
            BindingMode::Normal,
            &[lit('g'), lit('D'), lit('d')],
            invocation(2),
            src("unreachable"),
        );
        assert!(
            !h.any_layer_expects_more(&[pressed('g'), pressed('D')]),
            "bound at this depth ⇒ capture submits, as dispatch would fire"
        );
        let cont = h.continuations(&[pressed('g'), pressed('D')], &[]);
        assert_eq!(cont.len(), 1, "the shadowed continuation is still listed");
        assert_eq!(cont[0].suffix, "d");
    }

    /// The prefix answer itself: suffixes, layers, and an `active` flag that
    /// tracks the DESCRIBED buffer's modes rather than the query.
    #[test]
    fn continuations_list_every_layer_and_flag_the_active_ones() {
        let h = KeymapHandle::new();
        let org = ModeId::new("org-mode");
        let other = ModeId::new("other-mode");
        h.bind(
            KeymapLayer::MajorMode(org),
            BindingMode::Normal,
            &[
                ChordPattern::Literal(ctrl('c')),
                ChordPattern::Literal(ctrl('x')),
                ChordPattern::Literal(ctrl('b')),
            ],
            invocation(1),
            src("org"),
        );
        h.bind(
            KeymapLayer::MinorMode(other),
            BindingMode::Insert,
            &[
                ChordPattern::Literal(ctrl('c')),
                ChordPattern::Literal(ctrl('x')),
                lit('p'),
            ],
            invocation(2),
            src("other"),
        );
        let prefix = [ctrl('c'), ctrl('x')];

        let none_active = h.continuations(&prefix, &[]);
        assert_eq!(
            none_active
                .iter()
                .map(|c| c.suffix.as_str())
                .collect::<Vec<_>>(),
            vec!["<C-b>", "p"],
            "both continuations are reported even with no mode active — \
             describe-key answers for every key"
        );
        assert!(
            none_active.iter().all(|c| !c.active),
            "…flagged inactive, so 'exists' is distinguishable from 'fires here'"
        );
        // Normal-mode entry sorts before the Insert-mode one.
        assert_eq!(none_active[0].mode, BindingMode::Normal);
        assert_eq!(none_active[1].mode, BindingMode::Insert);

        let in_org = h.continuations(&prefix, &[org]);
        assert!(
            in_org[0].active && !in_org[1].active,
            "in an org buffer, org's continuation fires and the other does not"
        );
    }

    /// A mode's argument counts only in a buffer where the mode is active.
    #[test]
    fn char_arg_follows_the_active_modes() {
        let h = KeymapHandle::new();
        let mode = ModeId::new("some-mode");
        for (layer, arg) in [
            (KeymapLayer::Builtin, CharArg::Text),
            (KeymapLayer::MinorMode(mode), CharArg::Name),
        ] {
            h.bind(
                layer,
                BindingMode::Normal,
                &[lit('f'), ChordPattern::CharLiteral(arg)],
                invocation(1),
                src("find"),
            );
        }
        let arg = |mode, active: &[ModeId]| h.char_arg_with_context(mode, &[pressed('f')], active);
        assert_eq!(arg(BindingMode::Normal, &[]), Some(CharArg::Text));
        assert_eq!(arg(BindingMode::Normal, &[mode]), Some(CharArg::Name));
        assert_eq!(arg(BindingMode::Insert, &[]), None);
    }

    /// Where a lookup ended: the binding, by identity, and what it captured.
    fn outcome(result: &LookupResult) -> String {
        match result {
            LookupResult::Bound { command, captured } => {
                format!("bound {:p} {captured:?}", Arc::as_ptr(command))
            }
            LookupResult::Partial => "partial".to_string(),
            LookupResult::Unbound => "unbound".to_string(),
        }
    }

    /// A node's children, in a fixed order, with their bindings by identity.
    fn shown(view: Option<crate::trie::NodeView>) -> Option<Vec<String>> {
        let view = view?;
        let id = |bound: &Option<Arc<BoundCommand>>| bound.as_ref().map(Arc::as_ptr);
        let row = |name: String, child: &crate::trie::ChildView| {
            format!("{name} {:?} {}", id(&child.binding), child.descendants)
        };
        let mut rows: Vec<String> = view
            .children
            .iter()
            .map(|child| row(format!("{:?}", child.chord), child))
            .collect();
        rows.sort();
        rows.extend(view.wildcard.iter().map(|w| row("{char}".to_string(), w)));
        rows.push(format!("itself {:?}", id(&view.terminal)));
        Some(rows)
    }

    /// No query merges the layers, so compare each with a merge, for every
    /// sequence of up to three keys. Layers bind an exact key where another
    /// has a `{char}`, at the first key and later ones, and bind the same
    /// keys as each other.
    #[test]
    fn every_query_agrees_with_a_merge_of_the_layers() {
        let h = KeymapHandle::new();
        let (low, high) = (ModeId::new("low-mode"), ModeId::new("high-mode"));
        let text = || ChordPattern::CharLiteral(CharArg::Text);
        let name = || ChordPattern::CharLiteral(CharArg::Name);
        let bind = |layer, path: &[ChordPattern]| {
            h.bind(layer, BindingMode::Normal, path, invocation(1), src("test"));
        };
        bind(KeymapLayer::Builtin, &[lit('a'), text()]);
        bind(KeymapLayer::Builtin, &[lit('b'), text(), name()]);
        bind(KeymapLayer::Builtin, &[text(), lit('a'), text()]);
        bind(KeymapLayer::Builtin, &[lit('c'), lit('c')]);
        bind(KeymapLayer::MinorMode(low), &[lit('a'), name()]);
        bind(KeymapLayer::MinorMode(low), &[lit('b'), lit('a'), lit('b')]);
        bind(KeymapLayer::MinorMode(low), &[lit('c'), lit('c')]);
        bind(
            KeymapLayer::MinorMode(low),
            &[ChordPattern::Literal(ctrl('a'))],
        );
        bind(KeymapLayer::MinorMode(high), &[lit('b'), lit('b'), text()]);
        bind(KeymapLayer::MinorMode(high), &[lit('a'), text()]);
        // Bound, and a prefix in another layer.
        bind(KeymapLayer::MinorMode(high), &[lit('c')]);
        // Leaves an empty wildcard, which must not win.
        h.unbind(
            KeymapLayer::MinorMode(high),
            BindingMode::Normal,
            &[lit('a'), text()],
        );

        let arg = |keys: &[KeyChord], active: &[ModeId]| {
            h.char_arg_with_context(BindingMode::Normal, keys, active)
        };
        let lookup = |keys: &[KeyChord], active: &[ModeId]| {
            h.lookup_with_context(BindingMode::Normal, keys, active)
        };
        let (a, b, c) = (pressed('a'), pressed('b'), pressed('c'));

        // A key's wildcard is hidden by another layer's exact key: the
        // built-in `b{char}` waits after `bc`, but not after `ba`.
        assert_eq!(arg(&[b, a], &[]), Some(CharArg::Name));
        assert_eq!(arg(&[b, a], &[low]), None);
        assert_eq!(arg(&[b, c], &[low]), Some(CharArg::Name));
        assert_eq!(arg(&[b, b], &[low, high]), Some(CharArg::Text));
        assert_eq!(arg(&[a], &[low, high]), Some(CharArg::Name));
        // The same for a lookup: `bac` is the built-in `b{char}{char}` until
        // `low` binds `bab`.
        assert!(matches!(
            lookup(&[b, a, c], &[]),
            LookupResult::Bound { captured, .. } if captured == ['a', 'c']
        ));
        assert!(matches!(lookup(&[b, a, c], &[low]), LookupResult::Unbound));
        // The highest layer that binds the keys wins, and a binding wins
        // over another layer's prefix.
        for (keys, active, layer) in [
            (&[c, c][..], &[][..], KeymapLayer::Builtin),
            (&[c, c], &[low, high], KeymapLayer::MinorMode(low)),
            (&[c], &[low, high], KeymapLayer::MinorMode(high)),
        ] {
            assert!(
                matches!(
                    lookup(keys, active),
                    LookupResult::Bound { command, .. } if command.layer == layer
                ),
                "{keys:?} with {active:?}"
            );
        }

        let mut sequences: Vec<Vec<KeyChord>> = vec![Vec::new()];
        let mut from = 0;
        for _ in 0..3 {
            let to = sequences.len();
            for at in from..to {
                for key in [a, b, c, KeyChord::ctrl('a')] {
                    let mut longer = sequences[at].clone();
                    longer.push(key);
                    sequences.push(longer);
                }
            }
            from = to;
        }
        assert_eq!(sequences.len(), 1 + 4 + 16 + 64);
        for active in [&[][..], &[low], &[high], &[low, high], &[high, low]] {
            let merged = h.with_layers(BindingMode::Normal, active, |layers| {
                let mut merged = KeymapTrie::new();
                for trie in layers {
                    merged.merge_over(trie);
                }
                merged
            });
            for keys in &sequences {
                let at = format!("{keys:?} with {active:?}");
                assert_eq!(arg(keys, active), merged.char_arg(keys), "{at}");
                let found = outcome(&lookup(keys, active));
                assert_eq!(found, outcome(&merged.lookup(keys)), "{at}");
                let view = h.continuations_with_context(BindingMode::Normal, keys, active);
                assert_eq!(shown(view), shown(merged.node_view(keys)), "{at}");
            }
        }
    }

    /// With nothing bound in a mode, every query says so.
    #[test]
    fn queries_on_a_mode_with_no_layers_find_nothing() {
        let h = KeymapHandle::new();
        let active = [ModeId::new("not-registered")];
        for active in [&[][..], &active] {
            for keys in [&[][..], &[pressed('a')]] {
                let mode = BindingMode::Normal;
                assert!(matches!(
                    h.lookup_with_context(mode, keys, active),
                    LookupResult::Unbound
                ));
                assert_eq!(h.char_arg_with_context(mode, keys, active), None);
                assert!(h.continuations_with_context(mode, keys, active).is_none());
            }
        }
    }

    /// A wildcard descent (`f{char}`, `'{mark}`) renders as `{char}` rather
    /// than being dropped from the listing.
    #[test]
    fn continuations_render_wildcard_descents() {
        let h = KeymapHandle::new();
        h.bind(
            KeymapLayer::Builtin,
            BindingMode::Normal,
            &[
                lit('g'),
                lit('\''),
                ChordPattern::CharLiteral(CharArg::Name),
            ],
            invocation(1),
            src("mark"),
        );
        let cont = h.continuations(&[pressed('g')], &[]);
        assert_eq!(cont.len(), 1);
        assert_eq!(cont[0].suffix, "'{char}");
    }

    #[test]
    fn layer_label_round_trips_for_runtime_pushed_layers() {
        let h = KeymapHandle::new();
        let snippet_mode = ModeId::new("snippet");
        let mut bindings = HashMap::new();
        let mut t = KeymapTrie::new();
        let bound = Arc::new(BoundCommand::from_invocation(
            invocation(1),
            src("snippet"),
            KeymapLayer::MinorMode(snippet_mode),
        ));
        t.insert(&[lit('q')], bound);
        bindings.insert(BindingMode::Normal, t);
        let id = h.push_layer(PushLayerKind::MinorMode(snippet_mode), "snippet", bindings);
        assert_eq!(h.layer_label(id).as_deref(), Some("snippet"));
        // Unknown id -> None.
        assert!(h.layer_label(LayerId(9999)).is_none());
    }

    // ---- Slice 8.h: capability gating ----

    /// `Full` -- the host's startup capability -- writes to
    /// every layer. The built-in catalog enumeration relies on
    /// this.
    #[test]
    fn full_capability_writes_to_every_layer() {
        let h = KeymapHandle::new();
        for layer in [
            KeymapLayer::Builtin,
            KeymapLayer::MajorMode(ModeId::new("test-major")),
            KeymapLayer::MinorMode(ModeId::new("test-minor-7")),
            KeymapLayer::User,
            KeymapLayer::Buffer,
        ] {
            let r = h.try_bind(
                KeymapCapability::Full,
                layer,
                BindingMode::Normal,
                &[lit('j')],
                invocation(1),
                src("startup"),
            );
            assert!(r.is_ok(), "Full denied {layer:?}");
            // Clean up so the next iteration doesn't conflict.
            let _ = h.unbind(layer, BindingMode::Normal, &[lit('j')]);
        }
    }

    /// `User` capability writes only to `KeymapLayer::User`.
    /// Mirrors the WIT spec: the compiled `init.rs` runs with
    /// this capability and can rebind `dd` etc., but can't
    /// touch the built-in catalog.
    #[test]
    fn user_capability_accepts_user_layer() {
        let h = KeymapHandle::new();
        let r = h.try_bind(
            KeymapCapability::User,
            KeymapLayer::User,
            BindingMode::Normal,
            &[lit('d'), lit('d')],
            invocation(42),
            src("init.rs:1"),
        );
        assert!(r.is_ok());
    }

    #[test]
    fn user_capability_denies_builtin_layer() {
        let h = KeymapHandle::new();
        let r = h.try_bind(
            KeymapCapability::User,
            KeymapLayer::Builtin,
            BindingMode::Normal,
            &[lit('j')],
            invocation(1),
            src("init.rs"),
        );
        match r {
            Err(KeymapError::CapabilityDenied {
                capability: KeymapCapability::User,
                layer: KeymapLayer::Builtin,
            }) => {}
            other => panic!("expected CapabilityDenied, got {other:?}"),
        }
    }

    #[test]
    fn user_capability_denies_minor_mode_and_buffer_layers() {
        let h = KeymapHandle::new();
        for layer in [
            KeymapLayer::MinorMode(ModeId::new("test-minor")),
            KeymapLayer::Buffer,
        ] {
            let r = h.try_bind(
                KeymapCapability::User,
                layer,
                BindingMode::Normal,
                &[lit('j')],
                invocation(1),
                src("init.rs"),
            );
            assert!(
                matches!(r, Err(KeymapError::CapabilityDenied { .. })),
                "User must deny {layer:?}"
            );
        }
    }

    #[test]
    fn minor_mode_capability_accepts_minor_mode_and_buffer() {
        let h = KeymapHandle::new();
        for layer in [
            KeymapLayer::MinorMode(ModeId::new("test-minor-3")),
            KeymapLayer::Buffer,
        ] {
            let r = h.try_bind(
                KeymapCapability::MinorMode,
                layer,
                BindingMode::Normal,
                &[lit('j')],
                invocation(1),
                src("plugin"),
            );
            assert!(r.is_ok(), "MinorMode denied {layer:?}");
            let _ = h.unbind(layer, BindingMode::Normal, &[lit('j')]);
        }
    }

    #[test]
    fn minor_mode_capability_denies_builtin_and_user() {
        let h = KeymapHandle::new();
        for layer in [
            KeymapLayer::Builtin,
            KeymapLayer::MajorMode(ModeId::new("major-mode")),
            KeymapLayer::User,
        ] {
            let r = h.try_bind(
                KeymapCapability::MinorMode,
                layer,
                BindingMode::Normal,
                &[lit('j')],
                invocation(1),
                src("plugin"),
            );
            assert!(
                matches!(r, Err(KeymapError::CapabilityDenied { .. })),
                "MinorMode must deny {layer:?}"
            );
        }
    }

    #[test]
    fn owned_layer_capability_accepts_only_its_own_id() {
        let h = KeymapHandle::new();
        // Push two minor-mode layers; only the first's mode is
        // authorised by the OwnedLayer capability we mint.
        let mode_a = ModeId::new("plugin-a");
        let mode_b = ModeId::new("plugin-b");
        let _id_a = h.push_layer(PushLayerKind::MinorMode(mode_a), "plugin-a", HashMap::new());
        let _id_b = h.push_layer(PushLayerKind::MinorMode(mode_b), "plugin-b", HashMap::new());
        let cap = KeymapCapability::OwnedLayer { mode_id: mode_a };

        // Plugin-a writes to its own MinorMode(mode_a) -- ok.
        let r = h.try_bind(
            cap,
            KeymapLayer::MinorMode(mode_a),
            BindingMode::Normal,
            &[lit('j')],
            invocation(1),
            src("plugin-a"),
        );
        assert!(r.is_ok());

        // Plugin-a tries to write to plugin-b's layer -- denied.
        let r = h.try_bind(
            cap,
            KeymapLayer::MinorMode(mode_b),
            BindingMode::Normal,
            &[lit('k')],
            invocation(2),
            src("plugin-a"),
        );
        assert!(matches!(r, Err(KeymapError::CapabilityDenied { .. })));

        // Plugin-a tries to write to Builtin -- denied.
        let r = h.try_bind(
            cap,
            KeymapLayer::Builtin,
            BindingMode::Normal,
            &[lit('k')],
            invocation(2),
            src("plugin-a"),
        );
        assert!(matches!(r, Err(KeymapError::CapabilityDenied { .. })));
    }

    #[test]
    fn remove_layer_drops_a_minor_modes_bindings_leaving_others() {
        let h = KeymapHandle::new();
        let mode_a = ModeId::new("plugin-a-mode");
        let mode_b = ModeId::new("plugin-b-mode");
        // Two plugin minor-mode layers, each with one chord (the shape
        // `bind_mode_keymap` produces — an implicitly-created MinorMode layer,
        // no LayerId handed back to the host).
        h.try_bind(
            KeymapCapability::OwnedLayer { mode_id: mode_a },
            KeymapLayer::MinorMode(mode_a),
            BindingMode::Normal,
            &[lit('j')],
            invocation(1),
            src("plugin-a"),
        )
        .unwrap();
        h.try_bind(
            KeymapCapability::OwnedLayer { mode_id: mode_b },
            KeymapLayer::MinorMode(mode_b),
            BindingMode::Normal,
            &[lit('k')],
            invocation(2),
            src("plugin-b"),
        )
        .unwrap();
        assert_eq!(h.binding_count(), 2);

        // Remove plugin-a's layer by its MinorMode key (the host has no LayerId).
        h.remove_layer(KeymapLayer::MinorMode(mode_a));
        assert_eq!(h.binding_count(), 1);
        // plugin-a's chord is gone from every layer; plugin-b's survives.
        assert!(
            h.enumerate_chord_bindings(BindingMode::Normal, &[KeyChord::char('j')])
                .is_empty()
        );
        let b_hits = h.enumerate_chord_bindings(BindingMode::Normal, &[KeyChord::char('k')]);
        assert_eq!(b_hits.len(), 1);
        assert_eq!(b_hits[0].0, KeymapLayer::MinorMode(mode_b));

        // Idempotent: removing an already-gone layer is a no-op.
        h.remove_layer(KeymapLayer::MinorMode(mode_a));
        assert_eq!(h.binding_count(), 1);
    }

    #[test]
    fn user_capability_cannot_push_layer() {
        let h = KeymapHandle::new();
        let r = h.try_push_layer(
            KeymapCapability::User,
            PushLayerKind::MinorMode(ModeId::new("should-fail-mode")),
            "should-fail",
            HashMap::new(),
        );
        assert!(matches!(r, Err(KeymapError::CapabilityDenied { .. })));
    }

    #[test]
    fn minor_mode_capability_can_push_layer() {
        let h = KeymapHandle::new();
        let r = h.try_push_layer(
            KeymapCapability::MinorMode,
            PushLayerKind::MinorMode(ModeId::new("plugin-overlay")),
            "plugin-overlay",
            HashMap::new(),
        );
        assert!(r.is_ok());
    }

    // ── OM.2b: `<leader>` expansion ────────────────────────────────

    #[test]
    fn expand_leader_substitutes_both_spellings_anywhere() {
        assert_eq!(expand_leader("<leader>oh", "<Space>"), "<Space>oh");
        assert_eq!(expand_leader("<Leader>oh", "<Space>"), "<Space>oh");
        // Vim expands the token wherever it appears, not only at the front.
        assert_eq!(expand_leader("g<leader>x", ","), "g,x");
        // Two occurrences both expand.
        assert_eq!(expand_leader("<leader><leader>", ","), ",,");
        // Untouched when absent — the overwhelmingly common case.
        assert_eq!(expand_leader("<C-w>j", "<Space>"), "<C-w>j");
        assert_eq!(expand_leader("dd", "<Space>"), "dd");
    }

    #[test]
    fn a_leader_binding_resolves_under_the_expanded_chord() {
        let h = KeymapHandle::new();
        h.try_bind_chord_string(
            KeymapCapability::User,
            KeymapLayer::User,
            BindingMode::Normal,
            "<leader>oh",
            invocation(7),
            src("org"),
        )
        .expect("binds");

        // It landed as `<Space>oh` — an ordinary chord sequence with no memory
        // of having been written with a leader.
        let seq = parse_chord_sequence("<Space>oh").expect("parses");
        assert!(matches!(
            h.lookup(BindingMode::Normal, &seq),
            LookupResult::Bound { .. }
        ));
    }

    #[test]
    fn set_leader_changes_what_later_bindings_expand_to() {
        let h = KeymapHandle::new();
        assert_eq!(*h.leader(), DEFAULT_LEADER);
        h.set_leader(",");
        h.try_bind_chord_string(
            KeymapCapability::User,
            KeymapLayer::User,
            BindingMode::Normal,
            "<leader>x",
            invocation(9),
            src("user"),
        )
        .expect("binds");
        let seq = parse_chord_sequence(",x").expect("parses");
        assert!(matches!(
            h.lookup(BindingMode::Normal, &seq),
            LookupResult::Bound { .. }
        ));
    }

    #[test]
    fn a_leader_binding_can_be_unbound_by_the_string_that_created_it() {
        // The symmetry `try_unbind_chord_string` exists for. Without
        // expanding on the way out, a plugin could bind `<leader>x` and never
        // reverse it on unload.
        let h = KeymapHandle::new();
        h.try_bind_chord_string(
            KeymapCapability::User,
            KeymapLayer::User,
            BindingMode::Normal,
            "<leader>x",
            invocation(11),
            src("user"),
        )
        .expect("binds");
        let removed = h
            .try_unbind_chord_string(
                KeymapCapability::User,
                KeymapLayer::User,
                BindingMode::Normal,
                "<leader>x",
            )
            .expect("no capability or parse error");
        assert!(removed.is_some(), "the leader binding was reversed");
    }

    #[test]
    fn a_malformed_leader_degrades_to_an_invalid_chord_not_a_panic() {
        let h = KeymapHandle::new();
        h.set_leader("<not-a-key>");
        let err = h.try_bind_chord_string(
            KeymapCapability::User,
            KeymapLayer::User,
            BindingMode::Normal,
            "<leader>x",
            invocation(13),
            src("user"),
        );
        assert!(
            matches!(err, Err(KeymapError::InvalidChord(_))),
            "a bad leader surfaces per-binding, skipped and logged by the caller"
        );
    }

    #[test]
    fn try_bind_chord_string_parses_and_binds() {
        let h = KeymapHandle::new();
        let r = h.try_bind_chord_string(
            KeymapCapability::User,
            KeymapLayer::User,
            BindingMode::Normal,
            "<C-w>j",
            invocation(7),
            src("init.rs"),
        );
        assert!(r.is_ok());

        // The path must round-trip through the trie -- press
        // <C-w> then j and the user-layer binding fires.
        let lookup = h.lookup(
            BindingMode::Normal,
            &[KeyChord::ctrl('w'), KeyChord::char('j')],
        );
        match lookup {
            LookupResult::Bound { command, .. } => {
                assert_eq!(command.command.command, CommandId::new(7));
                assert_eq!(command.layer, KeymapLayer::User);
            }
            other => panic!("expected Bound, got {other:?}"),
        }
    }

    #[test]
    fn try_bind_chord_string_rejects_invalid_chord() {
        let h = KeymapHandle::new();
        // `<lt>` is parseable; `<` alone is not (unterminated angle).
        let r = h.try_bind_chord_string(
            KeymapCapability::User,
            KeymapLayer::User,
            BindingMode::Normal,
            "<not-closed",
            invocation(1),
            src("init.rs"),
        );
        assert!(matches!(r, Err(KeymapError::InvalidChord(_))));
    }

    /// Architecture-doc test: "user remaps `dd` and the
    /// rebinding survives a restart". Persistence isn't a
    /// registry concern (init.rs reruns at boot), so we
    /// simulate the surviving-restart shape: the user's
    /// `[d, d]` binding at `KeymapLayer::User` overrides the
    /// built-in's same-path binding, and the override stays
    /// authoritative across an arbitrary number of intervening
    /// reads / merges.
    #[test]
    fn user_remaps_dd_and_overrides_builtin() {
        let h = KeymapHandle::new();
        // Built-in catalog -- `[d, d]` -> command 100.
        h.try_bind(
            KeymapCapability::Full,
            KeymapLayer::Builtin,
            BindingMode::Normal,
            &[lit('d'), lit('d')],
            invocation(100),
            src("builtin.dd"),
        )
        .unwrap();
        // User `init.rs` -- rebind `[d, d]` -> command 200.
        h.try_bind(
            KeymapCapability::User,
            KeymapLayer::User,
            BindingMode::Normal,
            &[lit('d'), lit('d')],
            invocation(200),
            src("init.rs:42"),
        )
        .unwrap();

        let r = h.lookup(BindingMode::Normal, &[pressed('d'), pressed('d')]);
        match r {
            LookupResult::Bound { command, .. } => {
                assert_eq!(
                    command.command.command,
                    CommandId::new(200),
                    "user override must win",
                );
                assert_eq!(command.layer, KeymapLayer::User);
            }
            other => panic!("expected Bound (user.dd), got {other:?}"),
        }

        // Drive a few synthetic reads to assure the override
        // survives the merged-trie rebuild even when other
        // unrelated writes happen.
        for c in ['j', 'k', 'l'] {
            h.try_bind(
                KeymapCapability::Full,
                KeymapLayer::Builtin,
                BindingMode::Normal,
                &[lit(c)],
                invocation(c as u64),
                src("builtin"),
            )
            .unwrap();
        }
        let r = h.lookup(BindingMode::Normal, &[pressed('d'), pressed('d')]);
        match r {
            LookupResult::Bound { command, .. } => {
                assert_eq!(command.command.command, CommandId::new(200));
            }
            other => panic!("expected Bound (user.dd) after extra binds, got {other:?}"),
        }
    }

    /// Architecture-doc test: "two plugins try to bind the
    /// same chord". Each plugin pushes its own MinorMode layer;
    /// the registry merges in priority order (LayerId
    /// ascending). The plugin pushed last wins, but the older
    /// plugin's binding stays in its layer so a future pop_layer
    /// of the winner restores it.
    #[test]
    fn conflicting_plugins_resolve_via_layer_priority() {
        let h = KeymapHandle::new();
        let mode_a = ModeId::new("plugin-a");
        let mode_b = ModeId::new("plugin-b");

        // Plugin A pushes its layer + binds `<leader>x`.
        let _id_a = h.push_layer(PushLayerKind::MinorMode(mode_a), "plugin-a", HashMap::new());
        h.try_bind(
            KeymapCapability::OwnedLayer { mode_id: mode_a },
            KeymapLayer::MinorMode(mode_a),
            BindingMode::Normal,
            &[lit('x')],
            invocation(1),
            src("plugin-a"),
        )
        .unwrap();

        // Plugin B pushes after A. K.1.b: the registry sorts
        // MinorMode layers by ModeId (alphabetical via the
        // interned string), so "plugin-b" > "plugin-a"; B's
        // layer ends up higher in the merge and wins on
        // overlapping chords. K.1.c will replace this
        // ModeId-alphabetic ordering with per-buffer active-
        // mode reverse-activation order.
        let id_b = h.push_layer(PushLayerKind::MinorMode(mode_b), "plugin-b", HashMap::new());
        h.try_bind(
            KeymapCapability::OwnedLayer { mode_id: mode_b },
            KeymapLayer::MinorMode(mode_b),
            BindingMode::Normal,
            &[lit('x')],
            invocation(2),
            src("plugin-b"),
        )
        .unwrap();

        // Plugin B's binding wins (higher ModeId in alpha order).
        let r = h.lookup(BindingMode::Normal, &[pressed('x')]);
        match r {
            LookupResult::Bound { command, .. } => {
                assert_eq!(command.command.command, CommandId::new(2));
            }
            other => panic!("expected Bound (plugin-b.x), got {other:?}"),
        }

        // Pop plugin B; plugin A's binding resurfaces.
        h.pop_layer(id_b);
        let r = h.lookup(BindingMode::Normal, &[pressed('x')]);
        match r {
            LookupResult::Bound { command, .. } => {
                assert_eq!(
                    command.command.command,
                    CommandId::new(1),
                    "plugin-a's binding should reappear after b pops",
                );
            }
            other => panic!("expected Bound (plugin-a.x), got {other:?}"),
        }
    }

    /// Architecture-doc test: "plugin binds chord that fires
    /// plugin command". Without the WASM host, we simulate the
    /// host-side bind path: a plugin with a dedicated
    /// `OwnedLayer` capability binds a chord to a typed
    /// `CommandInvocation` carrying the plugin's command id.
    /// Lookup of the chord returns the plugin command.
    #[test]
    fn plugin_binds_chord_that_fires_plugin_command() {
        let h = KeymapHandle::new();
        let mode_id = ModeId::new("plugin-foo");
        let _id = h.push_layer(
            PushLayerKind::MinorMode(mode_id),
            "plugin-foo",
            HashMap::new(),
        );
        let cap = KeymapCapability::OwnedLayer { mode_id };
        let plugin_cmd = invocation(0xFEED);

        // Bind `<C-x>fo` (multi-chord prefix, since `<leader>`
        // isn't yet parseable by `parse_chord_sequence`).
        h.try_bind_chord_string(
            cap,
            KeymapLayer::MinorMode(mode_id),
            BindingMode::Normal,
            "<C-x>fo",
            plugin_cmd.clone(),
            src("plugin-foo:wit"),
        )
        .unwrap();

        let path = vec![
            KeyChord::ctrl('x'),
            KeyChord::char('f'),
            KeyChord::char('o'),
        ];
        let r = h.lookup(BindingMode::Normal, &path);
        match r {
            LookupResult::Bound { command, .. } => {
                assert_eq!(command.command.command, plugin_cmd.command);
                assert_eq!(command.layer, KeymapLayer::MinorMode(mode_id));
            }
            other => panic!("expected Bound (plugin command), got {other:?}"),
        }
    }

    // ---- K.1.c: per-buffer active-mode filter ----

    /// K.1.c: `lookup_with_context` with empty `active_modes`
    /// skips every minor-mode layer's bindings. Legacy
    /// `lookup` (which iterates *all* registered minor modes)
    /// continues to see them — that's the back-compat path.
    /// Together: the new context-aware API lets callers opt
    /// into per-buffer gating without disrupting any existing
    /// dispatch path.
    #[test]
    fn lookup_with_context_empty_active_modes_skips_minor_modes() {
        let h = KeymapHandle::new();
        let diff_mode = ModeId::new("diff-mode");
        // Push diff-mode with `do` → command 42.
        let mut bindings = HashMap::new();
        let mut trie = KeymapTrie::new();
        let bound = Arc::new(BoundCommand::from_invocation(
            invocation(42),
            src("diff-mode.do"),
            KeymapLayer::MinorMode(diff_mode),
        ));
        trie.insert(&[lit('d'), lit('o')], bound);
        bindings.insert(BindingMode::Normal, trie);
        h.push_layer(PushLayerKind::MinorMode(diff_mode), "diff-mode", bindings);

        // Legacy lookup sees the binding (all modes active).
        let legacy = h.lookup(BindingMode::Normal, &[pressed('d'), pressed('o')]);
        assert!(
            matches!(legacy, LookupResult::Bound { .. }),
            "legacy lookup must see diff-mode.do"
        );

        // Context-aware lookup with empty active_modes does NOT
        // fire the diff-mode binding — diff-mode isn't active.
        let ctx_empty =
            h.lookup_with_context(BindingMode::Normal, &[pressed('d'), pressed('o')], &[]);
        assert!(
            matches!(ctx_empty, LookupResult::Unbound),
            "lookup_with_context(&[]) must NOT see diff-mode.do (mode not active)"
        );

        // Context-aware with diff-mode listed → fires.
        let ctx_active = h.lookup_with_context(
            BindingMode::Normal,
            &[pressed('d'), pressed('o')],
            &[diff_mode],
        );
        match ctx_active {
            LookupResult::Bound { command, .. } => {
                assert_eq!(command.command.command, CommandId::new(42));
            }
            other => panic!("expected Bound (diff-mode.do active), got {other:?}"),
        }
    }

    /// K.1.c: chord reuse across modes is the headline
    /// composability story. Two modes both bind `do` to
    /// different commands; the lookup result depends on which
    /// mode is in `active_modes` for that buffer. Per-buffer
    /// activation drives semantics — exactly the emacs
    /// `(:map foo-mode-map …)` shape.
    #[test]
    fn lookup_with_context_chord_reuse_across_modes() {
        let h = KeymapHandle::new();
        let diff_mode = ModeId::new("diff-mode");
        let overlay_mode = ModeId::new("my-overlay-mode");

        // diff-mode binds `do` → command 100 (diff-get).
        let mut diff_bindings = HashMap::new();
        let mut diff_trie = KeymapTrie::new();
        diff_trie.insert(
            &[lit('d'), lit('o')],
            Arc::new(BoundCommand::from_invocation(
                invocation(100),
                src("diff-mode.do"),
                KeymapLayer::MinorMode(diff_mode),
            )),
        );
        diff_bindings.insert(BindingMode::Normal, diff_trie);
        h.push_layer(
            PushLayerKind::MinorMode(diff_mode),
            "diff-mode",
            diff_bindings,
        );

        // overlay-mode binds the same `do` → command 200.
        let mut overlay_bindings = HashMap::new();
        let mut overlay_trie = KeymapTrie::new();
        overlay_trie.insert(
            &[lit('d'), lit('o')],
            Arc::new(BoundCommand::from_invocation(
                invocation(200),
                src("overlay.do"),
                KeymapLayer::MinorMode(overlay_mode),
            )),
        );
        overlay_bindings.insert(BindingMode::Normal, overlay_trie);
        h.push_layer(
            PushLayerKind::MinorMode(overlay_mode),
            "overlay",
            overlay_bindings,
        );

        // Buffer A: only diff-mode active → diff-mode.do wins.
        match h.lookup_with_context(
            BindingMode::Normal,
            &[pressed('d'), pressed('o')],
            &[diff_mode],
        ) {
            LookupResult::Bound { command, .. } => {
                assert_eq!(command.command.command, CommandId::new(100));
            }
            other => panic!("expected diff-mode.do, got {other:?}"),
        }

        // Buffer B: only overlay-mode active → overlay.do wins.
        match h.lookup_with_context(
            BindingMode::Normal,
            &[pressed('d'), pressed('o')],
            &[overlay_mode],
        ) {
            LookupResult::Bound { command, .. } => {
                assert_eq!(command.command.command, CommandId::new(200));
            }
            other => panic!("expected overlay.do, got {other:?}"),
        }

        // Buffer C: neither active → no binding.
        let neither =
            h.lookup_with_context(BindingMode::Normal, &[pressed('d'), pressed('o')], &[]);
        assert!(matches!(neither, LookupResult::Unbound));
    }

    /// A `MajorMode` layer must be gated by the active major,
    /// exactly like a `MinorMode` layer is gated by active minors.
    /// Regression: major-mode keymaps were folded into the
    /// always-on merge, so the first major with a real keymap
    /// (`ai-conversation`'s `i` → focus-prompt) fired its chords in
    /// EVERY buffer — pressing `i` on the read-only dashboard jumped
    /// the cursor to EOF and entered Insert.
    #[test]
    fn lookup_with_context_gates_major_mode_by_active_major() {
        let h = KeymapHandle::new();
        let convo = ModeId::new("ai-conversation-mode");
        // ai-conversation binds `i` → command 156 (focus-prompt),
        // registered as a MAJOR-mode layer.
        let mut bindings = HashMap::new();
        let mut trie = KeymapTrie::new();
        trie.insert(
            &[lit('i')],
            Arc::new(BoundCommand::from_invocation(
                invocation(156),
                src("ai-conversation.focus-prompt"),
                KeymapLayer::MajorMode(convo),
            )),
        );
        bindings.insert(BindingMode::Normal, trie);
        h.push_layer(
            PushLayerKind::MajorMode(convo),
            "ai-conversation-mode",
            bindings,
        );

        // A buffer whose active major is NOT ai-conversation (e.g. the
        // dashboard) must NOT resolve `i` to focus-prompt.
        let other_major = ModeId::new("dashboard-mode");
        let on_dashboard =
            h.lookup_with_context(BindingMode::Normal, &[pressed('i')], &[other_major]);
        assert!(
            matches!(on_dashboard, LookupResult::Unbound),
            "major-mode `i` must NOT fire when a different major is active, got {on_dashboard:?}"
        );

        // Empty active modes (no major resolved yet) — also must not fire.
        let no_modes = h.lookup_with_context(BindingMode::Normal, &[pressed('i')], &[]);
        assert!(
            matches!(no_modes, LookupResult::Unbound),
            "major-mode `i` must NOT fire with no active major, got {no_modes:?}"
        );

        // The ai-conversation buffer (its major active) DOES resolve it.
        let on_convo = h.lookup_with_context(BindingMode::Normal, &[pressed('i')], &[convo]);
        match on_convo {
            LookupResult::Bound { command, .. } => {
                assert_eq!(command.command.command, CommandId::new(156));
            }
            other => panic!("expected focus-prompt bound on ai-conversation, got {other:?}"),
        }
    }

    /// Introspection regression (the `:describe-key` half of 210da76c):
    /// `resolve_trace` must mark a `MajorMode` hit `active` iff its id is the
    /// buffer's active major — NOT unconditionally. The old code hard-coded
    /// `MajorMode(_) => true` (a stale "majors are always-on" assumption), so
    /// `:describe-key i` reported `ai-conversation`'s `i` → focus-prompt as
    /// firing in EVERY buffer.
    #[test]
    fn resolve_trace_gates_major_mode_hit_by_active_major() {
        let h = KeymapHandle::new();
        let convo = ModeId::new("ai-conversation-mode");
        // Builtin `i` (always-on) + a MajorMode(ai-conversation) `i`.
        h.bind(
            KeymapLayer::Builtin,
            BindingMode::Normal,
            &[lit('i')],
            invocation(1),
            src("builtin.insert"),
        );
        let mut bindings = HashMap::new();
        let mut trie = KeymapTrie::new();
        trie.insert(
            &[lit('i')],
            Arc::new(BoundCommand::from_invocation(
                invocation(156),
                src("ai-conversation.focus-prompt"),
                KeymapLayer::MajorMode(convo),
            )),
        );
        bindings.insert(BindingMode::Normal, trie);
        h.push_layer(
            PushLayerKind::MajorMode(convo),
            "ai-conversation-mode",
            bindings,
        );

        let major_hit = |active_modes: &[ModeId]| -> bool {
            let res = h.resolve_trace(BindingMode::Normal, &[pressed('i')], active_modes);
            res.hits
                .iter()
                .find(|hit| matches!(hit.layer, KeymapLayer::MajorMode(id) if id == convo))
                .map(|hit| hit.active)
                .expect("the MajorMode(ai-conversation) hit is enumerated")
        };

        // A different active major (e.g. the dashboard) → NOT active.
        assert!(
            !major_hit(&[ModeId::new("dashboard-mode")]),
            "a non-active major's binding must not be marked active in introspection",
        );
        // No active major → NOT active.
        assert!(
            !major_hit(&[]),
            "no active major → the major hit is inactive"
        );
        // The ai-conversation buffer (its major active) → active.
        assert!(
            major_hit(&[convo]),
            "the active major's binding IS active on its own buffer",
        );

        // The Builtin hit is always active regardless of the mode slice.
        let res = h.resolve_trace(BindingMode::Normal, &[pressed('i')], &[]);
        let builtin_active = res
            .hits
            .iter()
            .find(|hit| matches!(hit.layer, KeymapLayer::Builtin))
            .map(|hit| hit.active)
            .expect("the Builtin hit is enumerated");
        assert!(builtin_active, "Builtin is always-on");
    }

    /// K.1.c: "last-activated wins" for overlapping minor-mode
    /// bindings — the per-buffer activation order in
    /// `active_modes` is iterated in order, with later
    /// entries overlaying earlier ones (matching emacs's
    /// `minor-mode-map-alist` re-promotion semantics).
    /// Reordering `active_modes` flips the winner without
    /// re-registering anything in the keymap registry.
    #[test]
    fn lookup_with_context_last_activated_wins() {
        let h = KeymapHandle::new();
        let mode_a = ModeId::new("mode-a");
        let mode_b = ModeId::new("mode-b");

        let bind_in = |mode_id: ModeId, cmd: u64| {
            let mut bindings = HashMap::new();
            let mut trie = KeymapTrie::new();
            trie.insert(
                &[lit('x')],
                Arc::new(BoundCommand::from_invocation(
                    invocation(cmd),
                    src("test"),
                    KeymapLayer::MinorMode(mode_id),
                )),
            );
            bindings.insert(BindingMode::Normal, trie);
            h.push_layer(PushLayerKind::MinorMode(mode_id), "test", bindings);
        };
        bind_in(mode_a, 1);
        bind_in(mode_b, 2);

        // [a, b] order: b activated last → b wins.
        match h.lookup_with_context(BindingMode::Normal, &[pressed('x')], &[mode_a, mode_b]) {
            LookupResult::Bound { command, .. } => {
                assert_eq!(
                    command.command.command,
                    CommandId::new(2),
                    "last-activated (b) must win",
                );
            }
            other => panic!("expected Bound, got {other:?}"),
        }

        // [b, a] order: a activated last → a wins.
        match h.lookup_with_context(BindingMode::Normal, &[pressed('x')], &[mode_b, mode_a]) {
            LookupResult::Bound { command, .. } => {
                assert_eq!(
                    command.command.command,
                    CommandId::new(1),
                    "reordering active_modes flips the winner",
                );
            }
            other => panic!("expected Bound, got {other:?}"),
        }
    }

    /// A mode ranked beneath the always-on layers contributes defaults: the
    /// user's own binding of the key wins over it, and so does an ordinary
    /// mode; with nothing else binding the key, the mode's binding fires.
    #[test]
    fn a_mode_ranked_beneath_yields_to_the_user_and_to_other_modes() {
        let h = KeymapHandle::new();
        let defaults = ModeId::new("defaults-mode");
        let major = ModeId::new("some-major");
        let bind_mode = |cmd: u64, kind: PushLayerKind, layer: KeymapLayer| {
            let mut bindings = HashMap::new();
            let mut trie = KeymapTrie::new();
            for c in ['x', 'y'] {
                trie.insert(
                    &[lit(c)],
                    Arc::new(BoundCommand::from_invocation(
                        invocation(cmd),
                        src("test"),
                        layer,
                    )),
                );
            }
            bindings.insert(BindingMode::Normal, trie);
            h.push_layer(kind, "test", bindings);
        };
        bind_mode(
            1,
            PushLayerKind::MinorMode(defaults),
            KeymapLayer::MinorMode(defaults),
        );
        h.rank_beneath_always_on(defaults, true);
        h.bind(
            KeymapLayer::User,
            BindingMode::Normal,
            &[lit('x')],
            invocation(2),
            src("init.rs"),
        );
        let fired = |active: &[ModeId], c: char| match h.lookup_with_context(
            BindingMode::Normal,
            &[pressed(c)],
            active,
        ) {
            LookupResult::Bound { command, .. } => command.command.command,
            other => panic!("expected Bound, got {other:?}"),
        };

        assert_eq!(
            fired(&[defaults], 'x'),
            CommandId::new(2),
            "the user's binding wins"
        );
        assert_eq!(
            fired(&[defaults], 'y'),
            CommandId::new(1),
            "the default fires otherwise"
        );

        bind_mode(
            3,
            PushLayerKind::MajorMode(major),
            KeymapLayer::MajorMode(major),
        );
        assert_eq!(
            fired(&[defaults, major], 'y'),
            CommandId::new(3),
            "a major wins too"
        );

        h.rank_beneath_always_on(defaults, false);
        assert_eq!(
            fired(&[defaults], 'x'),
            CommandId::new(1),
            "at the default rank a mode's layer is above the user's"
        );

        // A rank set before the layer exists holds once it is pushed, and two
        // modes ranked beneath keep their slice order: the later one wins.
        let other = ModeId::new("other-defaults-mode");
        h.rank_beneath_always_on(defaults, true);
        h.rank_beneath_always_on(other, true);
        bind_mode(
            4,
            PushLayerKind::MinorMode(other),
            KeymapLayer::MinorMode(other),
        );
        assert_eq!(fired(&[defaults, other], 'y'), CommandId::new(4));
        assert_eq!(fired(&[other, defaults], 'y'), CommandId::new(1));
        assert_eq!(
            fired(&[defaults, other], 'x'),
            CommandId::new(2),
            "the user still wins"
        );
    }

    // ── VM.4: a motion is live in Visual (and Select) by construction ──────

    fn stub_motion() -> lattice_grammar::MotionSpec {
        lattice_grammar::MotionSpec {
            curswant: lattice_grammar::CurswantEffect::default(),
            jump: false,
            exclusive: true,
            apply: Arc::new(|ctx| {
                Ok(lattice_grammar::registry::MotionResult {
                    curswant: None,
                    target: ctx.from,
                    linewise: false,
                    exclusive: None,
                    notice: None,
                })
            }),
            args_schema: vec![],
        }
    }

    /// A registry holding one motion and one action, as the live handle the
    /// keymap expects. Two kinds, because every mirror rule is a statement
    /// about the difference between them.
    fn motion_and_action() -> (lattice_grammar::CommandRegistryHandle, CommandId, CommandId) {
        let mut r = lattice_grammar::CommandRegistry::new();
        let motion = r.register_motion("motion:vm4-test", "mirror test motion", stub_motion());
        let action = r.register_action(
            "action:vm4-test",
            "mirror test action",
            lattice_grammar::ActionSpec {
                apply: Arc::new(|_| Ok(lattice_grammar::Effect::None)),
                args_schema: vec![],
            },
        );
        (Arc::new(ArcSwap::from_pointee(r)), motion.0, action)
    }

    fn special(k: SpecialKey) -> ChordPattern {
        ChordPattern::Literal(KeyChord::special(k))
    }

    fn slot(
        h: &KeymapHandle,
        layer: KeymapLayer,
        mode: BindingMode,
        path: &[ChordPattern],
    ) -> Option<Arc<BoundCommand>> {
        h.layer_bindings(layer, mode)
            .into_iter()
            .find(|(p, _)| p.as_slice() == path)
            .map(|(_, b)| b)
    }

    fn command_at(
        h: &KeymapHandle,
        layer: KeymapLayer,
        mode: BindingMode,
        path: &[ChordPattern],
    ) -> Option<CommandId> {
        slot(h, layer, mode, path).map(|b| b.command.command)
    }

    fn bind_normal(h: &KeymapHandle, path: &[ChordPattern], id: CommandId) {
        h.bind(
            KeymapLayer::Builtin,
            BindingMode::Normal,
            path,
            CommandInvocation::of(id),
            src("t"),
        );
    }

    /// `]]` is printable. It extends the selection in Visual, but in Select
    /// it must stay unbound so `]` overtypes.
    #[test]
    fn a_printable_motion_is_live_in_visual_but_not_select() {
        let (commands, motion, _) = motion_and_action();
        let h = KeymapHandle::new();
        h.set_command_registry(commands);
        let path = [lit(']'), lit(']')];
        bind_normal(&h, &path, motion);

        assert_eq!(
            command_at(&h, KeymapLayer::Builtin, BindingMode::Visual, &path),
            Some(motion),
            "a motion is live in Visual without anyone binding it there"
        );
        assert_eq!(
            command_at(&h, KeymapLayer::Builtin, BindingMode::Select, &path),
            None,
            "a printable motion in Select would take the key meant to overtype"
        );
    }

    #[test]
    fn a_non_printable_motion_is_live_in_visual_and_select() {
        let (commands, motion, _) = motion_and_action();
        let h = KeymapHandle::new();
        h.set_command_registry(commands);
        for path in [
            vec![ChordPattern::Literal(ctrl('d'))],
            vec![special(SpecialKey::PageDown)],
        ] {
            bind_normal(&h, &path, motion);
            for mode in [BindingMode::Visual, BindingMode::Select] {
                assert_eq!(
                    command_at(&h, KeymapLayer::Builtin, mode, &path),
                    Some(motion),
                    "{path:?} can't be typed, so it extends in {mode:?}"
                );
            }
        }
    }

    #[test]
    fn an_action_bound_in_normal_is_not_mirrored() {
        let (commands, _, action) = motion_and_action();
        let h = KeymapHandle::new();
        h.set_command_registry(commands);
        let path = [special(SpecialKey::PageDown)];
        bind_normal(&h, &path, action);

        for mode in [BindingMode::Visual, BindingMode::Select] {
            assert_eq!(command_at(&h, KeymapLayer::Builtin, mode, &path), None);
        }
    }

    /// The hole VM.4 exists to close. `push_layer` REPLACES a mode layer's
    /// tries wholesale, so under the host-pass design a re-pushed mode layer
    /// lost its Visual motions until something re-ran the pass.
    #[test]
    fn a_re_pushed_mode_layer_keeps_its_visual_motion() {
        let (commands, motion, _) = motion_and_action();
        let h = KeymapHandle::new();
        h.set_command_registry(commands);
        let mode_id = ModeId::new("vm4-repush");
        let layer = KeymapLayer::MinorMode(mode_id);
        let path = [lit(']'), lit(']')];

        let tries = || {
            let mut normal = KeymapTrie::new();
            normal.insert(
                &path,
                Arc::new(BoundCommand::from_invocation(
                    CommandInvocation::of(motion),
                    src("t"),
                    layer,
                )),
            );
            HashMap::from([(BindingMode::Normal, normal)])
        };
        h.push_layer(PushLayerKind::MinorMode(mode_id), "vm4", tries());
        h.push_layer(PushLayerKind::MinorMode(mode_id), "vm4", tries());

        assert_eq!(
            command_at(&h, layer, BindingMode::Visual, &path),
            Some(motion),
            "a re-push must not strip the mirror"
        );
    }

    /// A caller-built trie that names Visual explicitly, sharing one `Arc`
    /// with Normal (the natural way to build one), keeps that Visual row when
    /// Normal is unbound. Select, which it didn't name, was the mirror and
    /// follows Normal out.
    #[test]
    fn a_pushed_layer_that_names_visual_keeps_it_after_normal_goes() {
        let (commands, motion, _) = motion_and_action();
        let h = KeymapHandle::new();
        h.set_command_registry(commands);
        let mode_id = ModeId::new("vm4-explicit-push");
        let layer = KeymapLayer::MinorMode(mode_id);
        let path = [special(SpecialKey::PageDown)];
        let shared = Arc::new(BoundCommand::from_invocation(
            CommandInvocation::of(motion),
            src("t"),
            layer,
        ));
        let mut normal = KeymapTrie::new();
        normal.insert(&path, Arc::clone(&shared));
        let mut visual = KeymapTrie::new();
        visual.insert(&path, shared);
        h.push_layer(
            PushLayerKind::MinorMode(mode_id),
            "vm4",
            HashMap::from([(BindingMode::Normal, normal), (BindingMode::Visual, visual)]),
        );
        assert_eq!(
            command_at(&h, layer, BindingMode::Select, &path),
            Some(motion),
            "test premise: Select got the mirror"
        );

        h.unbind(layer, BindingMode::Normal, &path);
        assert_eq!(
            command_at(&h, layer, BindingMode::Visual, &path),
            Some(motion),
            "Visual was declared by the caller, so it isn't the mirror's to remove"
        );
        assert_eq!(command_at(&h, layer, BindingMode::Select, &path), None);
    }

    #[test]
    fn setting_the_registry_after_binding_mirrors_what_already_exists() {
        let (commands, motion, _) = motion_and_action();
        let h = KeymapHandle::new();
        let path = [lit(']'), lit(']')];
        bind_normal(&h, &path, motion);
        assert_eq!(
            command_at(&h, KeymapLayer::Builtin, BindingMode::Visual, &path),
            None,
            "test premise: nothing to ask 'is this a motion?', so nothing mirrored"
        );

        h.set_command_registry(commands);
        assert_eq!(
            command_at(&h, KeymapLayer::Builtin, BindingMode::Visual, &path),
            Some(motion),
            "the order boot sets the registry in must not matter"
        );
        assert!(
            matches!(
                h.lookup(BindingMode::Visual, &[pressed(']'), pressed(']')]),
                LookupResult::Bound { .. }
            ),
            "the rescan must reach the merged trie a keystroke reads"
        );
    }

    #[test]
    fn a_deliberate_visual_binding_survives_whichever_order_it_lands_in() {
        let (commands, motion, action) = motion_and_action();
        let path = [lit(']'), lit(']')];
        let bind_visual = |h: &KeymapHandle| {
            h.bind(
                KeymapLayer::Builtin,
                BindingMode::Visual,
                &path,
                CommandInvocation::of(action),
                src("t"),
            );
        };

        // Visual first, then the Normal motion.
        let h = KeymapHandle::new();
        h.set_command_registry(commands.clone());
        bind_visual(&h);
        bind_normal(&h, &path, motion);
        assert_eq!(
            command_at(&h, KeymapLayer::Builtin, BindingMode::Visual, &path),
            Some(action)
        );

        // The Normal motion first, then Visual.
        let h = KeymapHandle::new();
        h.set_command_registry(commands);
        bind_normal(&h, &path, motion);
        bind_visual(&h);
        assert_eq!(
            command_at(&h, KeymapLayer::Builtin, BindingMode::Visual, &path),
            Some(action)
        );
    }

    /// Bind-if-absent alone gets this wrong: the slot is occupied, so the old
    /// mirror would stay, pointing at a motion the Normal row no longer binds.
    #[test]
    fn rebinding_a_normal_path_moves_its_mirror_with_it() {
        let mut r = lattice_grammar::CommandRegistry::new();
        let first = r
            .register_motion("motion:vm4-first", "first", stub_motion())
            .0;
        let second = r
            .register_motion("motion:vm4-second", "second", stub_motion())
            .0;
        let h = KeymapHandle::new();
        h.set_command_registry(Arc::new(ArcSwap::from_pointee(r)));
        let path = [special(SpecialKey::PageDown)];
        bind_normal(&h, &path, first);
        bind_normal(&h, &path, second);

        for mode in [BindingMode::Visual, BindingMode::Select] {
            assert_eq!(
                command_at(&h, KeymapLayer::Builtin, mode, &path),
                Some(second),
                "the {mode:?} mirror must follow the Normal row it mirrors"
            );
        }
    }

    #[test]
    fn rebinding_a_normal_motion_to_an_action_removes_the_mirror() {
        let (commands, motion, action) = motion_and_action();
        let h = KeymapHandle::new();
        h.set_command_registry(commands);
        let path = [special(SpecialKey::PageDown)];
        bind_normal(&h, &path, motion);
        bind_normal(&h, &path, action);

        for mode in [BindingMode::Visual, BindingMode::Select] {
            assert_eq!(
                command_at(&h, KeymapLayer::Builtin, mode, &path),
                None,
                "an action is not live in {mode:?} just because a motion used to be"
            );
        }
    }

    #[test]
    fn unbinding_normal_removes_the_mirror_but_not_a_deliberate_binding() {
        let (commands, motion, action) = motion_and_action();
        let h = KeymapHandle::new();
        h.set_command_registry(commands);
        let mirrored = [lit(']'), lit(']')];
        let deliberate = [lit('['), lit('[')];
        bind_normal(&h, &mirrored, motion);
        h.bind(
            KeymapLayer::Builtin,
            BindingMode::Visual,
            &deliberate,
            CommandInvocation::of(action),
            src("t"),
        );
        bind_normal(&h, &deliberate, motion);

        h.unbind(KeymapLayer::Builtin, BindingMode::Normal, &mirrored);
        h.unbind(KeymapLayer::Builtin, BindingMode::Normal, &deliberate);

        assert_eq!(
            command_at(&h, KeymapLayer::Builtin, BindingMode::Visual, &mirrored),
            None
        );
        assert_eq!(
            command_at(&h, KeymapLayer::Builtin, BindingMode::Visual, &deliberate),
            Some(action),
            "unbinding Normal must not take a binding someone wrote in Visual"
        );
    }

    /// `bind_modes` shares one `Arc` across the modes it names. A Visual copy
    /// named alongside Normal is an explicit declaration, and must survive an
    /// unbind of Normal that removes a mirror.
    #[test]
    fn bind_modes_normal_and_visual_declares_visual_explicitly() {
        let (commands, motion, _) = motion_and_action();
        let h = KeymapHandle::new();
        h.set_command_registry(commands);
        let path = [special(SpecialKey::PageDown)];
        h.bind_modes(
            KeymapLayer::Builtin,
            &[BindingMode::Normal, BindingMode::Visual],
            &path,
            CommandInvocation::of(motion),
            src("t"),
        );
        assert_eq!(
            command_at(&h, KeymapLayer::Builtin, BindingMode::Select, &path),
            Some(motion),
            "test premise: Select, which wasn't named, got the mirror"
        );

        h.unbind(KeymapLayer::Builtin, BindingMode::Normal, &path);
        assert_eq!(
            command_at(&h, KeymapLayer::Builtin, BindingMode::Visual, &path),
            Some(motion),
            "Visual was named explicitly, so it isn't the mirror's to remove"
        );
        assert_eq!(
            command_at(&h, KeymapLayer::Builtin, BindingMode::Select, &path),
            None,
            "Select was the mirror, and followed Normal out"
        );
    }

    #[test]
    fn no_registry_means_no_mirror_and_no_panic() {
        let (_, motion, _) = motion_and_action();
        let h = KeymapHandle::new();
        let path = [special(SpecialKey::PageDown)];
        bind_normal(&h, &path, motion);
        h.unbind(KeymapLayer::Builtin, BindingMode::Normal, &path);
        for mode in [BindingMode::Visual, BindingMode::Select] {
            assert_eq!(command_at(&h, KeymapLayer::Builtin, mode, &path), None);
        }
    }

    /// `f{char}`: the exact-pattern slot is `[f, {char}]`, which `lookup`
    /// can't address. It's mirrored into Visual exactly and resolves from a
    /// real keystroke there. In Select `f` stays unbound, so it overtypes.
    #[test]
    fn a_wildcard_motion_path_is_mirrored_exactly() {
        let (commands, motion, _) = motion_and_action();
        let h = KeymapHandle::new();
        h.set_command_registry(commands);
        let path = [lit('f'), ChordPattern::CharLiteral(CharArg::Text)];
        bind_normal(&h, &path, motion);

        assert_eq!(
            command_at(&h, KeymapLayer::Builtin, BindingMode::Visual, &path),
            Some(motion)
        );
        assert!(matches!(
            h.lookup(BindingMode::Visual, &[pressed('f'), pressed('x')]),
            LookupResult::Bound { .. }
        ));
        assert_eq!(
            command_at(&h, KeymapLayer::Builtin, BindingMode::Select, &path),
            None
        );
        assert!(matches!(
            h.lookup(BindingMode::Select, &[pressed('f')]),
            LookupResult::Unbound
        ));
    }

    /// The single definition of "would overtype", pinned case by case. Select's
    /// fallback and the mirror both call it, so this is what they agree on.
    #[test]
    fn overtypes_in_select_matches_the_dispatcher_rule() {
        use lattice_protocol::chord::{KeyKind, KeyMods};
        let with = |key: KeyKind, mods: KeyMods| KeyChord::new(key, mods);

        for c in ['a', 'A', ' ', 'é', '%', '['] {
            assert!(overtypes_in_select(&pressed(c)), "{c:?} is typed text");
        }
        assert!(
            overtypes_in_select(&with(KeyKind::Char('a'), KeyMods::SHIFT)),
            "Shift doesn't make a chord"
        );
        // Vim: "Printable characters, <NL> and <CR> cause the selection to be
        // deleted". <NL> arrives as Ctrl-J.
        let enter = KeyKind::Special(SpecialKey::Enter);
        assert!(overtypes_in_select(&with(enter, KeyMods::NONE)), "<CR>");
        assert!(overtypes_in_select(&with(enter, KeyMods::SHIFT)), "<S-CR>");
        assert!(overtypes_in_select(&ctrl('j')), "<NL> is <C-j>");

        for (label, chord) in [
            ("<C-a>", ctrl('a')),
            ("<M-a>", with(KeyKind::Char('a'), KeyMods::ALT)),
            ("<D-a>", with(KeyKind::Char('a'), KeyMods::SUPER)),
            ("<C-CR>", with(enter, KeyMods::CTRL)),
            ("<M-CR>", with(enter, KeyMods::ALT)),
            (
                "<M-C-j>",
                with(KeyKind::Char('j'), KeyMods::CTRL | KeyMods::ALT),
            ),
            ("<Left>", KeyChord::special(SpecialKey::Left)),
            ("<PageDown>", KeyChord::special(SpecialKey::PageDown)),
            ("<Esc>", KeyChord::special(SpecialKey::Esc)),
            ("<Tab>", KeyChord::special(SpecialKey::Tab)),
        ] {
            assert!(
                !overtypes_in_select(&chord),
                "{label} is a chord, not typing"
            );
        }
    }
}
