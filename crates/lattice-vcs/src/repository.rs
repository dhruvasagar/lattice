use std::path::{Component, Path, PathBuf};

use crate::{Result, VcsError};

/// Passed to EVERY git invocation, before the subcommand.
///
/// Several commands that only look like reads — `status` above all — take
/// `.git/index.lock` in order to opportunistically rewrite the index with
/// refreshed stat data. That write is optional; the lock it takes is not
/// optional for anybody else. Git does not retry a contended index lock, it
/// fails:
///
/// ```text
/// fatal: Unable to create '.../.git/index.lock': File exists.
/// Another git process seems to be running in this repository [...]
/// ```
///
/// Magit runs its reads on `spawn_blocking` and refreshes every live status
/// buffer after every mutation, so reads and index writes overlap by
/// construction. On a 4418-file repository one refresh measures ~300ms, and
/// staging several entries in a row is the commonest magit workflow — so the
/// window is neither rare nor avoidable by the user, who gets an error
/// blaming them for a race the editor caused. Reported 2026-09-23; racing
/// `git status` against `git add` failed 28 of 200 attempts, and 0 of 200
/// with this flag.
///
/// Applied globally rather than only to reads because it is precisely scoped
/// already: it suppresses *optional* locks only. `git --no-optional-locks add`
/// still takes the index lock and still stages, because there the lock is
/// required. So there is no read/write classification to get wrong, and no
/// call site that can forget it.
///
/// The cost, named honestly: a read no longer persists its refreshed stat
/// cache, so the next one redoes that `lstat` work. That is real, and it is
/// the right trade — the work happens off the UI thread, and a stage that
/// fails outright is a correctness bug the user sees immediately.
///
/// Requires git ≥ 2.15 (2017).
const NO_OPTIONAL_LOCKS: &str = "--no-optional-locks";

/// A blob's id, opaque outside this crate: two are equal exactly when the
/// content they name is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlobId(gix::ObjectId);

/// Wraps a [`gix::Repository`], representing an open git repository.
///
/// Created via [`Repository::discover`], which walks up from `path`
/// until it finds a `.git` directory (matching `git`'s behaviour).
pub struct Repository {
    inner: gix::Repository,
}

impl Repository {
    /// Walk up from `path` to find the nearest git repository.
    ///
    /// Returns an error if no `.git` directory is found in any
    /// ancestor directory.
    pub fn discover(path: impl AsRef<Path>) -> Result<Self> {
        let inner = gix::discover(path)?;
        Ok(Self { inner })
    }

    /// The absolute path of the repository's working tree root.
    ///
    /// Returns `None` for bare repositories.
    pub fn workdir(&self) -> Option<&Path> {
        self.inner.workdir()
    }

    /// `path` relative to the working tree root, or `None` when it is
    /// outside it or the repository is bare.
    ///
    /// The two can spell the same folder differently: on Windows,
    /// `std::fs::canonicalize` adds a `\\?\` prefix that gix removes
    /// from the root, and a symlink can lead into the repository. A path can
    /// also hold a `..`, which git does not resolve in a name such as
    /// `HEAD:sub/../a.txt`. So unless `path` is the root as written and then
    /// plain names, their canonical forms are compared. Only the folder is
    /// resolved: a tracked symlink keeps its own name.
    pub fn relative_path(&self, path: &Path) -> Option<PathBuf> {
        let root = self.workdir()?;
        if let Ok(relative) = path.strip_prefix(root)
            && relative
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
        {
            return Some(relative.to_path_buf());
        }
        let folder = std::fs::canonicalize(path.parent()?).ok()?;
        let root = std::fs::canonicalize(root).ok()?;
        Some(folder.strip_prefix(root).ok()?.join(path.file_name()?))
    }

    /// Whether git tracks `rel_path` (relative to the working tree root):
    /// whether the index holds it, at any stage. A file staged but never
    /// committed is tracked; an untracked or ignored one is not, and neither
    /// is anything when the index cannot be read.
    pub fn tracks(&self, rel_path: &Path) -> bool {
        let Ok(index) = self.inner.index_or_empty() else {
            return false;
        };
        let path = crate::blob::tree_path(rel_path);
        index.entry_index_by_path(path.as_str().into()).is_ok()
    }

    /// The blob each of `paths` (relative to the working tree root) has at
    /// HEAD, in order: `None` for a path HEAD does not hold, which is every
    /// path while HEAD is unborn. Reads HEAD's tree once, in process, however
    /// many paths are asked about. `Err` when HEAD or its tree cannot be
    /// read.
    pub fn head_blobs(&self, paths: &[&Path]) -> Result<Vec<Option<BlobId>>> {
        let missing = |what: String| VcsError::ObjectNotFound(what);
        let tree = self
            .inner
            .head_tree_id_or_empty()
            .map_err(|e| missing(format!("HEAD: {e}")))?
            .object()
            .map_err(|e| missing(format!("HEAD^{{tree}}: {e}")))?
            .peel_to_tree()
            .map_err(|e| missing(format!("HEAD^{{tree}}: {e}")))?;
        paths
            .iter()
            .map(|path| {
                let entry = tree
                    .lookup_entry_by_path(path)
                    .map_err(|e| missing(format!("HEAD:{}: {e}", path.display())))?;
                Ok(entry.map(|e| BlobId(e.object_id())))
            })
            .collect()
    }

    /// The absolute path of the repository's `.git` directory.
    pub fn gitdir(&self) -> &Path {
        self.inner.git_dir()
    }

    /// Access the inner [`gix::Repository`] for operations that need
    /// direct access to the gix API.
    pub fn inner(&self) -> &gix::Repository {
        &self.inner
    }

    /// Check whether this is a bare repository (has no working tree).
    pub fn is_bare(&self) -> bool {
        self.inner.is_bare()
    }

    /// Run a git command in the working directory and return its stdout
    /// as bytes. Runs on the calling thread.
    pub fn run_git<I, S>(&self, args: I) -> Result<Vec<u8>>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<std::ffi::OsStr>,
    {
        let workdir = self
            .workdir()
            .ok_or_else(|| VcsError::BareRepo("run_git".into()))?;
        let output = std::process::Command::new("git")
            .arg(NO_OPTIONAL_LOCKS)
            .args(args)
            .current_dir(workdir)
            .output()
            .map_err(|e| VcsError::GitCommand {
                context: "run_git".into(),
                source: e,
            })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(VcsError::GitCommandFailed {
                stderr: stderr.into_owned(),
            });
        }
        Ok(output.stdout)
    }

    /// MG.18a: run a git command with `input` piped to its stdin,
    /// returning stdout as bytes. Runs on the calling thread.
    ///
    /// Needed by [`crate::Index::apply_patch`]: `git apply -` reads the
    /// patch from stdin, and [`Self::run_git`]'s `.output()` gives the
    /// child a null stdin. Writing the patch to a temp file instead
    /// would leak it on a crash and race a concurrent magit in the same
    /// repository.
    ///
    /// The write is completed and stdin dropped **before** waiting, so a
    /// child that consumes its whole input can exit; holding the pipe
    /// open past the write deadlocks against a child waiting on EOF.
    pub fn run_git_stdin<I, S>(&self, args: I, input: &[u8]) -> Result<Vec<u8>>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<std::ffi::OsStr>,
    {
        use std::io::Write;
        let workdir = self
            .workdir()
            .ok_or_else(|| VcsError::BareRepo("run_git_stdin".into()))?;
        let mut child = std::process::Command::new("git")
            .arg(NO_OPTIONAL_LOCKS)
            .args(args)
            .current_dir(workdir)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| VcsError::GitCommand {
                context: "run_git_stdin".into(),
                source: e,
            })?;
        {
            let mut stdin = child.stdin.take().ok_or_else(|| VcsError::GitCommand {
                context: "run_git_stdin: stdin already taken".into(),
                source: std::io::Error::other("no stdin"),
            })?;
            stdin.write_all(input).map_err(|e| VcsError::GitCommand {
                context: "run_git_stdin: write".into(),
                source: e,
            })?;
            // `stdin` drops here, closing the pipe.
        }
        let output = child.wait_with_output().map_err(|e| VcsError::GitCommand {
            context: "run_git_stdin: wait".into(),
            source: e,
        })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(VcsError::GitCommandFailed {
                stderr: stderr.into_owned(),
            });
        }
        Ok(output.stdout)
    }

    /// Run a git command and return stdout as a UTF-8 string.
    pub fn run_git_str<I, S>(&self, args: I) -> Result<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<std::ffi::OsStr>,
    {
        let bytes = self.run_git(args)?;
        String::from_utf8(bytes).map_err(|e| VcsError::Utf8 {
            context: "run_git_str".into(),
            source: e,
        })
    }

    /// Run a git command and return stdout lines as trimmed UTF-8 strings.
    pub fn run_git_lines<I, S>(&self, args: I) -> Result<Vec<String>>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<std::ffi::OsStr>,
    {
        let out = self.run_git_str(args)?;
        Ok(out
            .lines()
            .filter(|l| !l.is_empty())
            .map(|s| s.to_string())
            .collect())
    }
}

impl std::fmt::Debug for Repository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Repository")
            .field("workdir", &self.workdir())
            .field("gitdir", &self.gitdir())
            .field("is_bare", &self.is_bare())
            .finish()
    }
}
