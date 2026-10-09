use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use clap::Subcommand;
use shared_types::MessageInsights;
use std::time::{Duration, Instant};
use workspace_runtime::message_insights::SAMPLE_LIMIT;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const COMMAND: &str = "insights.messages";
const INDEX_WAIT: Duration = Duration::from_secs(3);
const INDEX_POLL: Duration = Duration::from_millis(50);

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum InsightsCommand {
    #[command(about = "Show repository commit-message conventions and staged-path suggestions")]
    Messages,
}

pub async fn run(command: InsightsCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        InsightsCommand::Messages => {
            let report = read(target, None).await?;
            let text = format!(
                "Sampled {} commits; {}% conventional; subject limit {:?}; type {:?}; scope {:?}\n",
                report.sampled_commits,
                report.conventional_percent,
                report.subject_limit,
                report.suggested_type,
                report.suggested_scope,
            );
            Output::new(COMMAND, &report, text)
        }
    }
}

pub async fn read(target: &Target, message: Option<String>) -> Result<MessageInsights, Failure> {
    let deadline = Instant::now() + INDEX_WAIT;
    loop {
        let result =
            target.read(ReadOperation::MessageInsights { message: message.clone() }).await?;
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
