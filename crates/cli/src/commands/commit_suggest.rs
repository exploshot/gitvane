use std::io::{self, IsTerminal, Write};
use std::sync::Arc;

use gitvane_core::commit_suggestion::{
    author_style, build_instruction, check_amend_target, check_not_merging,
    material_from_commit_rules, material_from_diff, parse_previous_suggestion,
    prepare_commit_suggestion, send_commit_suggestion, stored_ticket_from_branch,
    ticket_from_branch, validate_hint,
};
use shared_errors::{AiHelpRefusal, CommitSuggestionRefusal, Error};
use shared_types::ai_help::AiHelpConsentState;
use shared_types::commit_suggestion::{CommitSuggestionHint, CommitSuggestionHintKind};
use shared_types::endpoint::RepositoryEndpoint;
use shared_types::{CommitRequest, DiffFile, DiffTarget, GraphPageRequest, GraphSeedFilter};
use workspace_runtime::message_insights::{self, SAMPLE_LIMIT};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::ReadOperation;

use super::commit::CommitArgs;
use super::git::warn_rewrite;
use super::revision::resolve_revision;
use crate::data_dir;
use crate::reply::{Failure, Output, expect_read, result_mismatch};
use crate::target::Target;
use crate::views;

const COMMAND: &str = "commit.suggest";
const NO_IDENTITY: &str = "no commit identity is configured for this repository";
const CONFIRM_PROMPT: &str = "\nCommit with this message? [y/N] ";
const CONFIRM_REQUIRED: &str = "commit --suggest requires a terminal confirmation or --yes";
const CONFIRM_DECLINED: &str = "the suggested commit message was not confirmed";
const CONFIRM_OPERATION: &str = "commit_suggest_confirm";
const PAID_NOTE: &str = "this request may cost money\n";
const LOCAL_NOTE: &str = "this request costs nothing (local service)\n";
const LEFT_OUT_NONE: &str = "nothing was left out\n";
const SIZE_CONFIRM_PROMPT: &str = "\nSend this much? [y/N] ";
const SIZE_CONFIRM_REQUIRED: &str =
    "commit --suggest requires a terminal confirmation or --yes before sending this size";
const SIZE_CONFIRM_DECLINED: &str = "the request size was not confirmed";
const NO_MODEL_NAME: &str = "unknown model";

pub async fn run(target: &Target, args: CommitArgs) -> Result<Output, Failure> {
    let Target::Local(local) = target else {
        return Err(Error::CommitSuggestion {
            reason: CommitSuggestionRefusal::RemoteWorkspaceUnsupported,
        }
        .into());
    };
    let status = target.read(ReadOperation::Status {}).await?.into_status()?;
    check_not_merging(status.merge_state.is_some())?;
    check_amend_target(args.amend, status.head_sha.as_deref())?;
    let identity_result = target.read(ReadOperation::CommitIdentity {}).await?;
    expect_read!(&identity_result, CommitIdentity(identity), COMMAND);
    let identity = match identity {
        Some(identity) => identity.clone(),
        None => return Err(Error::Validation { reason: NO_IDENTITY.to_owned() }.into()),
    };

    let kind = match args.suggest_again {
        Some(again) => again.into(),
        None => CommitSuggestionHintKind::New,
    };
    let previous = args.suggest_previous.as_deref().map(parse_previous_suggestion).transpose()?;
    let hint = CommitSuggestionHint { kind, typed_text: args.suggest_hint.clone(), previous };
    validate_hint(&hint)?;

    let (files, amend_old_message) = if args.amend {
        amend_material(target).await?
    } else {
        let diff = target
            .read(ReadOperation::Diff { target: DiffTarget::IndexToHead })
            .await?
            .into_diff()?;
        (diff, None)
    };
    let mut material = material_from_diff(&files);
    let staged_paths = material.iter().map(|candidate| candidate.path.clone()).collect();

    let rules =
        target.read(ReadOperation::CommitMessageRules {}).await?.into_commit_message_rules()?;
    let has_commit_rules = !rules.is_empty();
    material.extend(material_from_commit_rules(&rules));

    let history_request =
        GraphPageRequest { seed_filter: None, pinned_sha: None, cursor: None, limit: SAMPLE_LIMIT };
    let page = target
        .read(ReadOperation::GraphPage { request: history_request })
        .await?
        .into_graph_page()?;
    let author_commits: Vec<_> =
        page.nodes.into_iter().filter(|node| node.author.email == identity.email).collect();
    let style = author_style(&author_commits);
    let sample = message_insights::sample(&author_commits, staged_paths, true);
    let insights = message_insights::analyze_sample(&sample, None);
    let branch_text = match status.head.as_deref() {
        Some(branch) => branch,
        None => "",
    };
    let store = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
    let bindings = store::get_repository_tracker_bindings(&store, local.path())?;
    let ticket = stored_ticket_from_branch(branch_text, &bindings)
        .or_else(|| ticket_from_branch(branch_text, &insights.ticket_keys));
    let instruction = build_instruction(
        &insights,
        &style,
        ticket.as_deref(),
        &hint,
        amend_old_message.as_deref(),
        has_commit_rules,
    );

    let repository = RepositoryEndpoint::Local { path: local.path().to_path_buf() };
    let (_sender, cancel) = tokio::sync::watch::channel(false);
    let prepared =
        prepare_commit_suggestion(Arc::clone(&store), repository, instruction, material).await?;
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
    let cost_note = if details.local {
        LOCAL_NOTE
    } else if details.may_cost_money {
        PAID_NOTE
    } else {
        ""
    };
    let left_out = format_left_out(&details.omitted, &details.shortened);
    let size_must_be_shown = details.size_must_be_shown;
    let request_bytes = details.request_bytes;
    let estimated_tokens = details.estimated_tokens;
    let prepared = if size_must_be_shown {
        confirm_size(request_bytes, estimated_tokens, args.yes)?;
        prepared.size_shown()
    } else {
        prepared
    };

    let (message, response) = send_commit_suggestion(Arc::clone(&store), prepared, cancel).await?;
    let mut text = format!("{}\n", views::sanitize(&message.title));
    if let Some(body) = &message.body {
        text.push_str(&format!("\n{}\n", views::sanitize(body)));
    }
    text.push_str(cost_note);
    text.push_str(&left_out);
    let model = match response.model.as_deref() {
        Some(model) => model,
        None => NO_MODEL_NAME,
    };
    text.push_str(&format!("model: {model}, time: {:.1}s\n", response.elapsed_ms as f64 / 1000.0));
    if response.cut_off {
        text.push_str("the answer was cut off before it finished\n");
    }
    if let Some(paid_use_unsaved) = &response.paid_use_unsaved {
        text.push_str(&format!("{paid_use_unsaved}\n"));
    }
    confirm_commit(&text, args.yes)?;

    let author = git_engine::current_author_signature(
        super::commit::identity_override(super::commit::AUTHOR_NAME_ENV, identity.name)?,
        super::commit::identity_override(super::commit::AUTHOR_EMAIL_ENV, identity.email)?,
    )?;
    let full_message = match &message.body {
        Some(body) if !body.is_empty() => format!("{}\n\n{body}\n", message.title),
        _ => format!("{}\n", message.title),
    };
    let request = CommitRequest {
        message: full_message,
        author,
        author_date: super::commit::date_override(super::commit::AUTHOR_DATE_ENV)?,
        committer_date: super::commit::date_override(super::commit::COMMITTER_DATE_ENV)?,
        no_verify: args.no_verify,
    };
    if args.amend {
        let head_oid = resolve_revision(target, COMMAND, "HEAD").await?;
        warn_rewrite(
            target,
            shared_types::DestructiveOperation::RewriteRange { upstream_oid: None, head_oid },
            args.yes,
        )
        .await?;
    }
    let operation = if args.amend {
        MutationOperation::AmendCommit { request }
    } else {
        MutationOperation::CreateCommit { request }
    };
    let result = target.mutate(operation).await?;
    let outcome = match &result {
        MutationResult::CreateCommit(outcome) | MutationResult::AmendCommit(outcome) => outcome,
        _ => return Err(result_mismatch(COMMAND)),
    };
    text.push_str(&views::commit(args.amend, outcome));
    Output::new(COMMAND, &result, text)
}

async fn amend_material(target: &Target) -> Result<(Vec<DiffFile>, Option<String>), Failure> {
    let head_sha = resolve_revision(target, COMMAND, "HEAD").await?;
    let request = GraphPageRequest {
        seed_filter: Some(GraphSeedFilter {
            hidden_refs: Vec::new(),
            solo_ref: Some(head_sha.clone()),
        }),
        pinned_sha: None,
        cursor: None,
        limit: 1,
    };
    let page = target.read(ReadOperation::GraphPage { request }).await?.into_graph_page()?;
    let commit = page
        .nodes
        .into_iter()
        .next()
        .ok_or_else(|| Error::RevisionNotFound { revision: head_sha.clone() })?;
    let files = match commit.parents.first() {
        Some(parent) => target
            .read(ReadOperation::Diff {
                target: DiffTarget::TreeToIndex { old_sha: parent.clone() },
            })
            .await?
            .into_diff()?,
        None => {
            let old_files = target
                .read(ReadOperation::Diff {
                    target: DiffTarget::EmptyTreeToTree { new_sha: head_sha.clone() },
                })
                .await?
                .into_diff()?;
            let new_files = target
                .read(ReadOperation::Diff { target: DiffTarget::IndexToHead })
                .await?
                .into_diff()?;
            let mut files = old_files;
            files.extend(new_files);
            files
        }
    };
    let old_message = match &commit.body {
        Some(body) if !body.is_empty() => format!("{}\n\n{body}", commit.summary),
        _ => commit.summary.clone(),
    };
    Ok((files, Some(old_message)))
}

fn format_left_out(
    omitted: &[shared_types::ai_help::OmittedMaterial],
    shortened: &[shared_types::ai_help::ShortenedMaterial],
) -> String {
    if omitted.is_empty() && shortened.is_empty() {
        return LEFT_OUT_NONE.to_owned();
    }
    let mut text = String::new();
    for entry in omitted {
        text.push_str(&format!(
            "left out: {} ({:?})\n",
            views::sanitize(&entry.path),
            entry.reason
        ));
    }
    for entry in shortened {
        text.push_str(&format!(
            "shortened: {} ({:?})\n",
            views::sanitize(&entry.path),
            entry.reason
        ));
    }
    text
}

fn confirm_yes_no(
    yes: bool,
    prompt: &str,
    required_reason: &str,
    declined_reason: &str,
) -> Result<(), Failure> {
    let failure = |error: io::Error| Error::Repo {
        operation: CONFIRM_OPERATION,
        path: None,
        detail: error.to_string(),
    };
    let interactive = io::stdin().is_terminal() && io::stderr().is_terminal();
    if !interactive && !yes {
        return Err(Error::Validation { reason: required_reason.to_owned() }.into());
    }
    if yes {
        return Ok(());
    }
    let mut stderr = io::stderr();
    stderr.write_all(prompt.as_bytes()).map_err(failure)?;
    stderr.flush().map_err(failure)?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer).map_err(failure)?;
    if answer.trim().eq_ignore_ascii_case("y") || answer.trim().eq_ignore_ascii_case("yes") {
        Ok(())
    } else {
        Err(Error::Validation { reason: declined_reason.to_owned() }.into())
    }
}

fn confirm_commit(text: &str, yes: bool) -> Result<(), Failure> {
    let failure = |error: io::Error| Error::Repo {
        operation: CONFIRM_OPERATION,
        path: None,
        detail: error.to_string(),
    };
    print!("{text}");
    io::stdout().flush().map_err(failure)?;
    confirm_yes_no(yes, CONFIRM_PROMPT, CONFIRM_REQUIRED, CONFIRM_DECLINED)
}

fn confirm_size(request_bytes: usize, estimated_tokens: usize, yes: bool) -> Result<(), Failure> {
    let failure = |error: io::Error| Error::Repo {
        operation: CONFIRM_OPERATION,
        path: None,
        detail: error.to_string(),
    };
    println!("this request is {request_bytes} bytes (about {estimated_tokens} estimated tokens)");
    io::stdout().flush().map_err(failure)?;
    confirm_yes_no(yes, SIZE_CONFIRM_PROMPT, SIZE_CONFIRM_REQUIRED, SIZE_CONFIRM_DECLINED)
}
