//! Non-blocking event broadcast.
//!
//! Every subscriber gets its own bounded channel. Publishing never blocks: a full
//! subscriber simply loses the event (and the loss is counted), a disconnected
//! subscriber is forgotten. New subscribers first receive an [`Event::Snapshot`]
//! taken atomically with their registration, so they never miss a change.

use crossbeam_channel::{Receiver, Sender, TrySendError};
use gengfi_model::{Event, PlayerSnapshot};
use parking_lot::{Mutex, RwLock};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Capacity of each subscriber channel.
pub const SUBSCRIBER_CAPACITY: usize = 256;

/// Player snapshot shared between the engine (writer) and readers.
pub type SharedSnapshot = Arc<RwLock<PlayerSnapshot>>;

/// A subscription together with its own drop counter.
#[derive(Debug)]
pub struct Subscription {
    pub receiver: Receiver<Event>,
    /// Events this subscriber lost because its channel was full.
    pub dropped: Arc<AtomicU64>,
}

struct Subscriber {
    tx: Sender<Event>,
    dropped: Arc<AtomicU64>,
}

/// Broadcasts [`Event`]s to any number of subscribers.
pub struct EventBus {
    subscribers: Mutex<Vec<Subscriber>>,
    snapshot: SharedSnapshot,
    dropped_total: AtomicU64,
    published_total: AtomicU64,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new(Arc::new(RwLock::new(PlayerSnapshot::default())))
    }
}

impl EventBus {
    /// Creates a bus whose subscribers start with the content of `snapshot`.
    pub fn new(snapshot: SharedSnapshot) -> Self {
        Self {
            subscribers: Mutex::new(Vec::new()),
            snapshot,
            dropped_total: AtomicU64::new(0),
            published_total: AtomicU64::new(0),
        }
    }

    /// The snapshot sent to new subscribers.
    pub fn snapshot_source(&self) -> &SharedSnapshot {
        &self.snapshot
    }

    /// New subscription; the first received event is [`Event::Snapshot`].
    pub fn subscribe(&self) -> Receiver<Event> {
        self.subscribe_counted().receiver
    }

    /// Like [`EventBus::subscribe`], also returning the per-subscriber drop counter.
    pub fn subscribe_counted(&self) -> Subscription {
        let (tx, rx) = crossbeam_channel::bounded(SUBSCRIBER_CAPACITY);
        let dropped = Arc::new(AtomicU64::new(0));
        let mut subs = self.subscribers.lock();
        // Read the snapshot while holding the subscriber lock: an event published
        // concurrently is either reflected in the snapshot or delivered after it.
        let snapshot = self.snapshot.read().clone();
        let _ = tx.try_send(Event::Snapshot { snapshot: Box::new(snapshot) });
        subs.push(Subscriber { tx, dropped: dropped.clone() });
        Subscription { receiver: rx, dropped }
    }

    /// Delivers `event` to every subscriber without blocking.
    pub fn publish(&self, event: Event) {
        self.published_total.fetch_add(1, Ordering::Relaxed);
        let mut subs = self.subscribers.lock();
        subs.retain(|s| match s.tx.try_send(event.clone()) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                s.dropped.fetch_add(1, Ordering::Relaxed);
                self.dropped_total.fetch_add(1, Ordering::Relaxed);
                true
            }
            Err(TrySendError::Disconnected(_)) => false,
        });
    }

    /// Number of registered subscribers. Disconnected subscribers are pruned on
    /// the next publish, so the count may briefly include them.
    pub fn subscriber_count(&self) -> usize {
        self.subscribers.lock().len()
    }

    /// Total events dropped for full subscribers since creation.
    pub fn dropped_total(&self) -> u64 {
        self.dropped_total.load(Ordering::Relaxed)
    }

    /// Total events published since creation.
    pub fn published_total(&self) -> u64 {
        self.published_total.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_model::PlaybackStatus;

    #[test]
    fn first_message_is_snapshot() {
        let bus = EventBus::default();
        bus.snapshot_source().write().volume = 42;
        let rx = bus.subscribe();
        match rx.try_recv().unwrap() {
            Event::Snapshot { snapshot } => assert_eq!(snapshot.volume, 42),
            other => panic!("unexpected {other:?}"),
        }
        bus.publish(Event::Notice { message: "hi".into() });
        assert_eq!(rx.try_recv().unwrap(), Event::Notice { message: "hi".into() });
    }

    #[test]
    fn full_subscribers_drop_and_count() {
        let bus = EventBus::default();
        let sub = bus.subscribe_counted();
        for _ in 0..SUBSCRIBER_CAPACITY + 10 {
            bus.publish(Event::StatusChanged { status: PlaybackStatus::Playing });
        }
        // Capacity includes the initial snapshot.
        assert_eq!(sub.receiver.len(), SUBSCRIBER_CAPACITY);
        assert_eq!(sub.dropped.load(Ordering::Relaxed), 11);
        assert_eq!(bus.dropped_total(), 11);
        assert_eq!(bus.subscriber_count(), 1);
    }

    #[test]
    fn disconnected_subscribers_are_forgotten() {
        let bus = EventBus::default();
        let a = bus.subscribe();
        let _b = bus.subscribe();
        assert_eq!(bus.subscriber_count(), 2);
        drop(a);
        bus.publish(Event::Shutdown);
        assert_eq!(bus.subscriber_count(), 1);
    }
}
