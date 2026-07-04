use crate::config::ViewerConfig;
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone)]
pub(crate) struct SharedState {
    inner: Arc<Mutex<ViewerState>>,
}

impl SharedState {
    pub(crate) fn new(config: ViewerConfig) -> Self {
        Self {
            inner: Arc::new(Mutex::new(ViewerState::new(config))),
        }
    }

    pub(crate) fn snapshot(&self) -> ViewerSnapshot {
        self.inner.lock().expect("viewer state poisoned").snapshot()
    }

    pub(crate) fn subscribe(&self) -> Receiver<String> {
        let (tx, rx) = mpsc::channel();
        self.inner
            .lock()
            .expect("viewer state poisoned")
            .clients
            .push(tx);
        rx
    }

    pub(crate) fn set_connection(&self, connection: impl Into<String>, message: impl Into<String>) {
        let event = {
            let mut state = self.inner.lock().expect("viewer state poisoned");
            state.status.connection = connection.into();
            state.status.message = message.into();
            state.status.updated_unix_ms = unix_time_ms();
            sse_event("status", &state.snapshot())
        };
        self.broadcast(event);
    }

    pub(crate) fn apply_books(&self, update: AppliedEnvelope) {
        let event = {
            let mut state = self.inner.lock().expect("viewer state poisoned");
            state.status.connection = "connected".to_owned();
            state.status.message = "receiving market data".to_owned();
            state.status.updated_unix_ms = unix_time_ms();
            for book in update.books {
                state.books.insert(book.instrument.clone(), book);
            }
            for feed in update.feeds {
                state.feeds.insert(feed.instrument.clone(), feed);
            }
            state.snapshot_sequence = state.snapshot_sequence.saturating_add(1);
            sse_event("books", &state.snapshot())
        };
        self.broadcast(event);
    }

    fn broadcast(&self, event: String) {
        let mut state = self.inner.lock().expect("viewer state poisoned");
        state
            .clients
            .retain(|client| client.send(event.clone()).is_ok());
    }
}

struct ViewerState {
    config: ViewerConfig,
    pub(crate) status: ViewerStatus,
    pub(crate) books: BTreeMap<String, ViewerBook>,
    pub(crate) feeds: BTreeMap<String, ViewerFeed>,
    clients: Vec<Sender<String>>,
    snapshot_sequence: u64,
}

impl ViewerState {
    pub(crate) fn new(config: ViewerConfig) -> Self {
        Self {
            status: ViewerStatus {
                connection: "starting".to_owned(),
                message: "starting viewer".to_owned(),
                nats_url: config.nats_label.clone(),
                subjects: config.subjects.clone(),
                updated_unix_ms: unix_time_ms(),
            },
            config,
            books: BTreeMap::new(),
            feeds: BTreeMap::new(),
            clients: Vec::new(),
            snapshot_sequence: 0,
        }
    }

    pub(crate) fn snapshot(&self) -> ViewerSnapshot {
        ViewerSnapshot {
            sequence: self.snapshot_sequence,
            book_depth: self.config.book_depth,
            status: self.status.clone(),
            feeds: self.feeds.values().cloned().collect(),
            books: self.books.values().cloned().collect(),
        }
    }
}

#[derive(Clone, Serialize)]
pub(crate) struct ViewerSnapshot {
    pub(crate) sequence: u64,
    pub(crate) book_depth: usize,
    pub(crate) status: ViewerStatus,
    pub(crate) feeds: Vec<ViewerFeed>,
    pub(crate) books: Vec<ViewerBook>,
}

#[derive(Clone, Serialize)]
pub(crate) struct ViewerStatus {
    pub(crate) connection: String,
    pub(crate) message: String,
    pub(crate) nats_url: String,
    pub(crate) subjects: Vec<String>,
    pub(crate) updated_unix_ms: u128,
}

#[derive(Clone, Serialize)]
pub(crate) struct ViewerFeed {
    pub(crate) feed_id: String,
    pub(crate) instrument: String,
    pub(crate) exchange: String,
    pub(crate) channel: String,
    pub(crate) publisher_sequence: Option<u64>,
    pub(crate) publisher_session_id: Option<String>,
    pub(crate) event_ts_ns: Option<u64>,
    pub(crate) received_ts_ns: Option<u64>,
    pub(crate) normalized_ts_ns: Option<u64>,
    pub(crate) published_ts_ns: Option<u64>,
}

#[derive(Clone, Serialize)]
pub(crate) struct ViewerBook {
    pub(crate) instrument: String,
    pub(crate) bids: Vec<ViewerLevel>,
    pub(crate) asks: Vec<ViewerLevel>,
    pub(crate) best_bid: Option<ViewerLevel>,
    pub(crate) best_ask: Option<ViewerLevel>,
    pub(crate) mid: Option<f64>,
    pub(crate) spread_bps: Option<f64>,
    pub(crate) last_update_ns: Option<u64>,
    pub(crate) publisher_sequence: Option<u64>,
}

#[derive(Clone, Serialize)]
pub(crate) struct ViewerLevel {
    pub(crate) price: f64,
    pub(crate) quantity: f64,
}

pub(crate) struct AppliedEnvelope {
    pub(crate) feeds: Vec<ViewerFeed>,
    pub(crate) books: Vec<ViewerBook>,
}

pub(crate) fn sse_event(event: &str, snapshot: &ViewerSnapshot) -> String {
    let data = serde_json::to_string(snapshot).expect("viewer snapshot must serialize");
    format!("event: {event}\ndata: {data}\n\n")
}

pub(crate) fn unix_time_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}
