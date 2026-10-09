use clap::{Subcommand, ValueEnum};
use shared_errors::Error;
use shared_types::repository_insights::{ActivityGrouping, ActivityQuery, RepositoryActivity};
use shared_types::{PrInsightsUnavailableReason, RepositoryPrInsightsState};
use std::future::Future;
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};
use workspace_runtime::reads::{ReadOperation, ReadResult};

use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::{GlobalArgs, data_dir};

const COMMAND: &str = "insights.activity";
const PRS_COMMAND: &str = "insights.prs";
const PRS_ABOUT: &str = "Summarize synced pull request flow for this repository";
const AVAILABLE_TEXT: &str = "Repository pull request insights are available.\n";
const UNAVAILABLE_TEXT: &str = "Repository pull request insights are unavailable.\n";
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

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum InsightsCommand {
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
    let indexed = target
        .indexed_read(
            ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false },
            None,
        )
        .await?;
    let ReadResult::CommitIndexStatus(mut status) = indexed else {
        return Err(result_mismatch(COMMAND));
    };
    while !status.is_complete {
        let progress = target
            .read(ReadOperation::CommitIndexProgress { snapshot: status.snapshot.clone() })
            .await?;
        let ReadResult::CommitIndexProgress(next) = progress else {
            return Err(result_mismatch(COMMAND));
        };
        status = next;
        if !status.is_complete {
            tokio::time::sleep(ACTIVITY_PROGRESS_POLL).await;
        }
    }
    let activity = wait_for_activity(|| {
        let snapshot = status.snapshot.clone();
        let query = query.clone();
        async move {
            let read = target.read(ReadOperation::RepositoryActivity { snapshot, query }).await?;
            let ReadResult::RepositoryActivity(activity) = read else {
                return Err(result_mismatch(COMMAND));
            };
            Ok(activity)
        }
    })
    .await?;
    let text = match &activity {
        RepositoryActivity::Ready { calendar, indexed_count, .. } => {
            format!("{indexed_count} commits indexed across {} active days\n", calendar.len())
        }
        RepositoryActivity::Building => return Err(result_mismatch(COMMAND)),
        RepositoryActivity::Unavailable { .. } => UNAVAILABLE.to_owned(),
    };
    Output::new(COMMAND, &activity, text)
}
async fn local_prs(global: &GlobalArgs) -> RepositoryPrInsightsState {
    let path = match &global.repo {
        Some(path) => path.clone(),
        None => match std::env::current_dir() {
            Ok(path) => path,
            Err(_) => {
                return RepositoryPrInsightsState::Unavailable {
                    reason: PrInsightsUnavailableReason::Repository,
                };
            }
        },
    };
    let Some(raw) = path.to_str() else {
        return RepositoryPrInsightsState::Unavailable {
            reason: PrInsightsUnavailableReason::Repository,
        };
    };
    if git_engine::repository_identity(raw).is_err() {
        return RepositoryPrInsightsState::Unavailable {
            reason: PrInsightsUnavailableReason::Repository,
        };
    }
    let (sql, cache) = match data_dir::app_data_dir().and_then(|directory| {
        let sql = store::open_peer_sql_store(&directory)?;
        let instance = store::CacheInstance::cli()?;
        let (cache, _) = store::open_cache_store(&directory, &instance)?;
        Ok((sql, cache))
    }) {
        Ok(stores) => stores,
        Err(_) => {
            return RepositoryPrInsightsState::Unavailable {
                reason: PrInsightsUnavailableReason::Store,
            };
        }
    };
    workspace_runtime::pr_flow_insights::load(&path, &sql, &cache).await
}

pub async fn prs(global: &GlobalArgs) -> Result<Output, Failure> {
    let state = if global.remote.is_some() {
        RepositoryPrInsightsState::Unavailable {
            reason: PrInsightsUnavailableReason::RemoteSession,
        }
    } else {
        local_prs(global).await
    };
    let text = match &state {
        RepositoryPrInsightsState::Available { .. } => AVAILABLE_TEXT,
        RepositoryPrInsightsState::Unavailable { .. } => UNAVAILABLE_TEXT,
    };
    Output::new(PRS_COMMAND, &state, text.to_owned())
}
