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

    /// The headerline's words for `text` and the last `:w`'s `failures`.
    pub fn headline(&self, text: &str, failures: &[Failure]) -> String {
        let state = match view::resolve(&self.view_name, &self.config, &self.modes.load()) {
            Err(_) => "this view no longer exists".to_string(),
            Ok(view) => {
                let report = apply::check(text, &view);
                let changed = report.changes.len();
                if report.failures.iter().any(|f| f.key.is_none()) {
                    "the text is not TOML".to_string()
                } else if changed == 0 {
                    "no changes".to_string()
                } else {
                    format!("{changed} changed · :w applies")
                }
            }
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
        let mut rows = vec![VirtualRow {
            media: None,
            anchor_line: 0,
            position: AnchorPosition::Above,
            cells: cells(&self.headline(&text, &failures), 0),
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
                cells: cells(&format!("  ✗ not applied: {}", failure.message), fg),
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
