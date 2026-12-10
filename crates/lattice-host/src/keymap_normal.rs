//! Normal-mode binding registration + lookup helper.
//!
//! Audit slice 8.g (Normal mode) is sub-sliced; this module
//! handles the 8.g.i deliverable -- the **simple single-key
//! bindings** that don't depend on App-side state (counts,
//! pending prefixes, macro recording, operator-pending). The
//! remaining sub-slices migrate the rest:
//!
//! - 8.g.ii -- `g_` / `z_` family.
//! - 8.g.iii -- operator-pending -> motion / text-object trie
//!   expansion.
//! - 8.g.iv -- count accumulator (stays input-side; attaches to
//!   the resolved invocation).
//! - 8.g.v -- mark / register / find-char wildcards.
//! - 8.g.vi -- `<C-w>` window-management sub-tree.
//!
//! ## What 8.g.i registers
//!
//! - **Motions** (with `<Left>` / `<Down>` / `<Up>` /
//!   `<Right>` / `<Home>` / `<End>` aliases): `h`, `j`, `k`,
//!   `l`, `0`, `$`, `^`, `w`, `b`, `e`, `W`, `B`, `E`, `}`,
//!   `{`, `)`, `(`, `G`. Each binds to
//!   `CommandInvocation::of(motion.0)` -- the dispatcher
//!   returns `Action::Invoke(command.clone())`.
//! - **Viewport jumps**: `H` / `M` / `L`.
//! - **Mode entry**: `i`, `a`, `o`, `O`, `:`, `v`, `V`, `R`.
//! - **Paste**: `p`, `P`.
//! - **Pseudo-operators with built-in target**: `D` (= `d$`),
//!   `C` (= `c$`), `S` (= `cc`), `Y` (= `yy`), `x` (= delete
//!   one char right). These bind to the typed
//!   `CommandInvocation` directly (no operator-pending state),
//!   so they stay single-chord even though they conceptually
//!   compose an operator with a target.
//! - **Misc single-chord**: `J` (line-join), `;` / `,`
//!   (find-repeat), `~` (toggle case), `K` (LSP hover), `/` /
//!   `?` (enter search), `n` / `N` / `*` / `#` (search nav),
//!   `%` (match bracket), `u` (undo), `.` (dot-repeat), `-`
//!   (oil parent dir), `<Tab>` (jump-list forward), `<PageUp>`
//!   / `<PageDown>` (count-10 line-down/up).
//!
//! ## What 8.g.i leaves in `input::translate_normal`
//!
//! - Pending-state resolution (`AfterCtrlW`, `AfterG`,
//!   `AfterOperator`, `AfterFindChar`, `AfterTextObject`,
//!   `AfterZ`, `AfterSetMark`, `AfterJumpMark{Line,Exact}`,
//!   `AfterRegister`, `AfterMacroStart`, `AfterMacroPlay`).
//! - `<C-...>` chords (8.g.vi).
//! - Numeric prefix accumulator.
//! - Operator-leading single keys (`d` / `c` / `y` / `>` / `<`)
//!   -- they set `Pending::AfterOperator` (8.g.iii).
//! - Pending-prefix single keys (`g`, `z`, `q`, `@`, `"`, `m`,
//!   `'`, `` ` ``, `f`, `F`, `t`, `T`).
//!
//! `input::translate_normal` now starts with a `lookup_normal`
//! call against the registry; on `Some(action)` it returns
//! immediately, on `None` it falls through to the legacy
//! match arm. As subsequent sub-slices migrate more bindings,
//! the legacy match arm shrinks; 8.g.vi closes it out.
//!
//! ## Modifier transparency
//!
//! `dispatch_normal`'s `lookup_normal` tries the chord AS PRESSED
//! first and only falls back to a form with `ALT` and `SUPER`
//! stripped (OS.0c, `lookup_normal_chord`); `CTRL` and `SHIFT` are
//! preserved either way. It stripped unconditionally until OS.0c,
//! which made an ALT-bearing Normal binding — legal over the
//! `modes` WIT seam, and what org's `<M-CR>` and meta-arrows need —
//! impossible to fire.
//! `KeyChord::from_event` already strips redundant SHIFT on
//! bare letters, so `(Char('H'), NONE)` is the canonical chord
//! for both `H` and `<S-h>` -- the trie only needs one entry
//! per uppercase letter. CTRL-bearing chords are filtered by
//! the legacy CTRL guard above the lookup call site, so the
//! trie never sees them in slice 8.g.i (they migrate in
//! 8.g.vi together with the `<C-w>` sub-tree).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lattice_grammar::SourceLocation;
use lattice_grammar::Target;
use lattice_grammar::args::{ArgValue, Args};
use lattice_grammar::builtins::Builtins;
use lattice_grammar::command::CommandInvocation;
use lattice_protocol::ids::CommandId;
use lattice_syntax::SyntaxMotionIds;
use lattice_syntax::SyntaxTextObjectIds;

use crate::action::{Action, FindKind};
use crate::actions::ActionIds;
use crate::chord::{KeyChord, KeyKind, KeyMods, SpecialKey};
use crate::keymap::BindingMode;
use crate::keymap_registry::KeymapHandle;
use crate::keymap_trie::{BoundCommand, CharArg, ChordPattern, KeymapLayer, LookupResult};

/// Register the slice 8.g.i Normal-mode catalog into the
/// supplied handle's `Builtin` layer. The legacy
/// `input::translate_normal` keeps its match arm for the
/// bindings not yet in this catalog.
///
/// `actions` is the App-side action ID table (slice 8.i; see
/// `docs/dev/notes/8i-approach.md`). Bindings that historically fired an
/// `Action::Foo` directly via `bind_legacy` get migrated to
/// `bind(... CommandInvocation::of(actions.foo) ...)` as the
/// per-batch slices land; the rest stay on the bridge until
/// their batch's turn.
pub fn register_normal_bindings(
    handle: &KeymapHandle,
    builtins: &Builtins,
    actions: &ActionIds,
    syntax_textobjects: &SyntaxTextObjectIds,
    syntax_motions: &SyntaxMotionIds,
) {
    let layer = KeymapLayer::Builtin;
    let mode = BindingMode::Normal;

    // ---- Motions: typed CommandInvocation, no count baked in.
    // Sourced from the shared `motion_rows` table so Normal /
    // operator-pending / Visual never drift -- a motion added there
    // lights up in all three surfaces.
    for (chord, motion) in motion_rows(builtins) {
        handle.bind(
            layer,
            mode,
            std::slice::from_ref(&chord),
            CommandInvocation::of(motion.0),
            source(),
        );
    }

    // ---- TSM.4: the sixteen tree-sitter structural motions
    // (`]f`/`[f`/`]F`/`[F`, `]c`/`[c`/`]C`/`[C`, `]a`/`[a`/`]A`/`[A`,
    // `]l`/`[l`/`]L`/`[L`). Sourced from the shared `syntax_motion_rows`
    // table so Normal / operator-pending / Visual never drift, exactly
    // as `motion_rows` above. Each row is a full two-key sequence.
    for (seq, motion) in syntax_motion_rows(syntax_motions) {
        handle.bind(layer, mode, &seq, CommandInvocation::of(motion.0), source());
    }

    // ---- Pseudo-operators: typed invocations with built-in
    // ---- targets / ranges, no follow-up motion needed.
    // `Y` -> yy (linewise yank).
    handle.bind(
        layer,
        mode,
        &[lit_char('Y')],
        CommandInvocation::of(builtins.yank.0).with_range(lattice_grammar::Range::CurrentLine),
        source(),
    );
    // `x` -> delete one char to the right.
    handle.bind(
        layer,
        mode,
        &[lit_char('x')],
        CommandInvocation::of(builtins.delete.0)
            .with_target(Target::Motion(builtins.char_right, Args::None)),
        source(),
    );
    // `D` = `d$` (delete to end of line).
    handle.bind(
        layer,
        mode,
        &[lit_char('D')],
        CommandInvocation::of(builtins.delete.0)
            .with_target(Target::Motion(builtins.line_end, Args::None)),
        source(),
    );
    // `C` = `c$` (change to end of line).
    handle.bind(
        layer,
        mode,
        &[lit_char('C')],
        CommandInvocation::of(builtins.change.0)
            .with_target(Target::Motion(builtins.line_end, Args::None)),
        source(),
    );
    // `S` = `cc` (substitute line).
    handle.bind(
        layer,
        mode,
        &[lit_char('S')],
        CommandInvocation::of(builtins.change.0).with_range(lattice_grammar::Range::CurrentLine),
        source(),
    );

    // ---- Legacy-action bindings (no `CommandInvocation` peer
    // ---- today; bridge stays until 8.i).

    // VM.3f: `H` / `M` / `L` are MOTIONS, as in vim (`dL`, `yH`, `vM` all work
    // there; checked in 9.2). As actions they composed with nothing and were
    // dead in Visual. The action ids stay registered for the WIT
    // `JumpViewport` effect.
    for (key, motion) in [
        ('H', builtins.viewport_top),
        ('M', builtins.viewport_middle),
        ('L', builtins.viewport_bottom),
    ] {
        handle.bind(
            layer,
            mode,
            &[lit_char(key)],
            CommandInvocation::of(motion.0),
            source(),
        );
    }

    // Paste.
    handle.bind(
        layer,
        mode,
        &[lit_char('p')],
        CommandInvocation::of(actions.paste_after),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char('P')],
        CommandInvocation::of(actions.paste_before),
        source(),
    );
    // The rest of vim's put family. `]P` and `[P` are `[p`, as in vim.
    for (chords, action) in [
        (
            vec![lit_char('g'), lit_char('p')],
            actions.put_after_cursor_end,
        ),
        (
            vec![lit_char('g'), lit_char('P')],
            actions.put_before_cursor_end,
        ),
        (vec![lit_char(']'), lit_char('p')], actions.put_after_indent),
        (
            vec![lit_char('['), lit_char('p')],
            actions.put_before_indent,
        ),
        (
            vec![lit_char(']'), lit_char('P')],
            actions.put_before_indent,
        ),
        (
            vec![lit_char('['), lit_char('P')],
            actions.put_before_indent,
        ),
    ] {
        handle.bind(
            layer,
            mode,
            &chords,
            CommandInvocation::of(action),
            source(),
        );
    }

    // Mode entry.
    handle.bind(
        layer,
        mode,
        &[lit_char('i')],
        CommandInvocation::of(actions.enter_mode_insert),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char('a')],
        CommandInvocation::of(actions.enter_append),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char('I')],
        CommandInvocation::of(actions.enter_insert_first_non_blank),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char('A')],
        CommandInvocation::of(actions.enter_append_end_of_line),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char('o')],
        CommandInvocation::of(actions.open_line_below),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char('O')],
        CommandInvocation::of(actions.open_line_above),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char(':')],
        CommandInvocation::of(actions.enter_command_line),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char('v')],
        CommandInvocation::of(actions.enter_visual_charwise),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char('V')],
        CommandInvocation::of(actions.enter_visual_linewise),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char('R')],
        CommandInvocation::of(actions.enter_mode_replace),
        source(),
    );

    // Misc single-chord.
    handle.bind(
        layer,
        mode,
        &[lit_char('J')],
        CommandInvocation::of(actions.join_lines_with_space),
        source(),
    );
    // VM.3c: `;` / `,` are the MOTIONS, not `action:find-repeat*`. As actions
    // they could not take an operator (`d;`) and VM.1's derivation could not
    // mirror them into Visual, so both were unreachable from a selection.
    // The action ids stay registered — `AppEffect::FindRepeat` crosses the
    // plugin boundary.
    handle.bind(
        layer,
        mode,
        &[lit_char(';')],
        CommandInvocation::of(builtins.find_repeat.0),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char(',')],
        CommandInvocation::of(builtins.find_repeat_reverse.0),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char('~')],
        CommandInvocation::of(actions.toggle_case_at_cursor),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char('/')],
        CommandInvocation::of(actions.enter_search_forward),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char('?')],
        CommandInvocation::of(actions.enter_search_backward),
        source(),
    );
    // VM.3d-2: `n` / `N` / `*` / `#` are MOTIONS, as in vim (`dn`, `yN`, `vn`,
    // `d*` all work there; checked in 9.2). As actions they composed with
    // nothing and were dead in Visual. Normal is the only mode named here: the
    // keymap's mirror puts them in Visual, and `expand_grammar_rows` gives them
    // their operator rows. The action ids stay registered for the WIT effects.
    // VM.3d-3: `g*` / `g#`, the partial-word peers. Two keys rather than one,
    // so they are bound below rather than in the single-char loop; `g` is a
    // prefix with many chords, so extending it is safe (a TERMINAL `g` would
    // kill every longer one).
    for (key, motion) in [
        ('*', builtins.search_word_forward_partial),
        ('#', builtins.search_word_backward_partial),
    ] {
        handle.bind(
            layer,
            mode,
            &[lit_char('g'), lit_char(key)],
            CommandInvocation::of(motion.0),
            source(),
        );
    }
    for (key, motion) in [
        ('n', builtins.search_next),
        ('N', builtins.search_prev),
        ('*', builtins.search_word_forward),
        ('#', builtins.search_word_backward),
    ] {
        handle.bind(
            layer,
            mode,
            &[lit_char(key)],
            CommandInvocation::of(motion.0),
            source(),
        );
    }
    // VM.3b: `%` is the MOTION, not `action:match-bracket`. Binding the
    // action left `d%` and `v%` unbound — an action does not compose with an
    // operator and VM.1's derivation only mirrors motions into Visual. The
    // action id stays registered because `AppEffect::MatchBracket` crosses the
    // plugin boundary and a guest may still emit it.
    handle.bind(
        layer,
        mode,
        &[lit_char('%')],
        CommandInvocation::of(builtins.match_pair.0),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char('u')],
        CommandInvocation::of(actions.undo),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char('.')],
        CommandInvocation::of(actions.repeat_last_change),
        source(),
    );
    // `-` is NOT bound here. It opens the oil directory view, which is a
    // feature of lattice-listing, so `oil-global-mode` binds it on its own
    // `MinorMode` layer. Builtin is universal vim grammar.
    // Specials.
    handle.bind(
        layer,
        mode,
        &[lit_special(SpecialKey::Tab)],
        CommandInvocation::of(actions.jump_history_forward),
        source(),
    );
    // PageDown / PageUp -- count-10 line-down / line-up. These
    // bake the count into the invocation directly (no
    // pending-count interaction); legacy parity preserved.
    handle.bind(
        layer,
        mode,
        &[lit_special(SpecialKey::PageDown)],
        CommandInvocation::of(builtins.line_down.0).with_count(lattice_grammar::command::Count(10)),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_special(SpecialKey::PageUp)],
        CommandInvocation::of(builtins.line_up.0).with_count(lattice_grammar::command::Count(10)),
        source(),
    );
    // Issue #29 slice 3 (2026-05-22): tab navigation aliases.
    // `<C-PageDown>` = next tab; `<C-PageUp>` = previous tab.
    // Standard GUI/terminal binding many users expect alongside
    // `gt` / `gT`.
    handle.bind(
        layer,
        mode,
        &[ChordPattern::Literal(KeyChord {
            key: KeyKind::Special(SpecialKey::PageDown),
            mods: KeyMods::CTRL,
        })],
        CommandInvocation::of(actions.next_tab),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[ChordPattern::Literal(KeyChord {
            key: KeyKind::Special(SpecialKey::PageUp),
            mods: KeyMods::CTRL,
        })],
        CommandInvocation::of(actions.prev_tab),
        source(),
    );

    // ---- Slice 8.g.ii: `g_` family.
    //
    // `[g]` itself stays a partial trie node -- no terminal
    // binding here -- so lookup of `[g]` returns
    // `LookupResult::Partial`, which `lookup_normal`
    // translates into `SetPending(Pending::AfterG)`. The
    // second keystroke arrives with `pending = AfterG`; the
    // App's `Pending::AfterG` arm in `input::translate_normal`
    // calls `lookup_normal_with_prefix(handle, &[g_chord], event)`
    // to walk `[g, X]` against the same trie.
    let g = lit_char('g');

    handle.bind(
        layer,
        mode,
        &[g.clone(), lit_char('g')],
        CommandInvocation::of(builtins.goto_first_line.0),
        source(),
    );
    // RF.2: `gq` / `gw` get NO depth-2 terminal binding here, and that
    // omission is deliberate.
    //
    // A node with a terminal binding resolves as `Bound` before the walk
    // descends, so binding `[g, q]` to an operator-prefix action KILLS
    // every longer chord under it: `gqq`, `gqap`, `gqi(` all became
    // unreachable, silently, while the trie still reported them as
    // bound. The operator-pending cross-product below
    // (`register_operator_bindings`) is what makes `gq{motion}` work,
    // and it needs `[g, q]` to stay an internal node.
    //
    // Found by a test that pressed the keys rather than invoking the
    // operator — the trie lookup for `gqq` answered `Bound` the whole
    // time, so nothing short of a real keystroke would have caught it.
    // See `a-bound-prefix-kills-its-longer-chords`.
    handle.bind(
        layer,
        mode,
        &[g.clone(), lit_char('U')],
        CommandInvocation::of(actions.absorb_operator_upper),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[g.clone(), lit_char('u')],
        CommandInvocation::of(actions.absorb_operator_lower),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[g.clone(), lit_char('~')],
        CommandInvocation::of(actions.absorb_operator_toggle_case),
        source(),
    );
    // `g/` (Lattice extension): the project-search operator -- the global
    // counterpart of buffer search `/`. Armed like the case operators; the
    // following motion / text object supplies the query span.
    handle.bind(
        layer,
        mode,
        &[g.clone(), lit_char('/')],
        CommandInvocation::of(actions.absorb_operator_search),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[g.clone(), lit_char('v')],
        CommandInvocation::of(actions.reselect_last_visual),
        source(),
    );
    // SN.3d Select-mode entry: `gh` charwise, `gH` linewise,
    // `g<C-h>` blockwise — the Select analogues of `v` / `V` / `<C-v>`.
    // CTRL is preserved by `normalize_for_normal_lookup`, so
    // `g<C-h>` does not collide with `gh`.
    handle.bind(
        layer,
        mode,
        &[g.clone(), lit_char('h')],
        CommandInvocation::of(actions.enter_select_charwise),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[g.clone(), lit_char('H')],
        CommandInvocation::of(actions.enter_select_linewise),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[g.clone(), lit(KeyChord::ctrl('h'))],
        CommandInvocation::of(actions.enter_select_blockwise),
        source(),
    );
    // Issue #29 (2026-05-22): `gt` next tab, `gT` previous tab.
    // For `{N}gt` (absolute tab target), the count is picked
    // up via the existing chord-count prefix mechanism — the
    // handler `do_goto_tab` reads the count off the dispatched
    // action's payload (set by the count-override hook in
    // dispatch.rs when `count.is_some()`).
    handle.bind(
        layer,
        mode,
        &[g.clone(), lit_char('t')],
        CommandInvocation::of(actions.next_tab),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[g.clone(), lit_char('T')],
        CommandInvocation::of(actions.prev_tab),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[g.clone(), lit_char('J')],
        CommandInvocation::of(actions.join_lines_bare),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[g.clone(), lit_char(';')],
        CommandInvocation::of(actions.walk_mark_history_back),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[g.clone(), lit_char(',')],
        CommandInvocation::of(actions.walk_mark_history_forward),
        source(),
    );
    // CM.2 / CM.7 (2026-07-22): the error navigation chord set.
    // Builtin grammar (universal navigation over a core substrate, like
    // `<C-o>`/`<C-i>` over the jump ring), NOT a mode keymap. On an empty
    // list they echo `no error list` (no diagnostic fallback —
    // diagnostics are owned by `]d`/`[d`). `]q` / `[q` are PREFIXES here (`]qq`/`]qf`,
    // `[qq`/`[qf`), so neither is bound directly; the capital `]Q`/`[Q`
    // are the list extremes.
    //
    //   [Q first    ]Q last
    //   [qq prev     ]qq next
    //   [qf prevfile ]qf nextfile
    handle.bind(
        layer,
        mode,
        &[lit_char('['), lit_char('Q')],
        CommandInvocation::of(actions.error_first),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char(']'), lit_char('Q')],
        CommandInvocation::of(actions.error_last),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char('['), lit_char('q'), lit_char('q')],
        CommandInvocation::of(actions.error_prev),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char(']'), lit_char('q'), lit_char('q')],
        CommandInvocation::of(actions.error_next),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char('['), lit_char('q'), lit_char('f')],
        CommandInvocation::of(actions.error_prev_file),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char(']'), lit_char('q'), lit_char('f')],
        CommandInvocation::of(actions.error_next_file),
        source(),
    );
    // W.6: display-line motions (soft-wrap aware).
    handle.bind(
        layer,
        mode,
        &[g.clone(), lit_char('j')],
        CommandInvocation::of(actions.display_line_down),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[g.clone(), lit_special(SpecialKey::Down)],
        CommandInvocation::of(actions.display_line_down),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[g.clone(), lit_char('k')],
        CommandInvocation::of(actions.display_line_up),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[g.clone(), lit_special(SpecialKey::Up)],
        CommandInvocation::of(actions.display_line_up),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[g.clone(), lit_char('0')],
        CommandInvocation::of(actions.display_line_start),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[g.clone(), lit_char('$')],
        CommandInvocation::of(actions.display_line_end),
        source(),
    );

    // ---- Slice 8.g.ii: `z_` family.
    //
    // Same pattern: `[z]` is a partial trie node;
    // `lookup_normal` converts it to
    // `SetPending(Pending::AfterZ)`.
    let z = lit_char('z');
    // VM.3h: the `z` family works in Visual, as in vim. Two binds rather than
    // `bind_modes`, which rebuilds the merged trie per call. Not Select: `z`
    // is printable there and must overtype. The fold commands decide for
    // themselves what a selection means (range for `zo`/`zc`/`zd`/`zO`/`zC`/
    // `zD`, the cursor for `za`); scrolls and jumps act at the cursor, and a
    // jump extends the selection like any cursor move.
    let bind_nv = |path: &[ChordPattern], action: lattice_grammar::CommandId| {
        for m in [mode, BindingMode::Visual] {
            handle.bind(layer, m, path, CommandInvocation::of(action), source());
        }
    };

    // Center-cursor scrolls. `zz` and `z.` both center.
    bind_nv(&[z.clone(), lit_char('z')], actions.scroll_cursor_to_center);
    bind_nv(&[z.clone(), lit_char('.')], actions.scroll_cursor_to_center);
    // Top-of-viewport scrolls. `zt` and `z<CR>` both align top.
    bind_nv(&[z.clone(), lit_char('t')], actions.scroll_cursor_to_top);
    bind_nv(
        &[z.clone(), lit_special(SpecialKey::Enter)],
        actions.scroll_cursor_to_top,
    );
    // Bottom-of-viewport scrolls. `zb` and `z-` both align bottom.
    bind_nv(&[z.clone(), lit_char('b')], actions.scroll_cursor_to_bottom);
    bind_nv(&[z.clone(), lit_char('-')], actions.scroll_cursor_to_bottom);

    // HS.2: horizontal scroll (wrap off). zl/zh scroll [count]
    // columns, zL/zH half the body width, zs/ze put the cursor's
    // column at the left / right edge.
    bind_nv(&[z.clone(), lit_char('l')], actions.h_scroll_right);
    bind_nv(&[z.clone(), lit_char('h')], actions.h_scroll_left);
    bind_nv(&[z.clone(), lit_char('L')], actions.h_scroll_half_right);
    bind_nv(&[z.clone(), lit_char('H')], actions.h_scroll_half_left);
    bind_nv(
        &[z.clone(), lit_char('s')],
        actions.h_scroll_cursor_left_edge,
    );
    bind_nv(
        &[z.clone(), lit_char('e')],
        actions.h_scroll_cursor_right_edge,
    );

    // Folds.
    // `zf` is an operator (VM.3h), registered with the others below. The action
    // it used to bind here required Visual but was bound in Normal only, so it
    // could never succeed.
    bind_nv(&[z.clone(), lit_char('o')], actions.open_fold_at_cursor);
    bind_nv(&[z.clone(), lit_char('c')], actions.close_fold_at_cursor);
    bind_nv(&[z.clone(), lit_char('a')], actions.toggle_fold_at_cursor);
    bind_nv(&[z.clone(), lit_char('R')], actions.open_all_folds);
    bind_nv(&[z.clone(), lit_char('M')], actions.close_all_folds);
    // org-cycle: `z<Space>` cycles the fold under the cursor
    // (FOLDED→CHILDREN→SUBTREE); `z<Tab>` cycles the whole buffer
    // (OVERVIEW→CONTENTS→SHOW-ALL). Both also reachable as `:fold-cycle` /
    // `:fold-cycle-global`. `<Tab>` here is a `z`-prefixed chord, distinct
    // from the bare `<Tab>` jump-list-forward binding.
    bind_nv(&[z.clone(), lit_char(' ')], actions.cycle_fold_at_cursor);
    bind_nv(
        &[z.clone(), lit_special(SpecialKey::Tab)],
        actions.cycle_folds_global,
    );
    // `zp`: go to the parent heading (one level up the fold hierarchy) —
    // emacs `outline-up-heading`. Distinct from `zj`/`zk` (next/prev fold edge).
    bind_nv(&[z.clone(), lit_char('p')], actions.goto_parent_fold);
    bind_nv(&[z.clone(), lit_char('d')], actions.delete_fold_at_cursor);
    // VM.3h: vim's recursive fold commands, previously unbound.
    bind_nv(&[z.clone(), lit_char('O')], actions.open_folds_recursively);
    bind_nv(&[z.clone(), lit_char('C')], actions.close_folds_recursively);
    bind_nv(
        &[z.clone(), lit_char('D')],
        actions.delete_folds_recursively,
    );
    // VM.3i: `zj` / `zk` are motions, so Normal is the only mode named here:
    // the keymap's mirror puts them in Visual (not Select, `z` is typed text),
    // and `expand_grammar_rows` gives them `dzj` / `yzk`.
    for (key, motion) in [
        ('j', builtins.goto_next_fold),
        ('k', builtins.goto_prev_fold),
    ] {
        handle.bind(
            layer,
            mode,
            &[z.clone(), lit_char(key)],
            CommandInvocation::of(motion.0),
            source(),
        );
    }
    bind_nv(&[z, lit_char('i')], actions.toggle_fold_enable);

    // ---- Slice 8.g.iii: operator-pending resolution.
    //
    // Each operator gets the same target / doubled / text-object /
    // find-char paths registered under its primary chord(s). The
    // five "single-chord" operators register under their own chord
    // (`[d]`, `[c]`, `[y]`, `[>]`, `[<]`) plus a terminal
    // `SetPending(AfterOperator(op))` at depth 1. The case
    // operators (`upper` / `lower` / `toggle_case`) ride under the
    // `g` prefix at depth 2 (`[g, U]`, `[g, u]`, `[g, ~]`); 8.g.ii
    // already wired their depth-2 terminal `SetPending` bindings,
    // so this slice just extends the path with depth-3 (motion /
    // doubled / text-object pending / find-char pending) and
    // depth-4 (text-object resolution) entries.
    register_operator_bindings(
        handle,
        &[lit_char('d')],
        builtins.delete,
        Some(ChordPattern::Literal(KeyChord::char('d'))),
        OperatorVocabulary::new(builtins, syntax_textobjects, syntax_motions),
        false,
    );
    register_operator_bindings(
        handle,
        &[lit_char('c')],
        builtins.change,
        Some(ChordPattern::Literal(KeyChord::char('c'))),
        OperatorVocabulary::new(builtins, syntax_textobjects, syntax_motions),
        false,
    );
    register_operator_bindings(
        handle,
        &[lit_char('y')],
        builtins.yank,
        Some(ChordPattern::Literal(KeyChord::char('y'))),
        OperatorVocabulary::new(builtins, syntax_textobjects, syntax_motions),
        false,
    );
    register_operator_bindings(
        handle,
        &[lit_char('>')],
        builtins.indent_right,
        Some(ChordPattern::Literal(KeyChord::char('>'))),
        OperatorVocabulary::new(builtins, syntax_textobjects, syntax_motions),
        false,
    );
    register_operator_bindings(
        handle,
        &[lit_char('<')],
        builtins.indent_left,
        Some(ChordPattern::Literal(KeyChord::char('<'))),
        OperatorVocabulary::new(builtins, syntax_textobjects, syntax_motions),
        false,
    );
    // IN.7: vim's `=` -- reindent. Registered exactly like `>` / `<`
    // so it composes with every motion and text object, and picks up
    // the doubled `==` current-line form from the same helper.
    register_operator_bindings(
        handle,
        &[lit_char('=')],
        builtins.reindent,
        Some(ChordPattern::Literal(KeyChord::char('='))),
        OperatorVocabulary::new(builtins, syntax_textobjects, syntax_motions),
        false,
    );
    // RF.2: reflow. TWO prefixes, ONE operator -- `gq` and `gw` are
    // the same verb, so both get the full operator-pending
    // cross-product and `gq{motion}` / `gw{motion}` / `gqi{obj}` all
    // compose.
    //
    // The doubled forms are `gqq` and `gww`, NOT the mixed `gqw` /
    // `gwq`. Zed collapses all four, and that is the one place this
    // does not follow it: `gqw` is "reflow over the `w` motion" in vim
    // and composes like every other operator+motion pair. Spending a
    // composition to gain a second spelling of `gqq` is a bad trade
    // against paramount #3, and nobody asked for the second spelling.
    for (prefix_char, doubled) in [('q', 'q'), ('w', 'w')] {
        register_operator_bindings(
            handle,
            &[lit_char('g'), lit_char(prefix_char)],
            builtins.reflow,
            Some(ChordPattern::Literal(KeyChord::char(doubled))),
            OperatorVocabulary::new(builtins, syntax_textobjects, syntax_motions),
            false,
        );
    }
    // RF.6: `g=` — the operator form of `:format`. Not a vim chord; it
    // exists because `:format` had no operator shape, which is why
    // people reach for `gq` and are disappointed. Doubled form `g==`.
    //
    // Like `gq` / `gw` above, `[g, =]` gets NO depth-2 terminal — a
    // terminal there would resolve before the walk descends and kill
    // `g==`, `g=ap`, `g=i{` silently.
    register_operator_bindings(
        handle,
        &[lit_char('g'), lit_char('=')],
        builtins.reformat,
        Some(ChordPattern::Literal(KeyChord::char('='))),
        OperatorVocabulary::new(builtins, syntax_textobjects, syntax_motions),
        false,
    );
    // Case operators -- prefix is the two-key sequence registered
    // at slice 8.g.ii. Their doubled forms (`gUU` / `guu` / `g~~`)
    // operate on the current line.
    register_operator_bindings(
        handle,
        &[lit_char('g'), lit_char('U')],
        builtins.upper,
        Some(ChordPattern::Literal(KeyChord::char('U'))),
        OperatorVocabulary::new(builtins, syntax_textobjects, syntax_motions),
        false,
    );
    register_operator_bindings(
        handle,
        &[lit_char('g'), lit_char('u')],
        builtins.lower,
        Some(ChordPattern::Literal(KeyChord::char('u'))),
        OperatorVocabulary::new(builtins, syntax_textobjects, syntax_motions),
        false,
    );
    register_operator_bindings(
        handle,
        &[lit_char('g'), lit_char('~')],
        builtins.toggle_case,
        Some(ChordPattern::Literal(KeyChord::char('~'))),
        OperatorVocabulary::new(builtins, syntax_textobjects, syntax_motions),
        false,
    );
    // `g/` search operator (Lattice extension) -- same operator-pending
    // cross-product as the case operators, so `g/{motion}` / `g/i{obj}`
    // resolve. The doubled form `g//` runs it linewise on the current
    // line (like `gUU`).
    register_operator_bindings(
        handle,
        &[lit_char('g'), lit_char('/')],
        builtins.search,
        Some(ChordPattern::Literal(KeyChord::char('/'))),
        OperatorVocabulary::new(builtins, syntax_textobjects, syntax_motions),
        false,
    );

    // VM.3h: `zf` — vim's fold operator. `zf{motion}`, `zfip`, `zff{char}`, and
    // `{Visual}zf` from the same call. No doubled form (see `doubled_self`).
    register_operator_bindings(
        handle,
        &[lit_char('z'), lit_char('f')],
        builtins.create_fold,
        None,
        OperatorVocabulary::new(builtins, syntax_textobjects, syntax_motions),
        false,
    );

    // ---- Slice 8.g.v: mark / register / find-char / macro
    // ---- wildcards. Each prefix chord is a partial trie node
    // ---- whose terminal sub-binding is a `CharLiteral`
    // ---- (matches any bare-printable char). The depth-1
    // ---- binding here arms the legacy `Pending::After*` state
    // ---- so the App's existing two-keystroke flow stays
    // ---- intact; the depth-2 wildcard binding carries a
    // ---- placeholder action that the dispatcher's
    // ---- `substitute_normal_capture` rewrites with the
    // ---- captured char.

    // `m<X>` -- set mark X. The `[m]` standalone prefix is
    // unbound (slice 8.i.4.a): the trie returns Partial because
    // `[m, *]` exists, and `lookup_normal` synthesises
    // `Action::AbsorbPartialChord(m)` so `App::partial_chord` =
    // `[m]`. Same shape for `'`, `` ` ``, `"`, `q`, `@`, `<C-w>`
    // below, plus `g` and `z` which never had a standalone bind.
    handle.bind(
        layer,
        mode,
        &[lit_char('m'), ChordPattern::CharLiteral(CharArg::Name)],
        CommandInvocation::of(actions.set_mark),
        source(),
    );

    // `'<X>` / `` `<X> `` are motions now (VM.3e): see
    // [`register_mark_paths`], which binds them beside `f` / `t`.

    // `"<X>` -- select register X for the next operator / paste.
    handle.bind(
        layer,
        mode,
        &[lit_char('"'), ChordPattern::CharLiteral(CharArg::Name)],
        CommandInvocation::of(actions.select_register),
        source(),
    );

    // MB.3: `q:` -- open the command-line history picker (vim's
    // command-line window, modernised as a fuzzy picker). Registered
    // as an EXACT `[q, ':']` path so it wins over the `[q, <reg>]`
    // macro wildcard below (trie precedence: exact children beat the
    // char wildcard). `:` is not a valid macro register, so this
    // steals nothing from `qa`..`qz` recording.
    handle.bind(
        layer,
        mode,
        &[lit_char('q'), lit_char(':')],
        CommandInvocation::of(actions.open_history_picker),
        source(),
    );
    // MB.5: `q/` / `q?` — open the search-line history picker.
    // Same exact-path trick as `q:` above so they don't steal
    // from `qa`..`qz` macro recording (`/` and `?` aren't valid
    // macro registers).
    handle.bind(
        layer,
        mode,
        &[lit_char('q'), lit_char('/')],
        CommandInvocation::of(actions.open_search_history_picker),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char('q'), lit_char('?')],
        CommandInvocation::of(actions.open_search_history_picker),
        source(),
    );
    // `q|` — the filter history (`:{range}!cmd`); a filter pipes lines
    // through a command. Exact path like the two above; `|` is not a
    // register either.
    handle.bind(
        layer,
        mode,
        &[lit_char('q'), lit_char('|')],
        CommandInvocation::of(actions.open_filter_history_picker),
        source(),
    );

    // `q<X>` -- start macro recording into register X.
    // `q` while recording stops; that case is handled before
    // the trie lookup in `compute_normal_action` because it
    // depends on the App-side `recording_macro` state.
    handle.bind(
        layer,
        mode,
        &[lit_char('q'), ChordPattern::CharLiteral(CharArg::Name)],
        CommandInvocation::of(actions.start_macro_record),
        source(),
    );

    // `@<X>` -- play macro from register X (`@@` repeats last).
    handle.bind(
        layer,
        mode,
        &[lit_char('@'), ChordPattern::CharLiteral(CharArg::Name)],
        CommandInvocation::of(actions.play_macro),
        source(),
    );

    // `f<X>` / `F<X>` / `t<X>` / `T<X>` -- find-char on the
    // current line (no operator). `[f]` etc. arm the pending
    // state; `[f, CharLiteral]` resolves to a typed
    // `Invoke(find_char_*, Args::Char(captured))`.
    register_find_char_paths(KeymapLayer::Builtin, handle, &[], None, builtins, &source());
    register_mark_paths(KeymapLayer::Builtin, handle, &[], None, builtins, &source());

    // `r<X>` -- replace the char(s) under the cursor with X (vim's
    // `r{char}`). The affected span is `char_right x count`, exactly
    // as `x` = delete over `char_right`; the `replace-char` operator
    // overwrites that range and stays in Normal. The target motion
    // carries a non-`None` `Args::Char('\0')` placeholder so
    // `substitute_invocation_char_arg` routes the captured char to the
    // OPERATOR's args (the replacement) rather than to the motion --
    // `char_right` ignores its args. `[r]` alone returns Partial (the
    // `[r, CharLiteral]` child exists) → the App arms its partial-chord
    // state and waits for the replacement key.
    handle.bind(
        layer,
        mode,
        &[lit_char('r'), ChordPattern::CharLiteral(CharArg::Text)],
        CommandInvocation::of(builtins.replace_char.0)
            .with_target(Target::Motion(builtins.char_right, Args::Char('\0'))),
        source(),
    );

    // ---- d/c/y/>/< as single-chord terminals that arm the
    // operator-pending state. `[g, U]` / `[g, u]` / `[g, ~]` were
    // already registered at slice 8.g.ii; their depth-2 binding
    // sets the same `SetPending(AfterOperator(...))` action.
    handle.bind(
        layer,
        mode,
        &[lit_char('d')],
        CommandInvocation::of(actions.absorb_operator_delete),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char('c')],
        CommandInvocation::of(actions.absorb_operator_change),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char('y')],
        CommandInvocation::of(actions.absorb_operator_yank),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char('>')],
        CommandInvocation::of(actions.absorb_operator_indent_right),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char('<')],
        CommandInvocation::of(actions.absorb_operator_indent_left),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit_char('=')],
        CommandInvocation::of(actions.absorb_operator_reindent),
        source(),
    );

    // ---- Slice 8.g.vi: CTRL chord bindings.
    //
    // Direct depth-1 entries, modifier preserved. Modifier
    // normalisation in `lookup_normal` keeps CTRL+SHIFT, so
    // `<C-d>` resolves as `(Char('d'), CTRL)` -- the chord the
    // trie stores. The legacy CTRL guard at the top of
    // `compute_normal_action` retires once these registrations
    // land; every CTRL-bearing chord now flows through the
    // registry like every other binding.
    //
    // `<C-c>` is deliberately NOT bound at the Builtin layer: it is a
    // prefix (magit's `<C-c>g` / `<C-c>f`, the llm chords), and a bound
    // `<C-c>` resolves before a second key can follow. For the same
    // reason no mode binds it bare in Normal; stops are `<C-g>`. Users
    // who want `<C-c>` → quit can `:map <C-c> :qa<CR>` or bind it in
    // their init.rs.

    // `<C-d>` / `<C-u>` -- half-page scroll. Bake `Count(10)`
    // into the invocation so 8.g.iv's `attach_count` honours it
    // when no user-typed prefix is in flight.
    // VM.3j-2: `<C-d>` / `<C-u>` are SCROLL commands, like `<C-f>` / `<C-b>`
    // below — not motions. They were bound to the `j` / `k` motions with a baked
    // `Count(10)`, which moved ten lines whatever the window height and, because
    // a motion composes, made `d<C-d>` delete eleven lines where vim deletes
    // nothing. Bound in Visual and Select too, for the reason VM.3h gives: vim
    // scrolls in those modes and a Ctrl chord never overtypes.
    for (key, action) in [('d', actions.half_page_down), ('u', actions.half_page_up)] {
        for m in [mode, BindingMode::Visual, BindingMode::Select] {
            handle.bind(
                layer,
                m,
                &[lit(KeyChord::ctrl(key))],
                CommandInvocation::of(action),
                source(),
            );
        }
    }

    // `gf` / `gF` / `gx`: the file or URL named under the cursor, or by the
    // Visual selection (vim's `v_gf`, `v_gx`). Built in because they are vim
    // grammar every buffer has; a mode that means something else by them
    // (an LSP document link, a chat's sources, a viewer's file) binds them on
    // its own layer, which wins.
    for (key, action) in [
        ('f', actions.goto_file),
        ('F', actions.goto_file_at_line),
        ('x', actions.open_externally),
    ] {
        for m in [mode, BindingMode::Visual] {
            handle.bind(
                layer,
                m,
                &[lit_char('g'), lit_char(key)],
                CommandInvocation::of(action),
                source(),
            );
        }
    }

    // Viewport / scroll / undo-tree / jump history / tag stack /
    // redraw / blockwise visual.
    // VM.3h: vim scrolls with these in Visual and Select too. They're
    // scrolling commands, not motions, so the motion mirror doesn't reach them;
    // a Ctrl chord never overtypes, so Select takes them. Separate binds rather
    // than `bind_modes`, which rebuilds the merged trie per call.
    for (key, action) in [
        ('f', actions.page_down),
        ('b', actions.page_up),
        ('e', actions.scroll_line_down),
        ('y', actions.scroll_line_up),
    ] {
        for m in [mode, BindingMode::Visual, BindingMode::Select] {
            handle.bind(
                layer,
                m,
                &[lit(KeyChord::ctrl(key))],
                CommandInvocation::of(action),
                source(),
            );
        }
    }
    handle.bind(
        layer,
        mode,
        &[lit(KeyChord::ctrl('r'))],
        CommandInvocation::of(actions.redo),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit(KeyChord::ctrl('o'))],
        CommandInvocation::of(actions.jump_history_back),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit(KeyChord::ctrl('i'))],
        CommandInvocation::of(actions.jump_history_forward),
        source(),
    );
    // PBH.3: the per-pane buffer trail, beside the global position ring
    // it parallels. `<C-6>` / `<C-7>` rather than `<C-^>` / `<C-_>`:
    // terminals send 0x1E / 0x1F and crossterm maps `b'\x1C'..=b'\x1F'`
    // to `Char('4'..'7') + CONTROL`, so these are the only spellings
    // that ever match. See docs/dev/architecture/pane-buffer-history.md §7.
    handle.bind(
        layer,
        mode,
        &[lit(KeyChord::ctrl('6'))],
        CommandInvocation::of(actions.pane_history_back),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit(KeyChord::ctrl('7'))],
        CommandInvocation::of(actions.pane_history_forward),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit(KeyChord::ctrl('t'))],
        CommandInvocation::of(actions.tag_stack_pop),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit(KeyChord::ctrl('l'))],
        CommandInvocation::of(actions.redraw_screen),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit(KeyChord::ctrl('v'))],
        CommandInvocation::of(actions.enter_visual_blockwise),
        source(),
    );
    handle.bind(
        layer,
        mode,
        &[lit(KeyChord::ctrl('q'))],
        CommandInvocation::of(actions.enter_visual_blockwise),
        source(),
    );

    // ---- `<C-w>` window-management sub-tree.
    //
    // Slice 8.i.4.a: the standalone `[<C-w>]` bind is gone --
    // the trie returns `Partial` and `lookup_normal` emits
    // `AbsorbPartialChord` (same shape as `g` / `z` / `m` / `'`
    // / etc. above). Children of `[<C-w>, *]` register their
    // resolutions below.
    register_ctrl_w_sub_tree(handle, actions);
}

/// Register every `[<C-w>, X]` path covered by the legacy
/// `resolve_after_ctrl_w`. Vim is lenient about the second key
/// after `<C-w>`: both ctrl-modified (`<C-w><C-l>`) and bare
/// (`<C-w>l`) variants navigate identically. Many terminals
/// also collapse `<C-h>` to Backspace and `<C-i>` to Tab; we
/// honour those mappings via the bare-key paths.
fn register_ctrl_w_sub_tree(handle: &KeymapHandle, actions: &ActionIds) {
    let layer = KeymapLayer::Builtin;
    let mode = BindingMode::Normal;
    let cw = lit(KeyChord::ctrl('w'));

    // Bare-key second chord (NextPane / PrevPane / split / close /
    // navigate). Includes the Tab / BackTab / arrow / Backspace
    // aliases the legacy supported.
    // Slice 8.i.4.d: pane chords routed through typed
    // `CommandKind::Action` invocations. Each chord binds the
    // resolved action's `CommandId` directly; App's
    // `apply_app_effect` maps `AppEffect::*Pane*` to the
    // legacy `Action::*Pane*` arms (the latter retire when
    // those arms are inlined in a future cleanup slice).
    let bare_table: &[(&[ChordPattern], CommandId)] = &[
        (
            &[lit_char('s'), lit_char('S')],
            actions.split_pane_horizontal,
        ),
        (&[lit_char('v')], actions.split_pane_vertical),
        (&[lit_char('c'), lit_char('q')], actions.close_pane),
        (
            &[
                lit_char('h'),
                lit_special(SpecialKey::Left),
                lit_special(SpecialKey::Backspace),
            ],
            actions.navigate_pane_left,
        ),
        (
            &[lit_char('j'), lit_special(SpecialKey::Down)],
            actions.navigate_pane_down,
        ),
        (
            &[lit_char('k'), lit_special(SpecialKey::Up)],
            actions.navigate_pane_up,
        ),
        (
            &[lit_char('l'), lit_special(SpecialKey::Right)],
            actions.navigate_pane_right,
        ),
        (
            &[lit_char('w'), lit_special(SpecialKey::Tab)],
            actions.next_pane,
        ),
        (
            &[
                lit_char('W'),
                ChordPattern::Literal(KeyChord {
                    key: KeyKind::Special(SpecialKey::Tab),
                    mods: KeyMods::SHIFT,
                }),
            ],
            actions.prev_pane,
        ),
        // Issue #28 (2026-05-22): split-ratio adjustment.
        (&[lit_char('=')], actions.equalize_panes),
        (&[lit_char('+')], actions.grow_pane_height),
        (&[lit_char('-')], actions.shrink_pane_height),
        (&[lit_char('>')], actions.grow_pane_width),
        (&[lit_char('<')], actions.shrink_pane_width),
        // T4 (2026-05-25): `<C-w>T` — move active pane to new tab.
        (&[lit_char('T')], actions.move_pane_to_new_tab),
        // ZP.2: `<C-w>z` — tmux's `prefix z`. `z` was free in this
        // layer, and it is the mnemonic every terminal user already
        // has. Deliberately NOT `o`: that is vim's destructive
        // `:only`, and a non-destructive command wearing it looks
        // identical on the first press and diverges on the second.
        (&[lit_char('z')], actions.toggle_zoom_pane),
        // `<C-w>f`: `gf` into a new split.
        (&[lit_char('f')], actions.goto_file_in_split),
    ];
    for (chords, action_id) in bare_table {
        for chord in chords.iter() {
            handle.bind(
                layer,
                mode,
                &[cw.clone(), chord.clone()],
                CommandInvocation::of(*action_id),
                source(),
            );
        }
    }

    // Ctrl-modified second chord: `<C-w><C-X>` mirrors `<C-w>X`
    // for the navigation / split / close / NextPane bindings.
    // `<C-c>` and `<C-q>` both map to ClosePane in the legacy
    // even though `<C-c>` is intercepted as Quit before the
    // pending arm runs (so the `<C-c>` registration is
    // unreachable in practice -- kept for parity with the
    // legacy table).
    let ctrl_table: &[(char, CommandId)] = &[
        ('w', actions.next_pane),
        ('h', actions.navigate_pane_left),
        ('j', actions.navigate_pane_down),
        ('k', actions.navigate_pane_up),
        ('l', actions.navigate_pane_right),
        ('s', actions.split_pane_horizontal),
        ('v', actions.split_pane_vertical),
        ('f', actions.goto_file_in_split),
        ('c', actions.close_pane),
        ('q', actions.close_pane),
        // ZP.2: `<C-w><C-z>`, for parity with the ctrl-modified
        // twins above — a held Ctrl should not change what the
        // chord means.
        ('z', actions.toggle_zoom_pane),
    ];
    for (c, action_id) in ctrl_table {
        handle.bind(
            layer,
            mode,
            &[cw.clone(), lit(KeyChord::ctrl(*c))],
            CommandInvocation::of(*action_id),
            source(),
        );
    }
}

fn lit(chord: KeyChord) -> ChordPattern {
    ChordPattern::Literal(chord)
}

/// The vocabulary an operator composes with: the host-resolved builtin
/// motions / text objects plus the syntax-driven ones, borrowed. Grouped
/// because every operator binding pass needs all three together.
#[derive(Clone, Copy)]
pub struct OperatorVocabulary<'a> {
    pub builtins: &'a Builtins,
    pub syntax_textobjects: &'a SyntaxTextObjectIds,
    pub syntax_motions: &'a SyntaxMotionIds,
}

impl<'a> OperatorVocabulary<'a> {
    pub fn new(
        builtins: &'a Builtins,
        syntax_textobjects: &'a SyntaxTextObjectIds,
        syntax_motions: &'a SyntaxMotionIds,
    ) -> Self {
        Self {
            builtins,
            syntax_textobjects,
            syntax_motions,
        }
    }
}

/// Register the slice 8.g.iii operator-pending paths for one
/// operator under `op_prefix`. Same shape across every operator:
/// motion targets, the doubled-operator current-line shorthand,
/// `i_` / `a_` text-object pendings + their resolutions, and
/// the `f` / `F` / `t` / `T` find-char pendings (resolution stays
/// in legacy `resolve_after_find_char` until 8.g.v).
///
/// `doubled_self` is the chord that triggers the linewise form
/// (e.g. `'d'` for `dd`, `'U'` for `gUU`). It's the trailing key
/// of the doubled form, not the prefix. `None` binds no doubled form:
/// vim has no `zff`, and a bound `[z, f, f]` would shadow `zff{char}`
/// (fold to the next `{char}`), because a bound prefix kills its longer
/// chords.
///
/// N.1.3 (2026-06-10): `pub` so boot can wire a *provider-contributed*
/// operator's chord (the narrow `zn`) into this universal
/// operator-pending layer. The operator SPEC + `apply` are owned by
/// the provider crate; only this chord-wiring lives here, because
/// operator-pending composition needs the host-resolved `Builtins`.
pub fn register_operator_bindings(
    handle: &KeymapHandle,
    op_prefix: &[ChordPattern],
    op: lattice_grammar::registry::OperatorId,
    doubled_self: Option<ChordPattern>,
    vocabulary: OperatorVocabulary<'_>,
    post_motion_char: bool,
) {
    register_operator_bindings_in(
        KeymapLayer::Builtin,
        source(),
        handle,
        op_prefix,
        op,
        doubled_self,
        vocabulary,
        post_motion_char,
    );
}

/// CM.2: [`register_operator_bindings`] with the layer chosen by the caller.
///
/// Extracted rather than adding a parameter to the function above, because
/// fifteen native call sites all want `Builtin` and churning them to say so
/// would be noise. The one caller that wants something else is the plugin
/// path: a plugin operator's chords belong to its minor mode, not to the
/// universal grammar. Bound at `Builtin` a plugin's `gc` would outlive
/// `:set <id>.enabled=false`, pointing at a handler that is gone.
// Eight independent inputs: where the bindings land and who owns them, the
// operator and its chords, and the vocabulary they compose with. The
// vocabulary is already one struct; grouping the rest would only rename the
// count.
#[allow(clippy::too_many_arguments)]
pub fn register_operator_bindings_in(
    layer: KeymapLayer,
    // CM.4: where these bindings came from. Stamped onto every chord the
    // composition creates, so `:describe-key gc` names the PLUGIN rather than
    // this file. A binding made on a plugin's behalf and attributed to host
    // code is a provenance lie, and provenance is a feature here — it is the
    // whole of what `:describe-key` answers.
    binding_source: lattice_grammar::SourceLocation,
    handle: &KeymapHandle,
    op_prefix: &[ChordPattern],
    op: lattice_grammar::registry::OperatorId,
    doubled_self: Option<ChordPattern>,
    vocabulary: OperatorVocabulary<'_>,
    post_motion_char: bool,
) {
    let OperatorVocabulary {
        builtins,
        syntax_textobjects,
        syntax_motions,
    } = vocabulary;
    let mode = BindingMode::Normal;

    // ---- Motion targets. Each operator's `[op_prefix..., motion_chord]`
    // ---- resolves to `Invoke(op, Target::Motion(motion))`. Sourced
    // ---- from the shared `motion_rows` table so a new motion works
    // ---- as `d<motion>` / `y<motion>` / ... automatically. (This is
    // ---- also where `dG` / `cG` / `yG` come from now -- `G` was
    // ---- previously absent from the operator-pending list.)
    //
    // ---- When `post_motion_char` is true (e.g. surround's `ys{motion}{char}`),
    // ---- appends `ChordPattern::CharLiteral` so the wrapping char is
    // ---- captured as `Args::Char` by the wildcard resolution.
    // ---- The motion target uses `Args::Char('\0')` as a placeholder so
    // ---- `substitute_invocation_char_arg` routes the captured char to
    // ---- the operator's args (not the motion's).
    for (chord, motion) in motion_rows(builtins) {
        let mut path: Vec<ChordPattern> = op_prefix.to_vec();
        path.push(chord);
        let motion_args = if post_motion_char {
            path.push(ChordPattern::CharLiteral(CharArg::Text));
            Args::Char('\0')
        } else {
            Args::None
        };
        handle.bind(
            layer,
            mode,
            &path,
            CommandInvocation::of(op.0).with_target(Target::Motion(motion, motion_args)),
            binding_source.clone(),
        );
    }

    // ---- TSM.4: the sixteen tree-sitter structural motion targets --
    // ---- `[op_prefix..., ']', 'f']` etc. resolve to `Invoke(op,
    // ---- Target::Motion(motion))`, exactly as the builtin motions
    // ---- above. Sourced from the shared `syntax_motion_rows` table so
    // ---- `d]f` / `y]c` / `>]l` / ... all work automatically.
    for (seq, motion) in syntax_motion_rows(syntax_motions) {
        let mut path: Vec<ChordPattern> = op_prefix.to_vec();
        path.extend(seq);
        let motion_args = if post_motion_char {
            path.push(ChordPattern::CharLiteral(CharArg::Text));
            Args::Char('\0')
        } else {
            Args::None
        };
        handle.bind(
            layer,
            mode,
            &path,
            CommandInvocation::of(op.0).with_target(Target::Motion(motion, motion_args)),
            binding_source.clone(),
        );
    }

    // ---- Doubled-operator -> `Range::CurrentLine`. `dd`, `cc`,
    // ---- `yy`, `>>`, `<<`, `gUU`, `guu`, `g~~`.
    //
    // ---- SU.3e: honours `post_motion_char` like every other path in
    // ---- this function. It did not, and that is what made `yss{char}`
    // ---- unreachable: this block bound `[y, s, s]` at three chords, the
    // ---- trie returns a node's own binding before descending into its
    // ---- children, so surround-mode's four-chord `[y, s, s, CharLiteral]`
    // ---- could never be walked to. `yss"` fired surround-add with no
    // ---- wrapper character and the quote landed as the start of a fresh
    // ---- chord. Design fragment §3.3 spells out that step 3 must resolve
    // ---- `Partial`.
    //
    // ---- No `Args::Char('\0')` placeholder here, unlike the motion and
    // ---- text-object paths above: those need it so
    // ---- `substitute_invocation_char_arg` routes the captured char to the
    // ---- OPERATOR rather than to the motion it is targeting. A doubled
    // ---- operator has no target, so the capture lands on the
    // ---- invocation's own args with no disambiguation needed.
    if let Some(doubled_self) = doubled_self {
        let mut path: Vec<ChordPattern> = op_prefix.to_vec();
        path.push(doubled_self);
        if post_motion_char {
            path.push(ChordPattern::CharLiteral(CharArg::Text));
        }
        handle.bind(
            layer,
            mode,
            &path,
            CommandInvocation::of(op.0).with_range(lattice_grammar::Range::CurrentLine),
            binding_source.clone(),
        );
    }

    // ---- Text-object resolutions. Slice 8.i.4.c: the depth-2
    // ---- `[op, i]` / `[op, a]` standalone arms are gone -- the
    // ---- trie's natural `Partial` result for those paths
    // ---- (because `[op, i, X]` / `[op, a, X]` are bound) drives
    // ---- `App::partial_chord` via `AbsorbPartialChord`. The
    // ---- depth-3 resolutions stay; they fire when partial_chord
    // ---- has accumulated `[op, i / a]` and the user types the
    // ---- text-object char.
    for around in [false, true] {
        let around_chord: ChordPattern = if around { lit_char('a') } else { lit_char('i') };
        let mut pending_path: Vec<ChordPattern> = op_prefix.to_vec();
        pending_path.push(around_chord.clone());
        register_text_object_resolutions(
            layer,
            handle,
            &pending_path,
            op,
            around,
            builtins,
            syntax_textobjects,
            post_motion_char,
            &binding_source,
        );
    }

    // ---- Slice 8.g.v: find-char chained -- the depth-2
    // ---- `[op, f/F/t/T]` arms the pending state, and the
    // ---- depth-3 `[op, f/F/t/T, CharLiteral]` wildcard
    // ---- resolves to a typed `Invoke(op,
    // ---- Target::Motion(find_char_*, Args::Char(captured)))`.
    register_find_char_paths(
        layer,
        handle,
        op_prefix,
        Some(op),
        builtins,
        &binding_source,
    );
    register_mark_paths(
        layer,
        handle,
        op_prefix,
        Some(op),
        builtins,
        &binding_source,
    );

    // ---- Visual mode: an operator acts on the active selection BY
    // ---- DESIGN. Pressing the operator's trigger chord in Visual
    // ---- dispatches `op.with_range(Range::Selection)` (the same proven
    // ---- path `d`/`c`/`y` already use; the dispatcher's `Selection`
    // ---- walker resolves it against the live visual region and exits
    // ---- Visual). This is intrinsic to *being* an operator, not a
    // ---- per-operator Visual binding -- so EVERY operator registered
    // ---- through this helper gets selection-operability uniformly:
    // ---- builtin `d`/`c`/`y`/`>`/`<`, case `gU`/`gu`/`g~`, AND
    // ---- contributed operators (narrow's `zn`). The old hand-rolled
    // ---- Visual operator list in `keymap_visual` is gone; only the two
    // ---- genuine Visual-only aliases (`x`->delete, `s`->change) remain
    // ---- there, because in Normal `x`/`s` mean different commands and
    // ---- so are not this operator's trigger chord.
    handle.bind(
        layer,
        BindingMode::Visual,
        op_prefix,
        CommandInvocation::of(op.0).with_range(lattice_grammar::Range::Selection),
        binding_source.clone(),
    );
}

/// Register the four find-char chord paths under `prefix`. When
/// `operator` is `None`, registers the standalone `f` / `F` /
/// `t` / `T` (Normal-mode cursor motion). When `Some(op)`, the
/// paths sit under the operator's prefix (e.g. `[d, f, X]`) and
/// the resolved invocation is `Invoke(op,
/// Target::Motion(find_char_*, Args::Char(captured)))`.
///
/// The depth-1 entry (just `[prefix..., f]`) arms
/// `Pending::AfterFindChar` so the App's existing
/// two-keystroke flow can stay; the depth-2 entry is the
/// `CharLiteral` wildcard that captures the char and triggers
/// the substituter in `substitute_normal_capture`.
fn register_find_char_paths(
    // CM.2: the layer every binding this creates lands in — the CALLER's,
    // never assumed. Hardcoding `Builtin` here put a plugin operator's
    // `gcap` / `gcF{char}` / `gc'{char}` in the universal layer while its
    // `gcw` sat in the plugin's mode: they fired in every buffer, outlived
    // `:set <id>.enabled=false`, and `:describe-key gc` showed the operator
    // registered twice.
    layer: KeymapLayer,
    handle: &KeymapHandle,
    prefix: &[ChordPattern],
    operator: Option<lattice_grammar::registry::OperatorId>,
    builtins: &Builtins,
    // CM.5: the stamp for every binding this creates. An operator's
    // CONTINUATIONS are bindings too — `gcF{char}`, `gcT{char}`,
    // `gc'{char}` — and stamping them from this file made a plugin's
    // chord look half host-owned: `gc` named the plugin while `gcF` named
    // keymap_normal.rs.
    binding_source: &lattice_grammar::SourceLocation,
) {
    let mode = BindingMode::Normal;

    let table: &[(ChordPattern, FindKind, lattice_grammar::registry::MotionId)] = &[
        (lit_char('f'), FindKind::Forward, builtins.find_char_forward),
        (
            lit_char('F'),
            FindKind::Backward,
            builtins.find_char_backward,
        ),
        (
            lit_char('t'),
            FindKind::TillForward,
            builtins.till_char_forward,
        ),
        (
            lit_char('T'),
            FindKind::TillBackward,
            builtins.till_char_backward,
        ),
    ];

    for (chord, _kind, motion_id) in table {
        // Slice 8.i.4.c: the depth-1 (or depth-2 under operator)
        // standalone `[..., f / F / t / T]` arms are gone -- the
        // trie's natural `Partial` result for those paths drives
        // `App::partial_chord` via `AbsorbPartialChord`. Only
        // the depth-2 (or depth-3) `CharLiteral` wildcard
        // resolution stays; it fires when partial_chord has
        // accumulated `[..., f / F / t / T]` and the user types
        // the target char.
        let mut wild_path: Vec<ChordPattern> = prefix.to_vec();
        wild_path.push(chord.clone());
        wild_path.push(ChordPattern::CharLiteral(CharArg::Text));
        let invocation = match operator {
            None => CommandInvocation::of(motion_id.0),
            Some(op) => {
                CommandInvocation::of(op.0).with_target(Target::Motion(*motion_id, Args::None))
            }
        };
        handle.bind(layer, mode, &wild_path, invocation, binding_source.clone());
    }
}

/// VM.3e: `'{mark}` / `` `{mark} `` as motions, bare and under an operator
/// (`d'a`, `` y`a ``). The same `{char}` wildcard shape as
/// [`register_find_char_paths`]: `substitute_invocation_char_arg` puts the
/// mark name in the motion's args. Visual gets both from the keymap's motion
/// mirror, which carries wildcard paths exactly. They were actions, so none of
/// `d'a`, `` c`a `` or `v'a` was bound, though vim composes all of them.
fn register_mark_paths(
    // CM.2: the layer every binding this creates lands in — the CALLER's,
    // never assumed. Hardcoding `Builtin` here put a plugin operator's
    // `gcap` / `gcF{char}` / `gc'{char}` in the universal layer while its
    // `gcw` sat in the plugin's mode: they fired in every buffer, outlived
    // `:set <id>.enabled=false`, and `:describe-key gc` showed the operator
    // registered twice.
    layer: KeymapLayer,
    handle: &KeymapHandle,
    prefix: &[ChordPattern],
    operator: Option<lattice_grammar::registry::OperatorId>,
    builtins: &Builtins,
    // CM.5: the stamp for every binding this creates. An operator's
    // CONTINUATIONS are bindings too — `gcF{char}`, `gcT{char}`,
    // `gc'{char}` — and stamping them from this file made a plugin's
    // chord look half host-owned: `gc` named the plugin while `gcF` named
    // keymap_normal.rs.
    binding_source: &lattice_grammar::SourceLocation,
) {
    for (key, motion_id) in [('\'', builtins.mark_line), ('`', builtins.mark_exact)] {
        let mut path: Vec<ChordPattern> = prefix.to_vec();
        path.push(lit_char(key));
        path.push(ChordPattern::CharLiteral(CharArg::Name));
        let invocation = match operator {
            None => CommandInvocation::of(motion_id.0),
            Some(op) => {
                CommandInvocation::of(op.0).with_target(Target::Motion(motion_id, Args::None))
            }
        };
        handle.bind(
            layer,
            BindingMode::Normal,
            &path,
            invocation,
            binding_source.clone(),
        );
    }
}

/// The chord -> motion table the Normal binder walks.
///
/// **This is not the motion catalog, and a motion does not have to be here.**
/// It used to claim otherwise — "single source of truth shared by all three
/// motion surfaces" — and VM.1 found that false: `gg`, `f` / `F` / `t` / `T`,
/// `<C-d>` / `<C-u>` and `<PageUp>` / `<PageDown>` all reach Normal by other
/// routes in this file, so a Visual surface built by re-walking this table was
/// missing every one of them, and had no route to a plugin's motions at all.
///
/// What is actually single-source is the DERIVATION, from the command's kind.
/// The keymap mirrors every `CommandKind::Motion` binding, however it got there
/// (builtin or contributed), into Visual, and into Select when its first chord
/// can't be typed (VM.4). [`expand_grammar_rows`] adds its operator-pending
/// peers. Adding a row here is one convenient way to bind a motion in Normal;
/// it is not what makes the motion work everywhere else.
///
/// Argument motions (`f` / `F` / `t` / `T` find-char) are NOT here —
/// they ride a separate wildcard-capture path
/// ([`register_find_char_paths`]). This table is the simple, no-arg
/// motions only.
///
/// Operator targets follow the motion: a linewise motion (`j` / `k` / `gg` /
/// `G`) gives whole lines (`dj` deletes two lines, `yj` yanks them linewise),
/// and an exclusive motion obeys `:h exclusive-linewise` (VM.3L). Sharing this
/// table is what gives `dG` / `cG` / `yG` their operator rows.
pub(crate) fn motion_rows(
    builtins: &Builtins,
) -> Vec<(ChordPattern, lattice_grammar::registry::MotionId)> {
    vec![
        (lit_char('h'), builtins.char_left),
        (lit_special(SpecialKey::Left), builtins.char_left),
        (lit_char('j'), builtins.line_down),
        (lit_special(SpecialKey::Down), builtins.line_down),
        (lit_char('k'), builtins.line_up),
        (lit_special(SpecialKey::Up), builtins.line_up),
        (lit_char('l'), builtins.char_right),
        (lit_special(SpecialKey::Right), builtins.char_right),
        (lit_char('0'), builtins.line_start),
        (lit_special(SpecialKey::Home), builtins.line_start),
        (lit_char('$'), builtins.line_end),
        (lit_special(SpecialKey::End), builtins.line_end),
        (lit_char('^'), builtins.first_non_blank),
        (lit_char('w'), builtins.word_forward),
        (lit_char('b'), builtins.word_backward),
        (lit_char('e'), builtins.word_end),
        (lit_char('W'), builtins.big_word_forward),
        (lit_char('B'), builtins.big_word_backward),
        (lit_char('E'), builtins.big_word_end),
        (lit_char('}'), builtins.paragraph_forward),
        (lit_char('{'), builtins.paragraph_backward),
        (lit_char(')'), builtins.sentence_forward),
        (lit_char('('), builtins.sentence_backward),
        (lit_char('G'), builtins.goto_last_line),
    ]
}

/// The sixteen tree-sitter structural motions as full 2-key sequences
/// (TSM.4). Walked by the Normal binder ([`register_normal_bindings`]) and by
/// the operator-pending resolver ([`register_operator_bindings`]); Visual gets
/// them from the keymap's motion mirror like every other motion (Select
/// doesn't, since `]` is typed text there), so this table no longer has a third
/// and fourth consumer to drift against. Same
/// caveat as [`motion_rows`]: convenient, not canonical.
///
/// Keyed on a full chord sequence instead of a single chord — each entry is
/// `]x` / `[x`, a two-key sequence, not one key with aliases.
pub(crate) fn syntax_motion_rows(
    m: &SyntaxMotionIds,
) -> Vec<(Vec<ChordPattern>, lattice_grammar::registry::MotionId)> {
    vec![
        (vec![lit_char(']'), lit_char('f')], m.next_function_start),
        (vec![lit_char('['), lit_char('f')], m.prev_function_start),
        (vec![lit_char(']'), lit_char('F')], m.next_function_end),
        (vec![lit_char('['), lit_char('F')], m.prev_function_end),
        (vec![lit_char(']'), lit_char('c')], m.next_class_start),
        (vec![lit_char('['), lit_char('c')], m.prev_class_start),
        (vec![lit_char(']'), lit_char('C')], m.next_class_end),
        (vec![lit_char('['), lit_char('C')], m.prev_class_end),
        (vec![lit_char(']'), lit_char('a')], m.next_parameter_start),
        (vec![lit_char('['), lit_char('a')], m.prev_parameter_start),
        (vec![lit_char(']'), lit_char('A')], m.next_parameter_end),
        (vec![lit_char('['), lit_char('A')], m.prev_parameter_end),
        (vec![lit_char(']'), lit_char('l')], m.next_loop_start),
        (vec![lit_char('['), lit_char('l')], m.prev_loop_start),
        (vec![lit_char(']'), lit_char('L')], m.next_loop_end),
        (vec![lit_char('['), lit_char('L')], m.prev_loop_end),
    ]
}

/// The canonical chord -> (inner, around) text-object table.
///
/// Single source of truth shared by the Normal-mode operator-pending
/// resolver ([`register_text_object_resolutions`]) and the Visual-mode
/// binder ([`crate::keymap_visual::register_visual_bindings`]) so the
/// two surfaces NEVER drift: a new object or alias added here is
/// picked up by `daf` / `yiw` AND `vaf` / `viw` alike, with zero
/// per-object code on either side.
///
/// Builtin objects (`w` / `W` / `p` / `s` / `t` / quotes / brackets /
/// `C`) and the tree-sitter structural objects (`f` / `c` / `a` / `l`,
/// N.1.4c) live in one list. The chord chars never collide: find-char
/// (`df<c>`) rides a different post-operator path, so `daf` =
/// d -> a(around) -> f(function) never clashes with `dfc`. Ownership
/// of the structural ids stays with lattice-syntax (it minted them);
/// the host only wires chord -> id, exactly as for the builtin objects.
///
/// Each row is `(chord aliases, inner id, around id)`.
pub(crate) fn text_object_rows(
    builtins: &Builtins,
    syntax_textobjects: &SyntaxTextObjectIds,
) -> Vec<(
    Vec<ChordPattern>,
    lattice_grammar::registry::TextObjectId,
    lattice_grammar::registry::TextObjectId,
)> {
    vec![
        (
            vec![lit_char('w')],
            builtins.inner_word,
            builtins.around_word,
        ),
        (
            vec![lit_char('W')],
            builtins.inner_big_word,
            builtins.around_big_word,
        ),
        (
            vec![lit_char('p')],
            builtins.inner_paragraph,
            builtins.around_paragraph,
        ),
        (
            vec![lit_char('s')],
            builtins.inner_sentence,
            builtins.around_sentence,
        ),
        (vec![lit_char('t')], builtins.inner_tag, builtins.around_tag),
        (
            vec![lit_char('"')],
            builtins.inner_quote_double,
            builtins.around_quote_double,
        ),
        (
            vec![lit_char('\'')],
            builtins.inner_quote_single,
            builtins.around_quote_single,
        ),
        (
            vec![lit_char('`')],
            builtins.inner_quote_backtick,
            builtins.around_quote_backtick,
        ),
        // Paren aliases: `(`, `)`, `b`.
        (
            vec![lit_char('('), lit_char(')'), lit_char('b')],
            builtins.inner_paren,
            builtins.around_paren,
        ),
        // Bracket aliases: `[`, `]`.
        (
            vec![lit_char('['), lit_char(']')],
            builtins.inner_bracket,
            builtins.around_bracket,
        ),
        // Brace aliases: `{`, `}`, `B`.
        (
            vec![lit_char('{'), lit_char('}'), lit_char('B')],
            builtins.inner_brace,
            builtins.around_brace,
        ),
        // Angle aliases: `<`, `>`.
        (
            vec![lit_char('<'), lit_char('>')],
            builtins.inner_angle,
            builtins.around_angle,
        ),
        // N.1.6: comment object -- capital `C` (lowercase `c` is class,
        // N.1.4). `aC` = the comment block incl. markers; `iC` = its text.
        (
            vec![lit_char('C')],
            builtins.inner_comment,
            builtins.around_comment,
        ),
        // N.1.4c: tree-sitter structural objects.
        (
            vec![lit_char('f')],
            syntax_textobjects.inner_function,
            syntax_textobjects.around_function,
        ),
        (
            vec![lit_char('c')],
            syntax_textobjects.inner_class,
            syntax_textobjects.around_class,
        ),
        (
            vec![lit_char('a')],
            syntax_textobjects.inner_parameter,
            syntax_textobjects.around_parameter,
        ),
        (
            vec![lit_char('l')],
            syntax_textobjects.inner_loop,
            syntax_textobjects.around_loop,
        ),
    ]
}

/// Register every text-object resolution path under
/// `pending_prefix` (which already ends in `i` or `a`). For each
/// text-object chord (with all its aliases), bind to the
/// corresponding inner / around `TextObjectId`. Rows come from the
/// shared [`text_object_rows`] table -- the same table the Visual-mode
/// binder consumes, so operator-pending and Visual never drift.
#[allow(clippy::too_many_arguments)]
fn register_text_object_resolutions(
    // CM.2: the layer every binding this creates lands in — the CALLER's,
    // never assumed. Hardcoding `Builtin` here put a plugin operator's
    // `gcap` / `gcF{char}` / `gc'{char}` in the universal layer while its
    // `gcw` sat in the plugin's mode: they fired in every buffer, outlived
    // `:set <id>.enabled=false`, and `:describe-key gc` showed the operator
    // registered twice.
    layer: KeymapLayer,
    handle: &KeymapHandle,
    pending_prefix: &[ChordPattern],
    op: lattice_grammar::registry::OperatorId,
    around: bool,
    builtins: &Builtins,
    syntax_textobjects: &SyntaxTextObjectIds,
    post_motion_char: bool,
    // CM.5: the stamp for every binding this creates. An operator's
    // CONTINUATIONS are bindings too — `gcF{char}`, `gcT{char}`,
    // `gc'{char}` — and stamping them from this file made a plugin's
    // chord look half host-owned: `gc` named the plugin while `gcF` named
    // keymap_normal.rs.
    binding_source: &lattice_grammar::SourceLocation,
) {
    let mode = BindingMode::Normal;

    for (chord_aliases, inner_id, around_id) in text_object_rows(builtins, syntax_textobjects) {
        let tobj = if around { around_id } else { inner_id };
        for chord in &chord_aliases {
            let mut path: Vec<ChordPattern> = pending_prefix.to_vec();
            path.push(chord.clone());
            if post_motion_char {
                path.push(ChordPattern::CharLiteral(CharArg::Text));
            }
            handle.bind(
                layer,
                mode,
                &path,
                CommandInvocation::of(op.0).with_target(Target::TextObject(tobj, Args::None)),
                binding_source.clone(),
            );
        }
    }
}

/// Look up a single-key event in the Normal-mode catalog.
/// Returns `Some(action)` when the chord is bound; `None` to
/// signal the caller (`input::translate_normal`) to fall back to
/// its legacy match arm for the not-yet-migrated bindings.
///
/// `event` should arrive *after* the legacy CTRL guard, the
/// numeric prefix accumulator, and the recording-macro `q`
/// special-case in `translate_normal` -- this helper is the
/// last stop before the legacy match. CTRL-bearing chords are
/// passed through untouched (the trie has no CTRL bindings
/// yet -- they migrate in 8.g.vi).
///
/// Slice 8.g.ii: `g` and `z` are partial trie nodes (children
/// only, no terminal binding). `LookupResult::Partial` on those
/// chords surfaces here as `Some(Action::SetPending(AfterG /
/// AfterZ))` so the dispatcher arms the second-key resolver.
/// Other partial paths still return `None` (no caller produces
/// them today; future sub-slices can extend this match arm).
pub fn lookup_normal(
    handle: &KeymapHandle,
    chord: &KeyChord,
    active_minor_modes: &[lattice_mode::ModeId],
) -> Option<Action> {
    let found = lookup_normal_chord(handle, BindingMode::Normal, &[], *chord, active_minor_modes);
    let resolved = found.resolved;
    match found.result {
        LookupResult::Bound { command, captured } => Some(bound_or_fall_through(
            handle,
            &[],
            *chord,
            active_minor_modes,
            &command,
            &captured,
        )),
        LookupResult::Partial => {
            // Slice 8.i.4.a: every `Partial` result absorbs into
            // `App::partial_chord` via `AbsorbPartialChord`. The
            // App's next keystroke runs through
            // `dispatch_normal` with this stack as prefix, hitting
            // the trie's resolved binding for the full path.
            // Replaces the prior `g`/`z` -> `SetPending(After*)`
            // synthesis. The 9 simple prefix-only Pending variants
            // (`AfterG`, `AfterZ`, `AfterCtrlW`, `AfterSetMark`,
            // `AfterJumpMarkLine`, `AfterJumpMarkExact`,
            // `AfterRegister`, `AfterMacroStart`,
            // `AfterMacroPlay`) all funnel through here now.
            // Parameterised pendings (`AfterOperator(_)`,
            // `AfterTextObject{_}`, `AfterFindChar{_}`) keep their
            // own `SetPending` flow until 8.i.4.b.
            Some(Action::AbsorbPartialChord(resolved))
        }
        LookupResult::Unbound => None,
    }
}

/// A Normal-mode binding's action, and when it is `fall_through`, the
/// binding below it after: the same chord re-resolved with the binding's
/// own minor mode peeled out of the active set, so a mode can add to a
/// native chord (`claude-code-mode`'s `<C-g>` interrupts the agent, then
/// cancels as everywhere) instead of replacing it. Bounded: each hop peels
/// a layer, so it ends at `Builtin`. The same rule as Insert's, in
/// `keymap_insert`.
fn bound_or_fall_through(
    handle: &KeymapHandle,
    prefix: &[KeyChord],
    chord: KeyChord,
    active_minor_modes: &[lattice_mode::ModeId],
    command: &Arc<BoundCommand>,
    captured: &[char],
) -> Action {
    let action = action_from_bound_with_capture(command, captured);
    if !command.fall_through {
        return action;
    }
    // Only a minor mode's binding has a layer to peel; anything else
    // declaring it has nothing below to continue to.
    let KeymapLayer::MinorMode(own) = command.layer else {
        return action;
    };
    let peeled: Vec<lattice_mode::ModeId> = active_minor_modes
        .iter()
        .copied()
        .filter(|m| *m != own)
        .collect();
    let below =
        match lookup_normal_chord(handle, BindingMode::Normal, prefix, chord, &peeled).result {
            LookupResult::Bound { command, captured } => {
                bound_or_fall_through(handle, prefix, chord, &peeled, &command, &captured)
            }
            // A prefix below is not continued into: the mode's action ran,
            // and the next key starts afresh.
            LookupResult::Partial | LookupResult::Unbound => Action::None,
        };
    crate::keymap_insert::chain_actions(action, below)
}

/// The MODE layer whose binding won for `prefix + chord` under `layers`, or
/// `None` when the winner came from the always-on Builtin / User layers (or
/// nothing is bound at all).
///
/// This is what makes AP.0.2's fall-through able to peel ONE layer at a time.
/// A declining action has to be re-resolved without *its own* layer, and the
/// dispatcher cannot know which layer that was — a chord may be bound in the
/// major and in two minors, and the fold in `lookup_with_context` decides the
/// winner. Asking the trie which layer produced the binding is cheaper and
/// more honest than guessing at the list's tail.
///
/// Pure lookup against an in-memory trie: no allocation beyond the path, and
/// only reached on the decline path, which is off the happy keystroke route.
pub fn binding_layer_mode(
    handle: &KeymapHandle,
    mode: BindingMode,
    prefix: &[KeyChord],
    chord: &KeyChord,
    layers: &[lattice_mode::ModeId],
) -> Option<lattice_mode::ModeId> {
    match lookup_normal_chord(handle, mode, prefix, *chord, layers).result {
        LookupResult::Bound { command, .. } => match command.layer {
            KeymapLayer::MajorMode(id) | KeymapLayer::MinorMode(id) => Some(id),
            // Builtin / User / anything else is always-on: there is no layer
            // left to peel, so the walk ends here.
            _ => None,
        },
        _ => None,
    }
}

/// Resolve the next key of a multi-chord Normal-mode sequence
/// via the registry. The caller supplies the prefix chord
/// sequence already absorbed; this helper appends the
/// normalised current chord and looks the resulting path up in
/// the trie. `Bound` -> the bound action; everything else
/// (`Partial` / `Unbound`) -> `Action::None`
/// to drop the pending state, matching every legacy
/// `resolve_after_*`'s catchall.
///
/// Used by:
/// - `Pending::AfterG` / `Pending::AfterZ` (slice 8.g.ii) --
///   prefix `[g]` / `[z]`.
/// - `Pending::AfterOperator(op)` (slice 8.g.iii) -- prefix
///   `[d]` / `[c]` / `[y]` / `[>]` / `[<]` for the single-chord
///   operators, or `[g, U]` / `[g, u]` / `[g, ~]` for the case
///   operators (mapped via `operator_prefix`).
/// - `Pending::AfterTextObject { op, around }` (slice 8.g.iii) --
///   prefix `[op_prefix..., 'i' or 'a']`.
pub fn lookup_normal_with_prefix(
    handle: &KeymapHandle,
    prefix: &[KeyChord],
    chord: &KeyChord,
    active_minor_modes: &[lattice_mode::ModeId],
) -> Action {
    let found = lookup_normal_chord(
        handle,
        BindingMode::Normal,
        prefix,
        *chord,
        active_minor_modes,
    );
    let resolved = found.resolved;
    match found.result {
        LookupResult::Bound { command, captured } => bound_or_fall_through(
            handle,
            prefix,
            *chord,
            active_minor_modes,
            &command,
            &captured,
        ),
        LookupResult::Partial => {
            // Slice 8.i.4.c: nested partial chord. Same shape
            // as `lookup_normal`'s `Partial` arm -- absorb the
            // current chord into `App::partial_chord` so the
            // next keystroke routes through this helper again
            // with the extended prefix. Required for chains
            // like `di` (d already in partial_chord, `i` is
            // partial because `[d, i, w]` etc. are bound) and
            // `df` (find-char prefix).
            Action::AbsorbPartialChord(resolved)
        }
        LookupResult::Unbound => Action::None,
    }
}

/// Slice 8.g.iv: attach the input-side count accumulator to a
/// resolved `Action::Invoke`. Pure function; non-`Invoke`
/// actions pass through unchanged.
///
/// Vim semantics: `<op-count><op><motion-count><motion>` yields
/// a final count of `op_count * motion_count`. Either alone
/// replaces the default count of `1`. The motion side falls
/// back to `inv.count` (any default the binding registered with
/// at boot, e.g. `<PageDown>`'s `Count(10)`) when the user
/// hasn't typed a digit prefix.
///
/// Architecture doc §7.1: "Once a non-digit chord arrives,
/// lookup runs with the accumulated count attached to the
/// resulting `CommandInvocation`'s count field. Dispatch
/// unchanged; `execute(invocation_with_count)` works today."
/// Before this slice the multiplication lived in App's
/// dispatcher (`run_document_invocation` /
/// `run_read_only_motion`); now it rides with the action out
/// of `translate_normal`. App still resets `pending_count` /
/// `op_count` at end-of-dispatch.
pub fn attach_count(action: Action, pending_count: u32, op_count: u32) -> Action {
    let Action::Invoke(mut inv) = action else {
        return action;
    };
    let motion_count = if pending_count > 0 {
        pending_count
    } else {
        inv.count.map(|c| c.0).unwrap_or(1)
    };
    let final_count = if op_count > 0 {
        op_count.saturating_mul(motion_count)
    } else {
        motion_count
    };
    if final_count > 1 {
        inv = inv.with_count(lattice_grammar::command::Count(final_count));
    }
    Action::Invoke(inv)
}

/// Map an operator id to its primary chord prefix in the
/// Normal-mode trie. Used by the `Pending::AfterOperator` and
/// `Pending::AfterTextObject` resolvers to compute the lookup
/// path.
///
/// Returns an empty `Vec` for unknown operators -- the caller
/// surfaces that as `SetPending(None)`. Slice 8.g.iii covers
/// every operator the existing keymap exposes; plugin-defined
/// operators (slice 8.h) will register their own prefix at
/// binding time.
pub fn operator_prefix(
    op: lattice_grammar::registry::OperatorId,
    builtins: &Builtins,
) -> Vec<KeyChord> {
    if op == builtins.delete {
        vec![KeyChord::char('d')]
    } else if op == builtins.change {
        vec![KeyChord::char('c')]
    } else if op == builtins.yank {
        vec![KeyChord::char('y')]
    } else if op == builtins.indent_right {
        vec![KeyChord::char('>')]
    } else if op == builtins.indent_left {
        vec![KeyChord::char('<')]
    } else if op == builtins.reindent {
        vec![KeyChord::char('=')]
    } else if op == builtins.upper {
        vec![KeyChord::char('g'), KeyChord::char('U')]
    } else if op == builtins.lower {
        vec![KeyChord::char('g'), KeyChord::char('u')]
    } else if op == builtins.toggle_case {
        vec![KeyChord::char('g'), KeyChord::char('~')]
    } else if op == builtins.search {
        vec![KeyChord::char('g'), KeyChord::char('/')]
    } else if op == builtins.create_fold {
        vec![KeyChord::char('z'), KeyChord::char('f')]
    } else {
        Vec::new()
    }
}

/// OM.4b: the operators a plugin-contributed motion or text object composes
/// with. `search` (`g/`) is absent deliberately — it is an operator in the
/// registry but its Normal-mode surface is the search prompt, not a
/// composable prefix.
fn composable_operators(builtins: &Builtins) -> [lattice_grammar::registry::OperatorId; 10] {
    [
        builtins.delete,
        builtins.change,
        builtins.yank,
        builtins.indent_right,
        builtins.indent_left,
        builtins.reindent,
        builtins.upper,
        builtins.lower,
        builtins.toggle_case,
        // VM.3h: a plugin motion folds too (`zf]]`).
        builtins.create_fold,
    ]
}

/// Derive the rows a grammar binding implies but nobody wrote: a motion's
/// Visual / Select / operator-pending peers, and a text object's.
///
/// ## Why this exists
///
/// A motion is an `nvo` command — vim's word for "lives in Normal, Visual and
/// operator-pending", and the shape paramount-goal #3 asks for when it says the
/// grammar IS the public command API. Lattice used to get that by HAND-LISTING
/// the same motions in four places: [`motion_rows`] consumed by
/// [`register_normal_bindings`], [`register_operator_bindings`],
/// `keymap_visual`, and `keymap_select`.
///
/// Four copies of a list drift, and they did, silently. `gg`, `f` / `F` / `t` /
/// `T`, `<C-d>` / `<C-u>` and `<PageUp>` / `<PageDown>` were all registered
/// straight into the Normal binder without ever reaching that table, so `vgg`,
/// `vf)`, `v<C-d>` and `dgg` were dead — not because Visual could not extend a
/// selection (it extends it from `Editor::cursor` at the end of every dispatch,
/// so ANY reachable cursor-mover works), but because the chord resolved to
/// nothing there. A plugin motion had it worse: `bind_mode_keymap` binds one
/// declared `binding-mode` and stops, so org's `[[` moved the cursor in Normal
/// and did nothing in Visual.
///
/// So the mode-set stops being a list and becomes a DERIVATION: whatever the
/// command *is* decides where it is live, uniformly for builtin, host-mode and
/// plugin bindings. Two mechanisms carry it (keymap-architecture.md §15): the
/// keymap mirrors a motion's Visual and Select rows at every write (VM.4), and
/// this pass adds the rows that need the operator vocabulary.
///
/// ## Why the operator half is here and not at bind time
///
/// Operator rows need `Builtins`, the host-resolved operator ids, which live
/// downstream of `lattice-plugin-host`, so `lattice-keymap` can't produce them.
/// The host runs the pass instead, once per layer, after that layer's bindings
/// exist. That framing is also the honest one: the host applies its UNIVERSAL
/// operator vocabulary to a contribution, exactly as it does for builtins,
/// while the contributor still declares only chord + command.
/// `register_operator_bindings` is `pub` for the same shape of reason (N.1.3,
/// the provider-contributed `zn` operator).
///
/// A motion's Visual and Select rows used to be written here too. They need
/// only the command's kind, which the keymap can ask, and a pass that runs at
/// two moments missed every write outside them: a re-pushed mode layer,
/// `init.rs`, plugin `register-binding`. VM.4 moved them into the keymap.
///
/// ## What it does per binding
///
/// Reads the layer's Normal trie, and for each terminal binding whose command
/// resolves in `commands` to:
///
/// * **`Motion`** — keeps the Normal binding (`]]` still moves on its own) and
///   adds `<op-prefix><chord>` for every composable operator. Its Visual and
///   Select rows come from the keymap itself (VM.4).
/// * **`TextObject`** — REPLACES the Normal binding, because a text object
///   invoked standalone in Normal means nothing, and adds a Visual row (`var`
///   extends the selection) plus `<op-prefix><chord>`. No Select row: a
///   text-object path starts with a printable, and in Select a printable
///   overtypes (select-mode.md §4).
/// * anything else — left alone. Note that a cursor-moving command registered
///   as `CommandKind::Action` is NOT a motion as far as this pass is concerned;
///   that is a statement about the command, not about the keymap.
///
/// ## Bind-if-absent
///
/// A derived row NEVER overwrites one somebody wrote deliberately. Visual's `x`
/// / `s` / `r` aliases, the find-char paths' `Args::Char` capture routing under
/// an operator, a mode's own Visual override — all of them are explicit
/// statements, and a default that clobbers them is worse than no default. The
/// pass snapshots each mode's existing paths first and only fills gaps, which
/// also makes it idempotent: re-running adds nothing, so a plugin reload cannot
/// accumulate rows and boot order stops mattering.
pub fn expand_grammar_rows(
    handle: &KeymapHandle,
    commands: &lattice_grammar::registry::CommandRegistry,
    builtins: &Builtins,
    layer: KeymapLayer,
) -> usize {
    let normal = handle.layer_bindings(layer, BindingMode::Normal);
    // Snapshot BEFORE any write: "already bound" must mean "bound by someone
    // else", not "bound by this loop two iterations ago". Compared by slot:
    // `{char}` is one binding whatever it wants the character for.
    let mut occupied: HashMap<BindingMode, HashSet<Vec<ChordPattern>>> = HashMap::new();
    for mode in [BindingMode::Normal, BindingMode::Visual] {
        occupied.insert(
            mode,
            handle
                .layer_bindings(layer, mode)
                .into_iter()
                .map(|(path, _)| slots(&path))
                .collect(),
        );
    }

    let mut added = 0usize;
    // A derived row is stamped with the source of the binding it was derived
    // FROM, never this pass's own: `dih` exists because org declared `ih`, and
    // `:describe-key dih` naming this file would hide the plugin that owns it.
    let mut bind_if_absent = |mode: BindingMode,
                              path: &[ChordPattern],
                              command: CommandInvocation,
                              from: &lattice_grammar::SourceLocation| {
        let taken = occupied.entry(mode).or_default();
        if !taken.insert(slots(path)) {
            return 0;
        }
        handle.bind(layer, mode, path, command, from.clone());
        1
    };

    for (path, bound) in normal {
        let Some(spec) = commands.lookup(bound.command.command) else {
            continue;
        };
        let target = match spec.kind {
            lattice_grammar::CommandKind::Motion => Target::Motion(
                lattice_grammar::registry::MotionId(bound.command.command),
                Args::None,
            ),
            lattice_grammar::CommandKind::TextObject => Target::TextObject(
                lattice_grammar::registry::TextObjectId(bound.command.command),
                Args::None,
            ),
            _ => continue,
        };
        let is_text_object = matches!(target, Target::TextObject(..));

        for op in composable_operators(builtins) {
            let prefix = operator_prefix(op, builtins);
            if prefix.is_empty() {
                continue;
            }
            let mut full: Vec<ChordPattern> =
                prefix.into_iter().map(ChordPattern::Literal).collect();
            full.extend(path.iter().cloned());
            added += bind_if_absent(
                BindingMode::Normal,
                &full,
                CommandInvocation::of(op.0).with_target(target.clone()),
                &bound.source,
            );
        }

        if is_text_object {
            // A text object's Visual row. A motion's Visual and Select rows
            // aren't written here any more (VM.4): the keymap mirrors them at
            // every write, because they depend only on the command's kind.
            // Text objects stay here because this pass also REMOVES their
            // Normal row, and that's host policy, not a property of the kind.
            //
            // Visual only. A text-object path starts with a printable (`iw`,
            // `ar`), so a Select row would take the key meant to overtype the
            // selection (select-mode.md §4). The row is the Normal binding's
            // `CommandInvocation` verbatim; a bare text object goes through
            // `execute_text_object` and yields a `SelectionChange`.
            added += bind_if_absent(
                BindingMode::Visual,
                &path,
                bound.command.clone(),
                &bound.source,
            );

            // Drop the Normal terminal binding `bind_mode_keymap` wrote: `ar`
            // alone in Normal is not a command a user can mean. Kind-driven,
            // not layer-driven — the builtin catalog binds no bare text object
            // in Normal, so this reaches nothing there.
            handle.unbind(layer, BindingMode::Normal, &path);
        }
    }
    added
}

fn slots(path: &[ChordPattern]) -> Vec<ChordPattern> {
    path.iter().map(ChordPattern::slot).collect()
}

/// What [`lookup_normal_chord`] matched with, and the chord that produced it.
///
/// The chord matters as much as the result: a `Partial` is absorbed into
/// `App::partial_chord`, and absorbing a form the next lookup will not
/// reproduce strands the rest of the sequence.
pub(crate) struct NormalLookup {
    pub result: LookupResult,
    pub resolved: KeyChord,
}

/// Look `prefix + chord` up RAW first, falling back to the normalized form.
///
/// OS.0c, and the exact shape OS.0b gave the Insert path — see
/// [`crate::keymap_insert::lookup_insert_chord`], whose rationale this
/// mirrors. `normalize_for_normal_lookup` strips ALT and SUPER off every
/// incoming chord, which was a true statement about the BUILTIN catalog and
/// was falsified by the `modes` WIT seam: a plugin or host mode may declare
/// `binding-mode: normal` on an ALT-bearing chord, register it correctly, and
/// then never fire, because the keypress was normalized away before the trie
/// ever saw it. Found by OS.4, whose `<M-CR>` bound cleanly in Normal and did
/// nothing; it equally blocked OS.6's and OS.7's meta-arrows.
///
/// The fallback runs only when the raw lookup found nothing AND normalizing
/// would actually change the chord, so a chord carrying neither ALT nor SUPER
/// costs exactly one lookup, as it always did.
///
/// `Partial` counts as a raw hit: an ALT/SUPER-bearing PREFIX is a deliberate
/// registration, and falling back mid-sequence would strand its continuation.
pub(crate) fn lookup_normal_chord(
    handle: &KeymapHandle,
    mode: BindingMode,
    prefix: &[KeyChord],
    chord: KeyChord,
    active_minor_modes: &[lattice_mode::ModeId],
) -> NormalLookup {
    let mut raw_path: Vec<KeyChord> = prefix.to_vec();
    raw_path.push(chord);
    let raw = handle.lookup_with_context(mode, &raw_path, active_minor_modes);
    if matches!(raw, LookupResult::Bound { .. } | LookupResult::Partial) {
        return NormalLookup {
            result: raw,
            resolved: chord,
        };
    }
    let normalized = normalize_for_normal_lookup(chord);
    if normalized == chord {
        // Nothing to fall back to -- the raw result (Unbound, since
        // Bound/Partial returned above) IS the answer.
        return NormalLookup {
            result: raw,
            resolved: chord,
        };
    }
    let mut normalized_path: Vec<KeyChord> = prefix.to_vec();
    normalized_path.push(normalized);
    NormalLookup {
        result: handle.lookup_with_context(mode, &normalized_path, active_minor_modes),
        resolved: normalized,
    }
}

fn normalize_for_normal_lookup(chord: KeyChord) -> KeyChord {
    // Strip ALT and SUPER; preserve CTRL and SHIFT. Same
    // treatment as Insert mode -- legacy `translate_normal`
    // matched on `event.code` after the CTRL guard, so
    // non-CONTROL modifiers are transparent below the guard;
    // SHIFT on bare letters is already encoded in the case
    // by `KeyChord::from_event`.
    let mut mods = KeyMods::NONE;
    if chord.mods.ctrl() {
        mods = mods | KeyMods::CTRL;
    }
    if chord.mods.shift() {
        mods = mods | KeyMods::SHIFT;
    }
    KeyChord {
        key: chord.key,
        mods,
    }
}

/// Pull the action out of a bound trie node, folding any
/// `CharLiteral` captures into the result. Slice 8.g.v: lookups
/// through wildcard children (`'a`, `"a`, `fX`, `mX`, `qX`,
/// `@X`, plus the operator-prefixed `dfX` etc.) capture the
/// matched char; this helper applies it to the placeholder
/// stashed in the bound action.
pub(crate) fn action_from_bound_with_capture(
    bound: &Arc<BoundCommand>,
    captured: &[char],
) -> Action {
    // Fold captured wildcard chars into the invocation's args.
    // Single-char capture (the common case: `fX`, `mX`, `rX`, …)
    // routes through `substitute_invocation_char_arg`. Multi-char
    // capture (e.g. surround's `cs{char1}{char2}` → two wildcards)
    // packs into `Args::List([ArgValue::Char(c), …])`.
    let mut inv = bound.command.clone();
    match captured.len() {
        0 => {}
        1 => {
            inv = substitute_invocation_char_arg(inv, captured[0]);
        }
        _ => {
            inv = inv.with_args(Args::List(
                captured.iter().map(|&c| ArgValue::Char(c)).collect(),
            ));
        }
    }
    Action::Invoke(inv)
}

fn substitute_invocation_char_arg(
    mut inv: lattice_grammar::CommandInvocation,
    c: char,
) -> lattice_grammar::CommandInvocation {
    use lattice_grammar::args::Args;
    // Operator-targeted form: `df<X>` registers as
    // `Invoke(op, Target::Motion(find_char_*, Args::None))`.
    // Substitute the target's args.
    if let Some(Target::Motion(motion_id, Args::None)) = inv.target {
        inv = inv.with_target(Target::Motion(motion_id, Args::Char(c)));
        return inv;
    }
    // Standalone form: `f<X>` registers as
    // `Invoke(find_char_*, Args::None)`. Substitute the
    // invocation's args.
    if matches!(inv.args, Args::None) {
        inv = inv.with_args(Args::Char(c));
    }
    inv
}

fn lit_char(c: char) -> ChordPattern {
    ChordPattern::Literal(KeyChord::char(c))
}

fn lit_special(s: SpecialKey) -> ChordPattern {
    ChordPattern::Literal(KeyChord::special(s))
}

fn source() -> SourceLocation {
    SourceLocation::builtin_file(file!(), line!())
}

// ── TSM.4: host wiring for the 16 tree-sitter structural motions ──
//
// Strategy (B) from the task brief: `scope_toward` (the tree walk itself)
// is already unit-tested end-to-end at the `lattice-syntax` level
// (`syntax.rs`'s `scope_toward_*` tests, TSM.2/3). No existing host test
// harness attaches a live `SyntaxSnapshot` to an `Editor` and drives full
// multi-key chords through `dispatch_blocking` (that would need a tokio
// document actor + the full `TranslateContext`, real machinery this slice
// doesn't otherwise touch) -- so these tests verify THIS slice's actual
// deliverable directly: that `]f`/`[f`/... resolve through the keymap trie
// to the right `CommandInvocation` in Normal, operator-pending, and
// Visual. This proves the wiring without needing a live tree; it does NOT
// prove `scope_toward` itself walks correctly (already covered elsewhere).
#[cfg(test)]
mod syntax_motion_tests {
    // `panic!` in a test match arm is the idiomatic failure path here (a
    // `LookupResult` that isn't `Bound` means the wiring is broken); the
    // workspace `clippy::panic = warn` restriction lint targets production
    // code, so allow it in this test module (same convention as the
    // lattice-ui-tui keymap test modules).
    #![allow(clippy::panic)]
    use super::*;
    use lattice_grammar::CommandRegistry;
    use lattice_grammar::builtins::populate as grammar_builtins_populate;
    use lattice_syntax::SyntaxMotionIds;

    use crate::keymap_trie::LookupResult;

    /// The COMPLETE keymap drift test: every command a default binding
    /// claims must exist in a registry populated the way boot populates it.
    ///
    /// `lattice-keymap` has a version of this, but it must skip `action:`
    /// names — host actions are registered by `crate::actions::populate`,
    /// and that crate sits below this one. This is the half that sees both,
    /// so it is the one that can actually catch a binding pointing at
    /// nothing.
    ///
    /// It exists because the split version did not exist: PBH added `<C-6>`
    /// and `<C-7>`, the first `action:` entries in the default keymap, and
    /// the keymap-crate test failed on them for months. A test that fails
    /// for a structural reason stops being read, and then it is not a test.
    #[test]
    fn every_default_keymap_command_is_registered() {
        let mut registry = CommandRegistry::new();
        let builtins = grammar_builtins_populate(&mut registry);
        let _ = lattice_grammar::ex_commands::populate(&mut registry);
        let _ = crate::actions::populate(&mut registry, &builtins);
        let _ = lattice_syntax::register_syntax_text_objects(&mut registry);
        let _ = lattice_syntax::register_syntax_motions(&mut registry);

        let mut missing: Vec<String> = Vec::new();
        let mut checked = 0usize;
        for entry in lattice_keymap::keymap_entry::default_keymap() {
            let Some(name) = entry.command else { continue };
            checked += 1;
            if registry.id_by_name(name).is_none() {
                missing.push(format!(
                    "`{}` ({}) claims `{name}`",
                    entry.chord,
                    entry.modes_label()
                ));
            }
        }
        assert!(
            missing.is_empty(),
            "default keymap bindings point at unregistered commands:\n  {}",
            missing.join("\n  ")
        );
        // Guard the guard: if `default_keymap` ever stopped carrying command
        // names, the loop above would pass vacuously.
        assert!(
            checked > 50,
            "expected the default keymap to carry many commands, saw {checked}"
        );
    }

    /// Build a handle with Normal (+ operator-pending, which rides under
    /// Normal) and Visual registered from a real, populated command
    /// registry -- the same path boot takes (`editor_boot.rs`).
    fn populated_handle() -> (KeymapHandle, SyntaxMotionIds) {
        let mut registry = CommandRegistry::new();
        let builtins = grammar_builtins_populate(&mut registry);
        let action_ids = crate::actions::populate(&mut registry, &builtins);
        let syntax_textobjects = lattice_syntax::register_syntax_text_objects(&mut registry);
        let syntax_motions = lattice_syntax::register_syntax_motions(&mut registry);
        let registry = std::sync::Arc::new(arc_swap::ArcSwap::from_pointee(registry));
        let h = KeymapHandle::new();
        // VM.4: as boot does, so Visual and Select get their motions from the
        // keymap's mirror at every write below.
        h.set_command_registry(registry.clone());
        crate::keymap_visual::register_visual_bindings(
            &h,
            &builtins,
            &action_ids,
            &syntax_textobjects,
        );
        register_normal_bindings(
            &h,
            &builtins,
            &action_ids,
            &syntax_textobjects,
            &syntax_motions,
        );
        // The operator-pending rows, as boot adds them.
        expand_grammar_rows(&h, &registry.load(), &builtins, KeymapLayer::Builtin);
        (h, syntax_motions)
    }

    /// **RF.2: `[g, q]` and `[g, w]` must stay INTERNAL nodes.**
    ///
    /// A node carrying a terminal binding resolves as `Bound` before the
    /// walk descends, so a depth-2 `gq` binding kills every longer chord
    /// under it — `gqq`, `gqap`, `gqi(` all become unreachable, and
    /// silently: the trie still answers `Bound` for them, because the
    /// binding is there; nothing but a real keystroke walks the prefix.
    /// That is exactly what the first cut of RF.2 did, and what
    /// `a-bound-prefix-kills-its-longer-chords` records.
    ///
    /// Asserted as a *structural* property rather than by pressing keys
    /// because the keystroke tests live a crate away, and this is the
    /// invariant they depend on.
    ///
    /// It doubles as the guard for `magit-blame-mode`'s `gq` (stop
    /// blaming). That shadow is deliberate and safe — a MajorMode layer
    /// resolves before Builtin, and a blame buffer is read-only — but it
    /// is only *clean* while Builtin leaves `[g, q]` un-terminated.
    #[test]
    fn gq_and_gw_stay_internal_nodes_so_their_longer_chords_survive() {
        let (h, _) = populated_handle();
        for prefix in ['q', 'w'] {
            let two = [KeyChord::char('g'), KeyChord::char(prefix)];
            assert!(
                matches!(h.lookup(BindingMode::Normal, &two), LookupResult::Partial),
                "`g{prefix}` must be PARTIAL — a terminal here shadows every \
                 longer reflow chord, and does it silently"
            );
            // …and the doubled form really is reachable underneath.
            let three = [
                KeyChord::char('g'),
                KeyChord::char(prefix),
                KeyChord::char(prefix),
            ];
            assert!(
                matches!(
                    h.lookup(BindingMode::Normal, &three),
                    LookupResult::Bound { .. }
                ),
                "`g{prefix}{prefix}` must be bound"
            );
        }
    }

    /// RF.6: `g=` is bound, and `[g, =]` is an internal node for the
    /// same reason `[g, q]` is — a depth-2 terminal there would kill
    /// `g==`, `g=ap` and `g=i{` silently.
    #[test]
    fn g_equals_is_bound_and_keeps_its_longer_chords() {
        let (h, _) = populated_handle();
        assert!(
            matches!(
                h.lookup(
                    BindingMode::Normal,
                    &[KeyChord::char('g'), KeyChord::char('=')]
                ),
                LookupResult::Partial
            ),
            "`g=` must be PARTIAL, not a terminal"
        );
        assert!(matches!(
            h.lookup(
                BindingMode::Normal,
                &[
                    KeyChord::char('g'),
                    KeyChord::char('='),
                    KeyChord::char('=')
                ]
            ),
            LookupResult::Bound { .. }
        ));
    }

    /// `g=` and `=` are DIFFERENT operators. `=` re-indents; `g=` runs a
    /// formatter. Collapsing them is the thing auto-indent.md §7 spends
    /// its length refusing.
    #[test]
    fn g_equals_is_not_the_same_operator_as_equals() {
        let (h, _) = populated_handle();
        let id = |chords: &[KeyChord]| match h.lookup(BindingMode::Normal, chords) {
            LookupResult::Bound { command, .. } => command.command.command,
            other => panic!("must be bound, got {other:?}"),
        };
        let reindent = id(&[KeyChord::char('='), KeyChord::char('=')]);
        let reformat = id(&[
            KeyChord::char('g'),
            KeyChord::char('='),
            KeyChord::char('='),
        ]);
        assert_ne!(reindent, reformat);
    }

    /// `gq` and `gw` resolve to the SAME operator — one verb, two
    /// spellings. If these ever diverge, vim's cursor-placement
    /// distinction has crept back in as two operators.
    #[test]
    fn gq_and_gw_resolve_to_one_operator() {
        let (h, _) = populated_handle();
        let id = |c: char| match h.lookup(
            BindingMode::Normal,
            &[KeyChord::char('g'), KeyChord::char(c), KeyChord::char(c)],
        ) {
            LookupResult::Bound { command, .. } => command.command.command,
            other => panic!("g{c}{c} must be bound, got {other:?}"),
        };
        assert_eq!(id('q'), id('w'));
    }

    #[test]
    fn bracket_f_resolves_to_next_function_start_in_normal() {
        let (h, syntax_motions) = populated_handle();
        let chords = [KeyChord::char(']'), KeyChord::char('f')];
        match h.lookup(BindingMode::Normal, &chords) {
            LookupResult::Bound { command, .. } => {
                assert_eq!(
                    command.command.command, syntax_motions.next_function_start.0,
                    "]f must resolve to motion:next-function-start"
                );
            }
            other => panic!("]f must be BOUND in Normal, got {other:?}"),
        }
    }

    #[test]
    fn all_sixteen_bracket_chords_resolve_in_normal() {
        let (h, syntax_motions) = populated_handle();
        for (seq, motion) in syntax_motion_rows(&syntax_motions) {
            let chords: Vec<KeyChord> = seq
                .into_iter()
                .map(|p| match p {
                    ChordPattern::Literal(c) => c,
                    _ => panic!("syntax_motion_rows must be all literals"),
                })
                .collect();
            match h.lookup(BindingMode::Normal, &chords) {
                LookupResult::Bound { command, .. } => {
                    assert_eq!(command.command.command, motion.0, "{chords:?} mismatch");
                }
                other => panic!("{chords:?} must be BOUND in Normal, got {other:?}"),
            }
        }
    }

    #[test]
    fn g_slash_resolves_to_search_operator_prefix_in_normal() {
        // `g/` is armed via the absorb-action mechanism (like gU/gu/g~),
        // so the trie resolves the two-key chord to the search-operator
        // prefix action; the operator-pending + motion is a runtime step.
        let mut registry = CommandRegistry::new();
        let builtins = grammar_builtins_populate(&mut registry);
        let action_ids = crate::actions::populate(&mut registry, &builtins);
        let syntax_textobjects = lattice_syntax::register_syntax_text_objects(&mut registry);
        let syntax_motions = lattice_syntax::register_syntax_motions(&mut registry);
        let h = KeymapHandle::new();
        register_normal_bindings(
            &h,
            &builtins,
            &action_ids,
            &syntax_textobjects,
            &syntax_motions,
        );
        let chords = [KeyChord::char('g'), KeyChord::char('/')];
        match h.lookup(BindingMode::Normal, &chords) {
            LookupResult::Bound { command, .. } => {
                assert_eq!(
                    command.command.command, action_ids.absorb_operator_search,
                    "g/ must resolve to the search-operator prefix action"
                );
            }
            other => panic!("g/ must be BOUND in Normal, got {other:?}"),
        }
    }

    #[test]
    fn g_slash_iw_resolves_to_search_operator_over_inner_word() {
        // Regression: arming `g/` is not enough. The runtime maps the
        // operator id back to its chord prefix (`operator_prefix`) and the
        // trie must carry the `[g, /, i, w]` cross-product
        // (`register_operator_bindings`). Missing either → `g/{motion}`
        // arms with an empty prefix and does nothing.
        let mut registry = CommandRegistry::new();
        let builtins = grammar_builtins_populate(&mut registry);
        let action_ids = crate::actions::populate(&mut registry, &builtins);
        let syntax_textobjects = lattice_syntax::register_syntax_text_objects(&mut registry);
        let syntax_motions = lattice_syntax::register_syntax_motions(&mut registry);
        let h = KeymapHandle::new();
        register_normal_bindings(
            &h,
            &builtins,
            &action_ids,
            &syntax_textobjects,
            &syntax_motions,
        );

        // 1. operator_prefix knows the search operator's chord prefix.
        assert_eq!(
            operator_prefix(builtins.search, &builtins),
            vec![KeyChord::char('g'), KeyChord::char('/')],
            "operator_prefix must map the search operator back to [g, /]"
        );

        // 2. With the operator armed (partial = [g, /]), `i` is a partial
        //    continuation and `w` completes to Invoke(search, iw).
        let prefix = [KeyChord::char('g'), KeyChord::char('/')];
        match lookup_normal_with_prefix(&h, &prefix, &KeyChord::char('i'), &[]) {
            Action::AbsorbPartialChord(c) => assert_eq!(c, KeyChord::char('i')),
            other => panic!("g/ + i must be a partial chord, got {other:?}"),
        }
        let prefix_i = [
            KeyChord::char('g'),
            KeyChord::char('/'),
            KeyChord::char('i'),
        ];
        match lookup_normal_with_prefix(&h, &prefix_i, &KeyChord::char('w'), &[]) {
            Action::Invoke(inv) => {
                assert_eq!(
                    inv.command, builtins.search.0,
                    "g/iw must invoke the search operator"
                );
                match inv.target {
                    Some(Target::TextObject(to, _)) => assert_eq!(
                        to, builtins.inner_word,
                        "g/iw must target the inner-word text object"
                    ),
                    other => panic!("g/iw target must be a TextObject, got {other:?}"),
                }
            }
            other => panic!("g/iw must Invoke the search operator, got {other:?}"),
        }
    }

    #[test]
    fn d_bracket_f_resolves_operator_pending_to_target_motion() {
        let (h, syntax_motions) = populated_handle();
        let chords = [
            KeyChord::char('d'),
            KeyChord::char(']'),
            KeyChord::char('f'),
        ];
        match h.lookup(BindingMode::Normal, &chords) {
            LookupResult::Bound { command, .. } => {
                assert_eq!(
                    command.command.target,
                    Some(Target::Motion(
                        syntax_motions.next_function_start,
                        Args::None
                    )),
                    "d]f must resolve to Invoke(delete, Target::Motion(next_function_start))"
                );
            }
            other => panic!("d]f must be BOUND in operator-pending, got {other:?}"),
        }
    }

    #[test]
    fn bracket_f_resolves_in_visual() {
        let (h, syntax_motions) = populated_handle();
        let chords = [KeyChord::char(']'), KeyChord::char('f')];
        match h.lookup(BindingMode::Visual, &chords) {
            LookupResult::Bound { command, .. } => {
                assert_eq!(
                    command.command.command, syntax_motions.next_function_start.0,
                    "]f must resolve to motion:next-function-start in Visual"
                );
            }
            other => panic!("]f must be BOUND in Visual, got {other:?}"),
        }
    }
}

/// OS.0c regression tests: `lookup_normal`'s raw-then-fallback fix must reach
/// an ALT-bearing Normal binding, and must not change any behaviour that
/// worked before it.
///
/// The sibling of `keymap_insert::os0b_tests`. OS.0b fixed the Insert path and
/// `keymap_select`'s reuse of it; `normalize_for_normal_lookup` was a separate
/// copy of the same defect and survived, which is why OS.4's `<M-CR>` bound
/// cleanly in Normal and did nothing at all.
#[cfg(test)]
mod os0c_tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;
    use crate::keymap_trie::{ChordPattern, KeymapLayer};
    use lattice_mode::ModeId;
    use lattice_protocol::ids::CommandId;

    fn source() -> SourceLocation {
        SourceLocation::builtin_file(file!(), line!())
    }

    fn lit(chord: KeyChord) -> ChordPattern {
        ChordPattern::Literal(chord)
    }

    fn alt(key: KeyKind) -> KeyChord {
        KeyChord::new(key, KeyMods::ALT)
    }

    fn bound_command(result: &LookupResult) -> CommandId {
        match result {
            LookupResult::Bound { command, .. } => command.command.command,
            other => panic!("expected Bound, got {other:?}"),
        }
    }

    /// The acceptance criterion: a mode declaring an ALT-bearing Normal chord
    /// must have it reach the trie AS PRESSED. This is org's `<M-CR>`, and the
    /// same shape as every meta-arrow OS.6 and OS.7 add.
    #[test]
    fn an_alt_bearing_normal_binding_is_reachable() {
        let h = KeymapHandle::new();
        let mode_id = ModeId::new("os0c-alt-mode");
        let command = CommandId::new(u64::MAX - 11);
        let chord = alt(KeyKind::Special(SpecialKey::Enter));
        h.bind(
            KeymapLayer::MajorMode(mode_id),
            BindingMode::Normal,
            &[lit(chord)],
            CommandInvocation::of(command),
            source(),
        );

        let found = lookup_normal_chord(&h, BindingMode::Normal, &[], chord, &[mode_id]);
        assert_eq!(
            bound_command(&found.result),
            command,
            "<M-CR> must reach the binding that claims it, not be stripped to <CR> first"
        );
        assert_eq!(
            found.resolved, chord,
            "the raw chord won, so that is what a Partial would absorb"
        );
    }

    /// The other half: with NOTHING claiming the ALT form, the fallback must
    /// still find the normalized binding. This is what worked before OS.0c and
    /// must keep working — it is the reason the strip existed at all.
    #[test]
    fn an_unclaimed_alt_chord_still_falls_back_to_the_plain_binding() {
        let h = KeymapHandle::new();
        let mode_id = ModeId::new("os0c-plain-mode");
        let command = CommandId::new(u64::MAX - 12);
        let plain = KeyChord::special(SpecialKey::Enter);
        h.bind(
            KeymapLayer::MajorMode(mode_id),
            BindingMode::Normal,
            &[lit(plain)],
            CommandInvocation::of(command),
            source(),
        );

        let found = lookup_normal_chord(
            &h,
            BindingMode::Normal,
            &[],
            alt(KeyKind::Special(SpecialKey::Enter)),
            &[mode_id],
        );
        assert_eq!(
            bound_command(&found.result),
            command,
            "<M-CR> with nothing claiming it must still fall back to <CR>"
        );
        assert_eq!(
            found.resolved, plain,
            "the NORMALIZED chord won, and that is the form a Partial must absorb"
        );
    }

    /// A chord carrying neither ALT nor SUPER must not pay for the fallback:
    /// raw == normalized, so the first lookup is the only lookup and its
    /// answer is returned unchanged.
    #[test]
    fn a_plain_chord_resolves_to_itself() {
        let h = KeymapHandle::new();
        let chord = KeyChord::new(KeyKind::Char('d'), KeyMods::NONE);
        let found = lookup_normal_chord(&h, BindingMode::Normal, &[], chord, &[]);
        assert!(matches!(found.result, LookupResult::Unbound));
        assert_eq!(found.resolved, chord);
    }

    /// An ALT-bearing chord as the SECOND key of a sequence must reach its
    /// binding too. Before the fix the continuation was normalized before ever
    /// being appended to the path, so a two-chord ALT binding died at its own
    /// prefix even though it registered correctly.
    #[test]
    fn an_alt_bearing_continuation_resolves_under_its_prefix() {
        let h = KeymapHandle::new();
        let mode_id = ModeId::new("os0c-two-chord-mode");
        let command = CommandId::new(u64::MAX - 13);
        let g = KeyChord::new(KeyKind::Char('g'), KeyMods::NONE);
        let alt_o = alt(KeyKind::Char('o'));
        h.bind(
            KeymapLayer::MajorMode(mode_id),
            BindingMode::Normal,
            &[lit(g), lit(alt_o)],
            CommandInvocation::of(command),
            source(),
        );

        let found = lookup_normal_chord(&h, BindingMode::Normal, &[g], alt_o, &[mode_id]);
        assert_eq!(
            bound_command(&found.result),
            command,
            "the ALT-bearing second chord must resolve under its prefix"
        );
    }
}

/// A minor mode's Normal chord declared `fall_through` runs, then the chord
/// as it resolves without that mode: how `claude-code-mode`'s `<C-g>`
/// interrupts the agent and still cancels.
#[cfg(test)]
mod fall_through_tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;
    use crate::keymap_registry::PushLayerKind;
    use crate::keymap_trie::KeymapTrie;
    use lattice_mode::ModeId;

    const NATIVE: CommandId = CommandId::new(u64::MAX - 21);
    const MODE: CommandId = CommandId::new(u64::MAX - 22);

    /// A handle with a Builtin `<C-g>`, and `mode` binding it too.
    fn keymap(mode: ModeId, fall_through: bool) -> KeymapHandle {
        let h = KeymapHandle::new();
        let chord = [ChordPattern::Literal(KeyChord::ctrl('g'))];
        h.bind(
            KeymapLayer::Builtin,
            BindingMode::Normal,
            &chord,
            CommandInvocation::of(NATIVE),
            SourceLocation::synthetic("test:builtin"),
        );
        let mut trie = KeymapTrie::new();
        trie.insert(
            &chord,
            Arc::new(
                BoundCommand::from_invocation(
                    CommandInvocation::of(MODE),
                    SourceLocation::synthetic("test:mode"),
                    KeymapLayer::MinorMode(mode),
                )
                .with_fall_through(fall_through),
            ),
        );
        h.push_layer(
            PushLayerKind::MinorMode(mode),
            "test-mode",
            HashMap::from([(BindingMode::Normal, trie)]),
        );
        h
    }

    fn invoked(action: &Action) -> Vec<CommandId> {
        match action {
            Action::Invoke(inv) => vec![inv.command],
            Action::Chain(actions) => actions.iter().flat_map(invoked).collect(),
            other => panic!("expected invocations, got {other:?}"),
        }
    }

    #[test]
    fn a_fall_through_chord_runs_then_the_native_binding_runs() {
        let mode = ModeId::new("fall-through-test-mode");
        let h = keymap(mode, true);
        let action = lookup_normal(&h, &KeyChord::ctrl('g'), &[mode]).unwrap();
        assert_eq!(invoked(&action), [MODE, NATIVE]);
    }

    #[test]
    fn a_chord_without_fall_through_replaces_the_native_binding() {
        let mode = ModeId::new("replace-test-mode");
        let h = keymap(mode, false);
        let action = lookup_normal(&h, &KeyChord::ctrl('g'), &[mode]).unwrap();
        assert_eq!(invoked(&action), [MODE]);
    }

    /// What lies below is only the start of a longer chord: the mode's
    /// action runs alone and the next key starts afresh.
    #[test]
    fn a_prefix_below_is_not_continued_into() {
        let mode = ModeId::new("prefix-below-test-mode");
        let h = keymap(mode, true);
        h.bind(
            KeymapLayer::Builtin,
            BindingMode::Normal,
            &[
                ChordPattern::Literal(KeyChord::ctrl('t')),
                ChordPattern::Literal(KeyChord::char('x')),
            ],
            CommandInvocation::of(NATIVE),
            SourceLocation::synthetic("test:builtin-prefix"),
        );
        let mut trie = KeymapTrie::new();
        trie.insert(
            &[ChordPattern::Literal(KeyChord::ctrl('t'))],
            Arc::new(
                BoundCommand::from_invocation(
                    CommandInvocation::of(MODE),
                    SourceLocation::synthetic("test:mode-prefix"),
                    KeymapLayer::MinorMode(mode),
                )
                .with_fall_through(true),
            ),
        );
        h.push_layer(
            PushLayerKind::MinorMode(mode),
            "test-mode-prefix",
            HashMap::from([(BindingMode::Normal, trie)]),
        );
        let action = lookup_normal(&h, &KeyChord::ctrl('t'), &[mode]).unwrap();
        assert_eq!(invoked(&action), [MODE]);
    }

    #[test]
    fn where_the_mode_is_off_only_the_native_binding_runs() {
        let mode = ModeId::new("inactive-test-mode");
        let h = keymap(mode, true);
        let action = lookup_normal(&h, &KeyChord::ctrl('g'), &[]).unwrap();
        assert_eq!(invoked(&action), [NATIVE]);
    }
}
