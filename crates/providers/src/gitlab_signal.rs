use std::time::Duration;

use reqwest::header::HeaderMap;
use serde_json::Value;
use shared_errors::Result;
use shared_types::{PrInboxBucket, pull_request_inbox::ConditionalValidatorRecord};

use crate::contract::inbox::InboxSignal;
use crate::gitlab::{GITLAB_QUERY_STATE_OPENED, GitlabAdapter};
use crate::gitlab_inbox::{
    ACCOUNT_ID_FIELD, MERGE_REQUESTS_SEGMENT, ORDER_BY_KEY, ORDER_BY_UPDATED_AT, SORT_DESCENDING,
    SORT_KEY, merge_request_filter,
};
use crate::transport::conditional::{ConditionalOutcome, InboxSignalPoll, ValidatorCapture};
use crate::transport::headers::{HeaderReading, read_numeric_header};
use crate::wire::{self, invalid};

const PER_PAGE_PARAMETER: &str = "per_page";
const SIGNAL_PAGE_SIZE: &str = "1";
const SIGNAL_PAGE_LIMIT: usize = 1;
const TOTAL_HEADER: &str = "x-total";
const EMPTY_PAGE_MARKER: &str = "none";
const ID_FIELD: &str = "id";
const UPDATED_AT_FIELD: &str = "updated_at";
const MALFORMED_MERGE_REQUESTS: &str = "the provider merge request response is not a bounded list";
const MALFORMED_TOTAL: &str = "the provider merge request total header is malformed";

enum ProbeSignal {
    Changed(Option<Duration>, Option<ValidatorCapture>),
    Unchanged(Option<Duration>),
    Unsupported,
}

impl GitlabAdapter {
    // see NGG-336: fingerprint of the open-MR count and the latest update.
    pub async fn poll_inbox_signal(&self) -> Result<InboxSignalPoll> {
        let account_id =
            wire::positive_number_field(self.scope().account().as_str(), ACCOUNT_ID_FIELD)?;
        let mut pending = Vec::new();
        let mut changed = false;
        let mut poll_interval = None;
        for bucket in [PrInboxBucket::Authored, PrInboxBucket::ReviewRequested] {
            match self.probe(bucket, &account_id).await? {
                ProbeSignal::Unsupported => {
                    return Ok(InboxSignalPoll {
                        signal: InboxSignal::Unsupported,
                        pending: Vec::new(),
                    });
                }
                ProbeSignal::Unchanged(interval) => {
                    poll_interval = poll_interval.max(interval);
                }
                ProbeSignal::Changed(interval, capture) => {
                    changed = true;
                    poll_interval = poll_interval.max(interval);
                    if let Some(capture) = capture {
                        pending.push(capture);
                    }
                }
            }
        }
        let signal = if changed {
            InboxSignal::Changed { poll_interval }
        } else {
            InboxSignal::Unchanged { poll_interval }
        };
        Ok(InboxSignalPoll { signal, pending })
    }

    pub fn commit_inbox_signal(&self, pending: &[ValidatorCapture]) -> Result<()> {
        self.client().commit_validators(pending)
    }

    async fn probe(&self, bucket: PrInboxBucket, account_id: &str) -> Result<ProbeSignal> {
        let mut query = merge_request_filter(bucket, account_id, GITLAB_QUERY_STATE_OPENED);
        query.push((PER_PAGE_PARAMETER, SIGNAL_PAGE_SIZE.to_owned()));
        query.push((ORDER_BY_KEY, ORDER_BY_UPDATED_AT.to_owned()));
        query.push((SORT_KEY, SORT_DESCENDING.to_owned()));
        let outcome = self
            .client()
            .fingerprint_get(&[MERGE_REQUESTS_SEGMENT], &query, merge_request_fingerprint)
            .await?;
        match outcome {
            ConditionalOutcome::NotModified { poll_interval } => {
                Ok(ProbeSignal::Unchanged(poll_interval))
            }
            ConditionalOutcome::Modified { poll_interval, validator, .. } => {
                Ok(ProbeSignal::Changed(poll_interval, Some(validator)))
            }
            ConditionalOutcome::Unavailable => Ok(ProbeSignal::Unsupported),
        }
    }

    pub fn conditional_validators(&self) -> Result<Vec<ConditionalValidatorRecord>> {
        self.client().validator_records()
    }
}

fn merge_request_fingerprint(value: &Value, headers: &HeaderMap) -> Result<Option<String>> {
    let items = value.as_array().ok_or_else(|| invalid(MALFORMED_MERGE_REQUESTS))?;
    if items.len() > SIGNAL_PAGE_LIMIT {
        return Err(invalid(MALFORMED_MERGE_REQUESTS));
    }
    let total = match read_numeric_header(headers, TOTAL_HEADER) {
        HeaderReading::Value(total) => total,
        HeaderReading::Absent => return Ok(None),
        HeaderReading::Malformed => return Err(invalid(MALFORMED_TOTAL)),
    };
    let Some(latest) = items.first() else {
        return Ok(Some(format!("{total}:{EMPTY_PAGE_MARKER}")));
    };
    let id = wire::count(latest, ID_FIELD)?;
    let updated_at = wire::text(latest, UPDATED_AT_FIELD)?;
    Ok(Some(format!("{total}:{id}:{updated_at}")))
}
