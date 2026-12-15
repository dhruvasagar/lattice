//! Tutor subsystem — session data, minor mode, headerline, and score persistence.

pub mod engine;
pub mod mode;
pub mod scores;
pub mod session;

pub use mode::{
    ACTION_CARD_NEXT, TUTOR_PROVIDER_TAG, TutorHeaderlineState, TutorMode, TutorViewState,
    register_tutor_actions, register_tutor_modes, render_tutor_headerline,
};
pub use scores::{TutorScores, default_scores_path};
pub use session::{
    Done, Flash, Outcome, PracticeBlock, TutorExercise, TutorSession, find_label, practice_block,
};
