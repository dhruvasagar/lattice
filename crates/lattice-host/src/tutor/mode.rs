//! `tutor-mode`: the minor mode on a tutor lesson, and its headerline.
//!
//! The mode owns the lesson's keys, on the lesson buffer and its section
//! view. `<C-j>` / `<C-k>` move between sections, `<C-s>` skips, and `<CR>`
//! opens the next lesson from the lesson card, declining everywhere else so it
//! keeps its vim meaning. The headerline is drawn from the
//! [`TutorSession`](super::TutorSession) by [`TutorViewState`].

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use lattice_cells::virtual_rows::ProviderId;
use lattice_cells::{Cell, Headerline, HeaderlineProvider, HeaderlineRow};
use lattice_grammar::{AppEffect, Effect};
use lattice_mode::registry::ModeRegistry;
use lattice_mode::{
    ActionContext, ActionHandlerContribution, Keymap, KeymapEntry, LifecycleFuture, Mode,
    ModeContext, ModeId, ModeKind, keymap_entry,
};

use super::{Outcome, TutorSession};

/// `<CR>` in a lesson: the next lesson from the lesson card, and nothing
/// everywhere else, as in any buffer (Normal `<CR>` has no builtin binding).
///
/// It consumes the chord rather than declining it: what lies under the
/// tutor's layer is the section view's own major, a multibuffer, whose
/// `<CR>` jumps to the source. Here the source is the raw lesson, and
/// landing in it leaves the lesson being played.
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
                    Effect::None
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
                doc: "On the lesson card, open the next lesson",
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
// Tones — what each piece of the headerline is, and its theme element
// ──────────────────────────────────────────────────────────────

/// What a piece of the headerline is. Each tone is a theme element, so the
/// row takes its colours from the colorscheme rather than carrying its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Separators and the space between fields.
    Frame,
    /// The `TUTOR` label.
    Label,
    /// Lesson and exercise numbers, counts, the score.
    Value,
    /// The exercise or section title.
    Title,
    /// A finished exercise, a cleared lesson.
    Good,
    /// A skipped exercise.
    Muted,
    /// Something is wrong with the lesson text.
    Warn,
    /// A new record, every lesson cleared.
    Win,
    /// Keys to press and the par.
    Key,
    /// The hint, once it is due.
    Hint,
    /// The diamonds an exercise earns.
    Gem,
    /// The `SCORE` and `HI` labels.
    Score,
}

const TONE_COUNT: usize = 12;

/// Each tone's element, its default palette colour, its colour with no theme
/// and its doc, in [`Tone`] order.
const TONES: [(Tone, &str, &str, u32, &str); TONE_COUNT] = [
    (
        Tone::Frame,
        "tutor.headerline.frame",
        "overlay",
        0x6c7086,
        "Tutor headerline: separators between fields.",
    ),
    (
        Tone::Label,
        "tutor.headerline.label",
        "teal",
        0x94e2d5,
        "Tutor headerline: the `TUTOR` label.",
    ),
    (
        Tone::Value,
        "tutor.headerline.value",
        "text",
        0xcdd6f4,
        "Tutor headerline: lesson and exercise numbers, counts and the score.",
    ),
    (
        Tone::Title,
        "tutor.headerline.title",
        "blue",
        0x89b4fa,
        "Tutor headerline: the exercise or section title.",
    ),
    (
        Tone::Good,
        "tutor.headerline.good",
        "green",
        0xa6e3a1,
        "Tutor headerline: a finished exercise and a cleared lesson.",
    ),
    (
        Tone::Muted,
        "tutor.headerline.muted",
        "subtext",
        0x9399b2,
        "Tutor headerline: a skipped exercise.",
    ),
    (
        Tone::Warn,
        "tutor.headerline.warn",
        "red",
        0xf38ba8,
        "Tutor headerline: the lesson text an exercise needs is gone.",
    ),
    (
        Tone::Win,
        "tutor.headerline.win",
        "pink",
        0xf5c2e7,
        "Tutor headerline: a new record, every lesson cleared.",
    ),
    (
        Tone::Key,
        "tutor.headerline.key",
        "subtext",
        0x9399b2,
        "Tutor headerline: keys to press and the par.",
    ),
    (
        Tone::Hint,
        "tutor.headerline.hint",
        "yellow",
        0xf9e2af,
        "Tutor headerline: the hint, once it is due.",
    ),
    (
        Tone::Gem,
        "tutor.headerline.gem",
        "cyan",
        0x74c7ec,
        "Tutor headerline: the diamonds an exercise earns.",
    ),
    (
        Tone::Score,
        "tutor.headerline.score",
        "yellow",
        0xf9e2af,
        "Tutor headerline: the `SCORE` and `HI` labels.",
    ),
];

/// The row's own element: its background.
const ROW_ELEMENT: &str = "tutor.headerline";

/// The row's background with no theme.
const FALLBACK_ROW_BG: u32 = 0x181825;

/// The tones a cleared lesson's flash steps through.
const FLASH_TONES: [Tone; 4] = [Tone::Good, Tone::Gem, Tone::Win, Tone::Hint];

impl Tone {
    fn index(self) -> usize {
        TONES
            .iter()
            .position(|(tone, ..)| *tone == self)
            .unwrap_or_default()
    }
}

/// The theme and the interned element ids, so each render reads the colours
/// of the theme the user has now.
struct TutorElements {
    theme: crate::ui::theme::ThemeRegistryHandle,
    row: crate::ui::theme::ElementId,
    tones: [crate::ui::theme::ElementId; TONE_COUNT],
}

impl TutorElements {
    /// Register the tutor's elements, which is idempotent by name, and keep
    /// their ids.
    fn register(theme: crate::ui::theme::ThemeRegistryHandle) -> Self {
        use crate::ui::theme::{ElementName, ElementOwner, StyleSpec};
        let owner = || ElementOwner::Mode(TutorMode::mode_id().as_str().to_string().into());
        let row = theme.register(
            ElementName::from_static(ROW_ELEMENT),
            owner(),
            StyleSpec::new().bg("mantle"),
            "Tutor headerline: the row's background.",
        );
        let tones = TONES.map(|(_, name, colour, _, doc)| {
            theme.register(
                ElementName::from_static(name),
                owner(),
                StyleSpec::new().fg(colour),
                doc,
            )
        });
        Self { theme, row, tones }
    }
}

/// The colours one render paints with.
struct Colours {
    row: u32,
    tones: [u32; TONE_COUNT],
}

impl Colours {
    fn resolve(elements: Option<&TutorElements>) -> Self {
        let mut out = Self {
            row: FALLBACK_ROW_BG,
            tones: TONES.map(|(.., rgb, _)| rgb),
        };
        let Some(e) = elements else {
            return out;
        };
        let table = e.theme.resolved();
        if let Some(bg) = table.get(e.row).bg {
            out.row = bg.to_rgb_u32(FALLBACK_ROW_BG);
        }
        for (slot, id) in out.tones.iter_mut().zip(e.tones) {
            if let Some(fg) = table.get(id).fg {
                *slot = fg.to_rgb_u32(*slot);
            }
        }
        out
    }

    fn of(&self, tone: Tone) -> u32 {
        self.tones[tone.index()]
    }
}

// ──────────────────────────────────────────────────────────────
// TutorViewState — what the headerline shows
// ──────────────────────────────────────────────────────────────

/// Display state for the tutor headerline.
#[derive(Debug, Default)]
pub struct TutorViewState {
    /// The pieces of the row, each with its tone. Empty → the row is hidden.
    pub spans: Vec<(String, Tone)>,
    /// The frame a cleared lesson's flash is on, while it plays.
    pub sparkle: Option<u32>,
}

impl TutorViewState {
    /// Recompute the spans from `session`.
    pub fn update_for_display(&mut self, session: &TutorSession) {
        self.spans = tutor_headerline_spans(session);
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
// TutorHeaderline — the row above the lesson
// ──────────────────────────────────────────────────────────────

pub const TUTOR_PROVIDER_TAG: u64 = 0x7475_746F_725F_6865; // "tutor_he"

/// The tutor's headerline: the session's state, painted in the theme's
/// colours. Its version folds in the theme's, so a `:colorscheme` repaints
/// the row.
pub struct TutorHeaderline {
    state: RwLock<TutorViewState>,
    version: AtomicU64,
    /// `None` in a harness with no theme registry: the row then paints in
    /// fixed colours.
    elements: Option<TutorElements>,
}

/// Cheap-clone handle: the lesson buffer, its section view and the
/// celebration each hold one, and the registered providers another.
pub type TutorHeaderlineHandle = Arc<TutorHeaderline>;

impl std::fmt::Debug for TutorHeaderline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TutorHeaderline")
            .field("version", &self.content_version())
            .finish_non_exhaustive()
    }
}

impl TutorHeaderline {
    /// An empty headerline that reads its colours through `theme`.
    pub fn new(theme: Option<crate::ui::theme::ThemeRegistryHandle>) -> TutorHeaderlineHandle {
        Arc::new(Self {
            state: RwLock::new(TutorViewState::default()),
            version: AtomicU64::new(0),
            elements: theme.map(TutorElements::register),
        })
    }

    /// Change the state and bump the version, so the row is rebuilt.
    pub fn update(&self, f: impl FnOnce(&mut TutorViewState)) {
        if let Ok(mut s) = self.state.write() {
            f(&mut s);
        }
        self.version.fetch_add(1, Ordering::Release);
    }

    /// The row's own version, without the theme's.
    pub fn content_version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    /// A virtual-row provider for this headerline, as `provider_id`.
    pub fn provider(self: &Arc<Self>, provider_id: ProviderId) -> HeaderlineProvider {
        HeaderlineProvider::new(provider_id, self.clone() as Arc<dyn Headerline>)
    }
}

impl Headerline for TutorHeaderline {
    fn version(&self) -> u64 {
        let theme = self
            .elements
            .as_ref()
            .map_or(0, |e| e.theme.resolved().version());
        self.content_version().wrapping_add(theme)
    }

    fn render(&self) -> Option<HeaderlineRow> {
        let state = self.state.read().ok()?;
        render_tutor_headerline(&state, &Colours::resolve(self.elements.as_ref()))
    }
}

// ──────────────────────────────────────────────────────────────
// TutorHeaderlineState — BufferLocal handle to the headerline
// ──────────────────────────────────────────────────────────────

/// Buffer-local handle for updating the tutor headerline, so dispatch can
/// push session state without holding the provider.
#[derive(Clone)]
pub struct TutorHeaderlineState(pub TutorHeaderlineHandle);

impl lattice_mode::BufferLocal for TutorHeaderlineState {
    const NAME: &'static str = "tutor-mode.headerline";
    const DOC: &'static str = "The tutor buffer's headerline, the row above the lesson.";
    const OWNER_MODE: &'static str = "tutor-mode";

    fn describe(&self) -> String {
        format!("version={}", self.0.content_version())
    }
}

// ──────────────────────────────────────────────────────────────
// Headerline text helper
// ──────────────────────────────────────────────────────────────

/// Build the headerline spans for `session`.
///
/// From left to right: the result of the exercise that just ended, until the
/// next move; lesson·exercise/total, the title and its par; then diamonds,
/// score and high score, which the hint replaces once it is due. On the
/// lesson card, the lesson's totals and the key that opens the next one.
fn tutor_headerline_spans(session: &TutorSession) -> Vec<(String, Tone)> {
    let mut s: Vec<(String, Tone)> = Vec::new();
    let sep = || (" │ ".to_owned(), Tone::Frame);
    let total = session.exercises.len();

    if let Some(flash) = session.flash {
        s.push(flash_span(flash.outcome));
        s.push(sep());
    }

    if session.is_complete() {
        if session.is_all_complete() {
            s.push((" *** ALL LESSONS CLEAR *** ".to_owned(), Tone::Win));
        } else {
            s.push((
                format!(" *** LESSON {} CLEAR *** ", session.lesson),
                Tone::Good,
            ));
        }
        s.push(sep());
        push_gems(&mut s, session);
        s.push((
            format!("  {}/{total} done", session.done_count()),
            Tone::Value,
        ));
        push_score(&mut s, session);
        if session.new_record() {
            s.push(("  NEW RECORD!".to_owned(), Tone::Win));
        }
        s.push(sep());
        if session.is_all_complete() {
            s.push(("that was the last lesson ".to_owned(), Tone::Key));
        } else {
            s.push(("<CR> next lesson ".to_owned(), Tone::Key));
        }
        return s;
    }

    // A section with nothing left to do: its name and the key that goes on.
    if let Some(note) = &session.section_note
        && note.left == 0
    {
        s.push((format!(" TUTOR {}", session.lesson), Tone::Label));
        let title = if note.title.is_empty() {
            "introduction"
        } else {
            note.title.as_str()
        };
        s.push(("  ".to_owned(), Tone::Frame));
        s.push((title.to_owned(), Tone::Title));
        s.push(sep());
        s.push(("<C-j> next section".to_owned(), Tone::Key));
        s.push(sep());
        push_gems(&mut s, session);
        s.push(("  ".to_owned(), Tone::Frame));
        push_score(&mut s, session);
        s.push((" ".to_owned(), Tone::Frame));
        return s;
    }

    s.push((" TUTOR ".to_owned(), Tone::Label));
    s.push((
        format!("{}·{}/{total}", session.lesson, session.current + 1),
        Tone::Value,
    ));
    let Some(ex) = session.current_exercise() else {
        return s;
    };
    s.push(("  ".to_owned(), Tone::Frame));
    s.push((ex.title.clone(), Tone::Title));
    if ex.is_manual() {
        s.push(("  (<C-s> when done)".to_owned(), Tone::Key));
    } else if ex.par > 0 {
        s.push((format!("  par {}", ex.par), Tone::Key));
    }
    s.push(sep());
    if session.label_missing {
        s.push((
            format!("exercise text is gone: :tutor {} restarts ", session.lesson),
            Tone::Warn,
        ));
    } else if session.hint_shown {
        s.push((format!("Hint: {} ", ex.hint), Tone::Hint));
    } else {
        push_gems(&mut s, session);
        s.push(("  ".to_owned(), Tone::Frame));
        push_score(&mut s, session);
        s.push((" ".to_owned(), Tone::Frame));
    }
    s
}

/// The result of the exercise that just ended.
fn flash_span(outcome: Outcome) -> (String, Tone) {
    match outcome {
        Outcome::Done { moves, par: 0 } => (
            format!(" ✓ {} {moves} moves", gem_bar(outcome.stars())),
            Tone::Good,
        ),
        Outcome::Done { moves, par } => {
            let under = if outcome.under_par() {
                "  under par!"
            } else {
                ""
            };
            (
                format!(" ✓ {} {moves}/{par}{under}", gem_bar(outcome.stars())),
                Tone::Good,
            )
        }
        Outcome::DoneEarly => (
            format!(" ✓ {} done early", gem_bar(outcome.stars())),
            Tone::Good,
        ),
        Outcome::Marked => (" ✓ done".to_owned(), Tone::Good),
        Outcome::Skipped => (" ↷ skipped".to_owned(), Tone::Muted),
    }
}

/// A diamond earned.
pub const GEM: char = '◆';

/// A diamond not earned.
pub const GEM_EMPTY: char = '◇';

/// `gems` filled diamonds out of three.
fn gem_bar(gems: u32) -> String {
    let filled = gems.min(3) as usize;
    std::iter::repeat_n(GEM, filled)
        .chain(std::iter::repeat_n(GEM_EMPTY, 3 - filled))
        .collect()
}

fn push_gems(s: &mut Vec<(String, Tone)>, session: &TutorSession) {
    s.push((
        format!("{GEM} {}/{}", session.stars(), session.max_stars()),
        Tone::Gem,
    ));
}

fn push_score(s: &mut Vec<(String, Tone)>, session: &TutorSession) {
    s.push(("  SCORE ".to_owned(), Tone::Score));
    s.push((session.score().to_string(), Tone::Value));
    if session.high_score > 0 {
        s.push(("  HI ".to_owned(), Tone::Score));
        s.push((session.high_score.to_string(), Tone::Value));
    }
}

/// The row for `s`, painted in `colours`, or `None` when there is nothing to
/// show yet.
///
/// While a cleared lesson flashes, the whole row takes an accent colour as
/// its background, stepping through the win tones, with its text in the
/// row's own background colour; the banner's stars twinkle on every frame.
/// The background changes more slowly than the frames, under three times a
/// second, which keeps the flash clear of the rate that can trigger
/// photosensitive seizures.
fn render_tutor_headerline(s: &TutorViewState, colours: &Colours) -> Option<HeaderlineRow> {
    if s.spans.is_empty() {
        return None;
    }
    let flash = s.sparkle.map(|frame| {
        let step = (frame / crate::tutor::celebrate::FLASH_STEP) as usize;
        colours.of(FLASH_TONES[step % FLASH_TONES.len()])
    });
    let cells: Arc<[Cell]> = s
        .spans
        .iter()
        .flat_map(|(text, tone)| {
            let text = match s.sparkle {
                Some(frame) => twinkle(text, frame),
                None => std::borrow::Cow::Borrowed(text.as_str()),
            };
            let fg = if flash.is_some() {
                colours.row
            } else {
                colours.of(*tone)
            };
            text.chars()
                .map(move |c| Cell::new(c as u32, fg, 0, 0))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>()
        .into();
    Some(HeaderlineRow {
        cells,
        bg: Some(flash.unwrap_or(colours.row)),
    })
}

/// A banner span (` *** LESSON 3 CLEAR *** `) on twinkle `frame`: its stars
/// swapped for the frame's, which are as wide. Any other span is left as it
/// is.
fn twinkle(text: &str, frame: u32) -> std::borrow::Cow<'_, str> {
    let Some(core) = text
        .strip_prefix(" *** ")
        .and_then(|t| t.strip_suffix(" *** "))
    else {
        return std::borrow::Cow::Borrowed(text);
    };
    let left = crate::tutor::celebrate::sparkle_stars(frame);
    let right = crate::tutor::celebrate::sparkle_stars(frame + 3);
    std::borrow::Cow::Owned(format!(" {left} {core} {right} "))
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
        assert!(text.contains("◆ 0/6"), "two checked exercises: {text}");
        assert!(text.contains("SCORE 0"), "{text}");
        assert!(!text.contains("HI"), "no high score yet: {text}");
    }

    #[test]
    fn flashes_the_exercise_that_just_ended() {
        let mut s = session();
        s.finish_current(Outcome::Done { moves: 3, par: 4 });
        let text = headerline(&s);
        assert!(text.starts_with(" ✓ ◆◆◆ 3/4  under par!"), "{text}");
        assert!(text.contains("◆ 3/6"), "{text}");
        assert!(text.contains("SCORE 350"), "{text}");
        s.finish_current(Outcome::Done { moves: 9, par: 4 });
        assert!(
            headerline(&s).starts_with(" ✓ ◆◇◇ 9/4"),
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
            headerline(&s).starts_with(" ✓ ◆◇◇ done early"),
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

    /// A theme registry with the default palette and its own colours for the
    /// row and the good tone, so a test can tell theme from fallback.
    fn theme() -> crate::ui::theme::ThemeRegistryHandle {
        use crate::ui::theme::{ElementName, InMemoryThemeRegistry, StyleSpec, ThemeRegistry};
        let theme = Arc::new(InMemoryThemeRegistry::with_defaults());
        theme.set_override(
            ElementName::from_static("tutor.headerline"),
            StyleSpec::new().bg(crate::ui::theme::Color::Rgb(0x10, 0x20, 0x30)),
        );
        theme.set_override(
            ElementName::from_static("tutor.headerline.good"),
            StyleSpec::new().fg(crate::ui::theme::Color::Rgb(0x40, 0xc0, 0x40)),
        );
        theme
    }

    fn lesson_card() -> TutorSession {
        let mut s = session();
        s.finish_current(Outcome::Done { moves: 4, par: 4 });
        s.finish_current(Outcome::Done { moves: 2, par: 1 });
        s.finish_current(Outcome::Marked);
        s
    }

    fn painted(header: &TutorHeaderline) -> HeaderlineRow {
        Headerline::render(header).unwrap()
    }

    #[test]
    fn the_row_takes_its_colours_from_the_theme() {
        let header = TutorHeaderline::new(Some(theme()));
        header.update(|v| v.update_for_display(&lesson_card()));
        let row = painted(&header);
        assert_eq!(row.bg, Some(0x102030), "the row's background is themed");
        let banner = row
            .cells
            .iter()
            .find(|c| c.codepoint == 'L' as u32)
            .unwrap();
        assert_eq!(banner.fg, 0x40c040, "the banner is the good tone");
    }

    #[test]
    fn a_colorscheme_change_repaints_the_row() {
        use crate::ui::theme::{ElementName, StyleSpec};
        let theme = theme();
        let header = TutorHeaderline::new(Some(theme.clone()));
        header.update(|v| v.update_for_display(&lesson_card()));
        let before = Headerline::version(&*header);
        theme.set_override(
            ElementName::from_static("tutor.headerline"),
            StyleSpec::new().bg(crate::ui::theme::Color::Rgb(0x30, 0x20, 0x10)),
        );
        assert_ne!(Headerline::version(&*header), before);
        assert_eq!(painted(&header).bg, Some(0x302010));
    }

    #[test]
    fn with_no_theme_the_row_still_paints() {
        let header = TutorHeaderline::new(None);
        header.update(|v| v.update_for_display(&session()));
        assert_eq!(painted(&header).bg, Some(FALLBACK_ROW_BG));
    }

    #[test]
    fn a_cleared_lesson_flashes_the_whole_row() {
        let header = TutorHeaderline::new(Some(theme()));
        header.update(|v| {
            v.update_for_display(&lesson_card());
            v.sparkle = Some(0);
        });
        let row = painted(&header);
        assert_eq!(row.bg, Some(0x40c040), "the first step is the good tone");
        assert!(
            row.cells.iter().all(|c| c.fg == 0x102030),
            "the text takes the row's own background colour"
        );
        header.update(|v| v.sparkle = Some(crate::tutor::celebrate::FLASH_STEP - 1));
        assert_eq!(
            painted(&header).bg,
            Some(0x40c040),
            "a step holds its colour"
        );
        header.update(|v| v.sparkle = Some(crate::tutor::celebrate::FLASH_STEP));
        assert_ne!(
            painted(&header).bg,
            Some(0x40c040),
            "the next step changes it"
        );
        header.update(|v| v.sparkle = None);
        assert_eq!(painted(&header).bg, Some(0x102030), "it settles back");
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
        assert!(text.contains("◆ 5/6"), "{text}");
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
