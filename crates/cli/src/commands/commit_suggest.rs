use std::path::PathBuf;
use std::sync::Arc;

use gitvane_core::ai_help::repository_clone;
use gitvane_core::commit_suggestion::{
    CommitSuggestionMaterialRequest, commit_suggestion_basis, gather_commit_suggestion_material,
    parse_previous_suggestion, prepare_commit_suggestion, send_commit_suggestion,
};
use shared_errors::{CommitSuggestionRefusal, Error};
use shared_types::commit_suggestion::{CommitSuggestionHint, CommitSuggestionHintKind};
use shared_types::endpoint::RepositoryEndpoint;
use workspace_runtime::reads::ReadOperation;

use super::ai;
use super::commit::{CommitArgs, configured_identity, confirm_rewrite, create};
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::Target;

const COMMAND: &str = "commit.suggest";
const CONFIRM_PROMPT: &str = "Commit with this message? [y/N] ";
const CONFIRM_REQUIRED: &str = "nothing was committed: a person must confirm the suggested message in a terminal; --yes confirms only rewriting a commit that is already on a remote";
const CONFIRM_DECLINED: &str = "the suggested commit message was not confirmed";

fn refused(reason: CommitSuggestionRefusal) -> Failure {
    Error::CommitSuggestion { reason }.into()
}

pub async fn run(target: &Target, args: CommitArgs) -> Result<Output, Failure> {
    let Target::Local(local) = target else {
        return Err(refused(CommitSuggestionRefusal::RemoteWorkspaceUnsupported));
    };
    let read =
        |_path: PathBuf, operation: ReadOperation| async move { target.read(operation).await };
    let identity = configured_identity(target, COMMAND).await?;
    let hint = CommitSuggestionHint {
        kind: match args.suggest_again {
            Some(again) => again.into(),
            None => CommitSuggestionHintKind::New,
        },
        typed_text: args.suggest_hint.clone(),
        previous: args.suggest_previous.as_deref().map(parse_previous_suggestion).transpose()?,
    };
    let store = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
    let request = CommitSuggestionMaterialRequest {
        amend: args.amend,
        identity_email: Some(identity.email.clone()),
        bindings: store::get_repository_tracker_bindings(&store, local.path())?,
        hint,
    };
    let endpoint = RepositoryEndpoint::Local { path: local.path().to_path_buf() };
    let collected_from = repository_clone(endpoint).await?;
    let material =
        gather_commit_suggestion_material(local.path().to_path_buf(), request, read).await?;
    confirm_rewrite(target, COMMAND, &args).await?;
    let basis = material.basis.clone();
    let prepared = prepare_commit_suggestion(Arc::clone(&store), collected_from, material).await?;
    let prepared = ai::approve_request(prepared).await?;

    let (_sender, cancel) = tokio::sync::watch::channel(false);
    let (message, response) = send_commit_suggestion(store, prepared, cancel).await?;
    ai::report_response(&response);
    let full_message = match &message.body {
        Some(body) => format!("{}\n\n{body}\n", message.title),
        None => format!("{}\n", message.title),
    };
    eprintln!("\n{}", crate::output::terminal_safe(&full_message));
    ai::confirm(CONFIRM_PROMPT, CONFIRM_REQUIRED, CONFIRM_DECLINED).await?;
    if commit_suggestion_basis(local.path().to_path_buf(), args.amend, read).await? != basis {
        return Err(refused(CommitSuggestionRefusal::StagedChangeMoved));
    }
    create(target, COMMAND, args, identity, full_message).await
}
