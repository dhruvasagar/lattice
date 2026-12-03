//! `gf`, `gF`, `<C-w>f` and `gx`: the file or URL named in the text.
//!
//! The name comes from the text under the cursor, or from the Visual
//! selection when there is one. It is read as vim reads it: the run of
//! file-name characters at the cursor, or the first one after it on the line.
//! A URL is recognised by its `scheme://`, and a `file://` URL is a file.
//!
//! A relative name is looked for beside the current file, then in the
//! project, then in the working directory, and the first that exists wins.
//! Vim looks beside the file and in the working directory; the project root
//! sits between them because a path printed by a build or a search is
//! usually relative to it.
//!
//! What happens next is the editor's: a text file, an image or a PDF opens
//! in lattice, a directory opens in oil, and a URL or a file lattice cannot
//! show goes to the system's handler. Modes that give `gf` or `gx` a meaning
//! of their own (an LSP document link, a chat's sources, a viewer's file)
//! bind them on their own layer, which wins over these.
//!
//! Design: `docs/dev/architecture/goto-file.md`.

use std::path::{Component, Path, PathBuf};

use lattice_grammar::{GotoFile, ModalState};
use lattice_protocol::position::Position;
use lattice_protocol::selection::VisualMode;

use crate::action::EchoLevel;
use crate::dispatch::{DoEditOutcome, RendererSignal};
use crate::editor::Editor;
use crate::state::PositionSource;

/// What the text at the cursor names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Named {
    /// A URL for the system's handler, such as a web page.
    Url(String),
    /// A file as written, with the line and column written after it, both
    /// counted from 1.
    File {
        /// The name as it appears in the text.
        name: String,
        /// The line after the name (`name:12`), if any.
        line: Option<u32>,
        /// The column after the line (`name:12:5`), if any.
        column: Option<u32>,
    },
}

impl Named {
    fn file(name: &str) -> Self {
        Self::File {
            name: name.to_string(),
            line: None,
            column: None,
        }
    }
}

/// The name under the cursor at `byte` in `line`, or the first one after it.
pub fn named_at(line: &str, byte: usize) -> Option<Named> {
    named_at_with(line, byte, cfg!(windows))
}

/// The name a Visual selection spells. The whole selection is the name, so
/// a name with spaces in it can be opened; a `:12` or `:12:5` at its end is
/// the line and column.
pub fn named_in(selection: &str) -> Option<Named> {
    let text = selection.trim();
    if text.is_empty() || text.contains('\n') {
        return None;
    }
    if let Some(start) = scheme_start(text)
        && start == 0
    {
        return Some(url_or_file(text));
    }
    let (name, line, column) = split_position(text);
    (!name.is_empty()).then(|| Named::File {
        name: name.to_string(),
        line,
        column,
    })
}

/// [`named_at`] with the platform as a parameter, so both rules are tested
/// everywhere. On Windows `\` is part of a name and `C:` starts one.
fn named_at_with(line: &str, byte: usize, windows: bool) -> Option<Named> {
    let is_name = |c: char| is_name_char(c, windows);
    let line = line.trim_end_matches(['\n', '\r']);
    let mut at = byte.min(line.len());
    while !line.is_char_boundary(at) {
        at -= 1;
    }
    // A cursor past the end of the line (where `$` and `A` leave it) is on
    // the last character.
    if at == line.len() {
        at -= line.chars().next_back().map_or(0, char::len_utf8);
    }
    // On the name, or the first one after the cursor, as vim's `gf` does.
    let start = at + line[at..].find(is_name)?;

    if let Some(url) = url_around(line, start) {
        return Some(url_or_file(&url));
    }

    let mut begin = start
        - line[..start]
            .chars()
            .rev()
            .take_while(|&c| is_name(c))
            .map(char::len_utf8)
            .sum::<usize>();
    let mut end = start
        + line[start..]
            .chars()
            .take_while(|&c| is_name(c))
            .map(char::len_utf8)
            .sum::<usize>();
    if windows {
        (begin, end) = with_drive(line, begin, end, is_name);
    }

    let name = trim_trailing_punctuation(&line[begin..end]);
    if name.is_empty() {
        return None;
    }
    let (line_no, column) = position_after(&line[begin + name.len()..]);
    Some(Named::File {
        name: name.to_string(),
        line: line_no,
        column,
    })
}

/// The characters of a file name: vim's default `isfname`, plus `@` (as in
/// `node_modules/@types`), plus `\` on Windows. `:` is left out so that
/// `main.rs:12` ends at the name.
fn is_name_char(c: char, windows: bool) -> bool {
    c.is_alphanumeric() || "/.-_+,#$%~=@".contains(c) || (windows && c == '\\')
}

/// A Windows drive (`C:`) before the name `begin..end`, or after it when
/// the cursor was on the drive letter: the name widened to take it in.
fn with_drive(
    line: &str,
    begin: usize,
    end: usize,
    is_name: impl Fn(char) -> bool,
) -> (usize, usize) {
    let bytes = line.as_bytes();
    let is_drive_at = |i: usize| {
        bytes.get(i).is_some_and(u8::is_ascii_alphabetic)
            && bytes.get(i + 1) == Some(&b':')
            && matches!(bytes.get(i + 2), Some(b'\\' | b'/'))
            && (i == 0 || !line[..i].chars().next_back().is_some_and(&is_name))
    };
    if begin >= 2 && is_drive_at(begin - 2) {
        return (begin - 2, end);
    }
    if end == begin + 1 && is_drive_at(begin) {
        let rest = end + 1;
        let more = line[rest..]
            .chars()
            .take_while(|&c| is_name(c))
            .map(char::len_utf8)
            .sum::<usize>();
        return (begin, rest + more);
    }
    (begin, end)
}

/// A name that ends a sentence or a list loses the `.` or `,` after it. A
/// name that is only dots (`..`), or a `.` after a `/` or another `.`, keeps
/// it.
fn trim_trailing_punctuation(name: &str) -> &str {
    let mut name = name;
    loop {
        let shorter = if let Some(rest) = name.strip_suffix(',') {
            rest
        } else if let Some(rest) = name.strip_suffix('.')
            && !rest.is_empty()
            && !rest.ends_with(['.', '/'])
        {
            rest
        } else {
            return name;
        };
        name = shorter;
    }
}

/// The line and column written right after a name: `:12`, `:12:5`, `(12)`,
/// `(12,5)`, or Python's `", line 12`.
fn position_after(rest: &str) -> (Option<u32>, Option<u32>) {
    if let Some(after) = rest.strip_prefix(':')
        && let Some((line, after)) = number(after)
    {
        let column = after.strip_prefix(':').and_then(number).map(|(c, _)| c);
        return (Some(line), column);
    }
    if let Some(after) = rest.strip_prefix('(')
        && let Some((line, after)) = number(after)
    {
        let column = after
            .strip_prefix([',', ':'])
            .and_then(number)
            .map(|(c, _)| c);
        return (Some(line), column);
    }
    let unquoted = rest.strip_prefix(['"', '\'']).unwrap_or(rest);
    if let Some(after) = unquoted.strip_prefix(", line ")
        && let Some((line, _)) = number(after)
    {
        return (Some(line), None);
    }
    (None, None)
}

/// A selected name with its `:line` or `:line:column` split off.
fn split_position(text: &str) -> (&str, Option<u32>, Option<u32>) {
    let numbers_at_end = |s: &str| -> Option<(usize, u32)> {
        let digits = s.len() - s.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        let at = s.len() - digits;
        let value = s[at..].parse().ok()?;
        s[..at].ends_with(':').then_some((at - 1, value))
    };
    let Some((colon, last)) = numbers_at_end(text) else {
        return (text, None, None);
    };
    match numbers_at_end(&text[..colon]) {
        Some((first, line)) if first > 0 => (&text[..first], Some(line), Some(last)),
        _ if colon > 0 => (&text[..colon], Some(last), None),
        _ => (text, None, None),
    }
}

/// A decimal number at the start of `s` and what follows it.
fn number(s: &str) -> Option<(u32, &str)> {
    let digits = s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let value = s[..digits].parse().ok()?;
    Some((value, &s[digits..]))
}

/// The URL whose run of URL characters holds `at`, if that run has a
/// `scheme://` in it at or before the cursor.
fn url_around(line: &str, at: usize) -> Option<String> {
    let begin = at
        - line[..at]
            .chars()
            .rev()
            .take_while(|&c| is_url_char(c))
            .map(char::len_utf8)
            .sum::<usize>();
    let end = at
        + line[at..]
            .chars()
            .take_while(|&c| is_url_char(c))
            .map(char::len_utf8)
            .sum::<usize>();
    let run = &line[begin..end];
    let scheme = scheme_start(run)?;
    let url = run[scheme..].trim_end_matches(['.', ',', ';', ':', '!', '?']);
    (begin + scheme <= at && url.len() > url.find("://")? + 3).then(|| url.to_string())
}

/// The characters a URL is read through. Brackets and quotes end it, so a
/// URL in Markdown's `(...)` or in quotes is read without them.
fn is_url_char(c: char) -> bool {
    !c.is_whitespace() && !"<>\"'`()[]{}|\\^".contains(c)
}

/// Where the scheme of the first `scheme://` in `text` starts.
fn scheme_start(text: &str) -> Option<usize> {
    let colon = text.find("://")?;
    let scheme = text[..colon]
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_alphanumeric() || "+-.".contains(*c))
        .map(char::len_utf8)
        .sum::<usize>();
    let start = colon - scheme;
    text[start..colon]
        .starts_with(|c: char| c.is_ascii_alphabetic())
        .then_some(start)
}

/// A `file://` URL is the file it names; any other URL is a URL.
fn url_or_file(url: &str) -> Named {
    let Some(rest) = url.strip_prefix("file://") else {
        return Named::Url(url.to_string());
    };
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let path = percent_decode(rest);
    // `file:///C:/x` names `C:/x`.
    let path = match path.as_bytes() {
        [b'/', drive, b':', ..] if drive.is_ascii_alphabetic() => path[1..].to_string(),
        _ => path,
    };
    Named::file(&path)
}

/// `%20` and its kind decoded; a `%` not followed by two hex digits is kept.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Where a relative name is looked for, in order.
#[derive(Debug, Clone, Default)]
pub struct SearchDirs {
    /// The directory of the file being edited.
    pub file_dir: Option<PathBuf>,
    /// The project the file belongs to.
    pub project_root: Option<PathBuf>,
    /// The working directory (`:cd`).
    pub cwd: Option<PathBuf>,
}

/// The file or directory `name` refers to, if one exists. `~` is the home
/// directory; an absolute name is taken as it is; a relative one is tried in
/// each of `dirs` in turn.
pub fn find(name: &str, dirs: &SearchDirs) -> Option<PathBuf> {
    let name = lattice_core::home::expand_tilde_path(Path::new(name));
    if name.is_absolute() {
        let path = clean(&name);
        return path.exists().then_some(path);
    }
    [&dirs.file_dir, &dirs.project_root, &dirs.cwd]
        .into_iter()
        .flatten()
        .map(|dir| clean(&dir.join(&name)))
        .find(|path| path.exists())
}

/// `path` with `.` dropped and `..` folded into the directory before it,
/// without asking the file system. A file reached as `src/./a.rs` and as
/// `src/a.rs` is one buffer, not two.
fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir
                if matches!(out.components().next_back(), Some(Component::Normal(_))) =>
            {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

impl Editor {
    /// `gf`, `gF` and `<C-w>f`: open the file named under the cursor, or by
    /// the Visual selection.
    ///
    /// A name that is not found is an error, as in vim, and nothing opens:
    /// `gf` does not start a new file. A URL, or a file that exists but is
    /// not text, goes to the system's handler. The place left is recorded
    /// as a jump, so `<C-o>` comes back to it.
    pub fn do_goto_file(&mut self, how: GotoFile) -> Vec<RendererSignal> {
        let key = match how {
            GotoFile::Here => "gf",
            GotoFile::AtLine => "gF",
            GotoFile::InSplit => "<C-w>f",
        };
        let Some(named) = self.named_for(key) else {
            return Vec::new();
        };
        let (name, line, column) = match named {
            Named::Url(url) => {
                self.open_with_system(key, &url);
                return Vec::new();
            }
            Named::File { name, line, column } => (name, line, column),
        };
        let Some(path) = find(&name, &self.goto_file_dirs()) else {
            self.set_message(
                EchoLevel::Error,
                format!("{key}: can't find file \"{name}\""),
            );
            return Vec::new();
        };

        let history = (self.position_history.clone(), self.position_history_cursor);
        self.push_position_history(self.cursor, PositionSource::AutoJump);
        let mut signals = Vec::new();
        if matches!(how, GotoFile::InSplit) {
            signals.extend(self.prepare_open_target_pane(lattice_picker::OpenTarget::Split));
        }
        // The file already in this pane is not opened again: `:e` on it
        // would reload it, or refuse while it has unsaved changes.
        let already_here = self.document.path().is_some_and(|p| p == path);
        let opened = if already_here {
            true
        } else {
            match self.do_edit(Some(path), false) {
                DoEditOutcome::Opened(s)
                | DoEditOutcome::Activated(s)
                | DoEditOutcome::Reloaded(s) => {
                    signals.extend(s);
                    true
                }
                DoEditOutcome::Directory(dir) => {
                    signals.extend(self.do_open_oil(Some(dir)));
                    return signals;
                }
                DoEditOutcome::NotText(path) => {
                    self.undo_goto(how, history);
                    if self.open_external_uri(&path.to_string_lossy()) {
                        self.set_message(
                            EchoLevel::Info,
                            format!(
                                "{key}: \"{name}\" is not text; opened it with the system's handler"
                            ),
                        );
                    } else {
                        self.set_message(
                            EchoLevel::Warn,
                            format!("{key}: could not open \"{name}\""),
                        );
                    }
                    return Vec::new();
                }
                // `do_edit` has said why.
                DoEditOutcome::Failed | DoEditOutcome::NoFileName => false,
            }
        };
        if !opened {
            self.undo_goto(how, history);
            return Vec::new();
        }
        if matches!(how, GotoFile::AtLine)
            && let Some(line) = line
        {
            self.land_at_line(line, column);
        }
        signals
    }

    /// `gx`: hand the URL or file named under the cursor, or by the Visual
    /// selection, to the system's handler. A file is found as `gf` finds it.
    pub fn do_open_externally(&mut self) {
        let Some(named) = self.named_for("gx") else {
            return;
        };
        let target = match named {
            Named::Url(url) => url,
            Named::File { name, .. } => match find(&name, &self.goto_file_dirs()) {
                Some(path) => path.to_string_lossy().into_owned(),
                None => {
                    self.set_message(EchoLevel::Error, format!("gx: can't find file \"{name}\""));
                    return;
                }
            },
        };
        self.open_with_system("gx", &target);
    }

    /// The name under the cursor, or the one the Visual selection spells,
    /// leaving Visual as vim does. Says so when there is none.
    fn named_for(&mut self, key: &str) -> Option<Named> {
        let snapshot = self.document.snapshot();
        let named = if matches!(self.modal, ModalState::Visual(_)) {
            let selection = *self.document.selections().primary();
            self.do_exit_visual();
            if selection.anchor.line != selection.head.line {
                self.set_message(
                    EchoLevel::Error,
                    format!("{key}: select a name on one line"),
                );
                return None;
            }
            let text = snapshot
                .buffer
                .line(selection.head.line)
                .unwrap_or_default();
            let text = text.trim_end_matches(['\n', '\r']);
            let selected = if selection.visual == Some(VisualMode::Linewise) {
                text
            } else {
                let from = selection.anchor.byte.min(selection.head.byte) as usize;
                let to = selection.anchor.byte.max(selection.head.byte) as usize;
                // The selection takes in the character under its last end.
                let to = text
                    .get(to..)
                    .and_then(|rest| rest.chars().next())
                    .map_or(text.len(), |c| to + c.len_utf8());
                text.get(from.min(to)..to).unwrap_or_default()
            };
            named_in(selected)
        } else {
            let text = snapshot.buffer.line(self.cursor.line).unwrap_or_default();
            named_at(&text, self.cursor.byte as usize)
        };
        if named.is_none() {
            self.set_message(
                EchoLevel::Error,
                format!("{key}: no file name under the cursor"),
            );
        }
        named
    }

    /// Where a relative name is looked for from the active buffer: beside
    /// its file (or, for a buffer that is not a file, the directory it is
    /// about), then its project, then the working directory.
    fn goto_file_dirs(&self) -> SearchDirs {
        let file = self.document.path();
        let file_dir = file
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| self.buffer_scope_dir(self.active_pane_buffer_id()));
        let project_root = self
            .services
            .get::<lattice_core::ProjectResolverHandle>()
            .map(|resolver| {
                let from = file
                    .as_deref()
                    .or(file_dir.as_deref())
                    .unwrap_or(Path::new(""));
                resolver.for_path(from).root
            });
        let cwd = self
            .current_dir
            .clone()
            .or_else(|| std::env::current_dir().ok());
        SearchDirs {
            file_dir,
            project_root,
            cwd,
        }
    }

    /// Hand `target` to the system's handler, warning when it could not be
    /// started.
    fn open_with_system(&mut self, key: &str, target: &str) {
        if !self.open_external_uri(target) {
            self.set_message(EchoLevel::Warn, format!("{key}: could not open {target}"));
        }
    }

    /// Put back what a `gf` that opened nothing changed: the split it made
    /// and the jump it recorded.
    fn undo_goto(&mut self, how: GotoFile, history: (Vec<crate::state::PositionEntry>, usize)) {
        if matches!(how, GotoFile::InSplit) {
            self.do_close_pane();
        }
        (self.position_history, self.position_history_cursor) = history;
    }

    /// The cursor on `line` (from 1), at `column` (from 1, in characters)
    /// or else at the line's first non-blank, as `:12` puts it.
    fn land_at_line(&mut self, line: u32, column: Option<u32>) {
        let snapshot = self.document.snapshot();
        let line = line
            .saturating_sub(1)
            .min(crate::dispatch::last_addressable_line(&snapshot.buffer));
        let text = snapshot.buffer.line(line).unwrap_or_default();
        let text = text.trim_end_matches(['\n', '\r']);
        let byte = match column {
            Some(column) => text
                .char_indices()
                .nth(column.saturating_sub(1) as usize)
                .map_or(text.len(), |(b, _)| b),
            None => text.len() - text.trim_start().len(),
        };
        self.land_cursor_at(Position::new(line, byte as u32));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, line: Option<u32>, column: Option<u32>) -> Option<Named> {
        Some(Named::File {
            name: name.to_string(),
            line,
            column,
        })
    }

    #[test]
    fn the_name_under_the_cursor_is_the_run_of_name_characters() {
        let line = "see src/main.rs for it";
        for byte in [4, 8, 14] {
            assert_eq!(
                named_at(line, byte),
                file("src/main.rs", None, None),
                "at {byte}"
            );
        }
        assert_eq!(
            named_at("open ~/notes/todo.md", 6),
            file("~/notes/todo.md", None, None)
        );
        assert_eq!(
            named_at("import \"./lib/a-b_c.js\";", 10),
            file("./lib/a-b_c.js", None, None)
        );
    }

    #[test]
    fn off_a_name_the_next_one_on_the_line_is_taken() {
        assert_eq!(named_at("    README.md", 0), file("README.md", None, None));
        assert_eq!(named_at("x = (  )", 5), None, "nothing after the cursor");
        assert_eq!(
            named_at("see a.rs\n", 8),
            file("a.rs", None, None),
            "past the end"
        );
        assert_eq!(named_at("", 0), None);
    }

    #[test]
    fn punctuation_ending_a_sentence_is_not_part_of_the_name() {
        assert_eq!(named_at("Edit main.rs.", 6), file("main.rs", None, None));
        assert_eq!(named_at("a.rs, b.rs", 0), file("a.rs", None, None));
        assert_eq!(named_at("cd ..", 3), file("..", None, None));
        assert_eq!(named_at("in src/.", 4), file("src/.", None, None));
    }

    #[test]
    fn a_line_and_column_after_the_name_are_read() {
        assert_eq!(
            named_at("src/main.rs:42:7: error", 2),
            file("src/main.rs", Some(42), Some(7))
        );
        assert_eq!(named_at("a.rs:9", 0), file("a.rs", Some(9), None));
        assert_eq!(
            named_at("Foo.cs(12,5): warning", 1),
            file("Foo.cs", Some(12), Some(5))
        );
        assert_eq!(
            named_at("  File \"/app/x.py\", line 30, in f", 9),
            file("/app/x.py", Some(30), None)
        );
        assert_eq!(named_at("a.rs: note", 0), file("a.rs", None, None));
    }

    #[test]
    fn a_url_is_read_whole_and_a_file_url_is_a_file() {
        assert_eq!(
            named_at("docs at https://example.com/a?b=1&c#d.", 12),
            Some(Named::Url("https://example.com/a?b=1&c#d".to_string()))
        );
        assert_eq!(
            named_at("[guide](https://example.com/guide)", 10),
            Some(Named::Url("https://example.com/guide".to_string()))
        );
        assert_eq!(
            named_at("see file:///tmp/a%20b.txt", 6),
            file("/tmp/a b.txt", None, None)
        );
        assert_eq!(named_at("see https:// here", 5), file("https", None, None));
    }

    #[test]
    fn windows_names_take_backslashes_and_a_drive() {
        let line = r"at C:\src\main.rs:3";
        for byte in [3, 5, 12] {
            assert_eq!(
                named_at_with(line, byte, true),
                file(r"C:\src\main.rs", Some(3), None),
                "at {byte}"
            );
        }
        assert_eq!(named_at_with(r"a\b.rs", 0, false), file("a", None, None));
        assert_eq!(
            named_at_with("open file:///C:/x/y.txt", 6, true),
            file("C:/x/y.txt", None, None)
        );
    }

    #[test]
    fn a_selection_is_the_whole_name() {
        assert_eq!(
            named_in(" My Notes/plan.md "),
            file("My Notes/plan.md", None, None)
        );
        assert_eq!(
            named_in("src/a b.rs:12:3"),
            file("src/a b.rs", Some(12), Some(3))
        );
        assert_eq!(named_in("src/a.rs:12"), file("src/a.rs", Some(12), None));
        assert_eq!(named_in(":12"), file(":12", None, None));
        assert_eq!(
            named_in("https://example.com/x y"),
            Some(Named::Url("https://example.com/x y".to_string()))
        );
        assert_eq!(named_in("   "), None);
        assert_eq!(named_in("a\nb"), None);
    }

    #[test]
    fn a_relative_name_is_looked_for_beside_the_file_then_the_project_then_cwd() {
        let root = tempfile::tempdir().expect("a temporary directory");
        let root = root.path();
        let dir = |p: &str| {
            let d = root.join(p);
            std::fs::create_dir_all(&d).expect("made");
            d
        };
        let (here, project, cwd) = (dir("project/src"), dir("project"), dir("elsewhere"));
        for (path, text) in [
            ("project/src/a.rs", "beside"),
            ("project/a.rs", "in the project"),
            ("project/b.rs", "in the project"),
            ("elsewhere/a.rs", "in cwd"),
            ("elsewhere/c.rs", "in cwd"),
        ] {
            std::fs::write(root.join(path), text).expect("written");
        }
        let dirs = SearchDirs {
            file_dir: Some(here.clone()),
            project_root: Some(project.clone()),
            cwd: Some(cwd.clone()),
        };
        assert_eq!(find("a.rs", &dirs), Some(here.join("a.rs")));
        assert_eq!(find("b.rs", &dirs), Some(project.join("b.rs")));
        assert_eq!(find("c.rs", &dirs), Some(cwd.join("c.rs")));
        assert_eq!(find("./src/../b.rs", &dirs), Some(project.join("b.rs")));
        assert_eq!(find("src", &dirs), Some(project.join("src")));
        assert_eq!(find("missing.rs", &dirs), None);

        let absolute = project.join("b.rs");
        assert_eq!(
            find(&absolute.to_string_lossy(), &SearchDirs::default()),
            Some(absolute)
        );
        assert_eq!(find(&root.join("nope").to_string_lossy(), &dirs), None);
    }
}
