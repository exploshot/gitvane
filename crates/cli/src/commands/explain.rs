use std::path::PathBuf;
use std::sync::Arc;

use gitvane_core::ai_help::AiHelpRequestDetails;
use gitvane_core::explain::{
    ExplainMaterialRequest, cached_explain_answer, gather_explain_material, prepare_explain,
    send_explain, store_explain_answer,
};
use shared_errors::{AiHelpRefusal, Error, ExplainRefusal};
use shared_types::ai_help::AiHelpConsentState;
use shared_types::explain::{EXPLAIN_DEFAULT_LANGUAGE, ExplainSpan, StoredExplainAnswer};
use workspace_runtime::reads::ReadOperation;

use super::{ai, companion, history};
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::Target;
use crate::views;

const COMMAND: &str = "explain";
const SIZE_CONFIRM_PROMPT: &str = "Send this much? [y/N] ";
const SIZE_CONFIRM_REQUIRED: &str =
    "nothing was sent: the first request that may cost money needs a terminal to confirm its size";
const SIZE_CONFIRM_DECLINED: &str = "the request size was not confirmed";
const PAID_NOTE: &str = "this request may cost money\n";
const LOCAL_NOTE: &str = "this request costs nothing (local service)\n";
const LEFT_OUT: &str = "left out";
const SHORTENED: &str = "shortened";
const LEFT_OUT_NONE: &str = "nothing was left out\n";

fn refused(reason: ExplainRefusal) -> Failure {
    Error::Explain { reason }.into()
}

fn request_text(details: &AiHelpRequestDetails) -> String {
    let cost = if details.local {
        LOCAL_NOTE
    } else if details.may_cost_money {
        PAID_NOTE
    } else {
        ""
    };
    let omitted =
        details.omitted.iter().map(|entry| (LEFT_OUT, &entry.path, entry.reason.to_string()));
    let shortened =
        details.shortened.iter().map(|entry| (SHORTENED, &entry.path, entry.reason.to_string()));
    let mut left_out: String = omitted
        .chain(shortened)
        .map(|(label, path, reason)| {
            format!("{label}: {} ({})\n", views::sanitize(path), views::sanitize(&reason))
        })
        .collect();
    if left_out.is_empty() {
        left_out.push_str(LEFT_OUT_NONE);
    }
    format!(
        "{}size: {} bytes, about {} estimated tokens\n{cost}{left_out}",
        ai::service_model_text(&details.service, &details.model),
        details.request_bytes,
        details.estimated_tokens
    )
}

fn span_text(span: &ExplainSpan) -> &str {
    match span {
        ExplainSpan::Text(text) | ExplainSpan::Commit(text) | ExplainSpan::Path(text) => text,
    }
}

fn render_text(stored: &StoredExplainAnswer) -> String {
    let body: String = stored.spans.iter().map(|span| span_text(span)).collect();
    format!("{body}\n\n(written by {})", views::sanitize(&stored.model))
}

pub async fn run(
    target: &Target,
    revision: &str,
    path: Option<&str>,
    again: bool,
) -> Result<Output, Failure> {
    let Target::Local(local) = target else {
        return Err(refused(ExplainRefusal::RemoteWorkspaceUnsupported));
    };
    let read =
        |_path: PathBuf, operation: ReadOperation| async move { target.read(operation).await };
    let request =
        ExplainMaterialRequest { revision: revision.to_owned(), path: path.map(str::to_owned) };
    let material = gather_explain_material(local.path().to_path_buf(), request, read).await?;
    let basis = material.basis.clone();
    let repository_id = basis.repository_directory.clone();
    let scope_key = basis.scope_key();

    let data_dir = data_dir::app_data_dir()?;
    let store = Arc::new(store::open_peer_sql_store(&data_dir)?);
    let cache = Arc::new(store::open_cache_engine(&data_dir)?);
    let prepared = prepare_explain(Arc::clone(&store), material).await?;
    let details = prepared.details();
    let model = details.model.clone();

    if !again {
        let cached = cached_explain_answer(
            Arc::clone(&cache),
            repository_id.clone(),
            scope_key.clone(),
            model.clone(),
            EXPLAIN_DEFAULT_LANGUAGE.to_owned(),
        )
        .await?;
        if let Some(stored) = cached {
            let text = render_text(&stored);
            return Output::new(COMMAND, &stored, text);
        }
    }

    match details.consent {
        AiHelpConsentState::Granted | AiHelpConsentState::NotRequired => {}
        AiHelpConsentState::Declined => {
            return Err(Error::AiHelp { reason: AiHelpRefusal::ConsentDeclined }.into());
        }
        AiHelpConsentState::NeedsConsent => {
            return Err(Error::AiHelp { reason: AiHelpRefusal::ConsentRequired }.into());
        }
    }
    eprint!("{}", request_text(details));
    let prepared = if details.size_must_be_shown {
        confirm(SIZE_CONFIRM_PROMPT, SIZE_CONFIRM_REQUIRED, SIZE_CONFIRM_DECLINED).await?;
        prepared.size_shown()
    } else {
        prepared
    };

    let (_sender, cancel) = tokio::sync::watch::channel(false);
    let (answer, response) = send_explain(Arc::clone(&store), prepared, cancel).await?;
    let seconds = response.elapsed_ms as f64 / 1000.0;
    eprintln!("time: {seconds:.1}s");
    if response.cut_off {
        eprintln!("the answer was cut off before it finished");
    }
    if let Some(paid_use_unsaved) = &response.paid_use_unsaved {
        eprintln!("{}", views::sanitize(paid_use_unsaved));
    }
    let stored = store_explain_answer(cache, repository_id, scope_key, answer).await?;
    let text = render_text(&stored);
    Output::new(COMMAND, &stored, text)
}

async fn confirm(prompt: &str, required: &str, declined: &str) -> Result<(), Failure> {
    history::require_terminal(required)?;
    eprint!("{prompt}");
    let answer = companion::read_answer().await?;
    if answer.trim().eq_ignore_ascii_case(companion::PAIR_CONFIRM) {
        return Ok(());
    }
    Err(Error::Validation { reason: declined.to_owned() }.into())
}
