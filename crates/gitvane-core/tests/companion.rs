use std::net::SocketAddr;
use std::sync::Arc;

use gitvane_core::companion::{CompanionHost, allow_companion, revoke_companion};
use providers::companion_iroh::{CompanionAdmission, CompanionService};
use shared_errors::{CompanionRejection, Error, Result};
use shared_types::agent_runtime::AgentRunId;
use shared_types::companion::{CompanionCapability, CompanionReply, CompanionRequest};
use shared_types::recent_repositories::RecentRepositoryProfile;
use team_docs::DeviceId;
use tokio::sync::mpsc;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

async fn ask(host: &CompanionHost, device: DeviceId, request: CompanionRequest) -> Result<()> {
    let (replies, mut queued) = mpsc::channel(1);
    let (answered, _) = tokio::join!(host.answer(device, request, replies), queued.recv());
    answered
}

fn refused(outcome: Result<()>, reason: CompanionRejection) {
    assert!(matches!(outcome, Err(Error::Companion { reason: held }) if held == reason));
}

fn pair(secret: &str) -> CompanionRequest {
    CompanionRequest::Pair { secret: secret.to_owned(), name: "Phone".to_owned() }
}

fn cancel() -> CompanionRequest {
    CompanionRequest::CancelRun { run_id: AgentRunId::generate().unwrap(), revision: 1 }
}

#[tokio::test]
async fn a_pairing_code_works_once_and_actions_need_consent_until_the_phone_is_revoked() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    let session = DashboardSession::open(
        Arc::clone(&store),
        RecentRepositoryProfile::Development,
        Arc::new(UnsupportedRemoteReopener),
    )
    .unwrap();
    let host = CompanionHost::new(
        Arc::new(session),
        Arc::new(|| Err(Error::Validation { reason: "no run host".to_owned() })),
    );
    let [own, owner, thief] = [[7; 32], [1; 32], [2; 32]].map(DeviceId::from_bytes);
    let address = SocketAddr::from(([192, 168, 1, 4], 4433));

    refused(ask(&host, owner, pair("")).await, CompanionRejection::PairingRefused);
    let link = host.open_pairing(&own, None, vec![address]).unwrap();
    refused(ask(&host, thief, pair("guess")).await, CompanionRejection::PairingRefused);
    ask(&host, owner, pair(&link.secret)).await.unwrap();
    refused(ask(&host, thief, pair(&link.secret)).await, CompanionRejection::PairingRefused);
    assert_eq!(host.admission(&thief).unwrap(), CompanionAdmission::Refused);

    let phone = owner.to_hex();
    ask(&host, owner, CompanionRequest::Repositories).await.unwrap();
    refused(ask(&host, owner, cancel()).await, CompanionRejection::CapabilityMissing);
    allow_companion(&store, &phone, CompanionCapability::CancelRuns, true).unwrap();
    let allowed = ask(&host, owner, cancel()).await;
    assert!(!matches!(allowed, Ok(()) | Err(Error::Companion { .. })));

    revoke_companion(&store, &phone).unwrap();
    assert_eq!(host.admission(&owner).unwrap(), CompanionAdmission::Refused);
    refused(ask(&host, owner, CompanionRequest::Repositories).await, CompanionRejection::NotPaired);
}
