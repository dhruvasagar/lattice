//! Watching where HEAD lives, so a tracked file's gutter follows it.
//!
//! The gutter compares a buffer with the file at HEAD, and recomputes when
//! the buffer is edited. A commit, a pull, a checkout or a reset moves HEAD
//! without editing anything, made in magit, a terminal or another program
//! alike, so the repository's own files are watched: `HEAD`, `packed-refs`,
//! the branches under `refs/heads`, and a reftable repository's table list.
//! A change to any of them reads HEAD's tree once for that repository, and
//! recomputes the gutter of each tracked file whose content there changed;
//! the recompute re-reads `HEAD:path`.
//!
//! Only the directories of repositories with a tracked file open are
//! watched, each once however many of its files are open. What cannot move
//! HEAD is not a reason to recompute: not the index, which the gutter does
//! not compare with and `git status` rewrites constantly, and not remote
//! branches, tags or the stash, which a fetch rewrites for every file open.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use notify::{Event as NotifyEvent, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc::UnboundedSender;

/// A directory to watch, and whether its subdirectories are watched too.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct WatchDir {
    pub(super) path: PathBuf,
    pub(super) recursive: bool,
}

/// Where `repo`'s HEAD and branches live: its git directory, for a linked
/// worktree also the common directory its branches are kept in, the
/// `refs/heads` tree, and a reftable repository's `reftable` directory.
pub(super) fn head_dirs(repo: &lattice_vcs::Repository) -> Vec<WatchDir> {
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let gitdir = canonical(repo.gitdir());
    let common = canonical(repo.inner().common_dir());
    let mut dirs = vec![WatchDir {
        path: gitdir.clone(),
        recursive: false,
    }];
    if common != gitdir {
        dirs.push(WatchDir {
            path: common.clone(),
            recursive: false,
        });
    }
    // `git init` makes `refs/heads`, so a repository's first commit, which
    // creates the branch HEAD names, lands in it too.
    let heads = common.join("refs").join("heads");
    if heads.is_dir() {
        dirs.push(WatchDir {
            path: heads,
            recursive: true,
        });
    }
    let reftable = common.join("reftable");
    if reftable.is_dir() {
        dirs.push(WatchDir {
            path: reftable,
            recursive: false,
        });
    }
    dirs
}

/// The names a change that moves HEAD can have, directly in a watched
/// directory.
const HEAD_FILES: [&str; 3] = ["HEAD", "packed-refs", "tables.list"];

/// Whether git is still writing `path`: a lock file, renamed onto the
/// real name when the write is done, which is reported in its turn.
fn is_lock(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "lock")
}

/// Whether a change to `path` can move HEAD or what it points at, among
/// `dirs`: `HEAD`, `packed-refs` or a reftable list directly in a watched
/// directory, or anything in a branch tree.
pub(super) fn moves_head(path: &Path, dirs: &[WatchDir]) -> bool {
    if is_lock(path) {
        return false;
    }
    let head_file = path
        .file_name()
        .and_then(|f| f.to_str())
        .is_some_and(|f| HEAD_FILES.contains(&f));
    dirs.iter().any(|dir| {
        if dir.recursive {
            path.starts_with(&dir.path)
        } else {
            head_file && path.parent() == Some(dir.path.as_path())
        }
    })
}

/// A cheap first cut, on the watcher's thread, of what [`moves_head`] may
/// keep: a head file, or anything under a `heads` directory. It keeps the
/// index rewrites `git status` makes off the channel.
fn may_move_head(path: &Path) -> bool {
    if is_lock(path) {
        return false;
    }
    path.file_name()
        .and_then(|f| f.to_str())
        .is_some_and(|f| HEAD_FILES.contains(&f))
        || path.components().any(|c| c.as_os_str() == "heads")
}

/// The watcher and how many tracked files need each directory.
pub(super) struct HeadWatch {
    /// `None` when the platform's watcher could not start: the gutter then
    /// follows HEAD only when the buffer is edited.
    watcher: Option<RecommendedWatcher>,
    counts: HashMap<WatchDir, usize>,
}

impl HeadWatch {
    /// A watcher sending the paths of each change that may move HEAD; which
    /// do is [`moves_head`]'s to say, against the directories watched. An
    /// empty list means the platform lost events (a queue overflowed) and
    /// every tracked file should be recomputed.
    ///
    /// Unbounded, since the sender is the platform watcher's own thread,
    /// which must not block; the first cut keeps what crosses it small.
    pub(super) fn new(moved: UnboundedSender<Vec<PathBuf>>) -> Self {
        let watcher = RecommendedWatcher::new(
            move |event: notify::Result<NotifyEvent>| {
                let Ok(event) = event else { return };
                if event.need_rescan() {
                    let _ = moved.send(Vec::new());
                    return;
                }
                if matches!(event.kind, EventKind::Access(_)) {
                    return;
                }
                let paths: Vec<PathBuf> = event
                    .paths
                    .into_iter()
                    .filter(|p| may_move_head(p))
                    .collect();
                if !paths.is_empty() {
                    let _ = moved.send(paths);
                }
            },
            notify::Config::default(),
        );
        let watcher = match watcher {
            Ok(watcher) => Some(watcher),
            Err(e) => {
                tracing::warn!(
                    target: "lattice_host::vcs",
                    error = %e,
                    "cannot watch repositories: gutters follow commits only once the file is edited",
                );
                None
            }
        };
        Self {
            watcher,
            counts: HashMap::new(),
        }
    }

    /// Watch `dirs` for one more tracked file.
    pub(super) fn add(&mut self, dirs: &[WatchDir]) {
        for dir in dirs {
            let count = self.counts.entry(dir.clone()).or_insert(0);
            *count += 1;
            if *count > 1 {
                continue;
            }
            let Some(watcher) = self.watcher.as_mut() else {
                continue;
            };
            let mode = if dir.recursive {
                RecursiveMode::Recursive
            } else {
                RecursiveMode::NonRecursive
            };
            if let Err(e) = watcher.watch(&dir.path, mode) {
                tracing::debug!(
                    target: "lattice_host::vcs",
                    dir = %dir.path.display(),
                    error = %e,
                    "cannot watch a git directory; its files' gutters follow commits on edit only",
                );
            }
        }
    }

    /// One tracked file fewer needs `dirs`; stop watching those no file
    /// needs.
    pub(super) fn remove(&mut self, dirs: &[WatchDir]) {
        for dir in dirs {
            let Some(count) = self.counts.get_mut(dir) else {
                continue;
            };
            *count -= 1;
            if *count > 0 {
                continue;
            }
            self.counts.remove(dir);
            if let Some(watcher) = self.watcher.as_mut() {
                let _ = watcher.unwatch(&dir.path);
            }
        }
    }

    /// How many directories are watched.
    #[cfg(test)]
    pub(super) fn watched(&self) -> usize {
        self.counts.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_refs_and_packed_refs_move_head_and_the_rest_does_not() {
        // Under directories themselves named `refs` and `heads`, which
        // must not count.
        let dirs = [
            WatchDir {
                path: "/refs/heads/r/.git".into(),
                recursive: false,
            },
            WatchDir {
                path: "/refs/heads/r/.git/refs/heads".into(),
                recursive: true,
            },
            WatchDir {
                path: "/refs/heads/r/.git/reftable".into(),
                recursive: false,
            },
        ];
        for path in [
            "/refs/heads/r/.git/HEAD",
            "/refs/heads/r/.git/packed-refs",
            "/refs/heads/r/.git/refs/heads/main",
            "/refs/heads/r/.git/refs/heads/feature/x",
            "/refs/heads/r/.git/reftable/tables.list",
        ] {
            assert!(moves_head(Path::new(path), &dirs), "{path}");
            assert!(may_move_head(Path::new(path)), "{path}");
        }
        for path in [
            "/refs/heads/r/.git/index",
            "/refs/heads/r/.git/HEAD.lock",
            "/refs/heads/r/.git/refs/heads/main.lock",
            "/refs/heads/r/.git/refs/remotes/origin/main",
            "/refs/heads/r/.git/refs/tags/v1",
            "/refs/heads/r/.git/refs/stash",
            "/refs/heads/r/.git/FETCH_HEAD",
            "/refs/heads/r/.git/ORIG_HEAD",
            "/refs/heads/r/.git/COMMIT_EDITMSG",
            "/refs/heads/r/.git/logs/HEAD",
            "/elsewhere/.git/HEAD",
        ] {
            assert!(!moves_head(Path::new(path), &dirs), "{path}");
        }
        assert!(!may_move_head(Path::new("/r/.git/index")));
    }

    #[test]
    fn a_directory_is_watched_while_any_file_needs_it() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut watch = HeadWatch::new(tx);
        let dir = std::env::temp_dir();
        let dirs = [WatchDir {
            path: dir,
            recursive: false,
        }];
        watch.add(&dirs);
        watch.add(&dirs);
        assert_eq!(watch.watched(), 1, "once, however many files");
        watch.remove(&dirs);
        assert_eq!(watch.watched(), 1, "one file still needs it");
        watch.remove(&dirs);
        assert_eq!(watch.watched(), 0);
    }
}
