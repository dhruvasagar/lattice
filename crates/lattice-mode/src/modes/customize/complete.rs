//! Completing a value in a customize view: the values the option on the
//! cursor's line allows, each with its doc.
//!
//! An insert-mode completion source, contributed by `customize-mode` while it
//! is active, so `<C-Space>` and the popup work as they do in any buffer. It
//! offers values only after the line's `=`, and only for an option whose
//! values are a known set: an enum's forms, or `true` / `false`. A free-form
//! value (a number, a string, a list) has nothing to offer.
//!
//! An enum's value is a TOML string, so it goes between quotes. Inside the
//! quotes the candidate replaces the word typed there; typed bare, it is
//! inserted with its quotes, so accepting always leaves valid TOML.
//!
//! The host replaces the word before the cursor, and a word stops at `-`,
//! which enum values contain (`cursor-line`). So the part of the value typed
//! before that word is matched here: only values that start with it are
//! offered, each as the rest that replaces the word. After the value's
//! closing quote no value starts with what was typed, so nothing is offered.

use std::sync::Arc;

use lattice_completion::{
    CandidateData, CandidateKind, InsertContext, RawCandidate, SourceId, SyncCompletionSource,
};
use lattice_config::ConfigRegistry;

use super::apply::{assignment, key_of_line};

/// The source's id, as `:describe-mode customize-mode` names it.
pub const SOURCE_ID: &str = "gen:customize-value";

/// Above LSP (200), snippets (150) and buffer words (100): in a view, the
/// option's own values are what the cursor is after, and buffer words would
/// otherwise offer every other option's value beside them.
pub const DEFAULT_PRIORITY: u32 = 300;

/// The values of the option on the cursor's line.
pub struct ValueSource {
    config: Arc<ConfigRegistry>,
}

impl std::fmt::Debug for ValueSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ValueSource").finish_non_exhaustive()
    }
}

impl ValueSource {
    /// A source reading options from `config`.
    pub fn new(config: Arc<ConfigRegistry>) -> Self {
        Self { config }
    }
}

impl SyncCompletionSource for ValueSource {
    fn produce(&self, ctx: &InsertContext<'_>) -> Vec<RawCandidate> {
        let Some(line) = ctx.buffer.line(ctx.cursor.line) else {
            return Vec::new();
        };
        let Some(name) = key_of_line(&line) else {
            return Vec::new();
        };
        let Some(equals) = assignment(&line) else {
            return Vec::new();
        };
        let anchor = (ctx.anchor.byte as usize).min(line.len());
        if anchor <= equals || !line.is_char_boundary(anchor) {
            return Vec::new();
        }
        let after = &line[equals + 1..anchor];
        let typed = after.trim_start();
        let (quoted, typed) = match typed.strip_prefix('"') {
            Some(inside) => (true, inside),
            None => (false, typed),
        };
        let Some(option) = self.config.lookup(&name) else {
            return Vec::new();
        };
        let values: Vec<(String, String, bool)> = if option.is_bool() {
            ["true", "false"]
                .into_iter()
                .map(|v| (v.to_string(), String::new(), false))
                .collect()
        } else if let Some(values) = option.enumerate_values_with_docs() {
            values
                .into_iter()
                .map(|v| (v.form.to_string(), v.doc.to_string(), true))
                .collect()
        } else {
            return Vec::new();
        };
        values
            .into_iter()
            .filter_map(|(value, doc, is_string)| {
                let rest = value.strip_prefix(typed)?.to_string();
                Some((value, rest, doc, is_string))
            })
            .map(|(value, rest, doc, is_string)| RawCandidate {
                insert_text: (is_string && !quoted && typed.is_empty())
                    .then(|| format!("\"{value}\"")),
                display: value.clone(),
                kind: CandidateKind::Option,
                data: CandidateData::OptionValue {
                    option_name: name.clone(),
                    value: value.clone(),
                    doc,
                },
                source: Some(SourceId::new(SOURCE_ID)),
                accept_action: None,
                annotations: Vec::new(),
                display_spans: Vec::new(),
                text: rest,
            })
            .collect()
    }
}
