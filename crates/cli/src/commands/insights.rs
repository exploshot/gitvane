use std::sync::Arc;

use clap::Subcommand;
use shared_types::provider::ProviderRepository;
use shared_types::{CiInsights, CiInsightsUnavailableReason};
use workspace_runtime::reads::{ReadOperation, ReadResult};

use crate::GlobalArgs;
use crate::commands::pr::linked_account;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::Target;

const CI_COMMAND: &str = "insights.ci";
const PR_PAGE_LIMIT: u32 = shared_types::MAX_PULL_REQUEST_PAGE_SIZE;
const PR_MAX_PAGES: u32 = shared_types::PULL_REQUEST_LIST_LIMIT / PR_PAGE_LIMIT;
const INVALID_PULL_REQUEST_NUMBER: &str = "cached pull request number is invalid";

#[derive(Debug, Clone, Subcommand, PartialEq, Eq)]
pub enum InsightsCommand {
    #[command(about = "Show flaky checks, duration trends and slowest CI jobs")]
    Ci {
        #[arg(long, help = "Pull request number to inspect")]
        number: Option<u64>,
    },
}

fn unavailable(reason: CiInsightsUnavailableReason) -> CiInsights {
    CiInsights::Unavailable { reason }
}

fn output(report: &CiInsights) -> Result<Output, Failure> {
    let text = serde_json::to_string_pretty(report)
        .map_err(|error| shared_errors::Error::Validation { reason: error.to_string() })?;
    Output::new(CI_COMMAND, report, format!("{text}\n"))
}

pub async fn run(command: InsightsCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    let target = match Target::open(global).await {
        Ok(target) => target,
        Err(_) => return output(&unavailable(CiInsightsUnavailableReason::RepositoryUnavailable)),
    };
    let report = match collect(command, &target).await {
        Ok(report) => report,
        Err(_) => unavailable(CiInsightsUnavailableReason::ProviderUnavailable),
    };
    match target.close().await {
        Ok(()) => output(&report),
        Err(_) => output(&unavailable(CiInsightsUnavailableReason::RepositoryUnavailable)),
    }
}

async fn collect(command: InsightsCommand, target: &Target) -> Result<CiInsights, Failure> {
    let InsightsCommand::Ci { number } = command;
    let directory = data_dir::app_data_dir()?;
    let sql = Arc::new(store::open_peer_sql_store(&directory)?);
    let service =
        gitvane_core::provider_service::ProviderService::new(Arc::clone(&sql), Arc::clone(&sql))?;
    service.restore().await?;
    let linked = match target {
        Target::Local(local) => linked_account(&sql, local).await?,
        Target::Remote(_) => {
            let remotes = match target.read(ReadOperation::Remotes {}).await {
                Ok(ReadResult::Remotes(remotes)) => remotes,
                Ok(_) | Err(_) => {
                    return Ok(unavailable(CiInsightsUnavailableReason::RepositoryUnavailable));
                }
            };
            let Some(linked) = linked_remote_account(&sql, &service, &remotes).await? else {
                return Ok(unavailable(CiInsightsUnavailableReason::ProviderUnavailable));
            };
            linked
        }
    };
    let cached = linked.cached_repository(&sql).await?;
    let number = match number {
        Some(number) if number > 0 => number,
        Some(_) => return Ok(unavailable(CiInsightsUnavailableReason::NoCheckHistory)),
        None => {
            let status = match target.read(ReadOperation::Status {}).await {
                Ok(status) => status,
                Err(_) => {
                    return Ok(unavailable(CiInsightsUnavailableReason::RepositoryUnavailable));
                }
            };
            let ReadResult::Status(status) = status else {
                return Ok(unavailable(CiInsightsUnavailableReason::RepositoryUnavailable));
            };
            let Some(head) = status.head_sha else {
                return Ok(unavailable(CiInsightsUnavailableReason::NoCheckHistory));
            };
            let mut selected = None;
            for page in 0..PR_MAX_PAGES {
                let response = linked.list(&sql, None, page, PR_PAGE_LIMIT).await?;
                if let Some(matched) = response
                    .items
                    .iter()
                    .filter(|item| item.head_oid == head)
                    .max_by_key(|item| item.number)
                {
                    selected = Some(u64::try_from(matched.number).map_err(|_| {
                        shared_errors::Error::Validation {
                            reason: INVALID_PULL_REQUEST_NUMBER.to_owned(),
                        }
                    })?);
                    break;
                }
                if response.returned < PR_PAGE_LIMIT as usize {
                    break;
                }
            }
            let Some(selected) = selected else {
                return Ok(unavailable(CiInsightsUnavailableReason::NoCheckHistory));
            };
            selected
        }
    };
    let repository = ProviderRepository {
        connection_id: linked.profile.account.connection_id.clone(),
        remote_id: cached.remote_repository_id,
        full_path: cached.full_path,
        web_url: String::new(),
        can_write: false,
    };
    let instance = store::CacheInstance::cli()?;
    let (cache, _) = store::open_cache_store(&directory, &instance)?;
    Ok(gitvane_core::ci_insights::collect(&service, &cache, repository, number).await)
}

pub async fn linked_remote_account(
    sql: &Arc<store::SqlStore>,
    service: &gitvane_core::provider_service::ProviderService,
    remotes: &[git_engine::RemoteEntry],
) -> Result<Option<gitvane_core::cli_provider::LinkedAccount>, Failure> {
    let resolution =
        gitvane_core::repository_provider_links::resolve_remote_forward_link(sql, remotes)
            .await?
            .resolution;
    let shared_types::ForwardRepositoryLinkResolution::Resolved { repository } = resolution else {
        return Ok(None);
    };
    let account_id = store::RecordId::parse(&repository.provider_account_id)?;
    let Some(account) = sql.find_provider_account(account_id.clone()).await? else {
        return Ok(None);
    };
    let Some(cached) =
        sql.find_provider_repository_by_full_path(account_id, repository.full_path.clone()).await?
    else {
        return Ok(None);
    };
    let mut matching = Vec::new();
    for profile in store::list_provider_profiles(sql)?.profiles {
        if service.connected_account_id(&profile.account.connection_id).await.as_deref()
            == Some(repository.provider_account_id.as_str())
        {
            matching.push(profile);
        }
    }
    let [profile] = matching.as_slice() else {
        return Ok(None);
    };
    Ok(Some(gitvane_core::cli_provider::LinkedAccount {
        profile: profile.clone(),
        account,
        full_path: cached.full_path,
        linked_remote_id: Some(cached.remote_repository_id),
    }))
}
