//! Run a child process that a [`CancellationToken`] can stop (CG.6).
//!
//! Design: `docs/dev/architecture/cancellation.md` §9.3.
//!
//! `Command::output()` blocks until the child exits and hands back no
//! handle, so work started that way — git, cargo, grep, an external
//! formatter — cannot be stopped by anything: a superseded push runs to
//! the end, and so does one the user pressed `<C-g>` on. [`run_cancellable`]
//! is `output()` with a way out.
//!
//! Three things make the way out real rather than nominal:
//!
//! - **The child can lead its own process group** ([`ProcessGroup::Own`]),
//!   and a cancel then kills the whole group. A shell's grandchildren
//!   otherwise outlive it and keep its pipes open, which is exactly how
//!   compilation's re-run came to stream an old run's output into a new
//!   one. The same holds when the child exits first: whatever of its group
//!   still holds the pipes after [`LINGER`] is killed, so `server &` cannot
//!   keep a finished run waiting. [`ProcessGroup::Shared`] is for a child
//!   that may need the terminal — see its docs.
//! - **Output is drained on reader threads**, so a child that fills a pipe
//!   cannot wedge the wait loop that is watching the token; and a cancel
//!   does not wait for them, so a grandchild still holding a pipe cannot
//!   delay it either.
//! - **The token is polled**, every [`POLL`], from the thread that waits.
//!   That thread is the caller's — a blocking-pool thread in practice —
//!   so nothing new is spawned to watch.
//!
//! The kill goes through `kill(1)` / `taskkill`, not `libc::kill`: the
//! workspace denies `unsafe`, and one short-lived process per cancel is a
//! fair price for keeping it that way (the plugin host's process job made
//! the same trade first).

use std::io::{self, Read, Write};
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::Duration;

use lattice_protocol::CancellationToken;

/// How often a running child's token is checked. A cancel lands within
/// this; the cost is one atomic load and one `try_wait` per tick on a
/// thread that would otherwise be blocked anyway.
pub const POLL: Duration = Duration::from_millis(10);

/// Whether the child gets a process group of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessGroup {
    /// The child leads a new process group, and a cancel kills all of it —
    /// the shell and everything the shell started. The default for work
    /// that never talks to the terminal: builds, compilation, formatters.
    Own,
    /// The child stays in the editor's process group, and a cancel kills
    /// the child alone. For a child whose descendants may prompt on the
    /// terminal lattice was started from: `ssh` under `git push` asks for
    /// a key's passphrase there, and from a group of its own that read
    /// would suspend it (`SIGTTIN`) — a push that hangs silently instead
    /// of asking. A grandchild left behind by a cancel ends on its own
    /// (an `ssh` once its prompt is answered or its git is gone).
    Shared,
}

/// How [`run_cancellable`] ended.
#[derive(Debug)]
pub enum RunOutcome {
    /// The child exited on its own. Its status may still be a failure —
    /// that is the caller's to read, exactly as with `Command::output()`.
    Finished(Output),
    /// The token was cancelled first, and the child's process group was
    /// killed. Whatever it printed is discarded: a cancelled run has no
    /// result to report.
    Cancelled,
}

/// Run `command` to completion, or until `token` is cancelled; on cancel,
/// `group` decides what is killed.
///
/// `stdout` and `stderr` are captured, as `Command::output()` does.
/// `stdin` is `input` when given — written on its own thread, so a child
/// that only reads after writing cannot deadlock against it — and closed
/// otherwise: nothing here can answer a prompt, and a child waiting on one
/// would never finish.
///
/// A token cancelled before the call returns [`RunOutcome::Cancelled`]
/// without starting anything.
///
/// # Errors
///
/// When the child cannot be started, or waiting on it fails — the same
/// conditions `Command::output()` reports.
///
/// # Examples
///
/// ```
/// # #[cfg(unix)] {
/// use std::process::Command;
/// use lattice_core::process::{run_cancellable, ProcessGroup, RunOutcome};
/// use lattice_protocol::CancellationToken;
///
/// let mut echo = Command::new("echo");
/// echo.arg("hi");
/// match run_cancellable(echo, None, ProcessGroup::Own, &CancellationToken::new()).unwrap() {
///     RunOutcome::Finished(out) => assert_eq!(out.stdout, b"hi\n"),
///     RunOutcome::Cancelled => unreachable!("nothing cancelled it"),
/// }
/// # }
/// ```
pub fn run_cancellable(
    command: Command,
    input: Option<Vec<u8>>,
    group: ProcessGroup,
    token: &CancellationToken,
) -> io::Result<RunOutcome> {
    run_cancellable_capped(command, input, group, token, usize::MAX)
}

/// [`run_cancellable`], keeping at most `cap + 1` bytes of each of stdout and
/// stderr (LL.18). The pipes are still read to the end, so a child writing
/// more never blocks on a full pipe; what is past the cap is dropped as it
/// arrives, so memory stays bounded however much it writes. A stream longer
/// than `cap` comes back `cap + 1` bytes long, which is how the caller knows
/// it was cut.
///
/// # Errors
///
/// As [`run_cancellable`].
pub fn run_cancellable_capped(
    mut command: Command,
    input: Option<Vec<u8>>,
    group: ProcessGroup,
    token: &CancellationToken,
    cap: usize,
) -> io::Result<RunOutcome> {
    if token.is_cancelled() {
        return Ok(RunOutcome::Cancelled);
    }
    command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if group == ProcessGroup::Own {
        own_process_group(&mut command);
    }
    let mut child = command.spawn()?;
    // Held until this returns, by which time the child has been waited on.
    let _reap = (group == ProcessGroup::Own).then(|| reap_on_exit(child.id()));

    if let (Some(bytes), Some(mut stdin)) = (input, child.stdin.take()) {
        // A write error means the child closed its end early, which is its
        // business — the exit status says how it went.
        thread::spawn(move || {
            let _ = stdin.write_all(&bytes);
        });
    }
    let stdout = drain(child.stdout.take(), cap);
    let stderr = drain(child.stderr.take(), cap);

    loop {
        if token.is_cancelled() {
            match group {
                ProcessGroup::Own => kill_tree(&mut child),
                ProcessGroup::Shared => {
                    let _ = child.kill();
                }
            }
            let _ = child.wait();
            // The readers are NOT joined: a grandchild the kill did not
            // reach may still hold a pipe, and the cancel must not wait on
            // it. They end, and drop what they read, when the pipes close.
            drop((stdout, stderr));
            return Ok(RunOutcome::Cancelled);
        }
        if let Some(status) = child.try_wait()? {
            // The child is done, but something it started in the background
            // may still hold its pipes, and joining the readers would wait on
            // that for ever, deaf to the token.
            if !pipes_closed(&stdout, &stderr, group, child.id(), token) {
                drop((stdout, stderr));
                return Ok(RunOutcome::Cancelled);
            }
            return Ok(RunOutcome::Finished(Output {
                status,
                stdout: stdout.join().unwrap_or_default(),
                stderr: stderr.join().unwrap_or_default(),
            }));
        }
        thread::sleep(POLL);
    }
}

/// How long a finished child's pipes may stay open before what is left of
/// its own process group is killed: long enough for the last of its output
/// to drain, short enough that a stray `server &` does not hold the caller.
pub const LINGER: Duration = Duration::from_millis(200);

/// Wait for the readers of a child that has exited. Under
/// [`ProcessGroup::Own`] nothing the child started may outlive it, so a group
/// still holding the pipes after [`LINGER`] is killed. Either way the token is
/// still watched: `false` when it was cancelled first (and the group, if its
/// own, killed).
fn pipes_closed(
    stdout: &thread::JoinHandle<Vec<u8>>,
    stderr: &thread::JoinHandle<Vec<u8>>,
    group: ProcessGroup,
    pid: u32,
    token: &CancellationToken,
) -> bool {
    let deadline = std::time::Instant::now() + LINGER;
    let mut killed = false;
    while !(stdout.is_finished() && stderr.is_finished()) {
        if token.is_cancelled() {
            if group == ProcessGroup::Own {
                kill_process_tree(pid);
            }
            return false;
        }
        if group == ProcessGroup::Own && !killed && std::time::Instant::now() >= deadline {
            kill_process_tree(pid);
            killed = true;
        }
        thread::sleep(POLL);
    }
    true
}

/// Read a pipe to its end on its own thread.
fn drain(pipe: Option<impl Read + Send + 'static>, cap: usize) -> thread::JoinHandle<Vec<u8>> {
    let keep = cap.saturating_add(1);
    thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            let mut chunk = [0u8; 8192];
            loop {
                match pipe.read(&mut chunk) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let room = keep.saturating_sub(bytes.len());
                        bytes.extend_from_slice(&chunk[..n.min(room)]);
                    }
                }
            }
        }
        bytes
    })
}

/// Start the child as the leader of its own process group, so the whole
/// tree can be killed at once with [`kill_process_tree`]. A no-op off Unix,
/// where `taskkill /T` follows the tree without one.
///
/// Public for a child that outlives one call (LL.24: an MCP server over
/// stdio), which cannot go through [`run_cancellable`].
#[cfg(unix)]
pub fn own_process_group(command: &mut Command) {
    use std::os::unix::process::CommandExt as _;
    command.process_group(0);
}

#[cfg(not(unix))]
pub fn own_process_group(_command: &mut Command) {}

/// Kill process `pid` and everything it started: its process group on Unix
/// (so it must have been started with [`own_process_group`]), its tree on
/// Windows. Blocks for one short-lived `kill` / `taskkill`. Errors are
/// logged at `debug` and otherwise ignored: the process may already be gone.
pub fn kill_process_tree(pid: u32) {
    #[cfg(unix)]
    let tree = Command::new("kill")
        .args(["-KILL", "--", &format!("-{pid}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    #[cfg(windows)]
    let tree = Command::new("taskkill")
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    #[cfg(any(unix, windows))]
    if let Err(error) = tree {
        tracing::debug!(%error, "process-tree kill unavailable");
    }
    #[cfg(not(any(unix, windows)))]
    let _ = pid;
}

/// A process group to kill later, named by its leader's pid, for a caller
/// that does not hold the leader's [`Child`] (the leader is reaped by
/// someone else, so its pid can be reused by the time the kill runs).
///
/// A group id is a pid, and once the leader is reaped and the group empty,
/// that number can be given to an unrelated process that leads a group of
/// its own; `kill -- -pgid` would then kill it. So the leader's start time
/// is recorded here, and [`Self::kill`] skips the kill when a process with
/// that pid exists but started at a different time. A leader that is gone
/// with members left keeps the group id reserved, so killing it then is
/// safe. Linux only: elsewhere there is no cheap start time to read and the
/// group is killed as before.
#[derive(Debug)]
pub struct GroupKill {
    pid: u32,
    started: Option<u64>,
}

impl GroupKill {
    /// Remember `pid`'s group; call while the leader is known to be alive
    /// (right after spawning it).
    pub fn new(pid: u32) -> Self {
        Self {
            pid,
            started: start_time(pid),
        }
    }

    /// Kill the group with [`kill_process_tree`], unless its pid now
    /// belongs to another process.
    pub fn kill(&self) {
        if let Some(then) = self.started
            && start_time(self.pid).is_some_and(|now| now != then)
        {
            tracing::debug!(pid = self.pid, "process group id reused; not killing it");
            return;
        }
        kill_process_tree(self.pid);
    }
}

/// The process groups to kill when the editor exits.
///
/// A long-lived child (a language server, an MCP server, a compile run) is
/// owned by a task that may still be running when `main` returns, and nothing
/// on the way out drops it: runtimes on other threads are not shut down, so
/// `kill_on_drop` and `Drop`-based kills never fire, and the child is
/// re-parented to init with everything it started. A language server's
/// `cargo check` then loads the machine for minutes after the editor is gone.
///
/// So each such child, started as the leader of its own process group,
/// registers the group here when it starts ([`reap_on_exit`]), and the binary
/// calls [`reap_all_on_exit`] as it returns. A child whose owner reaps it
/// drops its registration, and is forgotten.
///
/// A `Reaper` value rather than only the static, so a test can reap its own
/// groups without killing those of the tests running beside it.
#[derive(Debug, Default)]
pub struct Reaper {
    groups: std::sync::Mutex<Vec<(u64, GroupKill)>>,
    next: std::sync::atomic::AtomicU64,
}

impl Reaper {
    /// An empty reaper.
    pub const fn new() -> Self {
        Self {
            groups: std::sync::Mutex::new(Vec::new()),
            next: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// Remember `pid`'s group until the returned registration drops. Call
    /// right after spawning the leader, while it is known to be alive.
    pub fn register(&'static self, pid: u32) -> ReapOnExit {
        let id = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.lock().push((id, GroupKill::new(pid)));
        ReapOnExit { reaper: self, id }
    }

    /// Kill every group still registered, and forget them.
    pub fn reap_all(&self) {
        let groups = std::mem::take(&mut *self.lock());
        for (_, group) in groups {
            group.kill();
        }
    }

    /// A panic while the lock was held leaves the list as it was, which is
    /// still the right list, so a poisoned lock is used as it is.
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<(u64, GroupKill)>> {
        self.groups
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// A process group registered to be killed when the editor exits; dropping it
/// forgets the group, for an owner that has reaped or killed it itself.
#[derive(Debug)]
#[must_use = "the group is forgotten as soon as this drops"]
pub struct ReapOnExit {
    reaper: &'static Reaper,
    id: u64,
}

impl Drop for ReapOnExit {
    fn drop(&mut self) {
        self.reaper.lock().retain(|(id, _)| *id != self.id);
    }
}

static EXIT_REAPER: Reaper = Reaper::new();

/// Register `pid`'s process group with the editor's exit reaper. The child
/// must lead its own group ([`own_process_group`]): the whole group is killed.
pub fn reap_on_exit(pid: u32) -> ReapOnExit {
    EXIT_REAPER.register(pid)
}

/// Kill every process group still registered with [`reap_on_exit`]. Called
/// once by the binary as it exits, after the renderer returns.
pub fn reap_all_on_exit() {
    EXIT_REAPER.reap_all();
}

/// When `pid` started, in clock ticks since boot (`/proc/<pid>/stat` field
/// 22); `None` when no such process exists or the file cannot be read.
#[cfg(target_os = "linux")]
fn start_time(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // `comm` (field 2) is in parentheses and may itself hold `)` or spaces,
    // so count fields from the last `)`: field 3 is the first after it.
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(22 - 3)?.parse().ok()
}

#[cfg(not(target_os = "linux"))]
fn start_time(_pid: u32) -> Option<u64> {
    None
}

/// Kill the child and everything it started. The direct `Child::kill`
/// afterwards covers a sandbox with no `kill` / `taskkill` on `PATH`.
fn kill_tree(child: &mut Child) {
    kill_process_tree(child.id());
    let _ = child.kill();
}

#[cfg(all(test, unix))]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;
    use std::time::Instant;

    fn sh(script: &str) -> Command {
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        c
    }

    /// `sh` leading its own group, with a `sleep` it started in the
    /// background; returns the shell and the sleep's pid.
    #[cfg(target_os = "linux")]
    fn group_with_a_grandchild() -> (Child, u32) {
        use std::io::BufRead as _;
        let mut c = sh("sleep 30 & echo $!; wait");
        c.stdout(Stdio::piped());
        own_process_group(&mut c);
        let mut child = c.spawn().unwrap();
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        (child, line.trim().parse().unwrap())
    }

    /// Running, as opposed to gone or a zombie waiting to be reaped.
    #[cfg(target_os = "linux")]
    fn running(pid: u32) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|stat| {
                let rest = &stat[stat.rfind(')')? + 1..];
                rest.split_whitespace().next().map(|state| state != "Z")
            })
            .unwrap_or(false)
    }

    #[cfg(target_os = "linux")]
    fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < deadline, "{what}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// A group still registered when the editor exits is killed, with what
    /// it started: the background `sleep` is the language server's
    /// `cargo check`.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_registered_group_is_killed_with_what_it_started() {
        let reaper: &'static Reaper = Box::leak(Box::new(Reaper::new()));
        let (mut shell, sleep) = group_with_a_grandchild();
        let _registered = reaper.register(shell.id());

        reaper.reap_all();

        wait_until("the leader was killed", || {
            shell.try_wait().unwrap().is_some()
        });
        wait_until("what it started was killed", || !running(sleep));
    }

    /// A child whose owner reaped it dropped its registration; the exit
    /// reaper leaves it alone.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_dropped_registration_is_not_killed() {
        let reaper: &'static Reaper = Box::leak(Box::new(Reaper::new()));
        let (mut shell, sleep) = group_with_a_grandchild();
        drop(reaper.register(shell.id()));

        reaper.reap_all();
        thread::sleep(Duration::from_millis(100));

        assert!(shell.try_wait().unwrap().is_none(), "the leader runs on");
        assert!(running(sleep), "and so does what it started");
        GroupKill::new(shell.id()).kill();
        let _ = shell.wait();
    }

    /// A group whose pid now belongs to a process that started at another
    /// time is left alone; one whose leader is still the process we started
    /// is killed.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_reused_group_id_is_not_killed() {
        let mut c = Command::new("sleep");
        c.arg("30");
        own_process_group(&mut c);
        let mut child = c.spawn().unwrap();
        let pid = child.id();
        let started = start_time(pid).expect("a live process has a start time");

        let reused = GroupKill {
            pid,
            started: Some(started + 1),
        };
        reused.kill();
        thread::sleep(Duration::from_millis(100));
        assert!(
            child.try_wait().unwrap().is_none(),
            "another process's group"
        );

        GroupKill::new(pid).kill();
        let deadline = Instant::now() + Duration::from_secs(5);
        while child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "the group was killed");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_finished_run_reports_what_output_would() {
        let RunOutcome::Finished(out) = run_cancellable(
            sh("printf out; printf err >&2; exit 3"),
            None,
            ProcessGroup::Own,
            &CancellationToken::new(),
        )
        .unwrap() else {
            panic!("nothing cancelled it");
        };
        assert_eq!(out.stdout, b"out");
        assert_eq!(out.stderr, b"err");
        assert_eq!(out.status.code(), Some(3));
    }

    #[test]
    fn input_reaches_the_childs_stdin() {
        let RunOutcome::Finished(out) = run_cancellable(
            Command::new("cat"),
            Some(b"piped".to_vec()),
            ProcessGroup::Own,
            &CancellationToken::new(),
        )
        .unwrap() else {
            panic!("nothing cancelled it");
        };
        assert_eq!(out.stdout, b"piped");
    }

    #[test]
    fn a_cancelled_token_starts_nothing() {
        let token = CancellationToken::new();
        token.cancel();
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("ran");
        let outcome = run_cancellable(
            sh(&format!("touch {}", marker.display())),
            None,
            ProcessGroup::Own,
            &token,
        )
        .unwrap();
        assert!(matches!(outcome, RunOutcome::Cancelled));
        assert!(!marker.exists());
    }

    /// The case compilation got wrong: the shell is killed AND the
    /// grandchild it started, so nothing is left holding the pipes — and
    /// the call returns promptly instead of waiting out the sleep.
    #[test]
    fn a_cancel_kills_the_shell_and_its_grandchild() {
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("pid");
        let token = CancellationToken::new();
        let canceller = token.clone();
        let pidfile_seen = pidfile.clone();
        // Cancel once the grandchild's pid is written, not merely once the
        // file exists — the shell creates it before it writes.
        let cancel = thread::spawn(move || {
            while std::fs::read_to_string(&pidfile_seen).map_or(true, |s| !s.ends_with('\n')) {
                thread::sleep(Duration::from_millis(5));
            }
            canceller.cancel();
        });
        let started = Instant::now();
        let outcome = run_cancellable(
            sh(&format!("sleep 30 & echo $! > {}; wait", pidfile.display())),
            None,
            ProcessGroup::Own,
            &token,
        )
        .unwrap();
        cancel.join().unwrap();
        assert!(matches!(outcome, RunOutcome::Cancelled));
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "returned promptly"
        );

        let grandchild = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .to_string();
        // `kill -0` succeeds while the process exists. A killed orphan can
        // linger a moment as a zombie until init reaps it, so allow that.
        let alive = || {
            Command::new("kill")
                .args(["-0", &grandchild])
                .stderr(Stdio::null())
                .status()
                .unwrap()
                .success()
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while alive() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(!alive(), "the shell's `sleep` died with it");
    }

    /// `Shared`: the child alone is killed — a grandchild that may be
    /// prompting on the terminal is left to finish — and the cancel still
    /// returns at once, though that grandchild holds the output pipes.
    #[test]
    fn a_shared_group_cancel_returns_without_waiting_on_a_grandchild() {
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("pid");
        let token = CancellationToken::new();
        let canceller = token.clone();
        let pidfile_seen = pidfile.clone();
        let cancel = thread::spawn(move || {
            while std::fs::read_to_string(&pidfile_seen).map_or(true, |s| !s.ends_with('\n')) {
                thread::sleep(Duration::from_millis(5));
            }
            canceller.cancel();
        });
        let started = Instant::now();
        let outcome = run_cancellable(
            sh(&format!("sleep 30 & echo $! > {}; wait", pidfile.display())),
            None,
            ProcessGroup::Shared,
            &token,
        )
        .unwrap();
        cancel.join().unwrap();
        assert!(matches!(outcome, RunOutcome::Cancelled));
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the cancel does not wait for the grandchild's pipes"
        );

        let grandchild = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .to_string();
        let alive = Command::new("kill")
            .args(["-0", &grandchild])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success();
        // Clean up before asserting, so a failure leaves nothing behind.
        let _ = Command::new("kill").args(["-KILL", &grandchild]).status();
        assert!(
            alive,
            "Shared kills the child alone; the grandchild is left to finish"
        );
    }

    /// A child writing far past the cap finishes (its pipe never fills), and
    /// only `cap + 1` bytes are kept.
    #[test]
    fn capped_output_keeps_cap_plus_one_and_lets_the_child_finish() {
        let mut big = Command::new("sh");
        big.args(["-c", "head -c 1000000 /dev/zero; echo done >&2"]);
        let token = CancellationToken::new();
        let outcome = run_cancellable_capped(big, None, ProcessGroup::Own, &token, 100).unwrap();
        let RunOutcome::Finished(out) = outcome else {
            panic!("finished");
        };
        assert!(out.status.success());
        assert_eq!(out.stdout.len(), 101);
        assert_eq!(out.stderr, b"done\n");
    }

    #[test]
    fn a_background_child_does_not_hold_a_finished_run() {
        let started = Instant::now();
        let RunOutcome::Finished(out) = run_cancellable(
            sh("sleep 30 & echo hi"),
            None,
            ProcessGroup::Own,
            &CancellationToken::new(),
        )
        .unwrap() else {
            panic!("nothing cancelled it");
        };
        assert_eq!(out.stdout, b"hi\n");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_cancel_still_lands_while_a_shared_grandchild_holds_the_pipes() {
        let token = CancellationToken::new();
        let cancel = token.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(300));
            cancel.cancel();
        });
        let started = Instant::now();
        let outcome =
            run_cancellable(sh("sleep 3 & echo hi"), None, ProcessGroup::Shared, &token).unwrap();
        assert!(matches!(outcome, RunOutcome::Cancelled), "{outcome:?}");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
    }
}
