use std::io;
use std::path::Path;

use clap::Subcommand;
use shared_errors::Error;
use shared_types::split_changes::{SplitCommitRequest, SplitPlan};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::ReadOperation;

use crate::reply::{Failure, Output};
use crate::target::Target;
use crate::views::sanitize;

const LIST: &str = "split.list";
const CREATE: &str = "split.create";
const PLAN_BYTES: usize = shared_types::remote_protocol::MAX_REQUEST_BYTES;
const NO_IDENTITY: &str = "no commit identity is configured for this repository";
const PLAN_UNREADABLE: &str = "cannot read the split plan";
const HEADER: &str = "BLOCK  KIND        OLD    NEW  +LINES  -LINES  PATH\n";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum SplitCommand {
    #[command(about = "List numbered blocks and their fingerprint without changing files")]
    List,
    #[command(about = "Create commits from a fingerprint and ordered block assignments")]
    Create {
        #[arg(long, value_name = "FILE|-", value_parser = crate::parse_text, help = "JSON plan with fingerprint and commits [{message, blocks}]; - reads stdin")]
        plan: String,
        #[arg(long, help = "Skip the pre-commit and commit-msg hooks")]
        no_verify: bool,
    },
}

pub async fn run(command: SplitCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        SplitCommand::List => {
            let listing =
                target.read(ReadOperation::ListSplitBlocks {}).await?.into_list_split_blocks()?;
            let mut text = format!("Fingerprint: {}\n{HEADER}", listing.fingerprint);
            for block in &listing.blocks {
                let path = match &block.old_path {
                    Some(old) => format!("{} -> {}", sanitize(old), sanitize(&block.path)),
                    None => sanitize(&block.path),
                };
                let kind = format!("{:?}", block.kind);
                text.push_str(&format!(
                    "{:>5}  {kind:<10}  {:>4}  {:>5}  {:>6}  {:>6}  {path}\n",
                    block.number,
                    block.old_start,
                    block.new_start,
                    block.additions,
                    block.deletions,
                ));
            }
            Output::new(LIST, &listing, text)
        }
        SplitCommand::Create { plan, no_verify } => create(&plan, no_verify, target).await,
    }
}

async fn create(source: &str, no_verify: bool, target: &Target) -> Result<Output, Failure> {
    let payload = if source == "-" {
        super::git::read_bounded(io::stdin().lock(), PLAN_BYTES)?
    } else {
        super::git::read_text_file(Path::new(source), PLAN_BYTES, PLAN_UNREADABLE)?
    };
    let plan: SplitPlan = super::json_payload::parse(&payload, CREATE, None)?;
    let identity = target
        .read(ReadOperation::CommitIdentity {})
        .await?
        .into_get_commit_identity()?
        .ok_or_else(|| Error::Validation { reason: NO_IDENTITY.to_owned() })?;
    let author = git_engine::current_author_signature(
        super::commit::identity_override(super::commit::AUTHOR_NAME_ENV, identity.name)?,
        super::commit::identity_override(super::commit::AUTHOR_EMAIL_ENV, identity.email)?,
    )?;
    let outcome = target
        .mutate(MutationOperation::CreateSplitCommits {
            request: SplitCommitRequest { plan, author, no_verify },
        })
        .await?
        .into_create_split_commits()?;
    let mut text = String::new();
    for commit in &outcome.commits {
        text.push_str(&format!("{}\n", commit.commit_oid));
    }
    text.push_str(&format!(
        "{} commits created; {} blocks remain uncommitted.\n",
        outcome.commits.len(),
        outcome.rest.len()
    ));
    if outcome.hook_changed_files {
        text.push_str("A hook changed working files. Its edits remain in the working tree.\n");
        for path in &outcome.hook_changed_paths {
            text.push_str(&format!("  {}\n", sanitize(path)));
        }
    }
    text.push_str(&format!("Recovery: {}\n", sanitize(&outcome.recovery_entry_id)));
    let class = match &outcome.stopped {
        Some(stopped) => {
            text.push_str(&format!(
                "Stopped at commit {}: {}\n",
                stopped.commit_number,
                sanitize(&stopped.detail)
            ));
            Some(stopped.failure.class()?)
        }
        None => None,
    };
    let output = Output::new(CREATE, &outcome, text)?;
    Ok(match class {
        Some(class) => output.with_exit_class(class),
        None => output,
    })
}
