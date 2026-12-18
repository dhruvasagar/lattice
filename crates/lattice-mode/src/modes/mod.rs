//! Foundation modes that ship with `lattice-mode`.
//!
//! Includes the catch-all [`TextMode`] plus the modes that
//! are genuinely foundational or shared across many features
//! (`help-mode`, `hover-mode`). Per the rule of thumb -- "a
//! mode lives with the crate that owns its associated feature"
//! -- modes for feature crates live with their crate:
//!
//! - Language modes (`rust-mode`, `markdown-mode`, ...) live
//!   in `lattice-syntax`.
//! - LSP log modes + the `lsp-mode` umbrella + its sub-modes
//!   live in `lattice-lsp`.
//! - **`oil-mode`** lives in `lattice-oil`.
//! - **`file-tree-mode`** lives in `lattice-file-tree`.
//!
//! Exceptions kept here:
//!
//! - [`TextMode`] -- the catch-all major when no language
//!   matches; foundational, no owning feature crate.
//! - [`HelpMode`] -- shared across `:help`,
//!   `:describe-*`, `:apropos`, `:keymap`, `:options`,
//!   `:customize`. Many features compose with it; living
//!   under any one of those crates would be arbitrary.
//! - [`HoverMode`] -- shared across LSP hover, signature
//!   help, future diagnostic-at-cursor popups.
//! - Display minor modes (`line-numbers-mode`, `wrap-mode`,
//!   ...) -- renderer-agnostic; they contribute typed options
//!   that the renderer reads, no owning feature crate.
//!
//! All modes registered here self-register at App boot via
//! [`register_foundation_modes`]. Feature-crate modes have
//! their own `register_<X>_modes` entry point that the App's
//! boot path calls alongside this one.

pub mod change_list;
pub mod completion;
pub mod customize;
pub mod display;
pub mod help;
pub mod hover;
pub mod image;
pub mod inline_suggestion;
pub mod jump_list;
pub mod messages;
pub mod pdf;
pub mod report_issue;
pub mod surround;
pub mod table;
pub mod text;
pub mod version;
pub mod viewer;
pub mod which_key;

pub use completion::{
    ActiveCompletionSources, BufferWordsMode, CompletionMode, CompletionPopupMode,
    PathCompletionMode,
};
pub use display::{
    CurrentLineHighlightMode, LineNumbersMode, ReadOnlyMode, RelativeLineNumbersMode,
    WhitespaceShowMode, WrapMode,
};
pub use help::{HelpMode, register_help_mode_actions};
pub use hover::HoverMode;
pub use image::{ImageFileMediaSource, ImageMode, is_image_path, register_image_media_source};
pub use messages::MessagesMode;
pub use pdf::{
    PdfMode, PdfPagesLabelled, PdfPagesMediaSource, PdfProbe, PdfProbeHandle, is_pdf_path,
    register_pdf_media_source,
};
pub use text::TextMode;
pub use version::{VersionMode, VersionReport, VersionSection, set_version_report};
pub use viewer::{ViewerMode, register_viewer_mode_actions};
pub use which_key::{
    WhichKeyGrid, WhichKeyMode, install as install_which_key, wire as wire_which_key,
};

use crate::registry::ModeRegistry;

/// Register every foundation mode against `registry`. Called
/// from the App's mode-registry boot path before any buffer is
/// created.
///
/// **Not idempotent:** each mode is registered with `.expect(..)`, so a
/// second call on the same registry panics on the first
/// [`RegistrationError::Duplicate`](crate::RegistrationError::Duplicate).
/// The App calls it exactly once.
///
/// # Examples
///
/// ```
/// use lattice_mode::{register_foundation_modes, ModeRegistry, TextMode};
///
/// let mut registry = ModeRegistry::new();
/// register_foundation_modes(&mut registry);
/// assert!(registry.is_registered(TextMode::mode_id()));
/// assert!(registry.is_registered(lattice_mode::EmacsKeysMode::mode_id()));
/// ```
pub fn register_foundation_modes(registry: &mut ModeRegistry) {
    registry
        .register(TextMode)
        .expect("text-mode must register without conflict");
    // `FileTreeMode` registers from
    // `lattice_listing::file_tree::register_file_tree_modes`, `OilMode`
    // from `lattice_listing::oil::register_oil_modes` -- both called by
    // the App's boot path alongside this function.
    registry
        .register(HelpMode)
        .expect("help-mode must register without conflict");
    // `image-mode`: the major for a buffer backed by a picture. It PRESENTS
    // its file types rather than editing them, so the open path never reads
    // the bytes as text — which is what `:e diagram.png` used to fail on.
    registry
        .register(ImageMode)
        .expect("image-mode must register without conflict");
    // `pdf-mode`: image-mode's shape with one block per page. It presents
    // `.pdf` in every build, so a PDF is never read into a rope even where
    // nothing draws its pages.
    registry
        .register(PdfMode)
        .expect("pdf-mode must register without conflict");
    // `repl-mode`: the REPL input surface (i/a/o/… → jump-to-prompt+Insert).
    // A `Manual` minor mode; REPL majors (`ai-conversation`, terminal, claude)
    // pull it in via `implies()`, so it never touches an ordinary buffer.
    crate::repl_mode::register_repl_mode(registry);
    // RV.1: `refreshable-view-mode` owns the shared `gr` ("refresh this
    // view"). A `Manual` minor pulled in automatically by the implies
    // cascade for any mode declaring `refresh_action()`, so it never
    // attaches to an ordinary document — `gr` there stays LSP
    // references. Registered here so the cascade can find it.
    crate::refreshable_view_mode::register_refreshable_view_mode(registry);
    // OA.4b: `foldable-view-mode` owns the shared `<Tab>` / `<S-Tab>` ("fold
    // the block at point / every block"). Same shape and same reason as the
    // line above: a `Manual` minor pulled in by the implies cascade for any
    // mode declaring `fold_toggle_action()`, so `<Tab>` in an ordinary
    // document stays jump-list-forward.
    crate::foldable_view_mode::register_foldable_view_mode(registry);
    // `form-mode` owns the lifecycle of every form buffer: `C-c C-c` /
    // `C-c C-k` here, and through the host `:w`, `:wq`, `:q`, `:q!`. Pulled
    // in by the implies cascade for any mode declaring `form()`.
    crate::form_mode::register_form_mode(registry);
    // TB.1: `table-mode` owns pipe-table editing on every major that HAS
    // pipe tables — markdown's and org's alike. A `Majors` policy rather
    // than the cascade above, because a table mode is not something another
    // mode declares a target for: it either applies to your major or it does
    // not, and the list of majors is the whole statement.
    crate::modes::table::mode::register_table_mode(registry);
    // msg-mode.1: `messages-mode` is the major mode for the
    // editor's `*messages*` audit-log buffer. Replaces the
    // pre-msg-mode `text-mode + read-only-mode` combo so the
    // buffer's identity matches `lsp-log-mode`'s pattern.
    registry
        .register(MessagesMode)
        .expect("messages-mode must register without conflict");
    registry
        .register(HoverMode)
        .expect("hover-mode must register without conflict");
    // CSM.K1 (insert-completion.md §12): the two-mode split.
    // `completion-mode` is the persistent gate (auto-active on
    // writable buffers); `completion-popup-mode` is the
    // transient popup-active marker the keymap-overlay sync
    // tracks. Both are marker minors today; the host owns
    // activation lifecycle.
    registry
        .register(CompletionMode)
        .expect("completion-mode must register without conflict");
    registry
        .register(CompletionPopupMode)
        .expect("completion-popup-mode must register without conflict");
    // CSM.4: buffer-words-mode -- first source-contributing
    // mode. Auto-activates on writable kinds via
    // `auto_activated_minors_for_buffer_kind`; the popup's
    // all-sources view and `<C-b>` filter both consume its
    // contribution.
    registry
        .register(BufferWordsMode)
        .expect("buffer-words-mode must register without conflict");
    // CSM.7: path-completion-mode -- contributes filesystem-
    // entry candidates inside string scopes.
    registry
        .register(PathCompletionMode)
        .expect("path-completion-mode must register without conflict");
    // M.7.0: display minor modes -- user-toggleable wrappers
    // around typed display options.
    registry
        .register(LineNumbersMode)
        .expect("line-numbers-mode must register without conflict");
    registry
        .register(RelativeLineNumbersMode)
        .expect("relative-line-numbers-mode must register without conflict");
    registry
        .register(WrapMode)
        .expect("wrap-mode must register without conflict");
    registry
        .register(ReadOnlyMode)
        .expect("read-only-mode must register without conflict");
    // PF.4: the keys every file viewer shares (`q`), implied by `image-mode`
    // and `pdf-mode`.
    registry
        .register(ViewerMode)
        .expect("viewer-mode must register without conflict");
    // M.7.2: whitespace + current-line-highlight modes. Their
    // backing typed options exist; the renderer's painting hooks
    // land in M.7.3.
    registry
        .register(WhitespaceShowMode)
        .expect("whitespace-show-mode must register without conflict");
    registry
        .register(CurrentLineHighlightMode)
        .expect("current-line-highlight-mode must register without conflict");
    // BC.5: `emacs-keys-mode` — the default-on universal `<C-x>` leader
    // tribute. A renderer-agnostic builtin with no owning feature crate, so it
    // registers with the foundation set. Its keymap layer is pushed host-side
    // (config-dependent prefix/enable + the live `KeymapHandle`) via
    // `emacs_keys_layer_bindings`.
    crate::emacs_keys_mode::register_emacs_keys_mode(registry);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foundation_modes_register_without_conflict() {
        let mut registry = ModeRegistry::new();
        register_foundation_modes(&mut registry);
        assert!(registry.is_registered(TextMode::mode_id()));
        // FileTreeMode + OilMode register from their feature
        // crates' helpers; not asserted here.
        assert!(registry.is_registered(HelpMode::mode_id()));
        assert!(registry.is_registered(MessagesMode::mode_id()));
        assert!(registry.is_registered(HoverMode::mode_id()));
        assert!(registry.is_registered(CompletionMode::mode_id()));
        assert!(registry.is_registered(CompletionPopupMode::mode_id()));
        assert!(registry.is_registered(BufferWordsMode::mode_id()));
        assert!(registry.is_registered(PathCompletionMode::mode_id()));
        // M.7.0 display minors.
        assert!(registry.is_registered(LineNumbersMode::mode_id()));
        assert!(registry.is_registered(RelativeLineNumbersMode::mode_id()));
        assert!(registry.is_registered(WrapMode::mode_id()));
        assert!(registry.is_registered(ReadOnlyMode::mode_id()));
        // M.7.2 display minors.
        assert!(registry.is_registered(WhitespaceShowMode::mode_id()));
        assert!(registry.is_registered(CurrentLineHighlightMode::mode_id()));
    }

    /// `lattice paper.pdf` and `:e paper.pdf` open through one decision. A
    /// presented file type is never read (its bytes are not UTF-8, and the
    /// read fails), an ordinary file is read as text, and a missing one is a
    /// new file. Without `open_document`, the command line called
    /// `Document::open_or_new` directly and failed on the first case.
    #[test]
    fn the_foundation_set_opens_a_presented_file_without_reading_it() {
        let dir = std::env::temp_dir().join(format!("lattice-open-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut registry = ModeRegistry::new();
        register_foundation_modes(&mut registry);

        for name in ["paper.pdf", "diagram.PNG"] {
            let path = dir.join(name);
            std::fs::write(&path, [0x25, 0x50, 0xff, 0xfe, 0x00, 0x80]).unwrap();
            let (doc, is_new) = registry.open_document(&path).unwrap();
            assert!(!is_new, "{name}");
            assert_eq!(doc.path(), Some(path.as_path()), "{name}");
            assert_eq!(doc.text(), "", "{name} was not read");
        }

        let text = dir.join("notes.txt");
        std::fs::write(&text, "hello\n").unwrap();
        let (doc, is_new) = registry.open_document(&text).unwrap();
        assert!(!is_new);
        assert_eq!(doc.text(), "hello\n");

        let (_, is_new) = registry.open_document(&dir.join("new.txt")).unwrap();
        assert!(is_new, "nothing on disk is a new file");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
