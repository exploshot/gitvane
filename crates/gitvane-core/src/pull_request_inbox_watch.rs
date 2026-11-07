use shared_errors::Error;
use shared_types::pull_request_inbox::PrInboxChangedEvent;
use tokio::sync::watch;

use crate::pull_request_inbox::PrInboxChangeSink;

const INBOX_WATCH_CLOSED: &str = "pull request inbox change listeners are gone";

pub type PrInboxChangeReceiver = watch::Receiver<Option<PrInboxChangedEvent>>;

pub struct PrInboxWatchSink {
    sender: watch::Sender<Option<PrInboxChangedEvent>>,
}

impl PrInboxWatchSink {
    pub fn channel() -> (Self, PrInboxChangeReceiver) {
        let (sender, receiver) = watch::channel(None);
        (Self { sender }, receiver)
    }

    pub fn subscribe(&self) -> PrInboxChangeReceiver {
        self.sender.subscribe()
    }
}

impl PrInboxChangeSink for PrInboxWatchSink {
    fn inbox_changed(&self, event: PrInboxChangedEvent) -> Result<(), Error> {
        self.sender
            .send(Some(event))
            .map_err(|_| Error::Ipc { detail: INBOX_WATCH_CLOSED.to_owned() })
    }
}
