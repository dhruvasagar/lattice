//! `spawn` — fork a child process under a fresh pseudo-tty.
//! Returns the [`PtyHandle`] (writer + resize) and the
//! published `Arc<ArcSwap<TerminalSnapshot>>` cell the
//! renderer reads from. [`default_shell`] picks the program
//! when the user names none.

use std::path::PathBuf;
use std::sync::Arc;

use arc_swap::ArcSwap;
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use thiserror::Error;

use crate::handle::PtyHandle;
use crate::reader::{SharedTerm, spawn_reader};
use crate::snapshot::TerminalSnapshot;

/// Inputs to [`spawn`].
#[derive(Debug, Clone)]
pub struct SpawnConfig {
    /// Path of the program to exec (e.g. `/usr/bin/zsh`,
    /// `/bin/sh`, `cargo`).
    pub program: String,
    /// Arguments for the program (excluding argv[0]).
    pub args: Vec<String>,
    /// Spawn working directory. `None` = inherit parent's cwd.
    pub cwd: Option<PathBuf>,
    /// I5: extra environment variables to inject into the child, in addition to
    /// the inherited parent environment. Applied as `CommandBuilder::env(k, v)`
    /// per pair. Empty for an ordinary `:terminal`; the Claude Code IDE launch
    /// (`:claude`) injects `CLAUDE_CODE_SSE_PORT` + `ENABLE_IDE_INTEGRATION` so
    /// the spawned agent connects back to this editor's IDE server.
    pub env: Vec<(String, String)>,
    /// Initial PTY size (rows, cols).
    pub rows: u16,
    pub cols: u16,
    /// T3 (2026-05-25): scrollback ring capacity in lines. `0`
    /// disables scrollback. Caller resolves the
    /// `terminal.scrollback-lines` typed option and passes the
    /// result here.
    pub scrollback_lines: u32,
    /// Optional repaint notifier — fired by the reader task
    /// after every published snapshot. Event-driven renderers
    /// (GPUI) need this wake to know terminal output has
    /// arrived; per-tick renderers (TUI) observe the publish
    /// on their next tick and don't strictly need it. Wired by
    /// the host from `Editor::paint_request` so terminal output
    /// drives the same bridge the highlights worker uses.
    pub paint_request: Option<Arc<tokio::sync::Notify>>,
}

#[derive(Debug, Error)]
pub enum SpawnError {
    #[error("pty open failed: {0}")]
    OpenPty(String),
    #[error("child spawn failed: {0}")]
    SpawnChild(String),
    #[error("take writer failed: {0}")]
    TakeWriter(String),
    #[error("clone reader failed: {0}")]
    CloneReader(String),
}

/// Successful spawn handles.
pub struct SpawnHandles {
    pub pty: PtyHandle,
    pub snapshot: Arc<ArcSwap<TerminalSnapshot>>,
    /// T3 (2026-05-25): shared handle to the alacritty `Term`
    /// the reader task drives. Dispatch-side actions (scroll,
    /// resize) lock the inner Mutex; the reader holds an Arc to
    /// the same `Term`. Cheap to clone.
    pub term: SharedTerm,
    /// 2026-05-25: handle to the spawned child the
    /// `TerminalBuffer::Drop` uses to force the shell to exit
    /// on buffer teardown. Without this, the master-side
    /// reader fd (cloned via `try_clone_reader`) keeps the
    /// PTY open even after `PtyHandle` drops — the child
    /// never sees SIGHUP, the reader's blocking `read()`
    /// never returns, and the editor freezes on `:q`. Calling
    /// `killer.kill()` sends SIGKILL to the child; once it
    /// exits, the reader's `read()` returns 0 (EOF), the
    /// spawn_blocking task exits cleanly.
    pub child_killer: Box<dyn portable_pty::ChildKiller + Send + Sync>,
    /// 2026-05-25: child PID captured at spawn so Drop can
    /// follow the portable_pty SIGHUP with a SIGKILL fallback
    /// (`libc::kill(pid, SIGKILL)` on Unix). Some shells /
    /// environments don't exit on SIGHUP reliably; SIGKILL is
    /// the guaranteed wake for the reader's blocking read().
    /// `None` when the platform doesn't expose the PID (Windows
    /// ConPTY).
    pub child_pid: Option<u32>,
}

/// The shell a terminal runs when no command is given.
///
/// `SHELL` if it is set, or else `/bin/sh`. Windows usually has no
/// `SHELL` and no `/bin/sh`, so there the fallback is `%ComSpec%`,
/// then `cmd.exe`, as in `portable-pty`'s own default.
pub fn default_shell() -> String {
    shell_from(cfg!(windows), |name| std::env::var(name).ok())
}

/// [`default_shell`] for a platform and an environment, so the rules
/// for both platforms can be tested on either. An empty variable
/// counts as unset. On Windows so does a `SHELL` that starts with `/`:
/// it is a path for Unix-like tools, such as `/usr/bin/bash`, which
/// Windows cannot start.
fn shell_from(windows: bool, var: impl Fn(&str) -> Option<String>) -> String {
    let set = |name| var(name).filter(|value| !value.is_empty());
    let shell = set("SHELL").filter(|shell| !(windows && shell.starts_with('/')));
    if windows {
        shell
            .or_else(|| set("ComSpec"))
            .unwrap_or_else(|| "cmd.exe".to_string())
    } else {
        shell.unwrap_or_else(|| "/bin/sh".to_string())
    }
}

/// Spawn a child under a PTY. Returns:
/// - `PtyHandle` for writing keystrokes + resizing.
/// - `Arc<ArcSwap<TerminalSnapshot>>` for the renderer to
///   `.load()` each frame.
/// - `SharedTerm` for scrolling, resizing and searching the grid.
/// - What the owner needs to end the child. The reader thread is
///   detached, and ends once the child does.
pub fn spawn(config: SpawnConfig) -> Result<SpawnHandles, SpawnError> {
    let SpawnConfig {
        program,
        args,
        cwd,
        env,
        rows,
        cols,
        scrollback_lines,
        paint_request,
    } = config;

    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|e| SpawnError::OpenPty(e.to_string()))?;

    let mut cmd = CommandBuilder::new(&program);
    for arg in &args {
        cmd.arg(arg);
    }
    if let Some(cwd_path) = cwd {
        cmd.cwd(cwd_path);
    }
    // I5: inject extra environment on top of the inherited parent env.
    for (key, value) in &env {
        cmd.env(key, value);
    }

    // Spawn the child on the slave side of the pair.
    let child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|e| SpawnError::SpawnChild(e.to_string()))?;
    // 2026-05-25: capture the killer + PID BEFORE dropping the
    // Child handle so TerminalBuffer::Drop can force the shell
    // to exit on `:q` / `:bd!`. The reader-side fd (cloned via
    // `try_clone_reader` below) keeps the master PTY open
    // even after `PtyHandle` drops, so closing the master is
    // not enough to wake the reader's blocking `read()` — the
    // child has to actually exit. portable-pty's `kill()`
    // sends SIGHUP on Unix, which most shells respect, but
    // not all environments deliver it reliably (WSL2 quirks,
    // captured stty, child has SIGHUP trap). Drop sends both:
    // the portable_pty SIGHUP via the cloned killer AND a
    // libc::kill(pid, SIGKILL) as the guaranteed fallback.
    let child_killer = child.clone_killer();
    let child_pid = child.process_id();
    drop(child);
    // Drop the slave on the parent side immediately after
    // spawn — the child inherited its own copy via dup2.
    drop(pair.slave);

    // Pull the writer + reader sides out of the master.
    let writer = pair
        .master
        .take_writer()
        .map_err(|e| SpawnError::TakeWriter(e.to_string()))?;
    let reader = pair
        .master
        .try_clone_reader()
        .map_err(|e| SpawnError::CloneReader(e.to_string()))?;

    // Share the master writer between the input path (`PtyHandle::write`) and
    // the reader thread's VT-query responder, which writes DSR / DA / DECRQM /
    // colour replies back so query-driven TUIs (opentui / opencode) render
    // instead of blocking on a blank screen. One `Mutex` serialises the two.
    let writer: crate::handle::SharedPtyWriter =
        std::sync::Arc::new(parking_lot::Mutex::new(writer));
    let handle = PtyHandle::new(pair.master, writer.clone(), rows, cols);
    // `empty_sized` (not `empty`): the placeholder shown before the reader
    // thread processes the child's first output must match the REAL spawn
    // geometry — see its doc comment for the clipping regression a
    // hardcoded 24×80 placeholder caused.
    let snapshot = Arc::new(ArcSwap::from_pointee(TerminalSnapshot::empty_sized(
        rows, cols,
    )));
    let term = spawn_reader(
        reader,
        Arc::clone(&snapshot),
        rows,
        cols,
        scrollback_lines,
        paint_request,
        writer,
    );

    Ok(SpawnHandles {
        pty: handle,
        snapshot,
        term,
        child_killer,
        child_pid,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// The shell picked when only `vars` are set.
    fn picked(windows: bool, vars: &[(&str, &str)]) -> String {
        shell_from(windows, |name| {
            let (_, value) = vars.iter().find(|(n, _)| *n == name)?;
            Some((*value).to_string())
        })
    }

    #[test]
    fn unix_uses_shell_then_bin_sh() {
        assert_eq!(picked(false, &[("SHELL", "/usr/bin/zsh")]), "/usr/bin/zsh");
        assert_eq!(picked(false, &[("SHELL", "")]), "/bin/sh");
        assert_eq!(picked(false, &[("ComSpec", "cmd")]), "/bin/sh");
    }

    #[test]
    fn windows_uses_shell_then_comspec_then_cmd() {
        let comspec = ("ComSpec", r"C:\Windows\system32\cmd.exe");
        let shell = ("SHELL", r"C:\Program Files\Git\bin\bash.exe");
        assert_eq!(picked(true, &[shell, comspec]), shell.1);
        assert_eq!(picked(true, &[comspec]), comspec.1);
        assert_eq!(picked(true, &[("SHELL", ""), ("ComSpec", "")]), "cmd.exe");
        assert_eq!(picked(true, &[]), "cmd.exe");
    }

    #[test]
    fn windows_skips_a_unix_style_shell() {
        let shell = ("SHELL", "/usr/bin/bash");
        assert_eq!(picked(true, &[shell]), "cmd.exe");
        assert_eq!(picked(true, &[shell, ("ComSpec", "cmd")]), "cmd");
        assert_eq!(picked(false, &[shell]), "/usr/bin/bash");
    }

    /// With no usable `SHELL`, what is left starts and runs a command.
    /// `SHELL` is left out on purpose: the user's own shell would read
    /// their startup files and write to their history.
    #[test]
    fn the_fallback_shell_runs_a_command() {
        let program = shell_from(cfg!(windows), |name| {
            std::env::var(name).ok().filter(|_| name != "SHELL")
        });
        let mut handles = spawn(SpawnConfig {
            program: program.clone(),
            args: Vec::new(),
            cwd: None,
            env: vec![
                ("LATTICE_MARK".into(), "it-ran".into()),
                ("HISTFILE".into(), "/dev/null".into()),
            ],
            rows: 24,
            cols: 80,
            scrollback_lines: 0,
            paint_request: None,
        })
        .expect("the fallback shell starts");

        // `sh` expands the first form and `cmd.exe` the second. The value
        // is not in what is typed, so seeing it means the shell ran it.
        handles
            .pty
            .write(b"echo $LATTICE_MARK %LATTICE_MARK%\r")
            .expect("write to the shell");

        // A ceiling on a hang: a shell can start slowly through ConPTY.
        let deadline = Instant::now() + Duration::from_secs(30);
        let screen = loop {
            let snapshot = handles.snapshot.load();
            let screen: String = snapshot.cells.iter().map(|c| c.ch).collect();
            if screen.contains("it-ran") || Instant::now() > deadline {
                break screen;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let _ = handles.child_killer.kill();
        assert!(screen.contains("it-ran"), "{program} printed: {screen:?}");
    }
}
