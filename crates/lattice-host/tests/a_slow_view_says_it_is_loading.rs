//! A synthetic buffer whose major takes a while to activate says it is
//! loading, and stops saying so when the activation resolves. Design:
//! `docs/dev/architecture/headerline.md` §8a.
//!
//! The view's `on_activate` waits on a channel the test holds, so "still
//! activating" is a state the test keeps, not a race it hopes to win.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use lattice_core::BufferId;
use lattice_core::Document as CoreDocument;
use lattice_host::editor::Editor;
use lattice_mode::{
    ActivationPolicy, CapabilitySet, Keymap, LifecycleFuture, Mode, ModeActivationError,
    ModeContext, ModeId, ModeKind,
};

type Gate = Arc<Mutex<Option<tokio::sync::oneshot::Receiver<bool>>>>;

/// A view filled by an `on_activate` that finishes when the test says, and
/// fails if told `false`.
struct SlowView {
    gate: Gate,
}

struct SlowViewGuard;

impl Mode for SlowView {
    type Guard = SlowViewGuard;

    fn id(&self) -> ModeId {
        ModeId::new("slow-view-mode")
    }
    fn kind(&self) -> ModeKind {
        ModeKind::Major
    }
    fn required_capabilities(&self) -> CapabilitySet {
        CapabilitySet::empty()
    }
    fn keymap(&self) -> Keymap {
        Keymap::default()
    }
    fn activation_policy(&self) -> ActivationPolicy {
        ActivationPolicy::Manual
    }
    fn on_activate(&self, _ctx: ModeContext) -> LifecycleFuture<'_, Self::Guard> {
        let gate = self.gate.lock().unwrap().take();
        let mode = self.id();
        Box::pin(async move {
            let worked = match gate {
                Some(rx) => rx.await.unwrap_or(false),
                None => true,
            };
            if worked {
                Ok(SlowViewGuard)
            } else {
                Err(ModeActivationError::LifecycleFailed {
                    mode,
                    reason: "the view could not be built".into(),
                })
            }
        })
    }
}

/// An editor with `slow-view-mode`, and the sender that finishes its next
/// activation.
fn editor() -> (Editor, tokio::sync::oneshot::Sender<bool>) {
    let mut editor = Editor::boot(CoreDocument::from_text("scratch\n"));
    editor.viewport_height = 20;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mode = SlowView {
        gate: Arc::new(Mutex::new(Some(rx))),
    };
    let mut modes = (*editor.mode_registry.load_full()).clone();
    modes.register(mode).expect("registers");
    editor.mode_registry.store(Arc::new(modes));
    (editor, tx)
}

/// The text of every virtual row on `buffer`.
fn rows(editor: &Editor, buffer: BufferId) -> Vec<String> {
    editor
        .virtual_row_providers
        .snapshot(buffer)
        .iter()
        .flat_map(|p| p.collect())
        .map(|row| {
            row.cells
                .iter()
                .filter_map(|c| char::from_u32(c.codepoint).filter(|_| c.codepoint != 0))
                .collect::<String>()
        })
        .collect()
}

fn says_loading(editor: &Editor, buffer: BufferId) -> bool {
    rows(editor, buffer).iter().any(|r| r.contains("loading"))
}

/// Wait, the way the editor actor does (on its wake, then a tick), until
/// `done` holds. No key is pressed.
async fn until(editor: &mut Editor, what: &str, done: impl Fn(&Editor) -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !done(editor) {
        assert!(tokio::time::Instant::now() < deadline, "never: {what}");
        let _ =
            tokio::time::timeout(Duration::from_millis(50), editor.async_landed.notified()).await;
        editor.run_tick_pending();
    }
}

fn open(editor: &mut Editor) -> BufferId {
    editor.open_synthetic_buffer("*slow-view*", "slow-view-mode");
    editor.active_pane_buffer_id()
}

#[tokio::test]
async fn a_slow_view_says_it_is_loading_until_it_is_built() {
    let (mut editor, finish) = editor();
    let id = open(&mut editor);
    assert!(
        !says_loading(&editor, id),
        "not before the grace: a quick view would flash it"
    );

    // Past the grace the row goes up, and the editor is woken for it.
    let woken = tokio::time::timeout(Duration::from_secs(5), async {
        while !says_loading(&editor, id) {
            editor.async_landed.notified().await;
        }
    })
    .await;
    assert!(woken.is_ok(), "the row went up without a wake");
    assert_eq!(
        rows(&editor, id)
            .into_iter()
            .filter(|r| r.contains("loading"))
            .collect::<Vec<_>>(),
        [" loading *slow-view*…"],
        "it names the buffer"
    );

    finish.send(true).unwrap();
    until(&mut editor, "the row comes down", |e| !says_loading(e, id)).await;
}

#[tokio::test]
async fn a_view_whose_activation_fails_stops_saying_it_is_loading() {
    let (mut editor, finish) = editor();
    let id = open(&mut editor);
    until(&mut editor, "the row goes up", |e| says_loading(e, id)).await;

    finish.send(false).unwrap();
    until(&mut editor, "the row comes down", |e| !says_loading(e, id)).await;
}

#[tokio::test]
async fn a_quick_view_never_says_it() {
    let (mut editor, finish) = editor();
    finish.send(true).unwrap();
    let id = open(&mut editor);
    tokio::time::sleep(lattice_mode::loading_row::LOADING_ROW_GRACE * 2).await;
    editor.run_tick_pending();
    assert!(!says_loading(&editor, id), "{:?}", rows(&editor, id));
}
