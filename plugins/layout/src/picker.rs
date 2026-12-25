//! The `layouts` picker: every layout a `:layout` can name, presets and
//! files, each with what it is. A bare `:layout` (or `:layout-tab`) opens it,
//! and accepting a row runs the command with that name.
//!
//! The rows are built from what was found, so they are pure and tested
//! without a host; reading the files happens in the caller.

use crate::lattice::plugin_host::types::{
    Annotation, AnnotationCustom, Args, CandidateData, CandidateKind, CommandRef,
    PickerAcceptOutcome, PickerSourceSpec, RawCandidate, RoutingPayload,
};
use crate::presets::Preset;

/// The picker's source id.
pub const SOURCE: &str = "layouts";

/// What accepting a row does, carried as the picker's one argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    /// `:layout <name>`: presets and files.
    Apply,
    /// `:layout-tab <name>`: files only, since a preset arranges a tab's
    /// own panes and a new tab has none.
    NewTab,
    /// `:layout-delete <name>`: files only.
    Delete,
}

impl Use {
    /// The picker argument that says so; none for `Apply`.
    pub fn arg(self) -> Option<&'static str> {
        match self {
            Use::Apply => None,
            Use::NewTab => Some("new-tab"),
            Use::Delete => Some("delete"),
        }
    }

    pub fn from_args(args: &[String]) -> Use {
        [Use::NewTab, Use::Delete]
            .into_iter()
            .find(|u| args.iter().any(|a| Some(a.as_str()) == u.arg()))
            .unwrap_or(Use::Apply)
    }

    fn command(self) -> &'static str {
        match self {
            Use::Apply => "layout",
            Use::NewTab => "layout-tab",
            Use::Delete => "layout-delete",
        }
    }

    /// Why an empty list of files leaves nothing to pick.
    pub fn empty_reason(self) -> &'static str {
        match self {
            Use::Apply | Use::NewTab => "to open in a new tab",
            Use::Delete => "to delete",
        }
    }
}

pub fn spec() -> PickerSourceSpec {
    PickerSourceSpec {
        id: SOURCE.to_string(),
        doc: "Arrange this tab as a layout: a preset, or a layout file".to_string(),
        args_schema: Vec::new(),
        args_hint: String::new(),
        // The files are read when it opens; they do not change under it.
        live: false,
        history: None,
        create_label: None,
        // Not rooted: the user's layouts are listed beside the project's.
        rooted: false,
        delete_command: None,
    }
}

/// What a preset does, for its row.
pub fn preset_doc(preset: Preset) -> &'static str {
    match preset {
        Preset::EvenHorizontal => "every pane side by side, equal widths",
        Preset::EvenVertical => "every pane stacked, equal heights",
        Preset::MainLeft => "this pane on the left, the rest stacked on the right",
        Preset::MainTop => "this pane on top, the rest side by side below",
        Preset::Grid => "rows and columns, as square as the count allows",
    }
}

/// A layout file as a row shows it: its name, whose it is, and its
/// description, or why it does not read.
pub struct FileRow {
    pub name: String,
    pub project: bool,
    pub about: Result<Option<String>, String>,
}

/// The rows: the presets (for `Apply`), then the files, then one per
/// layouts directory that could not be listed (`unread`), so its files are
/// missing with a reason rather than without one; accepting that row opens
/// `:help layout`, which says where layouts live. A file that takes a
/// preset's name replaces the preset's row, as it replaces the preset when
/// named.
pub fn rows(
    files: &[FileRow],
    use_: Use,
    unread: &[String],
) -> Vec<(RawCandidate, RoutingPayload)> {
    let command = use_.command();
    let mut out = Vec::new();
    if use_ == Use::Apply {
        for preset in Preset::ALL {
            if files.iter().any(|f| f.name == preset.name()) {
                continue;
            }
            out.push(row(command, preset.name(), preset_doc(preset).to_string()));
        }
    }
    for file in files {
        let whose = if file.project { "project" } else { "yours" };
        let doc = match &file.about {
            Ok(Some(description)) => format!("{description} ({whose})"),
            Ok(None) => format!("a layout file ({whose})"),
            Err(err) => format!("does not read: {err} ({whose})"),
        };
        out.push(row(command, &file.name, doc));
    }
    for err in unread {
        out.push(row("help", "layout", format!("could not list: {err}")));
    }
    out
}

fn row(command: &str, name: &str, doc: String) -> (RawCandidate, RoutingPayload) {
    (
        RawCandidate {
            insert_text: None,
            // Matched on the description too, so `stacked` finds both.
            text: format!("{name} {doc}"),
            display: name.to_string(),
            source: Some(SOURCE.to_string()),
            kind: CandidateKind::Plain,
            data: CandidateData::Plain,
            annotations: vec![Annotation::Custom(AnnotationCustom {
                text: doc,
                slot: "completion.annotation.doc".to_string(),
            })],
            display_spans: Vec::new(),
        },
        RoutingPayload::InvokeCommand(CommandRef {
            id: command.to_string(),
            args: Args::String(name.to_string()),
        }),
    )
}

/// What accepting a row does: the command it names.
pub fn accept(routing: RoutingPayload) -> Result<PickerAcceptOutcome, String> {
    match routing {
        RoutingPayload::InvokeCommand(cmd) => Ok(PickerAcceptOutcome::InvokeCommand(cmd)),
        _ => Err("layout: the layouts picker got a row it did not make".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(rows: &[(RawCandidate, RoutingPayload)]) -> Vec<&str> {
        rows.iter().map(|(c, _)| c.display.as_str()).collect()
    }

    fn file(name: &str, project: bool, about: Result<Option<String>, String>) -> FileRow {
        FileRow {
            name: name.to_string(),
            project,
            about,
        }
    }

    /// The presets, then the files, each saying what it is; a file named
    /// as a preset takes the preset's row.
    #[test]
    fn the_presets_then_the_files() {
        let files = [
            file("dev", true, Ok(Some("code and tests".to_string()))),
            file("grid", false, Ok(None)),
            file("bad", false, Err("line 3: no".to_string())),
        ];
        let rows = rows(&files, Use::Apply, &["fs list denied: '/x'".to_string()]);
        assert_eq!(
            names(&rows),
            [
                "even-horizontal",
                "even-vertical",
                "main-left",
                "main-top",
                "dev",
                "grid",
                "bad",
                "layout"
            ]
        );
        let doc = |at: usize| match &rows[at].0.annotations[0] {
            Annotation::Custom(c) => c.text.clone(),
            _ => String::new(),
        };
        assert_eq!(doc(4), "code and tests (project)");
        assert_eq!(doc(5), "a layout file (yours)");
        assert_eq!(doc(6), "does not read: line 3: no (yours)");
        assert_eq!(doc(7), "could not list: fs list denied: '/x'");
        assert!(matches!(&rows[7].1, RoutingPayload::InvokeCommand(c) if c.id == "help"));
        assert!(matches!(&rows[4].1, RoutingPayload::InvokeCommand(c)
            if c.id == "layout" && matches!(&c.args, Args::String(n) if n == "dev")));
    }

    /// `:layout-tab`'s and `:layout-delete`'s pickers list only files, and
    /// run their own command; the argument says which.
    #[test]
    fn the_new_tab_and_delete_pickers_list_files_only() {
        for (use_, command) in [(Use::NewTab, "layout-tab"), (Use::Delete, "layout-delete")] {
            let rows = rows(&[file("dev", true, Ok(None))], use_, &[]);
            assert_eq!(names(&rows), ["dev"]);
            assert!(
                matches!(&rows[0].1, RoutingPayload::InvokeCommand(c) if c.id == command),
                "{command}"
            );
            let args = vec![use_.arg().unwrap_or_default().to_string()];
            assert_eq!(Use::from_args(&args), use_);
        }
        assert_eq!(Use::from_args(&[]), Use::Apply);
    }
}
