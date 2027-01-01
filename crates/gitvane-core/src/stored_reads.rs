use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::{Error, Result};
use shared_types::ci_runs::CiRunFilter;
use shared_types::provider::{ProviderIssueState, ProviderJobLog, ProviderRepository};
use store::SqlStore;
use store::issue_cache;
pub use store::issue_cache::Stored;

use crate::provider_service::ProviderService;

pub const LOG_TAIL_BYTES: usize = 256 * 1024;
pub const LOG_LINE_OVERHEAD_BYTES: usize = 32;

const ITEM_UNREADABLE: &str = "The stored copy cannot be named";
const CLOCK_UNAVAILABLE: &str = "System clock is unavailable";

#[derive(Debug, Clone, Serialize)]
pub enum StoredItem {
    IssueList(ProviderIssueState),
    Issue(u64),
    CiRuns(CiRunFilter),
    CiRun(String),
    CiLog(String),
}

impl StoredItem {
    fn name(&self) -> Result<String> {
        serde_json::to_string(self)
            .map_err(|_| Error::Validation { reason: ITEM_UNREADABLE.to_owned() })
    }
}

pub type StoredLog = (Option<i64>, bool, ProviderJobLog);

pub fn sign_in_needed(error: &Error) -> bool {
    matches!(
        error,
        Error::Authentication { .. }
            | Error::ProviderPermissionDenied { .. }
            | Error::ProviderAppBlocked { .. }
            | Error::ProviderSignOnRequired { .. }
            | Error::ProviderResponse { status_code: 401 | 403, .. }
    )
}

pub fn now_millis() -> Result<i64> {
    workspace_runtime::unix_millis::now()
        .map_err(|_| Error::Validation { reason: CLOCK_UNAVAILABLE.to_owned() })
}

fn without_cache<T>(outcome: Result<T>, absent: T) -> Result<T> {
    match outcome {
        Err(Error::IssueCacheUnavailable) => Ok(absent),
        other => other,
    }
}

pub async fn load<T: DeserializeOwned + Send + 'static>(
    sql: &SqlStore,
    service: &ProviderService,
    repository: &ProviderRepository,
    item: &StoredItem,
) -> Result<Option<Stored<T>>> {
    let account = match service.stored_account_id(&repository.connection_id).await {
        Ok(account) => account,
        Err(Error::ProviderAccountNotConnected) => return Ok(None),
        Err(error) => return Err(error),
    };
    let name = item.name()?;
    let found = issue_cache::load_read(sql, account.as_str(), &repository.remote_id, &name).await;
    without_cache(found, None)
}

pub async fn keep<T: Serialize>(
    sql: &SqlStore,
    service: &ProviderService,
    repository: &ProviderRepository,
    item: &StoredItem,
    value: T,
) -> Result<()> {
    let Some(account) = service.connected_account_id(&repository.connection_id).await else {
        return Ok(());
    };
    let stored = Stored { fetched_at_millis: now_millis()?, value };
    let name = item.name()?;
    let saved = issue_cache::save_read(sql, &account, &repository.remote_id, &name, &stored).await;
    without_cache(saved, ())
}

pub fn bounded_log(mut log: ProviderJobLog) -> (bool, ProviderJobLog) {
    let mut held = 0;
    let kept = log
        .lines
        .iter()
        .rev()
        .take_while(|line| {
            held += line.text.len() + LOG_LINE_OVERHEAD_BYTES;
            held <= LOG_TAIL_BYTES
        })
        .count();
    let cut = kept < log.lines.len();
    log.lines.drain(..log.lines.len() - kept);
    log.truncated |= cut;
    log.search_hits = Vec::new();
    log.search_hits_truncated = false;
    (cut, log)
}
