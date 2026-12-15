//! The unified dispatcher (DESIGN.md §5.2.1).
//!
//! `execute` is the single entry point through which every command flows:
//! built-in operators / motions / text-objects, ex-commands parsed from `:`,
//! plugin contributions, and palette selections. Vim's grammar UX is
//! preserved exactly via the keystroke parser (which assembles a
//! `CommandInvocation` and calls `execute`); the simplification is that there
//! is just one dispatcher below the parser.
//!
//! Phase 1 implements operator-with-motion-target (the most common path),
//! motion-alone, text-object-alone, and explicit grammar `Range` resolution.
//! `ExCommand` and `Action` paths are wired -- the latter via slice 8.i.0
//! (see `docs/dev/notes/8i-approach.md`); registry entries grow during slices
//! 8.i.1-3 as the legacy `Action` bridge in `lattice-ui-tui` retires.

use lattice_protocol::position::{Position, Range as ProtoRange};

use crate::cancel::{CancellationToken, CheckCancelled};
use crate::command::{CommandInvocation, CommandKind};
use crate::effect::{Effect, YankKind};
use crate::error::{CommandError, GrammarResult};
use crate::modal::ModalState;
use crate::range::Range;
use crate::registry::{
    ActionContext, CommandEntry, CommandRegistry, ExCommandContext, MotionContext, OperatorContext,
    TextObjectContext, require_action, require_ex_command, require_motion, require_operator,
    require_text_object,
};
use crate::target::Target;
use lattice_core::{Buffer, BufferId, Document};

/// Execute a `CommandInvocation` against `document`, using `registry` to
/// resolve motions / text-objects / operators.
///
/// `cursor` is the position the modal engine considers "current" -- typically
/// the primary selection's head.
///
/// `cancel` is the cooperative cancellation handle (DESIGN.md §5.2.5).
/// Hot loops inside evaluators poll `cancel.check()?` between iterations;
/// on a flipped token the dispatcher returns
/// [`CommandError::Cancelled`] and commits no `Effect`. Callers that
/// don't drive cancellation (tests, scripts) pass
/// [`CancellationToken::never`].
pub fn execute(
    registry: &CommandRegistry,
    document: &mut Document,
    buffer_id: BufferId,
    cursor: Position,
    invocation: CommandInvocation,
    cancel: &CancellationToken,
) -> GrammarResult<Effect> {
    // Most callers (and any buffer with no tree-sitter parse / no
    // comment syntax) dispatch with an empty env. The structural +
    // comment text objects resolve nothing in that case; everything
    // else is unaffected.
    execute_with_env(
        registry,
        document,
        buffer_id,
        cursor,
        invocation,
        cancel,
        crate::registry::GrammarEnv::default(),
    )
}

/// N.1.4a / N.1.6 (2026-06-10): `execute` plus the per-dispatch
/// [`GrammarEnv`](crate::registry::GrammarEnv) — the tree-sitter
/// `scope_resolver` (`af`/`ac`) and the `comment_syntax` (`aC`/`iC`).
/// The host builds the env (N.1.4b / N.1.6) and threads it down to the
/// `TextObjectContext`; the classic objects (`iw`, `ap`, `i{`) ignore it.
pub fn execute_with_env(
    registry: &CommandRegistry,
    document: &mut Document,
    buffer_id: BufferId,
    cursor: Position,
    invocation: CommandInvocation,
    cancel: &CancellationToken,
    env: crate::registry::GrammarEnv<'_>,
) -> GrammarResult<Effect> {
    // Honor any pre-existing cancellation request before we start.
    cancel.check()?;

    let entry = registry
        .entry(invocation.command)
        .ok_or(CommandError::UnknownCommand)?;

    match entry.spec.kind {
        CommandKind::Motion => {
            execute_motion(document, buffer_id, cursor, &invocation, entry, cancel, env)
        }
        CommandKind::TextObject => {
            execute_text_object(document, cursor, &invocation, entry, cancel, env)
        }
        CommandKind::Operator => execute_operator(
            registry,
            document,
            Site { buffer_id, cursor },
            &invocation,
            entry,
            cancel,
            env,
        ),
        CommandKind::ExCommand => {
            execute_ex_command(document, buffer_id, cursor, &invocation, entry, cancel, env)
        }
        CommandKind::Action => {
            execute_action(document, buffer_id, cursor, &invocation, entry, cancel, env)
        }
    }
}

fn execute_action(
    document: &Document,
    buffer_id: BufferId,
    cursor: Position,
    invocation: &CommandInvocation,
    entry: &CommandEntry,
    cancel: &CancellationToken,
    env: crate::registry::GrammarEnv<'_>,
) -> GrammarResult<Effect> {
    let spec = require_action(entry)?;
    let ctx = ActionContext {
        args: invocation.args.clone(),
        register: invocation.register_or_default(),
        count: invocation.count_or_default(),
        cursor,
        buffer_id,
        // O(1) rope clone (Arc-shared nodes) — a point-in-time buffer view for
        // a plugin action's `document` handle (AP.0.1). Native actions ignore it.
        buffer: document.buffer().clone(),
        // TS.1: clone the per-dispatch tree snapshot (an `Arc` bump) into the
        // owned context so a plugin action's `tree-snapshot` handle reads the
        // SAME point-in-time tree the buffer above was cloned from (§7 version
        // agreement). Native actions ignore it; `None` when the buffer has no
        // parse.
        syntax: env.syntax.map(std::sync::Arc::clone),
        // OS.2: the host resolved this once, for both this context and the
        // mode one. Carried, never re-derived.
        selection: env.selection,
        cancel: cancel.clone(),
        // OM.6b: an Arc bump, so an action that never asks pays nothing but
        // the refcount.
        path: document.path_shared(),
    };
    (spec.apply)(&ctx)
}

/// Resolve a *motion-only* invocation against a bare [`Buffer`] +
/// cursor, without a [`Document`] / undo stack / selections.
///
/// This is the read-only path used by buffer kinds that aren't
/// document-shaped (today: help buffers; future: file-tree, outline,
/// diagnostics views per DESIGN.md §5.9). The chord grammar is
/// shared -- pressing `j` in a help buffer dispatches the same
/// `line_down` motion as in a code buffer -- but the motion runs
/// against a different rope.
///
/// Returns the resolved target [`Position`]. Operators / text-
/// objects / ex-commands return [`CommandError::InvalidArgs`] --
/// callers route those separately (yank possibly excepted, but yank
/// is an operator not a motion). The motion's `linewise` flag is
/// dropped: callers that need it (yank-by-motion, etc.) are not
/// expected on read-only buffers.
pub fn execute_motion_only(
    registry: &CommandRegistry,
    buffer: &Buffer,
    buffer_id: BufferId,
    cursor: Position,
    invocation: CommandInvocation,
    cancel: &CancellationToken,
    env: crate::registry::GrammarEnv<'_>,
) -> GrammarResult<Position> {
    execute_motion_only_reporting(registry, buffer, buffer_id, cursor, invocation, cancel, env)
        .map(|(target, _)| target)
}

/// VM.3d-2: [`execute_motion_only`], also reporting the motion's notice.
///
/// A wrapping `n` says "search hit BOTTOM, continuing at TOP" in a document,
/// because `execute_with_env` turns the notice into an `Effect::Echo`. The
/// read-only path returned a bare `Position`, so the notice was dropped and
/// the same keystroke in `:help` or the dashboard wrapped in silence. Callers
/// that do not care keep using [`execute_motion_only`].
pub fn execute_motion_only_reporting(
    registry: &CommandRegistry,
    buffer: &Buffer,
    buffer_id: BufferId,
    cursor: Position,
    invocation: CommandInvocation,
    cancel: &CancellationToken,
    env: crate::registry::GrammarEnv<'_>,
) -> GrammarResult<(Position, Option<crate::registry::MotionNotice>)> {
    cancel.check()?;
    let entry = registry
        .entry(invocation.command)
        .ok_or(CommandError::UnknownCommand)?;
    if !matches!(entry.spec.kind, CommandKind::Motion) {
        return Err(CommandError::InvalidArgs(
            "execute_motion_only only accepts motions",
        ));
    }
    let motion = require_motion(entry)?;
    let ctx = MotionContext {
        buffer,
        buffer_id,
        from: cursor,
        count: invocation.count_or_default(),
        has_explicit_count: invocation.count.is_some(),
        args: invocation.args.clone(),
        cancel,
        scope_resolver: env.scope_resolver,
        // This path resolves against a bare `Buffer` with no `Document`
        // behind it (help and the other non-document buffer kinds), so there
        // is no file to name.
        path: None,
        syntax: env.syntax,
        last_find: env.last_find,
        fold_resolver: env.fold_resolver,
        last_search: env.last_search,
        marks: env.marks,
        viewport: env.viewport,
        nostartofline: env.nostartofline,
        curswant: env.curswant,
        display: env.display,
        scrolloff: env.scrolloff,
        operator_pending: false,
    };
    let result = (motion.apply)(&ctx)?;
    Ok((result.target, result.notice))
}

fn execute_ex_command(
    document: &Document,
    buffer_id: BufferId,
    cursor: Position,
    invocation: &CommandInvocation,
    entry: &CommandEntry,
    cancel: &CancellationToken,
    env: crate::registry::GrammarEnv<'_>,
) -> GrammarResult<Effect> {
    let spec = require_ex_command(entry)?;
    let ctx = ExCommandContext {
        bang: invocation.bang,
        args: invocation.args.clone(),
        range: invocation.range.clone(),
        register: invocation.register_or_default(),
        count: invocation.count_or_default(),
        // MR.2: the buffer the `:` line was submitted from — the same
        // `buffer_id` the Action arm above passes on, from the same
        // parameter. An ex-command that acts on "the thing in front of
        // you" (`:magit-status` and the magit views after it) has no
        // other way to ask.
        buffer_id,
        // OC.10: the same four the `execute_action` arm below fills, from the
        // same values — they were already in scope here, which is why this
        // closed a seam gap without any threading.
        cursor,
        buffer: document.buffer().clone(),
        path: document.path_shared(),
        syntax: env.syntax.map(std::sync::Arc::clone),
        selection: env.ex_selection,
        cancel: cancel.clone(),
    };
    (spec.apply)(&ctx)
}

fn execute_motion(
    document: &Document,
    buffer_id: BufferId,
    cursor: Position,
    invocation: &CommandInvocation,
    entry: &CommandEntry,
    cancel: &CancellationToken,
    env: crate::registry::GrammarEnv<'_>,
) -> GrammarResult<Effect> {
    let motion = require_motion(entry)?;
    let ctx = MotionContext {
        buffer: document.buffer(),
        buffer_id,
        from: cursor,
        count: invocation.count_or_default(),
        has_explicit_count: invocation.count.is_some(),
        args: invocation.args.clone(),
        cancel,
        scope_resolver: env.scope_resolver,
        path: document.path(),
        syntax: env.syntax,
        last_find: env.last_find,
        fold_resolver: env.fold_resolver,
        last_search: env.last_search,
        marks: env.marks,
        viewport: env.viewport,
        nostartofline: env.nostartofline,
        curswant: env.curswant,
        display: env.display,
        scrolloff: env.scrolloff,
        operator_pending: false,
    };
    let result = (motion.apply)(&ctx)?;
    // VM.3g-3: a motion that knows its own goal column reports it here. Only
    // `gj` / `gk` do — they aim at a screen column the reached row may be too
    // short to hold, and vim records the aim rather than the landing, which
    // `CurswantEffect` on the spec cannot express. Written only on SUCCESS,
    // matching the host's rule that a failed motion leaves the goal alone.
    if let Some(slot) = env.curswant_out
        && let Ok(mut g) = slot.lock()
    {
        *g = result.curswant;
    }
    // Motions emit a cursor-only jump — the modal engine's caller
    // takes the new position and updates state. We surface the
    // position via Effect::CursorMove, the semantically-clean
    // cursor-jump primitive (replaces the former SelectionChange-
    // with-collapsed-cursor pattern).
    Ok(with_notice(
        Effect::CursorMove(result.target),
        result.notice,
    ))
}

/// VM.3d-2: what a motion's notice says. One wording for both peers — the
/// document path (an `Effect::Echo` beside the motion) and the read-only one
/// (the host echoes it itself), which would otherwise drift.
pub fn notice_text(notice: crate::registry::MotionNotice) -> &'static str {
    match notice {
        crate::registry::MotionNotice::SearchHitBottom => "search hit BOTTOM, continuing at TOP",
        crate::registry::MotionNotice::SearchHitTop => "search hit TOP, continuing at BOTTOM",
    }
}

/// VM.3d-2: attach a motion's notice to the effect it produced, as an
/// `Effect::Echo` alongside it. `None` returns the effect untouched, so every
/// motion without a notice produces exactly the effect it always did.
fn with_notice(effect: Effect, notice: Option<crate::registry::MotionNotice>) -> Effect {
    let Some(notice) = notice else {
        return effect;
    };
    let text = notice_text(notice);
    Effect::Many(vec![
        effect,
        Effect::Echo {
            level: crate::effect::EchoLevel::Warn,
            text: text.to_string(),
        },
    ])
}

fn execute_text_object(
    document: &Document,
    cursor: Position,
    invocation: &CommandInvocation,
    entry: &CommandEntry,
    cancel: &CancellationToken,
    env: crate::registry::GrammarEnv<'_>,
) -> GrammarResult<Effect> {
    let tobj = require_text_object(entry)?;
    let ctx = TextObjectContext {
        buffer: document.buffer(),
        at: cursor,
        count: invocation.count_or_default(),
        args: invocation.args.clone(),
        cancel,
        scope_resolver: env.scope_resolver,
        comment_syntax: env.comment_syntax,
        path: document.path(),
        syntax: env.syntax,
    };
    let range = (tobj.apply)(&ctx)?;
    // A bare text object (no operator) sets the selection to the object's
    // span -- this is how Visual mode's `viw` / `vaf` / `vaC` work, and it
    // is fully generic: the dispatcher does not branch on which object was
    // resolved. The object returns a half-open `[start, end)`; charwise
    // visual is inclusive of the head, so we place the head one byte before
    // `end`. A later operator (`d` / `y` / `c`) re-extends to `end` via
    // `resolve_grammar_range(Range::Selection)`, matching vim exactly.
    if range.is_empty() {
        return Ok(Effect::None);
    }
    let buffer = document.buffer();
    let head = buffer
        .position_to_byte(range.end)
        .ok()
        .filter(|&b| b > 0)
        .and_then(|b| buffer.byte_to_position(b - 1).ok())
        .unwrap_or(range.start);
    let mut selections = document.selections().clone();
    selections.replace_primary(lattice_protocol::selection::Selection {
        anchor: range.start,
        head,
        visual: None,
    });
    Ok(Effect::SelectionChange(selections))
}

/// Where an operator dispatch happens: the buffer and the caret in it.
/// Two `Copy` words passed by value — no allocation on the keystroke path.
#[derive(Clone, Copy)]
struct Site {
    buffer_id: BufferId,
    cursor: Position,
}

fn execute_operator(
    registry: &CommandRegistry,
    document: &mut Document,
    site: Site,
    invocation: &CommandInvocation,
    entry: &CommandEntry,
    cancel: &CancellationToken,
    env: crate::registry::GrammarEnv<'_>,
) -> GrammarResult<Effect> {
    let Site { buffer_id, cursor } = site;
    let operator = require_operator(entry)?;

    // Blockwise visual is dispatched per-row -- but only for
    // operators that opted into it via `blockwise_per_row`. Rectangle
    // ops (`d`, `y`, `c`) want each row's column slice; linewise-
    // style ops (`>`, `<`, `gU`, `gu`, `g~`) want one contiguous
    // range covering anchor..head so the whole change is a single
    // undo unit, matching vim's behavior on visual selections.
    if let Some(Range::Selection) = invocation.range
        && matches!(
            document.selections().primary().visual,
            Some(lattice_protocol::selection::VisualMode::Blockwise)
        )
        && operator.blockwise_per_row
    {
        return execute_operator_blockwise(operator, document, buffer_id, invocation, cancel, env);
    }

    let motion_count = invocation.count_or_default();
    // VM.3L: a motion target reports whether it moved linewise (or became
    // linewise by `:h exclusive-linewise`); a grammar range says so below.
    let (target_range, target_linewise, target_notice, origin): (
        ProtoRange,
        bool,
        Option<crate::registry::MotionNotice>,
        Position,
    ) = match (&invocation.range, &invocation.target) {
        (Some(grammar_range), _) => {
            let range = resolve_grammar_range(document, grammar_range, cursor, motion_count.get())?;
            // VM.3m: vim moves the cursor to the start of a Visual selection
            // (`Vjjy` lands on its first line) but leaves it alone for a count
            // or ex range (`yy`, `2yy`, `:%y` all keep it).
            let origin = if matches!(grammar_range, Range::Selection) {
                range.start
            } else {
                cursor
            };
            (range, false, None, origin)
        }
        (None, Some(target)) => match change_word_end(
            registry,
            invocation.command,
            target,
            document.buffer(),
            cursor,
            motion_count.get(),
        ) {
            // On a word's last character: change that character alone.
            Some((_, 0)) => {
                let width = document
                    .buffer()
                    .line(cursor.line)
                    .and_then(|l| l.get(cursor.byte as usize..)?.chars().next())
                    .map_or(1, char::len_utf8) as u32;
                let end = Position::new(cursor.line, cursor.byte + width);
                (ProtoRange::new(cursor, end), false, None, cursor)
            }
            Some((word_end, moves)) => resolve_target(
                registry,
                document,
                site,
                &Target::Motion(word_end, crate::args::Args::None),
                crate::command::Count(moves),
                cancel,
                env,
            )?,
            None => resolve_target(registry, document, site, target, motion_count, cancel, env)?,
        },
        (None, None) => return Err(CommandError::MissingTarget),
    };

    let visual_linewise = matches!(invocation.range, Some(Range::Selection))
        && matches!(
            document.selections().primary().visual,
            Some(lattice_protocol::selection::VisualMode::Linewise)
        );
    let mut ctx = OperatorContext {
        document,
        buffer_id,
        range: target_range,
        origin,
        linewise: matches!(
            invocation.range,
            Some(Range::CurrentLine) | Some(Range::Whole) | Some(Range::Span { .. })
        ) || visual_linewise
            || target_linewise,
        register: invocation.register_or_default(),
        count: invocation.count_or_default(),
        args: invocation.args.clone(),
        syntax: env.syntax,
        cancel,
        indent: env.indent,
        indent_resolver: env.indent_resolver,
        textwidth: env.textwidth,
        comment_syntax: env.comment_syntax,
        native_format: env.native_format,
    };
    // VM.3d-2: a motion target's notice (the search wrap in `dn`) is echoed
    // with the operator's effect, as vim shows it.
    (operator.apply)(&mut ctx).map(|effect| with_notice(effect, target_notice))
}

/// Per-row dispatch for blockwise visual operators. Vim's `Ctrl-V`
/// selection is a rectangle; `d` / `y` / `c` operate on each row's
/// column slice independently, then the results are committed
/// together. We:
///
/// 1. Compute each row's [`ProtoRange`] from the visual selection
///    (clamped to that row's length -- short rows get an empty range).
/// 2. Snapshot each row's text top-down (for the merged Yank's content).
/// 3. Run `operator.apply` per row, **bottom-up** so deletions on a
///    row don't shift positions on rows above. For non-mutating
///    operators (yank), order doesn't matter; bottom-up is safe.
/// 4. Flatten the per-row Effects, merge yanks into one Blockwise
///    yank, concatenate Edits, deduplicate `EnterMode`.
fn execute_operator_blockwise(
    operator: &crate::registry::OperatorSpec,
    document: &mut Document,
    // CM.3: threaded through so each per-row context can name its buffer, the
    // `target` a plugin operator's `apply-edit` effect needs.
    buffer_id: BufferId,
    invocation: &CommandInvocation,
    cancel: &CancellationToken,
    env: crate::registry::GrammarEnv<'_>,
) -> GrammarResult<Effect> {
    let sel = document.selections().primary();
    let (top_line, bottom_line) = (
        sel.anchor.line.min(sel.head.line),
        sel.anchor.line.max(sel.head.line),
    );
    let (left_col, right_col) = (
        sel.anchor.byte.min(sel.head.byte),
        sel.anchor.byte.max(sel.head.byte),
    );

    // Per-row ranges, top-down. Each range covers `[left_col,
    // right_col + 1)` clamped to the row's actual length. The +1 is
    // vim's inclusive-end convention for visual selections.
    let mut row_ranges: Vec<ProtoRange> = Vec::with_capacity((bottom_line - top_line + 1) as usize);
    for line in top_line..=bottom_line {
        let line_len = line_byte_len(document.buffer(), line);
        let start = left_col.min(line_len);
        let end = (right_col + 1).min(line_len);
        row_ranges.push(ProtoRange::new(
            Position::new(line, start),
            Position::new(line, end),
        ));
    }

    // The rows the block reaches, before the delete makes a row that
    // never reached it look like one whose slice ran to its end.
    let reached_rows: Vec<u32> = row_ranges
        .iter()
        .filter(|r| !r.is_empty())
        .map(|r| r.start.line)
        .collect();

    // Snapshot row contents top-down before any mutation. Each row is
    // either the column slice (if non-empty) or an empty string; the
    // joined-by-newlines result is the Blockwise yank's content.
    let mut row_contents: Vec<String> = Vec::with_capacity(row_ranges.len());
    for r in &row_ranges {
        if r.is_empty() {
            row_contents.push(String::new());
        } else {
            row_contents.push(document.buffer().slice(*r)?);
        }
    }

    // Snapshot the pre-state of the affected line span so we can
    // collapse the per-row edits into a single batched edit at the
    // end. Block-visual selections always span a contiguous line
    // range, so we capture (top_line, 0) .. (bottom_line, EOL).
    let pre_top = Position::new(top_line, 0);
    let pre_bottom = Position::new(bottom_line, line_byte_len(document.buffer(), bottom_line));
    let pre_range = ProtoRange::new(pre_top, pre_bottom);

    // Run apply per row, bottom-up. Collect every produced Effect.
    let register = invocation.register_or_default();
    let count = invocation.count_or_default();
    let args = invocation.args.clone();
    let mut per_row_effects: Vec<Effect> = Vec::with_capacity(row_ranges.len());
    for r in row_ranges.iter().rev() {
        // Per-row cancellation check: lets the user Esc out of a
        // blockwise op spanning many rows even if a single row's
        // apply doesn't poll.
        cancel.check()?;
        let mut ctx = OperatorContext {
            document,
            buffer_id,
            range: *r,
            // VM.3m: each blockwise row starts at its own left edge.
            origin: r.start,
            linewise: false,
            register,
            count,
            args: args.clone(),
            syntax: env.syntax,
            cancel,
            indent: env.indent,
            indent_resolver: env.indent_resolver,
            textwidth: env.textwidth,
            comment_syntax: env.comment_syntax,
            native_format: env.native_format,
        };
        let eff = (operator.apply)(&mut ctx)?;
        per_row_effects.push(eff);
    }
    // Restore top-down order so the merged effect ordering tracks the
    // original row order (matters for some downstream consumers, even
    // though Edits / Yanks themselves don't carry an order beyond
    // their internal vec).
    per_row_effects.reverse();

    // Coalesce the per-row edits into a single batched undo unit.
    // Each row's `apply` may have called `apply_edit` once (delete /
    // change) or zero times (yank); count the AppliedEdits, undo
    // them, and re-emit a single `Edit::replace` covering the
    // affected line span with the post-state text. The user's `u`
    // then reverts the whole rectangle in one step, matching vim.
    let edit_count: usize = per_row_effects.iter().map(count_applied_edits).sum();
    let collapsed_edit = if edit_count > 1 {
        // Capture post-state of the same line span. Line numbers
        // didn't shift -- block-visual operators only modify column
        // slices within rows; they never delete whole rows.
        let post_bottom = Position::new(bottom_line, line_byte_len(document.buffer(), bottom_line));
        let post_range = ProtoRange::new(pre_top, post_bottom);
        let post_text = document.buffer().slice(post_range)?;

        // Rewind every per-row edit, then commit one batched
        // Edit::replace covering the original span.
        for _ in 0..edit_count {
            // Undo errors here would mean the document's undo stack
            // diverged from what we just pushed -- treat as a hard
            // failure so callers see it rather than silently leaving
            // the buffer in a half-rolled-back state.
            document
                .undo()
                .map_err(|_| CommandError::InvalidArgs("blockwise undo coalesce failed"))?;
        }
        let edit = lattice_protocol::edit::Edit::replace(pre_range, &post_text);
        let applied = document
            .apply_edit(edit)
            .map_err(|_| CommandError::InvalidArgs("blockwise batched apply failed"))?;
        Some(applied)
    } else {
        None
    };

    // After a rectangle op the cursor should land at the block's
    // top-left corner -- vim's behavior. The collapsed Edit's
    // `original_range.start` is `(top_line, 0)` (we replace full
    // lines), which would otherwise drag the cursor to column 0.
    // Emit a SelectionChange in the merged effect so the App's
    // apply_effect overrides the handle_edits column. Skip if the
    // operator was yank-only (no edits, cursor untouched).
    let cursor_target = if edit_count > 0 {
        let line_len = line_byte_len(document.buffer(), top_line);
        Some(Position::new(top_line, left_col.min(line_len)))
    } else {
        None
    };

    Ok(merge_blockwise_effects(
        per_row_effects,
        row_contents,
        register,
        collapsed_edit,
        cursor_target,
        (top_line, bottom_line, left_col),
        reached_rows,
    ))
}

/// Sum of the `AppliedEdit`s contained in an Effect (recursing into
/// `Effect::Many`). Used to count how many `apply_edit` calls were
/// made by a single per-row operator dispatch so the blockwise
/// coalesce can rewind exactly that many.
fn count_applied_edits(effect: &Effect) -> usize {
    match effect {
        Effect::Edits(v) => v.len(),
        Effect::Many(inner) => inner.iter().map(count_applied_edits).sum(),
        _ => 0,
    }
}

/// Flatten the per-row Effects and merge:
/// - all `Effect::Edits` -> one combined `Effect::Edits`
/// - per-row `Effect::Yank` -> one `Effect::Yank` per distinct
///   register, with `kind = Blockwise` and content = `row_contents`
///   joined by `\n`. Per-row yank content is discarded; the joined
///   row snapshot is the source of truth.
/// - `Effect::EnterMode` deduplicated (keep one if any).
fn merge_blockwise_effects(
    per_row_effects: Vec<Effect>,
    row_contents: Vec<String>,
    primary_register: crate::register::Register,
    collapsed_edit: Option<lattice_core::buffer::AppliedEdit>,
    cursor_target: Option<Position>,
    (top_line, bottom_line, left_col): (u32, u32, u32),
    reached_rows: Vec<u32>,
) -> Effect {
    let mut flat: Vec<Effect> = Vec::new();
    for e in per_row_effects {
        flatten_effect(e, &mut flat);
    }

    let mut combined_edits: Vec<lattice_core::buffer::AppliedEdit> = Vec::new();
    // Each entry keeps its `explicit_yank` flag so the collapsed blockwise
    // yank preserves clipboard eligibility (a Visual-block `y` mirrors; a
    // block delete does not).
    let mut yank_registers: Vec<(crate::register::Register, bool)> = Vec::new();
    let mut enter_mode: Option<ModalState> = None;
    for e in flat {
        match e {
            Effect::Edits(edits) => combined_edits.extend(edits),
            Effect::Yank {
                register,
                explicit_yank,
                ..
            } => {
                if !yank_registers.iter().any(|(r, _)| *r == register) {
                    yank_registers.push((register, explicit_yank));
                }
            }
            Effect::EnterMode(m) => enter_mode = Some(m),
            // Other effects shouldn't surface from operator dispatch;
            // drop them defensively.
            _ => {}
        }
    }

    let joined = row_contents.join("\n");
    let mut out: Vec<Effect> = Vec::new();
    // Prefer the dispatcher-supplied collapsed edit if it built one
    // (multi-row case): the per-row AppliedEdits were rewound and
    // re-emitted as a single batched edit; surfacing the per-row
    // copies here would mislead the host's `handle_edits` cursor
    // logic. Single-edit cases (one-row dispatch, yank-only) keep
    // the per-row Edits.
    if let Some(applied) = collapsed_edit {
        out.push(Effect::Edits(vec![applied]));
    } else if !combined_edits.is_empty() {
        out.push(Effect::Edits(combined_edits));
    }
    // Vim's blockwise paste reads the unnamed register; the operator
    // closures emitted yanks to `primary_register` and possibly to a
    // numbered register (`"0` for yank). Preserve that fan-out, but
    // collapse content to one Blockwise blob.
    if !yank_registers.is_empty() {
        for (reg, explicit_yank) in yank_registers {
            out.push(Effect::Yank {
                register: reg,
                content: joined.clone(),
                kind: YankKind::Blockwise,
                explicit_yank,
            });
        }
    } else if !joined.is_empty() {
        // Defensive: if no yank surfaced (e.g. operator that doesn't
        // yank) but we have content, do nothing.
        let _ = primary_register;
    }
    // Override the cursor to the block's top-left corner (post-edit)
    // so vim's "cursor lands at the start of the visual selection"
    // semantic holds. The collapsed Edit's original_range.start is
    // (top_line, 0) -- without this override the host's handle_edits
    // would drag the cursor to column 0.
    if let Some(pos) = cursor_target {
        out.push(Effect::CursorMove(pos));
    }
    if let Some(m) = enter_mode {
        out.push(Effect::EnterMode(m));
        // `:h v_b_c`: what is typed next replaces the block on every
        // row, not only the top one the cursor is on.
        if matches!(m, ModalState::Insert) {
            out.push(Effect::AppAction(
                crate::app_effect::AppEffect::BeginBlockInsert {
                    start_line: top_line,
                    end_line: bottom_line,
                    col: left_col,
                    rows: reached_rows,
                },
            ));
        }
    }

    Effect::Many(out)
}

fn flatten_effect(e: Effect, out: &mut Vec<Effect>) {
    match e {
        Effect::Many(parts) => {
            for p in parts {
                flatten_effect(p, out);
            }
        }
        Effect::None => {}
        other => out.push(other),
    }
}

/// Vim's `cw` rule: `c` with `w` (or `W`) on a non-blank becomes a change to
/// the end of the word, `e` (or `E`) -- vim's `nv_wordcmd`. Returns the
/// word-end motion and how many times to apply it (0: the cursor is already on
/// the word's last character). `None` for any other operator or motion, or a
/// cursor on a blank.
fn change_word_end(
    registry: &CommandRegistry,
    operator: lattice_protocol::ids::CommandId,
    target: &Target,
    buffer: &Buffer,
    cursor: Position,
    count: u32,
) -> Option<(crate::registry::MotionId, u32)> {
    let Target::Motion(motion, _) = target else {
        return None;
    };
    if registry.id_by_name("operator:change") != Some(operator) {
        return None;
    }
    let (big, end_name) = if registry.id_by_name("motion:word-forward") == Some(motion.0) {
        (false, "motion:word-end")
    } else if registry.id_by_name("motion:big-word-forward") == Some(motion.0) {
        (true, "motion:big-word-end")
    } else {
        return None;
    };
    let word_end = crate::registry::MotionId(registry.id_by_name(end_name)?);
    let moves = crate::builtins::change_word_end_moves(buffer, cursor, big, count)?;
    Some((word_end, moves))
}

fn resolve_target(
    registry: &CommandRegistry,
    document: &Document,
    site: Site,
    target: &Target,
    count: crate::command::Count,
    cancel: &CancellationToken,
    env: crate::registry::GrammarEnv<'_>,
) -> GrammarResult<(
    ProtoRange,
    bool,
    Option<crate::registry::MotionNotice>,
    Position,
)> {
    let Site { buffer_id, cursor } = site;
    match target {
        Target::Motion(motion_id, args) => {
            let entry = registry
                .entry(motion_id.0)
                .ok_or(CommandError::UnknownCommand)?;
            let motion = require_motion(entry)?;
            let ctx = MotionContext {
                buffer: document.buffer(),
                buffer_id,
                from: cursor,
                count,
                has_explicit_count: false,
                args: args.clone(),
                cancel,
                scope_resolver: env.scope_resolver,
                path: document.path(),
                syntax: env.syntax,
                last_find: env.last_find,
                fold_resolver: env.fold_resolver,
                last_search: env.last_search,
                marks: env.marks,
                viewport: env.viewport,
                nostartofline: env.nostartofline,
                curswant: env.curswant,
                display: env.display,
                scrolloff: env.scrolloff,
                // VM.3f: this motion is an operator's target.
                operator_pending: true,
            };
            let r = (motion.apply)(&ctx)?;
            let mut target = r.target;
            // Vim word-motion special case (`:help word-motions`): when a
            // word-forward motion (`w` / `W`) is used with an operator and
            // the last word moved over is at the end of a line, the operated
            // text ends at that line end -- it does NOT reach over the
            // newline into the next line's first word. Fires only for
            // word-forward-class motions and only when the motion actually
            // landed on a later line. (This is the operator path only;
            // plain `w` navigation still crosses lines.)
            if registry.is_word_forward_motion(motion_id.0) && target.line > cursor.line {
                let buffer = document.buffer();
                target = Position::new(cursor.line, line_byte_len(buffer, cursor.line));
            }
            let (range, linewise) = motion_to_range(
                document.buffer(),
                cursor,
                target,
                // VM.3c: the RESULT may override the spec. Only `;` / `,` do —
                // they inherit the exclusivity of whatever they repeat, which
                // the spec cannot know. Everything else answers `None` and
                // reads its own flag, exactly as before.
                r.exclusive.unwrap_or(motion.exclusive),
                r.linewise,
            );
            // VM.3m: the target BEFORE `motion_to_range` expanded it, so a
            // yank can land where vim leaves it.
            Ok((range, linewise, r.notice, cursor.min(target)))
        }
        Target::TextObject(tobj_id, args) => {
            let entry = registry
                .entry(tobj_id.0)
                .ok_or(CommandError::UnknownCommand)?;
            let tobj = require_text_object(entry)?;
            let ctx = TextObjectContext {
                buffer: document.buffer(),
                at: cursor,
                count,
                args: args.clone(),
                cancel,
                scope_resolver: env.scope_resolver,
                comment_syntax: env.comment_syntax,
                path: document.path(),
                syntax: env.syntax,
            };
            (tobj.apply)(&ctx).map(|range| (range, false, None, range.start))
        }
        Target::Range(grammar_range) => resolve_grammar_range(document, grammar_range, cursor, 1)
            .map(|range| (range, false, None, range.start)),
    }
}

fn resolve_grammar_range(
    document: &Document,
    range: &Range,
    cursor: Position,
    count: u32,
) -> GrammarResult<ProtoRange> {
    let count = count.max(1);
    match range {
        Range::Whole => {
            let buffer = document.buffer();
            // CV.3: content space. `:%` covers the buffer's real last
            // line — ropey's raw count would extend a whole-buffer
            // range onto the phantom line after the terminating
            // newline.
            let last_line = buffer.content_line_count().saturating_sub(1);
            let start = Position::ZERO;
            let end = Position::new(last_line, line_byte_len(buffer, last_line));
            Ok(ProtoRange::new(start, end))
        }
        Range::CurrentLine => {
            // Vim's `2dd` / `2yy` / `2>>` / etc.: count expands the
            // linewise extent. Range covers `cursor.line` ..
            // `cursor.line + count - 1`, clamped to the buffer's
            // last addressable line.
            let buffer = document.buffer();
            // CV.3: content space — `2dd` at the end of a file must
            // clamp to the last real line, not the phantom one.
            let last = buffer.content_line_count().saturating_sub(1);
            let start_line = cursor.line;
            let end_line = start_line.saturating_add(count.saturating_sub(1)).min(last);
            Ok(ProtoRange::new(
                Position::new(start_line, 0),
                Position::new(end_line, line_byte_len(buffer, end_line)),
            ))
        }
        Range::Selection => {
            let sel = document.selections().primary();
            let (a, b) = ordered(sel.anchor, sel.head);
            match sel.visual {
                Some(lattice_protocol::selection::VisualMode::Linewise) => {
                    // Linewise visual covers complete lines from anchor's
                    // line to head's line, regardless of byte offsets.
                    let buffer = document.buffer();
                    let start = Position::new(a.line, 0);
                    let end = Position::new(b.line, line_byte_len(buffer, b.line));
                    Ok(ProtoRange::new(start, end))
                }
                Some(lattice_protocol::selection::VisualMode::Charwise) | None => {
                    // Charwise visual: half-open `[a, b)` -- but vim treats
                    // visual ranges as INCLUSIVE of the head, so we extend
                    // the end past the head's whole character (one byte
                    // would cut a multi-byte `é` in half, and the edit's
                    // char-boundary snap would then delete none of it),
                    // clamped to line length.
                    Ok(ProtoRange::new(a, past_head(document.buffer(), b)))
                }
                Some(lattice_protocol::selection::VisualMode::Blockwise) => {
                    // Reached by an operator that collapses a block to one
                    // span (`blockwise_per_row: false`: `>`, `gU`, the LLM
                    // ask) and by a non-operator resolving a selection while
                    // Visual is Blockwise. One contiguous range anchor..head,
                    // no per-row semantics -- and, as charwise, inclusive of
                    // the head's character: the caret's cell is selected.
                    Ok(ProtoRange::new(a, past_head(document.buffer(), b)))
                }
            }
        }
        // A `:` line's range, already resolved to concrete lines by the
        // front-end that read it (the host knows the marks, the last
        // search and the selection; this crate does not). Whole lines.
        Range::Span {
            start: crate::range::RangeBound::Line(a),
            end: crate::range::RangeBound::Line(b),
        } => {
            let buffer = document.buffer();
            let last = buffer.content_line_count().saturating_sub(1);
            let (first, end_line) = ((*a).min(*b).min(last), (*a).max(*b).min(last));
            Ok(ProtoRange::new(
                Position::new(first, 0),
                Position::new(end_line, line_byte_len(buffer, end_line)),
            ))
        }
        Range::Span { .. } => Err(CommandError::InvalidArgs(
            "a symbolic range must be resolved to lines before it is dispatched",
        )),
        Range::Custom(_) => Err(CommandError::InvalidArgs(
            "Custom ranges are not resolved yet",
        )),
    }
}

/// Turn an operator's `(cursor, motion-target)` pair into the byte range
/// the operator acts on, honouring vim's exclusive/inclusive motion
/// distinction. Ranges are half-open `[start, end)`.
///
/// - **Exclusive** motions (`w`, `b`, `0`, ...) delete up to but not
///   including the target: `[min, max)`.
/// - **Inclusive** motions (`e`, `f`, `t`, `$`, `%`, ...) also cover the
///   character at the far end of the range. Vim's rule (`:h exclusive`) is
///   about the buffer, not about the direction of travel: "the last character
///   towards the end of the buffer" is included. So a FORWARD inclusive motion
///   extends one character past the target (`de` deletes through the last
///   letter of the word), and a BACKWARD one extends one character past the
///   CURSOR — the range is `[target, cursor + 1)`.
///
/// VM.3b fixed the backward half, which used to read `[target, cursor)` — the
/// exclusive answer wearing the inclusive branch. Nothing noticed because its
/// only users were `F` and `T`, which vim calls exclusive and which were
/// registered here as inclusive: two compensating errors that produced the
/// right range for the wrong reason, and the wrong range the moment a
/// genuinely-inclusive bidirectional motion arrived. `d%` from the CLOSING
/// bracket deleted `(abc` and left the `)` behind. `F` / `T` are registered
/// `exclusive: true` now, so their ranges are bit-identical and say why.
///
/// VM.3L: returns whether the range is LINEWISE too, which the operator reads
/// as `OperatorContext::linewise` (whole lines, a `V` register).
fn motion_to_range(
    buffer: &lattice_core::Buffer,
    from: Position,
    to: Position,
    exclusive: bool,
    linewise: bool,
) -> (ProtoRange, bool) {
    // A linewise motion (`j` / `k` / `gg` / `G`) acts on whole lines, from the
    // lower line to the higher whichever way it moved. The range has the shape
    // `Range::CurrentLine` resolves to, so every operator's existing linewise
    // handling (`extend_linewise_range`, the `V` register) applies unchanged.
    if linewise {
        let (a, b) = ordered(from, to);
        return (
            ProtoRange::new(
                Position::new(a.line, 0),
                Position::new(b.line, line_byte_len(buffer, b.line)),
            ),
            true,
        );
    }
    if exclusive || to == from {
        let (a, b) = ordered(from, to);
        // `:h exclusive-linewise`. An exclusive motion whose end lands in
        // column 1 of a later line covers nothing on that line, so:
        if exclusive && b.byte == 0 && b.line > a.line {
            let last = b.line - 1;
            let last_end = Position::new(last, line_byte_len(buffer, last));
            // "...and the start of the motion was at or before the first
            // non-blank in the line, the motion becomes linewise" — `d}` from
            // the start of a paragraph deletes its lines, not the blank after.
            if a.byte <= first_non_blank_byte(buffer, a.line) {
                return (ProtoRange::new(Position::new(a.line, 0), last_end), true);
            }
            // "...the end of the motion is moved to the end of the previous line
            // and the motion becomes inclusive" — `d}` / `dzj` from mid-line
            // keep that line's newline.
            return (ProtoRange::new(a, last_end), false);
        }
        return (ProtoRange::new(a, b), false);
    }
    if to > from {
        // Forward inclusive: cover the character under the target.
        (ProtoRange::new(from, advance_one_char(buffer, to)), false)
    } else {
        // Backward inclusive: the target is the range start, and the far end
        // is the character under the ORIGINAL cursor — included, because that
        // is what inclusive means.
        (ProtoRange::new(to, advance_one_char(buffer, from)), false)
    }
}

/// VM.3L: byte column of the first non-blank character on `line` (the line's
/// length when it's blank), for `:h exclusive-linewise`.
fn first_non_blank_byte(buffer: &lattice_core::Buffer, line: u32) -> u32 {
    let text = buffer.line(line).unwrap_or_default();
    let text = text.trim_end_matches('\n');
    text.bytes()
        .position(|b| b != b' ' && b != b'\t')
        .unwrap_or(text.len()) as u32
}

/// Byte position one UTF-8 character past `pos`, clamped to the buffer
/// end. `pos` is assumed to be a char boundary (motion targets always
/// are); a target at end-of-buffer returns `pos` unchanged.
///
/// **Never steps over a line break.** An inclusive motion covers "the
/// character under the target", and a newline is not a character on that
/// line — it is the line's boundary. vim agrees: no inclusive *charwise*
/// operator swallows the line break, which is why `d$` empties a line and
/// leaves it there while `dd` removes the line entirely. They are different
/// operations and the newline is the whole difference.
///
/// Without this clamp `D` and `C` deleted the break and pulled the next line
/// up into the current one — `motion:line-end` targets one byte PAST the last
/// character, so the inclusive adjustment landed on the `\n` and took it. The
/// bug was reachable from any inclusive motion whose target is the end of a
/// line, not just `$`; fixing it here rather than in `motion_line_end` covers
/// `e`, `f` and `t` on a line's last character by the same rule.
fn advance_one_char(buffer: &lattice_core::Buffer, pos: Position) -> Position {
    let Ok(idx) = buffer.position_to_byte(pos) else {
        return pos;
    };
    let text = buffer.as_string();
    let next = text.get(idx..).and_then(|s| s.chars().next());
    // The clamp. `\r` too: on a CRLF buffer the break is two characters and
    // stepping onto the `\r` would split it, leaving a stray carriage return
    // welded to the next line.
    if matches!(next, Some('\n') | Some('\r') | None) {
        return pos;
    }
    let step = next.map(|c| c.len_utf8()).unwrap_or(0);
    if step == 0 {
        return pos;
    }
    buffer.byte_to_position(idx + step).unwrap_or(pos)
}

fn ordered(a: Position, b: Position) -> (Position, Position) {
    if a <= b { (a, b) } else { (b, a) }
}

fn line_byte_len(buffer: &lattice_core::Buffer, line: u32) -> u32 {
    let s = buffer.as_string();
    let lines: Vec<&str> = s.split_inclusive('\n').collect();
    lines
        .get(line as usize)
        .map(|l| l.trim_end_matches('\n').len() as u32)
        .unwrap_or(0)
}

/// The position just past the character at `head`, clamped to its line: where
/// a visual selection ending at `head` ends, since vim's visual ranges include
/// the head. Past the whole character, not one byte, so a multi-byte `é` is not
/// cut in half (an edit's char-boundary snap would then delete none of it).
fn past_head(buffer: &lattice_core::Buffer, head: Position) -> Position {
    let line_len = line_byte_len(buffer, head.line);
    let head_len = buffer
        .line(head.line)
        .and_then(|line| line.get(head.byte as usize..)?.chars().next())
        .map_or(1, |c| c.len_utf8() as u32);
    Position::new(head.line, (head.byte + head_len).min(line_len))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use std::sync::Arc;

    use super::*;
    use crate::CancellationToken;
    use crate::app_effect::AppEffect;
    use crate::registry::ActionSpec;

    /// Slice 8.i.0 wiring: a `CommandKind::Action` registry entry
    /// flows through `execute()` and surfaces the spec's
    /// `Effect::AppAction(...)` payload. The carrier exists; later
    /// slices populate it from the per-mode keymap modules as the
    /// `bind_legacy` bridge retires.
    #[test]
    fn execute_routes_action_kind_to_action_spec() {
        let mut registry = CommandRegistry::new();
        let id = registry.register_action(
            "test:quit-action",
            "smoke variant for slice 8.i.0",
            ActionSpec {
                apply: Arc::new(|_ctx| Ok(Effect::AppAction(AppEffect::Quit))),
                args_schema: vec![],
            },
        );

        let mut doc = lattice_core::Document::empty();
        let inv = CommandInvocation::of(id);
        let eff = execute(
            &registry,
            &mut doc,
            lattice_core::BufferId(0),
            Position::ZERO,
            inv,
            &CancellationToken::never(),
        )
        .unwrap();
        match eff {
            Effect::AppAction(AppEffect::Quit) => {}
            other => panic!("expected Effect::AppAction(Quit), got {other:?}"),
        }
    }

    /// MR.2: an ex-command sees the buffer its `:` line was submitted
    /// from — the same id the Action arm beside it receives, from the
    /// same parameter.
    ///
    /// Asserted through `execute` rather than by building a context by
    /// hand: the fact was *available* here all along and simply not
    /// forwarded, so the only thing worth pinning is the forwarding. A
    /// test that constructed the context itself would pass on the broken
    /// version too.
    ///
    /// Non-zero on purpose: `BufferId::default()` is 0, so a wiring that
    /// dropped the value and defaulted it would still match.
    #[test]
    fn an_ex_command_sees_the_buffer_it_was_invoked_from() {
        let seen: Arc<std::sync::Mutex<Option<lattice_core::BufferId>>> =
            Arc::new(std::sync::Mutex::new(None));

        let mut registry = CommandRegistry::new();
        let id = registry.register_ex_command(
            "test:which-buffer",
            "records the buffer it fired in",
            crate::registry::ExCommandSpec {
                latency_class: crate::command::LatencyClass::Reflex,
                accepts_bang: false,
                accepts_range: false,
                parse_args: Arc::new(|_line, _bang| Ok(crate::args::Args::None)),
                apply: {
                    let seen = seen.clone();
                    Arc::new(move |ctx| {
                        *seen.lock().unwrap() = Some(ctx.buffer_id);
                        Ok(Effect::None)
                    })
                },
                args_schema: vec![],
                surface_form: crate::registry::SurfaceForm::Keyword,
            },
        );

        let mut doc = lattice_core::Document::empty();
        execute(
            &registry,
            &mut doc,
            lattice_core::BufferId(42),
            Position::ZERO,
            CommandInvocation::of(id.0),
            &CancellationToken::never(),
        )
        .unwrap();

        assert_eq!(
            *seen.lock().unwrap(),
            Some(lattice_core::BufferId(42)),
            "the ex-command must be told which buffer it ran in"
        );
    }

    /// `require_action`'s kind-mismatch path: dispatching a motion
    /// id through the `Action` branch (impossible in normal flow,
    /// but the helper is shared) errors with the labeled mismatch
    /// rather than panicking.
    #[test]
    fn action_branch_rejects_non_action_entries() {
        let mut registry = CommandRegistry::new();
        let _ = crate::builtins::populate(&mut registry);
        // Look up a known motion id; pretend-route it through the
        // action helper directly to confirm the require_action
        // gate behaves.
        let motion_id = registry.id_by_name("motion:word-forward").unwrap();
        let entry = registry.entry(motion_id).unwrap();
        let err = crate::registry::require_action(entry).expect_err("motion entry must reject");
        assert!(
            matches!(
                err,
                crate::error::CommandError::KindMismatch { expected, actual }
                    if expected == "action" && actual == "motion"
            ),
            "unexpected error: {err:?}"
        );
    }

    /// `cw` follows vim's rule (`:help cw`): in a word it changes to the
    /// word's end and keeps the space after it; on a word's last character it
    /// changes that character; a count reaches the end of the Nth word; on a
    /// blank it reaches the next word, as `dw` does. `cW` takes WORDs.
    #[test]
    fn change_word_stops_at_the_end_of_the_word() {
        let mut registry = CommandRegistry::new();
        let b = crate::builtins::populate(&mut registry);
        let cases = [
            ("hello world", 0, 1, false, " world"),
            ("hello world", 2, 1, false, "he world"),
            ("hello world", 4, 1, false, "hell world"),
            ("one two three", 0, 2, false, " three"),
            ("a  b", 1, 1, false, "ab"),
            ("foo.bar baz", 0, 1, false, ".bar baz"),
            ("foo.bar baz", 0, 1, true, " baz"),
        ];
        for (text, byte, count, big, want) in cases {
            let mut doc = lattice_core::Document::from_text(text);
            let motion = if big {
                b.big_word_forward
            } else {
                b.word_forward
            };
            let inv = CommandInvocation::of(b.change.0)
                .with_count(crate::command::Count(count))
                .with_target(Target::Motion(motion, crate::args::Args::None));
            execute(
                &registry,
                &mut doc,
                lattice_core::BufferId(0),
                Position::new(0, byte),
                inv,
                &CancellationToken::never(),
            )
            .unwrap();
            assert_eq!(
                doc.text(),
                want,
                "c{count}{} at byte {byte} of {text:?}",
                if big { "W" } else { "w" }
            );
        }
    }

    /// Visual-foundation slice: a *bare* text object (no operator)
    /// must set the selection to the object's span rather than
    /// no-op. This is what drives Visual mode's `viw` / `vaw` /
    /// `vaf`. The object returns a half-open `[start, end)`; the
    /// resulting charwise selection is inclusive of the head, so
    /// the head lands one byte before `end` and a later operator
    /// re-extends via `resolve_grammar_range(Range::Selection)`.
    #[test]
    fn bare_text_object_sets_selection_to_object_span() {
        let mut registry = CommandRegistry::new();
        let builtins = crate::builtins::populate(&mut registry);
        let mut doc = lattice_core::Document::from_text("foo bar baz");
        // Cursor on the `b` of "bar" (line 0, byte 4).
        let cursor = Position::new(0, 4);
        let inv = CommandInvocation::of(builtins.inner_word.0);
        let eff = execute(
            &registry,
            &mut doc,
            lattice_core::BufferId(0),
            cursor,
            inv,
            &CancellationToken::never(),
        )
        .unwrap();
        match eff {
            Effect::SelectionChange(set) => {
                let p = set.primary();
                // inner-word "bar" = bytes [4, 7); charwise head = 6.
                assert_eq!(p.anchor, Position::new(0, 4), "anchor at word start");
                assert_eq!(p.head, Position::new(0, 6), "head one byte before end");
                assert!(
                    p.visual.is_none(),
                    "bare object leaves the kind to the host"
                );
            }
            other => panic!("expected Effect::SelectionChange, got {other:?}"),
        }
    }

    /// TSM.1: a motion's `apply` can read `ctx.scope_resolver` and call
    /// `scope_toward` -- proving the env threads through
    /// `execute_with_env` -> `execute_motion` -> `MotionContext` exactly
    /// like the existing tree-sitter text-object seam
    /// (`bare_text_object_sets_selection_to_object_span` above / N.1.4b).
    #[test]
    fn motion_context_carries_scope_resolver() {
        use crate::registry::{NavBoundary, NavDir, ScopeResolver};

        struct FixedResolver;
        impl ScopeResolver for FixedResolver {
            fn scope_at(
                &self,
                _l: u32,
                _c: u32,
                _s: &str,
            ) -> Option<lattice_protocol::position::Range> {
                None
            }
            fn scope_toward(
                &self,
                _l: u32,
                _c: u32,
                _s: &str,
                _d: NavDir,
                _b: NavBoundary,
                _n: u32,
            ) -> Option<lattice_protocol::Position> {
                Some(lattice_protocol::Position::new(7, 0))
            }
        }

        // A motion whose apply forwards to the resolver and returns its target.
        let mut registry = CommandRegistry::new();
        let m = registry.register_motion(
            "motion:test-nav",
            "test",
            crate::registry::MotionSpec {
                curswant: crate::registry::CurswantEffect::default(),
                jump: false,
                exclusive: true,
                args_schema: Vec::new(),
                apply: Arc::new(|ctx| {
                    let p = ctx
                        .scope_resolver
                        .and_then(|r| {
                            r.scope_toward(
                                ctx.from.line,
                                ctx.from.byte,
                                "function.outer",
                                NavDir::Forward,
                                NavBoundary::Start,
                                1,
                            )
                        })
                        .unwrap_or(ctx.from);
                    Ok(crate::registry::MotionResult {
                        curswant: None,
                        target: p,
                        linewise: false,
                        exclusive: None,
                        notice: None,
                    })
                }),
            },
        );

        let mut doc = lattice_core::Document::from_text("fn a() {}\n");
        let resolver = FixedResolver;
        let env = crate::registry::GrammarEnv {
            scope_resolver: Some(&resolver),
            comment_syntax: None,
            syntax: None,
            ..Default::default()
        };
        let eff = execute_with_env(
            &registry,
            &mut doc,
            lattice_core::BufferId(0),
            Position::ZERO,
            CommandInvocation::of(m.0),
            &CancellationToken::never(),
            env,
        )
        .unwrap();
        // The motion resolved to row 7 via the resolver.
        match eff {
            Effect::CursorMove(pos) => {
                assert_eq!(pos.line, 7);
            }
            other => panic!("expected CursorMove, got {other:?}"),
        }
    }
}

/// OS.2: the region reaches an action's context, and only when there is one.
///
/// Asserted through `execute_with_env` rather than by building an
/// `ActionContext` by hand — a hand-built context proves the struct has a
/// field, not that the dispatch path fills it, and "the seam exists but nothing
/// populates it" is the failure this whole plan keeps rediscovering (OT.4 on
/// `syntax`, OC.10 on `ex-command-context`).
#[cfg(test)]
mod os2_tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use std::sync::Arc;
    use std::sync::Mutex;

    use super::*;
    use crate::CancellationToken;
    use crate::app_effect::AppEffect;
    use crate::registry::ActionSpec;
    use lattice_protocol::position::Range;

    /// Register a probe action that records the selection its context carried.
    fn seen_selection(env: crate::registry::GrammarEnv<'_>) -> Option<Range> {
        let seen: Arc<Mutex<Option<Option<Range>>>> = Arc::new(Mutex::new(None));
        let sink = Arc::clone(&seen);
        let mut registry = CommandRegistry::new();
        let id = registry.register_action(
            "test:os2-probe",
            "records ActionContext::selection",
            ActionSpec {
                apply: Arc::new(move |ctx| {
                    *sink.lock().unwrap() = Some(ctx.selection);
                    Ok(Effect::AppAction(AppEffect::Quit))
                }),
                args_schema: vec![],
            },
        );
        let mut doc = lattice_core::Document::from_text("one\ntwo\nthree\nfour\nfive\n");
        execute_with_env(
            &registry,
            &mut doc,
            lattice_core::BufferId(0),
            Position::ZERO,
            CommandInvocation::of(id),
            &CancellationToken::never(),
            env,
        )
        .unwrap();

        seen.lock().unwrap().expect("probe action ran")
    }

    /// Normal mode: no region. A guest must be able to tell "act on the
    /// selection" from "act at the cursor", so a collapsed caret reported as a
    /// region would make every Normal action look like it had one.
    #[test]
    fn a_normal_mode_action_sees_no_selection() {
        assert!(seen_selection(crate::registry::GrammarEnv::default()).is_none());
    }

    /// Visual: whatever the host resolved arrives intact, both endpoints.
    #[test]
    fn a_visual_action_sees_the_region_the_host_resolved() {
        let region = Range::new(Position::new(1, 0), Position::new(3, 5));
        let env = crate::registry::GrammarEnv {
            selection: Some(region),
            ..Default::default()
        };
        let seen = seen_selection(env).expect("region carried to the action");
        assert_eq!((seen.start.line, seen.start.byte), (1, 0));
        assert_eq!((seen.end.line, seen.end.byte), (3, 5));
    }

    // ── VM.3L: linewise motion ranges and `:h exclusive-linewise` ──────────

    fn range_of(
        text: &str,
        from: Position,
        to: Position,
        exclusive: bool,
        linewise: bool,
    ) -> (ProtoRange, bool) {
        let buffer = lattice_core::Buffer::from_text(text);
        motion_to_range(&buffer, from, to, exclusive, linewise)
    }

    const PARA: &str = "  one a\n  two b\n\n  four d\n";

    /// A linewise motion covers whole lines, lower to higher, either way.
    #[test]
    fn a_linewise_motion_covers_whole_lines_either_direction() {
        let whole = ProtoRange::new(Position::new(0, 0), Position::new(1, 7));
        assert_eq!(
            range_of(PARA, Position::new(0, 4), Position::new(1, 4), false, true),
            (whole, true)
        );
        assert_eq!(
            range_of(PARA, Position::new(1, 4), Position::new(0, 4), false, true),
            (whole, true)
        );
    }

    /// vim: `d}` from 1,1 deletes lines 1–2 linewise (the motion starts at or
    /// before the first non-blank, so it becomes linewise).
    #[test]
    fn exclusive_to_column_one_from_the_line_start_becomes_linewise() {
        assert_eq!(
            range_of(PARA, Position::new(0, 0), Position::new(2, 0), true, false),
            (
                ProtoRange::new(Position::new(0, 0), Position::new(1, 7)),
                true
            )
        );
    }

    /// vim: `d}` from 1,5 deletes `e a\n  two b` charwise, keeping line 2's
    /// newline (the end moves to the end of the previous line).
    #[test]
    fn exclusive_to_column_one_from_mid_line_ends_at_the_previous_line_end() {
        assert_eq!(
            range_of(PARA, Position::new(0, 4), Position::new(2, 0), true, false),
            (
                ProtoRange::new(Position::new(0, 4), Position::new(1, 7)),
                false
            )
        );
    }

    /// Neither rule touches an exclusive motion that doesn't end in column 1.
    #[test]
    fn an_exclusive_motion_ending_mid_line_is_unchanged() {
        assert_eq!(
            range_of(PARA, Position::new(0, 4), Position::new(1, 2), true, false),
            (
                ProtoRange::new(Position::new(0, 4), Position::new(1, 2)),
                false
            )
        );
    }
}
