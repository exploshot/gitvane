use clap::{Subcommand, ValueEnum};
use shared_errors::Error;
use shared_types::repository_insights::{ActivityGrouping, ActivityQuery, RepositoryActivity};
use std::future::Future;
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};
use workspace_runtime::reads::{ReadOperation, ReadResult};

use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;

const COMMAND: &str = "insights.activity";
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

pub async fn run(command: InsightsCommand, target: &Target) -> Result<Output, Failure> {
    let InsightsCommand::Activity { from_day, through_day, group_by } = command;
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
