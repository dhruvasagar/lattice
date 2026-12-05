//! Compilation headerline — the compilation-mode-owned status bar
//! rendered as a sticky virtual row above the `*compilation*` buffer.
//!
//! Renders the build command with a state icon leading and a status
//! badge trailing. The command is double-quoted for readability and
//! emphasised in `command_fg` (warm yellow).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use lattice_cells::{Cell, Headerline, HeaderlineRow};

/// Shared state the compilation drain updates and the headerline
/// renderer reads.
#[derive(Debug, Clone, Default)]
pub struct CompilationHeadlineState {
    pub command: String,
    pub last_counts: Option<(usize, usize)>,
    pub running: bool,
    pub killed: bool,
    /// The command exited non-zero or could not be launched. What a run
    /// with no parsed diagnostics has to go on: `:!false` reports no
    /// errors and still did not succeed.
    pub failed: bool,
}

/// A `Headerline` impl backed by `CompilationHeadlineState`.
///
/// Renders:
///   ` ⟳ "cargo build --release" … `          (running)
///   ` ✔ "cargo build --release" ok `         (finished clean)
///   ` ✗ "cargo build --release" 3e 2w `      (finished with errors)
///   ` ■ "cargo build --release" killed `     (explicitly killed)
pub struct CompilationHeaderline {
    state: Arc<std::sync::RwLock<CompilationHeadlineState>>,
    version: Arc<AtomicU64>,
    command_fg: u32,
    in_progress_fg: u32,
    success_fg: u32,
    failure_fg: u32,
    dim_fg: u32,
}

impl CompilationHeaderline {
    pub fn new(
        state: Arc<std::sync::RwLock<CompilationHeadlineState>>,
        version: Arc<AtomicU64>,
        command_fg: u32,
        in_progress_fg: u32,
        success_fg: u32,
        failure_fg: u32,
        dim_fg: u32,
    ) -> Self {
        Self {
            state,
            version,
            command_fg,
            in_progress_fg,
            success_fg,
            failure_fg,
            dim_fg,
        }
    }
}

/// The command as the headerline shows it: quoted, and for a script of
/// several lines its first line only, with how many more follow (dim). A
/// headerline is one row; a line break in it would end the row early.
fn shown_command(command: &str) -> (String, String) {
    let mut lines = command.lines().skip_while(|l| l.trim().is_empty());
    let first = lines.next().unwrap_or("");
    let more = lines.count();
    let more = match more {
        0 => String::new(),
        1 => " +1 line".to_string(),
        n => format!(" +{n} lines"),
    };
    (format!("\"{first}\""), more)
}

impl Headerline for CompilationHeaderline {
    fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    fn render(&self) -> Option<HeaderlineRow> {
        let state = self.state.read().ok()?;
        if state.command.is_empty() {
            return None;
        }
        let running = state.running;
        let killed = state.killed;
        let (errors, warnings) = state.last_counts.unwrap_or((0, 0));
        let has_errors = errors > 0;

        let (icon, icon_fg) = if running {
            ("\u{27f3}", self.in_progress_fg)
        } else if killed {
            ("\u{25a0}", self.failure_fg)
        } else if has_errors || state.failed {
            ("\u{2717}", self.failure_fg)
        } else {
            ("\u{2714}", self.success_fg)
        };

        let (quoted, more) = shown_command(&state.command);

        if has_errors && !running && !killed {
            // Per-count spans: error count in failure_fg, warning count in dim_fg.
            let mut parts: Vec<(String, u32)> = Vec::new();
            parts.push((format!(" {icon} "), icon_fg));
            parts.push((quoted, self.command_fg));
            parts.push((more, self.dim_fg));
            if errors > 0 {
                parts.push((format!(" {errors}e"), self.failure_fg));
            }
            if warnings > 0 {
                parts.push((format!(" {warnings}w"), self.dim_fg));
            }
            let cells: Arc<[Cell]> = parts
                .iter()
                .flat_map(|(s, fg)| s.chars().map(move |c| Cell::new(c as u32, *fg, 0, 0)))
                .collect::<Vec<_>>()
                .into();
            return Some(HeaderlineRow { cells, bg: None });
        }

        let status = if running {
            " \u{2026}"
        } else if killed {
            " killed"
        } else if state.failed {
            " failed"
        } else {
            " ok"
        };

        let text = format!(" {icon} {quoted}{more}{status}");
        let icon_len = icon.chars().count() + 2; // leading space + icon + trailing space
        let cmd_end = icon_len + quoted.chars().count();
        let cells = text
            .chars()
            .enumerate()
            .map(|(i, c)| {
                let fg = if i < icon_len {
                    icon_fg
                } else if i < cmd_end {
                    self.command_fg
                } else {
                    self.dim_fg
                };
                Cell::new(c as u32, fg, 0, 0)
            })
            .collect::<Vec<_>>()
            .into();
        Some(HeaderlineRow { cells, bg: None })
    }
}

/// Provider id tag for the compilation headerline so re-activations
/// can `unregister` / `register` idempotently.
pub const COMPILATION_HEADERLINE_PROVIDER_ID: u64 = 0x636f_6d70_686c_0300; // "comp-hl"

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::RwLock;

    fn state(
        cmd: &str,
        running: bool,
        killed: bool,
        counts: Option<(usize, usize)>,
    ) -> Arc<RwLock<CompilationHeadlineState>> {
        Arc::new(RwLock::new(CompilationHeadlineState {
            command: cmd.to_string(),
            last_counts: counts,
            running,
            killed,
            failed: false,
        }))
    }

    fn hl() -> CompilationHeaderline {
        CompilationHeaderline::new(
            Arc::new(RwLock::new(CompilationHeadlineState::default())),
            Arc::new(AtomicU64::new(1)),
            0xf9e2af, // command_fg (warm yellow)
            0x999999, // in_progress_fg (grey)
            0x44cc88, // success_fg (green)
            0xff4444, // failure_fg (red)
            0x888888, // dim_fg (muted)
        )
    }

    /// A script of several lines shows its first line and the count of the
    /// rest, all on the one row, and never a line break.
    #[test]
    fn a_script_shows_its_first_line_and_how_many_follow() {
        let h = CompilationHeaderline::new(
            state("cd /tmp\nls\nmake", false, false, None),
            Arc::new(AtomicU64::new(1)),
            0xf9e2af,
            0x999999,
            0x44cc88,
            0xff4444,
            0x888888,
        );
        let row = h.render().expect("headerline must render");
        let text: String = row
            .cells
            .iter()
            .map(|c| char::from_u32(c.codepoint).unwrap_or('?'))
            .collect();
        assert!(!text.contains('\n'), "{text:?}");
        assert!(text.contains("\"cd /tmp\" +2 lines"), "{text:?}");
        assert!(!text.contains("make"), "{text:?}");
        let one = super::shown_command("ls\nmake");
        assert_eq!(one, ("\"ls\"".to_string(), " +1 line".to_string()));
        // A blank first line is not the command worth naming.
        let blank_first = super::shown_command("\n\nls\nmake");
        assert_eq!(blank_first, ("\"ls\"".to_string(), " +1 line".to_string()));
    }

    #[test]
    fn empty_command_returns_none() {
        let h = hl();
        assert!(h.render().is_none(), "no headerline when command is empty");
    }

    #[test]
    fn running_shows_spinner_and_ellipsis() {
        let h = CompilationHeaderline::new(
            state("cargo build", true, false, None),
            Arc::new(AtomicU64::new(1)),
            0xf9e2af,
            0x999999,
            0x44cc88,
            0xff4444,
            0x888888,
        );
        let row = h.render().expect("headerline must render");
        let text: String = row
            .cells
            .iter()
            .map(|c| char::from_u32(c.codepoint).unwrap())
            .collect();
        assert!(text.contains('\u{27f3}'), "spinner icon \u{27f3} present");
        assert!(text.contains('"'), "command is quoted");
        assert!(text.contains("cargo build"), "command text present");
        assert!(text.contains('\u{2026}'), "ellipsis present");
    }

    #[test]
    fn finished_clean_shows_checkmark_and_ok() {
        let h = CompilationHeaderline::new(
            state("cargo build", false, false, Some((0, 0))),
            Arc::new(AtomicU64::new(1)),
            0xf9e2af,
            0x999999,
            0x44cc88,
            0xff4444,
            0x888888,
        );
        let row = h.render().expect("headerline must render");
        let text: String = row
            .cells
            .iter()
            .map(|c| char::from_u32(c.codepoint).unwrap())
            .collect();
        assert!(text.contains('\u{2714}'), "checkmark icon present");
        assert!(text.contains("ok"), "ok status present");
    }

    #[test]
    fn finished_errors_shows_counts() {
        let h = CompilationHeaderline::new(
            state("cargo build", false, false, Some((3, 2))),
            Arc::new(AtomicU64::new(1)),
            0xf9e2af,
            0x999999,
            0x44cc88,
            0xff4444,
            0x888888,
        );
        let row = h.render().expect("headerline must render");
        let text: String = row
            .cells
            .iter()
            .map(|c| char::from_u32(c.codepoint).unwrap())
            .collect();
        assert!(text.contains('\u{2717}'), "cross icon present");
        assert!(text.contains("3e"), "error count present");
        assert!(text.contains("2w"), "warning count present");
    }

    #[test]
    fn killed_shows_square_and_killed_text() {
        let h = CompilationHeaderline::new(
            state("cargo build", false, true, Some((0, 0))),
            Arc::new(AtomicU64::new(1)),
            0xf9e2af,
            0x999999,
            0x44cc88,
            0xff4444,
            0x888888,
        );
        let row = h.render().expect("headerline must render");
        let text: String = row
            .cells
            .iter()
            .map(|c| char::from_u32(c.codepoint).unwrap())
            .collect();
        assert!(text.contains('\u{25a0}'), "square icon present");
        assert!(text.contains("killed"), "killed text present");
    }
}
