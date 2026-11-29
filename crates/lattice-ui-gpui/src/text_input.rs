//! Which keys the window dispatches itself, and which it leaves for the
//! platform's text input to turn into text.
//!
//! A key-down is not always a character. `Option-e` then `e` is `é`; a held
//! `e` is an accent picker; an input method turns several keys into one
//! word. Even a single key can be misnamed: on Linux, GPUI calls the German
//! `ö` key `;` and the Russian `о` key `j`. The platform knows what was
//! really typed and hands it to the window's input handler, but only for
//! keys the key-down handler did not consume.
//!
//! The rule:
//!
//! - **Composition applies where text is entered** — Insert, Replace, the
//!   `:` line, search, a prompt, a picker's query. Normal, Visual and
//!   operator-pending keep receiving keys as pressed, so the grammar does
//!   not depend on the layout (paramount #3). On Linux, a dead key or a
//!   Compose sequence still waits there for its result, and a command
//!   waiting for a character says whether it wants text ([`takes_text`]).
//! - **Which keys are text depends on the platform** ([`Composer`]), because
//!   GPUI reports and inserts text differently on each.
//! - **In-progress text lives in the window** ([`Composition`]). Nothing
//!   crosses to the editor until text is committed, so composing costs no
//!   edit, undo entry, reparse or LSP change (paramount #1).
//!
//! This module is the pure half: no GPUI types, so it builds and is tested
//! without the `window` feature. `window.rs` holds the handler GPUI calls.
//! See `docs/dev/architecture/gui-default.md`, "Text input in the window".

use lattice_grammar::ModalState;
use lattice_host::chord::{KeyChord, KeyKind, KeyMods, SpecialKey};
use lattice_host::keymap_trie::CharArg;

use crate::gpui_chord::{from_keystroke, special_key};

/// Where a key-down goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyRoute {
    /// The window resolves it against the keymap, as pressed.
    Dispatch,
    /// The window leaves it unhandled; the platform composes it and calls
    /// the input handler with the text it types.
    Platform,
}

/// What [`route_key`] needs to know about the editor when a key arrives.
#[derive(Debug, Clone, Copy, Default)]
pub struct InputState {
    /// Text is being entered — see [`takes_text`].
    pub text_entry: bool,
    /// The focused pane is a terminal taking keys. A shell wants `Option`
    /// as Meta (`M-b`, `M-f`), never as a way to type `∫`.
    pub terminal: bool,
    /// The next key is being captured (`:describe-key`), so it must arrive
    /// exactly as pressed.
    pub capture: bool,
    /// How this platform composes text.
    pub composer: Composer,
}

/// How the platform turns keys into text, which decides the keys
/// [`route_key`] leaves to it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Composer {
    /// Not wired up: every key is dispatched as pressed, and the window
    /// registers no input handler. Windows, until real key presses have
    /// been captured there: GPUI passes an unhandled `Alt` chord to the
    /// system, which may open a menu.
    #[default]
    None,
    /// macOS composes the unhandled key itself. `Option` + a key is part of
    /// typing: a dead key, or a symbol.
    MacOs,
    /// Linux and FreeBSD: GPUI composes before the key-down, and inserts an
    /// unhandled key's `key_char`, but only with no modifier except Shift.
    /// A dead key or a Compose sequence in progress has no `key_char`.
    Xkb,
}

impl Composer {
    /// This build's platform.
    pub const CURRENT: Self = if cfg!(target_os = "macos") {
        Self::MacOs
    } else if cfg!(any(target_os = "linux", target_os = "freebsd")) {
        Self::Xkb
    } else {
        Self::None
    };
}

/// Whether typed keys are text: in a modal state that takes it, in a
/// picker's query, in a terminal taking keys, or for a command waiting for a
/// character.
///
/// Only the first is a modal state. While a program in a terminal takes
/// keys, `modal` stays Normal.
///
/// With [`Composer::Xkb`], a command waiting for a character (`awaited`)
/// decides whatever the modal state is. [`CharArg::Text`] makes the next
/// character text even in Normal, so `f` finds the `о` a Russian layout
/// types, and it can be composed. [`CharArg::Name`] takes the next key as
/// pressed even in Insert, so `<C-r>` then that key is register `j`. The
/// other platforms keep the modal state's answer until their keys have been
/// captured.
///
/// A terminal counts only with [`Composer::Xkb`]. On macOS, telling the
/// platform there is text to enter would let it take an `Option` dead key
/// before the window sees it, and a shell needs that key as Meta.
pub fn takes_text(
    composer: Composer,
    modal: ModalState,
    picker_open: bool,
    terminal: bool,
    awaited: Option<CharArg>,
) -> bool {
    // A picker, then a terminal, gets every key before a half-typed command.
    if picker_open {
        return true;
    }
    if composer == Composer::Xkb {
        if terminal {
            return true;
        }
        if let Some(arg) = awaited {
            return arg == CharArg::Text;
        }
    }
    accepts_text(modal)
}

/// Whether `modal` is a state in which typed keys are text.
fn accepts_text(modal: ModalState) -> bool {
    matches!(
        modal,
        ModalState::Insert
            | ModalState::Replace
            | ModalState::Command
            | ModalState::Search(_)
            | ModalState::Prompt
    )
}

/// Decide a key-down's route.
///
/// `key` and `key_char` are GPUI's: the key's name, and what the platform
/// says it types (`None` for a key that types nothing). `bound_as_pressed`
/// is asked only for an `Option` chord in a text-entry state, and answers
/// whether the keymap claims the chord with its modifier.
///
/// Special keys (`enter`, `tab`, `space`, `backspace`) are dispatched, even
/// the ones that type something: the keymap binds them (completion accept,
/// snippet jump, auto-pair delete). The exception is a Space that is part of
/// a Compose sequence on Linux, which has no `key_char`.
///
/// On Linux, a key that is still composing is never dispatched, in any mode.
pub fn route_key(
    state: InputState,
    key: &str,
    key_char: Option<&str>,
    control: bool,
    alt: bool,
    platform: bool,
    bound_as_pressed: impl FnOnce() -> bool,
) -> KeyRoute {
    let types = key_char.is_some_and(|text| !text.is_empty());
    let special = special_key(key);
    // A dead key, or part of a Compose sequence (even Space), in any mode: a
    // plain key with no text that is not special. So do Print and Menu, which
    // do nothing either way. GPUI may name a dead key `'`, so dispatching it
    // would run the wrong command in Normal, type a stray character in
    // Insert, and end the accent's preview.
    if state.composer == Composer::Xkb
        && !(types || control || alt || platform)
        && matches!(special, None | Some(SpecialKey::Space))
    {
        return KeyRoute::Platform;
    }
    if !state.text_entry || state.capture || control || platform {
        return KeyRoute::Dispatch;
    }
    let to_platform = match state.composer {
        Composer::None => false,
        // Anything but a single-character name is a special key here.
        Composer::MacOs => {
            types && key.chars().count() == 1 && !(alt && (state.terminal || bound_as_pressed()))
        }
        // The name says nothing about the text: `ß` is `ssharp`, a composed
        // `é` is `eacute`, and the keypad's `+` is `add`.
        Composer::Xkb => !alt && special.is_none(),
    };
    if to_platform {
        KeyRoute::Platform
    } else {
        KeyRoute::Dispatch
    }
}

/// The chord to dispatch for a key [`route_key`] did not leave to the
/// platform, or `None` if it has none.
///
/// It is the key as pressed (`key`), so `j` is `j` on a Russian layout. On
/// Linux there are two exceptions, neither with Ctrl, Alt or Super held:
///
/// - **An ASCII letter takes the case it types.** GPUI does not report Caps
///   Lock, and Shift undoes it, so only `key_char` has the right case.
/// - **A key whose name the editor does not know is what it types**: the
///   keypad's `add`, or the `eacute` a dead key made. Nothing else says what
///   it is.
pub fn chord_to_dispatch(
    composer: Composer,
    key: &str,
    key_char: Option<&str>,
    control: bool,
    alt: bool,
    shift: bool,
    platform: bool,
) -> Option<KeyChord> {
    let pressed = from_keystroke(key, control, alt, shift, platform);
    if composer != Composer::Xkb || control || alt || platform {
        return pressed;
    }
    let mut chars = key_char.unwrap_or_default().chars();
    let (Some(typed), None) = (chars.next(), chars.next()) else {
        return pressed;
    };
    match pressed.map(|chord| chord.key) {
        None => Some(KeyChord::char(typed)),
        Some(KeyKind::Char(c)) if c.is_ascii_alphabetic() && c.eq_ignore_ascii_case(&typed) => {
            Some(KeyChord::char(typed))
        }
        _ => pressed,
    }
}

/// The chords that typing `text` is: one per character, each exactly what
/// the key path would have produced for that character.
///
/// Going through chords rather than an insert action is what makes
/// committed text behave as typed text in every state — it reaches the
/// `:` line and a search as well as a buffer, and Insert-mode bindings on
/// characters (auto-pairs, completion triggers) still see it.
///
/// macOS pads a cancelled dead key's accent with a no-break space (`´\u{a0}`)
/// that the user did not type, so one that ends longer text is dropped. One
/// on its own was typed (`AltGr` + Space on some Linux layouts).
pub fn chords_for_text(text: &str) -> Vec<KeyChord> {
    let text = match text.strip_suffix('\u{a0}') {
        Some(rest) if !rest.is_empty() => rest,
        _ => text,
    };
    text.chars()
        .filter_map(|c| {
            let kind = match c {
                '\r' | '\n' => KeyKind::Special(SpecialKey::Enter),
                '\t' => KeyKind::Special(SpecialKey::Tab),
                c if c.is_control() => return None,
                c => KeyKind::Char(c),
            };
            Some(KeyChord::new(kind, KeyMods::NONE))
        })
        .collect()
}

/// Text the platform is still composing: shown underlined at the caret,
/// not yet in any buffer.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Composition {
    marked: String,
}

impl Composition {
    /// The in-progress text, empty when nothing is being composed.
    pub fn marked(&self) -> &str {
        &self.marked
    }

    /// Whether a composition is open.
    pub fn is_active(&self) -> bool {
        !self.marked.is_empty()
    }

    /// Replace the in-progress text. An empty string ends the composition,
    /// and so does any text outside text entry: on Linux an input method or
    /// a dead key composes whatever the editor's mode, and Normal mode must
    /// not draw it. Returns whether the text was taken.
    pub fn set(&mut self, state: InputState, text: &str) -> bool {
        self.marked.clear();
        if state.text_entry {
            self.marked.push_str(text);
        }
        state.text_entry
    }

    /// End the composition without committing. Returns whether there was
    /// one, so the caller repaints only when something changed.
    pub fn clear(&mut self) -> bool {
        let had = !self.marked.is_empty();
        self.marked.clear();
        had
    }

    /// Length in UTF-16 code units, the unit the platform's ranges use.
    pub fn utf16_len(&self) -> usize {
        self.marked.encode_utf16().count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INSERT: InputState = InputState {
        text_entry: true,
        terminal: false,
        capture: false,
        composer: Composer::MacOs,
    };
    const NORMAL: InputState = InputState {
        text_entry: false,
        terminal: false,
        capture: false,
        composer: Composer::MacOs,
    };

    fn never() -> bool {
        panic!("the keymap must not be asked for this key")
    }

    /// Keys as a Mac sent them.
    #[test]
    fn plain_text_keys_go_to_the_platform_only_where_text_is_entered() {
        assert_eq!(
            route_key(INSERT, "a", Some("a"), false, false, false, never),
            KeyRoute::Platform
        );
        // Shifted: GPUI names the key by its base and reports the result.
        assert_eq!(
            route_key(INSERT, "a", Some("A"), false, false, false, never),
            KeyRoute::Platform
        );
        assert_eq!(
            route_key(INSERT, "~", Some("~"), false, false, false, never),
            KeyRoute::Platform
        );
        // Normal mode: `j` is a command, and stays one under an input method.
        assert_eq!(
            route_key(NORMAL, "j", Some("j"), false, false, false, never),
            KeyRoute::Dispatch
        );
    }

    #[test]
    fn keys_the_keymap_binds_are_dispatched_even_while_typing() {
        for (key, ch) in [
            ("enter", Some("\n")),
            ("tab", Some("\t")),
            ("space", Some(" ")),
            ("backspace", None),
            ("escape", None),
            ("left", None),
            ("f5", None),
        ] {
            assert_eq!(
                route_key(INSERT, key, ch, false, false, false, never),
                KeyRoute::Dispatch,
                "{key}"
            );
        }
        // Control and Cmd chords are never text.
        assert_eq!(
            route_key(INSERT, "a", None, true, false, false, never),
            KeyRoute::Dispatch
        );
        assert_eq!(
            route_key(INSERT, "v", Some("v"), false, false, true, never),
            KeyRoute::Dispatch
        );
    }

    #[test]
    fn option_types_unless_a_binding_claims_the_chord() {
        // `Option-e`: a dead key. Nothing binds `<M-e>`, so the platform
        // gets it and starts composing.
        assert_eq!(
            route_key(INSERT, "e", Some("´\u{a0}"), false, true, false, || false),
            KeyRoute::Platform
        );
        // `Option-3` types `£` the same way.
        assert_eq!(
            route_key(INSERT, "3", Some("£"), false, true, false, || false),
            KeyRoute::Platform
        );
        // A mode that binds `<M-e>` keeps it.
        assert_eq!(
            route_key(INSERT, "e", Some("´\u{a0}"), false, true, false, || true),
            KeyRoute::Dispatch
        );
        // Outside text entry `Option` is a modifier, and the keymap is not
        // consulted here at all — the dispatch does that.
        assert_eq!(
            route_key(NORMAL, "e", Some("´\u{a0}"), false, true, false, never),
            KeyRoute::Dispatch
        );
    }

    #[test]
    fn a_terminal_and_a_key_capture_take_keys_as_pressed() {
        let term = InputState {
            terminal: true,
            ..INSERT
        };
        // `M-b` is "back a word" to a shell.
        assert_eq!(
            route_key(term, "b", Some("˘\u{a0}"), false, true, false, never),
            KeyRoute::Dispatch
        );
        // Plain text still composes in a terminal.
        assert_eq!(
            route_key(term, "b", Some("b"), false, false, false, never),
            KeyRoute::Platform
        );
        let capture = InputState {
            capture: true,
            ..INSERT
        };
        assert_eq!(
            route_key(capture, "a", Some("a"), false, false, false, never),
            KeyRoute::Dispatch
        );
    }

    /// Every key is dispatched as pressed, and the keymap is never asked
    /// the Option question.
    #[test]
    fn a_platform_without_wired_text_input_dispatches_every_key() {
        let other = InputState {
            composer: Composer::None,
            ..INSERT
        };
        assert_eq!(
            route_key(other, "a", Some("a"), false, false, false, never),
            KeyRoute::Dispatch
        );
        assert_eq!(
            route_key(other, "e", Some("e"), false, true, false, never),
            KeyRoute::Dispatch
        );
    }

    #[test]
    fn committed_text_is_the_chords_typing_it_would_be() {
        let c = |ch| KeyChord::new(KeyKind::Char(ch), KeyMods::NONE);
        assert_eq!(chords_for_text("é"), vec![c('é')]);
        assert_eq!(chords_for_text("日本"), vec![c('日'), c('本')]);
        assert_eq!(chords_for_text("a b"), vec![c('a'), c(' '), c('b'),]);
        // A cancelled dead key commits its spacing form; the no-break
        // space macOS pads it with is not text the user typed.
        assert_eq!(chords_for_text("´\u{a0}"), vec![c('´')]);
        // On its own, or inside text, it was typed.
        assert_eq!(chords_for_text("\u{a0}"), vec![c('\u{a0}')]);
        assert_eq!(
            chords_for_text("a\u{a0}b"),
            vec![c('a'), c('\u{a0}'), c('b')]
        );
    }

    const XKB: InputState = InputState {
        composer: Composer::Xkb,
        ..INSERT
    };

    /// `(key, key_char)` as GPUI's Linux backend reports them. They come from
    /// running its key naming and compose step over the real xkb layouts.
    /// Each name is wrong for, or unrelated to, what the key types.
    #[test]
    fn on_linux_a_key_is_text_whatever_gpui_calls_it() {
        for (key, text) in [
            ("a", "a"),
            ("a", "A"),                 // Shift or Caps Lock
            (";", "ö"),                 // de
            (":", "Ö"),                 // de
            ("ssharp", "ß"),            // de
            ("e", "€"),                 // de, AltGr
            ("eacute", "é"),            // fr, and any composed é
            ("j", "о"),                 // ru, Cyrillic
            ("a", "α"),                 // gr
            ("apostrophe", "'"),        // a dead key, then Space
            ("acute", "´"),             // a dead key twice
            ("U2014", "—"),             // Compose - - -
            ("nobreakspace", "\u{a0}"), // fr(oss), AltGr + Space
            ("add", "+"),               // keypad
            ("decimal", "."),           // keypad
            ("7", "7"),                 // keypad
        ] {
            assert_eq!(
                route_key(XKB, key, Some(text), false, false, false, never),
                KeyRoute::Platform,
                "{key} types {text}"
            );
            let normal = InputState {
                text_entry: false,
                ..XKB
            };
            assert_eq!(
                route_key(normal, key, Some(text), false, false, false, never),
                KeyRoute::Dispatch,
                "{key} in Normal mode"
            );
        }
    }

    /// A key that only continues a composition has no text. Dispatching it
    /// would type a stray `'` (us(intl)) and end the accent's preview.
    #[test]
    fn on_linux_a_composing_key_is_not_dispatched() {
        let normal = InputState {
            text_entry: false,
            ..XKB
        };
        let capture = InputState {
            capture: true,
            ..normal
        };
        for key in ["dead_acute", "'", "[", "multi_key", "o", "-", "space"] {
            for state in [XKB, normal, capture] {
                assert_eq!(
                    route_key(state, key, None, false, false, false, never),
                    KeyRoute::Platform,
                    "{key}"
                );
                // With a modifier it is a chord, not a composition.
                assert_eq!(
                    route_key(state, key, None, true, false, false, never),
                    KeyRoute::Dispatch,
                    "Ctrl + {key}"
                );
            }
            for composer in [Composer::None, Composer::MacOs] {
                let state = InputState { composer, ..normal };
                assert_eq!(
                    route_key(state, key, None, false, false, false, never),
                    KeyRoute::Dispatch,
                    "{key} on {composer:?}"
                );
            }
        }
    }

    /// `(key, key_char, shift)` as GPUI's Linux backend reports them.
    #[test]
    fn a_key_is_dispatched_as_pressed_unless_only_its_text_says_what_it_is() {
        let chord = |composer, key: &str, text: &str, shift| {
            chord_to_dispatch(composer, key, Some(text), false, false, shift, false)
        };
        for (key, text, shift) in [
            ("j", "о", false),          // ru
            ("j", "О", false),          // ru, Caps Lock
            ("j", "о", true),           // ru, Caps Lock and Shift
            (";", "ö", false),          // de
            (";", "Ö", false),          // de, Caps Lock
            ("a", "A", true),           // Shift
            ("1", "1", false),          // Caps Lock
            ("apostrophe", "'", false), // a dead key, then Space
            ("space", " ", false),
        ] {
            assert_eq!(
                chord(Composer::Xkb, key, text, shift),
                from_keystroke(key, false, false, shift, false),
                "{key} types {text}"
            );
        }
        for (key, text) in [
            ("divide", '/'),     // keypad
            ("asciitilde", '~'), // a dead key, then Space
            ("eacute", 'é'),
            ("eacute", 'É'), // fr, Caps Lock
        ] {
            let typed = text.to_string();
            assert_eq!(
                chord(Composer::Xkb, key, &typed, false),
                Some(KeyChord::char(text))
            );
            assert_eq!(chord(Composer::MacOs, key, &typed, false), None);
            assert_eq!(chord(Composer::None, key, &typed, false), None);
            for (control, alt, platform) in [
                (true, false, false),
                (false, true, false),
                (false, false, true),
            ] {
                assert_eq!(
                    chord_to_dispatch(
                        Composer::Xkb,
                        key,
                        Some(&typed),
                        control,
                        alt,
                        false,
                        platform
                    ),
                    None
                );
            }
        }
        for key in ["escape", "f5", "print"] {
            assert_eq!(
                chord_to_dispatch(Composer::Xkb, key, None, false, false, false, false),
                from_keystroke(key, false, false, false, false)
            );
        }
    }

    /// GPUI does not report Caps Lock. A terminal sends `A` for `a` with it
    /// on, and `a` with Shift as well.
    #[test]
    fn on_linux_caps_lock_changes_a_letters_case() {
        let chord = |composer, text, control, alt, shift| {
            chord_to_dispatch(composer, "a", text, control, alt, shift, false)
        };
        let xkb = Composer::Xkb;
        assert_eq!(
            chord(xkb, Some("A"), false, false, false),
            Some(KeyChord::char('A'))
        );
        assert_eq!(
            chord(xkb, Some("a"), false, false, true),
            Some(KeyChord::char('a'))
        );
        // A shortcut is the same with Caps Lock on.
        assert_eq!(
            chord(xkb, None, true, false, false),
            Some(KeyChord::ctrl('a'))
        );
        assert_eq!(
            chord(xkb, Some("A"), false, true, false),
            from_keystroke("a", false, true, false, false)
        );
        for composer in [Composer::MacOs, Composer::None] {
            assert_eq!(
                chord(composer, Some("A"), false, false, false),
                Some(KeyChord::char('a'))
            );
        }
    }

    #[test]
    fn on_linux_special_keys_and_chords_are_dispatched() {
        for (key, text) in [
            ("space", Some(" ")),
            ("enter", None),
            ("tab", None),
            ("backspace", None),
            ("escape", None),
            ("delete", None),
            ("left", None),
            ("pageup", None),
            ("home", None),
            ("f5", None),
        ] {
            assert_eq!(
                route_key(XKB, key, text, false, false, false, never),
                KeyRoute::Dispatch,
                "{key}"
            );
        }
        // GPUI inserts nothing for a key with Alt, Ctrl or Super, so leaving
        // one unhandled would lose it, bound or not.
        for (control, alt, platform) in [
            (true, false, false),
            (false, true, false),
            (false, false, true),
        ] {
            assert_eq!(
                route_key(XKB, ";", Some("ö"), control, alt, platform, never),
                KeyRoute::Dispatch
            );
        }
        let capture = InputState {
            capture: true,
            ..XKB
        };
        assert_eq!(
            route_key(capture, ";", Some("ö"), false, false, false, never),
            KeyRoute::Dispatch
        );
        let terminal = InputState {
            terminal: true,
            ..XKB
        };
        assert_eq!(
            route_key(terminal, ";", Some("ö"), false, false, false, never),
            KeyRoute::Platform,
            "a shell gets the letter too"
        );
        assert_eq!(
            route_key(terminal, "b", Some("b"), false, true, false, never),
            KeyRoute::Dispatch
        );
    }

    /// A terminal's modal state is Normal while its program takes keys.
    #[test]
    fn a_terminal_takes_text_on_linux_only() {
        let normal = ModalState::Normal;
        assert!(takes_text(Composer::Xkb, normal, false, true, None));
        assert!(!takes_text(Composer::MacOs, normal, false, true, None));
        assert!(!takes_text(Composer::None, normal, false, true, None));
        for composer in [Composer::None, Composer::MacOs, Composer::Xkb] {
            assert!(!takes_text(composer, normal, false, false, None));
            assert!(takes_text(composer, normal, true, false, None), "a picker");
            assert!(takes_text(composer, ModalState::Insert, false, false, None));
        }
    }

    #[test]
    fn on_linux_a_command_waiting_for_a_character_says_if_it_is_text() {
        let (normal, insert) = (ModalState::Normal, ModalState::Insert);
        let takes = |composer, modal, awaited| takes_text(composer, modal, false, false, awaited);
        for modal in [normal, insert] {
            assert!(takes(Composer::Xkb, modal, Some(CharArg::Text)));
            assert!(!takes(Composer::Xkb, modal, Some(CharArg::Name)));
            for composer in [Composer::MacOs, Composer::None] {
                for awaited in [Some(CharArg::Text), Some(CharArg::Name)] {
                    assert_eq!(takes(composer, modal, awaited), accepts_text(modal));
                }
            }
        }
        // A picker and a terminal get the key first.
        let name = Some(CharArg::Name);
        assert!(takes_text(Composer::Xkb, normal, true, false, name));
        assert!(takes_text(Composer::Xkb, normal, false, true, name));
    }

    #[test]
    fn text_composed_outside_text_entry_is_not_shown() {
        let mut comp = Composition::default();
        assert!(comp.set(XKB, "´"));
        assert!(!comp.set(NORMAL, "´"), "not taken in Normal mode");
        assert!(!comp.is_active(), "and the old preview is gone");
    }

    #[test]
    fn a_composition_counts_in_utf16_and_reports_when_it_ends() {
        let mut comp = Composition::default();
        assert!(!comp.is_active());
        assert!(!comp.clear(), "nothing to end");
        assert!(comp.set(INSERT, "´"));
        assert!(comp.is_active());
        assert_eq!(comp.utf16_len(), 1);
        assert!(comp.set(INSERT, "😀"));
        assert_eq!(comp.utf16_len(), 2, "one emoji is two UTF-16 units");
        assert!(comp.clear());
        assert_eq!(comp.marked(), "");
    }
}
