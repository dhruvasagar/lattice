//! Opening a file without reading it on the editor actor.
//!
//! An open reads its file on a blocking thread and waits for it for at most
//! a grace period, [`OPEN_GRACE`]. A read that lands in time finishes the open
//! as it always has. One that does not shows a *loading buffer*: the file's
//! buffer, with its path and no text, read-only, saying it is loading in its
//! headerline. When the read lands its document is moved into that buffer
//! ([`lattice_core::Document::fill`]), so the buffer keeps its id and nothing
//! has to find a pane to land in. Design:
//! `docs/dev/architecture/async-open.md` §6.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use lattice_core::on_disk::OnDiskFingerprint;
use lattice_core::{BufferId, CoreError, CoreResult, Document};
use lattice_mode::{CapabilitySet, LifecycleFuture, Mode, ModeContext, ModeId, ModeKind};
use tokio::sync::Notify;

use crate::action::EchoLevel;
use crate::dispatch::{CursorTarget, RendererSignal};
use crate::editor::Editor;

/// How long an open waits for its file before showing a loading buffer.
///
/// One frame at 120 Hz, under one at 60 Hz. A fixed time rather than the
/// display's rate, which the terminal peer cannot know. An open that lands
/// within it looks exactly as it did before opens were read off the actor.
pub const OPEN_GRACE: Duration = Duration::from_millis(8);

/// What a read gives back.
pub(crate) type ReadResult = CoreResult<Read>;

/// A file read, with what every open derives from its text worked out
/// where it was read. On a large file the text copy and its hash cost more
/// than the read; done here, neither is the actor's, and an open that waits
/// within its grace does not wait for them twice.
pub(crate) struct Read {
    pub(crate) document: Document,
    /// The file did not exist; the document is empty and new.
    pub(crate) is_new: bool,
    /// The document's text, for the parse and `DocumentOpened`.
    pub(crate) text: String,
    /// The file as read, the baseline autoread compares changes against.
    pub(crate) fingerprint: OnDiskFingerprint,
}

impl Read {
    /// Take `document` as the file's, working out its text and its
    /// fingerprint from `stat`, the file's metadata taken before the read.
    pub(crate) fn new(document: Document, is_new: bool, stat: Option<&std::fs::Metadata>) -> Self {
        let text = document.text();
        let fingerprint = OnDiskFingerprint::from_metadata_and_text(stat, &text);
        Self {
            document,
            is_new,
            text,
            fingerprint,
        }
    }

    /// Put `seed` into a new file's document, as `do_edit_seeded` asks, and
    /// work its text out again. An ordinary edit, so the buffer is modified.
    pub(crate) fn seed(&mut self, seed: &str, path: &Path) -> CoreResult<()> {
        let insert =
            lattice_protocol::edit::Edit::insert(lattice_protocol::position::Position::ZERO, seed);
        self.document.apply_edit(insert)?;
        self.text = self.document.text();
        self.fingerprint = OnDiskFingerprint::from_path_and_text(path, &self.text);
        Ok(())
    }
}

/// A file being read on a blocking thread.
pub(crate) struct FileRead {
    rx: mpsc::Receiver<ReadResult>,
    /// When the open stops waiting. `None` waits however long the read takes.
    deadline: Option<Instant>,
}

/// Whether a read landed within its grace period.
pub(crate) enum Waited {
    Ready(Box<ReadResult>),
    Pending(FileRead),
}

impl FileRead {
    /// Start reading `path` and wake the editor when it lands.
    ///
    /// The wake is sent by the reader itself, after the result, so a read
    /// that outlasts the grace period reaches the screen without a keypress.
    /// A read that lands in time wakes the editor once for nothing, which
    /// costs one idle tick.
    pub(crate) fn start(path: PathBuf, grace: Duration, wake: Arc<Notify>) -> Self {
        Self::start_until(path, Instant::now().checked_add(grace), wake)
    }

    /// [`Self::start`], waited for until `deadline` rather than for a grace
    /// from now: reads started together share one. `None` waits however long
    /// the read takes.
    pub(crate) fn start_until(path: PathBuf, deadline: Option<Instant>, wake: Arc<Notify>) -> Self {
        let (tx, rx) = mpsc::sync_channel(1);
        lattice_runtime::runtime::spawn_blocking_on_lsp_runtime(move || {
            let stat = std::fs::metadata(&path).ok();
            let read = Document::open_or_new(&path)
                .map(|(document, is_new)| Read::new(document, is_new, stat.as_ref()));
            if tx.send(read).is_ok() {
                wake.notify_one();
            }
        });
        Self { rx, deadline }
    }

    /// Wait for the read until its deadline.
    pub(crate) fn wait(self) -> Waited {
        let landed = match self.deadline {
            None => self.rx.recv().map_err(|_| ()),
            Some(deadline) => {
                match self
                    .rx
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                {
                    Ok(result) => Ok(result),
                    Err(mpsc::RecvTimeoutError::Timeout) => return Waited::Pending(self),
                    Err(mpsc::RecvTimeoutError::Disconnected) => Err(()),
                }
            }
        };
        Waited::Ready(Box::new(landed.unwrap_or_else(|()| Err(reader_stopped()))))
    }

    /// The read's result if it has landed.
    fn try_take(&self) -> Option<ReadResult> {
        match self.rx.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(reader_stopped())),
        }
    }
}

/// A reader thread that ended without sending: it panicked, or the runtime
/// is shutting down.
fn reader_stopped() -> CoreError {
    CoreError::Io(std::io::Error::other(
        "the file reader stopped before it finished",
    ))
}

/// Whether `a` and `b` name one file. The watcher reports canonical paths;
/// a buffer's may not be.
fn same_file(a: &Path, b: &Path) -> bool {
    a == b
        || std::fs::canonicalize(a)
            .ok()
            .is_some_and(|a| std::fs::canonicalize(b).ok() == Some(a))
}

/// Why a buffer whose file has not been read refuses to be written.
pub(crate) fn unread_refusal() -> lattice_runtime::RuntimeError {
    lattice_runtime::RuntimeError::Core(CoreError::Io(std::io::Error::other(
        "the file has not been read into this buffer; nothing written",
    )))
}

/// A buffer waiting for its file: shown before the file was read, or being
/// read again (`:e!`).
struct Loading {
    read: FileRead,
    opening: Opening,
}

/// What a read is for, and what to do with it when it lands.
struct Opening {
    buffer: BufferId,
    handle: Arc<dyn lattice_runtime::Document>,
    path: PathBuf,
    /// The file is read again into a buffer that holds its earlier text,
    /// rather than into one shown empty before its first read.
    reload: bool,
    /// Text for a file that turns out not to exist yet (`do_edit_seeded`).
    seed: Option<String>,
    /// Where a jump into the buffer asked the cursor to go; the last one
    /// asked for wins, as it would have on loaded text.
    cursor: Option<CursorTarget>,
    /// Minors asked for on the buffer, activated after its major.
    minors: Vec<ModeId>,
}

/// A changed file autoread is reading, to weigh against its buffer.
struct Check {
    buffer: BufferId,
    path: PathBuf,
    read: FileRead,
    /// The buffer's fingerprint when the read started. A buffer that has
    /// synced with disk since (a save, a reload) has moved past the read.
    since: Option<OnDiskFingerprint>,
}

/// The editor's opens that have not landed, and how long an open waits.
pub struct FileOpens {
    grace: Duration,
    loading: Vec<Loading>,
    /// Autoread's reads of changed files. Their buffers are not marked
    /// loading: one may be being typed in, and its edits are what the read
    /// is weighed against.
    checks: Vec<Check>,
    /// Reads started ahead of their opens, by the path the open will name.
    prestarted: std::collections::HashMap<PathBuf, FileRead>,
}

impl std::fmt::Debug for FileOpens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileOpens")
            .field("grace", &self.grace)
            .field("loading", &self.loading.len())
            .field("checks", &self.checks.len())
            .field("prestarted", &self.prestarted.len())
            .finish()
    }
}

impl Default for FileOpens {
    fn default() -> Self {
        Self {
            grace: default_grace(),
            loading: Vec::new(),
            checks: Vec::new(),
            prestarted: std::collections::HashMap::new(),
        }
    }
}

/// [`OPEN_GRACE`], except in a test build, where an open waits for its read
/// however long it takes. Thousands of tests open a file and read it at
/// once; on a loaded machine any of them could otherwise land in the slow
/// path. The slow path is tested by setting the grace to zero, which is as
/// deterministic.
fn default_grace() -> Duration {
    if cfg!(any(test, feature = "deterministic-open")) {
        Duration::MAX
    } else {
        OPEN_GRACE
    }
}

/// The minor on a buffer whose file has not been read, or could not be.
///
/// It makes the buffer read-only: `ReadOnly` gates typing and a plain `:w`,
/// and the read-only runner registered for this mode refuses the operators.
/// A save matters most: the buffer's text is empty, and writing it would
/// truncate the file.
pub struct LoadingMode;

impl LoadingMode {
    pub fn mode_id() -> ModeId {
        ModeId::new("loading-mode")
    }
}

impl Mode for LoadingMode {
    type Guard = ();
    fn id(&self) -> ModeId {
        Self::mode_id()
    }
    fn kind(&self) -> ModeKind {
        ModeKind::Minor
    }
    fn options(&self) -> lattice_config::OptionOverrideSet {
        lattice_config::overrides! {
            lattice_config::ReadOnly = true,
        }
    }
    fn required_capabilities(&self) -> CapabilitySet {
        CapabilitySet::empty()
    }
    fn on_activate(&self, _ctx: ModeContext) -> LifecycleFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

/// The headerline provider a loading buffer carries.
const LOADING_HEADERLINE_PROVIDER_ID: lattice_cells::ProviderId = 0x6c6f_6164_696e_6768; // "loadingh"

impl Editor {
    /// How long an open waits for its file before showing a loading buffer.
    /// [`OPEN_GRACE`] unless changed; a test sets zero to take the slow path.
    pub fn set_open_grace(&mut self, grace: Duration) {
        self.file_opens.grace = grace;
    }

    /// Whether `buffer` is still waiting for its file.
    pub fn is_loading(&self, buffer: BufferId) -> bool {
        self.file_opens
            .loading
            .iter()
            .any(|l| l.opening.buffer == buffer)
    }

    /// Whether `buffer` does not hold its file's text: still loading, or its
    /// read failed. Such a buffer refuses writes and edits made to the
    /// file's text, which would land in, or be saved from, the empty text
    /// in its place.
    pub fn is_unread(&self, buffer: BufferId) -> bool {
        self.active_modes
            .get(&buffer)
            .is_some_and(|modes| modes.is_active(LoadingMode::mode_id()))
    }

    /// Hold `target` for `buffer`'s fill if it is still loading. `false` when
    /// it is not, and the caller lands the cursor itself.
    pub(crate) fn hold_cursor_for_fill(&mut self, buffer: BufferId, target: CursorTarget) -> bool {
        match self.unfilled_mut(buffer) {
            Some(loading) => {
                loading.cursor = Some(target);
                true
            }
            None => false,
        }
    }

    /// Hold `minor` for `buffer`'s fill if it is still loading. `false` when
    /// it is not, and the caller activates it itself.
    pub(crate) fn hold_minor_for_fill(&mut self, buffer: BufferId, minor: ModeId) -> bool {
        match self.unfilled_mut(buffer) {
            Some(loading) => {
                if !loading.minors.contains(&minor) {
                    loading.minors.push(minor);
                }
                true
            }
            None => false,
        }
    }

    /// The opening of `buffer` if it is waiting for its first text. A buffer
    /// being read again has its earlier text and its modes, so a jump lands
    /// in it at once and the fill clamps the cursor to the new text.
    fn unfilled_mut(&mut self, buffer: BufferId) -> Option<&mut Opening> {
        self.file_opens
            .loading
            .iter_mut()
            .map(|loading| &mut loading.opening)
            .find(|opening| opening.buffer == buffer && !opening.reload)
    }

    /// Start reading `path` off the actor, under this editor's grace period,
    /// or take the read [`Self::prestart_file_reads`] started for it.
    pub(crate) fn start_file_read(&mut self, path: PathBuf) -> FileRead {
        match self.file_opens.prestarted.remove(&path) {
            Some(read) => read,
            None => FileRead::start(path, self.file_opens.grace, self.async_landed.clone()),
        }
    }

    /// Start reading every one of `paths` now, under one grace period, for
    /// opens about to be made one after another (a layout's file panes).
    /// Each open then waits only for what is left of the one period, so
    /// four slow files hold the actor one grace, not four. Each path must be
    /// the one the open will name; an open of another path reads afresh.
    pub(crate) fn prestart_file_reads(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        let deadline = Instant::now().checked_add(self.file_opens.grace);
        for path in paths {
            if self.file_opens.prestarted.contains_key(&path) {
                continue;
            }
            let read = FileRead::start_until(path.clone(), deadline, self.async_landed.clone());
            self.file_opens.prestarted.insert(path, read);
        }
    }

    /// Whether an `:e` of `path` reads it off the actor: it is not open
    /// already, not a directory, and not a file a major presents, which is
    /// read its own way.
    pub(crate) fn reads_on_open(&self, path: &Path) -> bool {
        self.find_document_by_path(path).is_none()
            && !path.is_dir()
            && self
                .mode_registry
                .load()
                .presenting_major_for_path(path)
                .is_none()
    }

    /// Drop the reads started ahead whose opens were not made. Their threads
    /// finish the read and find no one waiting.
    pub(crate) fn forget_prestarted_reads(&mut self) {
        self.file_opens.prestarted.clear();
    }

    /// Show `target` in the active pane before its read has landed.
    ///
    /// The buffer is the file's own from the start: it has the path, so `:ls`
    /// names it and a second `:e` of the file finds it instead of reading
    /// again. It has no major until its text arrives, since a major reads
    /// the text it activates on.
    pub(crate) fn show_loading_document(
        &mut self,
        target: PathBuf,
        read: FileRead,
        seed: Option<&str>,
    ) -> Vec<RendererSignal> {
        let document = lattice_core::DocumentBuilder::default()
            .with_path(target.clone())
            .build();
        let id = BufferId::next();
        let handle = lattice_runtime::spawn_document(id, document, self.registry.clone());
        self.install_opened_document(id, handle.clone(), true);
        self.syntax = None;
        self.last_parsed_text_version = self.document.text_version();
        self.file_opens.loading.push(Loading {
            read,
            opening: Opening {
                buffer: id,
                handle: Arc::new(handle),
                path: target.clone(),
                reload: false,
                seed: seed.map(str::to_string),
                cursor: None,
                minors: Vec::new(),
            },
        });
        let mut signals = self.activate_mode_by_id(id, LoadingMode::mode_id());
        self.show_loading_headerline(id, format!("loading {}…", file_name(&target)));
        signals.extend(self.activate_buffer_state());
        self.set_message(EchoLevel::Info, format!("\"{}\" loading", target.display()));
        signals
    }

    /// Read `target` again into `buffer`, the focused buffer showing it, as
    /// `:e!` does: the buffer keeps its id, its modes and its cursor, and the
    /// file's text replaces what it held. A read that lands within the grace
    /// finishes before this returns, as a reload always has. One that does
    /// not leaves the earlier text showing, read-only, with a headerline that
    /// says it is being read again, until the read lands.
    pub(crate) fn reload_in_place(
        &mut self,
        buffer: BufferId,
        target: PathBuf,
    ) -> crate::dispatch::DoEditOutcome {
        use crate::dispatch::DoEditOutcome;
        let Some(handle) = self.buffers.document_handle(buffer) else {
            return DoEditOutcome::Failed;
        };
        // A buffer whose first read failed has no text of the file's to go
        // back to: read again, it is opened as it would have been, and if
        // this read fails too it stays read-only.
        let reload = !self.is_unread(buffer);
        let opening = Opening {
            buffer,
            handle,
            path: target.clone(),
            reload,
            seed: None,
            cursor: None,
            minors: Vec::new(),
        };
        match self.start_file_read(target.clone()).wait() {
            Waited::Ready(result) => match self.fill_loading(opening, *result) {
                Some(signals) => DoEditOutcome::Reloaded(signals),
                None => DoEditOutcome::Failed,
            },
            Waited::Pending(read) => {
                self.file_opens.loading.push(Loading { read, opening });
                let mut signals = self.activate_mode_by_id(buffer, LoadingMode::mode_id());
                let says = if reload {
                    format!("reading {} again…", file_name(&target))
                } else {
                    format!("loading {}…", file_name(&target))
                };
                self.show_loading_headerline(buffer, says);
                signals.extend(self.activate_buffer_state());
                self.set_message(
                    EchoLevel::Info,
                    format!("\"{}\" reloading", target.display()),
                );
                DoEditOutcome::Reloaded(signals)
            }
        }
    }

    /// Whether autoread is reading `buffer`'s file to weigh a change to it.
    pub fn is_checking(&self, buffer: BufferId) -> bool {
        self.file_opens.checks.iter().any(|c| c.buffer == buffer)
    }

    /// Weigh an external change to `path`, the file of the focused `buffer`,
    /// against what the buffer holds. The file is read off the actor; a read
    /// that lands within the grace is weighed before this returns, a slower
    /// one when it lands.
    pub(crate) fn check_autoread_change(
        &mut self,
        buffer: BufferId,
        path: PathBuf,
    ) -> Vec<RendererSignal> {
        match self.start_file_read(path.clone()).wait() {
            Waited::Ready(result) => self.weigh_autoread_change(buffer, path, *result),
            Waited::Pending(read) => {
                let since = self.on_disk_fingerprints.get(&buffer).cloned();
                self.file_opens.checks.push(Check {
                    buffer,
                    path,
                    read,
                    since,
                });
                Vec::new()
            }
        }
    }

    /// The autoread policy, given the file as read now: the same text as
    /// last read is nothing to do; a buffer with unsaved edits opens a
    /// resolver rather than lose them; a clean buffer takes the text read,
    /// as `:e!` would, without reading the file again.
    fn weigh_autoread_change(
        &mut self,
        buffer: BufferId,
        path: PathBuf,
        result: ReadResult,
    ) -> Vec<RendererSignal> {
        if self.buffers.kind_of(buffer).is_none() {
            return Vec::new();
        }
        // No longer the focused buffer, or being read by `:e!`: the change
        // waits, as a background buffer's change does, and is weighed again
        // when the buffer is next focused.
        if buffer != self.document_buffer_id || self.is_loading(buffer) {
            self.autoread_pending.insert(
                buffer,
                crate::autoread::AutoreadChange {
                    path,
                    kind: crate::autoread::AutoreadChangeKind::Modified,
                },
            );
            return Vec::new();
        }
        let read = match result {
            Ok(read) if !read.is_new => read,
            Ok(_) => {
                // Gone between the event and the read.
                self.set_message(
                    EchoLevel::Warn,
                    format!(
                        "\"{}\" no longer available on disk (buffer kept)",
                        path.display()
                    ),
                );
                return Vec::new();
            }
            Err(e) => {
                self.set_message(
                    EchoLevel::Warn,
                    format!(
                        "\"{}\" changed on disk and could not be read: {e} (buffer kept)",
                        path.display()
                    ),
                );
                return Vec::new();
            }
        };
        // Our own write, or a touch: nothing to reload.
        if self
            .on_disk_fingerprints
            .get(&buffer)
            .is_some_and(|fp| fp.same_content(&read.fingerprint))
        {
            return Vec::new();
        }
        if self.buffers.document_dirty(buffer) {
            return self.open_autoread_conflict_diff(buffer, &path, read.text);
        }
        let Some(handle) = self.buffers.document_handle(buffer) else {
            return Vec::new();
        };
        let opening = Opening {
            buffer,
            handle,
            path,
            reload: true,
            seed: None,
            cursor: None,
            minors: Vec::new(),
        };
        self.fill_loading(opening, Ok(read)).unwrap_or_default()
    }

    /// Fill every loading buffer whose read has landed, and weigh every
    /// autoread check whose read has. Called from the editor's tick, which
    /// the reader's wake runs off-keystroke.
    pub fn drain_file_loads(&mut self) -> Vec<RendererSignal> {
        if self.file_opens.loading.is_empty() && self.file_opens.checks.is_empty() {
            return Vec::new();
        }
        let mut landed = Vec::new();
        let mut i = 0;
        while i < self.file_opens.loading.len() {
            match self.file_opens.loading[i].read.try_take() {
                Some(result) => landed.push((self.file_opens.loading.swap_remove(i), result)),
                None => i += 1,
            }
        }
        let mut signals = Vec::new();
        for (loading, result) in landed {
            signals.extend(
                self.fill_loading(loading.opening, result)
                    .unwrap_or_default(),
            );
        }
        let mut weighed = Vec::new();
        let mut i = 0;
        while i < self.file_opens.checks.len() {
            match self.file_opens.checks[i].read.try_take() {
                Some(result) => weighed.push((self.file_opens.checks.swap_remove(i), result)),
                None => i += 1,
            }
        }
        for (check, result) in weighed {
            if self.on_disk_fingerprints.get(&check.buffer) != check.since.as_ref() {
                // Saved or read again while this read was out: what it read
                // may be older than the buffer. The change is weighed again,
                // against a fresh read, unless the buffer is now another
                // file's.
                let still_its = self
                    .buffers
                    .document_path(check.buffer)
                    .is_some_and(|held| same_file(&held, &check.path));
                if still_its {
                    self.autoread_pending.entry(check.buffer).or_insert(
                        crate::autoread::AutoreadChange {
                            path: check.path,
                            kind: crate::autoread::AutoreadChangeKind::Modified,
                        },
                    );
                }
                continue;
            }
            signals.extend(self.weigh_autoread_change(check.buffer, check.path, result));
        }
        signals
    }

    /// Give a buffer the document its read produced, then do what an open,
    /// or a reload, does once it has the text. `None` when the read or the
    /// fill failed, which has been said.
    fn fill_loading(
        &mut self,
        opening: Opening,
        result: ReadResult,
    ) -> Option<Vec<RendererSignal>> {
        let Opening {
            buffer,
            handle,
            path,
            reload,
            seed,
            cursor,
            minors,
        } = opening;
        // Closed while it loaded: the read has nowhere to go.
        self.buffers.kind_of(buffer)?;
        let mut read = match result {
            Ok(read) => read,
            Err(e) => {
                self.set_message(EchoLevel::Error, format!("open error: {e}"));
                if reload {
                    // The earlier text is still the file's, as last read:
                    // the buffer goes back to it, writable.
                    self.leave_loading(buffer);
                } else {
                    // The buffer stays, read-only, and says why it is empty.
                    // A writable empty buffer here would let the first `:w`
                    // overwrite a file that could not be read.
                    self.show_loading_headerline(
                        buffer,
                        format!("could not read {}: {e}", file_name(&path)),
                    );
                }
                return None;
            }
        };
        if let Some(text) = seed.filter(|t| read.is_new && !t.is_empty())
            && let Err(e) = read.seed(&text, &path)
        {
            tracing::warn!(path = %path.display(), "seeding a new file failed: {e}");
        }
        let Read {
            document,
            is_new,
            text,
            fingerprint,
        } = read;
        // What the buffer held, for the change a reload announces. Empty for
        // a first read, so nothing is copied.
        let earlier = if reload { handle.text() } else { String::new() };
        if let Err(e) = lattice_runtime::block_on(handle.fill(document)) {
            tracing::warn!(path = %path.display(), "filling a loaded buffer failed: {e}");
            self.set_message(EchoLevel::Error, format!("open error: {e}"));
            return None;
        }
        let mut signals = self.leave_loading(buffer);
        if reload {
            // A conflict autoread was holding open is settled by reading the
            // file again. A change it saw while the read was out stays
            // pending: the fingerprint just stored decides whether the file
            // moved on after the read.
            self.autoread_conflict_open.remove(&buffer);
        }
        let snapshot = handle.snapshot();
        let version = snapshot.text_version;
        let snapshot_id = snapshot.id;
        let snapshot_version = snapshot.version;
        drop(snapshot);
        self.on_disk_fingerprints.insert(buffer, fingerprint);
        let lang = lattice_syntax::Lang::detect_from_path(Some(&path));
        let (syntax, parsed_sync) = self.build_open_syntax(lang, &text, version);
        let parsed = if parsed_sync {
            version
        } else {
            version.wrapping_sub(1)
        };
        let active = buffer == self.document_buffer_id
            && matches!(self.active_buffer, lattice_core::BufferKind::Document);
        if active {
            self.syntax = syntax;
            self.last_parsed_text_version = parsed;
            self.last_synced_syntax_version = version.wrapping_sub(1);
            self.folds.clear();
            self.record_seen_text_version();
            self.clamp_cursor_to_active_buffer();
            signals.extend(self.activate_buffer_state());
            self.resync_hlsearch_to_active_buffer();
            if reload {
                // The cursor stays where it was, clamped to a file that may
                // have shrunk, and in view.
                self.ensure_cursor_visible();
            }
        } else {
            // Shown elsewhere or nowhere: its syntax waits in its own slot,
            // where showing it finds it, and so does its major, which
            // activates when the buffer is next made active.
            let locals = self.buffer_locals.entry(buffer).or_default();
            locals.insert(crate::modes::DocumentSyntax(syntax));
            locals.insert(crate::modes::DocumentLastParsedTextVersion(parsed));
            locals.insert(crate::modes::DocumentLastSyncedSyntaxVersion(
                version.wrapping_sub(1),
            ));
            // By its id, so it holds however the buffer is next shown: a
            // pane focus, the command line closing, `:b`.
            signals.extend(
                self.activate_major_for_buffer_kind(buffer, lattice_core::BufferKind::Document),
            );
        }
        for minor in minors {
            signals.extend(self.activate_mode_by_id(buffer, minor));
        }
        if let Some(target) = cursor {
            self.land_held_cursor(buffer, handle.as_ref(), target);
        }
        // The text changed from what the buffer held (nothing, on a first
        // read) to the file's, as any edit would change it, so what follows
        // the buffer's text (a diff against it, an excerpt of it, on a reload
        // its language server) sees the file.
        let change = lattice_protocol::event::AppliedEdit {
            original_range: lattice_protocol::position::Range {
                start: lattice_protocol::position::Position::ZERO,
                end: crate::dispatch::end_of_text(&earlier),
            },
            inserted_range: lattice_protocol::position::Range {
                start: lattice_protocol::position::Position::ZERO,
                end: crate::dispatch::end_of_text(&text),
            },
            replaced_text: earlier,
            inserted_text: text.clone(),
        };
        self.event_bus
            .publish(lattice_protocol::Event::DocumentChanged {
                id: snapshot_id,
                path: Some(path.clone()),
                version: snapshot_version,
                edits: vec![change.clone()],
            });
        if reload {
            // A server that has the file open is told its text changed; it
            // was not opened again.
            if self.lsp_mode_enabled_for(buffer) {
                self.event_bus
                    .publish_typed(lattice_lsp::LspDocumentChanged {
                        id: snapshot_id,
                        path: Some(path.clone()),
                        version: snapshot_version,
                        edits: vec![change],
                    });
            }
        } else if handle.snapshot().text_version == version {
            // From the read's text, unless activating the modes changed it.
            self.publish_document_opened_text(buffer, Some(path.clone()), version, text);
        } else {
            self.publish_document_opened(buffer, handle.as_ref());
        }
        let message = if reload {
            format!("\"{}\" reloaded", path.display())
        } else if is_new {
            format!("\"{}\" [New]", path.display())
        } else {
            format!("\"{}\" opened", path.display())
        };
        self.set_message(EchoLevel::Info, message);
        self.push_recent_file(&path);
        self.refresh_autoread_watcher();
        Some(signals)
    }

    /// Take `buffer` out of loading: its headerline and its read-only mode
    /// go, if it has them (a reload that lands in time never had them).
    fn leave_loading(&mut self, buffer: BufferId) -> Vec<RendererSignal> {
        if !self.is_unread(buffer) {
            return Vec::new();
        }
        self.virtual_row_providers
            .unregister(buffer, LOADING_HEADERLINE_PROVIDER_ID);
        self.deactivate_mode_by_id(buffer, LoadingMode::mode_id())
    }

    /// Land a cursor a jump asked for while `buffer` loaded, wherever the
    /// buffer is still shown with its cursor unmoved: the focused pane, any
    /// other pane in any tab, and the view a `:` line or popup will restore
    /// when it closes. A pane that has gone on to another buffer has left
    /// the jump behind. The focused pane lands it as any jump lands (folds
    /// opened, centred); elsewhere the position is put in place, scrolled to
    /// if it was below the view.
    fn land_held_cursor(
        &mut self,
        buffer: BufferId,
        handle: &dyn lattice_runtime::Document,
        target: CursorTarget,
    ) {
        let position = target.resolve(&handle.snapshot().buffer);
        let focused = buffer == self.document_buffer_id
            && matches!(self.active_buffer, lattice_core::BufferKind::Document)
            && self.pane_tree.active().buffer_id == buffer;
        let focused_pane = focused.then(|| self.pane_tree.active().id);
        let height = self.pane_tree.active().viewport_height;
        let active_tab = self.active_tab;
        let stashed = self
            .tabs
            .iter_mut()
            .enumerate()
            .filter(|(i, _)| *i != active_tab)
            .flat_map(|(_, tab)| tab.panes.leaves_mut().iter_mut());
        for leaf in self.pane_tree.leaves_mut().iter_mut().chain(stashed) {
            if leaf.buffer_id == buffer && Some(leaf.id) != focused_pane {
                put_unmoved(
                    &mut leaf.cursor,
                    &mut leaf.scroll,
                    leaf.viewport_height,
                    position,
                );
            }
        }
        for frame in &mut self.focus_stack {
            if frame.prior_buffer_id == buffer {
                put_unmoved(
                    &mut frame.prior_cursor,
                    &mut frame.prior_scroll,
                    height,
                    position,
                );
            }
        }
        if focused && self.cursor == lattice_protocol::position::Position::ZERO {
            self.land_cursor_at(position);
        }
    }

    /// Put a one-line headerline on a loading buffer, replacing any it had.
    fn show_loading_headerline(&mut self, buffer: BufferId, text: String) {
        self.virtual_row_providers
            .unregister(buffer, LOADING_HEADERLINE_PROVIDER_ID);
        self.virtual_row_providers.register(
            buffer,
            Arc::new(lattice_cells::HeaderlineProvider::new(
                LOADING_HEADERLINE_PROVIDER_ID,
                Arc::new(crate::dispatch::FixedHeaderline(text)),
            )),
        );
    }
}

/// Move a cursor that has not moved from the top of an empty buffer to
/// `position`, scrolling a view `height` rows tall to it if it is below.
fn put_unmoved(
    cursor: &mut lattice_protocol::position::Position,
    scroll: &mut u32,
    height: u32,
    position: lattice_protocol::position::Position,
) {
    if *cursor != lattice_protocol::position::Position::ZERO {
        return;
    }
    *cursor = position;
    if position.line >= scroll.saturating_add(height) {
        *scroll = position.line.saturating_sub(height / 2);
    }
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}
