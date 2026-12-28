//! PL8.H.2 — render a `Vec<PluginStatus>` (the loader's read model) into the
//! `*plugins*` buffer's text. Pure + presentation-only: the loader hands over
//! structured `PluginStatus` (typed capabilities + health), and the view owns
//! how it looks. No I/O, no allocation on any hot path (this runs off-thread on
//! mode activation / a crash re-render).

use lattice_plugin_host::{Capability, TrustTier};
use lattice_plugin_loader::{FailedLoad, PluginHealth, PluginStatus};

/// The synthetic buffer's user-facing name and the major mode that owns it.
pub const PLUGINS_BUFFER_NAME: &str = "*plugins*";
pub const PLUGINS_MODE_ID: &str = "plugins-mode";

/// Buffer lines the header occupies before the first plugin row: the title
/// (`# Plugins (N loaded)`), a blank line, and the column header — pinned by
/// `header_occupies_exactly_three_lines`.
///
/// Test-only now. The chords used to map `cursor.line - HEADER_LINES` into
/// the loaded list; they ask [`RenderedStatus::target_at`] instead, which
/// also knows the entries below the table, and the tests keep this to say
/// where the table starts.
#[cfg(test)]
pub const HEADER_LINES: usize = 3;

/// Short health label for the status column. Kept terse; the crash provenance
/// (which export trapped, and how) trails the row so the column stays narrow.
/// The SOURCE cell: where the plugin comes from, and the configuration file
/// that declared it, so a user with both `init.rs` and `lattice.toml` can tell
/// which one to edit.
fn source_cell(p: &PluginStatus) -> String {
    match p.declared_by {
        Some(by) => format!("{} ({})", p.source.label(), by.label()),
        None => p.source.label(),
    }
}

fn health_label(health: &PluginHealth) -> &'static str {
    match health {
        PluginHealth::Healthy => "ok",
        PluginHealth::Quarantined { .. } => "quarantined",
    }
}

/// The trust tier as the wire word used in the manifest / `:plugin-load` docs.
fn tier_label(tier: TrustTier) -> &'static str {
    match tier {
        TrustTier::Bundled => "bundled",
        TrustTier::UserInstalled => "user-installed",
    }
}

/// The CAPABILITIES column as a list, one entry per buffer line: granted
/// capabilities in wire form (`Capability`'s `Display`), then each denied one
/// marked `(denied)`, then the crash provenance of a quarantined plugin
/// (`[trap: <kind> in <func>]`). An empty grant renders as `—` so the column
/// never looks blank by accident.
///
/// A list rather than a comma-joined cell because the joined cell was the one
/// that wrapped: a plugin with option-bound grants (org asks for several) ran far
/// past the window, and soft wrap folded it back to column 0, under the NAME
/// of the row below. One entry per line keeps every line short and each
/// grant readable on its own, at any window width.
///
/// A grant that follows an option is shown resolved — the path it gave
/// and the option that decides it (`fs:write ~/notes (org.directory)`, or
/// `(org.directory, default)` while the user has not set it) — because the
/// `{org.directory|~/org}` template says what the plugin *asked*, not what it
/// can touch.
fn caps_lines(p: &PluginStatus) -> Vec<(String, Option<lattice_cells::Style>)> {
    let option_bound = &p.option_bound;
    let show = |c: &Capability| match c {
        Capability::FsReadOption(op) | Capability::FsWriteOption(op) => {
            let kind = if matches!(c, Capability::FsWriteOption(_)) {
                "fs:write"
            } else {
                "fs:read"
            };
            match option_bound.iter().find(|g| g.option == op.option) {
                Some(g) => match &g.path {
                    Some(path) if g.from_default => format!(
                        "{kind} {} ({}, default)",
                        lattice_core::home::contract_tilde(path),
                        g.option
                    ),
                    Some(path) => format!(
                        "{kind} {} ({})",
                        lattice_core::home::contract_tilde(path),
                        g.option
                    ),
                    None => format!("{kind} — ({} not set)", g.option),
                },
                None => c.to_string(),
            }
        }
        Capability::FsReadConfig(within) | Capability::FsWriteConfig(within) => {
            let kind = if matches!(c, Capability::FsWriteConfig(_)) {
                "fs:write"
            } else {
                "fs:read"
            };
            match lattice_config::lattice_home() {
                Some(home) => format!(
                    "{kind} {}",
                    lattice_core::home::contract_tilde(&home.join(within))
                ),
                None => format!("{kind} <config>/{} (no config directory)", within.display()),
            }
        }
        Capability::FsReadProject(within) | Capability::FsWriteProject(within) => {
            let kind = if matches!(c, Capability::FsWriteProject(_)) {
                "fs:write"
            } else {
                "fs:read"
            };
            match &p.project_root {
                Some(root) => format!(
                    "{kind} {} (this project; the same in each)",
                    lattice_core::home::contract_tilde(&root.join(within))
                ),
                None => format!("{kind} <project>/{} (in no project now)", within.display()),
            }
        }
        _ => c.to_string(),
    };
    let mut lines: Vec<(String, Option<lattice_cells::Style>)> =
        p.granted.iter().map(|c| (show(c), None)).collect();
    if lines.is_empty() {
        lines.push(("—".to_string(), None));
    }
    // Withheld under the plugin's tier: worth a second look, not broken.
    lines.extend(p.denied.iter().map(|c| {
        (
            format!("{} (denied)", show(c)),
            Some(lattice_cells::Style::DiagnosticWarning),
        )
    }));
    if let PluginHealth::Quarantined { func, kind } = &p.health {
        lines.push((
            format!("[trap: {kind} in {func}]"),
            Some(lattice_cells::Style::DiagnosticError),
        ));
    }
    lines
}

/// Render the whole `*plugins*` buffer text from the current status snapshot.
/// Column widths adapt to the content (name + tier), so the table stays aligned
/// whether one plugin is loaded or fifty. The empty state is an explicit line,
/// not a bare header.
pub fn render_status(plugins: &[PluginStatus]) -> String {
    render_status_with_failures(plugins, &[])
}

/// WT.4: [`render_status`] plus a trailing section for plugins that tried to
/// load and could not.
///
/// **Trailing**, so the table — the part read most — keeps its place whatever
/// has failed. The entries are acted on like rows all the same: `b` and `r`
/// on one rebuild it or try its load again ([`RenderedStatus::targets`]). They
/// were once "a report, not a row you can act on", which left the user
/// looking at the plugin that needed rebuilding, in the view that has a
/// rebuild key, with no way to press it.
///
/// Why it exists at all: a plugin that failed to load is otherwise
/// indistinguishable from one that was never installed. That is precisely what
/// made the reported failure take a debugging session — org was absent, and
/// absent looks the same either way.
pub fn render_status_with_failures(plugins: &[PluginStatus], failed: &[FailedLoad]) -> String {
    render_status_full(plugins, failed, None)
}

/// [`render_status_with_failures`] with a bulk run's progress on the title
/// line.
///
/// **On the title line, and not a line of its own**, because the
/// interactivity layer maps `cursor.line - HEADER_LINES` into the plugin list:
/// an extra header row would silently put every chord on the wrong plugin, and
/// it would do so only while a bulk run was in flight — a bug that appears and
/// disappears. Widening a line the header already has costs the mapping
/// nothing.
///
/// This is the view-header surface the async-buffer rule asks for: a bulk run
/// says where it is in the buffer the user is looking at, not in the status
/// line and not as a notification.
pub fn render_status_full(
    plugins: &[PluginStatus],
    failed: &[FailedLoad],
    progress: Option<&str>,
) -> String {
    render_status_styled(plugins, failed, progress).text
}

/// The text **and** the per-line highlight spans, built together.
///
/// Two views of one construction, deliberately. The spans carry byte offsets
/// into the text, so computing them separately from a second pass over the
/// same data is how the two drift apart — a span that is correct for the text
/// the author had in mind and wrong for the text that shipped colours the
/// neighbouring column and nobody notices.
///
/// `spans[i]` styles line `i`. Lines with nothing to style carry an empty vec
/// rather than being absent, because the consumer indexes by line.
///
/// `targets[i]` names the plugin line `i` is about, for the lines that are
/// about one: its row in the table, and its entry — name line and every line
/// of the error under it — in either trailing section. It is the third view
/// of the same construction for the same reason the spans are the second: the
/// chords act on "the plugin on this line", and an answer worked out
/// separately from the text is one that drifts from it. It used to be
/// `cursor.line - HEADER_LINES` into the loaded list, which is right for the
/// table and reaches nothing below it — so the plugins that most needed `b`
/// and `r`, the ones that had failed to load, were the ones no key acted on.
pub struct RenderedStatus {
    pub text: String,
    pub spans: Vec<Vec<lattice_cells::StyledSpan>>,
    pub targets: Vec<Option<String>>,
}

impl RenderedStatus {
    /// The plugin line `line` is about, if it is about one.
    pub fn target_at(&self, line: usize) -> Option<&str> {
        self.targets.get(line)?.as_deref()
    }
}

/// One trailing section: its text, and the spans and targets of its lines.
type Section = (
    String,
    Vec<Vec<lattice_cells::StyledSpan>>,
    Vec<Option<String>>,
);

/// A cell written into a line, with the span covering its **content** and not
/// the padding that follows it — a span over trailing blanks would paint
/// whitespace between columns.
fn push_cell(
    line: &mut String,
    spans: &mut Vec<lattice_cells::StyledSpan>,
    text: &str,
    width: usize,
    style: Option<lattice_cells::Style>,
) {
    let start = line.len();
    line.push_str(text);
    if let Some(style) = style {
        spans.push(lattice_cells::StyledSpan {
            start,
            end: line.len(),
            style,
        });
    }
    // `{:<width$}` pads by char count; pad explicitly so the offsets recorded
    // above stay byte offsets regardless of what is in the cell.
    for _ in text.chars().count()..width {
        line.push(' ');
    }
}

/// `None` for a healthy plugin — deliberately.
///
/// Eleven rows reading `ok` do not need attention drawn to them; the one
/// reading `quarantined` does. Decorating the normal case spends the reader's
/// attention on the rows they do not have to act on, and leaves less contrast
/// for the row they do.
///
/// It also keeps the diff style family out of this view. `Style::DiffAdd`
/// resolves to `diff.add.text` (`spec().fg("green")`, foreground-only), so it
/// *should* have been safe — but a diff style on a non-diff surface invites
/// exactly the confusion it caused, and the styles that remain here
/// (`DiagnosticError`, `DiagnosticWarning`, `Comment`, `Type`, `Constant`)
/// are all plain `fg`/`bold` specs.
fn health_style(health: &PluginHealth) -> Option<lattice_cells::Style> {
    match health {
        PluginHealth::Healthy => None,
        PluginHealth::Quarantined { .. } => Some(lattice_cells::Style::DiagnosticError),
    }
}

pub fn render_status_styled(
    plugins: &[PluginStatus],
    failed: &[FailedLoad],
    progress: Option<&str>,
) -> RenderedStatus {
    let note = progress.map(|p| format!(" — {p}")).unwrap_or_default();
    let mut out = format!("# Plugins ({} loaded){note}\n\n", plugins.len());
    let mut spans: Vec<Vec<lattice_cells::StyledSpan>> = vec![
        // The title reads as a heading, so it is styled as one.
        vec![lattice_cells::StyledSpan {
            start: 0,
            end: out.lines().next().map(str::len).unwrap_or(0),
            style: lattice_cells::Style::Heading1,
        }],
        Vec::new(),
    ];
    if plugins.is_empty() {
        out.push_str("No plugins are loaded. Load one with `:plugin-load <path>`.\n");
        spans.push(Vec::new());
        let mut targets = vec![None; spans.len()];
        let (text, fail_spans, fail_targets) = failures_section(failed);
        out.push_str(&text);
        spans.extend(fail_spans);
        targets.extend(fail_targets);
        return RenderedStatus {
            text: out,
            spans,
            targets,
        };
    }

    // Column widths: adapt name + tier to their content (health is fixed-vocab).
    let name_w = plugins
        .iter()
        .map(|p| p.name.len())
        .chain(std::iter::once("NAME".len()))
        .max()
        .unwrap_or(4);
    let version_w = plugins
        .iter()
        .map(|p| p.version.as_deref().unwrap_or("—").chars().count())
        .chain(std::iter::once("VERSION".len()))
        .max()
        .unwrap_or(7);
    let health_w = "quarantined".len();
    let tier_w = plugins
        .iter()
        .map(|p| tier_label(p.tier).len())
        .chain(std::iter::once("TIER".len()))
        .max()
        .unwrap_or(7);
    // SOURCE + BUILD sit between TIER and CAPABILITIES rather than at the
    // end because CAPABILITIES is the one variable-length column (a list
    // that runs onto lines of its own), so anything after it would not line
    // up down the table.
    let source_w = plugins
        .iter()
        .map(|p| source_cell(p).len())
        .chain(std::iter::once("SOURCE".len()))
        .max()
        .unwrap_or(6);
    let build_w = "build-failed".len();

    // The column header: dim, because it is scaffolding rather than content.
    let dim = lattice_cells::Style::Comment;
    let mut head = String::from("  ");
    let mut head_spans = Vec::new();
    push_cell(&mut head, &mut head_spans, "NAME", name_w, Some(dim));
    head.push_str("  ");
    push_cell(&mut head, &mut head_spans, "VERSION", version_w, Some(dim));
    head.push_str("  ");
    push_cell(&mut head, &mut head_spans, "HEALTH", health_w, Some(dim));
    head.push_str("  ");
    push_cell(&mut head, &mut head_spans, "TIER", tier_w, Some(dim));
    head.push_str("  ");
    push_cell(&mut head, &mut head_spans, "SOURCE", source_w, Some(dim));
    head.push_str("  ");
    push_cell(&mut head, &mut head_spans, "BUILD", build_w, Some(dim));
    head.push_str("  ");
    push_cell(&mut head, &mut head_spans, "CAPABILITIES", 0, Some(dim));
    out.push_str(&head);
    out.push('\n');
    spans.push(head_spans);
    let mut targets: Vec<Option<String>> = vec![None; spans.len()];

    for p in plugins {
        let mut line = String::from("  ");
        let mut row_spans = Vec::new();
        // The name identifies the row — the one cell a reader scans for.
        push_cell(
            &mut line,
            &mut row_spans,
            &p.name,
            name_w,
            Some(lattice_cells::Style::Type),
        );
        line.push_str("  ");
        match p.version.as_deref() {
            Some(version) => push_cell(&mut line, &mut row_spans, version, version_w, None),
            None => push_cell(&mut line, &mut row_spans, "—", version_w, Some(dim)),
        }
        line.push_str("  ");
        push_cell(
            &mut line,
            &mut row_spans,
            health_label(&p.health),
            health_w,
            health_style(&p.health),
        );
        line.push_str("  ");
        push_cell(
            &mut line,
            &mut row_spans,
            tier_label(p.tier),
            tier_w,
            // Bundled is the unremarkable default; user-installed is the row
            // a reader is more likely to be looking for.
            Some(match p.tier {
                TrustTier::Bundled => dim,
                TrustTier::UserInstalled => lattice_cells::Style::Constant,
            }),
        );
        line.push_str("  ");
        let source = source_cell(p);
        push_cell(&mut line, &mut row_spans, &source, source_w, Some(dim));
        line.push_str("  ");
        let build = p.build.label();
        push_cell(
            &mut line,
            &mut row_spans,
            build,
            build_w,
            // A failed build is the actionable state in this column.
            Some(if build.contains("failed") {
                lattice_cells::Style::DiagnosticWarning
            } else {
                dim
            }),
        );
        line.push_str("  ");
        // The capabilities are a list: the first entry ends the row's own
        // line, and each further one gets a line of its own, indented to the
        // column. Every one of those lines targets the plugin, so a chord
        // anywhere in the row acts on it.
        let caps_column = line.chars().count();
        let mut caps = caps_lines(p).into_iter();
        let (first, style) = caps.next().unwrap_or_default();
        push_cell(&mut line, &mut row_spans, &first, 0, style);
        out.push_str(&line);
        out.push('\n');
        spans.push(row_spans);
        targets.push(Some(p.name.clone()));
        for (entry, style) in caps {
            let mut more = " ".repeat(caps_column);
            let mut more_spans = Vec::new();
            push_cell(&mut more, &mut more_spans, &entry, 0, style);
            out.push_str(&more);
            out.push('\n');
            spans.push(more_spans);
            targets.push(Some(p.name.clone()));
        }
    }

    // Both sections build their own spans, index-aligned with their own
    // lines, and both trail the table — see `render_status_with_failures`.
    let (build_failures, build_spans, build_targets) = build_failures_section(plugins);
    out.push_str(&build_failures);
    spans.extend(build_spans);
    targets.extend(build_targets);
    let (failures, fail_spans, fail_targets) = failures_section(failed);
    out.push_str(&failures);
    spans.extend(fail_spans);
    targets.extend(fail_targets);
    RenderedStatus {
        text: out,
        spans,
        targets,
    }
}

/// How far a reason is indented under the entry it explains.
const DIAGNOSTIC_INDENT: &str = "      ";

/// Write an error — one line or a whole compiler report — under an entry.
///
/// **One buffer line per line of the error, each with its own span list.**
/// This used to be a single `format!("      {}\n", error)` and a single
/// `spans.push`. For a one-sentence load error that is right. For a build
/// failure the error is twenty lines of rustc output, so the text grew by
/// twenty lines and the span table by one: every line after it — including
/// the next entry's red name — was styled with the spans of a line nineteen
/// places above it. And only the first line was indented, so the report
/// started under its entry and then fell back to column 0, where it read as
/// a new top-level thing.
///
/// The reason keeps the default foreground wherever the highlighter has
/// nothing to say: it is the text the reader came for, and dimming it would
/// bury the useful half of the report. What the highlighter *does* mark is
/// what a terminal would have — the `error[E…]` header, the `-->` location,
/// the dim gutter, the carets — because a compiler report is laid out for the
/// eye and loses that layout when it is printed as plain text.
fn push_diagnostics(
    out: &mut String,
    spans: &mut Vec<Vec<lattice_cells::StyledSpan>>,
    error: &str,
) {
    let mut highlighter = lattice_compilation::DiagnosticHighlighter::new();
    let mut wrote_any = false;
    for line in error.lines() {
        wrote_any = true;
        let line = line.trim_end();
        if line.is_empty() {
            // No trailing whitespace on a blank line — and still a span row,
            // or everything below drifts by one.
            out.push('\n');
            spans.push(Vec::new());
            continue;
        }
        let shift = DIAGNOSTIC_INDENT.len();
        out.push_str(DIAGNOSTIC_INDENT);
        out.push_str(line);
        out.push('\n');
        spans.push(
            highlighter
                .line(line)
                .into_iter()
                .map(|s| lattice_cells::StyledSpan {
                    start: s.start + shift,
                    end: s.end + shift,
                    style: s.style,
                })
                .collect(),
        );
    }
    if !wrote_any {
        // An empty error is still an entry that failed; say so rather than
        // leave a name with nothing under it.
        out.push_str(DIAGNOSTIC_INDENT);
        out.push_str("(no error message was recorded)\n");
        spans.push(Vec::new());
    }
}

/// The "build failed" block: plugins that are **loaded and running**, on an
/// older artifact, because their latest build did not compile.
///
/// Separate from "failed to load" because it is a different situation with a
/// different urgency. Those plugins are absent. These are present and
/// working — on the code from before the edit — which is exactly why the
/// failure is easy to miss: nothing is broken, the change simply did not
/// take. The row's `build-failed` cell says that much; this says why, so the
/// answer is on the same screen as the verdict instead of in `*messages*`,
/// behind whatever has been logged since.
fn build_failures_section(plugins: &[PluginStatus]) -> Section {
    let broken: Vec<(&str, &str)> = plugins
        .iter()
        .filter_map(|p| Some((p.name.as_str(), p.build_error.as_deref()?)))
        .collect();
    if broken.is_empty() {
        return (String::new(), Vec::new(), Vec::new());
    }
    let warn = lattice_cells::Style::DiagnosticWarning;
    let dim = lattice_cells::Style::Comment;
    let mut out = String::new();
    let mut spans: Vec<Vec<lattice_cells::StyledSpan>> = Vec::new();

    let heading = format!("## Build failed ({})", broken.len());
    out.push('\n');
    spans.push(Vec::new());
    out.push_str(&heading);
    out.push('\n');
    spans.push(vec![lattice_cells::StyledSpan {
        start: 0,
        end: heading.len(),
        style: lattice_cells::Style::Heading2,
    }]);
    out.push('\n');
    spans.push(Vec::new());

    let mut targets: Vec<Option<String>> = vec![None; spans.len()];
    for (name, error) in broken {
        // Warning, not error: the plugin works. The colour separates "your
        // edit did not take" from "this plugin is gone" at a glance.
        let mut line = String::from("  ");
        let name_at = line.len();
        line.push_str(name);
        let mut row = vec![lattice_cells::StyledSpan {
            start: name_at,
            end: line.len(),
            style: warn,
        }];
        line.push_str("  ");
        let note_at = line.len();
        line.push_str("still running its previous build");
        row.push(lattice_cells::StyledSpan {
            start: note_at,
            end: line.len(),
            style: dim,
        });
        out.push_str(&line);
        out.push('\n');
        spans.push(row);
        push_diagnostics(&mut out, &mut spans, error);
        // The name line and the whole report under it: a cursor anywhere in
        // a twenty-line compiler error is still on that plugin.
        targets.resize(spans.len(), Some(name.to_string()));
    }

    let hint =
        "Fix the error, then `b` on the plugin's row (or `:reload-config` for init) rebuilds it.";
    out.push('\n');
    spans.push(Vec::new());
    out.push_str(hint);
    out.push('\n');
    spans.push(vec![lattice_cells::StyledSpan {
        start: 0,
        end: hint.len(),
        style: dim,
    }]);
    targets.resize(spans.len(), None);
    (out, spans, targets)
}

/// The trailing "failed to load" block, empty when nothing failed.
///
/// One entry over two lines — name and directory, then the reason indented
/// under it — rather than a table column. A load error is a sentence (a wasm
/// trap, a missing import, a manifest complaint), and squeezing sentences into a
/// fixed-width cell is how the useful half gets truncated away.
fn failures_section(failed: &[FailedLoad]) -> Section {
    if failed.is_empty() {
        return (String::new(), Vec::new(), Vec::new());
    }
    let err = lattice_cells::Style::DiagnosticError;
    let dim = lattice_cells::Style::Comment;
    let mut out = String::new();
    let mut spans: Vec<Vec<lattice_cells::StyledSpan>> = Vec::new();

    let heading = format!("## Failed to load ({})", failed.len());
    out.push('\n');
    spans.push(Vec::new()); // the blank line before the heading
    out.push_str(&heading);
    out.push('\n');
    spans.push(vec![lattice_cells::StyledSpan {
        start: 0,
        end: heading.len(),
        style: lattice_cells::Style::Heading2,
    }]);
    out.push('\n');
    spans.push(Vec::new());

    let mut targets: Vec<Option<String>> = vec![None; spans.len()];
    for f in failed {
        // The NAME carries the error colour: these plugins have no row in the
        // table above, so this line is the only place they exist, and the
        // header's `N failed to load` count is pointing here.
        let mut line = String::from("  ");
        let mut row = Vec::new();
        let name_at = line.len();
        line.push_str(&f.name);
        row.push(lattice_cells::StyledSpan {
            start: name_at,
            end: line.len(),
            style: err,
        });
        line.push_str("  (");
        let dir_at = line.len();
        line.push_str(&f.dir.display().to_string());
        row.push(lattice_cells::StyledSpan {
            start: dir_at,
            end: line.len(),
            style: dim,
        });
        line.push(')');
        out.push_str(&line);
        out.push('\n');
        spans.push(row);

        push_diagnostics(&mut out, &mut spans, &f.error);
        targets.resize(spans.len(), Some(f.name.clone()));
    }

    let hint = "On an entry: `b` rebuilds it and loads it, `r` tries the load again. \
                If the plugin API changed, run `lattice --wit-sync` first.";
    out.push('\n');
    spans.push(Vec::new());
    out.push_str(hint);
    out.push('\n');
    spans.push(vec![lattice_cells::StyledSpan {
        start: 0,
        end: hint.len(),
        style: dim,
    }]);
    targets.resize(spans.len(), None);
    (out, spans, targets)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use lattice_plugin_loader::{BuildState, SourceRecord};

    fn status(name: &str, tier: TrustTier, health: PluginHealth) -> PluginStatus {
        PluginStatus {
            id: 1,
            name: name.to_string(),
            tier,
            granted: vec![],
            denied: vec![],
            option_bound: vec![],
            project_root: None,
            health,
            source: SourceRecord::Unknown,
            declared_by: None,
            build: BuildState::NotBuilt,
            build_error: None,
            version: None,
        }
    }

    /// A row with a known source + build state, for the PM.8a column tests.
    fn sourced(name: &str, source: SourceRecord, build: BuildState) -> PluginStatus {
        PluginStatus {
            source,
            build,
            ..status(name, TrustTier::UserInstalled, PluginHealth::Healthy)
        }
    }

    const RUSTC_REPORT: &str = "cargo build failed (exit status: 101)\n\
        error[E0063]: missing field `minor_modes` in initializer of `EventFilter`\n  \
        --> src/lib.rs:43:14\n   |\n\
        43 |             &EventFilter {\n   \
        |              ^^^^^^^^^^^ missing `minor_modes`\n\n\
        error: could not compile `lattice-init` (lib) due to 1 previous error";

    /// What each line's spans actually colour, for a rendered view.
    fn coloured(r: &RenderedStatus) -> Vec<Vec<(String, lattice_cells::Style)>> {
        r.text
            .lines()
            .zip(&r.spans)
            .map(|(line, spans)| {
                spans
                    .iter()
                    .map(|s| (line[s.start..s.end].to_string(), s.style))
                    .collect()
            })
            .collect()
    }

    /// The regression this pins: a multi-line error was written as one
    /// `format!` and ONE span row, so the text grew by N lines and the span
    /// table by one. Everything below was styled with the spans of a line
    /// N-1 places above it.
    #[test]
    fn a_multi_line_error_keeps_one_span_row_per_line() {
        let r = render_status_styled(
            &[status("ok", TrustTier::Bundled, PluginHealth::Healthy)],
            &[failure("init", RUSTC_REPORT), failure("zzz", "one line")],
            None,
        );
        assert_eq!(
            r.text.lines().count(),
            r.spans.len(),
            "every line needs its own span row:\n{}",
            r.text
        );
        // …and the SECOND entry's name is still the thing coloured as an
        // error on its own line, which is what drifted.
        let lines: Vec<&str> = r.text.lines().collect();
        let zzz = lines.iter().position(|l| l.starts_with("  zzz")).unwrap();
        assert_eq!(
            coloured(&r)[zzz][0],
            ("zzz".to_string(), lattice_cells::Style::DiagnosticError)
        );
    }

    #[test]
    fn every_line_of_a_compiler_report_is_indented_under_its_entry() {
        let out = render_status_with_failures(&[], &[failure("init", RUSTC_REPORT)]);
        let at = out.lines().position(|l| l.starts_with("  init")).unwrap();
        let report: Vec<&str> = out
            .lines()
            .skip(at + 1)
            .take(RUSTC_REPORT.lines().count())
            .collect();
        for line in &report {
            assert!(
                line.is_empty() || line.starts_with(DIAGNOSTIC_INDENT),
                "fell back to column 0: {line:?}\n{out}"
            );
            assert_eq!(line.trim_end(), *line, "trailing whitespace: {line:?}");
        }
        // rustc's own alignment survives: the `-->` is still two columns in
        // from the report's edge, not flattened by a trim.
        assert!(
            report
                .iter()
                .any(|l| l.starts_with("        --> src/lib.rs:43:14"))
        );
    }

    #[test]
    fn a_compiler_report_is_highlighted_the_way_a_terminal_would() {
        use lattice_cells::Style;
        let r = render_status_styled(&[], &[failure("init", RUSTC_REPORT)], None);
        let all: Vec<(String, Style)> = coloured(&r).into_iter().flatten().collect();
        let has = |text: &str, style: Style| all.contains(&(text.to_string(), style));
        assert!(has("error[E0063]", Style::DiagnosticError), "{all:?}");
        assert!(has("src/lib.rs:43:14", Style::Link), "{all:?}");
        assert!(has("43 |", Style::Comment), "{all:?}");
        assert!(
            has("^^^^^^^^^^^ missing `minor_modes`", Style::DiagnosticError),
            "{all:?}"
        );
    }

    /// A plugin running its previous artifact is NOT in "failed to load" —
    /// it loaded. Before this section its row said `build-failed` and the
    /// reason was nowhere in the view.
    #[test]
    fn a_loaded_plugin_whose_build_failed_shows_why() {
        let stale = PluginStatus {
            build: BuildState::Failed,
            build_error: Some(RUSTC_REPORT.to_string()),
            ..status("init", TrustTier::Bundled, PluginHealth::Healthy)
        };
        let r = render_status_styled(&[stale], &[], None);
        assert!(r.text.contains("## Build failed (1)"), "{}", r.text);
        assert!(r.text.contains("still running its previous build"));
        assert!(r.text.contains("error[E0063]"));
        assert!(
            !r.text.contains("Failed to load"),
            "it did load: {}",
            r.text
        );
        assert_eq!(r.text.lines().count(), r.spans.len());
        // Warning, not error: it works, the edit just did not take.
        let lines: Vec<&str> = r.text.lines().collect();
        let entry = lines.iter().rposition(|l| l.starts_with("  init")).unwrap();
        assert_eq!(
            coloured(&r)[entry][0],
            ("init".to_string(), lattice_cells::Style::DiagnosticWarning)
        );
        // The table row is still where the chords expect it.
        assert!(lines[HEADER_LINES].contains("init"));
    }

    #[test]
    fn no_build_failure_no_section() {
        let out = render_status(&[status("ok", TrustTier::Bundled, PluginHealth::Healthy)]);
        assert!(!out.contains("Build failed"), "{out}");
    }

    /// The span must select exactly the cell's text. An off-by-one here
    /// colours the gap or the neighbouring column and still looks plausible,
    /// which is why this slices the line by the span rather than checking the
    /// style alone.
    #[test]
    fn a_health_span_selects_exactly_the_health_cell() {
        let plugins = vec![
            status("auto-pair", TrustTier::Bundled, PluginHealth::Healthy),
            status(
                "broken",
                TrustTier::UserInstalled,
                PluginHealth::Quarantined {
                    func: "on-key".into(),
                    kind: "unreachable".into(),
                },
            ),
        ];
        let r = render_status_styled(&plugins, &[], None);
        let lines: Vec<&str> = r.text.lines().collect();

        // The quarantined row's health cell is styled, and the span selects
        // exactly that word.
        let span = r.spans[HEADER_LINES + 1]
            .iter()
            .find(|s| s.style == lattice_cells::Style::DiagnosticError)
            .expect("a quarantined plugin's health cell is styled");
        assert_eq!(
            &lines[HEADER_LINES + 1][span.start..span.end],
            "quarantined",
            "the span must cover the health text and nothing else"
        );

        // The healthy row's is NOT. Nothing on that line may claim the health
        // column — decorating the normal case is what this asserts against.
        //
        // The column offset comes from the HEADER's own HEALTH span rather
        // than from `find("ok")`, which would match inside a plugin name like
        // `tokenizer` and quietly test the wrong column.
        let header_line = lines[HEADER_LINES - 1];
        let health_at = r.spans[HEADER_LINES - 1]
            .iter()
            .map(|s| s.start)
            .find(|&start| header_line[start..].starts_with("HEALTH"))
            .expect("the column header has a HEALTH span");
        assert!(
            !r.spans[HEADER_LINES]
                .iter()
                .any(|s| s.start <= health_at && health_at < s.end),
            "a healthy plugin's health cell carries no span: {:?}",
            r.spans[HEADER_LINES]
        );
    }

    #[test]
    fn a_name_span_selects_exactly_the_name() {
        let plugins = vec![status(
            "treesitter-context",
            TrustTier::Bundled,
            PluginHealth::Healthy,
        )];
        let r = render_status_styled(&plugins, &[], None);
        let line = r.text.lines().nth(HEADER_LINES).unwrap();
        let span = r.spans[HEADER_LINES]
            .iter()
            .find(|s| s.style == lattice_cells::Style::Type)
            .unwrap();
        assert_eq!(&line[span.start..span.end], "treesitter-context");
    }

    /// The consumer indexes spans by line, so a short `spans` silently drops
    /// the styling of every line past its end.
    #[test]
    fn spans_are_index_aligned_with_the_text_lines() {
        let plugins = vec![
            status("a", TrustTier::Bundled, PluginHealth::Healthy),
            status("b", TrustTier::UserInstalled, PluginHealth::Healthy),
        ];
        let r = render_status_styled(&plugins, &[], None);
        assert_eq!(
            r.spans.len(),
            r.text.lines().count(),
            "one span vec per line, empty where there is nothing to style"
        );
    }

    #[test]
    fn the_styled_render_and_the_text_render_agree() {
        // `render_status_full` delegates, so the two can never diverge — this
        // pins that it still does rather than growing a second formatter.
        let plugins = vec![status("a", TrustTier::Bundled, PluginHealth::Healthy)];
        assert_eq!(
            render_status_full(&plugins, &[], None),
            render_status_styled(&plugins, &[], None).text
        );
    }

    #[test]
    fn the_source_and_build_columns_render_their_labels() {
        let out = render_status(&[
            sourced(
                "from-git",
                SourceRecord::Git {
                    url: "https://example.invalid/p.git".into(),
                    rev: Some("abc1234def".into()),
                },
                BuildState::Stale,
            ),
            sourced("shipped", SourceRecord::Bundled, BuildState::NotBuilt),
        ]);
        assert!(out.contains("SOURCE"), "the header names the column: {out}");
        assert!(out.contains("BUILD"));
        assert!(out.contains("git@abc1234"), "short rev in the cell: {out}");
        assert!(out.contains("stale"));
        assert!(out.contains("bundled"));
    }

    /// With two configuration files, the row says which one to edit.
    #[test]
    fn the_source_cell_names_the_file_that_declared_the_plugin() {
        let release = SourceRecord::Release {
            repo: "owner/org".into(),
            version: "v0.2.0".into(),
            sha256: None,
            api: "0.7.0".into(),
            latest: false,
        };
        let declared = |name: &str, by| PluginStatus {
            declared_by: Some(by),
            ..sourced(name, release.clone(), BuildState::NotBuilt)
        };
        let out = render_status(&[
            declared("from-toml", lattice_plugin_loader::DeclaredBy::LatticeToml),
            declared("from-init", lattice_plugin_loader::DeclaredBy::InitRs),
            sourced("shipped", SourceRecord::Bundled, BuildState::NotBuilt),
        ]);
        let line = |name: &str| out.lines().find(|l| l.contains(name)).unwrap().to_string();
        assert!(
            line("from-toml").contains("release owner/org@v0.2.0 (lattice.toml)"),
            "{out}"
        );
        assert!(line("from-init").contains("(init.rs)"), "{out}");
        let shipped = line("shipped");
        assert!(shipped.contains("bundled"), "{out}");
        assert!(
            !shipped.contains("(init.rs)") && !shipped.contains("(lattice.toml)"),
            "{out}"
        );
    }

    /// An entry `lattice.toml` could not accept is listed with the file to
    /// fix and the parser's reason, since it never became a plugin to show
    /// in the table.
    #[test]
    fn a_rejected_lattice_toml_entry_is_a_failure_row_naming_the_file() {
        let rejected = FailedLoad {
            name: "org".to_string(),
            dir: std::path::PathBuf::from("/home/u/.config/lattice/lattice.toml"),
            tier: TrustTier::UserInstalled,
            error: "`plugins.org`: `git` is not a release source; declare it in init.rs"
                .to_string(),
        };
        let out = render_status_with_failures(&[], &[rejected]);
        let row = out.lines().find(|l| l.contains("org")).unwrap();
        assert!(row.contains("lattice.toml"), "{out}");
        assert!(out.contains("declare it in init.rs"), "{out}");
    }

    fn failure(name: &str, error: &str) -> FailedLoad {
        FailedLoad {
            name: name.to_string(),
            dir: std::path::PathBuf::from(format!("/plugins/{name}")),
            tier: TrustTier::UserInstalled,
            error: error.to_string(),
        }
    }

    /// A plugin that failed to load is the most actionable row in the view —
    /// it has no entry in the table at all, so this line is the only place it
    /// exists. It shows in the error colour, and the span selects exactly the
    /// name rather than bleeding into the directory beside it.
    #[test]
    fn a_failed_plugins_name_is_shown_in_the_error_colour() {
        let r = render_status_styled(
            &[status("fine", TrustTier::Bundled, PluginHealth::Healthy)],
            &[failure("org", "unknown import `logging`")],
            None,
        );
        let lines: Vec<&str> = r.text.lines().collect();
        let (i, span) = lines
            .iter()
            .enumerate()
            .find_map(|(i, _)| {
                r.spans
                    .get(i)?
                    .iter()
                    .find(|s| s.style == lattice_cells::Style::DiagnosticError)
                    .map(|s| (i, *s))
            })
            .expect("the failed plugin's name carries an error span");
        assert_eq!(
            &lines[i][span.start..span.end],
            "org",
            "the span covers the name and not the directory after it"
        );
    }

    /// The failures section builds its own spans by hand, so its alignment is
    /// the easiest thing on this path to get wrong by one — and a misalignment
    /// silently styles a neighbouring line.
    #[test]
    fn spans_stay_index_aligned_when_a_plugin_failed_to_load() {
        let r = render_status_styled(
            &[status("fine", TrustTier::Bundled, PluginHealth::Healthy)],
            &[
                failure("org", "unknown import `logging`"),
                failure("other", "manifest missing `id`"),
            ],
            None,
        );
        assert_eq!(
            r.spans.len(),
            r.text.lines().count(),
            "one span vec per line, failures included"
        );
    }

    /// What the chords act on. Every line of an entry — the name and the whole
    /// report under it — is that plugin, in either trailing section; a line
    /// that is about no plugin is about none. Indexing the loaded list by
    /// cursor line, which is what this replaced, got the first of those right
    /// and silently no-op'd on the rest.
    #[test]
    fn every_line_of_an_entry_targets_its_plugin_and_no_other_line_targets_one() {
        let stale = PluginStatus {
            build: BuildState::Failed,
            build_error: Some("error[E0432]: unresolved import\n --> src/lib.rs:3:5".to_string()),
            ..status("init", TrustTier::Bundled, PluginHealth::Healthy)
        };
        let r = render_status_styled(
            &[
                stale,
                status("zed", TrustTier::Bundled, PluginHealth::Healthy),
            ],
            &[
                failure(
                    "org",
                    "cargo build failed\n\nerror: could not compile `org`",
                ),
                failure("other", "manifest missing `id`"),
            ],
            None,
        );
        let lines: Vec<&str> = r.text.lines().collect();
        assert_eq!(r.targets.len(), lines.len(), "one target slot per line");

        let mut section = "table";
        let mut seen: Vec<(&str, &str)> = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            if line.starts_with("## Build failed") {
                section = "build";
            } else if line.starts_with("## Failed to load") {
                section = "load";
            }
            let target = r.target_at(i);
            // Headings, blanks between sections, the column header, the hints:
            // nothing at column 0 or 2-with-a-capital is a plugin's line.
            if i < HEADER_LINES
                || line.starts_with('#')
                || line.starts_with(|c: char| c.is_alphabetic())
            {
                assert_eq!(target, None, "line {i} `{line}` is about no plugin");
            }
            if let Some(name) = target {
                seen.push((section, name));
            }
        }
        seen.dedup();
        assert_eq!(
            seen,
            vec![
                ("table", "init"),
                ("table", "zed"),
                ("build", "init"),
                ("load", "org"),
                ("load", "other"),
            ],
            "{}",
            r.text
        );

        // The report under a failed plugin, including the blank line inside
        // it: a cursor parked on the compiler error is still on `org`.
        let org_at = lines
            .iter()
            .position(|l| l.trim_start().starts_with("org  ("))
            .unwrap();
        for (i, line) in lines.iter().enumerate().skip(org_at).take(4) {
            assert_eq!(r.target_at(i), Some("org"), "line {i} `{line}`");
        }
        assert_eq!(r.target_at(org_at + 4), Some("other"));
        assert_eq!(r.target_at(lines.len() + 10), None, "past the end");
    }

    /// With nothing loaded there is no table, and the entries are all there
    /// is — the state a broken `init.rs` leaves the view in.
    #[test]
    fn a_failed_plugin_is_targetable_when_nothing_at_all_loaded() {
        let r = render_status_styled(&[], &[failure("init", "one line")], None);
        assert_eq!(r.targets.len(), r.text.lines().count());
        let at = r
            .text
            .lines()
            .position(|l| l.trim_start().starts_with("init  ("))
            .unwrap();
        assert_eq!(r.target_at(at), Some("init"));
        assert_eq!(r.target_at(at + 1), Some("init"), "its reason");
        assert_eq!(r.target_at(0), None);
    }

    /// WT.4: the whole point. A plugin that failed to load must be visibly
    /// *present and broken*, not absent — absent is indistinguishable from
    /// never-installed, which is what made the reported failure invisible.
    #[test]
    fn a_failed_plugin_is_named_with_its_reason_and_its_directory() {
        let out = render_status_with_failures(
            &[status("fine", TrustTier::Bundled, PluginHealth::Healthy)],
            &[failure(
                "org",
                "plugin runtime error: unknown import `logging`",
            )],
        );
        assert!(out.contains("Failed to load (1)"), "{out}");
        assert!(out.contains("org"), "the plugin is named: {out}");
        assert!(
            out.contains("unknown import `logging`"),
            "the reason survives in full: {out}"
        );
        assert!(
            out.contains("/plugins/org"),
            "and which copy on disk to go and look at: {out}"
        );
        assert!(out.contains("--wit-sync"), "with the repair to try: {out}");
    }

    /// The failures trail the table. The interactivity layer maps
    /// `cursor.line - HEADER_LINES` into the loaded list, so a section inserted
    /// above or between rows would silently put `u` / `r` / `b` on the wrong
    /// plugin.
    #[test]
    fn failures_render_after_every_loaded_row() {
        let out = render_status_with_failures(
            &[
                status("aaa", TrustTier::Bundled, PluginHealth::Healthy),
                status("zzz", TrustTier::Bundled, PluginHealth::Healthy),
            ],
            &[failure("broken", "nope")],
        );
        let lines: Vec<&str> = out.lines().collect();
        let last_row = lines.iter().rposition(|l| l.contains("zzz")).unwrap();
        let section = lines
            .iter()
            .position(|l| l.contains("Failed to load"))
            .unwrap();
        assert!(section > last_row, "failures come last:\n{out}");
        assert!(
            lines[HEADER_LINES].contains("aaa"),
            "and the first row still lands at HEADER_LINES: {out}"
        );
    }

    /// Nothing failed, nothing said. A permanent empty "Failed to load (0)"
    /// heading would train the eye to skip the section that matters.
    #[test]
    fn no_failures_renders_no_section() {
        let out = render_status_with_failures(
            &[status("fine", TrustTier::Bundled, PluginHealth::Healthy)],
            &[],
        );
        assert!(!out.contains("Failed to load"), "{out}");
        assert_eq!(
            out,
            render_status(&[status("fine", TrustTier::Bundled, PluginHealth::Healthy)]),
            "and it is byte-identical to the no-failures renderer"
        );
    }

    /// The empty-loaded-set case still reports failures — and this is the
    /// combination the reported failure actually produced: init.rs died, so
    /// nothing it required installed, so NOTHING was loaded. "No plugins are
    /// loaded" alone would have been true and useless.
    #[test]
    fn a_failure_shows_even_when_nothing_loaded() {
        let out = render_status_with_failures(&[], &[failure("init", "would not instantiate")]);
        assert!(out.contains("No plugins are loaded"), "{out}");
        assert!(out.contains("Failed to load (1)"), "{out}");
        assert!(out.contains("would not instantiate"), "{out}");
    }

    #[test]
    fn an_unknown_source_renders_a_dash_not_a_blank() {
        // A blank cell reads as a rendering bug; an em dash reads as "we do
        // not know", which is the truth for a hand-installed plugin.
        let out = render_status(&[sourced(
            "hand-installed",
            SourceRecord::Unknown,
            BuildState::NotBuilt,
        )]);
        let row = out
            .lines()
            .find(|l| l.contains("hand-installed"))
            .expect("row present");
        assert!(row.contains('—'), "got: {row:?}");
    }

    #[test]
    fn the_in_flight_states_render_distinctly() {
        // `building…` and `build-failed` are what a user sees after pressing
        // `b`; if either rendered as `—` the chord would look inert.
        let out = render_status(&[
            sourced(
                "busy",
                SourceRecord::Local("/x".into()),
                BuildState::Building,
            ),
            sourced(
                "broke",
                SourceRecord::Local("/y".into()),
                BuildState::Failed,
            ),
        ]);
        assert!(out.contains("building…"), "got: {out}");
        assert!(out.contains("build-failed"), "got: {out}");
    }

    #[test]
    fn capabilities_stay_last_so_the_table_stays_aligned() {
        // CAPABILITIES is the only variable-length cell (it trails a
        // `(denied: …)` note), so a column added after it would not line up.
        let out = render_status(&[sourced(
            "p",
            SourceRecord::Local("/x".into()),
            BuildState::Cached,
        )]);
        let header = out.lines().nth(2).expect("column header");
        let src_at = header.find("SOURCE").expect("SOURCE present");
        let build_at = header.find("BUILD").expect("BUILD present");
        let caps_at = header.find("CAPABILITIES").expect("CAPABILITIES present");
        assert!(src_at < build_at && build_at < caps_at, "got: {header:?}");
    }

    #[test]
    fn empty_state_is_explicit() {
        let out = render_status(&[]);
        assert!(out.contains("# Plugins (0 loaded)"));
        assert!(out.contains("No plugins are loaded"));
    }

    #[test]
    fn renders_a_row_per_plugin_with_health_and_tier() {
        let plugins = vec![
            status("fuzzy-finder", TrustTier::Bundled, PluginHealth::Healthy),
            status(
                "git-blame",
                TrustTier::UserInstalled,
                PluginHealth::Quarantined {
                    func: "on-event".into(),
                    kind: "fuel".into(),
                },
            ),
        ];
        let out = render_status(&plugins);
        assert!(out.contains("# Plugins (2 loaded)"));
        // Healthy row.
        assert!(out.contains("fuzzy-finder"));
        assert!(out.contains("bundled"));
        // Quarantined row shows the state AND the trap provenance suffix.
        let crashed_line = out
            .lines()
            .find(|l| l.contains("git-blame"))
            .expect("git-blame row present");
        assert!(crashed_line.contains("quarantined"));
        assert!(crashed_line.contains("user-installed"));
        // The trap provenance is the capabilities list's last entry, on a
        // line of its own under the row.
        let lines: Vec<&str> = out.lines().collect();
        let at = lines.iter().position(|l| l.contains("git-blame")).unwrap();
        assert!(lines[at + 1].trim() == "[trap: fuel in on-event]", "{out}");
    }

    #[test]
    fn capabilities_show_granted_and_denied() {
        let mut s = status(
            "cap-plugin",
            TrustTier::UserInstalled,
            PluginHealth::Healthy,
        );
        s.granted = vec![Capability::NetHttp("crates.io".into())];
        s.denied = vec![Capability::ProcSpawn];
        let out = render_status(&[s]);
        let lines: Vec<&str> = out.lines().collect();
        let at = lines.iter().position(|l| l.contains("cap-plugin")).unwrap();
        assert!(
            lines[at].ends_with("net:http:crates.io"),
            "granted cap in wire form, ending the row: {out}"
        );
        assert_eq!(
            lines[at + 1].trim(),
            "proc:spawn (denied)",
            "the denied cap is the next entry: {out}"
        );
    }

    /// One capability per line, each under the CAPABILITIES column, so a
    /// long grant set never runs past the window and wraps under the names.
    #[test]
    fn capabilities_are_a_list_in_their_own_column() {
        let mut s = status("many", TrustTier::UserInstalled, PluginHealth::Healthy);
        s.granted = vec![
            Capability::NetHttp("crates.io".into()),
            Capability::NetHttp("github.com".into()),
            Capability::ProcSpawn,
        ];
        s.denied = vec![Capability::NetHttp("example.com".into())];
        let r = render_status_styled(
            &[s, status("next", TrustTier::Bundled, PluginHealth::Healthy)],
            &[],
            None,
        );
        let lines: Vec<&str> = r.text.lines().collect();
        let column = lines[2].find("CAPABILITIES").unwrap();
        let at = lines.iter().position(|l| l.contains("many")).unwrap();
        // By character: the cells before it hold `—`, three bytes wide.
        let after = |l: &str| l.chars().skip(column).collect::<String>();
        let entries: Vec<String> = lines[at..at + 4].iter().map(|l| after(l)).collect();
        assert_eq!(
            entries,
            [
                "net:http:crates.io",
                "net:http:github.com",
                "proc:spawn",
                "net:http:example.com (denied)"
            ],
            "{}",
            r.text
        );
        for line in &lines[at + 1..at + 4] {
            let before: String = line.chars().take(column).collect();
            assert!(before.trim().is_empty(), "indented to the column: {line:?}");
        }
        assert!(
            lines[at + 4].contains("next"),
            "the next plugin's row follows"
        );
        // Every line of the row is the plugin's, for the chords.
        for i in at..at + 4 {
            assert_eq!(r.target_at(i), Some("many"), "line {i}");
        }
        assert_eq!(r.target_at(at + 4), Some("next"));
        assert_eq!(r.text.lines().count(), r.spans.len());
    }

    #[test]
    fn the_version_column_shows_what_is_installed() {
        let mut org = status("org", TrustTier::UserInstalled, PluginHealth::Healthy);
        org.version = Some("0.7.0".into());
        let out = render_status(&[
            org,
            status("hand", TrustTier::UserInstalled, PluginHealth::Healthy),
        ]);
        let header = out.lines().nth(2).unwrap();
        let name_at = header.find("NAME").unwrap();
        let version_at = header.find("VERSION").unwrap();
        let health_at = header.find("HEALTH").unwrap();
        assert!(name_at < version_at && version_at < health_at, "{header:?}");
        let row = |name: &str| out.lines().find(|l| l.contains(name)).unwrap().to_string();
        assert_eq!(row("org").find("0.7.0"), Some(version_at), "{out}");
        assert_eq!(
            row("hand").find('—'),
            Some(version_at),
            "nothing known is a dash: {out}"
        );
    }

    /// A `{project}` grant shows where it reaches in the project the editor is
    /// in, and says so when that is none.
    #[test]
    fn project_grants_show_where_they_reach_here() {
        let within = std::path::PathBuf::from(".lattice/layouts");
        let mut s = status("layout", TrustTier::Bundled, PluginHealth::Healthy);
        s.granted = vec![
            Capability::FsReadProject(within.clone()),
            Capability::FsWriteProject(within),
        ];
        s.project_root = Some(std::path::PathBuf::from("/work/app"));
        // The reach is a native path, so Windows spells it with `\`.
        let out = render_status(&[s.clone()]).replace('\\', "/");
        assert!(
            out.contains("fs:read /work/app/.lattice/layouts (this project; the same in each)"),
            "{out}"
        );
        assert!(out.contains("fs:write /work/app/.lattice/layouts"), "{out}");
        s.project_root = None;
        let out = render_status(&[s]);
        assert!(
            out.contains("fs:read <project>/.lattice/layouts (in no project now)"),
            "{out}"
        );
    }

    /// PMF.6: a grant that follows an option shows the path it resolved to and
    /// the option that decides it, not the `{option|default}` template.
    #[test]
    fn option_bound_grants_show_their_path_and_option() {
        use lattice_plugin_host::capability::OptionBoundGrant;
        let home = std::path::PathBuf::from(lattice_core::home::expand_tilde("~"));
        let template = |o: &str| {
            Capability::FsWriteOption(lattice_plugin_host::OptionPath {
                option: o.into(),
                default: Some(home.join("org")),
            })
        };
        let mut s = status("org", TrustTier::UserInstalled, PluginHealth::Healthy);
        s.granted = vec![
            template("org.directory"),
            template("org.roam-directory"),
            template("org.archive-directory"),
        ];
        s.option_bound = vec![
            OptionBoundGrant {
                option: "org.directory".into(),
                path: Some(home.join("notes")),
                from_default: false,
                write: true,
            },
            OptionBoundGrant {
                option: "org.roam-directory".into(),
                path: Some(home.join("org").join("roam")),
                from_default: true,
                write: true,
            },
            OptionBoundGrant {
                option: "org.archive-directory".into(),
                path: None,
                from_default: false,
                write: true,
            },
        ];
        let out = render_status(&[s]);
        let row = out.lines().skip(2).collect::<Vec<_>>().join("\n");
        // `contract_tilde` shows the platform's separator (`~\notes` on
        // Windows), as everywhere else a path is displayed.
        let sep = std::path::MAIN_SEPARATOR;
        assert!(
            row.contains(&format!("fs:write ~{sep}notes (org.directory)")),
            "{row}"
        );
        assert!(
            row.contains(&format!(
                "fs:write ~{sep}org{sep}roam (org.roam-directory, default)"
            )),
            "{row}"
        );
        assert!(
            row.contains("fs:write — (org.archive-directory not set)"),
            "{row}"
        );
        assert!(
            !row.contains('{'),
            "the template is not what the user sees: {row}"
        );
    }

    #[test]
    fn header_occupies_exactly_three_lines() {
        // The interactivity layer relies on the first plugin row landing at
        // line index `HEADER_LINES`. Pin it against a render drift.
        let out = render_status(&[status("first", TrustTier::Bundled, PluginHealth::Healthy)]);
        let lines: Vec<&str> = out.lines().collect();
        assert!(lines[0].starts_with("# Plugins"), "line 0 is the title");
        assert!(lines[1].is_empty(), "line 1 is blank");
        assert!(lines[2].contains("NAME"), "line 2 is the column header");
        assert!(
            lines[HEADER_LINES].contains("first"),
            "the first plugin row lands at line HEADER_LINES"
        );
    }

    /// The progress note goes ON the title line, so the header stays exactly
    /// three lines and the cursor → plugin mapping is unchanged while a bulk
    /// run is in flight.
    ///
    /// An extra header row would put every chord on the wrong plugin, and only
    /// for the duration of the run — a bug that appears and disappears, which
    /// is the worst kind to be handed a report about.
    #[test]
    fn a_progress_note_widens_the_title_without_adding_a_line() {
        let plugins = [status("first", TrustTier::Bundled, PluginHealth::Healthy)];
        let out = render_status_full(&plugins, &[], Some("updating 1/3 (org)…"));
        let lines: Vec<&str> = out.lines().collect();
        assert!(
            lines[0].starts_with("# Plugins"),
            "line 0 is still the title"
        );
        assert!(
            lines[0].contains("updating 1/3 (org)…"),
            "the note rides the title: {:?}",
            lines[0]
        );
        assert!(lines[1].is_empty(), "line 1 is still blank");
        assert!(
            lines[HEADER_LINES].contains("first"),
            "the first plugin row is still at line HEADER_LINES: {:?}",
            lines[HEADER_LINES]
        );
    }

    /// No run in flight, no note — and byte-identical to the plain render, so
    /// clearing progress cannot leave a stray separator behind.
    #[test]
    fn no_progress_note_renders_exactly_the_plain_header() {
        let plugins = [status("first", TrustTier::Bundled, PluginHealth::Healthy)];
        assert_eq!(
            render_status_full(&plugins, &[], None),
            render_status(&plugins)
        );
    }

    #[test]
    fn empty_grant_renders_a_dash_not_blank() {
        let out = render_status(&[status("no-caps", TrustTier::Bundled, PluginHealth::Healthy)]);
        let row = out.lines().find(|l| l.contains("no-caps")).unwrap();
        assert!(row.trim_end().ends_with('—'), "empty caps render as a dash");
        assert_eq!(
            out.lines().count(),
            4,
            "and take no line of their own: {out}"
        );
    }
}
