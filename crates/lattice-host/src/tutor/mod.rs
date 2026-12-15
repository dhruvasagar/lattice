//! Tutor subsystem — session data, minor mode, headerline, and score persistence.

pub mod celebrate;
pub mod engine;
pub mod lessons;
pub mod mode;
pub mod scores;
pub mod session;

pub use celebrate::{Celebration, Fireworks, SkyTotals, TutorAnimations};
pub use lessons::{LESSONS, ShippedLesson, shipped_lesson};
pub use mode::{
    ACTION_CARD_NEXT, TUTOR_PROVIDER_TAG, TutorCard, TutorHeaderlineState, TutorMode,
    TutorViewState, register_tutor_actions, register_tutor_modes, render_tutor_headerline,
};
pub use scores::{TutorScores, default_scores_path};
pub use session::{
    CheckKey, Done, Flash, Outcome, PracticeBlock, Section, SectionMap, SectionNote, TextOnly,
    TutorExercise, TutorSession, World, find_label, practice_block, section_of, section_title,
};
