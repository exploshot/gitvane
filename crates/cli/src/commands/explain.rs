use std::path::PathBuf;
use std::sync::Arc;

use gitvane_core::explain::{
    ExplainMaterialRequest, cached_explain_answer, gather_explain_material, prepare_explain,
    send_explain, store_explain_answer,
};
use shared_errors::{AiHelpRefusal, Error, ExplainRefusal};
use shared_types::ai_help::AiHelpConsentState;
use shared_types::explain::{EXPLAIN_DEFAULT_LANGUAGE, ExplainSpan, StoredExplainAnswer};
use workspace_runtime::reads::ReadOperation;

use super::ai;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::Target;
use crate::views;

const COMMAND: &str = "explain";

fn refused(reason: ExplainRefusal) -> Failure {
    Error::Explain { reason }.into()
}

fn render_text(stored: &StoredExplainAnswer) -> String {
    let body: String = stored.spans.iter().map(ExplainSpan::text).collect();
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
    let request = ExplainMaterialRequest {
        revision: revision.to_owned(),
        path: path.map(str::to_owned),
        include_oldest: false,
    };
    let material = gather_explain_material(local.path().to_path_buf(), request, read).await?;
    let basis = material.basis.clone();
    let repository_id = basis.repository_identity.clone();
    let scope_key = basis.scope_key();

    let data_dir = data_dir::app_data_dir()?;
    let store = Arc::new(store::open_peer_sql_store(&data_dir)?);
    let cache = Arc::new(store::open_in_memory_cache_engine()?);
    let prepared = prepare_explain(Arc::clone(&store), material).await?;
    let details = prepared.details();
    let model = details.model.clone();
    let service = details.service.address.clone();

    if !again {
        let cached = cached_explain_answer(
            Arc::clone(&cache),
            repository_id.clone(),
            service.clone(),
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
    eprint!("{}", ai::request_text(details));
    let prepared = if details.size_must_be_shown {
        ai::confirm(ai::SIZE_CONFIRM_PROMPT, ai::SIZE_CONFIRM_REQUIRED, ai::SIZE_CONFIRM_DECLINED)
            .await?;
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
    let stored = store_explain_answer(cache, repository_id, service, scope_key, answer).await?;
    let text = render_text(&stored);
    Output::new(COMMAND, &stored, text)
}
