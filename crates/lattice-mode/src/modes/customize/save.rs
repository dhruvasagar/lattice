//! `:customize-save`: keep a view's values in the user's `lattice.toml`.
//!
//! `:w` applies a view for the session; saving writes every option of the
//! view whose value differs from what the file sets (`customize.md` §3). The file is
//! edited in place with `toml_edit`, so its comments, its order and the
//! user's choice of dotted keys or `[tables]` survive: a key the file already
//! sets is changed where it is, and a key it does not is added as a dotted
//! key in the file's top section, so it can never land inside a table the
//! file ends with.
//!
//! The file is read off the editor thread and the merge runs when the read
//! lands, through the inbound primitive. The write goes through
//! `Effect::WriteToFile`, the document pipeline every cross-file write uses,
//! so a `lattice.toml` open in a buffer sees the change and `u` covers it.

use std::path::PathBuf;

use lattice_config::ConfigValue;
use lattice_config::schema::{config_value_to_toml, toml_to_config_value};

use super::view::value_in;
use lattice_grammar::effect::{EchoLevel, Effect, FileAnchor};

/// One option a save may write: what it holds now and its default.
#[derive(Clone, Debug, PartialEq)]
pub struct Wanted {
    /// The option's name.
    pub name: String,
    /// What the option holds now.
    pub value: ConfigValue,
    /// Its default, which a file that does not set it already means. `None`
    /// when it could not be read back, so the value is written whatever it is.
    pub default: Option<ConfigValue>,
    /// Written as one quoted key, because another option's name extends it
    /// (`"display.indent-guides"` beside `display.indent-guides.char`).
    pub whole_key: bool,
    /// The user's `init.rs` sets it too, after `lattice.toml` at every start,
    /// so what is saved here is not what the option will hold.
    pub set_by_init: bool,
}

/// A file's text with the wanted values merged in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Merged {
    /// The new text of the file.
    pub text: String,
    /// The options whose value the file now holds differently, in order.
    pub written: Vec<String>,
}

/// Merge `wanted` into `text`, a `lattice.toml`.
///
/// An option is written when the file sets it to something else, or when the
/// file does not set it and it holds something other than its default. The
/// file is read the way the loader reads it ([`value_in`]): one quoted whole
/// name first, then the dotted path, whether as dotted keys, `[tables]` or
/// inline tables. A value the loader could not take (a float where an integer
/// goes) counts as different, so the save replaces it.
pub fn merge(text: &str, wanted: &[Wanted]) -> Result<Merged, String> {
    let not_toml = |e: String| format!("lattice.toml is not TOML: {e}");
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e: toml_edit::TomlError| not_toml(e.message().to_string()))?;
    let tree: toml::Table = text
        .parse()
        .map_err(|e: toml::de::Error| not_toml(e.message().to_string()))?;
    let mut written = Vec::new();
    for want in wanted {
        let unchanged = match value_in(&tree, &want.name).map(toml_to_config_value) {
            Some(Ok(in_file)) => in_file == want.value,
            Some(Err(_)) => false,
            None => want.default.as_ref() == Some(&want.value),
        };
        if unchanged {
            continue;
        }
        write(&mut doc, want).map_err(|e| format!("{}: {e}", want.name))?;
        written.push(want.name.clone());
    }
    Ok(Merged {
        text: doc.to_string(),
        written,
    })
}

/// Set `want`'s option in `doc` where the file already sets it, in the form
/// it uses there; otherwise add it, as one quoted key when another option's
/// name extends it and as a dotted key in the top section when not.
fn write(doc: &mut toml_edit::DocumentMut, want: &Wanted) -> Result<(), String> {
    let new: toml_edit::Value = config_value_to_toml(&want.value)
        .to_string()
        .parse()
        .map_err(|e: toml_edit::TomlError| e.message().to_string())?;
    let root = doc.as_table_mut();
    if want.name.contains('.')
        && let Some(item) = root.get_mut(&want.name)
    {
        replace(item, new);
        return Ok(());
    }
    let dotted: Vec<&str> = want.name.split('.').collect();
    if let Some(item) = item_at(root, &dotted) {
        replace(item, new);
        return Ok(());
    }
    if want.whole_key {
        root.insert(&want.name, toml_edit::Item::Value(new));
        return Ok(());
    }
    let Some((last, parents)) = dotted.split_last() else {
        return Ok(());
    };
    let mut table: &mut dyn toml_edit::TableLike = root;
    for segment in parents {
        let item = table.entry(segment).or_insert_with(|| {
            let mut created = toml_edit::Table::new();
            created.set_implicit(true);
            created.set_dotted(true);
            toml_edit::Item::Table(created)
        });
        table = item
            .as_table_like_mut()
            .ok_or_else(|| format!("lattice.toml sets `{segment}` to a value, not a table"))?;
    }
    table.insert(last, toml_edit::Item::Value(new));
    Ok(())
}

/// The item the file holds at the dotted `path`, if it holds one.
fn item_at<'a>(
    table: &'a mut dyn toml_edit::TableLike,
    path: &[&str],
) -> Option<&'a mut toml_edit::Item> {
    let (last, parents) = path.split_last()?;
    let mut table = table;
    for segment in parents {
        table = table.get_mut(segment)?.as_table_like_mut()?;
    }
    table.get_mut(last)
}

/// Put `new` in `item`'s place. A value keeps the comments around it; a
/// `[table]` or `[[array]]` the option was written as becomes the value.
fn replace(item: &mut toml_edit::Item, mut new: toml_edit::Value) {
    match item.as_value_mut() {
        Some(old) => {
            *new.decor_mut() = old.decor().clone();
            *old = new;
        }
        None => *item = toml_edit::Item::Value(new),
    }
}

/// What a save read: the file, its text (or why it could not be read), and
/// the values to merge into it.
#[derive(Debug)]
pub struct Loaded {
    /// The file to write.
    pub path: PathBuf,
    /// Its text, empty when it does not exist yet.
    pub text: Result<String, String>,
    /// The view's options.
    pub wanted: Vec<Wanted>,
}

/// Reads the file off the editor thread and hands it back through the
/// inbound primitive, whose send wakes the editor.
#[derive(Clone)]
pub struct Saver {
    runtime: tokio::runtime::Handle,
    loaded: crate::inbound::InboundBus<Loaded>,
}

impl Saver {
    /// A saver reading on `runtime` and answering on `loaded`.
    pub fn new(
        runtime: tokio::runtime::Handle,
        loaded: crate::inbound::InboundBus<Loaded>,
    ) -> Self {
        Self { runtime, loaded }
    }

    /// Read `path` off the editor thread, then merge `wanted` into it.
    pub fn load(&self, path: PathBuf, wanted: Vec<Wanted>) {
        let loaded = self.loaded.clone();
        self.runtime.spawn_blocking(move || {
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => Ok(text),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
                Err(e) => Err(format!("cannot read {}: {e}", path.display())),
            };
            if loaded.send(Loaded { path, text, wanted }).is_err() {
                tracing::debug!("customize-save: the editor stopped before the file was read");
            }
        });
    }
}

/// What a read file turns into: the write and, once it has landed, the
/// report, or why there is nothing to write.
///
/// The report is an echo after the write in one batch: a write that does not
/// land stops the batch, so it is never reported as saved.
pub fn effects_for(loaded: Loaded) -> Vec<Effect> {
    let text = match loaded.text {
        Ok(text) => text,
        Err(e) => return vec![echo(EchoLevel::Error, format!("customize-save: {e}"))],
    };
    let merged = match merge(&text, &loaded.wanted) {
        Ok(merged) => merged,
        Err(e) => return vec![echo(EchoLevel::Error, format!("customize-save: {e}"))],
    };
    if merged.written.is_empty() {
        return vec![echo(
            EchoLevel::Info,
            format!(
                "customize-save: {} already has these values",
                loaded.path.display()
            ),
        )];
    }
    let overridden: Vec<&str> = loaded
        .wanted
        .iter()
        .filter(|w| w.set_by_init && merged.written.contains(&w.name))
        .map(|w| w.name.as_str())
        .collect();
    let count = match merged.written.len() {
        1 => format!("`{}`", merged.written[0]),
        n => format!("{n} options"),
    };
    let report = if overridden.is_empty() {
        echo(
            EchoLevel::Info,
            format!("customize-save: wrote {count} to {}", loaded.path.display()),
        )
    } else {
        echo(
            EchoLevel::Warn,
            format!(
                "customize-save: wrote {count} to {}, but init.rs also sets {}, \
                 and it applies after lattice.toml",
                loaded.path.display(),
                overridden.join(", ")
            ),
        )
    };
    vec![Effect::Many(vec![
        Effect::WriteToFile {
            path: loaded.path,
            anchor: FileAnchor::Whole,
            text: merged.text,
            cut: None,
            create_parents: true,
            save: true,
        },
        report,
    ])]
}

fn echo(level: EchoLevel, text: String) -> Effect {
    Effect::Echo { level, text }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;

    fn want(name: &str, value: ConfigValue, default: ConfigValue) -> Wanted {
        Wanted {
            name: name.to_string(),
            value,
            default: Some(default),
            whole_key: false,
            set_by_init: false,
        }
    }

    fn s(v: &str) -> ConfigValue {
        ConfigValue::Str(v.to_string())
    }

    #[test]
    fn a_key_in_a_table_changes_where_it_is_and_keeps_its_comments() {
        let text = "# mine\n[ui.window]\n# chrome\ndecorations = \"full\" # was full\n";
        let merged = merge(text, &[want("ui.window.decorations", s("none"), s("full"))]).unwrap();
        assert_eq!(
            merged.text,
            "# mine\n[ui.window]\n# chrome\ndecorations = \"none\" # was full\n"
        );
        assert_eq!(merged.written, vec!["ui.window.decorations"]);
    }

    #[test]
    fn a_key_the_file_lacks_is_added_above_its_tables() {
        let text = "tabstop = 4\n\n[lsp]\nenabled = true\n";
        let merged = merge(
            text,
            &[want(
                "ui.window.start-maximized",
                ConfigValue::Bool(true),
                ConfigValue::Bool(false),
            )],
        )
        .unwrap();
        let reread: toml::Table = merged.text.parse().unwrap();
        assert_eq!(
            crate::modes::customize::view::value_in(&reread, "ui.window.start-maximized"),
            Some(&toml::Value::Boolean(true))
        );
        assert!(
            merged.text.find("start-maximized").unwrap() < merged.text.find("[lsp]").unwrap(),
            "added before the first table, not inside it:\n{}",
            merged.text
        );
        assert!(merged.text.contains("[lsp]\nenabled = true"));
    }

    #[test]
    fn what_the_file_already_means_is_not_written() {
        let text = "[ui.window]\ndecorations = \"none\"\n";
        let merged = merge(
            text,
            &[
                want("ui.window.decorations", s("none"), s("full")),
                // Not in the file, and at its default: the file means it.
                want(
                    "ui.window.start-maximized",
                    ConfigValue::Bool(false),
                    ConfigValue::Bool(false),
                ),
            ],
        )
        .unwrap();
        assert_eq!(merged.text, text);
        assert!(merged.written.is_empty());
    }

    #[test]
    fn a_default_the_file_overrides_is_written_back() {
        let merged = merge(
            "[ui.window]\ndecorations = \"none\"\n",
            &[want("ui.window.decorations", s("full"), s("full"))],
        )
        .unwrap();
        assert_eq!(merged.text, "[ui.window]\ndecorations = \"full\"\n");
    }

    #[test]
    fn a_whole_key_name_is_one_quoted_key() {
        let mut wanted = want(
            "display.indent-guides",
            ConfigValue::Bool(true),
            ConfigValue::Bool(false),
        );
        wanted.whole_key = true;
        let merged = merge("", &[wanted]).unwrap();
        assert_eq!(merged.text.trim(), "\"display.indent-guides\" = true");
    }

    fn loaded(text: &str, wanted: Vec<Wanted>) -> Loaded {
        Loaded {
            path: PathBuf::from("/conf/lattice.toml"),
            text: Ok(text.to_string()),
            wanted,
        }
    }

    fn echoed(effect: &Effect) -> Option<(EchoLevel, &str)> {
        match effect {
            Effect::Echo { level, text } => Some((*level, text.as_str())),
            _ => None,
        }
    }

    #[test]
    fn the_report_follows_the_write_and_warns_of_what_init_rs_sets() {
        let mut by_init = want("ui.window.decorations", s("none"), s("full"));
        by_init.set_by_init = true;
        let effects = effects_for(loaded("", vec![by_init]));
        let [Effect::Many(batch)] = effects.as_slice() else {
            panic!("one batch: {effects:?}");
        };
        assert!(
            matches!(
                &batch[0],
                Effect::WriteToFile {
                    save: true,
                    anchor: FileAnchor::Whole,
                    ..
                }
            ),
            "{batch:?}"
        );
        let (level, text) = echoed(&batch[1]).unwrap();
        assert_eq!(level, EchoLevel::Warn);
        assert!(
            text.contains("init.rs also sets ui.window.decorations"),
            "{text}"
        );
    }

    #[test]
    fn an_option_init_rs_sets_but_the_save_leaves_is_not_named() {
        let mut by_init = want("a.b", s("x"), s("x"));
        by_init.set_by_init = true;
        let effects = effects_for(loaded("", vec![by_init, want("a.c", s("new"), s("old"))]));
        let [Effect::Many(batch)] = effects.as_slice() else {
            panic!("one batch: {effects:?}");
        };
        let (level, text) = echoed(&batch[1]).unwrap();
        assert_eq!(level, EchoLevel::Info, "{text}");
        assert!(text.contains("wrote `a.c` to /conf/lattice.toml"), "{text}");
    }

    #[test]
    fn nothing_to_write_says_so_and_writes_nothing() {
        let effects = effects_for(loaded("a.b = \"x\"\n", vec![want("a.b", s("x"), s("y"))]));
        let [effect] = effects.as_slice() else {
            panic!("one echo: {effects:?}");
        };
        let (level, text) = echoed(effect).unwrap();
        assert_eq!(level, EchoLevel::Info);
        assert!(text.contains("already has these values"), "{text}");
    }

    #[test]
    fn a_default_that_cannot_be_read_back_is_written() {
        let mut unknown = want("a.b", s("x"), s("x"));
        unknown.default = None;
        assert_eq!(merge("", &[unknown]).unwrap().written, vec!["a.b"]);
    }

    #[test]
    fn a_value_is_changed_in_whichever_form_the_file_wrote_it() {
        // A quoted whole name for an option written dotted by default, and a
        // dotted path for one written whole by default.
        let mut whole = want(
            "display.indent-guides",
            ConfigValue::Bool(true),
            ConfigValue::Bool(false),
        );
        whole.whole_key = true;
        let text = "\"ui.window.decorations\" = \"full\"\ndisplay.indent-guides = false\n";
        let merged = merge(
            text,
            &[want("ui.window.decorations", s("none"), s("full")), whole],
        )
        .unwrap();
        assert_eq!(
            merged.text,
            "\"ui.window.decorations\" = \"none\"\ndisplay.indent-guides = true\n"
        );
    }

    #[test]
    fn a_value_written_as_a_table_is_read_and_replaced() {
        let list = |items: &[&str]| ConfigValue::List(items.iter().map(|i| s(i)).collect());
        let text = "[a]\nb = { c = 1 }\n\n[[x.y]]\nname = \"one\"\n";
        // The table `a.b` holds what the option holds: nothing to write.
        let mut table = std::collections::BTreeMap::new();
        table.insert("c".to_string(), ConfigValue::Int(1));
        let same = want(
            "a.b",
            ConfigValue::Record(table.clone()),
            ConfigValue::Record(table),
        );
        assert!(merge(text, &[same]).unwrap().written.is_empty());
        // The array of tables `x.y` is the option's value, so a save replaces it.
        let merged = merge(text, &[want("x.y", list(&["two"]), list(&[]))]).unwrap();
        let reread: toml::Table = merged.text.parse().unwrap();
        assert_eq!(
            value_in(&reread, "x.y"),
            Some(&toml::Value::Array(vec![toml::Value::String("two".into())])),
            "{}",
            merged.text
        );
    }

    #[test]
    fn a_value_the_loader_cannot_take_is_replaced_even_with_the_default() {
        let merged = merge(
            "a.b = 1.5\n",
            &[want("a.b", ConfigValue::Int(1), ConfigValue::Int(1))],
        )
        .unwrap();
        assert_eq!(merged.text, "a.b = 1\n");
    }

    #[test]
    fn a_file_that_is_not_toml_is_left_alone() {
        let err = merge("[ui", &[want("a.b", s("x"), s("y"))]).unwrap_err();
        assert!(err.starts_with("lattice.toml is not TOML"), "{err}");
    }
}
