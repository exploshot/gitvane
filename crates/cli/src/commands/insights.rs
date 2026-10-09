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
    let report = match &target {
        Target::Local(_) => match collect(command, &target).await {
            Ok(report) => report,
            Err(_) => unavailable(CiInsightsUnavailableReason::ProviderUnavailable),
        },
        Target::Remote(_) => unavailable(CiInsightsUnavailableReason::RepositoryUnavailable),
    };
    match target.close().await {
        Ok(()) => output(&report),
        Err(_) => output(&unavailable(CiInsightsUnavailableReason::RepositoryUnavailable)),
    }
}

async fn collect(command: InsightsCommand, target: &Target) -> Result<CiInsights, Failure> {
    let InsightsCommand::Ci { number } = command;
    let Some(local) = (match target {
        Target::Local(local) => Some(local.as_ref()),
        Target::Remote(_) => None,
    }) else {
        return Ok(unavailable(CiInsightsUnavailableReason::RepositoryUnavailable));
    };
    let directory = data_dir::app_data_dir()?;
    let sql = Arc::new(store::open_peer_sql_store(&directory)?);
    let linked = linked_account(&sql, local).await?;
    let cached = linked.cached_repository(&sql).await?;
    let number = match number {
        Some(number) if number > 0 => number,
        Some(_) => return Ok(unavailable(CiInsightsUnavailableReason::NoCheckHistory)),
        None => {
            let status = target.read(ReadOperation::Status {}).await?;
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
    let service =
        gitvane_core::provider_service::ProviderService::new(Arc::clone(&sql), Arc::clone(&sql))?;
    service.restore().await?;
    let instance = store::CacheInstance::cli()?;
    let (cache, _) = store::open_cache_store(&directory, &instance)?;
    Ok(gitvane_core::ci_insights::collect(&service, &cache, repository, number).await)
}
