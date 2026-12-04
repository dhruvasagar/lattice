//! The rows a view shows beside its text: the headerline, and under each line
//! the last `:w` refused, why.
//!
//! One [`ViewRows`] per open view, registered as a virtual-row provider when
//! `customize-mode` activates on it and removed when it deactivates. The
//! provider runs on the virtual-rows worker, off the UI thread, and reads the
//! view's text from its document snapshot, so counting the changes the text
//! asks for costs the keystroke nothing.
//!
//! **Nothing here appears or disappears as you type.** A row that came and
//! went per keystroke would move every line below it, and only the edited
//! line may change on a keystroke. So the headerline is always shown (only its
//! words change), and a refusal row stays under its key until the next `:w`
//! replaces it, moving with the key's line as lines are added above it.
//!
//! The same check is what `:w` would refuse now, before it is run: the lines
//! it fails on are kept in the view's [`ViewMarks`] for the mode's gutter
//! signs, which mark a line without moving any, and the headerline names the
//! first problem. Computed here, once per text version on the worker, so the
//! gutter's per-frame read is a copy of a short list.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use lattice_cells::{
    AnchorPosition, Cell, ProviderId, VirtualRow, VirtualRowKind, VirtualRowProvider,
};
use lattice_config::{ConfigRegistry, ConfigValue};
use lattice_theme::{ElementName, ThemeRegistryHandle};

use super::apply::{self, Failure, key_of_line};
use super::view;
use crate::registry::ModeRegistryHandle;

/// The id every view's provider registers under, one per buffer.
pub const PROVIDER_ID: ProviderId = 0x6375_7374_6f6d_697a; // "customiz"

/// Used when the theme has no colour for `diagnostic.error`.
const FALLBACK_ERROR_FG: u32 = 0xff5555;

/// What a view's last `:w` left behind: the lines it refused, shared by the
/// `:w` handler that writes them and the provider that shows them, and the
/// values it applied, which the refresh after its `:set`s checks landed.
#[derive(Default)]
pub struct ViewMarks {
    failures: RwLock<Vec<Failure>>,
    live: RwLock<Arc<[u32]>>,
    applied: RwLock<Option<Vec<(String, ConfigValue)>>>,
    version: AtomicU64,
}

impl ViewMarks {
    /// Replace the refusals with those of a new `:w` (empty after one that
    /// applied).
    pub fn set_failures(&self, failures: Vec<Failure>) {
        if let Ok(mut held) = self.failures.write() {
            *held = failures;
        }
        self.touch();
    }

    /// The values a `:w` is applying, for the refresh after its `:set`s to
    /// check.
    pub fn set_applied(&self, applied: Vec<(String, ConfigValue)>) {
        if let Ok(mut held) = self.applied.write() {
            *held = Some(applied);
        }
    }

    /// The values the last `:w` applied, once: `None` when the refresh was
    /// not one a `:w` asked for.
    pub fn take_applied(&self) -> Option<Vec<(String, ConfigValue)>> {
        self.applied.write().ok().and_then(|mut held| held.take())
    }

    /// The lines `:w` would refuse in the text as it was last checked.
    pub fn live(&self) -> Arc<[u32]> {
        self.live
            .read()
            .map(|lines| Arc::clone(&lines))
            .unwrap_or_else(|_| Arc::from([]))
    }

    fn set_live(&self, lines: Vec<u32>) {
        if let Ok(mut held) = self.live.write() {
            *held = Arc::from(lines);
        }
    }

    /// The refusals the last `:w` made.
    pub fn failures(&self) -> Vec<Failure> {
        self.failures.read().map(|f| f.clone()).unwrap_or_default()
    }

    /// Ask for the rows again although the text did not change: an option
    /// changed elsewhere, so the count of changes may have.
    pub fn touch(&self) {
        self.version.fetch_add(1, Ordering::Release);
    }

    fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }
}

/// The virtual-row provider of one open view.
pub struct ViewRows {
    view_name: String,
    document: Arc<dyn lattice_runtime::Document>,
    config: Arc<ConfigRegistry>,
    modes: ModeRegistryHandle,
    marks: Arc<ViewMarks>,
    theme: Option<ThemeRegistryHandle>,
}

impl std::fmt::Debug for ViewRows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewRows")
            .field("view", &self.view_name)
            .finish_non_exhaustive()
    }
}

impl ViewRows {
    /// The provider for the view `view_name`, shown in `document`.
    pub fn new(
        view_name: String,
        document: Arc<dyn lattice_runtime::Document>,
        config: Arc<ConfigRegistry>,
        modes: ModeRegistryHandle,
        marks: Arc<ViewMarks>,
        theme: Option<ThemeRegistryHandle>,
    ) -> Self {
        Self {
            view_name,
            document,
            config,
            modes,
            marks,
            theme,
        }
    }

    fn error_fg(&self) -> u32 {
        let Some(theme) = &self.theme else {
            return FALLBACK_ERROR_FG;
        };
        theme
            .id(&ElementName::from_static("diagnostic.error"))
            .and_then(|id| theme.resolved().get(id).fg)
            .map(|c| c.to_rgb_u32(0))
            .unwrap_or(FALLBACK_ERROR_FG)
    }

    /// What `:w` would make of `text` now; `None` when the view is gone.
    fn check(&self, text: &str) -> Option<apply::Report> {
        view::resolve(&self.view_name, &self.config, &self.modes.load())
            .ok()
            .map(|view| apply::check(text, &view))
    }
}

/// The headerline's words for what `:w` would make of the text now,
/// `report`, and the last `:w`'s `failures`. `all_marked`: every failure
/// in `report` found a line for its sign.
fn headline(report: Option<&apply::Report>, all_marked: bool, failures: &[Failure]) -> String {
    let state = match report {
        None => "this view no longer exists".to_string(),
        Some(report) => match report.failures.first() {
            Some(first) => {
                let message = one_line(&first.message);
                let what = match &first.key {
                    Some(key) => format!("`{key}`: {message}"),
                    None => message,
                };
                let more = report.failures.len() - 1;
                match (more, all_marked) {
                    (0, true) => format!("{what} (marked in the gutter)"),
                    (0, false) => what,
                    (_, true) => format!("{what} (and {more} more, marked in the gutter)"),
                    (_, false) => format!("{what} (and {more} more)"),
                }
            }
            None if report.changes.is_empty() => "no changes".to_string(),
            None => format!("{} changed · :w applies", report.changes.len()),
        },
    };
    if failures.is_empty() {
        format!(" {state} ")
    } else {
        format!(
            " {} not applied, marked under its line · {state} ",
            failures.len()
        )
    }
}

/// The line a refusal is shown under in `text`: its key's line, wherever that
/// is now. While the key itself is being edited, and for text that was not
/// TOML, the line `:w` refused, so the row never vanishes on a keystroke.
fn anchor(text: &str, failure: &Failure, last_line: u32) -> Option<u32> {
    let by_key = failure.key.as_ref().and_then(|key| {
        text.lines()
            .position(|line| key_of_line(line).as_deref() == Some(key.as_str()))
            .and_then(|i| u32::try_from(i).ok())
    });
    by_key.or_else(|| failure.line.map(|line| line.min(last_line)))
}

/// `message` on one row: an option's refusal can run over several lines.
fn one_line(message: &str) -> String {
    message.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn cells(text: &str, fg: u32) -> Arc<[Cell]> {
    text.chars()
        .map(|c| Cell::new(c as u32, fg, 0, 0))
        .collect()
}

impl VirtualRowProvider for ViewRows {
    fn id(&self) -> ProviderId {
        PROVIDER_ID
    }

    fn version(&self) -> u64 {
        let text_version = self.document.snapshot().text_version;
        let theme_version = self
            .theme
            .as_ref()
            .map(|t| t.resolved().version())
            .unwrap_or(0);
        self.marks.version().wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ text_version
            ^ theme_version.rotate_left(32)
    }

    fn collect(&self) -> Vec<VirtualRow> {
        let snapshot = self.document.snapshot();
        let text = snapshot.buffer.as_string();
        let failures = self.marks.failures();
        let last_line = snapshot.buffer.rope_line_count().saturating_sub(1);
        let report = self.check(&text);
        let live: Vec<u32> = report
            .iter()
            .flat_map(|r| &r.failures)
            .filter_map(|f| anchor(&text, f, last_line))
            .collect();
        let all_marked = report
            .as_ref()
            .is_none_or(|r| r.failures.len() == live.len());
        self.marks.set_live(live);
        let mut rows = vec![VirtualRow {
            media: None,
            anchor_line: 0,
            position: AnchorPosition::Above,
            cells: cells(&headline(report.as_ref(), all_marked, &failures), 0),
            height: 1,
            kind: VirtualRowKind::Sticky,
            bg: None,
            scales: None,
            gutter_line: None,
            gutter_fg: None,
        }];
        let fg = self.error_fg();
        for failure in &failures {
            let Some(line) = anchor(&text, failure, last_line) else {
                continue;
            };
            rows.push(VirtualRow {
                media: None,
                anchor_line: line,
                position: AnchorPosition::Below,
                cells: cells(
                    &format!("  ✗ not applied: {}", one_line(&failure.message)),
                    fg,
                ),
                height: 1,
                kind: VirtualRowKind::Annotation,
                bg: None,
                scales: None,
                gutter_line: None,
                gutter_fg: None,
            });
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(key: Option<&str>, message: &str) -> Failure {
        Failure {
            key: key.map(str::to_string),
            line: None,
            message: message.to_string(),
        }
    }

    #[test]
    fn the_headline_names_the_first_problem_on_one_line() {
        let report = apply::Report {
            changes: Vec::new(),
            failures: vec![
                refused(Some("a.b"), "not one of\n  x | y"),
                refused(None, "z"),
            ],
        };
        assert_eq!(
            headline(Some(&report), true, &[]),
            " `a.b`: not one of x | y (and 1 more, marked in the gutter) "
        );
    }

    #[test]
    fn the_headline_claims_no_mark_it_could_not_place() {
        let report = apply::Report {
            changes: Vec::new(),
            failures: vec![refused(Some("a.b"), "bad")],
        };
        assert_eq!(headline(Some(&report), false, &[]), " `a.b`: bad ");
        assert_eq!(headline(None, true, &[]), " this view no longer exists ");
    }
}
