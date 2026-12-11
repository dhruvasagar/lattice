//! `:picker` and `:history`: the two ex-commands that open a picker by name.
//!
//! They share the picker machinery and answer different questions, so they
//! never overlap. `:history <kind>` opens the source that declares itself the
//! history of `kind` ([`PickerSourceSpec::history`]); `:picker <id>` opens
//! every other source and refuses a history, naming the `:history` command
//! that opens it. Both read the live registry when they run, so a source a
//! plugin registers later is reached the same way as a native one.
//!
//! [`PickerSourceSpec::history`]: crate::PickerSourceSpec::history

use std::sync::Arc;

use lattice_grammar::command::LatencyClass;
use lattice_grammar::{
    ArgDefault, ArgKind, ArgSpec, ArgValue, Args, CommandError, CommandRegistry, Effect,
    ExCommandSpec, GrammarResult, SurfaceForm,
};

use crate::{PickerRegistry, PickerRegistryHandle};

/// The kind `:history` opens when none is named.
pub const DEFAULT_HISTORY_KIND: &str = "commands";

/// Register `:picker` and `:history`, reading sources from `pickers`.
pub fn register(registry: &mut CommandRegistry, pickers: PickerRegistryHandle) {
    let history_pickers = pickers.clone();
    registry.register_ex_command(
        "ex:history",
        "Open a history picker (`:history [kind]`), newest first. `commands` (the \
         default, also `q:`): the `:` line's history. `searches` (`q/` / `q?`), \
         `pane-buffers` (`<C-6>` / `<C-7>`), `shell` (`q!`), `filter` (`q|`), `edits` \
         (`g;` / `g,`), and any kind a plugin's history declares. `:history <Tab>` \
         lists them.",
        ExCommandSpec {
            latency_class: LatencyClass::Display,
            accepts_bang: false,
            accepts_range: false,
            parse_args: Arc::new(parse_history_args),
            apply: Arc::new(move |ctx| {
                let kind = match &ctx.args {
                    Args::List(values) => values.first().and_then(ArgValue::as_str),
                    _ => None,
                };
                let source = history_source(&history_pickers.load(), kind)?;
                Ok(open(source, Vec::new()))
            }),
            args_schema: vec![ArgSpec {
                name: "kind".into(),
                kind: ArgKind::String,
                prompt: "history kind (`commands`, `searches`, `edits`, ...)".into(),
                default: ArgDefault::None,
                doc: "`commands` (default), or the kind any history picker declares \
                      (`searches`, `pane-buffers`, `shell`, `filter`, `edits`, a plugin's)."
                    .into(),
                completion: Some("gen:history-kinds".into()),
                picker: None,
            }],
            surface_form: SurfaceForm::Keyword,
        },
    );
    registry.register_ex_command(
        "ex:picker",
        "Open a picker over the named source (`:picker <source> [args...]`). \
         `<Tab>` after `:picker ` lists the sources. Histories open with `:history` \
         instead. Short aliases like `:files`, `:recent`, `:b` dispatch through the \
         same machinery.",
        ExCommandSpec {
            latency_class: LatencyClass::Display,
            accepts_bang: false,
            accepts_range: false,
            parse_args: Arc::new(parse_picker_args),
            apply: Arc::new(move |ctx| {
                // `parse_picker_args` always produces a list: the source,
                // then its raw argument tokens.
                let list = ctx
                    .args
                    .as_list()
                    .ok_or_else(|| CommandError::BadArgs("picker: expected list args".into()))?;
                let source = list
                    .first()
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| CommandError::BadArgs("picker: source missing".into()))?;
                refuse_history(&pickers.load(), source)?;
                let args = list[1..]
                    .iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect();
                Ok(open(source.to_string(), args))
            }),
            args_schema: vec![ArgSpec {
                name: "source".into(),
                kind: ArgKind::String,
                doc: "Picker source id (`files`, `recent`, `buffers`, ...).".into(),
                prompt: "source:".into(),
                default: ArgDefault::Required,
                completion: Some("gen:picker-sources".into()),
                picker: None,
            }],
            surface_form: SurfaceForm::Keyword,
        },
    );
}

/// A picker opened where the user is: `:picker` and `:history` name no root.
/// A source that wants a root from an argument (`files`) still reads one.
fn open(source: String, args: Vec<String>) -> Effect {
    Effect::OpenPicker {
        source,
        args,
        root: None,
        fill_action: None,
        query: None,
    }
}

/// The source `:history [kind]` opens. An unknown kind is a
/// [`CommandError::User`], echoed to the user.
pub fn history_source(pickers: &PickerRegistry, kind: Option<&str>) -> GrammarResult<String> {
    let kind = kind.unwrap_or(DEFAULT_HISTORY_KIND);
    pickers
        .history_source(kind)
        .map(String::from)
        .ok_or_else(|| {
            CommandError::User(format!(
                "no history named `{kind}`; `:history <Tab>` lists them"
            ))
        })
}

/// `:picker` does not open a history: say which `:history` does.
pub fn refuse_history(pickers: &PickerRegistry, source: &str) -> GrammarResult<()> {
    match pickers.get(source).and_then(|spec| spec.history.as_deref()) {
        Some(kind) => Err(CommandError::User(format!(
            "`{source}` is a history: open it with `:history {kind}`"
        ))),
        None => Ok(()),
    }
}

/// `:history [kind]`: at most one word.
fn parse_history_args(rest: &str, _bang: bool) -> GrammarResult<Args> {
    let trimmed = rest.trim();
    if trimmed.is_empty() {
        return Ok(Args::None);
    }
    let lower = trimmed.to_lowercase();
    if lower.contains(char::is_whitespace) {
        return Err(CommandError::BadArgs(format!(
            "`:history` takes one kind, not `{trimmed}`"
        )));
    }
    Ok(Args::List(vec![ArgValue::String(lower)]))
}

/// `:picker <source> [args...]`: the first token is the source id, the rest
/// pass through as raw values the source re-reads against its own
/// [`args_schema`](crate::PickerSourceSpec::args_schema).
fn parse_picker_args(rest: &str, _bang: bool) -> GrammarResult<Args> {
    let mut tokens = rest.split_whitespace();
    let Some(source) = tokens.next() else {
        return Err(CommandError::BadArgs(
            "picker source required (e.g. `:picker files`)".into(),
        ));
    };
    let mut values = vec![ArgValue::String(source.to_string())];
    values.extend(tokens.map(|tok| ArgValue::Raw(tok.to_string())));
    Ok(Args::List(values))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PickerSourceSpec;

    fn registry() -> PickerRegistry {
        let mut pickers = PickerRegistry::new();
        pickers.register(PickerSourceSpec::no_args("files", "Files."));
        pickers
            .register(PickerSourceSpec::no_args("history", "Commands.").with_history("commands"));
        pickers.register(
            PickerSourceSpec::no_args("search-history", "Searches.").with_history("searches"),
        );
        pickers
    }

    #[test]
    fn history_opens_the_source_that_declares_the_kind() {
        let pickers = registry();
        assert_eq!(
            history_source(&pickers, Some("searches")).ok(),
            Some("search-history".into())
        );
        assert_eq!(history_source(&pickers, None).ok(), Some("history".into()));
        let err = history_source(&pickers, Some("files")).expect_err("not a history");
        assert!(
            err.to_string().contains("no history named `files`"),
            "{err}"
        );
    }

    #[test]
    fn picker_refuses_a_history_and_names_its_command() {
        let pickers = registry();
        assert!(refuse_history(&pickers, "files").is_ok());
        assert!(
            refuse_history(&pickers, "nonexistent").is_ok(),
            "the host reports unknown ids"
        );
        let err = refuse_history(&pickers, "search-history").expect_err("a history");
        assert!(err.to_string().contains(":history searches"), "{err}");
    }

    #[test]
    fn a_declared_kind_is_lowercased_and_a_second_claim_is_dropped() {
        let mut pickers = registry();
        pickers.register(
            PickerSourceSpec::no_args("captures", "Captures.").with_history(" Captures "),
        );
        pickers.register(PickerSourceSpec::no_args("aaa", "A shadow.").with_history("commands"));
        pickers.register(PickerSourceSpec::no_args("two", "Two words.").with_history("two words"));
        assert_eq!(pickers.history_source("captures"), Some("captures"));
        assert_eq!(
            pickers.history_source("commands"),
            Some("history"),
            "the first claim keeps it"
        );
        assert_eq!(pickers.get("aaa").and_then(|s| s.history.as_deref()), None);
        assert_eq!(pickers.get("two").and_then(|s| s.history.as_deref()), None);
        // Registering the same id again (a plugin reload) keeps its kind.
        pickers.register(PickerSourceSpec::no_args("captures", "Again.").with_history("captures"));
        assert_eq!(pickers.history_source("captures"), Some("captures"));
    }

    #[test]
    fn history_kinds_are_listed_sorted() {
        assert_eq!(registry().history_kinds(), vec!["commands", "searches"]);
    }

    #[test]
    fn parse_picker_args_splits_source_then_raw_tokens() {
        assert!(matches!(
            parse_picker_args("   ", false),
            Err(CommandError::BadArgs(_))
        ));
        let parsed = parse_picker_args("files  /tmp/a  /tmp/b", false);
        assert!(
            matches!(&parsed, Ok(Args::List(v)) if matches!(
                v.as_slice(),
                [ArgValue::String(s), ArgValue::Raw(a), ArgValue::Raw(b)]
                    if s == "files" && a == "/tmp/a" && b == "/tmp/b"
            )),
            "{parsed:?}"
        );
    }

    #[test]
    fn parse_history_args_takes_one_lowercased_kind() {
        assert!(matches!(parse_history_args("", false), Ok(Args::None)));
        assert!(matches!(
            parse_history_args("Shell", false),
            Ok(Args::List(v)) if v[0].as_str() == Some("shell")
        ));
        assert!(parse_history_args("a b", false).is_err());
    }
}
