// The demo series' grammar episode (docs/media/series/01-grammar.org).
// Shapes for tree-sitter text objects and motions to land on: functions
// with several arguments, a loop, a closure, comments and a struct. The
// episodes copy it to /tmp and edit the copy: 01-grammar.org on its own,
// 07-code.org as a module of the demo-buffers crate, so it must compile.

/// One frame's timing, as the renderer measured it.
pub struct Frame {
    pub index: u64,
    pub budget_ms: f64,
    pub spent_ms: f64,
}

impl Frame {
    pub fn new(index: u64, budget_ms: f64, spent_ms: f64) -> Self {
        Self { index, budget_ms, spent_ms }
    }

    /// Whether the frame landed inside its budget.
    pub fn on_time(&self) -> bool {
        self.spent_ms <= self.budget_ms
    }
}

/// The budget for one frame at a refresh rate, in milliseconds.
pub fn frame_budget(refresh_hz: f64) -> f64 {
    1000.0 / refresh_hz
}

/// Counts the frames that missed their budget, and reports the worst one.
pub fn summarise(frames: &[Frame], refresh_hz: f64, label: &str) -> String {
    let budget = frame_budget(refresh_hz);
    let mut missed = 0;
    let mut worst = 0.0;

    for frame in frames {
        if !frame.on_time() {
            missed += 1;
        }
        if frame.spent_ms > worst {
            worst = frame.spent_ms;
        }
    }

    let percent = |part: usize, whole: usize| part as f64 * 100.0 / whole as f64;
    format!(
        "{label}: {missed} of {} frames missed {budget:.1} ms ({:.0}%), worst {worst:.1} ms",
        frames.len(),
        percent(missed, frames.len()),
    )
}

pub fn demo() -> String {
    // Three frames at 120 Hz: the second misses.
    let frames = vec![
        Frame::new(1, frame_budget(120.0), 4.1),
        Frame::new(2, frame_budget(120.0), 9.7),
        Frame::new(3, frame_budget(120.0), 6.3),
    ];
    summarise(&frames, 120.0, "window")
}
