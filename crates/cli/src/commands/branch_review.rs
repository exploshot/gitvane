use crate::reply::{Failure, Output};
use crate::target::Target;
use clap::Subcommand;
use team_docs::ReviewVerdict;
use workspace_runtime::branch_review::{BranchReview, BranchReviewSnapshot};

const SHOW_COMMAND: &str = "branch-review.show";
const THREAD_OPEN_COMMAND: &str = "branch-review.thread-open";
const REPLY_COMMAND: &str = "branch-review.reply";
const RESOLVE_COMMAND: &str = "branch-review.resolve";
const VERDICT_COMMAND: &str = "branch-review.verdict";
const VERDICT_RECORDED: &str = "Recorded verdict";
const THREAD_RESOLVED: &str = "Resolved thread";
const THREAD_REOPENED: &str = "Reopened thread";
const RESOLVED_STATE: &str = "resolved";
const OPEN_STATE: &str = "open";
const REANCHORED_SUFFIX: &str = "thread(s) re-anchored to this head";
const OUTDATED_SUFFIX: &str = "thread(s) outdated";
const STALE_SUFFIX: &str = "thread(s) on unavailable heads hidden";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum BranchReviewCommand {
    #[command(about = "Show threads and verdicts of a branch review")]
    Show {
        #[arg(help = "Branch under review", value_parser = crate::parse_text)]
        branch: String,
    },
    #[command(about = "Open a review thread on a file line")]
    ThreadOpen {
        #[arg(help = "Branch under review", value_parser = crate::parse_text)]
        branch: String,
        #[arg(help = "File path", value_parser = crate::parse_text)]
        path: String,
        #[arg(help = "Line number")]
        line: u64,
        #[arg(help = "Comment text", value_parser = crate::parse_text)]
        body: String,
    },
    #[command(about = "Reply to a review thread")]
    Reply {
        #[arg(help = "Branch under review", value_parser = crate::parse_text)]
        branch: String,
        #[arg(help = "Thread identifier", value_parser = crate::parse_text)]
        thread: String,
        #[arg(help = "Comment text", value_parser = crate::parse_text)]
        body: String,
    },
    #[command(about = "Resolve or reopen a review thread")]
    Resolve {
        #[arg(help = "Branch under review", value_parser = crate::parse_text)]
        branch: String,
        #[arg(help = "Thread identifier", value_parser = crate::parse_text)]
        thread: String,
        #[arg(long, help = "Reopen the thread instead of resolving it")]
        reopen: bool,
    },
    #[command(about = "Record your verdict on the current branch head")]
    Verdict {
        #[arg(help = "Branch under review", value_parser = crate::parse_text)]
        branch: String,
        #[arg(help = "approve, comment or request_changes", value_parser = parse_verdict)]
        verdict: ReviewVerdict,
    },
}

fn parse_verdict(text: &str) -> Result<ReviewVerdict, String> {
    ReviewVerdict::parse(text).map_err(|error| error.to_string())
}

fn review(target: &Target, branch: &str) -> Result<BranchReview, Failure> {
    let local = target.local()?;
    let store = std::sync::Arc::new(store::open_peer_sql_store(&crate::data_dir::app_data_dir()?)?);
    let vault = std::sync::Arc::new(providers::device_key_vault::KeychainKeyVault::new(
        workspace_runtime::team_identity::LOCAL_DEVICE_ACCOUNT,
    ));
    Ok(BranchReview::open(store, vault, &local.admission()?, branch)?)
}

pub async fn run(command: BranchReviewCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        BranchReviewCommand::Show { branch } => {
            let snapshot = review(target, &branch)?.snapshot().await?;
            let text = snapshot_text(&snapshot);
            Output::new(SHOW_COMMAND, &snapshot, text)
        }
        BranchReviewCommand::ThreadOpen { branch, path, line, body } => {
            let thread = review(target, &branch)?.open_thread(&path, line, &body).await?;
            Output::new(THREAD_OPEN_COMMAND, &thread, format!("{thread}\n"))
        }
        BranchReviewCommand::Reply { branch, thread, body } => {
            let comment = review(target, &branch)?.reply(&thread, &body).await?;
            Output::new(REPLY_COMMAND, &comment, format!("{comment}\n"))
        }
        BranchReviewCommand::Resolve { branch, thread, reopen } => {
            review(target, &branch)?.set_resolved(&thread, !reopen).await?;
            let label = if reopen { THREAD_REOPENED } else { THREAD_RESOLVED };
            Output::new(RESOLVE_COMMAND, &thread, format!("{label} {thread}\n"))
        }
        BranchReviewCommand::Verdict { branch, verdict } => {
            review(target, &branch)?.set_verdict(verdict).await?;
            let label = verdict.as_str();
            Output::new(VERDICT_COMMAND, &label, format!("{VERDICT_RECORDED} {label}\n"))
        }
    }
}

fn snapshot_text(snapshot: &BranchReviewSnapshot) -> String {
    let mut text = format!("{} {}\n", snapshot.branch, snapshot.head);
    for verdict in &snapshot.verdicts {
        text.push_str(&format!("{} {}\n", verdict.reviewer, verdict.verdict.as_str()));
    }
    for thread in &snapshot.threads {
        let state = if thread.resolved { RESOLVED_STATE } else { OPEN_STATE };
        text.push_str(&format!("{} {} {state}\n", thread.id, thread.anchor));
        for comment in &thread.comments {
            text.push_str(&format!("  {}: {}\n", comment.author, comment.body));
        }
    }
    if snapshot.reanchored_threads > 0 {
        text.push_str(&format!("{} {REANCHORED_SUFFIX}\n", snapshot.reanchored_threads));
    }
    if snapshot.outdated_threads > 0 {
        text.push_str(&format!("{} {OUTDATED_SUFFIX}\n", snapshot.outdated_threads));
    }
    if snapshot.stale_threads > 0 {
        text.push_str(&format!("{} {STALE_SUFFIX}\n", snapshot.stale_threads));
    }
    text
}
