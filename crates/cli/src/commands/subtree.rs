use crate::commands::transport::TokenArgs;
use crate::lfs_checkout::{LfsPushArgs, with_push_permission};
use crate::reply::{Failure, Output, expect_read, expect_variant};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use shared_errors::{Error, SubtreeMutationRefusal};
use shared_types::{SubtreeAddRequest, SubtreePullRequest, SubtreePushRequest};
use workspace_runtime::reads::ReadOperation;
use workspace_runtime::transport::{TransportOperation, TransportResult};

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
        #[command(flatten)]
        token: TokenArgs,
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
        #[command(flatten)]
        token: TokenArgs,
    },
    #[command(about = "Push a subtree to a remote branch")]
    Push {
        #[arg(long, help = "Existing subtree directory", value_parser = crate::parse_text)]
        prefix: String,
        #[arg(help = "Remote URL or local repository path", value_parser = crate::parse_text)]
        remote_url: String,
        #[arg(long = "branch", help = "Remote branch to update", value_parser = crate::parse_text)]
        git_ref: String,
        #[command(flatten)]
        lfs: LfsPushArgs,
        #[command(flatten)]
        token: TokenArgs,
    },
}

pub async fn run(command: SubtreeCommand, target: &Target, mcp: bool) -> Result<Output, Failure> {
    match command {
        SubtreeCommand::List => {
            let result = target.read(ReadOperation::Subtrees {}).await?;
            expect_read!(&result, Subtrees(listing), LIST_COMMAND);
            Output::new(LIST_COMMAND, &result, views::subtrees(listing))
        }
        SubtreeCommand::Add { prefix, remote_url, git_ref, squash, token } => {
            let prefix = target.subproject_path_argument(&prefix)?;
            require_mcp_remote_source(target, mcp, ADD_COMMAND, &prefix, &remote_url)?;
            let requested_remote = remote_url.clone();
            let request = SubtreeAddRequest {
                prefix,
                remote_url,
                git_ref,
                squash,
                address_confirmed: !mcp,
                configured_remote: None,
            };
            let operation = TransportOperation::AddSubtree { request };
            let response = target.transport(operation, &token).await?;
            let result = &response.result;
            expect_variant!(result, TransportResult::AddSubtree(entry), ADD_COMMAND);
            Ok(Output::new(
                ADD_COMMAND,
                result,
                views::subtree_entry(ADD_COMPLETE, entry, &requested_remote),
            )?
            .with_warning(response.warning))
        }
        SubtreeCommand::Pull { prefix, remote_url, git_ref, squash, token } => {
            let prefix = target.subproject_path_argument(&prefix)?;
            require_mcp_remote_source(target, mcp, PULL_COMMAND, &prefix, &remote_url)?;
            let requested_remote = remote_url.clone();
            let request = SubtreePullRequest {
                prefix,
                remote_url,
                git_ref,
                squash,
                address_confirmed: !mcp,
                configured_remote: None,
            };
            let operation = TransportOperation::PullSubtree { request };
            let response = target.transport(operation, &token).await?;
            let result = &response.result;
            expect_variant!(result, TransportResult::PullSubtree(entry), PULL_COMMAND);
            Ok(Output::new(
                PULL_COMMAND,
                result,
                views::subtree_entry(PULL_COMPLETE, entry, &requested_remote),
            )?
            .with_warning(response.warning))
        }
        SubtreeCommand::Push { prefix, remote_url, git_ref, lfs, token } => {
            let prefix = target.subproject_path_argument(&prefix)?;
            require_mcp_remote_source(target, mcp, PUSH_COMMAND, &prefix, &remote_url)?;
            let view_prefix = prefix.clone();
            let view_remote = remote_url.clone();
            let request = SubtreePushRequest {
                prefix,
                remote_url,
                git_ref,
                configured_remote: None,
                lfs_allowed: lfs.allowances(),
            };
            let operation = TransportOperation::PushSubtree { request };
            let response =
                target.transport(operation, &token).await.map_err(with_push_permission)?;
            let result = &response.result;
            expect_variant!(result, TransportResult::PushSubtree(outcome), PUSH_COMMAND);
            Ok(Output::new(
                PUSH_COMMAND,
                result,
                views::subtree_pushed(PUSH_COMPLETE, &view_prefix, &view_remote, outcome),
            )?
            .with_warning(response.warning))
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
    let source = git_engine::subtree_source(
        path,
        remote_url,
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )?;
    match git_engine::remote_credential_identity(&source.url)? {
        Some(_) => Ok(()),
        None => Err(Error::SubtreeMutationRefused {
            operation,
            prefix: prefix.to_owned(),
            reason: SubtreeMutationRefusal::UrlRejected,
        }
        .into()),
    }
}
