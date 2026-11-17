use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use shared_errors::RemoteConnectError;
use shared_types::remote_connect::RemoteRepositoryEvent;
use tokio::sync::mpsc;

pub type EventResult = std::result::Result<(), RemoteConnectError>;
pub type DeliverEvent = Arc<dyn Fn(&RemoteRepositoryEvent) -> EventResult + Send + Sync>;

#[derive(Default)]
struct Subscribers {
    next: u64,
    delivery: BTreeMap<u64, DeliverEvent>,
}

fn locked(shared: &Mutex<Subscribers>) -> MutexGuard<'_, Subscribers> {
    match shared.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

#[derive(Clone, Default)]
pub struct RepositoryEventHub {
    subscribers: Arc<Mutex<Subscribers>>,
}

pub struct RepositoryEventSubscription {
    id: u64,
    hub: Weak<Mutex<Subscribers>>,
}

pub struct RepositoryEvents {
    pub subscription: RepositoryEventSubscription,
    pub events: mpsc::UnboundedReceiver<RemoteRepositoryEvent>,
}

impl RepositoryEventHub {
    fn register(&self, deliver: DeliverEvent) -> u64 {
        let mut subscribers = locked(&self.subscribers);
        let id = subscribers.next;
        subscribers.next += 1;
        subscribers.delivery.insert(id, deliver);
        id
    }

    pub fn subscribe(&self, deliver: DeliverEvent) -> RepositoryEventSubscription {
        RepositoryEventSubscription {
            id: self.register(deliver),
            hub: Arc::downgrade(&self.subscribers),
        }
    }

    pub fn subscribe_for_life(&self, deliver: DeliverEvent) {
        self.register(deliver);
    }

    pub fn subscribe_channel(&self) -> RepositoryEvents {
        let (sender, events) = mpsc::unbounded_channel();
        let subscription = self.subscribe(Arc::new(move |event| {
            sender.send(event.clone()).map_err(|_| RemoteConnectError::SupervisorStopped)
        }));
        RepositoryEvents { subscription, events }
    }

    pub fn publish(&self, event: &RemoteRepositoryEvent) -> EventResult {
        let deliveries: Vec<DeliverEvent> =
            locked(&self.subscribers).delivery.values().cloned().collect();
        let mut outcome = Ok(());
        for deliver in deliveries {
            outcome = match (outcome, deliver(event)) {
                (Ok(()), next) => next,
                (Err(primary), Ok(())) => Err(primary),
                (Err(primary), Err(cleanup)) => Err(RemoteConnectError::CleanupFailed {
                    primary: Box::new(primary),
                    cleanup: Box::new(cleanup),
                }),
            };
        }
        outcome
    }

    pub fn subscriber_count(&self) -> usize {
        locked(&self.subscribers).delivery.len()
    }
}

impl Drop for RepositoryEventSubscription {
    fn drop(&mut self) {
        if let Some(subscribers) = self.hub.upgrade() {
            locked(&subscribers).delivery.remove(&self.id);
        }
    }
}
