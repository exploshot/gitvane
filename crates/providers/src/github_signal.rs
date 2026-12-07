use shared_errors::{Error, Result};
use shared_types::pull_request_inbox::ConditionalValidatorRecord;

use crate::contract::inbox::InboxSignal;
use crate::github::GithubAdapter;
use crate::transport::conditional::{ConditionalOutcome, InboxSignalPoll, ValidatorCapture};

const NOTIFICATIONS_SEGMENT: &str = "notifications";
const PARTICIPATING_PARAMETER: &str = "participating";
const PARTICIPATING_ONLY: &str = "true";
const PER_PAGE_PARAMETER: &str = "per_page";
const SIGNAL_PAGE_SIZE: &str = "1";
const MALFORMED_NOTIFICATIONS: &str = "the provider notifications response is not a list";

impl GithubAdapter {
    // see NGG-336: participating notifications as a cheap conditional signal.
    pub async fn poll_inbox_signal(&self) -> Result<InboxSignalPoll> {
        let query = [
            (PARTICIPATING_PARAMETER, PARTICIPATING_ONLY.to_owned()),
            (PER_PAGE_PARAMETER, SIGNAL_PAGE_SIZE.to_owned()),
        ];
        let outcome = self.client().conditional_get(&[NOTIFICATIONS_SEGMENT], &query).await?;
        match outcome {
            ConditionalOutcome::NotModified { poll_interval } => Ok(InboxSignalPoll {
                signal: InboxSignal::Unchanged { poll_interval },
                pending: Vec::new(),
            }),
            ConditionalOutcome::Modified { value, poll_interval, validator, .. } => {
                if !value.is_array() {
                    return Err(Error::Validation { reason: MALFORMED_NOTIFICATIONS.to_owned() });
                }
                self.force_inbox_probes().await;
                Ok(InboxSignalPoll {
                    signal: InboxSignal::Changed { poll_interval },
                    pending: vec![validator],
                })
            }
            ConditionalOutcome::Unavailable => {
                self.force_inbox_probes().await;
                Ok(InboxSignalPoll { signal: InboxSignal::Unsupported, pending: Vec::new() })
            }
        }
    }

    // see NGG-3539
    async fn force_inbox_probes(&self) {
        self.inbox_pages.force_probe_where(|_| true).await;
    }

    pub async fn forget_cached_inbox_pages(&self) {
        self.inbox_pages.forget_where(|_| true).await;
    }

    pub fn commit_inbox_signal(&self, pending: &[ValidatorCapture]) -> Result<()> {
        self.client().commit_validators(pending)
    }

    pub fn conditional_validators(&self) -> Result<Vec<ConditionalValidatorRecord>> {
        self.client().validator_records()
    }
}
