use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use clap::Subcommand;
use gitvane_core::ai_help::repository_clone;
use gitvane_core::commit_suggestion::joined_message;
use gitvane_core::split_suggestion::{
    gather_split_conventions, prepare_split_suggestion, send_split_suggestion,
};
use shared_errors::{CommitSuggestionRefusal, Error};
use shared_types::endpoint::RepositoryEndpoint;
use shared_types::split_changes::{SplitCommit, SplitCommitRequest, SplitPlan};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::ReadOperation;

use super::ai;
use super::commit::configured_identity;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::Target;
use crate::views::sanitize;

const LIST: &str = "split.list";
const CREATE: &str = "split.create";
const SUGGEST: &str = "split.suggest";
pub(crate) const SUGGEST_HELP: &str = "Ask the AI help to group the changes into commits; prints a plan and commits nothing. Never offered to agents";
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

pub async fn run(command: Option<SplitCommand>, target: &Target) -> Result<Output, Failure> {
    let Some(command) = command else {
        return suggest(target).await;
    };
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

async fn suggest(target: &Target) -> Result<Output, Failure> {
    let Target::Local(local) = target else {
        let reason = CommitSuggestionRefusal::RemoteWorkspaceUnsupported;
        return Err(Error::CommitSuggestion { reason }.into());
    };
    let store = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
    let endpoint = RepositoryEndpoint::Local { path: local.path().to_path_buf() };
    let collected_from = repository_clone(endpoint).await?;
    let read =
        |_path: PathBuf, operation: ReadOperation| async move { target.read(operation).await };
    let identity = configured_identity(target, SUGGEST).await?;
    let conventions = gather_split_conventions(
        local.path().to_path_buf(),
        Some(identity.email),
        store::get_repository_tracker_bindings(&store, local.path())?,
        read,
    )
    .await?;
    let path = local.path().to_path_buf();
    let mut prepared =
        prepare_split_suggestion(Arc::clone(&store), collected_from, path, conventions).await?;
    prepared.request = ai::approve_request(prepared.request).await?;
    let fingerprint = prepared.listing.fingerprint.clone();
    let (_sender, cancel) = tokio::sync::watch::channel(false);
    let (suggestion, response) = send_split_suggestion(store, prepared, cancel).await?;
    ai::report_response(&response);
    let plan = SplitPlan {
        fingerprint,
        commits: suggestion
            .commits
            .into_iter()
            .map(|commit| SplitCommit {
                message: commit.message.map_or_else(String::new, |message| {
                    joined_message(&message.title, message.body.as_deref())
                }),
                blocks: commit.blocks,
            })
            .collect(),
    };
    let json = serde_json::to_string_pretty(&plan)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    let text = format!(
        "{json}\nBlocks left uncommitted: {:?}\nCheck the messages, write any that is empty, then run gv split create --plan FILE.\n",
        suggestion.rest
    );
    Output::new(SUGGEST, &plan, text)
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
