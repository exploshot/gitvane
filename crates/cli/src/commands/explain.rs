use std::path::PathBuf;
use std::sync::Arc;

use gitvane_core::ai_help::repository_clone;
use gitvane_core::explain::{
    ExplainMaterialRequest, gather_explain_material, prepare_explain, send_explain,
};
use shared_errors::{AiHelpRefusal, Error, ExplainRefusal};
use shared_types::ai_help::AiHelpConsentState;
use shared_types::endpoint::RepositoryEndpoint;
use shared_types::explain::{ExplainSpan, StoredExplainAnswer};
use workspace_runtime::reads::ReadOperation;

use super::ai;
use crate::copy;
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
    format!("{body}\n\n{}", copy::ai_explain_written_by(views::sanitize(&stored.model)))
}

pub async fn run(target: &Target, revision: &str, path: Option<&str>) -> Result<Output, Failure> {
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
    let endpoint = RepositoryEndpoint::Local { path: local.path().to_path_buf() };
    let collected_from = repository_clone(endpoint).await?;
    let material = gather_explain_material(local.path().to_path_buf(), request, read).await?;

    let data_dir = data_dir::app_data_dir()?;
    let store = Arc::new(store::open_peer_sql_store(&data_dir)?);
    let prepared = prepare_explain(Arc::clone(&store), collected_from, material).await?;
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
        ai::confirm(&copy::ASK_SEND_SIZE, ai::SIZE_CONFIRM_REQUIRED, ai::SIZE_CONFIRM_DECLINED)
            .await?;
        prepared.size_shown()
    } else {
        prepared
    };

    let (_sender, cancel) = tokio::sync::watch::channel(false);
    let (answer, response) = send_explain(Arc::clone(&store), prepared, cancel).await?;
    let seconds = response.elapsed_ms as f64 / 1000.0;
    eprintln!("{}", copy::ai_time(format!("{seconds:.1}")));
    if response.cut_off {
        eprintln!("{}", copy::AI_CUT_OFF);
    }
    if let Some(paid_use_unsaved) = &response.paid_use_unsaved {
        eprintln!("{}", views::sanitize(paid_use_unsaved));
    }
    let text = render_text(&answer);
    Output::new(COMMAND, &answer, text)
}
