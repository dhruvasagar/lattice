//! Autoread — external-change detection + refresh for file-backed
//! Document buffers (vim's `autoread`).
//!
//! See `docs/dev/architecture/autoread.md` for the design and
//! `docs/dev/operations/slice-plans/autoread.md` (AR.*) for sequencing.
//!
//! AR.0 (this file, first slice) lands the **on-disk fingerprint** only —
//! the seam every later slice gates on. No watcher yet. The fingerprint is
//! stamped when a buffer loads and after the editor's own `:w`; the live
//! `notify` watcher (AR.2) compares an incoming filesystem event's post-read
//! fingerprint against the stored one to (a) suppress the event its own save
//! produced and (b) skip no-op `touch`es.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

// SS.1 (2026-08-11): the fingerprint moved down to `lattice-core` so
// `lattice-multibuffer` can guard its own source writes with the SAME
// mechanism. Re-exported here so autoread's callers are unchanged.
pub use lattice_core::on_disk::OnDiskFingerprint;

use notify::{
    Event as NotifyEvent, EventKind as NotifyEventKind, RecommendedWatcher, RecursiveMode, Watcher,
};
use tokio::sync::mpsc;

// ---------------------------------------------------------------------------
// AR.2 — the `notify` watcher runtime task.
//
// A tokio task on the LSP runtime owns a `notify::RecommendedWatcher` and a
// dir→basenames map. It watches the **parent directories** of open file-backed
// buffers **non-recursively** (never a tree — that's what keeps cost tied to
// open buffers, not project size; see `autoread.md` §3), filters events to the
// watched basenames, and emits `AutoreadChange`s the host drains (AR.4).
//
// Deliberately no task-side debounce: the host's fingerprint gate (`stat`
// pre-gate + content-hash) already coalesces — a burst of events for one save
// costs a few cheap host-side `stat`s, the first reloads, the rest are no-ops
// once the stored fingerprint matches disk. Mirrors `lsp_watcher.rs`.
// ---------------------------------------------------------------------------

/// What kind of external change the watcher detected for a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoreadChangeKind {
    /// Created, or content/metadata modified — a reload candidate. The host's
    /// fingerprint gate decides whether it's a real change.
    Modified,
    /// Removed or renamed away — the host keeps the buffer and warns (AR.4).
    Deleted,
}

/// A detected external change to a watched file. Emitted by the watcher task,
/// drained by the host, which maps `path` back to a `BufferId`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoreadChange {
    pub path: PathBuf,
    pub kind: AutoreadChangeKind,
}

/// Classify a `notify` event for autoread. `Create`/`Modify` ⇒ `Modified`;
/// `Remove` ⇒ `Deleted`; access/other ⇒ ignored. The classification is only a
/// hint — the host re-`stat`s on receipt, so a rename mis-labelled `Modified`
/// still resolves correctly (the host finds the file missing and treats it as
/// a delete).
pub fn classify_autoread(event: &NotifyEvent) -> Option<AutoreadChangeKind> {
    match event.kind {
        NotifyEventKind::Create(_) | NotifyEventKind::Modify(_) => {
            Some(AutoreadChangeKind::Modified)
        }
        NotifyEventKind::Remove(_) => Some(AutoreadChangeKind::Deleted),
        _ => None,
    }
}

/// True when `path` names a watched file: its parent directory is a watch root
/// AND its file name is in that directory's watched set. Pure — the O(1) filter
/// the task applies to every event so a busy shared parent directory costs only
/// a cheap discard, never a spurious change.
fn path_is_watched(path: &Path, watches: &HashMap<PathBuf, HashSet<String>>) -> bool {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str()))
    else {
        return false;
    };
    watches
        .get(parent)
        .is_some_and(|names| names.contains(name))
}

/// Editor → watcher-task control commands.
pub enum AutoreadWatcherCommand {
    /// Atomically replace the watched set: parent-dir → the file names in that
    /// dir the editor cares about. The task installs a **non-recursive** watch
    /// per new dir and removes watches for dirs no longer present.
    Sync {
        watches: HashMap<PathBuf, HashSet<String>>,
    },
    /// Tear down every watch and exit the loop. The task also exits when
    /// `cmd_rx` closes (handle dropped).
    Shutdown,
}

/// Handle held by `Editor`. Cheap to own; sends are non-blocking. Drop it (or
/// send `Shutdown`) to tear the task down — the watcher drops and every OS
/// watch is released.
pub struct AutoreadWatcherHandle {
    cmd_tx: mpsc::UnboundedSender<AutoreadWatcherCommand>,
}

impl std::fmt::Debug for AutoreadWatcherHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AutoreadWatcherHandle")
            .finish_non_exhaustive()
    }
}

impl AutoreadWatcherHandle {
    /// Send the desired watched set. Best-effort: a dropped task silently
    /// no-ops (shouldn't happen in production).
    pub fn sync(&self, watches: HashMap<PathBuf, HashSet<String>>) {
        let _ = self.cmd_tx.send(AutoreadWatcherCommand::Sync { watches });
    }

    /// Tell the task to exit. Idempotent.
    pub fn shutdown(&self) {
        let _ = self.cmd_tx.send(AutoreadWatcherCommand::Shutdown);
    }
}

/// Spawn the autoread watcher task on the LSP runtime. Returns the handle
/// `Editor` keeps plus the change receiver the host drains (AR.4). `Err` only
/// if `notify` itself fails to construct the OS watcher.
///
/// `wake` is the editor's `async_landed` notifier. It is a **required
/// parameter, not an option**: the change channel is drained by
/// `run_tick_pending`, which in production runs on the next keystroke or on
/// an `async_landed` wake. Without the wake an external change (a `git
/// checkout` from magit, a `git pull` in another terminal) sits in the
/// channel until the user happens to press a key. Threading it through
/// [`lattice_mode::inbound::make_inbound_raw`] bakes the wake into every
/// `send`, so it cannot be forgotten (paramount goal #4 — async-correct by
/// construction, not by discipline).
///
/// `make_inbound_raw` rather than `make_inbound` because the per-item work is
/// irreducibly `&mut Editor` (the reload rewrites buffer contents, cursor and
/// scroll), which a `FnMut(T) -> Vec<Effect>` handler cannot capture — the
/// case that constructor documents.
pub fn spawn_autoread_watcher_task(
    wake: std::sync::Arc<tokio::sync::Notify>,
) -> Result<
    (
        AutoreadWatcherHandle,
        mpsc::UnboundedReceiver<AutoreadChange>,
    ),
    notify::Error,
> {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel::<AutoreadWatcherCommand>();
    let (event_tx, event_rx) = mpsc::unbounded_channel::<NotifyEvent>();
    let (change_tx, change_rx) = lattice_mode::inbound::make_inbound_raw::<AutoreadChange>(wake);
    // The callback runs on notify's own worker thread; forward every event to
    // the tokio channel and filter inside the task (which holds the map).
    let watcher = RecommendedWatcher::new(
        move |res: notify::Result<NotifyEvent>| {
            if let Ok(ev) = res {
                let _ = event_tx.send(ev);
            }
        },
        notify::Config::default(),
    )?;
    lattice_runtime::runtime::spawn_on_lsp_runtime(async move {
        let mut task = AutoreadWatcherTask {
            watcher,
            watched_dirs: HashSet::new(),
            watches: HashMap::new(),
            change_tx,
        };
        task.run(cmd_rx, event_rx).await;
    });
    Ok((AutoreadWatcherHandle { cmd_tx }, change_rx))
}

/// In-task state, owned exclusively by the spawned task — no locks. The editor
/// talks to it only through [`AutoreadWatcherCommand`]s.
struct AutoreadWatcherTask {
    watcher: RecommendedWatcher,
    /// Directories with a live OS watch.
    watched_dirs: HashSet<PathBuf>,
    /// dir → the basenames in that dir the editor cares about (the event
    /// filter).
    watches: HashMap<PathBuf, HashSet<String>>,
    /// Wake-baked sender: every `send` notifies the editor's `async_landed`,
    /// so a change reaches the screen without a keystroke.
    change_tx: lattice_mode::inbound::InboundBus<AutoreadChange>,
}

impl AutoreadWatcherTask {
    async fn run(
        &mut self,
        mut cmd_rx: mpsc::UnboundedReceiver<AutoreadWatcherCommand>,
        mut event_rx: mpsc::UnboundedReceiver<NotifyEvent>,
    ) {
        loop {
            tokio::select! {
                cmd = cmd_rx.recv() => match cmd {
                    Some(AutoreadWatcherCommand::Sync { watches }) => self.sync(watches),
                    Some(AutoreadWatcherCommand::Shutdown) | None => break,
                },
                ev = event_rx.recv() => match ev {
                    Some(event) => self.dispatch(event),
                    None => break,
                },
            }
        }
    }

    /// Diff `target` against the live watch set: install a non-recursive watch
    /// per new dir, drop watches for dirs no longer wanted. Both `notify` calls
    /// are sync, so wrap them in `block_in_place` to avoid stalling the LSP
    /// runtime's reactor for sibling tasks.
    ///
    /// Each file that was not watched before is then reported once. The OS
    /// reports only what changes after its watch starts, and the host read the
    /// file before asking for the watch, so a change in between has no event
    /// to announce it. The host's fingerprint gate drops the report, for one
    /// `stat`, when nothing changed.
    fn sync(&mut self, target: HashMap<PathBuf, HashSet<String>>) {
        // Canonicalize dir keys so they match the paths `notify` reports.
        // macOS FSEvents resolves symlinks (`/var` → `/private/var`, and the
        // temp dir lives under one); inotify echoes the path passed to
        // `watch()`. Watching the canonical dir — and keying `watches` by it —
        // keeps event-parent lookups consistent on both. A dir that fails to
        // canonicalize (vanished) is dropped; its buffers fall back to the
        // host's on-activate `stat` (AR.3).
        let target: HashMap<PathBuf, HashSet<String>> = target
            .into_iter()
            .filter_map(|(dir, names)| std::fs::canonicalize(&dir).ok().map(|c| (c, names)))
            .collect();
        let target_dirs: HashSet<&PathBuf> = target.keys().collect();
        let stale: Vec<PathBuf> = self
            .watched_dirs
            .iter()
            .filter(|d| !target_dirs.contains(*d))
            .cloned()
            .collect();
        for d in stale {
            let _ = tokio::task::block_in_place(|| self.watcher.unwatch(&d));
            self.watched_dirs.remove(&d);
        }
        let new: Vec<PathBuf> = target
            .keys()
            .filter(|d| !self.watched_dirs.contains(*d))
            .cloned()
            .collect();
        for d in new {
            // NON-recursive: autoread watches individual parent dirs, never a
            // tree — this is what bounds cost to open buffers, not project size.
            match tokio::task::block_in_place(|| {
                self.watcher.watch(&d, RecursiveMode::NonRecursive)
            }) {
                Ok(()) => {
                    self.watched_dirs.insert(d);
                }
                Err(e) => {
                    // A failed watch downgrades that dir's buffers to the host's
                    // on-activate `stat` fallback (AR.3); log + skip, never
                    // panic. `debug!` — watch churn can burst.
                    tracing::debug!(dir = %d.display(), error = %e, "autoread: watch install failed");
                }
            }
        }
        let before = std::mem::replace(&mut self.watches, target);
        tokio::task::block_in_place(|| self.report_newly_watched(&before));
    }

    /// Report every watched file missing from `before`. One that is not on
    /// disk is left out: a new file's buffer has nothing to reload, and must
    /// not be told its file is gone.
    fn report_newly_watched(&self, before: &HashMap<PathBuf, HashSet<String>>) {
        for (dir, names) in &self.watches {
            let known = before.get(dir);
            for name in names {
                if known.is_some_and(|known| known.contains(name)) {
                    continue;
                }
                let path = dir.join(name);
                if path.exists() {
                    let _ = self.change_tx.send(AutoreadChange {
                        path,
                        kind: AutoreadChangeKind::Modified,
                    });
                }
            }
        }
    }

    /// Filter one event to the watched basenames and emit a change per match.
    fn dispatch(&self, event: NotifyEvent) {
        let Some(kind) = classify_autoread(&event) else {
            return;
        };
        for path in &event.paths {
            if path_is_watched(path, &self.watches) {
                let _ = self.change_tx.send(AutoreadChange {
                    path: path.clone(),
                    kind,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn temp_path(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        std::env::temp_dir().join(format!(
            "lattice-autoread-{}-{}-{}",
            tag,
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ))
    }

    #[test]
    fn classify_maps_create_modify_remove_and_ignores_access() {
        use notify::EventKind;
        use notify::event::{AccessKind, CreateKind, ModifyKind, RemoveKind};
        assert_eq!(
            classify_autoread(&NotifyEvent::new(EventKind::Create(CreateKind::File))),
            Some(AutoreadChangeKind::Modified)
        );
        assert_eq!(
            classify_autoread(&NotifyEvent::new(EventKind::Modify(ModifyKind::Any))),
            Some(AutoreadChangeKind::Modified)
        );
        assert_eq!(
            classify_autoread(&NotifyEvent::new(EventKind::Remove(RemoveKind::File))),
            Some(AutoreadChangeKind::Deleted)
        );
        assert_eq!(
            classify_autoread(&NotifyEvent::new(EventKind::Access(AccessKind::Read))),
            None
        );
    }

    #[test]
    fn path_is_watched_matches_dir_and_basename_only() {
        let mut names = HashSet::new();
        names.insert("main.rs".to_string());
        let mut watches = HashMap::new();
        watches.insert(PathBuf::from("/proj/src"), names);

        assert!(path_is_watched(Path::new("/proj/src/main.rs"), &watches));
        // Right dir, wrong basename (the O(1) filter that discards a busy
        // shared directory's other files).
        assert!(!path_is_watched(Path::new("/proj/src/other.rs"), &watches));
        // Right basename, wrong (unwatched) dir.
        assert!(!path_is_watched(Path::new("/proj/other/main.rs"), &watches));
    }

    /// How long a watcher that reports nothing is given before a test fails
    /// rather than hangs. No test waits this long when the watcher works.
    const REPORT_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);

    /// A directory holding `watched.txt`, by its resolved path, which is how
    /// the watcher reports it.
    fn watched_file(tag: &str) -> (PathBuf, PathBuf) {
        let dir = temp_path(tag);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = std::fs::canonicalize(&dir).unwrap();
        let file = dir.join("watched.txt");
        std::fs::write(&file, "v1\n").unwrap();
        (dir, file)
    }

    fn watch_of(dir: &Path, names: &[&str]) -> HashMap<PathBuf, HashSet<String>> {
        let names = names.iter().map(|n| (*n).to_string()).collect();
        HashMap::from([(dir.to_path_buf(), names)])
    }

    fn next_change(rx: &mut mpsc::UnboundedReceiver<AutoreadChange>) -> AutoreadChange {
        lattice_runtime::block_on(async { tokio::time::timeout(REPORT_LIMIT, rx.recv()).await })
            .expect("the watcher reported a change")
            .expect("change channel open")
    }

    /// The OS says nothing of a change made before its watch started, so a
    /// file is reported when its watch is in place, whether or not it changed.
    #[test]
    fn a_file_is_reported_once_its_watch_is_in_place() {
        let (dir, file) = watched_file("watch-initial");
        let (handle, mut rx) =
            spawn_autoread_watcher_task(std::sync::Arc::new(tokio::sync::Notify::new()))
                .expect("spawn watcher");
        handle.sync(watch_of(&dir, &["watched.txt", "not-written-yet.txt"]));

        let change = next_change(&mut rx);
        assert_eq!(change.path, file);
        assert_eq!(change.kind, AutoreadChangeKind::Modified);

        // A file added to a directory already watched is new to the watcher
        // too: until now it filtered that name out.
        let second = dir.join("second.txt");
        std::fs::write(&second, "v1\n").unwrap();
        handle.sync(watch_of(&dir, &["watched.txt", "second.txt"]));
        // macOS may still be reporting the first file's creation.
        while next_change(&mut rx).path != second {}
        handle.shutdown();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn watcher_emits_change_on_external_write() {
        let (dir, file) = watched_file("watch-integ");
        let (handle, mut rx) =
            spawn_autoread_watcher_task(std::sync::Arc::new(tokio::sync::Notify::new()))
                .expect("spawn watcher");
        handle.sync(watch_of(&dir, &["watched.txt"]));
        // The first report says the watch is in place, so the write that
        // follows is one the OS has to announce.
        let _ = next_change(&mut rx);
        std::fs::write(&file, "v2-changed\n").unwrap();

        let change = next_change(&mut rx);
        handle.shutdown();
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(change.path, file);
        assert_eq!(change.kind, AutoreadChangeKind::Modified);
    }

    /// An external write must **wake the editor**, not merely queue a change.
    ///
    /// `drain_autoread_changes` runs inside `run_tick_pending`, which in
    /// production is reached two ways: the tail of `App::apply` (i.e. the
    /// next keystroke) and the actor's `async_landed` select arm. Without the
    /// wake a `git checkout` (or any external edit) sits in the channel until
    /// the user happens to press a key.
    ///
    /// The change is in the channel either way, so a test that only receives
    /// it does not catch a missing wake. This one asserts on the wake.
    #[test]
    fn watcher_wakes_the_editor_on_external_write() {
        let (dir, file) = watched_file("watch-wake");
        let wake = std::sync::Arc::new(tokio::sync::Notify::new());
        let (handle, _rx) =
            spawn_autoread_watcher_task(std::sync::Arc::clone(&wake)).expect("spawn watcher");
        let woken = || {
            lattice_runtime::block_on(async {
                tokio::time::timeout(REPORT_LIMIT, wake.notified()).await
            })
            .is_ok()
        };
        handle.sync(watch_of(&dir, &["watched.txt"]));
        assert!(woken(), "a watch in place reports its file");
        std::fs::write(&file, "v2-changed\n").unwrap();

        let woke = woken();
        handle.shutdown();
        std::fs::remove_dir_all(&dir).ok();
        assert!(
            woke,
            "external write must wake the editor; without it the reload \
             waits for the next keystroke",
        );
    }
}
