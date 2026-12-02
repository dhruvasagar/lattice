//! D-fix.5 (2026-06-26): diff-presentation options, owned by the diff
//! subsystem ([[feedback_mode_owns_its_surface]]) rather than host
//! core. Self-register via `linkme` like every other `options!` block;
//! the host's `init_from_linkme()` walks the global slice at boot, so
//! linking `lattice-diff` into the binary (it always is — `install`
//! runs in the Phase-B list) picks these up automatically.
//!
//! Both drive the universal `UnchangedFoldSource` (vimdiff
//! `foldmethod=diff` + `diffopt context:N`): in any diff session the
//! unchanged code between hunks is folded away so only the changes (±
//! `context` lines) show, on BOTH sides in lockstep.
//!
//! Bound to the `display` group (visual-presentation toggles, next to
//! line numbers / wrap / whitespace). User customizes via
//! `:set ui.diff.context=3` / `:set ui.diff.fold-unchanged` /
//! `:customize display`.

/// Validator for `ui.diff.context`: a non-negative line count. `0`
/// keeps zero context (only the changed lines show); the upper bound
/// guards against a fat-fingered value that would fold nothing
/// (`context >= file length` ⇒ the whole file is "kept").
fn validate_diff_context(n: &i64) -> Result<(), String> {
    if *n >= 0 && *n <= 1000 {
        Ok(())
    } else {
        Err(format!(
            "ui.diff.context must be in range [0, 1000], got {n}"
        ))
    }
}

lattice_config::options! {
    group = lattice_config::Display;

    /// Fold the unchanged regions of a diff so only the changes (±
    /// [`UiDiffContext`] lines) remain visible — vimdiff's
    /// `foldmethod=diff`, VS Code's "Collapse Unchanged Regions".
    ///
    /// `true` (default) — every diff session gets a closed
    /// `UnchangedFoldSource` on each side; `zR` / `zo` expand a region
    /// to read the surrounding context, `zM` re-collapses.
    ///
    /// `false` — diffs open fully expanded (the unchanged code stays
    /// visible). Hunk folds (`za` on a change) are unaffected — those
    /// are a separate, open-by-default source.
    #[name("ui.diff.fold-unchanged")]
    pub UiDiffFoldUnchanged: bool = true;

    /// Number of unchanged context lines to keep visible above and
    /// below each change when [`UiDiffFoldUnchanged`] folds a diff.
    /// Default `6` — vimdiff's `diffopt` `context:6`. Mirrors VS
    /// Code's `diffEditor.hideUnchangedRegions.contextLineCount`.
    ///
    /// `0` collapses right up to the change boundary; larger values
    /// leave more surrounding code visible. Unchanged gaps shorter than
    /// the per-fold floor (2 lines) are never folded regardless, so
    /// tiny inter-hunk gaps stay visible (VS Code's `minimumLineCount`).
    #[name("ui.diff.context")]
    #[validate(validate_diff_context)]
    pub UiDiffContext: i64 = 6;

    /// Tint whole rows by what the diff did to them — added rows on an
    /// add background, removed rows on a remove background — rather
    /// than colouring only the leading `+` / `-`.
    ///
    /// `true` (default) — what MG.21a made unconditional, and what
    /// every diff-showing surface has looked like since.
    ///
    /// `false` — foreground colouring only. For low-contrast themes
    /// where a full-row wash fights the syntax colours underneath, and
    /// for terminals whose background handling makes the tint muddy.
    ///
    /// Lives here rather than under `magit.*` because every diff-showing
    /// buffer shares it: a buffer whose text is a diff (magit's views,
    /// through `Editor::diff_signs_from_spans`) and a file highlighted by
    /// `diff-highlight-mode`, where `false` keeps the changed words and
    /// drops the row behind them. An option named for one consumer would
    /// understate what it turns off.
    #[name("ui.diff.line-backgrounds")]
    pub UiDiffLineBackgrounds: bool = true;

    /// Whether a file's text is coloured by its hunks: the changed rows
    /// and, within them, the changed words. The signs in the gutter do
    /// not depend on it.
    ///
    /// Set by `diff-highlight-mode` and by nothing else, so it is
    /// `customizable = false`, as `read-only` is. Turning a mode off only
    /// removes its contribution, so with the global value on,
    /// `:diff-highlight-mode` would say "disabled" and change nothing.
    ///
    /// Does not apply to a buffer whose text is itself a diff. There the
    /// colours are how the text reads, and `ui.diff.line-backgrounds`
    /// governs them.
    #[customizable(false)]
    #[name("ui.diff.highlight")]
    pub UiDiffHighlight: bool = false;
}
