use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use shared_errors::{Error, SubtreeMutationRefusal};
use shared_types::{SubtreeAddRequest, SubtreePullRequest, SubtreePushRequest};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const LIST_COMMAND: &str = "subtree.list";
const ADD_COMMAND: &str = "subtree.add";
const PULL_COMMAND: &str = "subtree.pull";
const PUSH_COMMAND: &str = "subtree.push";
const ADD_COMPLETE: &str = "Added subtree";
const PULL_COMPLETE: &str = "Pulled subtree";
const PUSH_COMPLETE: &str = "Pushed subtree";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum SubtreeCommand {
    #[command(about = "List subtrees")]
    List,
    #[command(about = "Add a subtree from a remote")]
    Add {
        #[arg(help = "Directory for the subtree", value_parser = crate::parse_text)]
        prefix: String,
        #[arg(help = "Remote URL or local repository path", value_parser = crate::parse_text)]
        remote_url: String,
        #[arg(help = "Remote Git ref", value_parser = crate::parse_text)]
        git_ref: String,
        #[arg(long, help = "Create a squash commit")]
        squash: bool,
    },
    #[command(about = "Pull a subtree from a remote")]
    Pull {
        #[arg(help = "Existing subtree directory", value_parser = crate::parse_text)]
        prefix: String,
        #[arg(help = "Remote URL or local repository path", value_parser = crate::parse_text)]
        remote_url: String,
        #[arg(help = "Remote Git ref", value_parser = crate::parse_text)]
        git_ref: String,
        #[arg(long, help = "Create a squash commit")]
        squash: bool,
    },
    #[command(about = "Push a subtree to a remote branch")]
    Push {
        #[arg(long, help = "Existing subtree directory", value_parser = crate::parse_text)]
        prefix: String,
        #[arg(
            long = "remote",
            help = "Remote URL or local repository path",
            value_parser = crate::parse_text
        )]
        remote_url: String,
        #[arg(long = "branch", help = "Remote branch to update", value_parser = crate::parse_text)]
        git_ref: String,
    },
}

pub async fn run(command: SubtreeCommand, target: &Target, mcp: bool) -> Result<Output, Failure> {
    match command {
        SubtreeCommand::List => {
            let result = target.read(ReadOperation::Subtrees {}).await?;
            let ReadResult::Subtrees(listing) = &result else {
                return Err(result_mismatch(LIST_COMMAND));
            };
            Output::new(LIST_COMMAND, &result, views::subtrees(listing))
        }
        SubtreeCommand::Add { prefix, remote_url, git_ref, squash } => {
            let prefix = target.subproject_path_argument(&prefix)?;
            require_mcp_remote_source(target, mcp, ADD_COMMAND, &prefix, &remote_url)?;
            let requested_remote = remote_url.clone();
            let request =
                SubtreeAddRequest { prefix, remote_url, git_ref, squash, configured_remote: None };
            let result = target.mutate(MutationOperation::AddSubtree { request }).await?;
            let MutationResult::AddSubtree(entry) = &result else {
                return Err(result_mismatch(ADD_COMMAND));
            };
            Output::new(
                ADD_COMMAND,
                &result,
                views::subtree_entry(ADD_COMPLETE, entry, &requested_remote),
            )
        }
        SubtreeCommand::Pull { prefix, remote_url, git_ref, squash } => {
            let prefix = target.subproject_path_argument(&prefix)?;
            require_mcp_remote_source(target, mcp, PULL_COMMAND, &prefix, &remote_url)?;
            let requested_remote = remote_url.clone();
            let request =
                SubtreePullRequest { prefix, remote_url, git_ref, squash, configured_remote: None };
            let result = target.mutate(MutationOperation::PullSubtree { request }).await?;
            let MutationResult::PullSubtree(entry) = &result else {
                return Err(result_mismatch(PULL_COMMAND));
            };
            Output::new(
                PULL_COMMAND,
                &result,
                views::subtree_entry(PULL_COMPLETE, entry, &requested_remote),
            )
        }
        SubtreeCommand::Push { prefix, remote_url, git_ref } => {
            let prefix = target.subproject_path_argument(&prefix)?;
            require_mcp_remote_source(target, mcp, PUSH_COMMAND, &prefix, &remote_url)?;
            let view_prefix = prefix.clone();
            let view_remote = remote_url.clone();
            let request =
                SubtreePushRequest { prefix, remote_url, git_ref, configured_remote: None };
            let result = target.mutate(MutationOperation::PushSubtree { request }).await?;
            let MutationResult::PushSubtree(outcome) = &result else {
                return Err(result_mismatch(PUSH_COMMAND));
            };
            Output::new(
                PUSH_COMMAND,
                &result,
                views::subtree_pushed(PUSH_COMPLETE, &view_prefix, &view_remote, outcome),
            )
        }
    }
}

fn require_mcp_remote_source(
    target: &Target,
    mcp: bool,
    operation: &'static str,
    prefix: &str,
    remote_url: &str,
) -> Result<(), Failure> {
    if !mcp {
        return Ok(());
    }
    let Target::Local(local) = target else {
        return Ok(());
    };
    let path = local
        .path()
        .to_str()
        .ok_or_else(|| Error::RepositoryPathUnavailable { path: local.path().to_path_buf() })?;
    let source = git_engine::subtree_source(path, remote_url)?;
    if git_engine::remote_credential_identity(&source.url)?.is_none() {
        return Err(Error::SubtreeMutationRefused {
            operation,
            prefix: prefix.to_owned(),
            reason: SubtreeMutationRefusal::UrlRejected,
        }
        .into());
    }
    Ok(())
}
