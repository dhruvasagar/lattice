//! Layer 2 VCS subsystem — auto-inline-diff against HEAD.
//!
//! Automatically registers a `DiffSession` with a `GitBaseline`
//! (file content at HEAD) when a file is opened inside a git
//! repository. Gutter signs appear immediately, showing changes
//! since the last commit, and follow HEAD when it moves ([`head_watch`]).
//!
//! Controlled by the `git.auto-head-diff` typed option.
//!
//! See `docs/dev/architecture/magit.md` §3 (three-layer model)
//! and `docs/dev/operations/slice-plans/magit.md` VCS.2.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lattice_core::BufferId;
use lattice_diff::subsystem::{BufferSource, BufferTextProvider, DiffDescriptor, DiffSubsystem};
use lattice_protocol::event::{Event, EventKind};
use lattice_runtime::EventBus;
use lattice_vcs::{BlobId, Repository};

use self::baseline::GitBaseline;
use self::head_watch::{HeadWatch, WatchDir};

pub mod baseline;
mod head_watch;
pub mod options;

/// A buffer this subsystem diffs against HEAD. The `BufferId` is the map
/// key.
///
/// An explicit diff (`:diffsplit`, magit's `dv`, a conflict opened for
/// resolution) needs the buffer to itself: a buffer can be in one session,
/// and the HEAD session occupies it from the moment the file opens. So
/// the HEAD session steps aside ([`VcsSubsystem::yield_buffer`]) and is
/// re-armed from what is kept here once the explicit diff ends
/// ([`VcsSubsystem::reclaim`]).
struct TrackedSession {
    workdir: std::path::PathBuf,
    rel_path: std::path::PathBuf,
    /// The HEAD session is not registered: an explicit diff holds the
    /// buffer.
    yielded: bool,
    /// Where the repository keeps HEAD and its refs, watched while the
    /// file is tracked.
    head_dirs: Vec<WatchDir>,
    /// What HEAD held for the file when HEAD was last read for it. HEAD
    /// moving recomputes the gutter only when this changes.
    at_head: AtHead,
}

/// A file's content at HEAD, as far as it is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AtHead {
    /// HEAD could not be read: the next move recomputes, whatever it did.
    Unknown,
    /// The file's blob at HEAD; `None` when HEAD does not hold the file.
    Known(Option<BlobId>),
}

/// What HEAD holds for `rel_path` in `repo`.
fn at_head(repo: &Repository, rel_path: &Path) -> AtHead {
    match repo.head_blobs(&[rel_path]) {
        Ok(blobs) => blobs.first().map_or(AtHead::Unknown, |b| AtHead::Known(*b)),
        Err(e) => {
            tracing::debug!(
                target: "lattice_host::vcs",
                path = %rel_path.display(),
                error = %e,
                "cannot read the file at HEAD; its gutter follows every HEAD move",
            );
            AtHead::Unknown
        }
    }
}

/// The buffer a document event is about.
///
/// The host publishes these events with the BUFFER's id in the `id` slot
/// (`Editor::publish_document_opened_for_active`), and every consumer —
/// LSP, the agent's state cache, plugins over WIT — reads it that way.
/// This subsystem used to resolve it as a document-handle id instead,
/// which matched only while the two counters happened to agree: a file
/// opened once they had drifted apart (any synthetic buffer, or a second
/// editor in the same process) silently got no gutter signs.
fn buffer_of(id: lattice_protocol::ids::DocumentId) -> Option<BufferId> {
    u32::try_from(id.raw()).ok().map(BufferId)
}

/// The descriptor of `buffer_id`'s diff against HEAD: the file at HEAD,
/// then the buffer's live text.
///
/// Both sides, as every diff has. With the HEAD side alone the engine has
/// nothing to compare and returns no hunks, which is how the gutter showed
/// nothing for every tracked file.
fn head_descriptor(
    buffer_id: BufferId,
    workdir: &std::path::Path,
    rel_path: &std::path::Path,
    text: &Arc<dyn BufferTextProvider>,
) -> DiffDescriptor {
    let head = Arc::new(GitBaseline::new(
        workdir.to_path_buf(),
        "HEAD",
        rel_path.to_path_buf(),
    ));
    let current = Arc::new(BufferSource::new(Arc::clone(text), buffer_id));
    DiffDescriptor {
        sources: vec![head, current],
        watch: vec![buffer_id],
        participants: vec![buffer_id],
    }
}

/// The VCS subsystem — watches for document open/close events and
/// auto-registers diff sessions against git HEAD.
pub struct VcsSubsystem {
    sessions: std::sync::Mutex<HashMap<BufferId, TrackedSession>>,
    /// Reads a buffer's live text: the current side of each comparison.
    text: Arc<dyn BufferTextProvider>,
}

type Sessions = HashMap<BufferId, TrackedSession>;

/// The subsystem held still while an explicit diff takes buffers over.
///
/// The drainer registers a HEAD session on its own thread when a file
/// opens, and an explicit diff opens the file it diffs against just before
/// claiming it. Without a hold the drainer can land between the claim and
/// the registration: the file then has a HEAD session the claim never saw,
/// and the explicit diff is refused as overlapping. The drainer decides and
/// registers under the same lock, so while a hold lives it either finished
/// first (its session is yielded here) or runs after (and sees the explicit
/// session, so it steps aside on its own).
pub struct VcsHold<'a> {
    sessions: std::sync::MutexGuard<'a, Sessions>,
    text: &'a Arc<dyn BufferTextProvider>,
}

impl VcsHold<'_> {
    /// [`VcsSubsystem::yield_buffer`], under the hold.
    pub fn yield_buffer(&mut self, buffer_id: BufferId, diff_subsystem: &DiffSubsystem) -> bool {
        yield_in(&mut self.sessions, buffer_id, diff_subsystem)
    }

    /// [`VcsSubsystem::reclaim`], under the hold.
    pub fn reclaim(&mut self, buffer_id: BufferId, diff_subsystem: &Arc<DiffSubsystem>) {
        reclaim_in(&mut self.sessions, self.text, buffer_id, diff_subsystem);
    }
}

fn yield_in(sessions: &mut Sessions, buffer_id: BufferId, diff_subsystem: &DiffSubsystem) -> bool {
    match sessions.get_mut(&buffer_id) {
        Some(tracked) if !tracked.yielded => {
            tracked.yielded = true;
            diff_subsystem.drop_session(buffer_id);
            true
        }
        _ => false,
    }
}

fn reclaim_in(
    sessions: &mut Sessions,
    text: &Arc<dyn BufferTextProvider>,
    buffer_id: BufferId,
    diff_subsystem: &Arc<DiffSubsystem>,
) {
    let Some(tracked) = sessions.get_mut(&buffer_id) else {
        return;
    };
    if !tracked.yielded || diff_subsystem.lookup_diff_for(buffer_id).is_some() {
        return;
    }
    tracked.yielded = false;
    diff_subsystem.register_gutter_with_sources(
        buffer_id,
        lattice_diff::DiffAlgorithm::Histogram,
        head_descriptor(buffer_id, &tracked.workdir, &tracked.rel_path, text),
    );
    // The file may have changed while the explicit diff held it.
    diff_subsystem.note_buffer_edited(buffer_id);
}

/// Dropped on editor teardown; unsubscribes the event bus and aborts
/// the drainer task.
pub struct VcsSubscriptionGuard {
    subsystem: Arc<VcsSubsystem>,
    bus: Arc<EventBus>,
    subscription: lattice_runtime::SubscriptionId,
    drainer: tokio::task::JoinHandle<()>,
}

impl Drop for VcsSubscriptionGuard {
    fn drop(&mut self) {
        self.bus.unsubscribe(self.subscription);
        self.drainer.abort();
    }
}

impl std::fmt::Debug for VcsSubscriptionGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VcsSubscriptionGuard")
            .field("subscription", &self.subscription)
            .finish_non_exhaustive()
    }
}

impl VcsSubscriptionGuard {
    /// The subsystem this guard binds.
    pub fn subsystem(&self) -> &VcsSubsystem {
        &self.subsystem
    }

    /// The subsystem, shared: for a [`VcsSubsystem::hold`] that must
    /// outlive a borrow of whatever owns this guard.
    pub fn subsystem_handle(&self) -> &Arc<VcsSubsystem> {
        &self.subsystem
    }
}

impl VcsSubsystem {
    /// `text` reads a buffer's live text, the side each HEAD comparison
    /// diffs against.
    pub fn new(text: Arc<dyn BufferTextProvider>) -> Self {
        Self {
            sessions: std::sync::Mutex::new(HashMap::new()),
            text,
        }
    }

    /// Let an explicit diff have `buffer_id`: drop its HEAD session, and
    /// remember to re-arm it. False when the subsystem does not diff the
    /// buffer, or has already stepped aside.
    pub fn yield_buffer(&self, buffer_id: BufferId, diff_subsystem: &DiffSubsystem) -> bool {
        self.hold()
            .is_some_and(|mut hold| hold.yield_buffer(buffer_id, diff_subsystem))
    }

    /// Hold the subsystem still across an explicit diff's claim and its
    /// registration; see [`VcsHold`]. `None` when the lock is poisoned.
    pub fn hold(&self) -> Option<VcsHold<'_>> {
        self.sessions.lock().ok().map(|sessions| VcsHold {
            sessions,
            text: &self.text,
        })
    }

    /// True when `buffer_id`'s session is this subsystem's diff against
    /// HEAD, one an explicit diff may take over.
    pub fn holds_head_diff(&self, buffer_id: BufferId) -> bool {
        self.sessions
            .lock()
            .is_ok_and(|s| s.get(&buffer_id).is_some_and(|t| !t.yielded))
    }

    /// Re-arm `buffer_id`'s HEAD session, if it stepped aside and nothing
    /// else holds the buffer now. Safe to call on any buffer.
    pub fn reclaim(&self, buffer_id: BufferId, diff_subsystem: &Arc<DiffSubsystem>) {
        if let Some(mut hold) = self.hold() {
            hold.reclaim(buffer_id, diff_subsystem);
        }
    }

    /// HEAD or a branch moved, at one of `paths`, or anywhere when `rescan`
    /// (the watcher lost events): recompute the gutter of each file tracked
    /// in that repository whose content at HEAD changed. The rest already
    /// compare with the right content, so a commit recomputes the files it
    /// committed, not every file open.
    ///
    /// One read of HEAD's tree per repository, in process and off the async
    /// runtime. A stepped-aside file's diff is the explicit diff's: what
    /// HEAD holds for it is noted, so it is right once the file is
    /// re-armed, but nothing is recomputed.
    async fn head_moved(
        &self,
        paths: &[PathBuf],
        rescan: bool,
        diff_subsystem: &Arc<DiffSubsystem>,
    ) {
        let mut repos: HashMap<PathBuf, Vec<(BufferId, PathBuf)>> = HashMap::new();
        {
            let Ok(sessions) = self.sessions.lock() else {
                return;
            };
            for (id, t) in sessions.iter() {
                if rescan
                    || paths
                        .iter()
                        .any(|p| head_watch::moves_head(p, &t.head_dirs))
                {
                    repos
                        .entry(t.workdir.clone())
                        .or_default()
                        .push((*id, t.rel_path.clone()));
                }
            }
        }
        let mut recompute: Vec<BufferId> = Vec::new();
        for (workdir, files) in repos {
            let rel: Vec<PathBuf> = files.iter().map(|(_, p)| p.clone()).collect();
            let blobs = tokio::task::spawn_blocking(move || {
                let paths: Vec<&Path> = rel.iter().map(PathBuf::as_path).collect();
                Repository::discover(&workdir)
                    .and_then(|repo| repo.head_blobs(&paths))
                    .map_err(|e| {
                        tracing::debug!(
                            target: "lattice_host::vcs",
                            workdir = %workdir.display(),
                            error = %e,
                            "cannot read HEAD; recomputing every gutter in the repository",
                        );
                    })
                    .ok()
            })
            .await
            .ok()
            .flatten();
            let Ok(mut sessions) = self.sessions.lock() else {
                return;
            };
            for (i, (buffer_id, _)) in files.iter().enumerate() {
                // Closed while HEAD was read.
                let Some(tracked) = sessions.get_mut(buffer_id) else {
                    continue;
                };
                let now = blobs
                    .as_ref()
                    .and_then(|b| b.get(i))
                    .map_or(AtHead::Unknown, |b| AtHead::Known(*b));
                let unchanged = matches!(now, AtHead::Known(_)) && now == tracked.at_head;
                tracked.at_head = now;
                if !unchanged && !tracked.yielded {
                    recompute.push(*buffer_id);
                }
            }
        }
        tracing::debug!(
            target: "lattice_host::vcs",
            files = recompute.len(),
            "HEAD moved; recomputing the gutters whose file it changed",
        );
        for buffer_id in recompute {
            diff_subsystem.note_buffer_edited(buffer_id);
        }
    }

    /// Bind the subsystem to the event bus. Spawns a drainer task
    /// that listens for `DocumentOpened` / `DocumentClosed` events
    /// and auto-registers / tears down diff sessions.
    ///
    /// Returns a guard whose `Drop` cleans up the subscription + task.
    pub fn bind(
        self: Arc<Self>,
        bus: Arc<EventBus>,
        diff_subsystem: Arc<DiffSubsystem>,
        config: Arc<lattice_config::ConfigRegistry>,
    ) -> VcsSubscriptionGuard {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Event>();

        let subscription = bus.subscribe(
            lattice_runtime::EventFilter::kinds(vec![
                EventKind::DocumentOpened,
                EventKind::DocumentClosed,
            ]),
            lattice_runtime::SubscriptionTarget::Channel(tx),
        );

        let this = Arc::clone(&self);
        let drainer = tokio::task::spawn(async move {
            let this = this;
            let (moved_tx, mut moved) = tokio::sync::mpsc::unbounded_channel::<Vec<PathBuf>>();
            let mut head_watch = HeadWatch::new(moved_tx);
            loop {
                let event = tokio::select! {
                    event = rx.recv() => match event {
                        Some(event) => event,
                        None => break,
                    },
                    Some(mut paths) = moved.recv() => {
                        // A commit writes several of the watched files; one
                        // read of HEAD covers them all.
                        let mut rescan = paths.is_empty();
                        while let Ok(more) = moved.try_recv() {
                            rescan |= more.is_empty();
                            paths.extend(more);
                        }
                        this.head_moved(&paths, rescan, &diff_subsystem).await;
                        continue;
                    }
                };
                match event {
                    Event::DocumentOpened { id, path, .. } => {
                        let Some(path) = path else { continue };

                        // Check option
                        let auto = config
                            .get_typed::<options::GitAutoHeadDiff>()
                            .map(|v| *v)
                            .unwrap_or(true);
                        if !auto {
                            continue;
                        }

                        let Some(buffer_id) = buffer_of(id) else {
                            continue;
                        };

                        // Discover git repo. `gix::discover` requires a
                        // directory — `path` is the opened file itself, so
                        // start from its parent (bug fix: this previously
                        // always failed with "not a directory", meaning
                        // auto-head-diff gutter signs never appeared for
                        // any file).
                        let Some(parent) = path.parent() else {
                            continue;
                        };
                        let repo = match Repository::discover(parent) {
                            Ok(r) => r,
                            Err(_) => continue, // not in a git repo
                        };

                        let workdir = match repo.workdir() {
                            Some(w) => w.to_path_buf(),
                            None => continue,
                        };
                        let head_dirs = head_watch::head_dirs(&repo);

                        // Compute path relative to repo root
                        let Some(rel_path) = repo.relative_path(&path) else {
                            tracing::debug!(
                                target: "lattice_host::vcs",
                                path = %path.display(),
                                workdir = %workdir.display(),
                                "no gutter: the file is outside the repository found for it",
                            );
                            continue;
                        };

                        // Only a file git tracks has a HEAD to compare
                        // with. For any other, `HEAD:path` does not exist,
                        // the baseline would be empty, and every line
                        // would be marked added: an ignored build output,
                        // a new file not yet `git add`ed.
                        if !repo.tracks(&rel_path) {
                            tracing::debug!(
                                target: "lattice_host::vcs",
                                path = %path.display(),
                                "no gutter: git does not track the file",
                            );
                            continue;
                        }

                        // Watched before HEAD is read for the file, so a
                        // commit landing after the read is seen.
                        head_watch.add(&head_dirs);
                        let at_head = at_head(&repo, &rel_path);

                        // A file opened BY an explicit diff (`:diffsplit`
                        // opening its other side, a conflict opening the
                        // working file) is already in that session by the
                        // time this event lands. Registering here would
                        // replace that session's descriptor with HEAD's, so
                        // the file is tracked as stepped aside instead, and
                        // re-armed once the explicit diff ends. Its own HEAD
                        // session does not count: a second open event only
                        // registers that again.
                        //
                        // Decided and registered under the lock, so an
                        // explicit diff's claim ([`VcsHold`]) sees either
                        // all of it or none.
                        let Ok(mut sessions) = this.sessions.lock() else {
                            head_watch.remove(&head_dirs);
                            continue;
                        };
                        let yielded = diff_subsystem.lookup_diff_for(buffer_id).is_some();
                        if !yielded {
                            diff_subsystem.register_gutter_with_sources(
                                buffer_id,
                                lattice_diff::DiffAlgorithm::Histogram,
                                head_descriptor(buffer_id, &workdir, &rel_path, &this.text),
                            );
                            // A session computes on an edit to a buffer it
                            // watches, and the file opened before this
                            // session existed. Without a first compute its
                            // changes against HEAD stay out of the gutter
                            // until the user types.
                            diff_subsystem.note_buffer_edited(buffer_id);
                        }
                        let previous = sessions.insert(
                            buffer_id,
                            TrackedSession {
                                workdir,
                                rel_path,
                                yielded,
                                head_dirs,
                                at_head,
                            },
                        );
                        if let Some(previous) = previous {
                            head_watch.remove(&previous.head_dirs);
                        }
                    }
                    Event::DocumentClosed { id } => {
                        let Some(buffer_id) = buffer_of(id) else {
                            continue;
                        };
                        let Ok(mut sessions) = this.sessions.lock() else {
                            continue;
                        };
                        let Some(tracked) = sessions.remove(&buffer_id) else {
                            continue;
                        };
                        head_watch.remove(&tracked.head_dirs);
                        // A stepped-aside buffer's session is the explicit
                        // diff's, not ours to drop.
                        if !tracked.yielded {
                            diff_subsystem.drop_session(buffer_id);
                        }
                    }
                    _ => {}
                }
            }
        });

        VcsSubscriptionGuard {
            subsystem: self,
            bus,
            subscription,
            drainer,
        }
    }
}

#[cfg(test)]
mod tests {
    // The editor-level behaviour (the gutter signs, `:diffsplit` taking a
    // file over) is tested through the editor; this is the subsystem's own
    // concurrency contract.
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;
    use std::time::Duration;

    /// No buffers: this test is about who registers, not what is diffed.
    #[derive(Debug)]
    struct NoText;
    impl BufferTextProvider for NoText {
        fn buffer_rope(&self, _id: BufferId) -> Option<ropey::Rope> {
            None
        }
    }

    /// A file opened just before an explicit diff claims it: the drainer's
    /// HEAD registration must not land between the claim and the
    /// registration. With the hold alive the drainer waits; once it runs it
    /// finds the explicit diff and steps aside, leaving that diff alone.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_held_claim_keeps_the_drainer_out_until_the_diff_registers() {
        let dir = tempfile::tempdir().unwrap();
        let init = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(dir.path())
            .status()
            .unwrap();
        assert!(init.success());
        let workdir = Repository::discover(dir.path())
            .unwrap()
            .workdir()
            .unwrap()
            .to_path_buf();
        std::fs::write(workdir.join("f.txt"), "text\n").unwrap();
        // Tracked, so the drainer would register it.
        let add = std::process::Command::new("git")
            .args(["add", "-f", "f.txt"])
            .current_dir(&workdir)
            .status()
            .unwrap();
        assert!(add.success());

        let bus = Arc::new(EventBus::new());
        let diff = Arc::new(DiffSubsystem::default());
        let vcs = Arc::new(VcsSubsystem::new(Arc::new(NoText)));
        let _guard = Arc::clone(&vcs).bind(
            Arc::clone(&bus),
            Arc::clone(&diff),
            Arc::new(lattice_config::ConfigRegistry::new()),
        );
        let buffer = BufferId(7);

        let hold = vcs.hold().unwrap();
        bus.publish(Event::DocumentOpened {
            id: lattice_protocol::ids::DocumentId::new(7),
            path: Some(workdir.join("f.txt")),
            version: 0,
            text: "text\n".into(),
        });
        // Long enough for an unheld drainer to discover the repository
        // and register; a held one cannot, however long this is.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            diff.lookup_session_for(buffer).is_none(),
            "the drainer registered HEAD while the claim was held"
        );
        // The explicit diff registers (its descriptor's shape is not the
        // point), then lets go.
        let explicit = diff.register_with_sources(
            buffer,
            lattice_diff::DiffAlgorithm::Histogram,
            head_descriptor(buffer, &workdir, std::path::Path::new("f.txt"), &vcs.text),
        );
        drop(hold);

        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !vcs.sessions.lock().unwrap().contains_key(&buffer) {
            assert!(
                std::time::Instant::now() < deadline,
                "the drainer never ran"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(
            !vcs.holds_head_diff(buffer),
            "the drainer saw the explicit diff and stepped aside"
        );
        let now = diff.lookup_session_for(buffer).unwrap();
        assert!(
            Arc::ptr_eq(&now, &explicit),
            "the explicit diff is untouched"
        );
    }
}
