use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use gitvane_core::companion::{CompanionHost, PairingStage, allow_companion, revoke_companion};
use providers::companion_iroh::{CompanionAdmission, CompanionService};
use shared_errors::{CompanionRejection, Error, Result};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    WorktreeDisposition,
};
use shared_types::companion::{
    CompanionCapability, CompanionDevice, CompanionReply, CompanionRequest, PairingLink,
};
use shared_types::recent_repositories::RecentRepositoryProfile;
use store::{AgentRunRecord, SqlStore};
use team_docs::DeviceId;
use tokio::sync::mpsc;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

const REPLIES: usize = 4;
const LEFT_AFTER: Duration = Duration::from_millis(20);
const WATCH_ENDS_WITHIN: Duration = Duration::from_secs(20);

struct Desktop {
    _directory: tempfile::TempDir,
    store: Arc<SqlStore>,
    session: Arc<DashboardSession>,
    host: CompanionHost,
}

fn desktop() -> Desktop {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    let session = Arc::new(
        DashboardSession::open(
            Arc::clone(&store),
            RecentRepositoryProfile::Development,
            Arc::new(UnsupportedRemoteReopener),
        )
        .unwrap(),
    );
    let host = CompanionHost::new(
        Arc::clone(&session),
        Arc::new(|| Err(Error::Validation { reason: "no run host".to_owned() })),
    );
    Desktop { _directory: directory, store, session, host }
}

fn offer(host: &CompanionHost) -> (PairingLink, PairingStage) {
    let address = SocketAddr::from(([192, 168, 1, 4], 4433));
    let link = host.open_pairing(&DeviceId::from_bytes([7; 32]), None, vec![address]).unwrap();
    (link.clone(), PairingStage::Scan(link))
}

async fn waiting(host: &CompanionHost, scan: &PairingStage) -> CompanionDevice {
    match host.next_pairing(Some(scan)).await {
        Some(PairingStage::Confirm(phone)) => phone,
        stage => panic!("no phone waits: {stage:?}"),
    }
}

async fn ask(host: &CompanionHost, device: DeviceId, request: CompanionRequest) -> Result<()> {
    let (replies, _queued) = mpsc::channel(REPLIES);
    host.answer(device, request, replies).await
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
async fn a_phone_reads_only_after_confirmation_and_acts_only_with_consent_until_it_is_revoked() {
    let Desktop { _directory, store, session: _session, host } = desktop();
    let [owner, thief] = [[1; 32], [2; 32]].map(DeviceId::from_bytes);

    refused(ask(&host, owner, pair("")).await, CompanionRejection::PairingRefused);
    let (link, scan) = offer(&host);
    refused(ask(&host, thief, pair("guess")).await, CompanionRejection::PairingRefused);
    let (answered, ()) = tokio::join!(ask(&host, owner, pair(&link.secret)), async {
        let phone = waiting(&host, &scan).await;
        assert_eq!(phone.fingerprint, owner.fingerprint());
        assert_eq!(host.admission(&owner).unwrap(), CompanionAdmission::Refused);
        let read = ask(&host, owner, CompanionRequest::Repositories).await;
        refused(read, CompanionRejection::NotPaired);
        let second = ask(&host, thief, pair(&link.secret)).await;
        refused(second, CompanionRejection::PairingRefused);
        let other = host.confirm_pairing(&thief.to_hex()).await.map(drop);
        refused(other, CompanionRejection::PairingRefused);
        host.confirm_pairing(&phone.id).await.unwrap();
    });
    answered.unwrap();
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

#[tokio::test]
async fn a_phone_that_is_rejected_or_left_before_confirmation_is_never_stored() {
    let Desktop { _directory, store, session: _session, host } = desktop();
    let phone = DeviceId::from_bytes([1; 32]);

    let (link, scan) = offer(&host);
    let (answered, ()) = tokio::join!(ask(&host, phone, pair(&link.secret)), async {
        host.decline_pairing(&waiting(&host, &scan).await.id).unwrap();
    });
    refused(answered, CompanionRejection::PairingRefused);

    let (link, scan) = offer(&host);
    let left = tokio::time::timeout(LEFT_AFTER, ask(&host, phone, pair(&link.secret))).await;
    assert!(left.is_err());
    let waited = waiting(&host, &scan).await;
    let confirmed = host.confirm_pairing(&waited.id).await.map(drop);
    refused(confirmed, CompanionRejection::PairingRefused);
    assert!(store::list_companion_devices(&store).unwrap().is_empty());
    assert!(host.idle().unwrap());
}

fn queued_run(run_id: AgentRunId, repository_id: String) -> AgentRunRecord {
    AgentRunRecord {
        run: AgentRun {
            run_id,
            run_group_id: RunGroupId::new("group".to_owned()).unwrap(),
            repository_id,
            display_name: None,
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::LocalTask,
            state: RunState::Queued,
            required_isolation: IsolationClass::DirectProcess,
            actual_isolation: None,
            attempt: RunAttempt::new(0),
            revision: 0,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        },
        resume_session_id: None,
        source_worktree_path: None,
        task_ref: "task".to_owned(),
        input: None,
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
    }
}

#[tokio::test]
async fn closing_a_repository_ends_a_phone_watching_one_of_its_runs() {
    let Desktop { _directory, store, session, host } = desktop();
    let repository = tempfile::tempdir().unwrap();
    git2::Repository::init(repository.path()).unwrap();
    let opened = session.open_repository(repository.path().to_path_buf()).await.unwrap();
    let common = session.granted_common(&opened).unwrap().to_str().unwrap().to_owned();
    let run_id = AgentRunId::generate().unwrap();
    store.insert_agent_run(queued_run(run_id, common)).await.unwrap();
    let phone = DeviceId::from_bytes([1; 32]);
    let device = CompanionDevice {
        id: phone.to_hex(),
        fingerprint: phone.fingerprint(),
        name: "Phone".to_owned(),
        paired_at_ms: 1,
        last_active_ms: None,
        capabilities: BTreeSet::new(),
    };
    store::pair_companion_device(&store, &device).unwrap();

    let (replies, mut queued) = mpsc::channel(REPLIES);
    let watching = host.answer(phone, CompanionRequest::WatchRun { run_id }, replies);
    let closing = async {
        assert!(matches!(queued.recv().await, Some(CompanionReply::Run { .. })));
        let mut grants = session.repository_grants().await.unwrap().grants;
        assert_eq!(grants.len(), 1);
        let identity = grants.remove(0).identity;
        assert!(session.revoke_repository_grant(identity).await.unwrap());
    };
    let both = async { tokio::join!(watching, closing) };
    let (watched, ()) = tokio::time::timeout(WATCH_ENDS_WITHIN, both).await.unwrap();
    refused(watched, CompanionRejection::RepositoryUnknown);
}
