//! Where the tutor was left: the lesson, the exercise, the section on screen,
//! how each exercise so far ended, and the lesson's text as it stood. Bare
//! `:tutor` reads it to carry on from there; `:tutor N` starts lesson N
//! afresh and overwrites it.
//!
//! Kept in `tutor-progress.toml`, beside the high scores. The record is
//! rewritten whenever one of those things changes (an exercise ends, a
//! section is turned), never on a key that changes none of them, so the
//! write is one small file per exercise, not one per key. It is written to a
//! temporary file and renamed into place, so a crash mid-write leaves the old
//! record rather than half of a new one.
//!
//! The text is only good for the lesson it was played on. `shipped` is a
//! fingerprint of the lesson as this build ships it; when a release changes
//! the lesson, the saved text no longer matches its exercises' labels and
//! blocks, so it is dropped and the lesson resumes, at the same exercise, on
//! its fresh text.
//!
//! As with the scores, every I/O failure is logged at `debug!` and the tutor
//! plays on without it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::tutor::Outcome;

/// The tutor as it was left.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TutorProgress {
    /// The lesson, from 1.
    pub lesson: u32,
    /// The current exercise's id; `None` once the lesson is finished, which
    /// resumes at the next lesson.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exercise: Option<String>,
    /// The section on screen, from 0.
    #[serde(default)]
    pub section: usize,
    /// How each exercise that has ended ended, by id.
    #[serde(default)]
    pub results: BTreeMap<String, Outcome>,
    /// [`fingerprint`] of the lesson as shipped when `text` was saved.
    #[serde(default)]
    pub shipped: String,
    /// The lesson's text, with the player's edits.
    #[serde(default)]
    pub text: String,
}

impl TutorProgress {
    /// The record at `path`, or `None` when there is none or it does not
    /// parse.
    pub fn load(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        toml::from_str(&text)
            .map_err(|e| {
                tracing::debug!(
                    target: "lattice_host::tutor_progress",
                    path = %path.display(),
                    error = %e,
                    "tutor-progress: parse error, starting from lesson 1"
                );
            })
            .ok()
    }

    /// Write the record to `path`, through a temporary file renamed into
    /// place.
    pub fn save(&self, path: &Path) {
        let text = match toml::to_string_pretty(self) {
            Ok(text) => text,
            Err(e) => {
                tracing::debug!(
                    target: "lattice_host::tutor_progress",
                    error = %e,
                    "tutor-progress: serialization failed"
                );
                return;
            }
        };
        let tmp = path.with_extension("toml.tmp");
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&tmp, text))
            .and_then(|()| std::fs::rename(&tmp, path));
        if let Err(e) = written {
            tracing::debug!(
                target: "lattice_host::tutor_progress",
                path = %path.display(),
                error = %e,
                "tutor-progress: write failed"
            );
        }
    }

    /// Forget the record: the tutor is finished, and `:tutor` starts over.
    pub fn clear(path: &Path) {
        if let Err(e) = std::fs::remove_file(path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::debug!(
                target: "lattice_host::tutor_progress",
                path = %path.display(),
                error = %e,
                "tutor-progress: could not remove the record"
            );
        }
    }
}

/// The progress file beside the scores file at `scores`.
pub fn progress_path(scores: &Path) -> PathBuf {
    scores.with_file_name(PROGRESS_FILE)
}

/// A fingerprint of a lesson's shipped text: FNV-1a, 64-bit, in hex. Stable
/// across builds and platforms, which `std`'s hasher does not promise.
pub fn fingerprint(text: &str) -> String {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    format!("{hash:016x}")
}

const PROGRESS_FILE: &str = "tutor-progress.toml";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_survives_a_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join(PROGRESS_FILE);
        let record = TutorProgress {
            lesson: 3,
            exercise: Some("3.4".into()),
            section: 2,
            results: BTreeMap::from([
                ("3.1".into(), Outcome::Done { moves: 4, par: 3 }),
                ("3.2".into(), Outcome::DoneEarly),
                ("3.3".into(), Outcome::Skipped),
            ]),
            shipped: fingerprint("lesson"),
            text: "line \"one\"\n'''two'''\n\ttabbed\n".into(),
        };
        record.save(&path);
        assert_eq!(TutorProgress::load(&path), Some(record));
        assert!(
            !path.with_extension("toml.tmp").exists(),
            "the temporary file is renamed away"
        );
    }

    #[test]
    fn a_finished_lesson_has_no_exercise() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(PROGRESS_FILE);
        TutorProgress {
            lesson: 2,
            ..TutorProgress::default()
        }
        .save(&path);
        let back = TutorProgress::load(&path).unwrap();
        assert_eq!((back.lesson, back.exercise), (2, None));
    }

    #[test]
    fn no_record_and_a_bad_record_are_both_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(PROGRESS_FILE);
        assert_eq!(TutorProgress::load(&path), None);
        std::fs::write(&path, "lesson = \"three\"").unwrap();
        assert_eq!(TutorProgress::load(&path), None);
        TutorProgress::clear(&path);
        assert!(!path.exists());
        TutorProgress::clear(&path);
    }

    #[test]
    fn the_fingerprint_is_fixed_and_tells_texts_apart() {
        assert_eq!(fingerprint(""), "cbf29ce484222325");
        assert_eq!(fingerprint("a"), "af63dc4c8601ec8c");
        assert_ne!(fingerprint("lesson 1"), fingerprint("lesson 2"));
    }

    #[test]
    fn the_record_sits_beside_the_scores() {
        let scores = Path::new("/home/u/.config/lattice/tutor-scores.toml");
        assert_eq!(
            progress_path(scores),
            Path::new("/home/u/.config/lattice/tutor-progress.toml")
        );
    }
}
