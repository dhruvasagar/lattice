//! `claude-code-mode` — the minor mode layered on the IDE terminal buffer.
//!
//! I1 registers it as a Manual-activation marker mode (no per-buffer
//! resources). In I5 it becomes the minor mode `:claude` activates on the
//! `BufferKind::Terminal` buffer running the agent: its `on_activate` will
//! ensure the server is running, contribute the headerline status row, and
//! own the diff affordances (design §3). The `-mode` suffix matches the
//! `ModeRegistry` naming convention (enforced at registration).

use lattice_mode::registry::ModeRegistry;
use lattice_mode::{
    ActivationPolicy, Keymap, LifecycleFuture, Mode, ModeContext, ModeId, ModeKind,
};

use crate::mcp::server::ClaudeCodeServerHandle;

/// The Claude Code IDE minor mode.
pub struct ClaudeCodeMode;

impl ClaudeCodeMode {
    /// The mode id (`claude-code-mode`).
    pub fn mode_id() -> ModeId {
        ModeId::new("claude-code-mode")
    }
}

/// I7: per-activation Guard. While `claude-code-mode` is active on a buffer,
/// that buffer shows the `claude-code` modeline status segment; the Guard's
/// `Drop` (on deactivate / buffer close) unregisters it so the segment clears.
/// `None` when the server handle wasn't available at activation (e.g. tests
/// without the service) — then the Guard is an inert no-op.
pub struct ClaudeCodeStatusGuard {
    inner: Option<(ClaudeCodeServerHandle, lattice_core::BufferId)>,
}

impl Drop for ClaudeCodeStatusGuard {
    fn drop(&mut self) {
        if let Some((handle, buffer)) = &self.inner {
            handle.unregister_status_buffer(*buffer);
        }
    }
}

impl Mode for ClaudeCodeMode {
    type Guard = ClaudeCodeStatusGuard;

    fn id(&self) -> ModeId {
        Self::mode_id()
    }

    fn kind(&self) -> ModeKind {
        ModeKind::Minor
    }

    /// Manual — activated explicitly by `:claude` (I5) on the agent terminal.
    fn activation_policy(&self) -> ActivationPolicy {
        ActivationPolicy::Manual
    }

    /// The `<C-g>` interrupt; see [`claude_code_keymap_entries`].
    fn keymap(&self) -> Keymap {
        Keymap::from_entries(claude_code_keymap_entries())
    }

    /// I7: register this buffer to show the IDE status segment. The server
    /// handle is a boot service; absent it (tests), the mode degrades to a
    /// no-op Guard. The status content itself is published off-thread by the
    /// crate's status publisher (`crate::mcp::status`).
    fn on_activate(&self, ctx: ModeContext) -> LifecycleFuture<'_, ClaudeCodeStatusGuard> {
        Box::pin(async move {
            // Register the `claude-code` modeline descriptor (idempotent,
            // last-write-wins). Done here, not at install, because the host
            // registers the `ModelineServiceHandle` after the Phase-B install
            // list runs — by activation time (runtime) it is present.
            if let Some(svc) = ctx.service::<lattice_mode::ModelineServiceHandle>() {
                crate::mcp::status::register_status_descriptor(&svc);
            }
            let buffer = lattice_core::BufferId(ctx.buffer_id().0 as u32);
            let inner = ctx.service::<ClaudeCodeServerHandle>().map(|handle| {
                handle.register_status_buffer(buffer);
                ((*handle).clone(), buffer)
            });
            Ok(ClaudeCodeStatusGuard { inner })
        })
    }
}

/// The `claude-code-mode` keymap entries, live only in buffers where the
/// mode is active.
///
/// The interrupt is `<C-g>`, the editor's cancel: it interrupts the agent
/// and then falls through to the ordinary cancel, so it still stops
/// whatever else is running. The agent's turn cannot join the
/// foreground-cancel set instead, because that set is global and a `<C-g>`
/// in another buffer would interrupt the agent too. Not a bare `<C-c>`: the
/// keymap resolves a bound chord at once even when longer chords start with
/// it, so it would hide every global `<C-c>…` chord (magit's `<C-c>g`) in
/// the `:claude` buffer. It binds in `Normal`, so it fires in
/// Normal-in-terminal; in Terminal-Insert every key, `<C-c>` included,
/// reaches the agent's terminal. An unregistered `cmd` name is dropped at
/// boot with a `warn!`, never a panic.
fn claude_code_keymap_entries() -> &'static [lattice_mode::KeymapEntry] {
    use std::sync::OnceLock;
    static ENTRIES: OnceLock<Vec<lattice_mode::KeymapEntry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        vec![lattice_mode::keymap_entry! {
            mode: Normal, chord: "<C-g>",
            doc: "Interrupt the running Claude agent (sends <Esc> to the terminal), then cancel",
            cmd: Some("claude-interrupt"),
            fall_through: true
        }]
    })
}

/// Register `claude-code-mode` against `registry`. Called from editor boot.
pub fn register_claude_code_modes(registry: &mut ModeRegistry) {
    registry
        .register(ClaudeCodeMode)
        .expect("claude-code-mode register");
}

#[cfg(test)]
mod keymap_tests {
    use super::claude_code_keymap_entries;

    /// The mode binds exactly `<C-g>` (Normal) → the `claude-interrupt`
    /// ex-command, falling through to the ordinary cancel. Catches a chord
    /// swap, a name drift, a lost fall-through, or an extra/dropped binding.
    #[test]
    fn ctrl_g_interrupts_claude_then_cancels() {
        let rows: Vec<(&str, Option<&str>, bool)> = claude_code_keymap_entries()
            .iter()
            .map(|e| (e.chord, e.command, e.fall_through))
            .collect();
        assert_eq!(rows, vec![("<C-g>", Some("claude-interrupt"), true)]);
    }
}
