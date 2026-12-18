//! `ActiveModes`: the major + ordered minors set per buffer.
//!
//! M.3 lands `ActiveModes` as a field on `Document`; M.1 keeps
//! it as a standalone type that tests can construct directly.
//! The registry's activation / deactivation methods take
//! `&mut ActiveModes` as a parameter so they can mutate the set
//! without owning per-buffer state -- letting `lattice-mode` be
//! buffer-storage-agnostic for the foundation slice.
//!
//! Minor mode order matters (it's the activation order; later
//! activations override earlier ones at the option-resolution
//! layer per `mode-architecture.md` §6.2). The registry keeps
//! this ordering stable: activate appends to the end,
//! deactivate removes by id without disturbing relative order
//! of the survivors.

use smallvec::SmallVec;

use crate::mode::{KeymapRank, ModeId};

/// The set of modes active on a buffer. Exactly one major (or
/// none, prior to first major activation), plus any number of
/// minors in activation order.
///
/// Ordering invariant: minors are stored in the order they were
/// activated; when an active mode is deactivated, the survivors
/// retain their relative positions (no reshuffling). This is
/// what M.2's option-resolution layer relies on for "later
/// activation wins" tie-breaking.
///
/// `SmallVec` keeps the typical case (0-4 minors) inline. A
/// buffer with more active minors spills to the heap; that's
/// fine -- the hot path is option resolution against the cached
/// `ResolvedOptions`, not iteration of `ActiveModes`.
#[derive(Debug, Default, Clone)]
pub struct ActiveModes {
    major: Option<ModeId>,
    minors: SmallVec<[ModeId; 4]>,
    /// The active minors whose keymap ranks below the major
    /// ([`KeymapRank::BelowMajor`]). A subset of `minors`; only
    /// [`Self::keymap_gated_ids`] reads it.
    below_major: SmallVec<[ModeId; 2]>,
    /// The active minors whose keymap ranks below the other minors
    /// ([`KeymapRank::BelowMinors`]). A subset of `minors`; only
    /// [`Self::keymap_gated_ids`] reads it.
    below_minors: SmallVec<[ModeId; 1]>,
    /// Who switched each implied minor on: `(minor, by)`, where `by` is
    /// the mode whose activation pulled `minor` in (its `implies()`, or a
    /// shared minor its declarations imply). A minor with no entry was
    /// switched on by name — by the user, a policy, or the host — and is
    /// nobody's to take down. Only [`ModeRegistry`](crate::ModeRegistry)'s
    /// deactivation paths read it: a mode going away takes the minors it
    /// pulled in with it, and leaves the rest alone.
    implied_by: SmallVec<[(ModeId, ModeId); 4]>,
}

impl ActiveModes {
    /// Construct an empty set (no major, no minors).
    pub fn new() -> Self {
        Self::default()
    }

    /// The active major, if any. `None` until the first major
    /// activation runs (e.g. a freshly-opened scratch buffer
    /// before mode resolution).
    pub fn major(&self) -> Option<ModeId> {
        self.major
    }

    /// All active minors, in activation order.
    pub fn minors(&self) -> &[ModeId] {
        &self.minors
    }

    /// The mode ids the keymap lookup must gate on, lowest priority
    /// first: the minors that rank below the major
    /// ([`KeymapRank::BelowMajor`]), then the active major, then the minors
    /// that rank below the rest ([`KeymapRank::BelowMinors`]), then the
    /// other minors, each group in activation order (each overlaying the
    /// previous). Pass this to
    /// `KeymapHandle::lookup_with_context` so a `MajorMode` layer
    /// fires only in buffers where that major is active — a bare
    /// `minors()` slice would leave major-mode chords ungated
    /// (they'd fire everywhere).
    pub fn keymap_gated_ids(&self) -> Vec<ModeId> {
        let mut ids = Vec::with_capacity(self.minors.len() + 1);
        let below = |m: &&ModeId| self.below_major.contains(m);
        ids.extend(self.minors.iter().filter(below).copied());
        ids.extend(self.major);
        let offers = |m: &&ModeId| self.below_minors.contains(m);
        ids.extend(self.minors.iter().filter(offers).copied());
        ids.extend(
            self.minors
                .iter()
                .filter(|m| !below(m) && !offers(m))
                .copied(),
        );
        ids
    }

    /// True iff this minor is currently active.
    pub fn has_minor(&self, mode: ModeId) -> bool {
        self.minors.contains(&mode)
    }

    /// True iff `mode` is the active major.
    pub fn is_active_major(&self, mode: ModeId) -> bool {
        self.major == Some(mode)
    }

    /// True iff `mode` is active in any role (major or minor).
    pub fn is_active(&self, mode: ModeId) -> bool {
        self.is_active_major(mode) || self.has_minor(mode)
    }

    // -------- Mutation API: registry-only --------
    //
    // These methods are pub(crate) so only the `registry` module
    // can drive transitions. External callers go through
    // `ModeRegistry::activate_*` / `deactivate_*` which validate
    // capabilities + conflicts before calling these.

    /// Set the major mode. Registry calls this AFTER any
    /// previous major's `on_deactivate` ran and AFTER the new
    /// major's `on_activate` ran successfully.
    pub(crate) fn set_major(&mut self, mode: Option<ModeId>) {
        self.major = mode;
    }

    /// Append a minor in activation order, at the default keymap rank.
    /// The registry calls [`Self::push_minor_ranked`] instead, AFTER the
    /// minor's `on_activate` ran successfully; this form is the tests'.
    ///
    /// **Move-to-end on re-activation** (K.1.a, 2026-05-30):
    /// if the minor was already active, it's moved to the end
    /// of the list rather than left in place. This makes
    /// re-activation re-assert the mode as most-recent, which
    /// is the source of truth for both option-resolution
    /// tie-breaking (per `mode-architecture.md` §6.2) and the
    /// per-buffer keymap layer ordering (K.1.c). Matches
    /// emacs's `minor-mode-map-alist` re-promotion semantics.
    #[cfg(test)]
    pub(crate) fn push_minor(&mut self, mode: ModeId) {
        self.push_minor_ranked(mode, KeymapRank::AboveMajor);
    }

    /// [`Self::push_minor`] for a minor whose keymap ranks `rank`
    /// against the major. The registry calls this with the mode's own
    /// [`Mode::keymap_rank`](crate::Mode::keymap_rank).
    pub(crate) fn push_minor_ranked(&mut self, mode: ModeId, rank: KeymapRank) {
        if let Some(idx) = self.minors.iter().position(|&m| m == mode) {
            self.minors.remove(idx);
        }
        self.minors.push(mode);
        self.below_major.retain(|m| *m != mode);
        self.below_minors.retain(|m| *m != mode);
        match rank {
            KeymapRank::AboveMajor => {}
            KeymapRank::BelowMinors => self.below_minors.push(mode),
            KeymapRank::BelowMajor => self.below_major.push(mode),
        }
    }

    /// Remove a minor by id. Registry calls this AFTER the
    /// minor's `on_deactivate` ran. Returns true iff the minor
    /// was actually active (no-op if not).
    pub(crate) fn remove_minor(&mut self, mode: ModeId) -> bool {
        self.below_major.retain(|m| *m != mode);
        self.below_minors.retain(|m| *m != mode);
        self.claim(mode);
        if let Some(idx) = self.minors.iter().position(|&m| m == mode) {
            self.minors.remove(idx);
            true
        } else {
            false
        }
    }

    /// The mode that switched `minor` on through its implications, if one
    /// did. `None` for a minor activated by name, which a mode going away
    /// leaves active.
    pub fn implied_by(&self, minor: ModeId) -> Option<ModeId> {
        self.implied_by
            .iter()
            .find(|(m, _)| *m == minor)
            .map(|(_, by)| *by)
    }

    /// The active minors `by` switched on, in activation order.
    pub fn implied_minors_of(&self, by: ModeId) -> Vec<ModeId> {
        self.minors
            .iter()
            .copied()
            .filter(|m| self.implied_by(*m) == Some(by))
            .collect()
    }

    /// Record that `by` switched `minor` on, replacing any earlier record.
    pub(crate) fn set_implied_by(&mut self, minor: ModeId, by: ModeId) {
        self.implied_by.retain(|(m, _)| *m != minor);
        self.implied_by.push((minor, by));
    }

    /// Forget who switched `minor` on: it was asked for by name, so it
    /// stays when the mode that pulled it in goes.
    pub(crate) fn claim(&mut self, minor: ModeId) {
        self.implied_by.retain(|(m, _)| *m != minor);
    }

    /// The major (if any) and every minor, major first.
    pub fn ids(&self) -> impl Iterator<Item = ModeId> + '_ {
        self.major.into_iter().chain(self.minors.iter().copied())
    }
}

/// OB.3c: which modes are active on a buffer, asked from off the editor's
/// thread.
///
/// The per-buffer mode sets live on the editor, behind `&mut`, and a plugin
/// call runs elsewhere. The host implements this over its published render
/// state, so an answer is the set as of the last publish — a frame stale at
/// worst, which is fine for its one use: deciding whether a plugin may read a
/// buffer one of its own modes is running in (`host-services.buffer-text`).
pub trait ActiveModesQuery: Send + Sync + std::fmt::Debug {
    /// The ids of the modes active on `buffer` — major first, as
    /// [`ActiveModes::ids`] — empty for a buffer with none recorded (closed,
    /// or never activated). Ids rather than an [`ActiveModes`], whose
    /// mutators are this crate's: a caller asks, it never builds one.
    fn active_on(&self, buffer: lattice_core::BufferId) -> Vec<ModeId>;
}

/// The shared form [`ActiveModesQuery`] is registered and looked up under.
pub type ActiveModesQueryHandle = std::sync::Arc<dyn ActiveModesQuery>;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn defaults_are_empty() {
        let a = ActiveModes::new();
        assert_eq!(a.major(), None);
        assert!(a.minors().is_empty());
    }

    #[test]
    fn set_major_round_trips() {
        let mut a = ActiveModes::new();
        let m = ModeId::new("rust-mode");
        a.set_major(Some(m));
        assert_eq!(a.major(), Some(m));
        assert!(a.is_active_major(m));
        assert!(a.is_active(m));
    }

    #[test]
    fn minors_preserve_activation_order() {
        let mut a = ActiveModes::new();
        let one = ModeId::new("lsp-mode");
        let two = ModeId::new("lsp-completion-mode");
        let three = ModeId::new("lsp-diagnostics-mode");
        a.push_minor(one);
        a.push_minor(two);
        a.push_minor(three);
        assert_eq!(a.minors(), &[one, two, three]);
    }

    /// A below-major minor's layer sits under the major's in the keymap
    /// order, so a major that binds the same key wins; the other minors
    /// stay above the major. Option resolution's order (`minors()`) is
    /// untouched.
    #[test]
    fn a_below_major_minor_is_gated_under_the_major() {
        let mut a = ActiveModes::new();
        let major = ModeId::new("org-mode");
        let defaults = ModeId::new("jump-list-mode");
        let adds = ModeId::new("snippet-mode");
        a.set_major(Some(major));
        a.push_minor(adds);
        a.push_minor_ranked(defaults, KeymapRank::BelowMajor);
        assert_eq!(a.keymap_gated_ids(), vec![defaults, major, adds]);
        assert_eq!(a.minors(), &[adds, defaults]);

        assert!(a.remove_minor(defaults));
        assert_eq!(a.keymap_gated_ids(), vec![major, adds]);
        // Re-activated at the default rank, it is an ordinary minor again.
        a.push_minor(defaults);
        assert_eq!(a.keymap_gated_ids(), vec![major, adds, defaults]);
    }

    /// A below-minors minor yields a shared key to every ordinary minor,
    /// though it was activated after it, and takes it from the major.
    #[test]
    fn a_below_minors_minor_is_gated_under_the_other_minors() {
        let mut a = ActiveModes::new();
        let major = ModeId::new("org-mode");
        let offer = ModeId::new("inline-suggestion-mode");
        let busy = ModeId::new("active-snippet-mode");
        a.set_major(Some(major));
        a.push_minor(busy);
        a.push_minor_ranked(offer, KeymapRank::BelowMinors);
        assert_eq!(a.keymap_gated_ids(), vec![major, offer, busy]);

        assert!(a.remove_minor(offer));
        assert_eq!(a.keymap_gated_ids(), vec![major, busy]);
    }

    #[test]
    fn push_minor_is_idempotent() {
        let mut a = ActiveModes::new();
        let m = ModeId::new("git-blame-mode");
        a.push_minor(m);
        a.push_minor(m);
        assert_eq!(a.minors(), &[m]);
    }

    /// K.1.a (2026-05-30): re-activating a minor that's
    /// already active moves it to the end (most-recent),
    /// matching emacs's `minor-mode-map-alist` re-promotion.
    /// This is what makes "later activation wins" semantics
    /// hold under re-activation, not just first-activation.
    #[test]
    fn push_minor_moves_to_end_on_reactivation() {
        let mut a = ActiveModes::new();
        let one = ModeId::new("a-mode");
        let two = ModeId::new("b-mode");
        let three = ModeId::new("c-mode");
        a.push_minor(one);
        a.push_minor(two);
        a.push_minor(three);
        // Re-activate `one` — should move from index 0 to
        // the end without otherwise disturbing the order.
        a.push_minor(one);
        assert_eq!(a.minors(), &[two, three, one]);
    }

    #[test]
    fn remove_minor_preserves_relative_order() {
        let mut a = ActiveModes::new();
        let one = ModeId::new("a-mode");
        let two = ModeId::new("b-mode");
        let three = ModeId::new("c-mode");
        a.push_minor(one);
        a.push_minor(two);
        a.push_minor(three);
        assert!(a.remove_minor(two));
        assert_eq!(a.minors(), &[one, three]);
    }

    #[test]
    fn ids_lists_the_major_first_then_each_minor() {
        let mut a = ActiveModes::new();
        assert_eq!(a.ids().count(), 0);
        a.set_major(Some(ModeId::new("ids-major-mode")));
        a.push_minor(ModeId::new("ids-minor-mode"));
        let ids: Vec<String> = a.ids().map(|m| m.as_str().to_string()).collect();
        assert_eq!(ids, ["ids-major-mode", "ids-minor-mode"]);
    }

    #[test]
    fn remove_minor_returns_false_for_inactive() {
        let mut a = ActiveModes::new();
        assert!(!a.remove_minor(ModeId::new("never-activated-mode")));
    }
}
