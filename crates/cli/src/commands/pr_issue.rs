use clap::Subcommand;
use gitvane_core::pull_request_issue_links::{
    link_pull_request_issue_impl, list_pull_request_issues_impl, local_pull_request_scope,
    unlink_pull_request_issue_impl,
};

use crate::reply::{Failure, Output};
use crate::views;

const LINK_COMMAND: &str = "pr.issue.link";
const UNLINK_COMMAND: &str = "pr.issue.unlink";
const LIST_COMMAND: &str = "pr.issue.list";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum PrIssueCommand {
    #[command(about = "Link an issue key to a pull request locally")]
    Link {
        #[arg(value_parser = crate::parse_text, help = "Local pull request ID")]
        id: String,
        #[arg(value_parser = crate::parse_text, help = "Issue key such as NGG-12")]
        issue_key: String,
    },
    #[command(about = "Remove a local issue link from a pull request")]
    Unlink {
        #[arg(value_parser = crate::parse_text, help = "Local pull request ID")]
        id: String,
        #[arg(value_parser = crate::parse_text, help = "Issue key such as NGG-12")]
        issue_key: String,
    },
    #[command(about = "List issue keys linked locally to a pull request")]
    List {
        #[arg(value_parser = crate::parse_text, help = "Local pull request ID")]
        id: String,
    },
}

fn keys_text(keys: &[String]) -> String {
    keys.iter().map(|key| format!("{}\n", views::sanitize(key))).collect()
}

pub async fn run(command: PrIssueCommand, sql: &store::SqlStore) -> Result<Output, Failure> {
    let (name, keys) = match command {
        PrIssueCommand::Link { id, issue_key } => {
            let scope = local_pull_request_scope(sql, &id).await?;
            (LINK_COMMAND, link_pull_request_issue_impl(sql, scope, &issue_key).await?)
        }
        PrIssueCommand::Unlink { id, issue_key } => {
            let scope = local_pull_request_scope(sql, &id).await?;
            (UNLINK_COMMAND, unlink_pull_request_issue_impl(sql, scope, &issue_key).await?)
        }
        PrIssueCommand::List { id } => {
            let scope = local_pull_request_scope(sql, &id).await?;
            (LIST_COMMAND, list_pull_request_issues_impl(sql, scope).await?)
        }
    };
    Output::new(name, &keys, keys_text(&keys))
}
