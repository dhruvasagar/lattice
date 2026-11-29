//! `KeymapTrie` -- the lookup data structure the keymap registry
//! consults on the keystroke path. Audit slice 8.b of the M3
//! refactor; see `docs/dev/architecture/keymap-architecture.md` for the design.
//!
//! ## Shape
//!
//! Each `TrieNode` carries:
//!
//! - `children: HashMap<KeyChord, TrieNode>` -- exact-match
//!   descents indexed by chord. `gd`'s second descent comes
//!   from `children[KeyChord::char('d')]`.
//! - `char_wildcard: Option<Box<TrieNode>>` -- "any single
//!   printable char" descent. Used for marks (`'a`), registers
//!   (`"a`), find-char (`fX` / `FX` / `tX` / `TX`), macro
//!   names (`@a` / `qa`). Subsumes today's
//!   `BindingMode::AfterMark` / `AfterRegister` / `AfterFindChar`
//!   special-case states.
//! - `binding: Option<Arc<BoundCommand>>` -- terminal binding at
//!   this depth, if any. Internal nodes hold `None`.
//!
//! Lookup walks chord-by-chord. Exact `children` match wins; if
//! absent, fall back to `char_wildcard` (capturing the matched
//! char). Returns:
//!
//! - `Bound` when the walk ends at a node with a terminal
//!   binding (and the input is exhausted).
//! - `Partial` when the walk ends at an internal node with no
//!   terminal but with children -- caller waits for the next
//!   chord.
//! - `Unbound` when no descent matches at some point.
//!
//! ## Performance
//!
//! Lookup is `O(prefix_length)` `HashMap` lookups. With ~500
//! bindings per layer and chord depths of 1-3, the inner cost
//! is two `HashMap::get` calls plus a few branches; bench
//! `keymap_trie_lookup_*` rows in `BENCHMARKS.md` measure it.
//! Allocation-free on the hot path -- the `Vec<char>` of
//! captured wildcards is built only when the path actually
//! crosses a wildcard, which is rare.
//!
//! ## Mutation
//!
//! `insert` / `remove` / `merge_over` are off the hot path
//! (registry construction, layer push/pop, `:bind` invocations).
//! They take `&mut self`; the registry handle (slice 8.c) wraps
//! the trie in `Arc<ArcSwap<KeymapTrie>>` so wait-free reads
//! coexist with these `&mut`-bound mutations -- the registry
//! builds a new trie, swaps the cell, and the old trie drops
//! once readers release their `Arc`.

use std::collections::HashMap;
use std::sync::Arc;

use crate::ModeId;
use lattice_grammar::{CommandInvocation, SourceLocation};

// K.2.1: `ChordPattern` moved to `lattice-protocol` alongside
// `KeyChord` so mode crates can construct registration paths
// without depending on `lattice-host`. Re-exported below for
// the existing `use crate::keymap_trie::ChordPattern` callers
// (`keymap_registry.rs`, `keymap_replace.rs`,
// `multibuffer_keymap.rs`). The matcher engine
// (`KeymapTrie`, `KeymapLayer`, `BoundCommand`) now lives in `lattice-keymap::trie`.
pub use lattice_protocol::{CharArg, ChordPattern};

use lattice_protocol::{KeyChord, KeyKind, KeyMods};

/// Where in the five-layer model (DESIGN.md §5.2.3) a binding
/// originated. Higher value wins on cross-layer conflict; the
/// trie itself doesn't enforce this, the registry does at merge
/// time.
///
/// The derived `Ord` is declaration order (`Builtin < MajorMode(_) <
/// MinorMode(_) < User < Buffer`, same-kind mode layers by mode name),
/// and is the order the registry stores and reports layers in. At
/// lookup time, though, an *active* `MajorMode` / `MinorMode` layer is
/// overlaid above `User` and `Buffer` — see
/// [`KeymapHandle::lookup_with_context`](crate::KeymapHandle::lookup_with_context).
///
/// K.1.b (2026-05-30): `MinorMode` now carries a typed
/// [`ModeId`] instead of an opaque `u32`. The layer's
/// identity = the mode's identity; one layer per mode (not
/// per-push). A re-push for the same `ModeId` replaces the
/// layer's bindings rather than minting a new layer.
/// `OwnedLayer` capability keys off `ModeId` so user /
/// plugin bindings targeting a specific mode's keymap go
/// into that mode's layer and live + die with the mode's
/// activation lifecycle (matching emacs's `(:map foo-mode-map ...)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum KeymapLayer {
    /// Built-in vim default keymap. Lowest priority; user /
    /// plugin bindings shadow these.
    Builtin,
    /// Major-mode keymap (rust, markdown, ...).
    MajorMode(ModeId),
    /// Active minor-mode keymap. The `ModeId` is the layer's
    /// identity — push for the same mode is idempotent on the
    /// layer (bindings replaced, not appended as a sibling).
    /// Cross-mode order at merge time comes from
    /// `active_modes[active_buffer]` (K.1.c), not from the
    /// `ModeId` ordering.
    MinorMode(ModeId),
    /// User config (`init.rs`).
    User,
    /// Per-buffer ad-hoc binding (`:nmap <buffer>`).
    Buffer,
}

/// What the trie returns at a terminal node.
///
/// Carries enough provenance for `:describe-key` and enough
/// information for the dispatcher to fire the binding:
/// - `command` -- the typed `CommandInvocation` to dispatch.
/// - `source` -- where the binding was registered (catalog
///   entry, user `init.rs:42`, plugin `foo.wit:7`).
/// - `layer` -- priority tier for tie-break / shadowing.
#[derive(Debug, Clone)]
pub struct BoundCommand {
    /// The typed invocation the dispatcher runs when the chord resolves.
    pub command: CommandInvocation,
    /// Where the binding was registered, for `:describe-key` provenance.
    pub source: SourceLocation,
    /// The layer the binding was created for. Set at construction by the
    /// caller; [`KeymapHandle::bind`](crate::KeymapHandle::bind) sets it to
    /// the layer it binds into.
    pub layer: KeymapLayer,
    /// SN.3c.2b: `:map`-style augment-and-continue. When `true`, the
    /// dispatcher runs this binding's action AND THEN re-resolves the
    /// same chord against the layers below this one (this binding's
    /// `layer` mode peeled out of the active set), running the native
    /// binding too. `false` (default) = the binding fully handles the
    /// chord and stops, the normal shadowing behavior. Unlike vim's
    /// `:map` recursion this is structurally bounded — each hop peels a
    /// layer, terminating at `Builtin`, so it cannot loop. Declared on
    /// the owning `KeymapEntry`; the host owns the re-resolution.
    pub fall_through: bool,
}

impl BoundCommand {
    /// Construct a binding that dispatches via the
    /// `CommandInvocation`. `fall_through` defaults to `false` (the
    /// binding fully handles its chord); use [`Self::with_fall_through`]
    /// to opt into augment-and-continue.
    pub fn from_invocation(
        command: CommandInvocation,
        source: SourceLocation,
        layer: KeymapLayer,
    ) -> Self {
        Self {
            command,
            source,
            layer,
            fall_through: false,
        }
    }

    /// SN.3c.2b: set the augment-and-continue flag (see
    /// [`BoundCommand::fall_through`]). Builder form so the many
    /// existing `from_invocation` call sites stay source-compatible.
    pub fn with_fall_through(mut self, fall_through: bool) -> Self {
        self.fall_through = fall_through;
        self
    }
}

/// Lookup outcome.
#[derive(Debug, Clone)]
pub enum LookupResult {
    /// Walk terminated at a node with a terminal binding.
    /// `captured` records every char absorbed by `CharLiteral`
    /// wildcards along the path -- empty for binding paths
    /// without wildcards (the common case).
    Bound {
        /// The binding at the terminal node.
        command: Arc<BoundCommand>,
        /// Chars matched by `{char}` wildcards, in path order.
        captured: Vec<char>,
    },
    /// Walk consumed every input chord but landed at an
    /// internal node (children present, no terminal). Caller
    /// stays in pending state and waits for the next chord.
    Partial,
    /// Walk hit a node with no descent matching the next
    /// chord. Caller falls through (Insert mode literal text,
    /// Normal mode no-op, etc.).
    Unbound,
}

/// One immediate child of a trie node, as which-key sees it.
///
/// **Owned, not borrowed.** `KeymapHandle::continuations_with_context`
/// merges the nodes a prefix reaches into a local temporary, which a view
/// holding `&TrieNode` could not outlive. Owning also keeps `TrieNode`
/// private.
#[derive(Debug, Clone)]
pub struct ChildView {
    /// The chord that descends to this child. For the wildcard slot this
    /// is meaningless and the caller reads `NodeView::wildcard` instead.
    pub chord: KeyChord,
    /// The binding sitting AT the child, if it is a terminal node.
    pub binding: Option<Arc<BoundCommand>>,
    /// How many bindings live strictly BELOW the child. Non-zero means
    /// the child is itself a prefix; which-key renders `+N`.
    pub descendants: usize,
}

/// WK.1: the immediate children of the node a prefix names — which-key's
/// view of the trie, as distinct from `:describe-key`'s
/// [`KeymapTrie::walk_continuations`], which wants the whole subtree with
/// provenance. Same trie, different questions.
#[derive(Debug, Clone, Default)]
pub struct NodeView {
    /// Exact-match descents, in unspecified order — the caller sorts
    /// (`children` is a `HashMap`, so an explicit total order is
    /// required or the grid reshuffles between openings of the same
    /// prefix).
    pub children: Vec<ChildView>,
    /// The `{char}` wildcard descent, if this node has one.
    pub wildcard: Option<ChildView>,
    /// A binding at the node ITSELF: the prefix is also bound, vim's
    /// `d`-is-an-operator-and-a-prefix case. Reported in the popup's
    /// footer rather than as a row.
    pub terminal: Option<Arc<BoundCommand>>,
}

impl NodeView {
    /// Nothing to show: no children and no wildcard. A node like this
    /// suppresses the popup rather than rendering an empty box.
    pub fn is_empty(&self) -> bool {
        self.children.is_empty() && self.wildcard.is_none()
    }
}

#[derive(Debug, Default)]
struct TrieNode {
    children: HashMap<KeyChord, TrieNode>,
    char_wildcard: Option<Box<Wildcard>>,
    binding: Option<Arc<BoundCommand>>,
}

/// A `{char}` descent, and what its bindings want the character for. A node
/// has at most one, whatever its [`CharArg`].
#[derive(Debug, Clone)]
struct Wildcard {
    arg: CharArg,
    node: TrieNode,
}

impl Wildcard {
    fn new(arg: CharArg) -> Box<Self> {
        Box::new(Self {
            arg,
            node: TrieNode::default(),
        })
    }
}

impl Clone for TrieNode {
    fn clone(&self) -> Self {
        Self {
            children: self.children.clone(),
            char_wildcard: self.char_wildcard.clone(),
            binding: self.binding.clone(),
        }
    }
}

/// One layer's worth of bindings, indexed for
/// `O(prefix_length)` lookup.
///
/// A plain value type: no locking, no layering. The
/// [`KeymapRegistry`](crate::KeymapRegistry) keeps one per
/// `(layer, BindingMode)` and merges them with [`Self::merge_over`];
/// callers build one directly to hand a whole layer to
/// [`KeymapHandle::push_layer`](crate::KeymapHandle::push_layer).
///
/// # Examples
///
/// ```
/// use std::sync::Arc;
/// use lattice_grammar::{CommandId, CommandInvocation, SourceLocation};
/// use lattice_keymap::{
///     BoundCommand, CharArg, ChordPattern, KeymapLayer, KeymapTrie, LookupResult,
/// };
/// use lattice_protocol::KeyChord;
///
/// let bound = |id| Arc::new(BoundCommand::from_invocation(
///     CommandInvocation::of(CommandId::new(id)),
///     SourceLocation::synthetic("doc"),
///     KeymapLayer::Builtin,
/// ));
/// let lit = |c| ChordPattern::Literal(KeyChord::char(c));
///
/// let mut trie = KeymapTrie::new();
/// trie.insert(&[lit('g'), lit('g')], bound(1));             // gg
/// trie.insert(&[lit('f'), ChordPattern::CharLiteral(CharArg::Text)], bound(2)); // f{char}
///
/// let k = KeyChord::char;
/// assert!(matches!(trie.lookup(&[k('g')]), LookupResult::Partial));
/// assert!(matches!(trie.lookup(&[k('g'), k('g')]), LookupResult::Bound { .. }));
/// assert!(matches!(trie.lookup(&[k('q')]), LookupResult::Unbound));
/// // The wildcard captures the typed char...
/// match trie.lookup(&[k('f'), k('x')]) {
///     LookupResult::Bound { captured, .. } => assert_eq!(captured, vec!['x']),
///     other => panic!("{other:?}"),
/// }
/// // ...but never a modified chord.
/// assert!(matches!(trie.lookup(&[k('f'), KeyChord::ctrl('x')]), LookupResult::Unbound));
/// assert_eq!(trie.binding_count(), 2);
/// ```
#[derive(Debug, Clone, Default)]
pub struct KeymapTrie {
    root: TrieNode,
}

impl KeymapTrie {
    /// Empty trie. Use `insert` to populate.
    pub fn new() -> Self {
        Self::default()
    }

    /// Register `bound` at the chord path `path`. Replaces any
    /// existing binding at the same path (last-bind-wins within
    /// a single trie / layer). Empty path is a no-op (no
    /// "bind nothing").
    pub fn insert(&mut self, path: &[ChordPattern], bound: Arc<BoundCommand>) {
        if path.is_empty() {
            return;
        }
        let mut node = &mut self.root;
        for seg in path {
            node = match seg {
                ChordPattern::Literal(chord) => node.children.entry(*chord).or_default(),
                ChordPattern::CharLiteral(arg) => {
                    let wild = node
                        .char_wildcard
                        .get_or_insert_with(|| Wildcard::new(*arg));
                    wild.arg = *arg;
                    &mut wild.node
                }
            };
        }
        node.binding = Some(bound);
    }

    /// Remove the binding at `path` if present. Returns the
    /// dropped `Arc<BoundCommand>` for callers that want to
    /// surface "what was unbound" in echo messages. Does not
    /// prune empty intermediate nodes -- a future bind at the
    /// same prefix should reuse them, and the wasted nodes are
    /// bounded by the trie's lifetime.
    pub fn remove(&mut self, path: &[ChordPattern]) -> Option<Arc<BoundCommand>> {
        let mut node = &mut self.root;
        for seg in path {
            node = match seg {
                ChordPattern::Literal(chord) => node.children.get_mut(chord)?,
                ChordPattern::CharLiteral(_) => &mut node.char_wildcard.as_deref_mut()?.node,
            };
        }
        node.binding.take()
    }

    /// VM.4: the binding registered at EXACTLY `path`, if any.
    ///
    /// Not [`Self::lookup`], and the difference is why this exists. `lookup`
    /// answers "what does this sequence of PRESSED chords resolve to", and
    /// falls back to the `{char}` wildcard when no exact child matches, so it
    /// can't tell the registration `[f, {char}]` from `[f, x]`, and it can't
    /// be asked about a pattern path at all. The motion mirror needs "is this
    /// exact registration slot occupied", which is a question about PATTERNS.
    /// Here a `CharLiteral` segment walks the wildcard slot and only that slot,
    /// never as a fallback.
    pub fn get(&self, path: &[ChordPattern]) -> Option<&Arc<BoundCommand>> {
        let mut node = &self.root;
        for seg in path {
            node = match seg {
                ChordPattern::Literal(chord) => node.children.get(chord)?,
                ChordPattern::CharLiteral(_) => &node.char_wildcard.as_deref()?.node,
            };
        }
        node.binding.as_ref()
    }

    /// Walk the input chord sequence and return what we found.
    ///
    /// Lookup precedence at each depth: exact `children` match
    /// first; if absent, fall back to `char_wildcard` when the
    /// input chord is a bare printable char (no modifiers).
    /// Modifier-bearing chords (`<C-x>`) never match the
    /// wildcard -- the wildcard's job is "any single typed
    /// char" for marks / registers / find-char.
    pub fn lookup(&self, chords: &[KeyChord]) -> LookupResult {
        let mut node = &self.root;
        let mut captured: Vec<char> = Vec::new();
        for chord in chords {
            if let Some(next) = node.children.get(chord) {
                node = next;
                continue;
            }
            // Wildcard fallback: only bare chars (no
            // modifiers) qualify. `<C-x>` does not match a
            // wildcard intended for `'a` / `"a` / `fX`.
            if chord.mods.is_empty()
                && let KeyKind::Char(c) = chord.key
                && let Some(wild) = node.char_wildcard.as_deref()
            {
                captured.push(c);
                node = &wild.node;
                continue;
            }
            return LookupResult::Unbound;
        }
        match node.binding.as_ref() {
            Some(b) => LookupResult::Bound {
                command: Arc::clone(b),
                captured,
            },
            None => {
                if node.children.is_empty() && node.char_wildcard.is_none() {
                    LookupResult::Unbound
                } else {
                    LookupResult::Partial
                }
            }
        }
    }

    /// Descend `chords` and return the node reached, or `None` when
    /// the path leaves the trie. Same precedence as [`Self::lookup`]
    /// (exact child first, then `char_wildcard` for a bare char), so
    /// the two agree on which node a sequence names.
    fn descend(&self, chords: &[KeyChord]) -> Option<&TrieNode> {
        let mut node = &self.root;
        for chord in chords {
            if let Some(next) = node.children.get(chord) {
                node = next;
                continue;
            }
            if chord.mods.is_empty()
                && matches!(chord.key, KeyKind::Char(_))
                && let Some(wild) = node.char_wildcard.as_deref()
            {
                node = &wild.node;
                continue;
            }
            return None;
        }
        Some(node)
    }

    /// What the next character is for, if a binding after `prefix` waits for
    /// one. `None` when none does.
    ///
    /// A chord bound at the same point still wins over the `{char}`, as in
    /// [`Self::lookup`].
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    /// use lattice_grammar::{CommandId, CommandInvocation, SourceLocation};
    /// use lattice_keymap::{BoundCommand, CharArg, ChordPattern, KeymapLayer, KeymapTrie};
    /// use lattice_protocol::KeyChord;
    ///
    /// let bound = || Arc::new(BoundCommand::from_invocation(
    ///     CommandInvocation::of(CommandId::new(1)), SourceLocation::synthetic("doc"),
    ///     KeymapLayer::Builtin,
    /// ));
    /// let lit = |c| ChordPattern::Literal(KeyChord::char(c));
    /// let mut trie = KeymapTrie::new();
    /// trie.insert(&[lit('f'), ChordPattern::CharLiteral(CharArg::Text)], bound());
    /// trie.insert(&[lit('m'), ChordPattern::CharLiteral(CharArg::Name)], bound());
    ///
    /// let after = |c| trie.char_arg(&[KeyChord::char(c)]);
    /// assert_eq!(after('f'), Some(CharArg::Text));
    /// assert_eq!(after('m'), Some(CharArg::Name));
    /// assert_eq!(after('x'), None);
    /// ```
    pub fn char_arg(&self, prefix: &[KeyChord]) -> Option<CharArg> {
        Self::char_arg_in(&[self], prefix)
    }

    /// [`Self::char_arg`] on the merge of `layers`, lowest priority first,
    /// without building it. See `descend_in`.
    pub(crate) fn char_arg_in(layers: &[&Self], prefix: &[KeyChord]) -> Option<CharArg> {
        Self::descend_in(layers, prefix, |_| {})
            .iter()
            .rev()
            .filter_map(|node| node.char_wildcard.as_deref())
            .find(|wild| has_binding(&wild.node))
            .map(|wild| wild.arg)
    }

    /// [`Self::lookup`] on the merge of `layers`, lowest priority first,
    /// without building it. See `descend_in`.
    pub(crate) fn lookup_in(layers: &[&Self], chords: &[KeyChord]) -> LookupResult {
        if let [only] = layers {
            return only.lookup(chords);
        }
        let mut captured = Vec::new();
        let nodes = Self::descend_in(layers, chords, |c| captured.push(c));
        if let Some(command) = nodes.iter().rev().find_map(|node| node.binding.as_ref()) {
            return LookupResult::Bound {
                command: Arc::clone(command),
                captured,
            };
        }
        let expects_more =
            |node: &&TrieNode| !node.children.is_empty() || node.char_wildcard.is_some();
        if nodes.iter().any(expects_more) {
            LookupResult::Partial
        } else {
            LookupResult::Unbound
        }
    }

    /// [`Self::node_view`] on the merge of `layers`, lowest priority first.
    /// See `descend_in`. It merges only what is below `prefix`, which the
    /// descendant counts need.
    pub(crate) fn node_view_in(layers: &[&Self], prefix: &[KeyChord]) -> Option<NodeView> {
        match Self::descend_in(layers, prefix, |_| {}).as_slice() {
            [] => None,
            [only] => Some(view_node(only)),
            nodes => {
                let mut merged = TrieNode::default();
                for node in nodes {
                    merge_node(&mut merged, node);
                }
                Some(view_node(&merged))
            }
        }
    }

    /// The nodes that make up the one `chords` reaches in the merge of
    /// `layers`, in the order given. Empty when the chords leave the merge.
    /// `captured` gets each character a `{char}` took.
    ///
    /// Every query on several layers starts here instead of merging them:
    /// a merge copies every binding, and this visits only the nodes on the
    /// path. It has to walk the layers together. At each chord an exact child
    /// in any layer wins over a wildcard in any other, as it would in the
    /// merge, so walking each layer alone would give a different answer.
    fn descend_in<'a>(
        layers: &[&'a Self],
        chords: &[KeyChord],
        mut captured: impl FnMut(char),
    ) -> Vec<&'a TrieNode> {
        let mut nodes: Vec<&TrieNode> = layers.iter().map(|trie| &trie.root).collect();
        let mut next = Vec::with_capacity(nodes.len());
        for chord in chords {
            next.extend(nodes.iter().filter_map(|node| node.children.get(chord)));
            if next.is_empty()
                && chord.mods.is_empty()
                && let KeyKind::Char(c) = chord.key
            {
                let wildcards = nodes.iter().filter_map(|n| n.char_wildcard.as_deref());
                next.extend(wildcards.map(|wild| &wild.node));
                if !next.is_empty() {
                    captured(c);
                }
            }
            std::mem::swap(&mut nodes, &mut next);
            next.clear();
            if nodes.is_empty() {
                break;
            }
        }
        nodes
    }

    /// Walk every binding registered strictly BELOW `prefix`,
    /// invoking `f` with the SUFFIX path (the chords that follow
    /// `prefix`) and the binding at that path.
    ///
    /// This is the subtree `:describe-key` renders when the chord it
    /// was asked about is a prefix rather than a binding — the answer
    /// "`<C-c><C-x>` is not bound" is true and useless, "it is a prefix
    /// with eight continuations" is the answer the user came for.
    ///
    /// A binding sitting exactly AT `prefix` is not emitted; that is
    /// the [`Self::lookup`] answer and is reported separately.
    ///
    /// O(subtree) walk. Telemetry path; never on the keystroke path.
    pub fn walk_continuations<F>(&self, prefix: &[KeyChord], mut f: F)
    where
        F: FnMut(&[ChordPattern], &Arc<BoundCommand>),
    {
        let Some(node) = self.descend(prefix) else {
            return;
        };
        let mut path: Vec<ChordPattern> = Vec::new();
        for (chord, child) in &node.children {
            path.push(ChordPattern::Literal(*chord));
            walk_node(child, &mut path, &mut f);
            path.pop();
        }
        if let Some(wild) = node.char_wildcard.as_deref() {
            path.push(ChordPattern::CharLiteral(wild.arg));
            walk_node(&wild.node, &mut path, &mut f);
            path.pop();
        }
    }

    /// The immediate children of the node `prefix` names, as a
    /// [`NodeView`]. `None` when the prefix leaves the trie — which-key
    /// shows nothing for a chord the keymap does not know.
    ///
    /// Distinct from [`Self::walk_continuations`], which flattens the
    /// whole subtree for `:describe-key`. Which-key wants one row per
    /// next keystroke, so it needs depth one plus a count of what hangs
    /// off each child.
    ///
    /// O(children + subtree) — the descendant counts walk each child's
    /// subtree once. Runs on the actor thread after the idle delay,
    /// never on the keystroke path.
    pub fn node_view(&self, prefix: &[KeyChord]) -> Option<NodeView> {
        self.descend(prefix).map(view_node)
    }

    /// Overlay `other` on top of `self`. `other`'s bindings win
    /// on conflict; the merge is structural so paths in `other`
    /// that don't conflict simply add to `self`'s tree.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    /// use lattice_grammar::{CommandId, CommandInvocation, SourceLocation};
    /// use lattice_keymap::{BoundCommand, ChordPattern, KeymapLayer, KeymapTrie};
    /// use lattice_protocol::KeyChord;
    ///
    /// let bound = |id, layer| Arc::new(BoundCommand::from_invocation(
    ///     CommandInvocation::of(CommandId::new(id)), SourceLocation::synthetic("doc"), layer,
    /// ));
    /// let x = [ChordPattern::Literal(KeyChord::char('x'))];
    /// let y = [ChordPattern::Literal(KeyChord::char('y'))];
    ///
    /// let mut base = KeymapTrie::new();
    /// base.insert(&x, bound(1, KeymapLayer::Builtin));
    /// base.insert(&y, bound(2, KeymapLayer::Builtin));
    /// let mut user = KeymapTrie::new();
    /// user.insert(&x, bound(3, KeymapLayer::User));
    ///
    /// base.merge_over(&user);
    /// assert_eq!(base.get(&x).unwrap().layer, KeymapLayer::User); // overridden
    /// assert_eq!(base.get(&y).unwrap().layer, KeymapLayer::Builtin); // kept
    /// ```
    ///
    /// The registry's layer-stack collapse calls this in
    /// priority order (lowest first) so the highest-priority
    /// layer's bindings end up authoritative. See
    /// `docs/dev/architecture/keymap-architecture.md` §2 + §4 (layer-merge on
    /// write, not on read).
    pub fn merge_over(&mut self, other: &KeymapTrie) {
        merge_node(&mut self.root, &other.root);
    }

    /// Number of terminal bindings in the trie. O(N) walk;
    /// useful for tests + registry telemetry, not on the hot
    /// path.
    pub fn binding_count(&self) -> usize {
        count_node(&self.root)
    }

    /// MARG.2 (2026-06-03): walk every terminal binding,
    /// invoking `f` with the chord path that reaches it and
    /// the `Arc<BoundCommand>` at that path. Used by the
    /// reverse-keymap-cache builder in `KeymapRegistry` to
    /// produce a `command_name → Vec<KeyChord>` map for the
    /// keybinding annotator (see
    /// `docs/dev/architecture/marginalia.md` §6).
    ///
    /// Path slice is borrowed; the closure must capture-by-
    /// clone if it wants to retain the chord sequence. O(N)
    /// over the bound-chord count — same cost class as
    /// [`Self::binding_count`], not on the hot path.
    pub fn walk_bindings<F>(&self, mut f: F)
    where
        F: FnMut(&[ChordPattern], &Arc<BoundCommand>),
    {
        let mut path: Vec<ChordPattern> = Vec::new();
        walk_node(&self.root, &mut path, &mut f);
    }
}

fn walk_node<F>(node: &TrieNode, path: &mut Vec<ChordPattern>, f: &mut F)
where
    F: FnMut(&[ChordPattern], &Arc<BoundCommand>),
{
    if let Some(b) = node.binding.as_ref() {
        f(path.as_slice(), b);
    }
    for (chord, child) in &node.children {
        path.push(ChordPattern::Literal(*chord));
        walk_node(child, path, f);
        path.pop();
    }
    if let Some(wild) = node.char_wildcard.as_deref() {
        path.push(ChordPattern::CharLiteral(wild.arg));
        walk_node(&wild.node, path, f);
        path.pop();
    }
}

fn view_node(node: &TrieNode) -> NodeView {
    let children = node
        .children
        .iter()
        .map(|(chord, child)| ChildView {
            chord: *chord,
            binding: child.binding.clone(),
            descendants: count_node(child) - usize::from(child.binding.is_some()),
        })
        .collect();
    let wildcard = node.char_wildcard.as_deref().map(|wild| ChildView {
        // The wildcard has no chord of its own; callers render it as
        // `{char}` and read this slot rather than the field.
        chord: KeyChord::char('\0'),
        binding: wild.node.binding.clone(),
        descendants: count_node(&wild.node) - usize::from(wild.node.binding.is_some()),
    });
    NodeView {
        children,
        wildcard,
        terminal: node.binding.clone(),
    }
}

fn merge_node(dst: &mut TrieNode, src: &TrieNode) {
    if let Some(b) = src.binding.as_ref() {
        dst.binding = Some(Arc::clone(b));
    }
    for (chord, src_child) in &src.children {
        let dst_child = dst.children.entry(*chord).or_default();
        merge_node(dst_child, src_child);
    }
    if let Some(src_wild) = src.char_wildcard.as_deref() {
        let dst_wild = dst
            .char_wildcard
            .get_or_insert_with(|| Wildcard::new(src_wild.arg));
        // Like the bindings, the overlay's argument wins. `remove` can leave
        // a wildcard with no bindings, and that overrides nothing.
        if has_binding(&src_wild.node) {
            dst_wild.arg = src_wild.arg;
        }
        merge_node(&mut dst_wild.node, &src_wild.node);
    }
}

/// Whether anything is bound at `node` or below it.
fn has_binding(node: &TrieNode) -> bool {
    node.binding.is_some()
        || node.children.values().any(has_binding)
        || node
            .char_wildcard
            .as_deref()
            .is_some_and(|wild| has_binding(&wild.node))
}

fn count_node(node: &TrieNode) -> usize {
    let mut n = if node.binding.is_some() { 1 } else { 0 };
    for child in node.children.values() {
        n += count_node(child);
    }
    if let Some(wild) = node.char_wildcard.as_deref() {
        n += count_node(&wild.node);
    }
    n
}

// `KeyMods::is_empty` is `pub const` on `KeyChord::mods`; this
// helper is only here to silence an unused-import warning if
// future revisions of this file stop using `KeyMods` directly.
#[allow(dead_code)]
fn _assert_mods_used(m: KeyMods) -> bool {
    m.is_empty()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;
    use lattice_protocol::ids::CommandId;

    fn fake_bound(label: &'static str) -> Arc<BoundCommand> {
        // Tests don't dispatch the invocation; they just verify
        // the trie returns the right `Arc<BoundCommand>` at the
        // right path.
        let _ = label;
        Arc::new(BoundCommand::from_invocation(
            CommandInvocation::of(CommandId::new(0)),
            SourceLocation::synthetic("test"),
            KeymapLayer::Builtin,
        ))
    }

    fn lit(c: char) -> ChordPattern {
        ChordPattern::Literal(KeyChord::char(c))
    }

    fn ctrl_lit(c: char) -> ChordPattern {
        ChordPattern::Literal(KeyChord::ctrl(c))
    }

    fn pressed(c: char) -> KeyChord {
        KeyChord::char(c)
    }

    #[test]
    fn lookup_returns_bound_at_terminal() {
        let mut t = KeymapTrie::new();
        let bound = fake_bound("dd");
        t.insert(&[lit('d'), lit('d')], Arc::clone(&bound));

        let r = t.lookup(&[pressed('d'), pressed('d')]);
        match r {
            LookupResult::Bound { command, captured } => {
                assert!(Arc::ptr_eq(&command, &bound));
                assert!(captured.is_empty());
            }
            other => panic!("expected Bound, got {other:?}"),
        }
    }

    #[test]
    fn lookup_returns_partial_at_internal_node() {
        let mut t = KeymapTrie::new();
        t.insert(&[lit('g'), lit('d')], fake_bound("gd"));

        let r = t.lookup(&[pressed('g')]);
        assert!(matches!(r, LookupResult::Partial), "got {r:?}");
    }

    #[test]
    fn lookup_returns_unbound_when_no_descent_matches() {
        let mut t = KeymapTrie::new();
        t.insert(&[lit('g'), lit('d')], fake_bound("gd"));

        // `q` has no entry at root.
        let r = t.lookup(&[pressed('q')]);
        assert!(matches!(r, LookupResult::Unbound), "got {r:?}");

        // `g` then `q` -- `g` is a partial node, but `q` doesn't
        // descend from it.
        let r = t.lookup(&[pressed('g'), pressed('q')]);
        assert!(matches!(r, LookupResult::Unbound), "got {r:?}");
    }

    #[test]
    fn lookup_walks_wildcard_and_captures_char() {
        let mut t = KeymapTrie::new();
        t.insert(
            &[lit('f'), ChordPattern::CharLiteral(CharArg::Text)],
            fake_bound("find_char"),
        );

        let r = t.lookup(&[pressed('f'), pressed('x')]);
        match r {
            LookupResult::Bound { captured, .. } => {
                assert_eq!(captured, vec!['x']);
            }
            other => panic!("expected Bound, got {other:?}"),
        }

        // Different char -> still bound, captures that char.
        let r = t.lookup(&[pressed('f'), pressed('Q')]);
        match r {
            LookupResult::Bound { captured, .. } => {
                assert_eq!(captured, vec!['Q']);
            }
            other => panic!("expected Bound, got {other:?}"),
        }
    }

    #[test]
    fn lookup_prefers_exact_match_over_wildcard() {
        let mut t = KeymapTrie::new();
        t.insert(
            &[lit('f'), ChordPattern::CharLiteral(CharArg::Text)],
            fake_bound("find_char_wild"),
        );
        let exact = fake_bound("find_char_q_specific");
        t.insert(&[lit('f'), lit('q')], Arc::clone(&exact));

        // `f q` -- exact match wins.
        let r = t.lookup(&[pressed('f'), pressed('q')]);
        match r {
            LookupResult::Bound { command, captured } => {
                assert!(Arc::ptr_eq(&command, &exact));
                assert!(captured.is_empty(), "exact-match path captures nothing");
            }
            other => panic!("expected Bound, got {other:?}"),
        }

        // `f x` -- falls through to wildcard.
        let r = t.lookup(&[pressed('f'), pressed('x')]);
        match r {
            LookupResult::Bound { captured, .. } => {
                assert_eq!(captured, vec!['x']);
            }
            other => panic!("expected Bound, got {other:?}"),
        }
    }

    #[test]
    fn wildcard_does_not_match_modifier_bearing_chord() {
        let mut t = KeymapTrie::new();
        t.insert(
            &[lit('f'), ChordPattern::CharLiteral(CharArg::Text)],
            fake_bound("find_char"),
        );

        // `f <C-x>` -- the wildcard is intended for "any TYPED
        // char", not Ctrl-x.
        let r = t.lookup(&[pressed('f'), KeyChord::ctrl('x')]);
        assert!(matches!(r, LookupResult::Unbound), "got {r:?}");
    }

    #[test]
    fn remove_returns_dropped_binding_and_makes_path_unbound() {
        let mut t = KeymapTrie::new();
        let bound = fake_bound("dd");
        t.insert(&[lit('d'), lit('d')], Arc::clone(&bound));

        let dropped = t.remove(&[lit('d'), lit('d')]).expect("had binding");
        assert!(Arc::ptr_eq(&dropped, &bound));

        // After removal, the full `dd` lookup hits a node with
        // no binding AND no further descents -- Unbound. The
        // `d` prefix is still Partial because the empty
        // intermediate node remains (a future bind at the
        // same prefix can repopulate it without rebuilding
        // the tree).
        let full = t.lookup(&[pressed('d'), pressed('d')]);
        assert!(matches!(full, LookupResult::Unbound), "got {full:?}");
        let prefix = t.lookup(&[pressed('d')]);
        assert!(matches!(prefix, LookupResult::Partial), "got {prefix:?}");
    }

    #[test]
    fn merge_over_overlays_other_bindings_on_conflict() {
        let mut base = KeymapTrie::new();
        let base_dd = fake_bound("base.dd");
        base.insert(&[lit('d'), lit('d')], Arc::clone(&base_dd));

        let mut over = KeymapTrie::new();
        let over_dd = fake_bound("over.dd");
        over.insert(&[lit('d'), lit('d')], Arc::clone(&over_dd));
        let over_yy = fake_bound("over.yy");
        over.insert(&[lit('y'), lit('y')], Arc::clone(&over_yy));

        base.merge_over(&over);

        // `dd` -> over wins.
        let r = base.lookup(&[pressed('d'), pressed('d')]);
        match r {
            LookupResult::Bound { command, .. } => {
                assert!(Arc::ptr_eq(&command, &over_dd));
            }
            other => panic!("expected Bound, got {other:?}"),
        }

        // `yy` -> only over had it; carried over.
        let r = base.lookup(&[pressed('y'), pressed('y')]);
        assert!(matches!(r, LookupResult::Bound { .. }));
    }

    #[test]
    fn merge_over_preserves_non_conflicting_paths() {
        let mut base = KeymapTrie::new();
        base.insert(&[lit('d'), lit('d')], fake_bound("base.dd"));

        let mut over = KeymapTrie::new();
        over.insert(&[lit('y'), lit('y')], fake_bound("over.yy"));

        base.merge_over(&over);

        // Both paths bind.
        assert!(matches!(
            base.lookup(&[pressed('d'), pressed('d')]),
            LookupResult::Bound { .. }
        ));
        assert!(matches!(
            base.lookup(&[pressed('y'), pressed('y')]),
            LookupResult::Bound { .. }
        ));
    }

    #[test]
    fn merge_over_combines_wildcard_subtrees() {
        let mut base = KeymapTrie::new();
        base.insert(
            &[lit('f'), ChordPattern::CharLiteral(CharArg::Text)],
            fake_bound("base.find"),
        );

        let mut over = KeymapTrie::new();
        // Override the wildcard binding with a layer-higher
        // one. Same wildcard slot, different bound.
        let over_find = fake_bound("over.find");
        over.insert(
            &[lit('f'), ChordPattern::CharLiteral(CharArg::Text)],
            Arc::clone(&over_find),
        );

        base.merge_over(&over);
        let r = base.lookup(&[pressed('f'), pressed('z')]);
        match r {
            LookupResult::Bound { command, captured } => {
                assert!(Arc::ptr_eq(&command, &over_find));
                assert_eq!(captured, vec!['z']);
            }
            other => panic!("expected Bound, got {other:?}"),
        }
    }

    #[test]
    fn char_arg_says_what_the_next_character_is_for() {
        let mut t = KeymapTrie::new();
        t.insert(
            &[lit('f'), ChordPattern::CharLiteral(CharArg::Text)],
            fake_bound("find"),
        );
        t.insert(
            &[lit('q'), ChordPattern::CharLiteral(CharArg::Name)],
            fake_bound("record"),
        );
        t.insert(&[lit('q'), lit(':')], fake_bound("history"));
        // Two in a row, each for something else: `ys'a"`.
        t.insert(
            &[
                lit('s'),
                ChordPattern::CharLiteral(CharArg::Name),
                ChordPattern::CharLiteral(CharArg::Text),
            ],
            fake_bound("surround"),
        );
        assert_eq!(t.char_arg(&[]), None);
        assert_eq!(t.char_arg(&[pressed('f')]), Some(CharArg::Text));
        assert_eq!(t.char_arg(&[pressed('q')]), Some(CharArg::Name));
        assert_eq!(t.char_arg(&[pressed('q'), pressed(':')]), None);
        assert_eq!(t.char_arg(&[pressed('s')]), Some(CharArg::Name));
        assert_eq!(
            t.char_arg(&[pressed('s'), pressed('a')]),
            Some(CharArg::Text)
        );
        assert_eq!(t.char_arg(&[pressed('f'), pressed('x')]), None);
        assert_eq!(t.char_arg(&[pressed('x')]), None);
    }

    /// Matching ignores the argument, so a rebind or an overlay with another
    /// one takes the same slot, and its argument replaces the old one.
    #[test]
    fn the_winning_binding_decides_the_char_arg() {
        let text = [lit('f'), ChordPattern::CharLiteral(CharArg::Text)];
        let name = [lit('f'), ChordPattern::CharLiteral(CharArg::Name)];
        assert_eq!(
            text.clone().map(|p| p.slot()),
            name.clone().map(|p| p.slot())
        );

        let mut base = KeymapTrie::new();
        base.insert(&name, fake_bound("old"));
        base.insert(&text, fake_bound("find"));
        assert_eq!(base.binding_count(), 1);
        assert_eq!(base.char_arg(&[pressed('f')]), Some(CharArg::Text));

        let mut over = KeymapTrie::new();
        over.insert(&name, fake_bound("over"));
        let mut merged = base.clone();
        merged.merge_over(&over);
        assert_eq!(merged.char_arg(&[pressed('f')]), Some(CharArg::Name));
        let mut paths = Vec::new();
        merged.walk_bindings(|path, _| paths.push(path.to_vec()));
        assert_eq!(paths, vec![name.to_vec()]);

        // Removed, whichever argument it is named with: nothing waits, and
        // the empty wildcard it leaves behind overrides nothing.
        assert!(over.remove(&text).is_some());
        assert_eq!(over.char_arg(&[pressed('f')]), None);
        base.merge_over(&over);
        assert_eq!(base.char_arg(&[pressed('f')]), Some(CharArg::Text));
    }

    #[test]
    fn binding_count_walks_every_terminal() {
        let mut t = KeymapTrie::new();
        t.insert(&[lit('j')], fake_bound("j"));
        t.insert(&[lit('k')], fake_bound("k"));
        t.insert(&[lit('g'), lit('d')], fake_bound("gd"));
        t.insert(&[lit('g'), lit('g')], fake_bound("gg"));
        t.insert(
            &[lit('f'), ChordPattern::CharLiteral(CharArg::Text)],
            fake_bound("find"),
        );
        assert_eq!(t.binding_count(), 5);
    }

    #[test]
    fn ctrl_modified_chord_routes_through_children_not_wildcard() {
        // `<C-w>j` -- the second-key trie node is reached via
        // an exact `<C-w>` child, not via a wildcard at root.
        let mut t = KeymapTrie::new();
        t.insert(&[ctrl_lit('w'), lit('j')], fake_bound("window_down"));

        let r = t.lookup(&[KeyChord::ctrl('w'), pressed('j')]);
        assert!(matches!(r, LookupResult::Bound { .. }));
    }

    #[test]
    fn empty_path_insert_is_noop() {
        let mut t = KeymapTrie::new();
        t.insert(&[], fake_bound("ignored"));
        assert_eq!(t.binding_count(), 0);
    }

    #[test]
    fn empty_input_on_populated_trie_returns_partial() {
        let mut t = KeymapTrie::new();
        t.insert(&[lit('j')], fake_bound("j"));
        let r = t.lookup(&[]);
        assert!(matches!(r, LookupResult::Partial), "got {r:?}");
    }

    /// `get` addresses REGISTRATIONS, not keystrokes. A `{char}` segment walks
    /// the wildcard slot only, so `[f, {char}]` and `[f, x]` give different
    /// answers, which is exactly the distinction `lookup`'s fallback erases.
    #[test]
    fn get_addresses_pattern_paths_exactly() {
        let mut t = KeymapTrie::new();
        let wild = [lit('f'), ChordPattern::CharLiteral(CharArg::Text)];
        let exact = [lit('f'), lit('x')];
        let bound = fake_bound("get");
        t.insert(&wild, Arc::clone(&bound));

        assert!(t.get(&wild).is_some_and(|b| Arc::ptr_eq(b, &bound)));
        assert!(
            t.get(&exact).is_none(),
            "the wildcard is not a fallback for get"
        );
        assert!(
            t.get(&[lit('f')]).is_none(),
            "a prefix is not a registration"
        );
    }

    #[test]
    fn empty_input_on_empty_trie_returns_unbound() {
        let t = KeymapTrie::new();
        let r = t.lookup(&[]);
        assert!(matches!(r, LookupResult::Unbound), "got {r:?}");
    }
}
