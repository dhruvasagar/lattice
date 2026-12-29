//! A request to a language server about a buffer's text, made from the tick.
//!
//! The tick runs several times per keystroke and checks every feature each
//! time, so it has to know what it has already asked. Giving up a request to
//! ask the same question again leaves a slow server answering none of them,
//! and some servers do the abandoned work, and send its result, regardless.
//!
//! So one text gets one request. Newer text replaces it. A server's
//! `refresh` in the meantime may or may not be covered by the answer on its
//! way, so it asks again, once, after that answer.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use lattice_core::BufferId;
use lattice_lsp::LspError;
use lattice_protocol::CancellationToken;
use lattice_protocol::jsonrpc::error_codes;
use tokio::sync::Notify;

const WAITING: u8 = 0;
/// Waiting, and the tick wants to ask again once this one ends.
const REFRESH_WANTED: u8 = 1;
const ENDED: u8 = 2;

/// A request in flight, and the text it asks about. Dropping it cancels it.
#[derive(Debug)]
pub struct PendingLspRequest {
    buffer_id: BufferId,
    text_version: u64,
    token: CancellationToken,
    state: Arc<AtomicU8>,
}

impl PendingLspRequest {
    /// Run `ask` on the LSP runtime. It returns whether it changed anything
    /// the editor should wake for.
    pub fn spawn<Ask, Answer>(
        buffer_id: BufferId,
        text_version: u64,
        async_landed: Arc<Notify>,
        ask: Ask,
    ) -> Self
    where
        Ask: FnOnce(CancellationToken) -> Answer,
        Answer: Future<Output = bool> + Send + 'static,
    {
        let token = CancellationToken::new();
        let state = Arc::new(AtomicU8::new(WAITING));
        let answer = ask(token.clone());
        let end = End {
            token: token.clone(),
            state: Arc::clone(&state),
            async_landed,
            landed: false,
        };
        lattice_runtime::runtime::spawn_on_lsp_runtime(async move {
            // The whole of `end`, not just the field the task writes, or it
            // would be dropped here and end the request before it is sent.
            let mut end = end;
            end.landed = answer.await;
        });
        Self {
            buffer_id,
            text_version,
            token,
            state,
        }
    }

    /// Whether this request will still answer for `text_version` of
    /// `buffer_id`, so there is nothing to ask yet.
    ///
    /// With `refresh`, the caller wants a newer answer than this one. It
    /// waits too, and the editor wakes when this request ends, whatever the
    /// outcome, so that the caller can ask then.
    pub fn is_waiting_for(&self, buffer_id: BufferId, text_version: u64, refresh: bool) -> bool {
        if (self.buffer_id, self.text_version) != (buffer_id, text_version) {
            return false;
        }
        if !refresh {
            return self.state.load(Ordering::Acquire) != ENDED;
        }
        // One step, so a request cannot end between the check and the mark
        // and leave the refresh with nothing to wake the editor for it.
        self.state
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                (state != ENDED).then_some(REFRESH_WANTED)
            })
            .is_ok()
    }

    /// Whether the request has ended: answered and the answer handled,
    /// failed, or cancelled.
    pub fn has_ended(&self) -> bool {
        self.state.load(Ordering::Acquire) == ENDED
    }
}

impl Drop for PendingLspRequest {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

/// Ends a request, however its task stops. It is marked as ended *before*
/// the editor is woken: a tick that still saw it waiting would ask nothing,
/// and nothing would wake the editor again.
struct End {
    token: CancellationToken,
    state: Arc<AtomicU8>,
    async_landed: Arc<Notify>,
    landed: bool,
}

impl Drop for End {
    fn drop(&mut self) {
        let refresh_wanted = self.state.swap(ENDED, Ordering::AcqRel) == REFRESH_WANTED;
        // A cancelled request was replaced, and its replacement covers the
        // refresh.
        if self.landed || (refresh_wanted && !self.token.is_cancelled()) {
            self.async_landed.notify_one();
        }
    }
}

/// Send `request` and wait for its answer. `None` is no answer: `token` was
/// cancelled, and whatever replaced this request owns the result. Write
/// nothing for it.
///
/// `ContentModified` and `ServerCancelled` are the server giving up because
/// its copy of something changed, which can be another file, so no edit to
/// this one need follow. They are retried a few times. A last error is
/// logged and returned.
pub async fn ask<T, Reply>(
    token: &CancellationToken,
    method: &'static str,
    request: impl Fn() -> Reply,
) -> Option<Result<T, LspError>>
where
    Reply: Future<Output = Result<T, LspError>>,
{
    const ATTEMPTS: u32 = 3;
    let mut attempt = 1;
    loop {
        let reply = request().await;
        if token.is_cancelled() {
            return None;
        }
        match reply {
            Err(LspError::Server(e)) if attempt < ATTEMPTS && is_worth_retrying(e.code) => {
                attempt += 1;
            }
            Err(error) => {
                tracing::debug!(target: "lattice_host::lsp", method, %error, "request failed");
                return Some(Err(error));
            }
            answer => return Some(answer),
        }
    }
}

fn is_worth_retrying(code: i64) -> bool {
    matches!(
        code,
        error_codes::CONTENT_MODIFIED | error_codes::SERVER_CANCELLED
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::pin::pin;
    use std::task::{Context, Waker};
    use std::time::Duration;

    const BUFFER: BufferId = BufferId(7);

    /// A request in `state`, and its end, with no task to race against.
    fn request(state: u8) -> (PendingLspRequest, End, Arc<Notify>) {
        let token = CancellationToken::new();
        let state = Arc::new(AtomicU8::new(state));
        let woken = Arc::new(Notify::new());
        let end = End {
            token: token.clone(),
            state: Arc::clone(&state),
            async_landed: Arc::clone(&woken),
            landed: false,
        };
        let pending = PendingLspRequest {
            buffer_id: BUFFER,
            text_version: 1,
            token,
            state,
        };
        (pending, end, woken)
    }

    fn was_woken(notify: &Notify) -> bool {
        pin!(notify.notified())
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_ready()
    }

    #[test]
    fn it_waits_only_for_its_own_text_until_it_ends() {
        let (pending, end, _woken) = request(WAITING);
        assert!(pending.is_waiting_for(BUFFER, 1, false));
        assert!(!pending.is_waiting_for(BUFFER, 2, true), "newer text");
        assert!(
            !pending.is_waiting_for(BufferId(8), 1, true),
            "another buffer"
        );
        drop(end);
        assert!(!pending.is_waiting_for(BUFFER, 1, false));
        assert!(!pending.is_waiting_for(BUFFER, 1, true));
    }

    #[test]
    fn ending_wakes_the_editor_for_an_answer_or_a_refresh() {
        for (landed, refresh, cancelled, wakes) in [
            (false, false, false, false),
            (true, false, false, true),
            (false, true, false, true),
            (true, true, true, true),
            (false, true, true, false),
        ] {
            let (pending, mut end, woken) = request(WAITING);
            end.landed = landed;
            if refresh {
                assert!(pending.is_waiting_for(BUFFER, 1, true));
            }
            if cancelled {
                drop(pending);
            }
            drop(end);
            assert_eq!(
                was_woken(&woken),
                wakes,
                "landed {landed}, refresh {refresh}, cancelled {cancelled}"
            );
        }
    }

    /// The tick the wake starts must be free to ask again.
    #[tokio::test]
    async fn it_has_ended_by_the_time_it_wakes_the_editor() {
        for _ in 0..200 {
            let woken = Arc::new(Notify::new());
            let pending =
                PendingLspRequest::spawn(BUFFER, 1, Arc::clone(&woken), |_token| async { true });
            tokio::time::timeout(Duration::from_secs(5), woken.notified())
                .await
                .expect("the editor is woken");
            assert!(!pending.is_waiting_for(BUFFER, 1, true));
        }
    }

    /// A task that panics still ends its request, or the feature would wait
    /// for it until the text changed.
    #[tokio::test]
    async fn a_panic_ends_the_request() {
        let woken = Arc::new(Notify::new());
        let (go, ready) = tokio::sync::oneshot::channel::<()>();
        let pending =
            PendingLspRequest::spawn(BUFFER, 1, Arc::clone(&woken), |_token| async move {
                ready.await.expect("told to go");
                // Unwinds as a panic does, without the hook. The hook prints a
                // backtrace first, and reading the debug info for one can take
                // longer than the wait below.
                std::panic::resume_unwind(Box::new("a decoder bug"));
            });
        assert!(pending.is_waiting_for(BUFFER, 1, true));
        go.send(()).expect("the task is waiting");
        tokio::time::timeout(Duration::from_secs(5), woken.notified())
            .await
            .expect("the editor is woken");
        assert!(!pending.is_waiting_for(BUFFER, 1, false));
    }

    fn server_error(code: i64) -> LspError {
        LspError::Server(lattice_protocol::jsonrpc::ResponseError {
            code,
            message: String::new(),
            data: None,
        })
    }

    #[tokio::test]
    async fn a_server_that_gave_up_is_asked_again_a_few_times() {
        for (code, sends) in [
            (error_codes::CONTENT_MODIFIED, 3),
            (error_codes::SERVER_CANCELLED, 3),
            (error_codes::REQUEST_FAILED, 1),
        ] {
            let sent = Cell::new(0);
            let token = CancellationToken::new();
            let answer = ask(&token, "test", || {
                sent.set(sent.get() + 1);
                std::future::ready(Err::<(), _>(server_error(code)))
            })
            .await;
            assert!(matches!(answer, Some(Err(_))), "{code}");
            assert_eq!(sent.get(), sends, "{code}");
        }
    }

    #[tokio::test]
    async fn a_cancelled_request_has_no_answer_and_is_not_retried() {
        let sent = Cell::new(0);
        let token = CancellationToken::new();
        let answer = ask(&token, "test", || {
            sent.set(sent.get() + 1);
            token.cancel();
            std::future::ready(Err::<(), _>(server_error(error_codes::CONTENT_MODIFIED)))
        })
        .await;
        assert!(answer.is_none());
        assert_eq!(sent.get(), 1);
    }
}
