use crate::commands::pr::linked_account;
use clap::{Subcommand, ValueEnum};
use shared_errors::{Error, InsightUnavailability};
use shared_types::provider::{ProviderKind, ProviderRepository};
use shared_types::repository_insights::{
    ActivityGrouping, ActivityQuery, ActivityUnavailableReason, CouplingReport,
    CouplingUnavailableReason, HistorySizeOutcome, HistorySizeUnavailable,
    INSIGHT_REMOTE_SESSION_REASON, INSIGHT_REPOSITORY_REASON, OwnershipGaps, RepositoryActivity,
};
use shared_types::{
    CiInsights, CiInsightsUnavailableReason, MessageAvailability, MessageInsights,
    MessageUnavailableReason, PrInsightsUnavailableReason, RepositoryPrInsightsState,
};
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};
use std::time::{SystemTime, UNIX_EPOCH};
use workspace_runtime::file_hotspots::FileHotspots;
use workspace_runtime::reads::{ReadOperation, ReadResult};

use super::history::RefSelection;
use crate::GlobalArgs;
use crate::data_dir;
use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::views::sanitize;
use workspace_runtime::message_insights::SAMPLE_LIMIT;
const ACTIVITY_COMMAND: &str = "insights.activity";
const CI_COMMAND: &str = "insights.ci";
const PR_PAGE_LIMIT: u32 = shared_types::MAX_PULL_REQUEST_PAGE_SIZE;
const PR_MAX_PAGES: u32 = shared_types::PULL_REQUEST_LIST_LIMIT / PR_PAGE_LIMIT;
const INVALID_PULL_REQUEST_NUMBER: &str = "cached pull request number is invalid";
const PRS_COMMAND: &str = "insights.prs";
const PRS_ABOUT: &str = "Summarize synced pull request flow for this repository";
const AVAILABLE_TEXT: &str = "Repository pull request insights are available.\n";
const PR_UNAVAILABLE_TEXT: &str = "Repository pull request insights are unavailable.\n";
const PR_INSIGHTS_CURRENT_DIRECTORY: &str = "pr_insights_current_directory";
const ACTIVITY_ABOUT: &str =
    "Show the contribution calendar, punch card, volume and largest commits";
const SECONDS_PER_DAY: u64 = 86400;
const DEFAULT_DAYS: i64 = 365;
const DEFAULT_GROUPING: GroupBy = GroupBy::Week;
const ACTIVITY_PROGRESS_POLL: Duration = Duration::from_millis(100);
const UNAVAILABLE: &str = "Repository activity is unavailable.\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum GroupBy {
    Day,
    Week,
    Month,
}

impl From<GroupBy> for ActivityGrouping {
    fn from(value: GroupBy) -> Self {
        match value {
            GroupBy::Day => Self::Day,
            GroupBy::Week => Self::Week,
            GroupBy::Month => Self::Month,
        }
    }
}

pub async fn wait_for_activity<F, FutureRead>(mut read: F) -> Result<RepositoryActivity, Failure>
where
    F: FnMut() -> FutureRead,
    FutureRead: Future<Output = Result<RepositoryActivity, Failure>>,
{
    loop {
        let activity = read().await?;
        if !matches!(activity, RepositoryActivity::Building) {
            return Ok(activity);
        }
        tokio::time::sleep(ACTIVITY_PROGRESS_POLL).await;
    }
}

pub async fn activity(
    from_day: Option<i64>,
    through_day: Option<i64>,
    group_by: GroupBy,
    target: &Target,
) -> Result<Output, Failure> {
    let query = activity_query(from_day, through_day, group_by)?;
    activity_for_query(query, target).await
}

async fn activity_for_query(query: ActivityQuery, target: &Target) -> Result<Output, Failure> {
    let indexed = match target
        .indexed_read(
            ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false },
            None,
        )
        .await
    {
        Ok(indexed) => indexed,
        Err(error) => return activity_read_failure(error),
    };
    let ReadResult::CommitIndexStatus(mut status) = indexed else {
        return Err(result_mismatch(ACTIVITY_COMMAND));
    };
    while !status.is_complete {
        let progress = match target
            .read(ReadOperation::CommitIndexProgress { snapshot: status.snapshot.clone() })
            .await
        {
            Ok(progress) => progress,
            Err(error) => {
                return activity_read_failure(error);
            }
        };
        let ReadResult::CommitIndexProgress(next) = progress else {
            return Err(result_mismatch(ACTIVITY_COMMAND));
        };
        status = next;
        if !status.is_complete {
            tokio::time::sleep(ACTIVITY_PROGRESS_POLL).await;
        }
    }
    let activity = match wait_for_activity(|| {
        let snapshot = status.snapshot.clone();
        let query = query.clone();
        async move {
            let read = target.read(ReadOperation::RepositoryActivity { snapshot, query }).await?;
            let ReadResult::RepositoryActivity(activity) = read else {
                return Err(result_mismatch(ACTIVITY_COMMAND));
            };
            Ok(activity)
        }
    })
    .await
    {
        Ok(activity) => activity,
        Err(error) => return activity_read_failure(error),
    };
    let text = match &activity {
        RepositoryActivity::Ready { calendar, indexed_count, .. } => {
            format!("{indexed_count} commits indexed across {} active days\n", calendar.len())
        }
        RepositoryActivity::Building => return Err(result_mismatch(ACTIVITY_COMMAND)),
        RepositoryActivity::Unavailable { .. } => UNAVAILABLE.to_owned(),
    };
    Output::new(ACTIVITY_COMMAND, &activity, text)
}

fn activity_query(
    from_day: Option<i64>,
    through_day: Option<i64>,
    group_by: GroupBy,
) -> Result<ActivityQuery, Failure> {
    let today = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| Error::Validation { reason: error.to_string() })?
        .as_secs()
        / SECONDS_PER_DAY;
    let today = i64::try_from(today)
        .map_err(|_| Error::Validation { reason: "activity clock is out of range".to_owned() })?;
    let through_day = match through_day {
        Some(day) => day,
        None => today,
    };
    let from_day = match from_day {
        Some(day) => day,
        None => through_day.checked_sub(DEFAULT_DAYS - 1).ok_or_else(|| Error::Validation {
            reason: "activity date range is invalid".to_owned(),
        })?,
    };
    let query = ActivityQuery { from_day, through_day, grouping: group_by.into(), selection: None };
    workspace_runtime::repository_insights::validate_query(&query)?;
    Ok(query)
}

pub async fn activity_global(
    from_day: Option<i64>,
    through_day: Option<i64>,
    group_by: GroupBy,
    global: &GlobalArgs,
) -> Result<Output, Failure> {
    let query = activity_query(from_day, through_day, group_by)?;
    let target = match Target::open(global).await {
        Ok(target) => target,
        Err(error) => return activity_read_failure(error),
    };
    let output = activity_for_query(query, &target).await;
    let closed = target.close().await;
    settle_activity(output, closed)
}

pub fn settle_activity(
    output: Result<Output, Failure>,
    closed: Result<(), Error>,
) -> Result<Output, Failure> {
    match Failure::settle(output, closed) {
        Err(error) => activity_read_failure(error),
        other => other,
    }
}

pub fn activity_read_failure(failure: Failure) -> Result<Output, Failure> {
    match insight_failure(&failure) {
        Some(InsightUnavailability::Repository) => {
            unavailable_activity(ActivityUnavailableReason::Repository)
        }
        Some(InsightUnavailability::RemoteSession) => {
            unavailable_activity(ActivityUnavailableReason::RemoteSession)
        }
        None => Err(failure),
    }
}

fn unavailable_activity(reason: ActivityUnavailableReason) -> Result<Output, Failure> {
    let activity = RepositoryActivity::Unavailable { reason };
    Output::new(ACTIVITY_COMMAND, &activity, UNAVAILABLE.to_owned())
}
async fn local_prs(global: &GlobalArgs) -> Result<RepositoryPrInsightsState, Failure> {
    if global.repo.is_none() {
        match std::env::current_dir() {
            Ok(_) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(RepositoryPrInsightsState::Unavailable {
                    reason: PrInsightsUnavailableReason::Repository,
                });
            }
            Err(error) => {
                return Err(Error::Repo {
                    operation: PR_INSIGHTS_CURRENT_DIRECTORY,
                    path: None,
                    detail: error.to_string(),
                }
                .into());
            }
        }
    }
    let target = match Target::open(global).await {
        Ok(target) => target,
        Err(error) if insight_failure(&error) == Some(InsightUnavailability::Repository) => {
            return Ok(RepositoryPrInsightsState::Unavailable {
                reason: PrInsightsUnavailableReason::Repository,
            });
        }
        Err(error) => return Err(error),
    };
    let result = async {
        let canonical = target.local()?.common_directory().to_path_buf();
        let directory = data_dir::app_data_dir()?;
        let sql = store::open_peer_sql_store(&directory)?;
        let instance = store::CacheInstance::cli()?;
        let (cache, _) = store::open_cache_store(&directory, &instance)?;
        Ok(workspace_runtime::pr_flow_insights::load_by_repository_identity(
            &canonical, &sql, &cache,
        )
        .await?)
    }
    .await;
    Failure::settle(result, target.close().await)
}

pub async fn prs(global: &GlobalArgs) -> Result<Output, Failure> {
    let state = if global.remote.is_some() {
        if global.grant.is_none() {
            return Err(Error::RepositoryNotInSession { path: None }.into());
        }
        match Target::open(global).await {
            Ok(target) => {
                let read = match target.read(ReadOperation::Remotes {}).await {
                    Ok(ReadResult::Remotes(_)) => Ok(RepositoryPrInsightsState::Unavailable {
                        reason: PrInsightsUnavailableReason::SyncedData,
                    }),
                    Ok(_) => Err(result_mismatch(PRS_COMMAND)),
                    Err(error) => Err(error),
                };
                match Failure::settle(read, target.close().await) {
                    Ok(state) => state,
                    Err(error) => match insight_failure(&error) {
                        Some(reason) => pr_unavailable(reason),
                        None => return Err(error),
                    },
                }
            }
            Err(error) => match insight_failure(&error) {
                Some(reason) => pr_unavailable(reason),
                None => return Err(error),
            },
        }
    } else {
        local_prs(global).await?
    };
    let text = match &state {
        RepositoryPrInsightsState::Available { .. } => AVAILABLE_TEXT,
        RepositoryPrInsightsState::Unavailable { .. } => PR_UNAVAILABLE_TEXT,
    };
    Output::new(PRS_COMMAND, &state, text.to_owned())
}

fn pr_unavailable(unavailability: InsightUnavailability) -> RepositoryPrInsightsState {
    let reason = match unavailability {
        InsightUnavailability::Repository => PrInsightsUnavailableReason::Repository,
        InsightUnavailability::RemoteSession => PrInsightsUnavailableReason::RemoteSession,
    };
    RepositoryPrInsightsState::Unavailable { reason }
}

fn unavailable_ci(reason: CiInsightsUnavailableReason) -> CiInsights {
    CiInsights::Unavailable { reason }
}

pub fn ci_output(report: &CiInsights) -> Result<Output, Failure> {
    let text = serde_json::to_string_pretty(report)
        .map_err(|error| shared_errors::Error::Validation { reason: error.to_string() })?;
    Output::new(CI_COMMAND, report, format!("{text}\n"))
}

pub async fn run_ci(number: Option<u64>, global: &GlobalArgs) -> Result<Output, Failure> {
    let target = match Target::open(global).await {
        Ok(target) => target,
        Err(error) => return ci_collect_failure(error),
    };
    let report = collect(number, &target).await;
    let output = match report {
        Ok(report) => ci_output(&report),
        Err(error) => ci_collect_failure(error),
    };
    match Failure::settle(output, target.close().await) {
        Err(error) => ci_collect_failure(error),
        other => other,
    }
}

pub fn ci_collect_failure(error: Failure) -> Result<Output, Failure> {
    match insight_failure(&error) {
        Some(InsightUnavailability::Repository) => {
            ci_output(&unavailable_ci(CiInsightsUnavailableReason::RepositoryUnavailable))
        }
        Some(InsightUnavailability::RemoteSession) => {
            ci_output(&unavailable_ci(CiInsightsUnavailableReason::RemoteSession))
        }
        None => Err(error),
    }
}

async fn collect(number: Option<u64>, target: &Target) -> Result<CiInsights, Failure> {
    let directory = data_dir::app_data_dir()?;
    let sql = Arc::new(store::open_peer_sql_store(&directory)?);
    let service =
        gitvane_core::provider_service::ProviderService::new(Arc::clone(&sql), Arc::clone(&sql))?;
    service.restore().await?;
    let linked = match target {
        Target::Local(local) => linked_account(&sql, local).await?,
        Target::Remote(_) => {
            let remotes = match target.read(ReadOperation::Remotes {}).await? {
                ReadResult::Remotes(remotes) => remotes,
                _ => return Err(result_mismatch(CI_COMMAND)),
            };
            let Some(linked) = linked_remote_account(&sql, &service, &remotes).await? else {
                return Ok(unavailable_ci(CiInsightsUnavailableReason::ProviderUnavailable));
            };
            linked
        }
    };
    let cached = linked.cached_repository(&sql).await?;
    let number = match number {
        Some(number) if number > 0 => number,
        Some(_) => return Ok(unavailable_ci(CiInsightsUnavailableReason::NoCheckHistory)),
        None => {
            let status = target.read(ReadOperation::Status {}).await?;
            let ReadResult::Status(status) = status else {
                return Err(result_mismatch(CI_COMMAND));
            };
            let Some(head) = status.head_sha else {
                return Ok(unavailable_ci(CiInsightsUnavailableReason::NoCheckHistory));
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
                return Ok(unavailable_ci(CiInsightsUnavailableReason::NoCheckHistory));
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
    Ok(gitvane_core::ci_insights::collect(&service, &cache, repository, number).await?)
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
const HOTSPOTS_COMMAND: &str = "insights.hotspots";
const OWNERS_COMMAND: &str = "insights.owners";
const COUPLING_COMMAND: &str = "insights.coupling";
const COUPLING_ABOUT: &str = "Show files that usually change with a repository path";
const COUPLING_READY: &str = "Coupling based on recent commits";
const COUPLING_UNAVAILABLE: &str = "Coupling unavailable";
const PERCENT_SCALE: f64 = 100.0;
const DEFAULT_WINDOW_SECONDS: i64 = 90 * 24 * 60 * 60;
const SECONDS_OUT_OF_RANGE: &str = "current time is outside the hotspot window range";
const UNAVAILABLE_PREFIX: &str = "Unavailable: ";
const INDEX_BUILDING_TEXT: &str = "Repository history is indexing. Retry shortly.\n";
const SNAPSHOT_REPLACED_TEXT: &str = "Repository history changed. Retry shortly.\n";
const NO_OWNER_GAPS_TEXT: &str = "No uncovered hotspot files.\n";
const REPOSITORY_NOT_IN_SESSION_CODE: &str = "repository_not_in_session";
const PROVIDER_REPOSITORY_NOT_ADMITTED_CODE: &str = "provider_repository_not_admitted";
const INVALID_COUPLING_COUNTS: &str = "coupling relation has invalid counts";
const UNSUPPORTED_INSIGHTS_COMMAND: &str = "unsupported insights command";

const COMMAND: &str = "insights.messages";
const INDEX_WAIT: Duration = Duration::from_secs(3);
const INDEX_POLL: Duration = Duration::from_millis(50);
const UNAVAILABLE_TEXT: &str = "Commit-message guidance unavailable.\n";
const INDEXING_TEXT: &str = "Indexing: commit-message guidance unavailable.\n";
const NO_HISTORY_TEXT: &str = "No history: commit-message guidance unavailable.\n";
const SIZE_COMMAND: &str = "insights.size";
const SIZE_TITLE: &str = "Largest history blobs";
const SIZE_UNAVAILABLE: &str = "History size audit is unavailable.\n";
const SIZE_ESTIMATE: &str = "Estimated recoverable bytes for listed unique blobs: ";
const HEAD_STATE: &str = "HEAD";
const RETAINED_STATE: &str = "retained at HEAD under another path";
const HISTORICAL_STATE: &str = "history";

#[derive(Clone, Copy)]
pub enum InsightsKind {
    Messages,
    Size,
    Hotspots,
    Coupling,
    Other,
}

#[derive(Debug, Clone, Subcommand, PartialEq, Eq)]
pub enum InsightsCommand {
    #[command(about = "Show flaky checks, duration trends and slowest CI jobs")]
    Ci {
        #[arg(long, help = "Pull request number to inspect")]
        number: Option<u64>,
    },
    #[command(about = PRS_ABOUT)]
    Prs,
    #[command(about = ACTIVITY_ABOUT)]
    Activity {
        #[arg(long, help = "First UTC day as a Unix day number")]
        from_day: Option<i64>,
        #[arg(long, help = "Last UTC day as a Unix day number")]
        through_day: Option<i64>,
        #[arg(long, value_enum, default_value_t = DEFAULT_GROUPING)]
        group_by: GroupBy,
    },

    #[command(about = "Show repository commit-message conventions and staged-path suggestions")]
    Messages,
    #[command(about = "List the largest blobs reachable in repository history")]
    Size {
        #[command(flatten)]
        refs: RefSelection,
    },
    #[command(about = "Rank file churn in indexed repository history")]
    Hotspots {
        #[arg(long, help = "Include commits since this Unix timestamp in seconds")]
        since: Option<i64>,
    },
    #[command(about = "Show hotspot files and directories without CODEOWNERS coverage")]
    Owners {
        #[arg(long, help = "Include commits since this Unix timestamp in seconds")]
        since: Option<i64>,
    },
    #[command(about = COUPLING_ABOUT)]
    Coupling {
        #[arg(value_name = "PATH", value_parser = crate::parse_text, help = "Repository path to inspect for coupled changes")]
        path: String,
    },
}

impl InsightsCommand {
    pub fn kind(&self) -> InsightsKind {
        match self {
            Self::Messages => InsightsKind::Messages,
            Self::Size { .. } => InsightsKind::Size,
            Self::Hotspots { .. } => InsightsKind::Hotspots,
            Self::Coupling { .. } => InsightsKind::Coupling,
            Self::Ci { .. } | Self::Prs | Self::Activity { .. } | Self::Owners { .. } => {
                InsightsKind::Other
            }
        }
    }
}

pub async fn run(command: InsightsCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        InsightsCommand::Messages => render(read(target, None).await?),
        InsightsCommand::Hotspots { since } => {
            run_history(InsightsCommand::Hotspots { since }, target).await
        }
        InsightsCommand::Coupling { path } => coupling(path, target).await,
        InsightsCommand::Owners { since } => {
            run_history(InsightsCommand::Owners { since }, target).await
        }
        InsightsCommand::Activity { from_day, through_day, group_by } => {
            activity(from_day, through_day, group_by, target).await
        }
        InsightsCommand::Ci { .. } | InsightsCommand::Prs => {
            Err(Error::Validation { reason: UNSUPPORTED_INSIGHTS_COMMAND.to_owned() }.into())
        }
        InsightsCommand::Size { refs } => {
            let result =
                match target.read(ReadOperation::HistorySize { scope: refs.into_scope() }).await {
                    Ok(result) => result,
                    Err(error) if unavailable_size_read(&error) => {
                        return unavailable(size_unavailable_reason(&error));
                    }
                    Err(error) => return Err(error),
                };
            let ReadResult::HistorySize(outcome) = result else {
                return Err(result_mismatch(SIZE_COMMAND));
            };
            output(&outcome)
        }
    }
}

pub fn unavailable_open(
    error: Failure,
    _global: &GlobalArgs,
    kind: InsightsKind,
) -> Result<Output, Failure> {
    if !(if matches!(kind, InsightsKind::Size) {
        unavailable_size_read(&error)
    } else {
        unavailable_read(&error)
    }) {
        return Err(error);
    }
    if matches!(kind, InsightsKind::Size) {
        return unavailable(size_unavailable_reason(&error));
    }
    render(unavailable_message_insights(&error))
}

pub fn settle_messages_size(
    outcome: Result<Output, Failure>,
    closed: Result<(), shared_errors::Error>,
    kind: InsightsKind,
) -> Result<Output, Failure> {
    match outcome {
        Ok(output) => match closed {
            Ok(()) => Ok(output),
            Err(error) => unavailable_close(error, kind),
        },
        Err(error) => Failure::settle(Err(error), closed),
    }
}

fn unavailable_close(error: shared_errors::Error, kind: InsightsKind) -> Result<Output, Failure> {
    let failure = Failure::Local(error);
    if !(if matches!(kind, InsightsKind::Size | InsightsKind::Coupling) {
        unavailable_size_read(&failure)
    } else {
        unavailable_read(&failure)
    }) {
        return Err(failure);
    }
    match kind {
        InsightsKind::Messages => render(unavailable_message_insights(&failure)),
        InsightsKind::Size => unavailable(size_unavailable_reason(&failure)),
        InsightsKind::Hotspots => hotspots_unavailable(failure.message()),
        InsightsKind::Coupling => unavailable_for_coupling(failure),
        InsightsKind::Other => Err(failure),
    }
}

fn size_unavailable_reason(error: &Failure) -> HistorySizeUnavailable {
    if remote_session_gone(error) {
        HistorySizeUnavailable::RemoteSession
    } else {
        HistorySizeUnavailable::Repository
    }
}

fn render(report: MessageInsights) -> Result<Output, Failure> {
    let text = match report.availability {
        MessageAvailability::Unavailable => UNAVAILABLE_TEXT.to_owned(),
        MessageAvailability::Indexing => INDEXING_TEXT.to_owned(),
        MessageAvailability::NoHistory => NO_HISTORY_TEXT.to_owned(),
        MessageAvailability::Available => format!(
            "Sampled {} commits; {}% conventional; subject limit {:?}; type {:?}; scope {:?}\n",
            report.sampled_commits,
            report.conventional_percent,
            report.subject_limit,
            report.suggested_type,
            report.suggested_scope,
        ),
    };
    Output::new(COMMAND, &report, text)
}

pub async fn read(target: &Target, message: Option<String>) -> Result<MessageInsights, Failure> {
    let deadline = Instant::now() + INDEX_WAIT;
    loop {
        let result =
            match target.read(ReadOperation::MessageInsights { message: message.clone() }).await {
                Ok(result) => result,
                Err(error) if unavailable_read(&error) => {
                    return Ok(unavailable_message_insights(&error));
                }
                Err(error) => return Err(error),
            };
        let ReadResult::MessageInsights(report) = result else {
            return Err(result_mismatch(COMMAND));
        };
        if report.history_complete
            || report.sampled_commits >= SAMPLE_LIMIT as usize
            || Instant::now() >= deadline
        {
            return Ok(report);
        }
        tokio::time::sleep(INDEX_POLL).await;
    }
}

pub fn unavailable_message_insights(error: &Failure) -> MessageInsights {
    let reason = match error.code() {
        "repository_not_found" | "repository_path_unavailable" => {
            MessageUnavailableReason::Repository
        }
        "worktree" | "worktree_not_a_working_tree" => MessageUnavailableReason::Worktree,
        code if code == Error::RemotePeerClosed.code()
            || code == Error::RemoteSessionUnavailable.code() =>
        {
            MessageUnavailableReason::RemoteSession
        }
        _ => MessageUnavailableReason::ReadFailure,
    };
    MessageInsights::unavailable(reason)
}

fn unavailable_read(error: &Failure) -> bool {
    repository_gone(error)
        || remote_session_gone(error)
        || matches!(error, Failure::Local(Error::Repo { .. } | Error::Git { .. }))
}

fn remote_session_gone(error: &Failure) -> bool {
    error.code() == Error::RemotePeerClosed.code()
        || error.code() == Error::RemoteSessionUnavailable.code()
}

fn repository_gone(error: &Failure) -> bool {
    matches!(
        error.code(),
        "repository_path_unavailable" | "repository_not_found" | "worktree_not_a_working_tree"
    )
}

fn coupling_loss(error: &Failure) -> Option<CouplingUnavailableReason> {
    if repository_gone(error) {
        Some(CouplingUnavailableReason::Repository)
    } else if remote_session_gone(error) {
        Some(CouplingUnavailableReason::RemoteSession)
    } else {
        None
    }
}

fn unavailable_size_read(error: &Failure) -> bool {
    repository_gone(error) || remote_session_gone(error)
}

pub fn unavailable(reason: HistorySizeUnavailable) -> Result<Output, Failure> {
    output(&HistorySizeOutcome::Unavailable { reason })
}

fn output(outcome: &HistorySizeOutcome) -> Result<Output, Failure> {
    let text = match outcome {
        HistorySizeOutcome::Unavailable { .. } => SIZE_UNAVAILABLE.to_owned(),
        HistorySizeOutcome::Ready(report) => {
            let mut text = format!("{SIZE_TITLE}\n");
            for blob in &report.blobs {
                text.push_str(&format!(
                    "{}\t{}\t{}\t{}\t{}\n",
                    blob.size_bytes,
                    sanitize(&blob.path),
                    blob.first_commit,
                    blob.last_commit,
                    if blob.at_head {
                        HEAD_STATE
                    } else if blob.retained_at_head {
                        RETAINED_STATE
                    } else {
                        HISTORICAL_STATE
                    },
                ));
            }
            text.push_str(&format!("{SIZE_ESTIMATE}{}\n", report.estimated_reclaimable_bytes));
            text
        }
    };
    Output::new(SIZE_COMMAND, outcome, text)
}

pub fn hotspots_unavailable(reason: String) -> Result<Output, Failure> {
    present(FileHotspots::Unavailable { reason })
}

pub fn unavailable_for(command: &InsightsCommand, error: Failure) -> Result<Output, Failure> {
    match command {
        InsightsCommand::Hotspots { .. } if unavailable_read(&error) => {
            hotspots_unavailable(error.message())
        }
        InsightsCommand::Owners { .. } => unavailable_for_owners(error),
        InsightsCommand::Coupling { .. } => unavailable_for_coupling(error),
        _ => Err(error),
    }
}

fn unavailable_for_hotspots(error: Failure) -> Result<Output, Failure> {
    match insight_failure(&error) {
        Some(InsightUnavailability::Repository) => {
            hotspots_unavailable(INSIGHT_REPOSITORY_REASON.to_owned())
        }
        Some(InsightUnavailability::RemoteSession) => {
            hotspots_unavailable(INSIGHT_REMOTE_SESSION_REASON.to_owned())
        }
        None => Err(error),
    }
}

fn unavailable_for_owners(error: Failure) -> Result<Output, Failure> {
    if insight_failure(&error) == Some(InsightUnavailability::Repository)
        || matches!(
            error.code(),
            REPOSITORY_NOT_IN_SESSION_CODE | PROVIDER_REPOSITORY_NOT_ADMITTED_CODE
        )
    {
        return present_owners(OwnershipGaps::RepositoryUnavailable { reason: error.message() });
    }
    Err(error)
}

pub(crate) fn insight_failure(error: &Failure) -> Option<InsightUnavailability> {
    match error {
        Failure::Local(error) => InsightUnavailability::from_error(error),
        Failure::LocalWithWarning { error, .. } | Failure::GitProcess { error, .. } => {
            InsightUnavailability::from_error(error)
        }
        Failure::Remote { code, .. } => InsightUnavailability::from_remote_code(code),
        Failure::Host { code, .. } => InsightUnavailability::from_remote_code(code),
        Failure::Settlement { primary, .. } => insight_failure(primary),
        Failure::PushUpstream { source } | Failure::PartialActions { source, .. } => {
            insight_failure(source)
        }
    }
}

pub fn present_owners(gaps: OwnershipGaps) -> Result<Output, Failure> {
    let text = match &gaps {
        OwnershipGaps::Available { files, directories, .. } => {
            if files.is_empty() {
                NO_OWNER_GAPS_TEXT.to_owned()
            } else {
                let mut text = String::new();
                for directory in directories {
                    text.push_str(&format!(
                        "{}\t{} uncovered hotspot files\n",
                        directory.path, directory.uncovered_hotspot_files
                    ));
                }
                for file in files {
                    text.push_str(&format!(
                        "{}\t+{}\t-{}\t{} commits\n",
                        file.path, file.insertions, file.deletions, file.commit_count
                    ));
                }
                text
            }
        }
        OwnershipGaps::Unavailable { reason } | OwnershipGaps::RepositoryUnavailable { reason } => {
            format!("{UNAVAILABLE_PREFIX}{reason}\n")
        }
        OwnershipGaps::IndexBuilding => INDEX_BUILDING_TEXT.to_owned(),
        OwnershipGaps::SnapshotReplaced => SNAPSHOT_REPLACED_TEXT.to_owned(),
    };
    Output::new(OWNERS_COMMAND, &gaps, text)
}

pub fn present(hotspots: FileHotspots) -> Result<Output, Failure> {
    let text = match &hotspots {
        FileHotspots::Available { files, .. } => files
            .iter()
            .map(|file| {
                format!(
                    "{}\t+{}\t-{}\t{} commits\t{}\n",
                    file.path, file.insertions, file.deletions, file.commit_count, file.last_touch
                )
            })
            .collect(),
        FileHotspots::Unavailable { reason } => format!("{UNAVAILABLE_PREFIX}{reason}\n"),
        FileHotspots::IndexBuilding => INDEX_BUILDING_TEXT.to_owned(),
        FileHotspots::SnapshotReplaced => SNAPSHOT_REPLACED_TEXT.to_owned(),
    };
    Output::new(HOTSPOTS_COMMAND, &hotspots, text)
}

pub fn settle(
    command: &InsightsCommand,
    outcome: Result<Output, Failure>,
    released: Result<(), Error>,
) -> Result<Output, Failure> {
    match Failure::settle(outcome, released) {
        Err(error) => unavailable_for(command, error),
        other => other,
    }
}

fn window_start(since: Option<i64>) -> Result<i64, Error> {
    match since {
        Some(since) => Ok(since),
        None => {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| Error::Validation { reason: SECONDS_OUT_OF_RANGE.to_owned() })?;
            let seconds = i64::try_from(now.as_secs())
                .map_err(|_| Error::Validation { reason: SECONDS_OUT_OF_RANGE.to_owned() })?;
            seconds
                .checked_sub(DEFAULT_WINDOW_SECONDS)
                .ok_or_else(|| Error::Validation { reason: SECONDS_OUT_OF_RANGE.to_owned() })
        }
    }
}

async fn ownership_provider_kind(target: &Target) -> Result<Option<ProviderKind>, Failure> {
    let result = target.read(ReadOperation::ResolveRepositoryProviderLink {}).await?;
    let ReadResult::ResolveRepositoryProviderLink(remotes) = result else {
        return Err(result_mismatch(OWNERS_COMMAND));
    };
    let sql = store::open_peer_sql_store(&data_dir::app_data_dir()?)?;
    gitvane_core::repository_provider_links::resolve_ownership_provider_kind(&sql, &remotes)
        .await
        .map_err(Failure::from)
}

pub async fn run_history(command: InsightsCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        InsightsCommand::Hotspots { since } => {
            let since = window_start(since)?;
            let result =
                match target.indexed_read(ReadOperation::CurrentFileHotspots { since }, None).await
                {
                    Ok(result) => result,
                    Err(error) => return unavailable_for_hotspots(error),
                };
            let ReadResult::FileHotspots(hotspots) = result else {
                return Err(result_mismatch(HOTSPOTS_COMMAND));
            };
            present(hotspots)
        }
        InsightsCommand::Owners { since } => {
            let since = window_start(since)?;
            let provider_kind = match ownership_provider_kind(target).await {
                Ok(kind) => kind,
                Err(error) => return unavailable_for_owners(error),
            };
            let result = match target
                .indexed_read(ReadOperation::CurrentOwnershipGaps { since, provider_kind }, None)
                .await
            {
                Ok(result) => result,
                Err(error) => return unavailable_for_owners(error),
            };
            let ReadResult::OwnershipGaps(gaps) = result else {
                return Err(result_mismatch(OWNERS_COMMAND));
            };
            present_owners(gaps)
        }
        InsightsCommand::Coupling { path } => coupling(path, target).await,
        _ => Err(Error::Validation { reason: UNSUPPORTED_INSIGHTS_COMMAND.to_owned() }.into()),
    }
}

async fn coupling(path: String, target: &Target) -> Result<Output, Failure> {
    let path = match target.path_argument(&path) {
        Ok(path) => path,
        Err(error) => return unavailable_for_coupling(error),
    };
    let result = target.read(ReadOperation::Coupling { paths: vec![path.clone()] }).await;
    present_coupling(result, &path)
}

pub fn present_coupling(
    result: Result<ReadResult, Failure>,
    path: &str,
) -> Result<Output, Failure> {
    let result = match result {
        Ok(result) => result,
        Err(error) => return unavailable_for_coupling(error),
    };
    let report = result.coupling_report(&[path.to_owned()])?;
    let text = match &report {
        CouplingReport::Unavailable { .. } => COUPLING_UNAVAILABLE.to_owned(),
        CouplingReport::Ready { unobserved_paths, .. }
            if unobserved_paths.iter().any(|unobserved| unobserved == path) =>
        {
            COUPLING_UNAVAILABLE.to_owned()
        }
        CouplingReport::Ready { relations, .. } => {
            let mut lines = vec![COUPLING_READY.to_owned()];
            for relation in relations {
                let score = workspace_runtime::repository_insights::relation_score(
                    relation.support,
                    relation.path_commits,
                )
                .ok_or_else(|| Error::Validation { reason: INVALID_COUPLING_COUNTS.to_owned() })?;
                lines.push(format!(
                    "{}: {:.0}% ({} shared / {} path commits)",
                    relation.companion,
                    score * PERCENT_SCALE,
                    relation.support,
                    relation.path_commits,
                ));
            }
            lines.join("\n")
        }
    };
    Output::new(COUPLING_COMMAND, &report, format!("{text}\n"))
}

fn unavailable_for_coupling(error: Failure) -> Result<Output, Failure> {
    match coupling_loss(&error) {
        Some(reason) => coupling_unavailable(reason),
        None => Err(error),
    }
}

fn coupling_unavailable(reason: CouplingUnavailableReason) -> Result<Output, Failure> {
    let report = CouplingReport::Unavailable { reason };
    Output::new(COUPLING_COMMAND, &report, format!("{COUPLING_UNAVAILABLE}\n"))
}
