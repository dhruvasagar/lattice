//! The ex-command aliases: the words a user types at `:` (`w`, `terminal`,
//! `Tree`) for the commands registered under canonical names (`ex:write`,
//! `ex:terminal`, `ex:filetree`).
//!
//! Aliases are not registry entries, so `:describe-command` and the palette
//! show one row per command, not five. They live beside the registry because
//! every reader of a command name resolves it the same way
//! ([`crate::CommandRegistry::resolve`]): the `:` parser, introspection, and
//! the plugin host's command gate, which must check the command that will
//! run, not a different reading of the same word.

/// The alias table, `(alias, canonical)`.
pub fn table() -> &'static [(&'static str, &'static str)] {
    ALIAS_TABLE
}

/// The canonical name `alias` stands for, if it is one.
pub fn canonical(alias: &str) -> Option<&'static str> {
    ALIAS_TABLE
        .iter()
        .find_map(|(short, canon)| (*short == alias).then_some(*canon))
}

/// The preferred user-facing alias of `canonical`: the longest, so the most
/// descriptive (`write` over `w`, `nohlsearch` over `noh`). `None` for a
/// command with no alias, whose canonical name is the user-facing form.
pub fn preferred_alias_for(canonical: &str) -> Option<&'static str> {
    ALIAS_TABLE
        .iter()
        .filter(|(_, c)| *c == canonical)
        .map(|(short, _)| *short)
        .max_by_key(|s| s.len())
}

pub(crate) static ALIAS_TABLE: &[(&str, &str)] = &[
    ("w", "ex:write"),
    ("write", "ex:write"),
    ("q", "ex:quit"),
    ("quit", "ex:quit"),
    ("wq", "ex:write-quit"),
    // WE.4: vim's `:wa` / `:wall`.
    ("wa", "ex:write-all"),
    ("wall", "ex:write-all"),
    ("x", "ex:write-quit"),
    // `:qa` quits the whole editor (every pane + tab), distinct from
    // `:q` which closes a single pane unless it's the last one.
    ("qa", "ex:quit-all"),
    ("qall", "ex:quit-all"),
    ("quitall", "ex:quit-all"),
    // `:only` / `:on` -- close every pane except the active one
    // (vim's `<C-w>o`). Pane axis of `:tabonly`.
    ("only", "ex:only"),
    ("on", "ex:only"),
    // Pane splits + close (vim `:sp` / `:vs` / `:clo`).
    ("split", "ex:split"),
    ("sp", "ex:split"),
    ("vsplit", "ex:vsplit"),
    ("vsp", "ex:vsplit"),
    ("vs", "ex:vsplit"),
    ("close", "ex:close"),
    ("clo", "ex:close"),
    // ZP.2: `:zoom-pane` -- the non-destructive `:only`. One alias,
    // the dashed namespaced form: no vim-tradition short, because
    // the 1-2 letter slots are scarce and reserved for
    // vim-canonical commands, and no bare `:zoom`, which a future
    // font/UI scale command in the GPUI peer has the better claim on.
    ("zoom-pane", "ex:zoom-pane"),
    // `:redr[aw][!]` -- vim's ex form of `<C-l>`. `redr` is vim's own
    // abbreviation, so it is a vim-canonical short, not a new one.
    ("redraw", "ex:redraw"),
    ("redr", "ex:redraw"),
    ("noh", "ex:nohlsearch"),
    ("nohl", "ex:nohlsearch"),
    ("nohlsearch", "ex:nohlsearch"),
    ("reg", "ex:registers"),
    ("registers", "ex:registers"),
    ("marks", "ex:marks"),
    ("d", "ex:delete"),
    ("delete", "ex:delete"),
    ("pu", "ex:put"),
    ("put", "ex:put"),
    ("set", "ex:set"),
    // T.9.b (2026-06-18): `:colorscheme` + the vim short `:colo`.
    ("colorscheme", "ex:colorscheme"),
    ("colo", "ex:colorscheme"),
    ("setlocal", "ex:setlocal"),
    ("sl", "ex:setlocal"),
    ("setglobal", "ex:setglobal"),
    ("sg", "ex:setglobal"),
    ("e", "ex:edit"),
    ("edit", "ex:edit"),
    ("describe-command", "ex:describe-command"),
    ("describe-buffer", "ex:describe-buffer"),
    ("apropos", "ex:apropos"),
    ("describe-key", "ex:describe-key"),
    ("keymap", "ex:keymap"),
    ("bn", "ex:bnext"),
    ("bnext", "ex:bnext"),
    ("bp", "ex:bprev"),
    ("bprev", "ex:bprev"),
    // Issue #29 (2026-05-22): tab management.
    ("tabn", "ex:tabnext"),
    ("tabnext", "ex:tabnext"),
    ("tabp", "ex:tabprev"),
    ("tabprev", "ex:tabprev"),
    ("tabprevious", "ex:tabprev"),
    ("tabN", "ex:tabprev"),
    ("tabnew", "ex:tabnew"),
    ("tabe", "ex:tabnew"),
    ("tabedit", "ex:tabnew"),
    ("tabc", "ex:tabclose"),
    ("tabclose", "ex:tabclose"),
    // Issue #40 / Terminal-mode T1 (2026-05-22).
    ("term", "ex:terminal"),
    ("terminal", "ex:terminal"),
    ("tnew", "ex:terminal"),
    // T4 (2026-05-25): `:tabterminal [cmd]` opens a fresh tab
    // and lands a terminal in it. Sugar for `:tabnew | :terminal`.
    ("tabterminal", "ex:tabterminal"),
    ("tabterm", "ex:tabterminal"),
    ("tabo", "ex:tabonly"),
    ("tabonly", "ex:tabonly"),
    ("tabm", "ex:tabmove"),
    ("tabmove", "ex:tabmove"),
    // `:ls` keeps vim/emacs's static text listing (`list-buffers`,
    // `<C-x><C-b>`). `:buffers` and `:b` open the fuzzy buffer picker —
    // consistent with `:files` opening the file picker; the picker is the
    // interesting, actionable surface.
    ("ls", "ex:buffers"),
    ("buffers", "ex:buffer-picker"),
    ("bd", "ex:bdelete"),
    ("bdelete", "ex:bdelete"),
    ("b", "ex:buffer-picker"),
    // Picker entry points (Phase 4.x picker work). `:picker
    // <source>` is the canonical surface; the per-source
    // aliases (`:files`, `:recent`) ship for vim muscle
    // memory and route through their dedicated effect.
    ("picker", "ex:picker"),
    ("files", "ex:files"),
    ("files-refresh", "ex:files-refresh"),
    ("recent", "ex:recent"),
    ("history", "ex:history"),
    ("Tree", "ex:filetree"),
    ("tree", "ex:filetree"),
    ("Filetree", "ex:filetree"),
    ("filetree", "ex:filetree"),
    ("TreeClose", "ex:filetree-close"),
    ("FiletreeClose", "ex:filetree-close"),
    ("filetree-close", "ex:filetree-close"),
    // `:Oil` is oil.nvim's spelling; `:oil` matches `:tree` beside it.
    ("Oil", "ex:oil"),
    ("oil", "ex:oil"),
    // IN.8b's LSP-independent formatter, so the generic name is honest.
    ("format", "ex:format"),
    ("reload-snippets", "ex:reload-snippets"),
    ("describe-option", "ex:describe-option"),
    // T.9.d (2026-06-18): theme-element / face introspection. Both the
    // element-name and the emacs `face` framing route to the one
    // command.
    ("describe-element", "ex:describe-element"),
    ("describe-face", "ex:describe-element"),
    ("options", "ex:options"),
    // PI.2: plugin-API introspection.
    ("describe-plugin-api", "ex:describe-plugin-api"),
    ("list-plugin-apis", "ex:list-plugin-apis"),
    ("export-plugin-api", "ex:export-plugin-api"),
    ("list-commands", "ex:list-commands"),
    ("describe-plugin", "ex:describe-plugin"),
    ("list-plugins", "ex:list-plugins"),
    ("describe-events", "ex:describe-events"),
    ("describe-event", "ex:describe-event"),
    // CR.6 (2026-06-24): the diff/hunk commands no longer need aliases —
    // `lattice_diff::install()` registers them under their plain canonical
    // names (`diff`, `diffsplit`, `hunk-next`, …), so `:diff` resolves
    // directly (the multibuffer pattern). No host `ex:diff*` shim remains.
    ("list-modes", "ex:list-modes"),
    ("describe-mode", "ex:describe-mode"),
    // DAM.1: `describe-active-modes`, deliberately NOT
    // `describe-modes` — the shorter name is a prefix-sibling of
    // `describe-mode` and would break its `<Tab>` completion.
    ("describe-active-modes", "ex:describe-active-modes"),
    ("describe-bindings", "ex:describe-bindings"),
    (
        "describe-option-resolution",
        "ex:describe-option-resolution",
    ),
    ("tutor", "ex:tutor"),
    ("Tutor", "ex:tutor"),
    ("tutor-next", "ex:tutor-next"),
    ("tutor-next-section", "ex:tutor-next-section"),
    ("tutor-prev-section", "ex:tutor-prev-section"),
    ("tutor-fireworks", "ex:tutor-fireworks"),
    ("tutor-prev", "ex:tutor-prev"),
    ("hover", "ex:hover"),
    ("HoverClose", "ex:hover-close"),
    ("h", "ex:help"),
    ("help", "ex:help"),
    // K.3.1 (2026-06-02): emacs-style canonical name for the
    // help-for-help entry point. Same effect as `:help` — the
    // <C-h>-prefix bindings (`<C-h><C-h>` / `<C-h>?`) wire here
    // per the K.3 help-prefix slice plan.
    ("help-for-help", "ex:help"),
    ("diagnostics", "ex:diagnostics"),
    ("diag", "ex:diagnostics"),
    ("diag-next", "ex:diag-next"),
    ("dnext", "ex:diag-next"),
    ("diag-prev", "ex:diag-prev"),
    ("dprev", "ex:diag-prev"),
    // CM.2 / CM.7 (2026-07-22): `:cnext`/`:cn`/`:cprev`/`:cp` repointed
    // from `ex:diag-*` to the error-list family. Error-list commands touch
    // ONLY the error list (no diagnostic fallback — dedicated
    // `]d`/`[d` + `:diag-*` own diagnostics); an empty list echoes
    // `no error list`, matching vim's `E42: No Errors`.
    // naming-2026-07-22: readable canonical names (`next-error`, emacs
    // vocabulary) lead; the vim `:c*` spellings are aliases onto them.
    ("cnext", "next-error"),
    ("cn", "next-error"),
    ("cprev", "previous-error"),
    ("cp", "previous-error"),
    ("cc", "error"),
    // The error picker (`:error`; parallel to `:diagnostics`).
    ("clist", "error-list"),
    ("cl", "error-list"),
    ("cfirst", "first-error"),
    ("crewind", "first-error"),
    ("cr", "first-error"),
    ("clast", "last-error"),
    // File-level traversal.
    ("cnextfile", "next-error-file"),
    ("cnf", "next-error-file"),
    ("cprevfile", "previous-error-file"),
    ("cpf", "previous-error-file"),
    // The grouped *problems* multibuffer (`:problems`; vim `:copen`/`:cclose`).
    ("copen", "problems"),
    ("cclose", "problems-close"),
    // LSP commands. Naming convention:
    //
    // 1. Dashed canonical only. Every LSP-coupled command has
    //    exactly one user-facing form -- the explicit `lsp-*`
    //    dashed name that tracks the canonical `ex:lsp-*` id.
    //    Generic names (`format`, `rename`, `complete`,
    //    `signature-help`, `code-actions`, `format-range`) are
    //    NOT registered as LSP aliases. They imply genericness
    //    -- a non-LSP `:format` could come from rustfmt-direct,
    //    a project formatter, treesitter, etc. -- and silently
    //    no-op when no LSP server (or no server with the
    //    relevant capability) is attached. The explicit
    //    `lsp-` prefix makes the dependency visible at the
    //    cmdline and reserves the generic names for future
    //    non-LSP implementations.
    //
    // 2. No collapsed forms (`lspformat`, `lspcodeaction`,
    //    `signaturehelp`, ...). They duplicate the dashed
    //    canonical with no visual benefit.
    //
    // 3. No vim-style 1-2 letter shortcuts for LSP commands.
    //    Vim shorts (`cn`, `cp`, `bn`, `bp`, etc.) come from
    //    decades of vim tradition tied to specific commands
    //    (`:cnext` etc.). LSP didn't exist when those were
    //    canonised, so any 1-2 letter LSP shortcut would be
    //    novel -- and `fmt` / `rn` / `ca` are too generic to
    //    earn that scarcity. If the user-config alias
    //    mechanism eventually lands (slice 8.h's WIT-shaped
    //    plugin / init.rs API), users / plugins can add their
    //    own personal shortcuts.
    ("messages", "ex:messages"),
    ("msg", "ex:messages"),
    ("lsp-log", "ex:lsp-log"),
    ("lsp-trace", "ex:lsp-trace"),
    ("lsp-trace-log", "ex:lsp-trace-log"),
    ("lsp-status", "ex:lsp-status"),
    // LR.2: the editable references view (the picker stays on `gr`).
    ("lsp-references", "ex:lsp-references"),
    // EP.6: references into the error list, on demand.
    (
        "lsp-references-to-error-list",
        "ex:lsp-references-to-error-list",
    ),
    // EP.4: exactly one alias — dashed + `lsp-` namespaced. No
    // collapsed form, no generic `diagnostics` alias.
    (
        "lsp-diagnostics-to-error-list",
        "ex:lsp-diagnostics-to-error-list",
    ),
    ("lsp-server-log", "ex:lsp-server-log"),
    ("lsp-restart", "ex:lsp-restart"),
    ("lsp-progress-cancel", "ex:lsp-progress-cancel"),
    ("lsp-expand-region", "ex:lsp-expand-region"),
    ("lsp-shrink-region", "ex:lsp-shrink-region"),
    ("lsp-log-level", "ex:lsp-log-level"),
    ("lsp-log-clear", "ex:lsp-log-clear"),
    // Navigation pickers (Phase 4.2.e / 4.2.f).
    ("lsp-symbols", "ex:lsp-symbols"),
    ("lsp-workspace-symbol", "ex:lsp-workspace-symbol"),
    // 4.5.a -- call hierarchy.
    ("lsp-incoming-calls", "ex:lsp-incoming-calls"),
    ("lsp-outgoing-calls", "ex:lsp-outgoing-calls"),
    // 4.5.b -- type hierarchy.
    ("lsp-supertypes", "ex:lsp-supertypes"),
    ("lsp-subtypes", "ex:lsp-subtypes"),
    // 4.5.g -- moniker (cross-project symbol id).
    ("lsp-moniker", "ex:lsp-moniker"),
    // 4.5.d -- code lens picker.
    ("lsp-code-lens", "ex:lsp-code-lens"),
    // 4.5.e -- color presentation picker.
    ("lsp-color-presentation", "ex:lsp-color-presentation"),
    // Phase 4.3 edits.
    ("lsp-format", "ex:lsp-format"),
    ("lsp-format-range", "ex:lsp-format-range"),
    ("lsp-signature-help", "ex:lsp-signature-help"),
    ("lsp-complete", "ex:lsp-complete"),
    ("lsp-rename", "ex:lsp-rename"),
    ("lsp-code-action", "ex:lsp-code-action"),
    ("cd", "ex:cd"),
    ("chdir", "ex:cd"),
    ("pwd", "ex:pwd"),
    // PR.2. Dashed, not collapsed, and no 1-2 letter short: those slots
    // are scarce and reserved for vim-canonical commands.
    ("project-root", "ex:project-root"),
];
