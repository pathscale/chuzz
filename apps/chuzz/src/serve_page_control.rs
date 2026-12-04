//! Typed request ownership and document wakes through nagoya notification.

use super::{ControlBridgeRequest, DebugResponse};
use blitz_control_protocol::latest::Once;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Wake, Waker};
use std::time::Duration;

/// Page turns served back to back before a queued control request goes first.
const MAX_CONSECUTIVE_PAGE_TURNS: usize = 4;
const PAGE_TURN_BUDGET: Duration = Duration::from_millis(16);

pub(super) struct Reply(Arc<Once<Arc<DebugResponse>>>, u64);
impl Reply {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self(Once::new(), super::scheduler_id()))
    }

    pub(super) fn trace_id(&self) -> u64 {
        self.1
    }
    pub(super) fn fill(&self, result: DebugResponse) -> bool {
        self.0.fill(Arc::new(result))
    }
    pub(super) async fn recv(&self) -> Option<Arc<DebugResponse>> {
        self.0.recv().await
    }
    async fn abandon(&self) {
        self.0.abandon().await;
    }
}
type DocumentRequest = (ControlBridgeRequest, Arc<Reply>, bool);

struct State {
    producer_open: bool,
    consumer_open: bool,
}
struct Ready {
    state: Mutex<State>,
    notification: nagoya::sync::Notify,
    page: AtomicBool,
}
impl Wake for Ready {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.page.store(true, Ordering::Release);
        self.notification.notify_one();
    }
}

pub(super) struct Sender {
    queue: spsc::Producer<Arc<DocumentRequest>>,
    ready: Arc<Ready>,
}
pub(super) struct Receiver {
    queue: spsc::Consumer<Arc<DocumentRequest>>,
    ready: Arc<Ready>,
    consecutive_page_turns: Cell<usize>,
    page_turn_time: Cell<Duration>,
}
pub(super) enum TrySendError {
    Full,
    Disconnected,
}
pub(super) enum RecvTimeoutError {
    Timeout,
    Disconnected,
}
pub(super) enum TryRecvError {
    Empty,
    Disconnected,
}

pub(super) fn channel(capacity: usize) -> (Sender, Receiver) {
    let (producer, consumer) = spsc::make(capacity);
    let ready = Arc::new(Ready {
        state: Mutex::new(State {
            producer_open: true,
            consumer_open: true,
        }),
        notification: nagoya::sync::Notify::new(),
        page: AtomicBool::new(false),
    });
    (
        Sender {
            queue: producer,
            ready: Arc::clone(&ready),
        },
        Receiver {
            queue: consumer,
            ready,
            consecutive_page_turns: Cell::new(0),
            page_turn_time: Cell::new(Duration::ZERO),
        },
    )
}

impl Sender {
    pub(super) fn document_waker(&self) -> Waker {
        Waker::from(Arc::clone(&self.ready))
    }
    pub(super) fn try_send(&self, request: Arc<DocumentRequest>) -> Result<(), TrySendError> {
        let state = self
            .ready
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let id = request.1.trace_id();
        let at = super::scheduler_now();
        if !state.consumer_open {
            drop(state);
            if let Some(at) = at {
                super::scheduler_event("control.disconnected", id, at, None);
            }
            return Err(TrySendError::Disconnected);
        }
        let full = self.queue.try_push(request).is_some();
        if !full && !super::reactor_defect("page-ring-wakeup") {
            self.ready.notification.notify_one();
        }
        drop(state);
        if let Some(at) = at {
            let event = if full {
                "control.full"
            } else {
                "control.enqueue"
            };
            super::scheduler_event(event, id, at, None);
        }
        if full {
            return Err(TrySendError::Full);
        }
        Ok(())
    }
}

fn take(request: Arc<DocumentRequest>) -> DocumentRequest {
    if let Some(at) = super::scheduler_now() {
        super::scheduler_event("control.dequeue", request.1.trace_id(), at, None);
    }
    match Arc::try_unwrap(request) {
        Ok(request) => request,
        Err(_) => panic!("document request ownership was shared"),
    }
}

impl Receiver {
    pub(super) fn record_page_turn(&self, elapsed: Duration) {
        self.page_turn_time
            .set(self.page_turn_time.get().saturating_add(elapsed));
    }

    fn pop_control(&self) -> Option<DocumentRequest> {
        let request = self.queue.try_pop()?;
        self.consecutive_page_turns.set(0);
        self.page_turn_time.set(Duration::ZERO);
        Some(take(request))
    }

    #[cfg(feature = "reactor-witness")]
    pub(super) async fn recv_arc(&self) -> Result<Arc<DocumentRequest>, TryRecvError> {
        loop {
            if let Some(request) = self.queue.try_pop() {
                return Ok(request);
            }
            if !self
                .ready
                .state
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .producer_open
            {
                return Err(TryRecvError::Disconnected);
            }
            self.ready.notification.notified().await;
        }
    }
    pub(super) fn recv_timeout(
        &self,
        timeout: Duration,
    ) -> Result<DocumentRequest, RecvTimeoutError> {
        self.receive(Some(timeout))
    }
    pub(super) fn receive(
        &self,
        timeout: Option<Duration>,
    ) -> Result<DocumentRequest, RecvTimeoutError> {
        let next = async {
            loop {
                let notification = self.ready.notification.notified();
                futures::pin_mut!(notification);
                notification.as_mut().enable();
                // A page wake represents JavaScript or host work that has
                // already been scheduled. Give it a turn before accepting a
                // later control request: otherwise a burst of inspect/capture
                // requests can overtake the promise continuations produced by
                // an action (including WebGPU submission and canvas present).
                // At either cap, queued control goes first and the page wake
                // stays set for the next receive decision.
                if self.ready.page.load(Ordering::Acquire) {
                    let turns = self.consecutive_page_turns.get();
                    if (turns >= MAX_CONSECUTIVE_PAGE_TURNS
                        || self.page_turn_time.get() >= PAGE_TURN_BUDGET)
                        && let Some(request) = self.pop_control()
                    {
                        return ("control_at_page_cap", Ok(request));
                    }
                    if self.ready.page.swap(false, Ordering::AcqRel) {
                        self.consecutive_page_turns.set(turns.saturating_add(1));
                        return ("page_wake", Err(RecvTimeoutError::Timeout));
                    }
                }
                if let Some(request) = self.pop_control() {
                    return ("control", Ok(request));
                }
                if !self
                    .ready
                    .state
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .producer_open
                {
                    return ("disconnected", Err(RecvTimeoutError::Disconnected));
                }
                // Await even when enable reserved a permit. Polling consumes
                // it; dropping an unpolled reservation returns the permit and
                // makes the next empty receive spin on the same notification.
                notification.await;
            }
        };
        let started = super::scheduler_now();
        let (wake_reason, result) = crate::profile::block_on("rust.wait.headless_receive", async {
            match timeout {
                Some(timeout) => nagoya::timeout(timeout, next)
                    .await
                    .unwrap_or(("deadline_expired", Err(RecvTimeoutError::Timeout))),
                None => next.await,
            }
        });
        if let Some(start) = started {
            super::trace_headless_receive(wake_reason, start, timeout, std::time::Instant::now());
        }
        result
    }
    pub(super) fn try_recv(&self) -> Result<DocumentRequest, TryRecvError> {
        if let Some(request) = self.pop_control() {
            return Ok(request);
        }
        if self
            .ready
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .producer_open
        {
            Err(TryRecvError::Empty)
        } else {
            Err(TryRecvError::Disconnected)
        }
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        self.ready
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .producer_open = false;
        self.ready.notification.notify_one();
    }
}
impl Drop for Receiver {
    fn drop(&mut self) {
        self.ready
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .consumer_open = false;
        while let Some(request) = self.queue.try_pop() {
            nagoya::block_on(request.1.abandon());
        }
    }
}
