//! `tutor-mode`: the minor mode on a tutor lesson, and its headerline.
//!
//! The mode owns the lesson's keys, on the lesson buffer and its section
//! view. `<C-j>` / `<C-k>` move between sections, `<C-s>` skips, and `<CR>`
//! opens the next lesson from the lesson card, declining everywhere else so it
//! keeps its vim meaning. The headerline is drawn from the
//! [`TutorSession`](super::TutorSession) by [`TutorViewState`].

use std::sync::{Arc, OnceLock};

use lattice_cells::{Cell, HeaderlineRow, SimpleHeaderlineHandle};
use lattice_grammar::{AppEffect, Effect};
use lattice_mode::registry::ModeRegistry;
use lattice_mode::{
    ActionContext, ActionHandlerContribution, Keymap, KeymapEntry, LifecycleFuture, Mode,
    ModeContext, ModeId, ModeKind, keymap_entry,
};

use super::{Outcome, TutorSession};

/// `<CR>` in a lesson: the next lesson from the lesson card, declined
/// everywhere else.
pub const ACTION_CARD_NEXT: &str = "action:tutor-card-next";

/// Whether the lesson card is showing, kept on the section view. The view is
/// where `<CR>` is pressed, and the session lives on the lesson buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TutorCard(pub bool);

impl lattice_mode::BufferLocal for TutorCard {
    const NAME: &'static str = "tutor-mode.card";
    const DOC: &'static str = "Whether the tutor's lesson card is showing in this section view.";
    const OWNER_MODE: &'static str = "tutor-mode";

    fn describe(&self) -> String {
        if self.0 { "lesson card" } else { "playing" }.to_owned()
    }
}

// ──────────────────────────────────────────────────────────────
// TutorMode — the minor mode
// ──────────────────────────────────────────────────────────────

/// `tutor-mode` minor mode, activated on the lesson buffer by `do_tutor`.
pub struct TutorMode;

impl TutorMode {
    pub fn mode_id() -> ModeId {
        ModeId::new("tutor-mode")
    }
}

impl Mode for TutorMode {
    type Guard = ();

    fn id(&self) -> ModeId {
        Self::mode_id()
    }

    fn kind(&self) -> ModeKind {
        ModeKind::Minor
    }

    fn keymap(&self) -> Keymap {
        Keymap::from_entries(keymap_entries())
    }

    fn action_handlers(&self) -> Vec<ActionHandlerContribution> {
        vec![ActionHandlerContribution {
            action_name: ACTION_CARD_NEXT,
            handler: Arc::new(|ctx: &ActionContext<'_>| {
                let locals = ctx.buffer_locals;
                let on_card = locals
                    .and_then(|l| l.get::<TutorSession>())
                    .is_some_and(TutorSession::is_complete)
                    || locals
                        .and_then(|l| l.get::<TutorCard>())
                        .is_some_and(|c| c.0);
                Some(if on_card {
                    Effect::AppAction(AppEffect::TutorAdvance)
                } else {
                    Effect::Declined
                })
            }),
        }]
    }

    fn on_activate(&self, _ctx: ModeContext) -> LifecycleFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

fn keymap_entries() -> &'static [KeymapEntry] {
    static ENTRIES: OnceLock<Vec<KeymapEntry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        vec![
            keymap_entry! {
                mode: Normal, chord: "<C-s>",
                doc: "Skip the tutor exercise (no score)",
                cmd: "ex:tutor-next"
            },
            keymap_entry! {
                mode: Normal, chord: "<C-j>",
                doc: "Next tutor section, once this one is finished",
                cmd: "ex:tutor-next-section"
            },
            keymap_entry! {
                mode: Normal, chord: "<C-k>",
                doc: "Previous tutor section",
                cmd: "ex:tutor-prev-section"
            },
            keymap_entry! {
                mode: Normal, chord: "<CR>",
                doc: "On the lesson card, open the next lesson; otherwise the usual motion",
                cmd: Some(ACTION_CARD_NEXT)
            },
        ]
    })
}

/// Register `tutor-mode` against `registry`.
pub fn register_tutor_modes(registry: &mut ModeRegistry) {
    registry
        .register(TutorMode)
        .expect("tutor-mode must register without conflict");
}

/// Register the actions tutor-mode's keymap names, so its chords resolve at
/// boot. The mode's handler runs in their place.
pub fn register_tutor_actions(registry: &mut lattice_grammar::CommandRegistry) {
    registry.register_action(
        ACTION_CARD_NEXT,
        "tutor: on the lesson card, open the next lesson (mode-owned).",
        lattice_grammar::registry::ActionSpec {
            apply: Arc::new(|_| Ok(Effect::Declined)),
            args_schema: vec![],
        },
    );
}

// ──────────────────────────────────────────────────────────────
// TutorViewState — what the headerline shows
// ──────────────────────────────────────────────────────────────

/// Display state for the tutor headerline.
#[derive(Debug, Default)]
pub struct TutorViewState {
    /// Colored spans: `(text, 0xRRGGBB fg)`. Empty → provider emits nothing.
    pub spans: Vec<(String, u32)>,
    /// Row background color (`0xRRGGBB`); `0` = transparent.
    pub row_bg: u32,
    /// The frame a finished lesson's banner is twinkling on, while it is.
    pub sparkle: Option<u32>,
}

impl TutorViewState {
    /// Recompute the spans from `session`.
    pub fn update_for_display(&mut self, session: &TutorSession) {
        self.spans = tutor_headerline_spans(session);
        self.row_bg = pal::BG;
        if !session.is_complete() {
            self.sparkle = None;
        }
    }

    /// The headerline as plain text, for tests and `:describe-buffer`.
    pub fn text(&self) -> String {
        self.spans.iter().map(|(t, _)| t.as_str()).collect()
    }
}

// ──────────────────────────────────────────────────────────────
// TutorHeaderlineProvider — virtual row above line 0
// ──────────────────────────────────────────────────────────────

pub const TUTOR_PROVIDER_TAG: u64 = 0x7475_746F_725F_6865; // "tutor_he"

// ──────────────────────────────────────────────────────────────
// TutorHeaderlineState — BufferLocal handle to the shared view state
// ──────────────────────────────────────────────────────────────

/// Buffer-local handle for updating the tutor headerline. Wraps a
/// [`SimpleHeaderlineHandle<TutorViewState>`] so dispatch can push
/// session state without holding a reference to the provider itself.
#[derive(Clone)]
pub struct TutorHeaderlineState(pub SimpleHeaderlineHandle<TutorViewState>);

impl lattice_mode::BufferLocal for TutorHeaderlineState {
    const NAME: &'static str = "tutor-mode.headerline";
    const DOC: &'static str = "SimpleHeaderlineHandle for the tutor buffer's sticky HUD row.";
    const OWNER_MODE: &'static str = "tutor-mode";

    fn describe(&self) -> String {
        format!("version={}", self.0.version())
    }
}

// ──────────────────────────────────────────────────────────────
// Headerline text helper
// ──────────────────────────────────────────────────────────────

// ──────────────────────────────────────────────────────────────
// Retro HUD palette — all values are 0xRRGGBB
// ──────────────────────────────────────────────────────────────

mod pal {
    pub const BG: u32 = 0x0a0a1a;
    pub const SEP: u32 = 0x333355;
    pub const LV_LABEL: u32 = 0x00ccaa;
    pub const LV_NUM: u32 = 0xe0e0e0;
    pub const SCORE_LABEL: u32 = 0xffd700;
    pub const SCORE_VAL: u32 = 0xffffff;
    pub const HI_LABEL: u32 = 0xff8c00;
    pub const HI_VAL: u32 = 0xffd700;
    pub const DESC: u32 = 0x88ccff;
    pub const CLEAR: u32 = 0x00ff88;
    pub const SKIP: u32 = 0xaaaaaa;
    pub const WARN: u32 = 0xff4444;
    pub const WIN: u32 = 0xff00ff;
    pub const KEY_HINT: u32 = 0x666699;
    pub const HINT: u32 = 0xffcc66;
    pub const STAR: u32 = 0xffd700;
}

/// Build the headerline spans for `session`.
///
/// From left to right: the result of the exercise that just ended, until the
/// next move; lesson·exercise/total, the title and its par; then stars, score
/// and high score, which the hint replaces once it is due. On the lesson card,
/// the lesson's totals and the key that opens the next one.
fn tutor_headerline_spans(session: &TutorSession) -> Vec<(String, u32)> {
    let mut s: Vec<(String, u32)> = Vec::new();
    let sep = || (" │ ".to_owned(), pal::SEP);
    let total = session.exercises.len();

    if let Some(flash) = session.flash {
        s.push(flash_span(flash.outcome));
        s.push(sep());
    }

    if session.is_complete() {
        if session.is_all_complete() {
            s.push((" *** ALL LESSONS CLEAR *** ".to_owned(), pal::WIN));
        } else {
            s.push((
                format!(" *** LESSON {} CLEAR *** ", session.lesson),
                pal::CLEAR,
            ));
        }
        s.push(sep());
        push_stars(&mut s, session);
        s.push((
            format!("  {}/{total} done", session.done_count()),
            pal::LV_NUM,
        ));
        push_score(&mut s, session);
        if session.new_record() {
            s.push(("  NEW RECORD!".to_owned(), pal::WIN));
        }
        s.push(sep());
        if session.is_all_complete() {
            s.push(("that was the last lesson ".to_owned(), pal::KEY_HINT));
        } else {
            s.push(("<CR> next lesson ".to_owned(), pal::KEY_HINT));
        }
        return s;
    }

    // A section with nothing left to do: its name and the key that goes on.
    if let Some(note) = &session.section_note
        && note.left == 0
    {
        s.push((format!(" TUTOR {}", session.lesson), pal::LV_LABEL));
        let title = if note.title.is_empty() {
            "introduction"
        } else {
            note.title.as_str()
        };
        s.push(("  ".to_owned(), pal::SEP));
        s.push((title.to_owned(), pal::DESC));
        s.push(sep());
        s.push(("<C-j> next section".to_owned(), pal::KEY_HINT));
        s.push(sep());
        push_stars(&mut s, session);
        s.push(("  ".to_owned(), pal::SEP));
        push_score(&mut s, session);
        s.push((" ".to_owned(), pal::SEP));
        return s;
    }

    s.push((" TUTOR ".to_owned(), pal::LV_LABEL));
    s.push((
        format!("{}·{}/{total}", session.lesson, session.current + 1),
        pal::LV_NUM,
    ));
    let Some(ex) = session.current_exercise() else {
        return s;
    };
    s.push(("  ".to_owned(), pal::SEP));
    s.push((ex.title.clone(), pal::DESC));
    if ex.is_manual() {
        s.push(("  (<C-s> when done)".to_owned(), pal::KEY_HINT));
    } else if ex.par > 0 {
        s.push((format!("  par {}", ex.par), pal::KEY_HINT));
    }
    s.push(sep());
    if session.label_missing {
        s.push((
            format!("exercise text is gone: :tutor {} restarts ", session.lesson),
            pal::WARN,
        ));
    } else if session.hint_shown {
        s.push((format!("Hint: {} ", ex.hint), pal::HINT));
    } else {
        push_stars(&mut s, session);
        s.push(("  ".to_owned(), pal::SEP));
        push_score(&mut s, session);
        s.push((" ".to_owned(), pal::SEP));
    }
    s
}

/// The result of the exercise that just ended.
fn flash_span(outcome: Outcome) -> (String, u32) {
    match outcome {
        Outcome::Done { moves, par: 0 } => (
            format!(" ✓ {} {moves} moves", star_bar(outcome.stars())),
            pal::CLEAR,
        ),
        Outcome::Done { moves, par } => {
            let under = if outcome.under_par() {
                "  under par!"
            } else {
                ""
            };
            (
                format!(" ✓ {} {moves}/{par}{under}", star_bar(outcome.stars())),
                pal::CLEAR,
            )
        }
        Outcome::DoneEarly => (
            format!(" ✓ {} done early", star_bar(outcome.stars())),
            pal::CLEAR,
        ),
        Outcome::Marked => (" ✓ done".to_owned(), pal::CLEAR),
        Outcome::Skipped => (" ↷ skipped".to_owned(), pal::SKIP),
    }
}

/// `stars` filled stars out of three.
fn star_bar(stars: u32) -> String {
    let filled = stars.min(3) as usize;
    format!("{}{}", "★".repeat(filled), "☆".repeat(3 - filled))
}

fn push_stars(s: &mut Vec<(String, u32)>, session: &TutorSession) {
    s.push((
        format!("★ {}/{}", session.stars(), session.max_stars()),
        pal::STAR,
    ));
}

fn push_score(s: &mut Vec<(String, u32)>, session: &TutorSession) {
    s.push(("  SCORE ".to_owned(), pal::SCORE_LABEL));
    s.push((session.score().to_string(), pal::SCORE_VAL));
    if session.high_score > 0 {
        s.push(("  HI ".to_owned(), pal::HI_LABEL));
        s.push((session.high_score.to_string(), pal::HI_VAL));
    }
}

/// Render function for [`SimpleHeaderlineHandle<TutorViewState>`].
///
/// Converts the current session spans into cells and returns a
/// [`HeaderlineRow`] with the tutor's retro background, or `None`
/// when there is nothing to display yet.
pub fn render_tutor_headerline(s: &TutorViewState) -> Option<HeaderlineRow> {
    if s.spans.is_empty() {
        return None;
    }
    let cells: Arc<[Cell]> = s
        .spans
        .iter()
        .flat_map(|(text, fg)| {
            let (text, fg) = match s.sparkle {
                Some(frame) => twinkle(text, *fg, frame),
                None => (std::borrow::Cow::Borrowed(text.as_str()), *fg),
            };
            text.chars()
                .map(move |c| Cell::new(c as u32, fg, 0, 0))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>()
        .into();
    Some(HeaderlineRow {
        cells,
        bg: Some(s.row_bg),
    })
}

/// A banner span (` *** LESSON 3 CLEAR *** `) on twinkle `frame`: its stars
/// swapped for the frame's, which are as wide, and its colour cycled. Any
/// other span is left as it is.
fn twinkle(text: &str, fg: u32, frame: u32) -> (std::borrow::Cow<'_, str>, u32) {
    let Some(core) = text
        .strip_prefix(" *** ")
        .and_then(|t| t.strip_suffix(" *** "))
    else {
        return (std::borrow::Cow::Borrowed(text), fg);
    };
    let left = crate::tutor::celebrate::sparkle_stars(frame);
    let right = crate::tutor::celebrate::sparkle_stars(frame + 3);
    (
        std::borrow::Cow::Owned(format!(" {left} {core} {right} ")),
        crate::tutor::celebrate::sparkle_colour(frame),
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::tutor::session::tests::{EXERCISES, LESSON};

    fn headerline(session: &TutorSession) -> String {
        let mut view = TutorViewState::default();
        view.update_for_display(session);
        view.text()
    }

    fn session() -> TutorSession {
        TutorSession::load(2, 7, LESSON, EXERCISES).unwrap()
    }

    #[test]
    fn shows_the_lesson_exercise_par_and_score() {
        let text = headerline(&session());
        assert!(text.contains("TUTOR 2·1/3"), "{text}");
        assert!(text.contains("Fix it  par 4"), "{text}");
        assert!(text.contains("★ 0/6"), "two checked exercises: {text}");
        assert!(text.contains("SCORE 0"), "{text}");
        assert!(!text.contains("HI"), "no high score yet: {text}");
    }

    #[test]
    fn flashes_the_exercise_that_just_ended() {
        let mut s = session();
        s.finish_current(Outcome::Done { moves: 3, par: 4 });
        let text = headerline(&s);
        assert!(text.starts_with(" ✓ ★★★ 3/4  under par!"), "{text}");
        assert!(text.contains("★ 3/6"), "{text}");
        assert!(text.contains("SCORE 350"), "{text}");
        s.finish_current(Outcome::Done { moves: 9, par: 4 });
        assert!(
            headerline(&s).starts_with(" ✓ ★☆☆ 9/4"),
            "{}",
            headerline(&s)
        );
        s.finish_current(Outcome::Marked);
        assert!(headerline(&s).starts_with(" ✓ done"), "{}", headerline(&s));
        s.retreat();
        s.finish_current(Outcome::Skipped);
        assert!(
            headerline(&s).starts_with(" ↷ skipped"),
            "{}",
            headerline(&s)
        );
        s.retreat();
        s.finish_current(Outcome::DoneEarly);
        assert!(
            headerline(&s).starts_with(" ✓ ★☆☆ done early"),
            "{}",
            headerline(&s)
        );
        s.flash = None;
        assert!(
            headerline(&s).starts_with(" *** LESSON"),
            "{}",
            headerline(&s)
        );
    }

    #[test]
    fn the_hint_replaces_the_score() {
        let mut s = session();
        s.hint_shown = true;
        let text = headerline(&s);
        assert!(text.contains("Hint: type r0"), "{text}");
        assert!(!text.contains("SCORE"), "{text}");
    }

    #[test]
    fn a_manual_exercise_says_how_to_finish_it() {
        let mut s = session();
        s.finish_current(Outcome::Skipped);
        s.finish_current(Outcome::Skipped);
        assert!(
            headerline(&s).contains("Empty  (<C-s> when done)"),
            "{}",
            headerline(&s)
        );
    }

    #[test]
    fn says_when_the_exercise_text_is_gone() {
        let mut s = session();
        s.label_missing = true;
        assert!(
            headerline(&s).contains(":tutor 2 restarts"),
            "{}",
            headerline(&s)
        );
    }

    #[test]
    fn the_lesson_card_offers_the_next_lesson() {
        let mut s = session();
        s.high_score = 250;
        s.finish_current(Outcome::Done { moves: 4, par: 4 });
        s.finish_current(Outcome::Done { moves: 2, par: 1 });
        s.finish_current(Outcome::Marked);
        let text = headerline(&s);
        assert!(text.contains("LESSON 2 CLEAR"), "{text}");
        assert!(text.contains("★ 5/6"), "{text}");
        assert!(text.contains("3/3 done"), "{text}");
        assert!(text.contains("SCORE 500"), "{text}");
        assert!(text.contains("HI 250  NEW RECORD!"), "{text}");
        assert!(text.contains("<CR> next lesson"), "{text}");
        s.lesson = 7;
        let text = headerline(&s);
        assert!(text.contains("ALL LESSONS CLEAR"), "{text}");
        assert!(!text.contains("<CR> next lesson"), "{text}");
    }
}
