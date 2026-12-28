//! The `loading …` headerline a buffer with no file shows while its major
//! mode activates.
//!
//! A synthetic buffer is shown as soon as it is created, and its owner fills
//! it from `on_activate`: magit runs `git status`. Until then the pane is
//! blank. The mode cascade, which awaits every activation, races a major's
//! `on_activate` against [`LOADING_ROW_GRACE`]; past it, the buffer shows a
//! placeholder headerline naming itself, which goes when the activation
//! resolves, worked or not. Being a placeholder
//! ([`lattice_cells::VirtualRowProvider::placeholder`]), it gives way to the
//! buffer's own headerline the frame that one first draws.
//!
//! Every major that fills its buffer from `on_activate` gets it, so no such
//! owner has to remember to. An owner that fills later, from a task of its
//! own, has finished activating before its text arrives and gets no row: a
//! plugin's mode is one (the host's `on_activate` returns at once and the
//! guest fills the buffer after). A buffer with a file is left alone: its
//! text is the file's, shown at once. Design:
//! `docs/dev/architecture/headerline.md` §8a.

use std::collections::HashMap;
use std::future::Future;
use std::pin::pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::task::Poll;
use std::time::Duration;

use lattice_cells::{FixedHeaderline, HeaderlineProvider, ProviderId};

use crate::activator::VirtualRowRegistrar;
use crate::buffer_store::BufferStoreHandle;
use crate::services::ServiceRegistry;

/// How long an activation runs before its buffer says it is loading. Below
/// it, a row that appears and goes is a flash rather than news.
pub const LOADING_ROW_GRACE: Duration = Duration::from_millis(150);

/// The placeholder's provider id, one per buffer scope.
pub const LOADING_ROW_PROVIDER_ID: ProviderId = 0x6c6f_6164_696e_675f; // "loading_"

/// Published when a buffer's loading row goes up or comes down. The host
/// wakes on it, so the row appears and goes without a keypress.
#[derive(Debug, Clone)]
pub struct BufferLoadingChanged {
    /// The buffer whose row changed.
    pub buffer: lattice_core::BufferId,
    /// Whether the row is up.
    pub loading: bool,
}

lattice_protocol::register_event!(
    BufferLoadingChanged,
    "buffer.loading-changed",
    "A buffer with no file started or stopped showing its loading headerline: \
     its major mode took longer than a moment to activate, or has finished.",
    "lattice-mode",
);

/// Await `activation`, a major's `on_activate` on `buffer`, showing the
/// loading row if it outlasts the grace.
pub(crate) async fn activating<F: Future>(
    activation: F,
    services: &ServiceRegistry,
    events: &Arc<lattice_runtime::EventBus>,
    buffer: lattice_core::BufferId,
) -> F::Output {
    let Some(row) = LoadingRow::for_buffer(services, events, buffer) else {
        return activation.await;
    };
    let mut row = row.claim();
    let mut activation = pin!(activation);
    // On the shared runtime, where the cascade runs once it is spawned: the
    // first poll is the caller's, and a timer bound to the caller's runtime
    // would fail if that one shut down while the cascade waited.
    let mut grace = {
        let _shared = lattice_runtime::runtime::shared_runtime().enter();
        pin!(tokio::time::sleep(LOADING_ROW_GRACE))
    };
    let early = std::future::poll_fn(|cx| {
        if let Poll::Ready(out) = activation.as_mut().poll(cx) {
            return Poll::Ready(Some(out));
        }
        grace.as_mut().poll(cx).map(|()| None)
    })
    .await;
    if let Some(out) = early {
        return out;
    }
    row.show();
    activation.await
}

/// What showing a buffer's loading row takes.
struct LoadingRow {
    registrar: Arc<dyn VirtualRowRegistrar>,
    events: Arc<lattice_runtime::EventBus>,
    buffer: lattice_core::BufferId,
    text: String,
}

impl LoadingRow {
    /// `None` when there is nothing to show it with (no row registrar), or
    /// nothing to show it for (the buffer has a file).
    fn for_buffer(
        services: &ServiceRegistry,
        events: &Arc<lattice_runtime::EventBus>,
        buffer: lattice_core::BufferId,
    ) -> Option<Self> {
        let store = services.get::<BufferStoreHandle>()?;
        if store.path_for(buffer).is_some() {
            return None;
        }
        let registrar = (*services.get::<Arc<dyn VirtualRowRegistrar>>()?).clone();
        let text = match store.name_for(buffer) {
            Some(name) => format!(" loading {name}…"),
            None => " loading…".to_string(),
        };
        Some(Self {
            registrar,
            events: events.clone(),
            buffer,
            text,
        })
    }

    /// Make this activation the one the buffer's row describes. An earlier
    /// activation still waiting (a major replaced while it loaded) loses
    /// it, and its row comes down now rather than when it ends: it no longer
    /// describes the buffer.
    fn claim(self) -> Claim {
        let owner = NEXT_OWNER.fetch_add(1, Ordering::Relaxed);
        let earlier = owners().insert(self.buffer, owner);
        let claim = Claim {
            row: self,
            owner,
            shown: false,
        };
        if earlier.is_some() {
            claim.take_down();
        }
        claim
    }
}

/// Which activation owns each buffer's row: the latest. Buffer ids are
/// unique for the life of the process, so one map serves every editor in it.
static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);

fn owners() -> std::sync::MutexGuard<'static, HashMap<lattice_core::BufferId, u64>> {
    static OWNERS: OnceLock<Mutex<HashMap<lattice_core::BufferId, u64>>> = OnceLock::new();
    OWNERS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// An activation's hold on its buffer's row. Dropped when the activation
/// resolves or its cascade is dropped, it takes the row down, unless a later
/// activation has claimed the buffer since: the row is that one's now.
struct Claim {
    row: LoadingRow,
    owner: u64,
    shown: bool,
}

impl Claim {
    fn owns(&self) -> bool {
        owners().get(&self.row.buffer) == Some(&self.owner)
    }

    /// Put the row up, if the buffer is still this activation's.
    fn show(&mut self) {
        if !self.owns() {
            return;
        }
        let row = &self.row;
        // Whatever an earlier activation left goes first, or `register`
        // would refuse the id.
        row.registrar
            .unregister(row.buffer, LOADING_ROW_PROVIDER_ID);
        row.registrar.register(
            row.buffer,
            Arc::new(HeaderlineProvider::placeholder(
                LOADING_ROW_PROVIDER_ID,
                Arc::new(FixedHeaderline(row.text.clone())),
            )),
        );
        row.events.publish_typed(BufferLoadingChanged {
            buffer: row.buffer,
            loading: true,
        });
        self.shown = true;
    }

    fn take_down(&self) {
        let row = &self.row;
        if row
            .registrar
            .unregister(row.buffer, LOADING_ROW_PROVIDER_ID)
        {
            row.events.publish_typed(BufferLoadingChanged {
                buffer: row.buffer,
                loading: false,
            });
        }
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        {
            let mut owners = owners();
            if owners.get(&self.row.buffer) != Some(&self.owner) {
                return;
            }
            owners.remove(&self.row.buffer);
        }
        if self.shown {
            self.take_down();
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use lattice_core::BufferId;

    /// A store of one buffer, named, with or without a file.
    struct OneBuffer {
        path: Option<std::path::PathBuf>,
    }

    impl crate::buffer_store::BufferStore for OneBuffer {
        fn find_by_name(&self, _name: &str) -> Option<BufferId> {
            None
        }
        fn handle_for(&self, _id: BufferId) -> Option<Arc<dyn lattice_runtime::Document>> {
            None
        }
        fn name_for(&self, _id: BufferId) -> Option<String> {
            Some("*view*".into())
        }
        fn path_for(&self, _id: BufferId) -> Option<std::path::PathBuf> {
            self.path.clone()
        }
        fn insert_document_buffer(
            &self,
            _id: BufferId,
            _kind: lattice_core::BufferKind,
            _handle: Arc<dyn lattice_runtime::Document>,
            _flags: lattice_core::BufferFlags,
            _name: Option<String>,
        ) {
        }
    }

    /// The rows up now, and how many times one went up.
    #[derive(Default)]
    struct Rows(
        std::sync::Mutex<Vec<ProviderId>>,
        std::sync::atomic::AtomicUsize,
    );

    impl VirtualRowRegistrar for Rows {
        fn register(
            &self,
            _buffer: BufferId,
            provider: Arc<dyn lattice_cells::VirtualRowProvider>,
        ) -> bool {
            assert!(provider.placeholder(), "it gives way to the buffer's own");
            self.0.lock().unwrap().push(provider.id());
            self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            true
        }
        fn unregister(&self, _buffer: BufferId, id: ProviderId) -> bool {
            self.0.lock().unwrap().retain(|held| *held != id);
            true
        }
    }

    fn services(path: Option<&str>, rows: &Arc<Rows>) -> ServiceRegistry {
        let mut services = ServiceRegistry::new();
        services.register(BufferStoreHandle::new(Arc::new(OneBuffer {
            path: path.map(Into::into),
        })));
        services.register::<Arc<dyn VirtualRowRegistrar>>(rows.clone());
        services
    }

    async fn slow() {
        tokio::time::sleep(LOADING_ROW_GRACE * 3).await;
    }

    #[tokio::test]
    async fn a_buffer_with_no_file_says_it_is_loading_while_its_major_activates() {
        let rows = Arc::new(Rows::default());
        let services = services(None, &rows);
        let events = Arc::new(lattice_runtime::EventBus::new());
        let seen = rows.clone();
        let activation = async move {
            tokio::time::sleep(LOADING_ROW_GRACE * 2).await;
            let up = seen.0.lock().unwrap().clone();
            slow().await;
            up
        };
        let up = activating(activation, &services, &events, BufferId(71)).await;
        assert_eq!(up, [LOADING_ROW_PROVIDER_ID], "up past the grace");
        assert!(rows.0.lock().unwrap().is_empty(), "down once it resolved");
    }

    #[tokio::test]
    async fn a_buffer_with_a_file_never_does() {
        let rows = Arc::new(Rows::default());
        let services = services(Some("/tmp/notes.txt"), &rows);
        let events = Arc::new(lattice_runtime::EventBus::new());
        let seen = rows.clone();
        let activation = async move {
            slow().await;
            seen.0.lock().unwrap().clone()
        };
        let up = activating(activation, &services, &events, BufferId(72)).await;
        assert!(up.is_empty(), "its text is the file's, there already");
    }

    #[tokio::test]
    async fn an_activation_shorter_than_the_grace_never_shows_it() {
        let rows = Arc::new(Rows::default());
        let services = services(None, &rows);
        let events = Arc::new(lattice_runtime::EventBus::new());
        let activation = tokio::time::sleep(LOADING_ROW_GRACE / 3);
        activating(activation, &services, &events, BufferId(73)).await;
        assert_eq!(
            rows.1.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "a row that went up and down that fast would be a flash"
        );
    }

    #[tokio::test]
    async fn the_latest_activation_keeps_the_row_until_it_ends() {
        let rows = Arc::new(Rows::default());
        let services = Arc::new(services(None, &rows));
        let events = Arc::new(lattice_runtime::EventBus::new());
        let buffer = BufferId(77);
        let (first_done, first_gate) = tokio::sync::oneshot::channel::<()>();
        let (second_done, second_gate) = tokio::sync::oneshot::channel::<()>();
        let first = tokio::spawn({
            let (services, events) = (services.clone(), events.clone());
            async move {
                activating(
                    async {
                        let _ = first_gate.await;
                    },
                    &services,
                    &events,
                    buffer,
                )
                .await;
            }
        });
        tokio::time::sleep(LOADING_ROW_GRACE * 2).await;
        let second = tokio::spawn({
            let (services, events) = (services.clone(), events.clone());
            async move {
                activating(
                    async {
                        let _ = second_gate.await;
                    },
                    &services,
                    &events,
                    buffer,
                )
                .await;
            }
        });
        tokio::time::sleep(LOADING_ROW_GRACE * 2).await;

        // The first ends while the second is still going: its row stays.
        first_done.send(()).unwrap();
        first.await.unwrap();
        assert_eq!(*rows.0.lock().unwrap(), [LOADING_ROW_PROVIDER_ID]);

        second_done.send(()).unwrap();
        second.await.unwrap();
        assert!(rows.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_major_that_replaces_a_loading_one_takes_its_row_down() {
        let rows = Arc::new(Rows::default());
        let services = Arc::new(services(None, &rows));
        let events = Arc::new(lattice_runtime::EventBus::new());
        let buffer = BufferId(78);
        let (first_done, first_gate) = tokio::sync::oneshot::channel::<()>();
        let first = tokio::spawn({
            let (services, events) = (services.clone(), events.clone());
            async move {
                activating(
                    async {
                        let _ = first_gate.await;
                    },
                    &services,
                    &events,
                    buffer,
                )
                .await;
            }
        });
        tokio::time::sleep(LOADING_ROW_GRACE * 2).await;
        assert_eq!(*rows.0.lock().unwrap(), [LOADING_ROW_PROVIDER_ID]);

        // A quick major replaces it: the buffer is no longer loading.
        activating(async {}, &services, &events, buffer).await;
        assert!(
            rows.0.lock().unwrap().is_empty(),
            "the row outlived its wait"
        );

        first_done.send(()).unwrap();
        first.await.unwrap();
        assert!(rows.0.lock().unwrap().is_empty());
    }
}
