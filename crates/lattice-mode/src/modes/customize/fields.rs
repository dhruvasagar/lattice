//! The fields of a customize view: each option's value, typed by what the
//! option holds.
//!
//! A switch's `true` / `false` is a toggle, an enum's value a choice, any
//! other single value (a number, a string, a path) text. A list or a table is
//! not a field: it is edited as text, and a widget over part of it would hide
//! the rest. A value the option could not hold, such as a word where a switch
//! goes, is not one either: the line's error mark says what is wrong with it,
//! and a widget would draw it as if it were fine.

use std::sync::Arc;

use lattice_config::ConfigRegistry;
use lattice_core::{FieldKind, FieldSource, FieldSpan};

use super::apply::{assignment, key_of_line};

/// The fields of a view's lines, read from the options in `config`.
pub struct ValueFields {
    config: Arc<ConfigRegistry>,
}

impl std::fmt::Debug for ValueFields {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ValueFields").finish_non_exhaustive()
    }
}

impl ValueFields {
    /// Fields typed by the options in `config`.
    pub fn new(config: Arc<ConfigRegistry>) -> Self {
        Self { config }
    }
}

impl FieldSource for ValueFields {
    fn fields(&self, line: &str) -> Vec<FieldSpan> {
        let Some(name) = key_of_line(line) else {
            return Vec::new();
        };
        let Some(equals) = assignment(line) else {
            return Vec::new();
        };
        let Some((start, end)) = value_extent(line, equals + 1) else {
            return Vec::new();
        };
        let Some(option) = self.config.lookup(&name) else {
            return Vec::new();
        };
        let value = &line[start..end];
        let kind = if option.is_bool() {
            match value {
                "true" => FieldKind::Toggle { on: true },
                "false" => FieldKind::Toggle { on: false },
                _ => return Vec::new(),
            }
        } else if option.enumerate_values().is_some() {
            FieldKind::Choice
        } else {
            FieldKind::Text
        };
        vec![FieldSpan {
            start: start as u32,
            end: end as u32,
            kind,
        }]
    }
}

/// The bytes of the single value that starts at or after `from`: a quoted
/// string with its quotes, or a bare word up to a space or a comment. `None`
/// for no value, or for a list or a table.
fn value_extent(line: &str, from: usize) -> Option<(usize, usize)> {
    let rest = line.get(from..)?;
    let start = from + (rest.len() - rest.trim_start().len());
    let value = &line[start..];
    match value.chars().next()? {
        '[' | '{' => None,
        '"' => {
            let mut escaped = false;
            for (i, c) in value.char_indices().skip(1) {
                match c {
                    _ if escaped => escaped = false,
                    '\\' => escaped = true,
                    '"' => return Some((start, start + i + 1)),
                    _ => {}
                }
            }
            // Not closed yet, as while it is being typed: the rest is the value.
            Some((start, line.len()))
        }
        _ => {
            let len = value
                .find(|c: char| c.is_whitespace() || c == '#')
                .unwrap_or(value.len());
            // `a = # note`: a comment where the value goes is no value.
            (len > 0).then_some((start, start + len))
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_value_is_its_quoted_string_or_its_bare_word() {
        fn extent(line: &str) -> Option<&str> {
            let equals = assignment(line).unwrap();
            value_extent(line, equals + 1).map(|(s, e)| &line[s..e])
        }
        assert_eq!(extent("a = \"x # y\" # note"), Some("\"x # y\""));
        assert_eq!(extent("a = \"say \\\"hi\\\"\""), Some("\"say \\\"hi\\\"\""));
        assert_eq!(extent("a = 42 # note"), Some("42"));
        assert_eq!(extent("a = \"open"), Some("\"open"));
        assert_eq!(extent("a = [1, 2]"), None);
        assert_eq!(extent("a = { b = 1 }"), None);
        assert_eq!(extent("a =   "), None);
        assert_eq!(extent("a = # note"), None);
        assert_eq!(extent("a = \"é\" # ü"), Some("\"é\""));
    }
}
