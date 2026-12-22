use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use gitvane_core::companion::{CompanionHost, PairingStage, allow_companion, revoke_companion};
use gitvane_core::provider_environment::ProviderEnvironment;
use providers::companion_iroh::{CompanionAdmission, CompanionService};
use providers::transport::SpendCaller;
use shared_errors::{CompanionRejection, Error, Result};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    WorktreeDisposition,
};
use shared_types::companion::{
    CompanionAction, CompanionCapability, CompanionDevice, CompanionOutcome, CompanionReply,
    CompanionRequest, CompanionReviewDecision, PairingLink,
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
        Arc::new(ProviderEnvironment::from_store(Arc::clone(&store), SpendCaller::Cli).unwrap()),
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

fn act(sequence: u64, action: CompanionAction) -> CompanionRequest {
    CompanionRequest::Act { sequence, action }
}

#[tokio::test]
async fn a_phone_reads_only_after_confirmation_until_it_is_revoked() {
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
        let seen = PairingStage::Confirm(phone.clone());
        let (confirmed, ()) = tokio::join!(host.confirm_pairing(&phone.id), async {
            assert_eq!(host.next_pairing(Some(&seen)).await, None);
            assert!(!host.idle().unwrap());
        });
        confirmed.unwrap();
    });
    answered.unwrap();
    assert_eq!(host.admission(&thief).unwrap(), CompanionAdmission::Refused);

    let phone = owner.to_hex();
    ask(&host, owner, CompanionRequest::Repositories).await.unwrap();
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

async fn phone_with_run(desktop: &Desktop) -> (tempfile::TempDir, DeviceId, AgentRunId) {
    let Desktop { store, session, .. } = desktop;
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
    store::pair_companion_device(store, &device).unwrap();
    (repository, phone, run_id)
}

#[tokio::test]
async fn an_action_is_refused_without_its_right_on_stale_state_and_when_sent_twice() {
    let desktop = desktop();
    let (_repository, phone, run_id) = phone_with_run(&desktop).await;
    let Desktop { store, host, .. } = &desktop;
    let device = phone.to_hex();
    let (replies, mut queued) = mpsc::channel(REPLIES);
    host.answer(phone, CompanionRequest::Repositories, replies).await.unwrap();
    let Some(CompanionReply::Repositories { repositories }) = queued.recv().await else {
        panic!("no repository list");
    };
    let review = CompanionReviewDecision {
        repository: repositories[0].id.clone(),
        number: 1,
        head: "head".to_owned(),
        approve: true,
        body: String::new(),
    };
    let cancel = CompanionAction::CancelRun { run_id, revision: 1 };
    let step = CompanionAction::TriggerAgentStep { run_id, revision: 1, text: "go on".to_owned() };
    let actions = [
        CompanionAction::Decide { execution: "flow".to_owned(), revision: 1, approve: true },
        cancel.clone(),
        step.clone(),
        CompanionAction::SubmitReviewDecision(review),
        CompanionAction::ApproveTools { run_id, gate: "gate".to_owned(), tools: Vec::new() },
    ];
    for action in actions {
        let answer = ask(host, phone, act(1, action)).await;
        refused(answer, CompanionRejection::CapabilityMissing);
    }
    assert!(store::list_companion_actions(store, None).unwrap().is_empty());

    allow_companion(store, &device, CompanionCapability::CancelRuns, true).unwrap();
    allow_companion(store, &device, CompanionCapability::SteerRuns, true).unwrap();
    let stale = ask(host, phone, act(1, cancel.clone())).await;
    refused(stale, CompanionRejection::StateChanged);
    refused(ask(host, phone, act(2, step)).await, CompanionRejection::StateChanged);
    let logged = store::list_companion_actions(store, Some(&device)).unwrap();
    assert_eq!(logged.len(), 2);
    assert!(logged.iter().all(|action| action.name == "Phone"
        && action.outcome
            == CompanionOutcome::Failed { code: "companion_state_changed".to_owned() }));

    let replayed = ask(host, phone, act(2, cancel.clone())).await;
    refused(replayed, CompanionRejection::ActionReplayed);
    revoke_companion(store, &device).unwrap();
    refused(ask(host, phone, act(3, cancel)).await, CompanionRejection::NotPaired);
}

#[tokio::test]
async fn closing_a_repository_ends_a_phone_watching_one_of_its_runs() {
    let desktop = desktop();
    let (_repository, phone, run_id) = phone_with_run(&desktop).await;
    let Desktop { session, host, .. } = &desktop;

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
