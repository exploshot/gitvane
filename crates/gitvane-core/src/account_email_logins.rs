use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use providers::contract::identity::RepositoryIdentity;
use providers::github_account_emails::{EmailLogins, EmailLoginsOutcome};
use shared_errors::{Error, Result};
use shared_types::provider::ProviderRepository;
use workspace_runtime::blocking::run_blocking;

use crate::provider_adapter::Adapter;

const EMAIL_LOGINS_TTL_SECONDS: u64 = 24 * 60 * 60;
const READ_OPERATION: &str = "account_email_logins_read";
const WRITE_OPERATION: &str = "account_email_logins_write";

pub struct CachedAccountEmails {
    pub logins: EmailLogins,
    pub fresh: bool,
}

fn now_unix() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .map_err(|error| Error::Validation { reason: error.to_string() })
}

pub async fn cached_account_emails(
    cache: Arc<store::StoreHandle>,
    repository: &ProviderRepository,
) -> Result<Option<CachedAccountEmails>> {
    let connection = repository.connection_id.clone();
    let remote = repository.remote_id.clone();
    let cached = run_blocking(READ_OPERATION, move || {
        store::get_account_email_logins(&cache, &connection, &remote)
    })
    .await?;
    let now = now_unix()?;
    Ok(cached.map(|cached| CachedAccountEmails {
        fresh: cached.is_fresh(now, EMAIL_LOGINS_TTL_SECONDS),
        logins: cached.logins,
    }))
}

pub async fn refresh_account_emails(
    cache: Arc<store::StoreHandle>,
    repository: &ProviderRepository,
    adapter: &Adapter,
    identity: &RepositoryIdentity,
) -> Result<EmailLoginsOutcome> {
    let mut outcome = adapter.github_email_logins(identity).await?;
    let complete = outcome.failures.is_empty();
    let connection = repository.connection_id.clone();
    let remote = repository.remote_id.clone();
    let fetched = outcome.logins.clone();
    let now = now_unix()?;
    outcome.logins = run_blocking(WRITE_OPERATION, move || {
        let existing = store::get_account_email_logins(&cache, &connection, &remote)?;
        let merged = match (complete, existing) {
            (true, _) => store::CachedEmailLogins { fetched_at_unix: now, logins: fetched },
            (false, Some(mut cached)) => {
                cached.logins.extend(fetched);
                cached
            }
            (false, None) if fetched.is_empty() => return Ok(fetched),
            (false, None) => store::CachedEmailLogins { fetched_at_unix: 0, logins: fetched },
        };
        store::put_account_email_logins(&cache, &connection, &remote, &merged)?;
        Ok(merged.logins)
    })
    .await?;
    Ok(outcome)
}
