//! Tutor high-score persistence.
//!
//! `TutorScores` is a thin wrapper around a per-lesson high-score map
//! written to `~/.config/lattice/tutor-scores.toml` — the config home on
//! Linux AND macOS (honouring `$XDG_CONFIG_HOME`), `%APPDATA%\lattice\`
//! on Windows. Everything lattice keeps lives under one root; scores used
//! to sit in `dirs::data_local_dir()`, outside it.
//!
//! The file is read when a lesson opens, so the headerline can show the
//! high score, and written when a lesson completes with a better one. The
//! editor can point it elsewhere (`Editor::tutor_scores_path`). With no path
//! set, the file under the config home is used only once the binary has
//! called [`enable_persistence`]: the test suites boot the same `Editor` and
//! must not write the user's scores, and an opt-in they cannot forget is
//! safer than an opt-out each one must remember.
//!
//! All I/O errors are logged at `debug!` and silently swallowed — the game
//! continues without persistence rather than surfacing a confusing error to
//! the user.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

// ---- Data model -------------------------------------------------------

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct TutorScores {
    /// Lesson number (from 1, as a string) → all-time high score. TOML
    /// table keys are strings; an integer-keyed map does not serialise.
    #[serde(default)]
    lessons: BTreeMap<String, u32>,
}

impl TutorScores {
    /// High score for `lesson`, or 0 if never completed.
    pub fn high_score(&self, lesson: u32) -> u32 {
        self.lessons.get(&lesson.to_string()).copied().unwrap_or(0)
    }

    /// Whether `lesson` has been finished, at any score.
    pub fn finished(&self, lesson: u32) -> bool {
        self.lessons.contains_key(&lesson.to_string())
    }

    /// The sum of every lesson's high score.
    pub fn total(&self) -> u32 {
        self.lessons.values().sum()
    }

    /// Note that `lesson` was finished with `score`, keeping the higher of it
    /// and the record. A lesson finished at 0, every exercise skipped, still
    /// counts as finished. Returns `true` when this changed anything, so the
    /// file needs writing.
    pub fn record(&mut self, lesson: u32, score: u32) -> bool {
        match self.lessons.entry(lesson.to_string()) {
            std::collections::btree_map::Entry::Vacant(e) => {
                e.insert(score);
                true
            }
            std::collections::btree_map::Entry::Occupied(mut e) if score > *e.get() => {
                e.insert(score);
                true
            }
            std::collections::btree_map::Entry::Occupied(_) => false,
        }
    }

    // ---- I/O -----------------------------------------------------------

    /// Load from `path`, returning a default (empty) instance on any I/O or
    /// parse error.
    pub fn load_or_default(path: &Path) -> Self {
        let Ok(bytes) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        match toml::from_str::<Self>(&bytes) {
            Ok(s) => s,
            Err(e) => {
                tracing::debug!(
                    target: "lattice_host::tutor_scores",
                    path = %path.display(),
                    error = %e,
                    "tutor-scores: parse error, starting fresh"
                );
                Self::default()
            }
        }
    }

    /// Persist to `path`. Logs and swallows any I/O errors.
    pub fn save(&self, path: &Path) {
        if let Some(parent) = path.parent()
            && let Err(e) = std::fs::create_dir_all(parent)
        {
            tracing::debug!(
                target: "lattice_host::tutor_scores",
                path = %parent.display(),
                error = %e,
                "tutor-scores: could not create data dir"
            );
            return;
        }
        match toml::to_string_pretty(self) {
            Ok(text) => {
                if let Err(e) = std::fs::write(path, text) {
                    tracing::debug!(
                        target: "lattice_host::tutor_scores",
                        path = %path.display(),
                        error = %e,
                        "tutor-scores: write failed"
                    );
                }
            }
            Err(e) => {
                tracing::debug!(
                    target: "lattice_host::tutor_scores",
                    error = %e,
                    "tutor-scores: serialization failed"
                );
            }
        }
    }
}

/// Let the tutor keep its scores and progress under the config home. Called
/// once by the `lattice` binary; until then an editor with no
/// `Editor::tutor_scores_path` keeps nothing.
pub fn enable_persistence() {
    PERSIST.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether [`enable_persistence`] has been called.
pub fn persistence_enabled() -> bool {
    PERSIST.load(std::sync::atomic::Ordering::Relaxed)
}

static PERSIST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The scores file under the config home, moving it there from the old
/// location the first time. `None` when there is no config home.
pub fn default_scores_path() -> Option<PathBuf> {
    let path = lattice_config::config_home().map(|d| d.join("lattice").join(SCORES_FILE))?;
    if !path.exists()
        && let Some(legacy) = dirs::data_local_dir().map(|d| d.join("lattice").join(SCORES_FILE))
        && legacy.exists()
    {
        // Carry the scores from the pre-2026-09-22 location, once. A failure
        // here is not worth a message: the game plays without persistence,
        // and the next save writes the new path anyway.
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::rename(&legacy, &path) {
            Ok(()) => tracing::debug!(
                target: "lattice_host::tutor_scores",
                to = %path.display(),
                "tutor-scores: moved under the config home"
            ),
            Err(e) => tracing::debug!(
                target: "lattice_host::tutor_scores",
                error = %e,
                "tutor-scores: could not move the old file"
            ),
        }
    }
    Some(path)
}

const SCORES_FILE: &str = "tutor-scores.toml";

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn scores_round_trip_through_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("tutor-scores.toml");
        let mut scores = TutorScores::default();
        assert!(scores.record(2, 300));
        assert!(!scores.record(2, 200), "a lower score is not a record");
        assert!(scores.record(10, 50));
        scores.save(&path);
        let back = TutorScores::load_or_default(&path);
        assert_eq!(back.high_score(2), 300);
        assert_eq!(back.high_score(10), 50);
        assert_eq!(back.high_score(3), 0);
    }

    #[test]
    fn a_lesson_finished_at_nothing_is_still_finished() {
        let mut scores = TutorScores::default();
        assert!(!scores.finished(4));
        assert!(scores.record(4, 0), "the first finish is written");
        assert!(scores.finished(4));
        assert!(!scores.record(4, 0), "and the same again is not");
        assert!(scores.record(4, 120));
        assert!(scores.record(5, 30));
        assert_eq!(scores.total(), 150);
    }

    #[test]
    fn a_missing_or_broken_file_starts_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tutor-scores.toml");
        assert_eq!(TutorScores::load_or_default(&path).high_score(1), 0);
        std::fs::write(&path, "not = [toml").unwrap();
        assert_eq!(TutorScores::load_or_default(&path).high_score(1), 0);
    }
}
