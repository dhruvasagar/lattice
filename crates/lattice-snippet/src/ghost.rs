//! Snippets as ghost text: the body shown at the cursor once its trigger is
//! typed, and as the completion popup's preview.
//!
//! Design: `docs/dev/architecture/inline-suggestion.md` §5 and §6.

use std::sync::Arc;

use lattice_core::IndentUnit;
use lattice_grammar::Effect;
use lattice_mode::BufferFacts;
use lattice_mode::modes::inline_suggestion::{InlineAccept, InlineSuggestion, LocalInlineSource};
use lattice_protocol::position::Position;

use crate::modes::{SharedSnippetRegistry, snippet_trigger_range};
use crate::registry::lookup_languages;
use crate::render::render;
use crate::token::SnippetBody;
use crate::variables::VariableContext;

/// `snippet.ghost_text`: where a snippet's body shows as ghost text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SnippetGhostMode {
    /// Everywhere but prose, where triggers are ordinary words and a ghost
    /// on each would be noise.
    #[default]
    Code,
    /// In every buffer with snippets.
    All,
    /// Nowhere.
    Off,
}

impl SnippetGhostMode {
    /// Canonical `:set` label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Code => "code",
            Self::All => "all",
            Self::Off => "off",
        }
    }

    /// Whether a buffer whose language id is `language` shows them.
    pub fn shows_in(self, language: &str) -> bool {
        match self {
            Self::Code => !is_prose(language),
            Self::All => true,
            Self::Off => false,
        }
    }
}

impl lattice_config::OptionType for SnippetGhostMode {
    fn parse(s: &str) -> Result<Self, String> {
        match s {
            "code" => Ok(Self::Code),
            "all" => Ok(Self::All),
            "off" => Ok(Self::Off),
            other => Err(format!("expected `code`, `all`, or `off`, got `{other}`")),
        }
    }

    fn format(&self) -> String {
        self.label().to_string()
    }

    fn type_label() -> &'static str {
        "snippet-ghost-text"
    }

    fn enumerate() -> Option<Vec<&'static str>> {
        Some(vec!["code", "all", "off"])
    }

    fn enumerate_is_exhaustive() -> bool {
        true
    }
}

lattice_config::options! {
    group = lattice_config::Snippet;

    /// Show a snippet's body as ghost text at the cursor once its whole
    /// trigger is typed, and for the row picked in the completion popup.
    /// `code` (the default) leaves prose out: in markdown, org and plain
    /// text a trigger is usually just a word. `all` shows it there too;
    /// `off` nowhere. `<Tab>` or `<C-y>` expands what is shown.
    #[name("snippet.ghost_text")]
    pub SnippetGhostText: SnippetGhostMode = SnippetGhostMode::Code;
}

/// Languages that are mostly sentences, and buffers with no language.
fn is_prose(language: &str) -> bool {
    matches!(
        language,
        "" | "text"
            | "plaintext"
            | "markdown"
            | "org"
            | "norg"
            | "rst"
            | "adoc"
            | "asciidoc"
            | "tex"
            | "latex"
            | "typ"
            | "log"
    )
}

/// Whether the buffer `facts` describes shows snippets as ghost text.
pub fn shows_ghost(facts: &dyn BufferFacts) -> bool {
    facts
        .options()
        .and_then(|o| o.get::<SnippetGhostText>())
        .map(|mode| *mode)
        .unwrap_or_default()
        .shows_in(&facts.language())
}

/// What to show for expanding `body` at `cursor` over `typed`, the text just
/// before it on `line`: the rest of the body when it begins with `typed`,
/// else an arrow and the whole body, since `typed` will be replaced. `None`
/// when the body adds nothing.
pub fn preview(
    body: &SnippetBody,
    typed: &str,
    facts: &dyn BufferFacts,
    cursor: Position,
    line: &str,
) -> Option<String> {
    let mut vars = VariableContext::for_buffer(facts, cursor, line);
    if body.uses_workspace() {
        vars = vars.with_workspace(facts);
    }
    if body.uses_variable("CLIPBOARD") {
        // Reading the clipboard can block, and this runs while typing.
        vars.clipboard = Some("…".into());
    }
    let unit = facts.indent_unit();
    let start = (cursor.byte as usize).saturating_sub(typed.len());
    let base = line
        .get(..IndentUnit::indent_len(line).min(start))
        .unwrap_or_default();
    let text = render(body, &vars)
        .reindented(base, &unit.render(unit.step()))
        .text;
    match text.strip_prefix(typed) {
        Some("") => None,
        Some(rest) => Some(rest.to_string()),
        None if text.is_empty() => None,
        None => Some(format!(" → {text}")),
    }
}

/// The inline suggestion of a whole trigger before the cursor, with nothing
/// after it on the line. Accepting expands the snippet, as `<C-x><C-s>` does.
pub(crate) fn source(registry: Arc<SharedSnippetRegistry>) -> LocalInlineSource {
    Arc::new(move |query| {
        if !query.after.trim_end().is_empty() {
            return None;
        }
        let replace_range = snippet_trigger_range(query.before, query.cursor)?;
        let typed = query.before.get(replace_range.start.byte as usize..)?;
        let registry = registry.load();
        let language = query.facts.language();
        let found = registry.lookup(&lookup_languages(&language), typed);
        let (_, snippet) = found.first()?;
        if !shows_ghost(query.facts) {
            return None;
        }
        let text = preview(
            &snippet.body,
            typed,
            query.facts,
            query.cursor,
            query.before,
        )?;
        Some(InlineSuggestion {
            text,
            accept: InlineAccept::Run(Effect::ExpandSnippet { replace_range }),
        })
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::registry::{Snippet, SnippetRegistry};
    use lattice_config::{OptionType, ResolvedOptions};
    use lattice_core::BufferId;
    use lattice_mode::modes::inline_suggestion::InlineQuery;

    struct Facts {
        language: &'static str,
        options: ResolvedOptions,
    }

    impl Facts {
        fn of(language: &'static str, mode: SnippetGhostMode) -> Self {
            let mut options = ResolvedOptions::new();
            options.insert::<SnippetGhostText>(mode);
            Self { language, options }
        }
    }

    impl BufferFacts for Facts {
        fn language(&self) -> String {
            self.language.into()
        }
        fn indent_unit(&self) -> IndentUnit {
            IndentUnit::new(2, true, 4)
        }
        fn options(&self) -> Option<&ResolvedOptions> {
            Some(&self.options)
        }
        fn path(&self) -> Option<std::path::PathBuf> {
            Some("/w/src/lib.rs".into())
        }
        fn workspace_root(&self) -> std::path::PathBuf {
            "/w".into()
        }
        fn comment_syntax(&self) -> lattice_grammar::CommentSyntax {
            Default::default()
        }
    }

    fn ask(before: &str, after: &str, body: &str, facts: &Facts) -> Option<InlineSuggestion> {
        let mut registry = SnippetRegistry::default();
        registry.insert(
            "*",
            Snippet {
                name: "one".into(),
                prefixes: vec!["for".into()],
                body: crate::parse::parse(body).unwrap(),
                description: None,
                scope: String::new(),
            },
        );
        source(Arc::new(SharedSnippetRegistry::from_pointee(registry)))(&InlineQuery {
            buffer: BufferId(1),
            cursor: Position::new(4, before.len() as u32),
            before,
            after,
            facts,
        })
    }

    fn shown(before: &str, body: &str) -> Option<String> {
        ask(before, "", body, &Facts::of("rust", SnippetGhostMode::Code)).map(|s| s.text)
    }

    #[test]
    fn a_body_that_begins_with_its_trigger_shows_the_rest() {
        assert_eq!(
            shown("for", "for ${1:x} in $2 {}").as_deref(),
            Some(" x in  {}")
        );
    }

    #[test]
    fn any_other_body_shows_whole_after_an_arrow() {
        assert_eq!(shown("for", "while $1 {}").as_deref(), Some(" → while  {}"));
        assert_eq!(shown("for", "for"), None, "nothing to add");
    }

    /// Laid out as the expansion will be: the line's indentation, the
    /// buffer's indent unit.
    #[test]
    fn further_lines_are_indented_as_the_expansion_is() {
        assert_eq!(
            shown("    for", "for {\n\t$1;\n}").as_deref(),
            Some(" {\n      ;\n    }")
        );
    }

    #[test]
    fn only_a_whole_trigger_at_the_end_of_the_line_shows() {
        let code = Facts::of("rust", SnippetGhostMode::Code);
        assert!(ask("fo", "", "for x", &code).is_none());
        assert!(ask("form", "", "for x", &code).is_none());
        assert!(ask("for", ")", "for x", &code).is_none());
        assert!(ask("let for", "", "for x", &code).is_some());
    }

    #[test]
    fn prose_is_left_out_unless_asked_for() {
        use SnippetGhostMode::{All, Code, Off};
        for (language, mode, shows) in [
            ("rust", Code, true),
            ("markdown", Code, false),
            ("", Code, false),
            ("markdown", All, true),
            ("rust", Off, false),
        ] {
            let facts = Facts::of(language, mode);
            assert_eq!(
                ask("for", "", "for x", &facts).is_some(),
                shows,
                "{language:?} {mode:?}"
            );
        }
    }

    #[test]
    fn accepting_expands_over_the_trigger() {
        let facts = Facts::of("rust", SnippetGhostMode::Code);
        let taken = ask("let for", "", "for x", &facts).unwrap();
        let InlineAccept::Run(Effect::ExpandSnippet { replace_range }) = taken.accept else {
            panic!("a snippet expands");
        };
        assert_eq!(replace_range.start, Position::new(4, 4));
        assert_eq!(replace_range.end, Position::new(4, 7));
    }

    #[test]
    fn variables_are_shown_as_they_will_expand() {
        assert_eq!(
            shown(
                "for",
                "$TM_FILENAME $TM_LINE_NUMBER $RELATIVE_FILEPATH $CLIPBOARD"
            )
            .as_deref(),
            Some(" → lib.rs 5 src/lib.rs …")
        );
    }

    #[test]
    fn the_option_reads_its_three_values() {
        for mode in ["code", "all", "off"] {
            assert_eq!(SnippetGhostMode::parse(mode).unwrap().format(), mode);
        }
        assert!(SnippetGhostMode::parse("yes").is_err());
    }
}
