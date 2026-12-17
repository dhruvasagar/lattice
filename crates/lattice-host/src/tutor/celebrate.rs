//! The tutor's celebrations: a twinkle on a finished lesson's banner, and
//! fireworks over the section view when you finish the whole tutor.
//!
//! Both are frames on one idle gate that re-arms itself until the last
//! frame, so they reach the screen without a key, and settle on a still
//! last frame that stays while the lesson card shows. The twinkle changes
//! the banner's stars only, keeping its width, so nothing else on the
//! headerline moves. The fireworks are a block of virtual rows above the
//! view's first line, the same height from first frame to last, so the
//! lesson text moves down once when they start and not again while they
//! play.
//!
//! The frames are pure functions of the frame number: the same frame is the
//! same picture, which is what lets tests check a frame and renderers paint
//! it from cells like any other virtual row.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use lattice_cells::Cell;
use lattice_cells::virtual_rows::{
    AnchorPosition, ProviderId, VirtualRow, VirtualRowKind, VirtualRowProvider,
};

lattice_config::groups! {
    /// The vim tutor, `:tutor`.
    pub Tutor = "tutor";
}

lattice_config::options! {
    group = Tutor;

    /// Animate the tutor's celebrations: the twinkle on a finished lesson's
    /// banner and the fireworks for finishing the tutor. Off shows each at
    /// its last frame, without motion.
    #[name("tutor.animations")]
    pub TutorAnimations: bool = true;
}

/// Time between frames.
pub const FRAME: Duration = Duration::from_millis(90);

/// Frames a cleared lesson's headerline flashes for, about three seconds.
pub const SPARKLE_FRAMES: u32 = 32;

/// Frames the flash holds each colour for. At [`FRAME`] apiece that is a
/// change every 360 ms, under the three a second that can trigger
/// photosensitive seizures.
pub const FLASH_STEP: u32 = 4;

/// Frames the fireworks play for, about two and a half seconds. The last
/// one is the still banner that stays.
pub const SKY_FRAMES: u32 = 30;

/// Frames a preview holds its last frame before it comes down, about two
/// seconds.
pub const PREVIEW_HOLD: u32 = 22;

/// Rows of the fireworks sky.
pub const SKY_ROWS: usize = 8;

/// Columns of the fireworks sky: about the width the lessons wrap at, so the
/// block lines up with the text under it.
pub const SKY_COLS: usize = 72;

/// The sky's background: a night sky, whatever the theme, so the
/// fireworks' colours read the same on every colorscheme.
const SKY_BG: u32 = 0x0a0a1a;

/// Provider-id tag for the fireworks rows (`"tutor_sk"`), xored with the
/// view's buffer id as the headerline's tag is.
pub const SKY_PROVIDER_TAG: u64 = 0x7475_746F_725F_736B;

/// The stars either side of a twinkling banner, three characters wide like
/// the `***` they replace.
pub fn sparkle_stars(frame: u32) -> &'static str {
    const STARS: [&str; 6] = ["✦✧✦", "✧★✧", "★✦★", "✧✦✧", "✦★✦", "★✧★"];
    STARS[frame as usize % STARS.len()]
}

/// What the settled sky says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkyTotals {
    /// Lessons finished, every one of them.
    pub lessons: u32,
    /// The sum of their high scores.
    pub points: u32,
}

/// One rocket: when it goes up, where, how high it bursts, and its colour.
struct Rocket {
    launch: u32,
    col: i32,
    peak: i32,
    colour: u32,
}

const ROCKETS: [Rocket; 7] = [
    Rocket {
        launch: 0,
        col: 10,
        peak: 2,
        colour: 0xff5555,
    },
    Rocket {
        launch: 3,
        col: 50,
        peak: 1,
        colour: 0xffd700,
    },
    Rocket {
        launch: 6,
        col: 30,
        peak: 3,
        colour: 0x55ccff,
    },
    Rocket {
        launch: 9,
        col: 62,
        peak: 2,
        colour: 0xff66ff,
    },
    Rocket {
        launch: 12,
        col: 18,
        peak: 1,
        colour: 0x66ff99,
    },
    Rocket {
        launch: 15,
        col: 40,
        peak: 2,
        colour: 0xffaa33,
    },
    Rocket {
        launch: 18,
        col: 56,
        peak: 3,
        colour: 0xffffff,
    },
];

/// Frames a rocket takes to climb.
const RISE: u32 = 4;
/// Frames a burst takes to spread and fade.
const BURST: u32 = 7;

/// A burst's spark on each frame of its life, from the flash to the embers.
const SPARKS: [char; BURST as usize] = ['*', '✦', '+', '+', '·', '·', '.'];

/// One cell of the sky: a character and its colour.
pub type SkyCell = (char, u32);

/// The sky on `frame`: [`SKY_ROWS`] rows of [`SKY_COLS`] cells. From
/// `SKY_FRAMES - 1` on it is the still banner.
pub fn sky_frame(frame: u32, totals: &SkyTotals) -> Vec<Vec<SkyCell>> {
    let mut sky = vec![vec![(' ', 0); SKY_COLS]; SKY_ROWS];
    if frame >= SKY_FRAMES - 1 {
        settled(&mut sky, totals);
        return sky;
    }
    let bottom = SKY_ROWS as i32 - 1;
    for r in &ROCKETS {
        let Some(t) = frame.checked_sub(r.launch) else {
            continue;
        };
        if t < RISE {
            let row = bottom - (bottom - r.peak) * t as i32 / RISE as i32;
            put(&mut sky, row, r.col, '|', dim(r.colour, 3, 5));
            put(&mut sky, row + 1, r.col, '\'', dim(r.colour, 2, 5));
        } else if t - RISE < BURST {
            let age = t - RISE;
            let colour = dim(r.colour, BURST - age, BURST);
            let spark = SPARKS[age as usize];
            if age == 0 {
                put(&mut sky, r.peak, r.col, '*', r.colour);
            }
            // Twelve sparks on a ring that grows a cell a frame; columns
            // spread twice as fast because a cell is twice as tall as wide.
            let radius = age as f32 + 1.0;
            for k in 0..12 {
                let a = k as f32 * std::f32::consts::TAU / 12.0;
                let dc = (a.cos() * radius * 2.0).round() as i32;
                let dr = (a.sin() * radius * 0.9).round() as i32;
                put(&mut sky, r.peak + dr, r.col + dc, spark, colour);
            }
        }
    }
    sky
}

/// The still last frame: a few stars and what you did.
fn settled(sky: &mut [Vec<SkyCell>], totals: &SkyTotals) {
    const STARS: [(i32, i32, char, u32); 10] = [
        (0, 6, '✦', 0xffd700),
        (1, 22, '·', 0x88ccff),
        (0, 37, '✧', 0xff66ff),
        (1, 54, '·', 0xffd700),
        (0, 66, '✦', 0x55ccff),
        (6, 3, '·', 0xff66ff),
        (7, 15, '✧', 0xffd700),
        (6, 44, '✦', 0x66ff99),
        (7, 58, '·', 0x88ccff),
        (6, 69, '✧', 0xffaa33),
    ];
    for (row, col, c, colour) in STARS {
        put(sky, row, col, c, colour);
    }
    centred(sky, 3, "★  YOU FINISHED THE LATTICE TUTOR  ★", 0xffd700);
    let summary = format!(
        "{} lessons · {} points · :help lattice for the rest",
        totals.lessons, totals.points
    );
    centred(sky, 4, &summary, 0x88ccff);
}

fn centred(sky: &mut [Vec<SkyCell>], row: i32, text: &str, colour: u32) {
    let width = text.chars().count() as i32;
    let start = (SKY_COLS as i32 - width).max(0) / 2;
    for (i, c) in text.chars().enumerate() {
        put(sky, row, start + i as i32, c, colour);
    }
}

/// Set one cell, if it is on the sky.
fn put(sky: &mut [Vec<SkyCell>], row: i32, col: i32, c: char, colour: u32) {
    let (Ok(row), Ok(col)) = (usize::try_from(row), usize::try_from(col)) else {
        return;
    };
    if let Some(cell) = sky.get_mut(row).and_then(|r| r.get_mut(col)) {
        *cell = (c, colour);
    }
}

/// `colour` at `num / den` of its brightness, and never under a third, so
/// embers stay visible against the sky.
fn dim(colour: u32, num: u32, den: u32) -> u32 {
    let scale = |ch: u32| {
        let v = ch * num / den.max(1);
        v.max(ch / 3)
    };
    let (r, g, b) = ((colour >> 16) & 0xff, (colour >> 8) & 0xff, colour & 0xff);
    (scale(r) << 16) | (scale(g) << 8) | scale(b)
}

/// A celebration in progress, or settled on its last frame: the gate that
/// plays it, and the fireworks over the view they were put on. Dropping it
/// removes the gate; [`Editor`](crate::Editor) takes the rows down.
#[derive(Debug)]
pub struct Celebration {
    /// Plays the frames; `None` when animations are off.
    pub gate: Option<lattice_mode::idle_gate::IdleGateHandle>,
    /// The fireworks and the view they are on, when the tutor was finished.
    pub sky: Option<(crate::buffers::BufferId, Arc<Fireworks>)>,
}

/// The fireworks rows over a section view. The gate moves the frame on;
/// the virtual-rows worker sees the version change and repaints.
#[derive(Debug)]
pub struct Fireworks {
    id: ProviderId,
    frame: AtomicU32,
    version: AtomicU64,
    totals: SkyTotals,
    anchor: (u32, AnchorPosition),
    /// The frame the sky comes down on, for a preview; `None` keeps the last
    /// frame up until the celebration ends.
    until: Option<u32>,
}

impl Fireworks {
    /// Fireworks on frame 0, as provider `id`, above the first line. They
    /// stay on their last frame.
    pub fn new(id: ProviderId, totals: SkyTotals) -> Self {
        Self {
            id,
            frame: AtomicU32::new(0),
            version: AtomicU64::new(0),
            totals,
            anchor: (0, AnchorPosition::Above),
            until: None,
        }
    }

    /// A preview: at `line` on the `position` side, and gone
    /// [`PREVIEW_HOLD`] frames after the last.
    pub fn preview(id: ProviderId, totals: SkyTotals, line: u32, position: AnchorPosition) -> Self {
        Self {
            anchor: (line, position),
            until: Some(SKY_FRAMES - 1 + PREVIEW_HOLD),
            ..Self::new(id, totals)
        }
    }

    /// The frame the gate plays to: the last, or the one a preview comes
    /// down on.
    pub fn end_frame(&self) -> u32 {
        self.until.unwrap_or(SKY_FRAMES - 1)
    }

    /// Show `frame`.
    pub fn set_frame(&self, frame: u32) {
        self.frame.store(frame, Ordering::Release);
        self.version.fetch_add(1, Ordering::AcqRel);
    }

    /// The frame showing.
    pub fn frame(&self) -> u32 {
        self.frame.load(Ordering::Acquire)
    }
}

impl VirtualRowProvider for Fireworks {
    fn id(&self) -> ProviderId {
        self.id
    }

    fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    fn collect(&self) -> Vec<VirtualRow> {
        if self.until.is_some_and(|end| self.frame() >= end) {
            return Vec::new();
        }
        let (anchor_line, position) = self.anchor;
        sky_frame(self.frame(), &self.totals)
            .into_iter()
            .map(|row| VirtualRow {
                media: None,
                anchor_line,
                position,
                cells: row
                    .into_iter()
                    .map(|(c, fg)| Cell::new(c as u32, fg, 0, 0))
                    .collect::<Vec<_>>()
                    .into(),
                height: 1,
                kind: VirtualRowKind::Generic,
                bg: Some(SKY_BG),
                scales: None,
                gutter_line: None,
                gutter_fg: None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn totals() -> SkyTotals {
        SkyTotals {
            lessons: 7,
            points: 18_250,
        }
    }

    fn text(sky: &[Vec<SkyCell>]) -> String {
        sky.iter()
            .map(|row| row.iter().map(|(c, _)| *c).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn every_frame_is_the_same_size() {
        for frame in 0..SKY_FRAMES + 3 {
            let sky = sky_frame(frame, &totals());
            assert_eq!(sky.len(), SKY_ROWS, "frame {frame}");
            assert!(sky.iter().all(|r| r.len() == SKY_COLS), "frame {frame}");
        }
    }

    #[test]
    fn the_sky_fills_then_settles_on_the_banner() {
        let first = text(&sky_frame(0, &totals()));
        assert!(first.contains('|'), "a rocket goes up first:\n{first}");
        let busy = (1..SKY_FRAMES - 1).any(|f| text(&sky_frame(f, &totals())).contains('✦'));
        assert!(busy, "rockets burst on the way");
        for frame in [SKY_FRAMES - 1, SKY_FRAMES + 10] {
            let last = text(&sky_frame(frame, &totals()));
            assert!(last.contains("YOU FINISHED THE LATTICE TUTOR"), "{last}");
            assert!(last.contains("7 lessons · 18250 points"), "{last}");
        }
    }

    #[test]
    fn a_frame_is_always_the_same_picture() {
        for frame in [0, 7, 19, SKY_FRAMES - 1] {
            assert_eq!(sky_frame(frame, &totals()), sky_frame(frame, &totals()));
        }
    }

    #[test]
    fn the_flash_changes_colour_under_three_times_a_second() {
        let per_change = FRAME * FLASH_STEP;
        assert!(per_change.as_millis() > 333, "{per_change:?}");
    }

    #[test]
    fn the_stars_keep_the_banner_width() {
        for frame in 0..SPARKLE_FRAMES {
            assert_eq!(sparkle_stars(frame).chars().count(), 3, "frame {frame}");
        }
    }

    #[test]
    fn the_provider_paints_its_frame() {
        let sky = Fireworks::new(1, totals());
        let v0 = sky.version();
        sky.set_frame(SKY_FRAMES - 1);
        assert!(sky.version() > v0, "a new frame is a new version");
        let rows = sky.collect();
        assert_eq!(rows.len(), SKY_ROWS);
        let painted: String = rows
            .iter()
            .flat_map(|r| r.cells.iter())
            .filter_map(|c| char::from_u32(c.codepoint))
            .collect();
        assert!(painted.contains("YOU FINISHED"), "{painted}");
    }

    #[test]
    fn a_preview_comes_down_after_its_hold() {
        let sky = Fireworks::preview(1, totals(), 5, AnchorPosition::Below);
        sky.set_frame(SKY_FRAMES - 1);
        let rows = sky.collect();
        assert_eq!(rows.len(), SKY_ROWS, "the banner holds");
        assert!(rows.iter().all(|r| r.anchor_line == 5));
        sky.set_frame(sky.end_frame());
        assert!(sky.collect().is_empty(), "then comes down");
    }

    #[test]
    fn embers_stay_visible() {
        assert_eq!(dim(0xffffff, 0, 7), 0x555555);
        assert_eq!(dim(0x336699, 7, 7), 0x336699);
    }
}
