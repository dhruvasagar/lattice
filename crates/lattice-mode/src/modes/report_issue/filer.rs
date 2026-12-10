//! Filing through `gh`, behind a seam tests swap.
//!
//! [`IssueFiler::file`] blocks: it runs on the runtime's blocking pool, never
//! on the editor actor, and its [`FileOutcome`] comes back on an inbound bus.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use super::draft::Draft;

/// How a filing went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileOutcome {
    /// Filed; the new issue's address.
    Filed {
        /// The issue's URL, as `gh` printed it.
        url: String,
    },
    /// `gh` could not be started: it is not installed, or not on `PATH`.
    /// Nothing was filed.
    NotInstalled,
    /// `gh` exited 4, its "authentication required". Nothing was filed.
    AuthRequired,
    /// `gh` exited 0 but printed no issue URL: it may have filed.
    FiledWithoutUrl,
    /// `gh` failed. What it said, or why it could not run.
    Failed {
        /// `gh`'s last line on stderr, or a description of the failure.
        message: String,
    },
    /// `gh` ran past the deadline and was stopped: it may have filed.
    TimedOut,
}

/// Files a draft on a repository (`owner/repo`). Blocking.
pub trait IssueFiler: Send + Sync {
    /// File `draft` on `repository`.
    fn file(&self, repository: &str, draft: &Draft) -> FileOutcome;
}

impl<F> IssueFiler for F
where
    F: Fn(&str, &Draft) -> FileOutcome + Send + Sync,
{
    fn file(&self, repository: &str, draft: &Draft) -> FileOutcome {
        self(repository, draft)
    }
}

/// The filer `:w` uses, replaceable after boot: the service registry is
/// fixed once the editor runs, so a test that must not run `gh` swaps the
/// filer inside the slot rather than the service.
pub struct IssueFilerSlot(Mutex<Arc<dyn IssueFiler>>);

/// The service handle (the registry's `Arc` convention: register and look
/// up under this type).
pub type IssueFilerHandle = Arc<IssueFilerSlot>;

impl IssueFilerSlot {
    /// A slot holding `filer`.
    pub fn new(filer: Arc<dyn IssueFiler>) -> Self {
        Self(Mutex::new(filer))
    }

    /// The filer to use now.
    pub fn current(&self) -> Arc<dyn IssueFiler> {
        Arc::clone(&self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Use `filer` from now on.
    pub fn replace(&self, filer: Arc<dyn IssueFiler>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = filer;
    }
}

/// File through `filer`, turning a panic into a failure: the draft's form
/// waits on this outcome, and one that never came would leave it pending
/// for good, refusing every later `:w`.
pub fn file_guarded(filer: &dyn IssueFiler, repository: &str, draft: &Draft) -> FileOutcome {
    catch_unwind(AssertUnwindSafe(|| filer.file(repository, draft))).unwrap_or_else(|_| {
        FileOutcome::Failed {
            message: "it stopped unexpectedly".to_string(),
        }
    })
}

/// How long `gh` may take before it is stopped.
pub const GH_DEADLINE: Duration = Duration::from_secs(60);

/// How long `gh`'s output is waited for once it has exited or been
/// stopped. A process `gh` started (a credential helper, an ssh master)
/// can hold its pipes open long after; what arrived by then is used.
const OUTPUT_GRACE: Duration = Duration::from_secs(2);

/// The most of each stream kept; the rest is read and dropped.
const OUTPUT_CAP: usize = 64 * 1024;

/// `gh`'s exit code for "authentication required".
const GH_AUTH_REQUIRED: i32 = 4;

/// Files through the GitHub CLI.
pub struct GhFiler {
    program: OsString,
    deadline: Duration,
}

impl Default for GhFiler {
    fn default() -> Self {
        Self::new("gh", GH_DEADLINE)
    }
}

impl GhFiler {
    /// Run `program` as `gh`, stopping it after `deadline`.
    pub fn new(program: impl Into<OsString>, deadline: Duration) -> Self {
        Self {
            program: program.into(),
            deadline,
        }
    }
}

/// `gh`'s arguments. The host is named, so a `GH_HOST` set for GitHub
/// Enterprise cannot send the report elsewhere; the body is read from
/// stdin. Passed as a vector, never through a shell.
pub fn gh_args(repository: &str, title: &str) -> Vec<String> {
    vec![
        "issue".into(),
        "create".into(),
        "--repo".into(),
        format!("github.com/{repository}"),
        "--title".into(),
        title.into(),
        "--body-file".into(),
        "-".into(),
    ]
}

impl IssueFiler for GhFiler {
    fn file(&self, repository: &str, draft: &Draft) -> FileOutcome {
        let child = Command::new(&self.program)
            .args(gh_args(repository, &draft.title))
            // Never wait on a prompt nobody can see; keep stderr plain
            // enough to show as an error message.
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("NO_COLOR", "1")
            // Its stderr is shown on the echo line, and debug output can
            // carry request headers.
            .env_remove("GH_DEBUG")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match child {
            Ok(child) => child,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return FileOutcome::NotInstalled;
            }
            Err(e) => {
                return FileOutcome::Failed {
                    message: format!("could not start gh: {e}"),
                };
            }
        };

        // Each pipe on its own thread, so neither a body larger than the
        // pipe buffer nor a chatty stderr can stall the other.
        let body = draft.body.clone();
        let stdin = child.stdin.take();
        // Not joined, for the readers' reason: a process `gh` started may
        // hold stdin open, and a body larger than the pipe buffer would then
        // never finish writing. The thread ends when the pipe closes.
        std::thread::spawn(move || {
            if let Some(mut stdin) = stdin {
                // A `gh` that exits without reading closes the pipe; what
                // it then says is the outcome, not this write's error.
                let _ = stdin.write_all(body.as_bytes());
            }
        });
        let (chunks, output) = mpsc::channel();
        read_into(child.stdout.take(), Stream::Out, chunks.clone());
        read_into(child.stderr.take(), Stream::Err, chunks);

        let started = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if started.elapsed() >= self.deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return FileOutcome::Failed {
                        message: format!("lost track of gh: {e}"),
                    };
                }
            }
        };
        let (stdout, stderr) = collect(&output, OUTPUT_GRACE);

        let Some(status) = status else {
            return FileOutcome::TimedOut;
        };
        match status.code() {
            Some(0) => match issue_url(&stdout) {
                Some(url) => FileOutcome::Filed { url },
                None => FileOutcome::FiledWithoutUrl,
            },
            Some(GH_AUTH_REQUIRED) => FileOutcome::AuthRequired,
            code => FileOutcome::Failed {
                message: last_line(&stderr).map_or_else(
                    || match code {
                        Some(code) => format!("gh exited with code {code}"),
                        None => "gh was stopped by a signal".to_string(),
                    },
                    str::to_string,
                ),
            },
        }
    }
}

/// Which of `gh`'s streams a chunk came from.
#[derive(Clone, Copy)]
enum Stream {
    Out,
    Err,
}

/// Read a pipe to its end on a thread of its own, sending what arrives as
/// it arrives. Not joined: a pipe a grandchild holds may stay open long
/// after `gh` is gone, and the thread ends when it closes.
fn read_into<R: Read + Send + 'static>(
    pipe: Option<R>,
    stream: Stream,
    chunks: mpsc::Sender<(Stream, Vec<u8>)>,
) {
    let Some(mut pipe) = pipe else { return };
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        while let Ok(n) = pipe.read(&mut buf) {
            if n == 0 || chunks.send((stream, buf[..n].to_vec())).is_err() {
                break;
            }
        }
    });
}

/// What `gh` wrote, as text: everything until both streams close, or
/// whatever arrived within `grace`.
fn collect(output: &mpsc::Receiver<(Stream, Vec<u8>)>, grace: Duration) -> (String, String) {
    let until = Instant::now() + grace;
    let (mut out, mut err) = (Vec::new(), Vec::new());
    while let Ok((stream, chunk)) =
        output.recv_timeout(until.saturating_duration_since(Instant::now()))
    {
        let kept = match stream {
            Stream::Out => &mut out,
            Stream::Err => &mut err,
        };
        let room = OUTPUT_CAP.saturating_sub(kept.len());
        kept.extend_from_slice(&chunk[..chunk.len().min(room)]);
    }
    (
        String::from_utf8_lossy(&out).into_owned(),
        String::from_utf8_lossy(&err).into_owned(),
    )
}

/// The issue's address: the last line of `gh`'s output that is one.
fn issue_url(stdout: &str) -> Option<String> {
    stdout
        .lines()
        .map(str::trim)
        .rfind(|line| line.starts_with("https://"))
        .map(str::to_string)
}

/// The last line with something on it.
fn last_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).rfind(|line| !line.is_empty())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;

    fn draft() -> Draft {
        Draft {
            title: "Crash; rm -rf $HOME".into(),
            body: "Steps.\n".into(),
        }
    }

    #[test]
    fn the_arguments_name_the_host_and_read_the_body_from_stdin() {
        assert_eq!(
            gh_args("o/r", "a title"),
            [
                "issue",
                "create",
                "--repo",
                "github.com/o/r",
                "--title",
                "a title",
                "--body-file",
                "-"
            ]
        );
    }

    #[test]
    fn the_url_is_the_last_https_line() {
        assert_eq!(
            issue_url("Creating issue in o/r\n\nhttps://github.com/o/r/issues/7\n").as_deref(),
            Some("https://github.com/o/r/issues/7")
        );
        assert_eq!(issue_url("done\n"), None);
    }

    #[test]
    fn a_missing_program_is_not_installed() {
        let filer = GhFiler::new("lattice-no-such-gh", GH_DEADLINE);
        assert_eq!(filer.file("o/r", &draft()), FileOutcome::NotInstalled);
    }

    #[test]
    fn the_slot_hands_out_the_filer_it_last_held() {
        let slot = IssueFilerSlot::new(Arc::new(|_: &str, _: &Draft| FileOutcome::TimedOut));
        slot.replace(Arc::new(|_: &str, _: &Draft| FileOutcome::NotInstalled));
        assert_eq!(
            slot.current().file("o/r", &draft()),
            FileOutcome::NotInstalled
        );
    }

    #[test]
    fn a_filer_that_panics_still_settles() {
        let panics = |_: &str, _: &Draft| -> FileOutcome { panic!("a broken filer") };
        assert_eq!(
            file_guarded(&panics, "o/r", &draft()),
            FileOutcome::Failed {
                message: "it stopped unexpectedly".into()
            }
        );
    }

    /// Held for the whole of each fake-`gh` test. Writing an executable
    /// while another thread forks lets the child inherit the open file, and
    /// exec'ing it then fails with "text file busy".
    #[cfg(unix)]
    static FAKE_GH: Mutex<()> = Mutex::new(());

    /// A stand-in `gh`: a shell script in a directory removed on drop, with
    /// the fake-`gh` lock held.
    #[cfg(unix)]
    struct FakeGh {
        path: std::path::PathBuf,
        _serial: std::sync::MutexGuard<'static, ()>,
    }

    #[cfg(unix)]
    impl Drop for FakeGh {
        fn drop(&mut self) {
            if let Some(dir) = self.path.parent() {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }

    #[cfg(unix)]
    impl std::ops::Deref for FakeGh {
        type Target = std::path::Path;
        fn deref(&self) -> &std::path::Path {
            &self.path
        }
    }

    #[cfg(unix)]
    fn fake_gh(tag: &str, script: &str) -> FakeGh {
        use std::os::unix::fs::PermissionsExt;
        let serial = FAKE_GH.lock().unwrap_or_else(|e| e.into_inner());
        let dir =
            std::env::temp_dir().join(format!("lattice-fake-gh-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("gh");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        FakeGh {
            path,
            _serial: serial,
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_body_larger_than_a_pipe_buffer_is_sent_whole() {
        let gh = fake_gh("large", "wc -c >&2; echo https://github.com/o/r/issues/1");
        let big = Draft {
            title: "t".into(),
            body: "x".repeat(300_000),
        };
        assert_eq!(
            GhFiler::new(&*gh, GH_DEADLINE).file("o/r", &big),
            FileOutcome::Filed {
                url: "https://github.com/o/r/issues/1".into()
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_process_left_holding_the_output_does_not_hold_the_outcome() {
        // The background `sleep` keeps stdout open after `gh` exits.
        let gh = fake_gh(
            "held",
            "echo https://github.com/o/r/issues/2; sleep 30 & exit 0",
        );
        let started = Instant::now();
        assert_eq!(
            GhFiler::new(&*gh, GH_DEADLINE).file("o/r", &draft()),
            FileOutcome::Filed {
                url: "https://github.com/o/r/issues/2".into()
            }
        );
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[cfg(unix)]
    #[test]
    fn a_stopped_gh_whose_child_holds_the_output_still_times_out() {
        // Not `exec`: the shell is what is killed, and its `sleep` lives on
        // with the pipes.
        let gh = fake_gh("slowchild", "sleep 30; echo late");
        let started = Instant::now();
        assert_eq!(
            GhFiler::new(&*gh, Duration::from_millis(200)).file("o/r", &draft()),
            FileOutcome::TimedOut
        );
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[cfg(unix)]
    #[test]
    fn a_filed_issue_is_read_from_stdout_and_the_body_from_stdin() {
        let dir = std::env::temp_dir();
        let got = dir.join(format!("lattice-fake-gh-args-{}", std::process::id()));
        let gh = fake_gh(
            "filed",
            &format!(
                "printf '%s\\n' \"$@\" > '{0}.args'; cat > '{0}.body'; \
                 echo 'Creating issue'; echo https://github.com/o/r/issues/9",
                got.display()
            ),
        );
        let outcome = GhFiler::new(&*gh, GH_DEADLINE).file("o/r", &draft());
        assert_eq!(
            outcome,
            FileOutcome::Filed {
                url: "https://github.com/o/r/issues/9".into()
            }
        );
        let args = std::fs::read_to_string(format!("{}.args", got.display())).unwrap();
        assert!(
            args.contains("\nCrash; rm -rf $HOME\n"),
            "one argument, uninterpreted: {args}"
        );
        let body = std::fs::read_to_string(format!("{}.body", got.display())).unwrap();
        assert_eq!(body, "Steps.\n");
    }

    #[cfg(unix)]
    #[test]
    fn exit_four_is_auth_required() {
        let gh = fake_gh(
            "auth",
            "echo 'To get started, run: gh auth login' >&2; exit 4",
        );
        assert_eq!(
            GhFiler::new(&*gh, GH_DEADLINE).file("o/r", &draft()),
            FileOutcome::AuthRequired
        );
    }

    #[cfg(unix)]
    #[test]
    fn another_failure_carries_the_last_stderr_line() {
        let gh = fake_gh(
            "failed",
            "echo 'first' >&2; echo 'GraphQL: Could not resolve to a Repository' >&2; exit 1",
        );
        assert_eq!(
            GhFiler::new(&*gh, GH_DEADLINE).file("o/r", &draft()),
            FileOutcome::Failed {
                message: "GraphQL: Could not resolve to a Repository".into()
            }
        );
        drop(gh);
        let silent = fake_gh("silent", "exit 2");
        assert_eq!(
            GhFiler::new(&*silent, GH_DEADLINE).file("o/r", &draft()),
            FileOutcome::Failed {
                message: "gh exited with code 2".into()
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn success_without_a_url_may_have_filed() {
        let gh = fake_gh("nourl", "echo done");
        assert_eq!(
            GhFiler::new(&*gh, GH_DEADLINE).file("o/r", &draft()),
            FileOutcome::FiledWithoutUrl
        );
    }

    #[cfg(unix)]
    #[test]
    fn past_the_deadline_it_is_stopped() {
        let gh = fake_gh("slow", "exec sleep 30");
        let started = Instant::now();
        assert_eq!(
            GhFiler::new(&*gh, Duration::from_millis(200)).file("o/r", &draft()),
            FileOutcome::TimedOut
        );
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "stopped, not waited out"
        );
    }

    /// Files a real issue with the real `gh`, on the repository named by
    /// `LATTICE_REPORT_ISSUE_SMOKE_REPO` (`owner/repo`, a scratch repository
    /// you own), so checking the real path never posts to lattice's
    /// tracker. Run by hand: `cargo test -p lattice-mode --lib
    /// real_gh_files_an_issue -- --ignored`.
    #[test]
    #[ignore = "files a real issue; needs gh logged in and a scratch repository"]
    fn real_gh_files_an_issue() {
        let Ok(repository) = std::env::var("LATTICE_REPORT_ISSUE_SMOKE_REPO") else {
            return;
        };
        let draft = Draft {
            title: "lattice report-issue smoke test".into(),
            body: "Filed by `real_gh_files_an_issue`; close it.".into(),
        };
        let outcome = GhFiler::default().file(&repository, &draft);
        assert!(
            matches!(&outcome, FileOutcome::Filed { url } if url.contains(&repository)),
            "{outcome:?}"
        );
    }
}
