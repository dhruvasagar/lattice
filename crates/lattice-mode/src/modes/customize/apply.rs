//! Reading a view's text back: the options it changes, and the lines `:w`
//! must refuse.
//!
//! `:w` applies all or none (design §2), so [`check`] decides everything
//! before anything is set: a line that is not TOML, a key that is not one of
//! the view's options, and a value its option would refuse are all failures,
//! and any failure means no change is made. A key whose line was deleted is
//! no change at all, not a reset.
//!
//! A change is applied through `:set` (one `Effect::SetOption` each, so every
//! option's change cascade runs as it does for `:set`), which means the value
//! has to be written as `:set` text. [`spec_for`] picks that text by asking
//! the option what each candidate would parse to, and keeps the one that
//! parses to the value the line holds; a value no `:set` text reproduces is a
//! failure rather than something applied approximately.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lattice_config::schema::{config_value_to_toml, toml_to_config_value, validate};
use lattice_config::{ConfigValue, ErasedOption};

use super::view::{View, value_in};

/// One option the text sets to a value it does not hold now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// The option's name.
    pub name: String,
    /// The `:set` argument that applies it, `name=value`.
    pub spec: String,
}

/// A line `:w` refuses, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// The key the line sets, or `None` when the text is not TOML.
    pub key: Option<String>,
    /// The zero-based line it is on, when it can be found.
    pub line: Option<u32>,
    /// What is wrong, in the words `:set` would use where it has them.
    pub message: String,
}

/// What a view's text asks for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// The options it changes, in the view's order.
    pub changes: Vec<Change>,
    /// The lines it cannot apply. Any one means nothing is applied.
    pub failures: Vec<Failure>,
}

/// Read `text` against the options of `view`.
pub fn check(text: &str, view: &View) -> Report {
    let tree: toml::Table = match toml::from_str(text) {
        Ok(tree) => tree,
        Err(e) => {
            return Report {
                changes: Vec::new(),
                failures: vec![Failure {
                    key: None,
                    line: e.span().map(|span| line_of_offset(text, span.start)),
                    message: format!("not TOML: {}", e.message()),
                }],
            };
        }
    };
    let options: HashMap<&str, &Arc<dyn ErasedOption>> = view
        .options
        .iter()
        .map(|o| (o.option.name(), &o.option))
        .collect();
    let mut failures = Vec::new();
    for key in unknown_keys(&tree, &options) {
        failures.push(Failure {
            line: line_of_key(text, &key),
            message: format!("`{key}` is not an option of this view"),
            key: Some(key),
        });
    }
    let mut changes = Vec::new();
    for entry in &view.options {
        let option = &entry.option;
        let name = option.name();
        // A deleted line asks for nothing.
        let Some(raw) = value_in(&tree, name) else {
            continue;
        };
        let refuse = |message: String| Failure {
            key: Some(name.to_string()),
            line: line_of_key(text, name),
            message,
        };
        let value = match toml_to_config_value(raw) {
            Ok(value) => value,
            Err(e) => {
                failures.push(refuse(e.to_string()));
                continue;
            }
        };
        if value == option.get_value() {
            continue;
        }
        match spec_for(option.as_ref(), &value) {
            Ok(text) => changes.push(Change {
                name: name.to_string(),
                spec: format!("{name}={text}"),
            }),
            Err(message) => failures.push(refuse(message)),
        }
    }
    failures.sort_by_key(|f| f.line);
    Report { changes, failures }
}

/// The `:set` text that makes `option` hold `value`.
///
/// The schema is checked first, as `lattice.toml`'s loader checks it, so a
/// value of the wrong type is named as such rather than as a parse error of
/// some text it was turned into. Then each spelling is tried: the plain one
/// `:set` users type (`full`, `true`, `4`) and the TOML one a composite needs.
/// The one the option parses back to exactly `value` is it. `:set` trims what
/// follows `=`, so a string with spaces at either end, or a newline, has no
/// spelling and is refused.
pub fn spec_for(option: &dyn ErasedOption, value: &ConfigValue) -> Result<String, String> {
    validate(&option.schema(), value).map_err(|e| e.to_string())?;
    let plain = match value {
        ConfigValue::Bool(b) => Some(b.to_string()),
        ConfigValue::Int(i) => Some(i.to_string()),
        ConfigValue::Str(s) => Some(s.clone()),
        ConfigValue::List(_) | ConfigValue::Record(_) => None,
    };
    let as_toml = config_value_to_toml(value).to_string();
    let mut refusal = None;
    for text in plain.into_iter().chain(std::iter::once(as_toml)) {
        if text.trim() != text || text.contains('\n') {
            continue;
        }
        match option.check(&text) {
            Ok(parsed) if &parsed == value => return Ok(text),
            Ok(_) => {}
            Err(e) => {
                refusal.get_or_insert(e);
            }
        }
    }
    Err(refusal.unwrap_or_else(|| {
        "this value cannot be set from here: `:set` trims the spaces at its ends".to_string()
    }))
}

/// Every key in `tree` that is not one of `options`, as a dotted name.
///
/// A table whose path leads to some option is walked into; a key that is an
/// option is its value, whatever its shape (a record option is a table). The
/// one name that is both, `display.indent-guides` beside
/// `display.indent-guides.char`, is walked into when it holds a table and
/// taken as the value otherwise.
fn unknown_keys(
    tree: &toml::Table,
    options: &HashMap<&str, &Arc<dyn ErasedOption>>,
) -> Vec<String> {
    let mut prefixes = HashSet::new();
    for name in options.keys() {
        for (i, _) in name.match_indices('.') {
            prefixes.insert(&name[..i]);
        }
    }
    let mut out = Vec::new();
    walk(tree, "", options, &prefixes, &mut out);
    out
}

fn walk(
    table: &toml::Table,
    prefix: &str,
    options: &HashMap<&str, &Arc<dyn ErasedOption>>,
    prefixes: &HashSet<&str>,
    out: &mut Vec<String>,
) {
    for (key, value) in table {
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        match value {
            toml::Value::Table(inner) if prefixes.contains(path.as_str()) => {
                walk(inner, &path, options, prefixes, out);
            }
            _ if options.contains_key(path.as_str()) => {}
            _ => out.push(path),
        }
    }
}

/// The zero-based line `offset` falls on.
fn line_of_offset(text: &str, offset: usize) -> u32 {
    let end = offset.min(text.len());
    u32::try_from(
        text.as_bytes()[..end]
            .iter()
            .filter(|&&b| b == b'\n')
            .count(),
    )
    .unwrap_or(u32::MAX)
}

/// The line that sets `name` as a `key = value` line, in either key form a
/// view writes (`a.b.c` or `"a.b.c"`, or with quoted segments). `None` for a
/// key set inside a `[table]`, whose line holds only its last segment.
pub fn line_of_key(text: &str, name: &str) -> Option<u32> {
    text.lines()
        .position(|line| key_of_line(line).as_deref() == Some(name))
        .and_then(|i| u32::try_from(i).ok())
}

/// The byte offset of the `=` that ends a line's key: the first one outside
/// a quoted key segment.
pub fn assignment(line: &str) -> Option<usize> {
    let mut quoted = false;
    for (i, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '=' if !quoted => return Some(i),
            _ => {}
        }
    }
    None
}

/// The option name a `key = value` line sets, with its quotes removed; `None`
/// for a comment, a blank line or a line with no `=`.
pub fn key_of_line(line: &str) -> Option<String> {
    let trimmed = line.trim_start();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('[') {
        return None;
    }
    let key = &trimmed[..assignment(trimmed)?];
    Some(
        key.split('.')
            .map(|segment| segment.trim().trim_matches('"'))
            .collect::<Vec<_>>()
            .join("."),
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_key_is_read_in_either_form_a_view_writes() {
        assert_eq!(
            key_of_line("ui.window.decorations = \"none\"").as_deref(),
            Some("ui.window.decorations")
        );
        assert_eq!(
            key_of_line("\"display.indent-guides\" = true").as_deref(),
            Some("display.indent-guides")
        );
        assert_eq!(
            key_of_line("  lsp.\"a b\".x=1").as_deref(),
            Some("lsp.a b.x")
        );
        assert_eq!(key_of_line("# ui.window.decorations = x"), None);
        assert_eq!(key_of_line("[ui.window]"), None);
        assert_eq!(key_of_line("\"a=b\" = 1").as_deref(), Some("a=b"));
        assert_eq!(key_of_line(""), None);
    }

    #[test]
    fn an_offset_is_on_the_line_its_newlines_say() {
        let text = "a\nbb\nccc";
        assert_eq!(line_of_offset(text, 0), 0);
        assert_eq!(line_of_offset(text, 2), 1);
        assert_eq!(line_of_offset(text, 5), 2);
        assert_eq!(line_of_offset(text, 99), 2);
    }
}
