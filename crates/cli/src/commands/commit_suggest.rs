use std::path::PathBuf;
use std::sync::Arc;

use gitvane_core::ai_help::repository_clone;
use gitvane_core::commit_suggestion::{
    CommitSuggestionMaterialRequest, commit_suggestion_basis, gather_commit_suggestion_material,
    parse_previous_suggestion, prepare_commit_suggestion, send_commit_suggestion,
};
use shared_errors::{AiHelpRefusal, CommitSuggestionRefusal, Error};
use shared_types::ai_help::AiHelpConsentState;
use shared_types::commit_suggestion::{CommitSuggestionHint, CommitSuggestionHintKind};
use shared_types::endpoint::RepositoryEndpoint;
use workspace_runtime::reads::ReadOperation;

use super::ai;
use super::commit::{CommitArgs, configured_identity, confirm_rewrite, create};
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::Target;
use crate::views;

const COMMAND: &str = "commit.suggest";
const CONFIRM_PROMPT: &str = "Commit with this message? [y/N] ";
const CONFIRM_REQUIRED: &str = "nothing was committed: a person must confirm the suggested message in a terminal; --yes confirms only rewriting a commit that is already on a remote";
const CONFIRM_DECLINED: &str = "the suggested commit message was not confirmed";
const NO_MODEL_NAME: &str = "unknown model";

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
    let details = prepared.details();
    match details.consent {
        AiHelpConsentState::Granted | AiHelpConsentState::NotRequired => {}
        AiHelpConsentState::Declined => {
            return Err(Error::AiHelp { reason: AiHelpRefusal::ConsentDeclined }.into());
        }
        AiHelpConsentState::NeedsConsent => {
            return Err(Error::AiHelp { reason: AiHelpRefusal::ConsentRequired }.into());
        }
    }
    eprint!("{}", ai::request_text(details));
    let prepared = if details.size_must_be_shown {
        ai::confirm(ai::SIZE_CONFIRM_PROMPT, ai::SIZE_CONFIRM_REQUIRED, ai::SIZE_CONFIRM_DECLINED)
            .await?;
        prepared.size_shown()
    } else {
        prepared
    };

    let (_sender, cancel) = tokio::sync::watch::channel(false);
    let (message, response) = send_commit_suggestion(store, prepared, cancel).await?;
    let model = match response.model.as_deref() {
        Some(model) => model,
        None => NO_MODEL_NAME,
    };
    let seconds = response.elapsed_ms as f64 / 1000.0;
    eprintln!("answered by: {}, time: {seconds:.1}s", views::sanitize(model));
    if response.cut_off {
        eprintln!("the answer was cut off before it finished");
    }
    if let Some(paid_use_unsaved) = &response.paid_use_unsaved {
        eprintln!("{}", views::sanitize(paid_use_unsaved));
    }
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
