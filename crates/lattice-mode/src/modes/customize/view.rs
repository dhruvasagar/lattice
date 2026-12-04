//! What a customize view holds, and the TOML it shows.
//!
//! A view is a related set of options: a group (`window`, `lsp`), a plugin's
//! namespace (`treesitter-context`), or the options one mode contributes
//! (`rust-mode`). Its text is valid `lattice.toml` — one `key = value` line per
//! option, with what is not editable (doc, default, where the value came from)
//! in the comments under it — so the vim grammar edits configuration like any
//! other text, and lists and records are the TOML values the user already
//! writes. See `docs/dev/architecture/customize.md` §2.
//!
//! The value comes first and its comments after, as Emacs's customize buffers
//! put them: the line the cursor is on starts the option's fold, so `<Tab>`
//! hides its doc and leaves the value, and a view with every fold closed is
//! the group's values and nothing else.
//!
//! Everything here is a pure function of the two registries: rendering is
//! O(options in the view) and runs on open and on refresh, never per
//! keystroke.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use lattice_config::{ConfigRegistry, ErasedOption, OptionDeclMetadata};

use crate::registry::ModeRegistry;
use crate::{ModeId, ModeKind};

/// One option in a view.
pub struct ViewOption {
    /// The option, live: its value is read when the view renders.
    pub option: Arc<dyn ErasedOption>,
    /// What the view's mode sets this option to while it is active, formatted
    /// as `:set` writes it. `None` outside a mode view.
    pub mode_sets: Option<String>,
}

/// A resolved view: its name, what it is, and its options sorted by name.
pub struct View {
    /// The name `:customize` was given (`window`, `rust-mode`).
    pub name: String,
    /// One line saying what the options are for.
    pub doc: String,
    /// The options, sorted by canonical name.
    pub options: Vec<ViewOption>,
}

/// What a view is, for listing it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewKind {
    /// A native option group or a plugin's namespace.
    Group,
    /// The options a mode contributes.
    Mode,
}

/// A view as the picker and `:customize <Tab>` list it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewEntry {
    /// The name that opens it.
    pub name: String,
    /// Group or mode.
    pub kind: ViewKind,
    /// One line saying what it holds.
    pub doc: String,
    /// How many options it shows.
    pub count: usize,
}

/// The buffer a view is shown in. One buffer per view, so opening the same
/// view again comes back to it.
pub fn buffer_name(view: &str) -> String {
    format!("*customize:{view}*")
}

/// The view a customize buffer shows, read back from its name.
pub fn view_of_buffer(buffer_name: &str) -> Option<&str> {
    buffer_name
        .strip_prefix("*customize:")?
        .strip_suffix('*')
        .filter(|v| !v.is_empty())
}

/// The native options of `group` that are offered for customizing.
fn native_group_options(group: &str) -> impl Iterator<Item = &'static OptionDeclMetadata> + '_ {
    lattice_config::OPTION_DECLS
        .iter()
        .copied()
        .filter(move |d| d.customizable && d.group_name == group)
}

/// Every customizable native option, by the type that declares it — how a
/// mode's override names the option it sets.
fn customizable_by_type() -> HashMap<std::any::TypeId, &'static OptionDeclMetadata> {
    lattice_config::OPTION_DECLS
        .iter()
        .copied()
        .filter(|d| d.customizable)
        .map(|d| ((d.type_id)(), d))
        .collect()
}

/// The customizable options `mode` contributes, with the value it sets each
/// to.
fn mode_options(
    mode: &dyn crate::mode::DynMode,
    config: &ConfigRegistry,
    by_type: &HashMap<std::any::TypeId, &'static OptionDeclMetadata>,
) -> Vec<ViewOption> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for ovr in mode.options().iter() {
        let Some(meta) = ovr.key.type_id().and_then(|t| by_type.get(&t)) else {
            continue;
        };
        let Some(option) = config.lookup(meta.name) else {
            continue;
        };
        if !seen.insert(option.name().to_string()) {
            continue;
        }
        let mode_sets = option.format_erased_value(&ovr.value);
        out.push(ViewOption { option, mode_sets });
    }
    out
}

/// Resolve `name` to the view it opens. A name ending in `-mode` is a mode's
/// view; anything else is a group or a plugin's namespace.
///
/// # Errors
///
/// A name that is no group, namespace or registered mode, said the way the
/// echo line shows it.
pub fn resolve(name: &str, config: &ConfigRegistry, modes: &ModeRegistry) -> Result<View, String> {
    if lattice_config::ends_with_mode_suffix(name) {
        let Some(mode) = modes.get(ModeId::new(name)) else {
            return Err(format!("customize: no mode named `{name}`"));
        };
        let kind = match mode.kind() {
            ModeKind::Major => "major",
            ModeKind::Minor => "minor",
        };
        let options = mode_options(mode.as_ref(), config, &customizable_by_type());
        return Ok(sorted(View {
            name: name.to_string(),
            doc: format!("Options the {kind} mode `{name}` sets while it is active."),
            options,
        }));
    }
    let mut options: Vec<ViewOption> = native_group_options(name)
        .filter_map(|d| config.lookup(d.name))
        .map(|option| ViewOption {
            option,
            mode_sets: None,
        })
        .collect();
    let group_doc = lattice_config::GROUP_DECLS
        .iter()
        .find(|g| g.name == name)
        .map(|g| first_line(g.doc));
    let plugin = lattice_config::plugin_option_groups(config).remove(name);
    let doc = match (group_doc, plugin.is_some()) {
        (Some(doc), _) => doc,
        (None, true) => format!("Options the `{name}` plugin contributes."),
        (None, false) => return Err(format!("customize: no group or mode named `{name}`")),
    };
    options.extend(plugin.into_iter().flatten().map(|option| ViewOption {
        option,
        mode_sets: None,
    }));
    Ok(sorted(View {
        name: name.to_string(),
        doc,
        options,
    }))
}

fn sorted(mut view: View) -> View {
    view.options
        .sort_by(|a, b| a.option.name().cmp(b.option.name()));
    view
}

/// Every view with at least one option to show: native groups, plugin
/// namespaces and modes, sorted by name.
pub fn entries(config: &ConfigRegistry, modes: &ModeRegistry) -> Vec<ViewEntry> {
    let mut out: BTreeMap<String, ViewEntry> = BTreeMap::new();
    for group in lattice_config::GROUP_DECLS.iter() {
        let count = native_group_options(group.name).count();
        if count > 0 {
            out.insert(
                group.name.to_string(),
                ViewEntry {
                    name: group.name.to_string(),
                    kind: ViewKind::Group,
                    doc: first_line(group.doc),
                    count,
                },
            );
        }
    }
    for (namespace, options) in lattice_config::plugin_option_groups(config) {
        out.entry(namespace.clone())
            .and_modify(|e| e.count += options.len())
            .or_insert_with(|| ViewEntry {
                doc: format!("Options the `{namespace}` plugin contributes."),
                name: namespace,
                kind: ViewKind::Group,
                count: options.len(),
            });
    }
    let by_type = customizable_by_type();
    for (id, mode) in modes.iter() {
        let count = mode_options(mode.as_ref(), config, &by_type).len();
        if count > 0 {
            out.insert(
                id.as_str().to_string(),
                ViewEntry {
                    name: id.as_str().to_string(),
                    kind: ViewKind::Mode,
                    doc: "Options this mode sets while it is active.".to_string(),
                    count,
                },
            );
        }
    }
    out.into_values().collect()
}

/// The first paragraph of a doc, as one line.
fn first_line(doc: &str) -> String {
    doc.lines()
        .map(str::trim)
        .skip_while(|l| l.is_empty())
        .take_while(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Every name that is a strict dotted prefix of a registered option's name:
/// `display.indent-guides` is one, because `display.indent-guides.char` is an
/// option too.
pub(crate) fn extended_names(config: &ConfigRegistry) -> HashSet<String> {
    let mut out = HashSet::new();
    for option in config.iter() {
        let name = option.name();
        for (i, _) in name.match_indices('.') {
            out.insert(name[..i].to_string());
        }
    }
    out
}

/// An option name as a TOML key.
///
/// Dotted, each segment bare where TOML allows it and quoted where it does
/// not, so the key reads back as the same path. Except for a name another
/// option's extends: TOML cannot hold a value at `display.indent-guides` and a
/// table there for `display.indent-guides.char`, so that one is written as a
/// single quoted key, `"display.indent-guides"`, which the loader reads as the
/// same name. [`value_in`] reads either form back.
fn toml_key(name: &str, extended: &HashSet<String>) -> String {
    if extended.contains(name) {
        return toml::Value::String(name.to_string()).to_string();
    }
    name.split('.')
        .map(|segment| {
            let bare = !segment.is_empty()
                && segment
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            if bare {
                segment.to_string()
            } else {
                toml::Value::String(segment.to_string()).to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(".")
}

/// The value a parsed view (or `lattice.toml`) holds for `name`, whether the
/// key is dotted (`ui.window.decorations`) or one quoted whole name
/// (`"display.indent-guides"`), the two forms a view writes.
pub fn value_in<'a>(tree: &'a toml::Table, name: &str) -> Option<&'a toml::Value> {
    tree.get(name)
        .or_else(|| lattice_config::lookup_dotted_path(tree, name))
}

/// The lines under an option's doc: its default, where its value came from,
/// its allowed values, and what a mode or a restart changes about it.
fn facts(config: &ConfigRegistry, entry: &ViewOption) -> Vec<String> {
    let option = &entry.option;
    let name = option.name();
    let current = option.get_formatted();
    let default = option.default_formatted();
    let source = if current == default {
        "default"
    } else if config.file_applied(name).as_deref() == Some(current.as_str()) {
        "from lattice.toml"
    } else {
        "set this session"
    };
    let mut line = format!("default {default} · {source}");
    if let Some(values) = option.enumerate_values() {
        line.push_str(&format!(" · one of {}", values.join(" | ")));
    }
    let mut out = vec![line];
    if config.startup_only().iter().any(|n| n == name) {
        out.push(match config.pending_restart(name) {
            Some(pending) => format!(
                "read once, at startup: {} stays in effect until a restart",
                pending.in_effect
            ),
            None => "read once, at startup: a change applies after a restart".to_string(),
        });
    }
    if let Some(sets) = &entry.mode_sets {
        out.push(format!(
            "while the mode is active it sets {sets}, over the value here"
        ));
    }
    if config.held_by(name, lattice_config::HeldSource::Init) {
        out.push("init.rs sets this too, after lattice.toml, at every start".to_string());
    }
    out
}

/// The view's text: a header saying what it is and how to change a value,
/// then one commented `key = value` block per option.
pub fn render(view: &View, config: &ConfigRegistry) -> String {
    let mut out = String::new();
    out.push_str(&format!("# customize :: {} — {}\n", view.name, view.doc));
    out.push_str(
        "# Edit a value, then :w to apply them all for this session. `gr` reads the values again.\n",
    );
    out.push_str("# :customize-save keeps the values in your lattice.toml.\n");
    if view.options.is_empty() {
        out.push_str("#\n# (nothing here to customize)\n");
        return out;
    }
    let extended = extended_names(config);
    for entry in &view.options {
        out.push('\n');
        let value = lattice_config::schema::config_value_to_toml(&entry.option.get_value());
        out.push_str(&format!(
            "{} = {value}\n",
            toml_key(entry.option.name(), &extended)
        ));
        for line in entry.option.doc().lines().map(str::trim) {
            if line.is_empty() {
                out.push_str("#\n");
            } else {
                out.push_str(&format!("# {line}\n"));
            }
        }
        for fact in facts(config, entry) {
            out.push_str(&format!("# {fact}\n"));
        }
    }
    out
}

/// One fold per option in a view's `lines`: from its `key = value` line over
/// the comments under it. The fold's identity is the option's name, so a fold
/// stays closed across a re-render and an edit of the value.
///
/// Read from the text rather than from the view, because the text is what is
/// on screen: a line the user added or removed moves the folds with it. A
/// value the user spread over several lines (an array, one item a line) has
/// no comment directly under its key, so its doc does not fold; a view
/// writes every value on one line.
pub fn option_folds<S: AsRef<str>>(lines: &[S]) -> Vec<lattice_core::Fold> {
    use std::hash::{Hash, Hasher};
    let lines: Vec<&str> = lines.iter().map(|l| l.as_ref()).collect();
    let mut folds = Vec::new();
    for (start, line) in lines.iter().enumerate() {
        let Some(key) = super::apply::key_of_line(line) else {
            continue;
        };
        let comments = lines[start + 1..]
            .iter()
            .take_while(|l| l.trim_start().starts_with('#'))
            .count();
        if comments == 0 {
            continue;
        }
        let (Ok(start_line), Ok(end_line)) =
            (u32::try_from(start), u32::try_from(start + comments))
        else {
            continue;
        };
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        "customize:option".hash(&mut hasher);
        key.hash(&mut hasher);
        folds.push(lattice_core::Fold {
            start_line,
            end_line,
            closed: false,
            identity: Some(hasher.finish()),
        });
    }
    folds
}

/// The line the cursor starts on: the first option's `key = value`, so the
/// first motion is on something editable rather than in the header.
pub fn first_value_line(text: &str) -> Option<u32> {
    text.lines()
        .position(|l| !l.is_empty() && !l.starts_with('#'))
        .and_then(|i| u32::try_from(i).ok())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_buffer_name_reads_back_as_its_view() {
        assert_eq!(view_of_buffer(&buffer_name("window")), Some("window"));
        assert_eq!(view_of_buffer(&buffer_name("rust-mode")), Some("rust-mode"));
        assert_eq!(view_of_buffer("*customize:*"), None);
        assert_eq!(view_of_buffer("*messages*"), None);
    }

    #[test]
    fn a_key_segment_toml_cannot_write_bare_is_quoted() {
        let none = HashSet::new();
        assert_eq!(
            toml_key("ui.window.decorations", &none),
            "ui.window.decorations"
        );
        assert_eq!(
            toml_key("treesitter-context.max_lines", &none),
            "treesitter-context.max_lines"
        );
        assert_eq!(toml_key("lsp.a b.x", &none), "lsp.\"a b\".x");
    }

    #[test]
    fn a_name_another_extends_is_one_quoted_key_and_reads_back() {
        let extended: HashSet<String> = ["display.indent-guides".to_string()].into();
        let key = toml_key("display.indent-guides", &extended);
        assert_eq!(key, "\"display.indent-guides\"");
        let text = format!("{key} = false\ndisplay.indent-guides.char = \"|\"\n");
        let tree: toml::Table = toml::from_str(&text).unwrap();
        assert_eq!(
            value_in(&tree, "display.indent-guides"),
            Some(&toml::Value::Boolean(false))
        );
        assert_eq!(
            value_in(&tree, "display.indent-guides.char"),
            Some(&toml::Value::String("|".into()))
        );
    }

    fn folds_of(text: &str) -> Vec<lattice_core::Fold> {
        option_folds(&text.lines().collect::<Vec<_>>())
    }

    #[test]
    fn each_option_folds_its_comments_under_its_value() {
        let text = "# customize :: w — doc\n# edit\n\na = 1\n# doc a\n# default 0\n\nb = 2\n\nc = 3\n# doc c\n";
        let folds = folds_of(text);
        let spans: Vec<(u32, u32)> = folds.iter().map(|f| (f.start_line, f.end_line)).collect();
        // `b` has no comments under it, so nothing to fold.
        assert_eq!(spans, vec![(3, 5), (9, 10)]);
        // The identity is the key's, not the line's: it survives a move.
        let moved = folds_of(&format!("\n\n{text}"));
        assert_eq!(moved[0].start_line, 5);
        assert_eq!(moved[0].identity, folds[0].identity);
        assert_ne!(folds[0].identity, folds[1].identity);
        // With the blank line between two options deleted, each fold still
        // ends at its own comments rather than taking the next value.
        let joined: Vec<(u32, u32)> = folds_of("a = 1\n# doc a\nb = 2\n# doc b\n")
            .iter()
            .map(|f| (f.start_line, f.end_line))
            .collect();
        assert_eq!(joined, vec![(0, 1), (2, 3)]);
    }

    #[test]
    fn the_first_value_line_skips_the_comments() {
        let text = "# header\n# more\n\n# doc\na = 1\n";
        assert_eq!(first_value_line(text), Some(4));
        assert_eq!(first_value_line("# only comments\n"), None);
    }
}
