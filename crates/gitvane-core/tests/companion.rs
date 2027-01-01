use crate::record_seed::SeedStore;

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents::{LeaseService, SystemLeaseClock};
use gitvane_core::companion::{
    CompanionHost, DeviceRoutesSource, PairingStage, allow_companion, revoke_companion,
};
use gitvane_core::gitvane_account::GitVaneAccountRelay;
use gitvane_core::provider_adapter::ProviderTransportFactory;
use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_core::provider_service::ProviderService;
use gitvane_core::repository_pull_requests::{BranchProtection, remote_branch_protection};
use gitvane_core::review_checkout::{DraftSubmission, submit_review_draft_for_checkout};
use gitvane_core::review_drafts::{
    AnchorBase, DraftChange, DraftPlace, change_review_draft_impl, load_review_draft_impl,
    remove_review_draft_comment_impl,
};
use gitvane_core::stack_commands::{STACK_SERVICES, create_stack_impl};
use providers::companion_iroh::{CompanionAdmission, CompanionService};
use providers::contract::auth::{ApiCredentialStore, ApiToken};
use providers::contract::identity::AccountScope;
use providers::contract::time::SystemClock;
use providers::gitvane_account::{
    DeviceCredential, OsGitVaneAccountStore, RelayClient, RelayOrigin,
};
use providers::oauth::secret::{
    OAuthCredentialBinding, OAuthCredentialEnvelope, OAuthCredentialStore, OAuthSecret,
};
use providers::transport::diagnostics::ConnectionFailure;
use providers::transport::{
    HttpResponse, HttpTransport, ResponseFuture, SpendCaller, TransportFault,
};
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue};
use reqwest::{Method, Request, StatusCode};
use serde_json::json;
use shared_errors::{CompanionRejection, Error, Result};
use shared_types::DiffFileStatus;
use shared_types::RepositoryAgentChoice;
use shared_types::TeamRelay;
use shared_types::agent_runtime::{AgentRunId, RunGroupId, RunKind};
use shared_types::agent_tooling::{RunToolGrant, ToolCallAnswerer, ToolCallInput};
use shared_types::companion::{
    COMPANION_AGENT_START_TARGET, COMPANION_RUN_ORIGIN, CompanionAction, CompanionActionRecord,
    CompanionAgentOptions, CompanionAgentPlace, CompanionAgentTask, CompanionAgentWork,
    CompanionAgentWrite, CompanionAnchor, CompanionCapability, CompanionChange, CompanionDevice,
    CompanionDiffContent, CompanionDiffLineKind, CompanionFileDiff, CompanionHistory,
    CompanionHistoryCursor, CompanionIssueChange, CompanionIssueQuery, CompanionIssueWrite,
    CompanionNewPullRequest, CompanionOutcome, CompanionPullRequest, CompanionPullRequestWrite,
    CompanionPullText, CompanionReply, CompanionRepositoryWork, CompanionRepositoryWrite,
    CompanionRequest, CompanionReviewSummary, CompanionReviewWrite, CompanionRewrite,
    CompanionRewritePreview, CompanionSwitchChoice, CompanionToolCall, CompanionVerdict,
    CompanionWorkNote, CompanionWorkspace, CompanionWrite, MAX_COMPANION_REPLY_BYTES, PairingLink,
};
use shared_types::provider::{
    ProviderAccount, ProviderChangedFile, ProviderCommentKind, ProviderCommentPermissions,
    ProviderConnectRequest, ProviderDeployment, ProviderKind, ProviderMergeMethod,
    ProviderOAuthGrant, ProviderOAuthGrantRecord, ProviderProfile, ProviderRepository,
    ProviderReviewComment, ProviderTokenKind,
};
use shared_types::pull_request_snapshot::{
    PullRequestSnapshotKey, PullRequestSnapshotManifest, SnapshotDelta, SnapshotMark,
    SnapshotResource, SnapshotUpsert,
};
use shared_types::recent_repositories::RecentRepositoryProfile;
use shared_types::review_draft_ipc::{ReviewDraftDto, ReviewDraftVerdictDto};
use shared_types::{
    RemoteEntry, STACK_SCHEMA_VERSION, Stack, StackEdge, StackId, StackNode, StackProvenance,
};
use shared_types::{SwitchChangesChoice, SwitchWithChangesRequest};
use store::{
    AgentRunRecord, CommitOid, LocalDirectoryPath, OutboxState, ProviderRepositoryRecord,
    PullRequestRecord, RecordId, RepositoryRecord, SqlStore,
};
use team_docs::{DeviceId, KeyVault};
use tokio::sync::mpsc;
use workspace_runtime::agent_author::MAX_AUTHOR_TITLE_BYTES;
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices};
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};
use workspace_runtime::multiplan::now_ms;
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::operational_settings::update_app_settings;
use workspace_runtime::waiting_tool_calls::CallAnswer;

use crate::memory_keychain::MemoryKeychain;

const REPLIES: usize = 4;
const FAR_EXPIRY: i64 = 4_000_000_000;
const SIGN_IN_CLIENT: &str = "test-client";
const TOO_LONG_TO_SHOW: usize = 4001;
const LEFT_AFTER: Duration = Duration::from_millis(20);
const WATCH_ENDS_WITHIN: Duration = Duration::from_secs(20);
const ONLY_SHOWN: &str = "only-shown-while-it-waits.txt";
const MINUTE_MS: i64 = 60_000;
const LONG_PATCH_LINES: usize = 4_000;
const LONG_PATH_CHARACTERS: usize = 1_100;
const LINE_CHARACTERS: usize = 1_000;
const MANY_COMMENTS: usize = 100;
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const MERGE_QUERY: &str = "query PullRequestMergeOptions";
const MERGE_PATH: &str = "/repositories/42/pulls/7/merge";
const FORK_CHECK_RUNS_PATH: &str =
    "/repositories/77/commits/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/check-runs";
const CHECK_RUNS_PATH: &str =
    "/repositories/42/commits/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/check-runs";
const RUNS_PATH: &str = "/repositories/42/actions/runs";
const PULL_PATH: &str = "/repositories/42/pulls/7";
const ISSUE_PATH: &str = "/repositories/42/issues/9";
const REVIEWS_PATH: &str = "/repositories/42/pulls/7/reviews";

struct Desktop {
    _directory: tempfile::TempDir,
    store: Arc<SqlStore>,
    session: Arc<DashboardSession>,
    host: CompanionHost,
}

fn desktop() -> Desktop {
    desktop_with(|store| ProviderEnvironment::from_store(store, SpendCaller::Cli).unwrap())
}

fn desktop_with(providers: impl FnOnce(Arc<SqlStore>) -> ProviderEnvironment) -> Desktop {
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
        Arc::new(providers(Arc::clone(&store))),
        no_routes(),
    );
    Desktop { _directory: directory, store, session, host }
}

fn no_routes() -> DeviceRoutesSource {
    Arc::new(|| Box::pin(async { Err(Error::Validation { reason: "no routes".to_owned() }) }))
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

fn approval(repository: String, head: &str) -> CompanionAction {
    let write = CompanionWrite::Submit {
        verdict: CompanionVerdict::Approve,
        body: String::new(),
        revision: None,
        merge_shown: false,
    };
    CompanionAction::Review(CompanionReviewWrite {
        repository,
        number: 7,
        head: head.to_owned(),
        write,
    })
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
async fn pairing_remaining_reports_the_lifetime_left_on_the_open_code() {
    let Desktop { host, .. } = desktop();
    assert_eq!(host.pairing_remaining(), None);

    let (_, scan) = offer(&host);
    let remaining = host.pairing_remaining().expect("a freshly opened code has time left");
    assert!(remaining <= Duration::from_secs(120));
    assert!(remaining > Duration::from_secs(60));
    assert_eq!(host.pairing(), Some(scan));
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
}

fn queued_run(run_id: AgentRunId, repository_id: String) -> AgentRunRecord {
    crate::record_seed::run_record(
        crate::record_seed::queued_run(
            run_id,
            RunGroupId::new("group".to_owned()).unwrap(),
            repository_id,
            RunKind::LocalTask,
            1,
        ),
        "task".to_owned(),
    )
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

async fn first_repository(host: &CompanionHost, phone: DeviceId) -> String {
    let (replies, mut queued) = mpsc::channel(REPLIES);
    host.answer(phone, CompanionRequest::Repositories, replies).await.unwrap();
    match queued.recv().await {
        Some(CompanionReply::Repositories { repositories }) => repositories[0].id.clone(),
        reply => panic!("no repository list: {reply:?}"),
    }
}

#[tokio::test]
async fn an_action_is_refused_without_its_right_on_stale_state_and_when_sent_twice() {
    let desktop = desktop();
    let (_repository, phone, run_id) = phone_with_run(&desktop).await;
    let Desktop { store, host, .. } = &desktop;
    let device = phone.to_hex();
    let repository = first_repository(host, phone).await;
    let instruction = "go on\n".repeat(100) + "end";
    let cancel = CompanionAction::CancelRun { run_id, revision: 1 };
    let step = CompanionAction::TriggerAgentStep { run_id, revision: 1, text: instruction.clone() };
    let actions = [
        CompanionAction::Decide { execution: "flow".to_owned(), revision: 1, approve: true },
        cancel.clone(),
        step.clone(),
        approval(repository, "head"),
    ];
    for (sequence, action) in (1..).zip(actions) {
        let answer = ask(host, phone, act(sequence, action)).await;
        refused(answer, CompanionRejection::CapabilityMissing);
    }

    allow_companion(store, &device, &[CompanionCapability::CancelRuns], true).unwrap();
    allow_companion(store, &device, &[CompanionCapability::SteerRuns], true).unwrap();
    let stale = ask(host, phone, act(5, cancel.clone())).await;
    refused(stale, CompanionRejection::StateChanged);
    refused(ask(host, phone, act(6, step)).await, CompanionRejection::StateChanged);
    let logged = store::list_companion_actions(store, Some(&device)).unwrap();
    let failed_with = |code: &str| {
        let outcome = CompanionOutcome::Failed { code: code.to_owned() };
        logged.iter().filter(|action| action.name == "Phone" && action.outcome == outcome).count()
    };
    assert_eq!(logged.len(), 6);
    assert_eq!(failed_with("companion_capability_missing"), 4);
    assert_eq!(failed_with("companion_state_changed"), 2);
    let whole = format!("{instruction:?}");
    assert_eq!(logged.iter().filter(|action| action.target.ends_with(&whole)).count(), 2);

    let replayed = ask(host, phone, act(6, cancel.clone())).await;
    refused(replayed, CompanionRejection::ActionReplayed);
    revoke_companion(store, &device).unwrap();
    refused(ask(host, phone, act(7, cancel)).await, CompanionRejection::NotPaired);
}

#[tokio::test]
async fn every_right_is_allowed_and_taken_away_in_one_write() {
    let desktop = desktop();
    let (_repository, phone, _run) = phone_with_run(&desktop).await;
    let device = phone.to_hex();
    let all = CompanionCapability::ALL;
    let allowed = allow_companion(&desktop.store, &device, &all, true).unwrap();
    assert_eq!(allowed.capabilities, BTreeSet::from(all));
    let denied = allow_companion(&desktop.store, &device, &all, false).unwrap();
    assert!(denied.capabilities.is_empty());
}

#[tokio::test]
async fn refused_actions_never_push_out_done_ones_and_a_phone_gets_ten_a_minute() {
    let desktop = desktop();
    let (_repository, phone, _run) = phone_with_run(&desktop).await;
    let store = &desktop.store;
    let device = phone.to_hex();
    allow_companion(store, &device, &[CompanionCapability::CancelRuns], true).unwrap();
    let begin = |sequence: u32, capability, at_ms| {
        let action = CompanionActionRecord {
            device: device.clone(),
            fingerprint: phone.fingerprint(),
            name: "Phone".to_owned(),
            sequence: u64::from(sequence),
            capability,
            approve: None,
            target: "run".to_owned(),
            at_ms,
            outcome: CompanionOutcome::Started,
        };
        store::begin_companion_action(store, &action)
    };

    let mut done = begin(1, CompanionCapability::CancelRuns, 0).unwrap();
    done.outcome = CompanionOutcome::Done;
    store::finish_companion_action(store, &done).unwrap();
    for sequence in 2..=202 {
        let at_ms = i64::from(sequence) * MINUTE_MS;
        let attempt = begin(sequence, CompanionCapability::SteerRuns, at_ms).unwrap();
        assert!(matches!(attempt.outcome, CompanionOutcome::Failed { .. }));
    }
    let logged = store::list_companion_actions(store, Some(&device)).unwrap();
    assert_eq!(logged.len(), 101);
    assert!(logged.contains(&done));

    let burst = 300 * MINUTE_MS;
    for sequence in 300..310 {
        begin(sequence, CompanionCapability::CancelRuns, burst).unwrap();
    }
    let eleventh = begin(310, CompanionCapability::CancelRuns, burst + MINUTE_MS - 1).map(drop);
    refused(eleventh, CompanionRejection::ActionLimit);
    begin(310, CompanionCapability::CancelRuns, burst + MINUTE_MS).unwrap();
}

fn services_of(desktop: &Desktop) -> Arc<RunServices> {
    let leases = LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(SystemLeaseClock)).unwrap();
    let services = RunServices::new_isolated_no_accounts(
        desktop.session.repository_scope(),
        Arc::clone(&desktop.store),
        desktop.session.scheduler(),
        Arc::new(leases),
        DEFAULT_RUN_CAPACITY,
        RunLaunchConfig::default(),
    );
    Arc::new(services.unwrap())
}

async fn shown_calls(host: &CompanionHost, phone: DeviceId) -> Vec<CompanionToolCall> {
    let (replies, mut queued) = mpsc::channel(REPLIES);
    host.answer(phone, CompanionRequest::PendingToolCalls, replies).await.unwrap();
    match queued.recv().await {
        Some(CompanionReply::PendingToolCalls { calls }) => calls,
        reply => panic!("no waiting calls: {reply:?}"),
    }
}

#[tokio::test]
async fn a_paired_phone_reads_its_own_rights_and_the_computers_address() {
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
    let relay = "https://relay.example".to_owned();
    let address = SocketAddr::from(([10, 0, 0, 2], 4433));
    let own = DeviceId::from_bytes([9; 32]);
    let routes: DeviceRoutesSource = {
        let relay = relay.clone();
        Arc::new(move || {
            let relay = relay.clone();
            Box::pin(async move { Ok((own, Some(relay), vec![address])) })
        })
    };
    let providers = ProviderEnvironment::from_store(Arc::clone(&store), SpendCaller::Cli).unwrap();
    let host = CompanionHost::new(
        Arc::clone(&session),
        Arc::new(|| Err(Error::Validation { reason: "no run host".to_owned() })),
        Arc::new(providers),
        routes,
    );
    let phone = DeviceId::from_bytes([3; 32]);
    let (link, scan) = offer(&host);
    let (answered, ()) = tokio::join!(ask(&host, phone, pair(&link.secret)), async {
        let waiting = waiting(&host, &scan).await;
        host.confirm_pairing(&waiting.id).await.unwrap();
    });
    answered.unwrap();
    allow_companion(&store, &phone.to_hex(), &[CompanionCapability::SubmitReviews], true).unwrap();

    let (replies, mut queued) = mpsc::channel(REPLIES);
    allow_companion(&store, &phone.to_hex(), &[CompanionCapability::WriteReviews], true).unwrap();
    let older = CompanionRequest::Device { knows: BTreeSet::new(), protocol: 0 };
    host.answer(phone, older, replies).await.unwrap();
    match queued.recv().await {
        Some(CompanionReply::Device { device }) => {
            assert_eq!(device.host, format!("GitVane {}", own.fingerprint()));
            assert_eq!(device.relay.as_deref(), Some(relay.as_str()));
            assert_eq!(device.addresses, vec![address]);
            assert_eq!(device.capabilities, BTreeSet::from([CompanionCapability::SubmitReviews]),);
        }
        reply => panic!("no device info: {reply:?}"),
    }
}

fn files_naming(directory: &Path, text: &str) -> (usize, usize) {
    let (mut files, mut naming) = (0, 0);
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            let (inner, matching) = files_naming(&path, text);
            files += inner;
            naming += matching;
        } else if path.is_file() {
            files += 1;
            let bytes = std::fs::read(path).unwrap();
            naming += usize::from(bytes.windows(text.len()).any(|held| held == text.as_bytes()));
        }
    }
    (files, naming)
}

#[tokio::test]
async fn a_phone_with_the_right_approves_one_waiting_call_and_nothing_of_it_is_stored() {
    let desktop = desktop();
    let (_repository, phone, run_id) = phone_with_run(&desktop).await;
    let Desktop { _directory: directory, store, session, .. } = &desktop;
    let services = services_of(&desktop);
    let runs = Arc::clone(&services);
    let host = CompanionHost::new(
        Arc::clone(session),
        Arc::new(move || Ok(Arc::clone(&runs))),
        Arc::new(ProviderEnvironment::from_store(Arc::clone(store), SpendCaller::Cli).unwrap()),
        no_routes(),
    );
    let device = phone.to_hex();
    let grant = RunToolGrant::new(run_id, 1, "c".repeat(64), Vec::new(), i64::MAX).unwrap();
    let input: ToolCallInput =
        serde_json::from_value(json!({"name": "commit_diff", "arguments": {"path": ONLY_SHOWN}}))
            .unwrap();
    let waiting = services.waiting_tool_calls();
    let mut wait = waiting.register(&grant, 1, &input).await.unwrap();
    let answer = |call_id: &str, argument_sha256: &str| CompanionAction::DecideToolCall {
        call_id: call_id.to_owned(),
        argument_sha256: argument_sha256.to_owned(),
        approve: true,
    };

    let held = waiting.list().unwrap().remove(0);
    let unseen = ask(&host, phone, CompanionRequest::PendingToolCalls).await;
    refused(unseen, CompanionRejection::CapabilityMissing);
    let unasked = ask(&host, phone, act(1, answer(&held.call_id, &held.argument_sha256))).await;
    refused(unasked, CompanionRejection::CapabilityMissing);
    allow_companion(store, &device, &[CompanionCapability::DecideToolCalls], true).unwrap();
    let call = shown_calls(&host, phone).await.remove(0);
    assert_eq!((call.run_id, call.hidden_characters), (run_id, 0));
    assert!(call.arguments.contains(ONLY_SHOWN));
    let mismatched = ask(&host, phone, act(2, answer(&call.call_id, &"d".repeat(64)))).await;
    assert_eq!(mismatched.unwrap_err().code(), "agent_tooling_call_not_waiting");
    ask(&host, phone, act(3, answer(&call.call_id, &call.argument_sha256))).await.unwrap();
    let answered = wait.answer_within(Duration::ZERO).await.unwrap();
    assert!(matches!(answered, CallAnswer::Approved(_, ToolCallAnswerer::Phone)));

    let logged = store::list_companion_actions(store, Some(&device)).unwrap();
    let done = logged.iter().find(|action| action.outcome == CompanionOutcome::Done).unwrap();
    assert_eq!((done.name.as_str(), done.approve), ("Phone", Some(true)));
    assert!(done.target.ends_with(&call.call_id));
    let (files, recorded) = files_naming(directory.path(), &call.call_id);
    assert!(files > 0 && recorded > 0, "the action record was not found on disk");
    for secret in [ONLY_SHOWN, call.argument_sha256.as_str()] {
        assert_eq!(files_naming(directory.path(), secret).1, 0);
    }

    let hiding = json!({"name": "commit_diff", "arguments": {"path": "token=hidden"}});
    let hiding: ToolCallInput = serde_json::from_value(hiding).unwrap();
    let mut next = waiting.register(&grant, 2, &hiding).await.unwrap();
    let call = shown_calls(&host, phone).await.remove(0);
    assert!(call.hidden_characters > 0 && !call.arguments.contains("hidden"));
    allow_companion(store, &device, &[CompanionCapability::DecideToolCalls], false).unwrap();
    let withdrawn = ask(&host, phone, act(4, answer(&call.call_id, &call.argument_sha256))).await;
    refused(withdrawn, CompanionRejection::CapabilityMissing);
    revoke_companion(store, &device).unwrap();
    let revoked = ask(&host, phone, act(5, answer(&call.call_id, &call.argument_sha256))).await;
    refused(revoked, CompanionRejection::NotPaired);
    let unanswered = next.answer_within(Duration::ZERO).await.unwrap();
    assert!(matches!(unanswered, CallAnswer::Unavailable));
}

#[derive(Clone, Copy)]
struct Provided {
    check_run: Option<(&'static str, Option<&'static str>)>,
    workflow_run: Option<(&'static str, Option<&'static str>)>,
    head: &'static str,
    base: &'static str,
    fork: bool,
    auto_merge: bool,
    takes_merge_right: bool,
    issue_write: IssueAnswer,
    lost_writes: bool,
    gitlab: bool,
    read_only: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum IssueAnswer {
    Taken,
    Refused,
    LeftOpen,
}

const PROVIDED: Provided = Provided {
    check_run: Some(("completed", Some("success"))),
    workflow_run: None,
    head: HEAD,
    base: BASE,
    fork: false,
    auto_merge: false,
    takes_merge_right: false,
    issue_write: IssueAnswer::Taken,
    lost_writes: false,
    gitlab: false,
    read_only: false,
};

struct GitHub {
    provided: Provided,
    store: Arc<SqlStore>,
    phone: Option<String>,
    sent: Mutex<Vec<(Method, String)>>,
    bodies: Mutex<Vec<(String, serde_json::Value)>>,
}

impl HttpTransport for GitHub {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        let path = request.url().path().to_owned();
        self.sent.lock().unwrap().push((request.method().clone(), path.clone()));
        if let Some(bytes) = request.body().and_then(|body| body.as_bytes()) {
            let body = serde_json::from_slice(bytes).unwrap();
            self.bodies.lock().unwrap().push((path.clone(), body));
        }
        if self.provided.lost_writes && request.method() != Method::GET && path != "/graphql" {
            let lost = TransportFault::new(ConnectionFailure::Timeout);
            return Box::pin(async move { Err(lost) });
        }
        let merge_query = request
            .body()
            .and_then(|body| body.as_bytes())
            .is_some_and(|bytes| String::from_utf8_lossy(bytes).contains(MERGE_QUERY));
        let project = json!({"id": 42, "full_name": "group/project"});
        let fork = json!({"id": 77, "full_name": "fork/project"});
        let source = if self.provided.fork { fork.clone() } else { project.clone() };
        let body = match path.as_str() {
            CHECK_RUNS_PATH | FORK_CHECK_RUNS_PATH => {
                if self.provided.takes_merge_right {
                    let phone = DeviceId::from_bytes([1; 32]).to_hex();
                    let right = CompanionCapability::MergePullRequests;
                    allow_companion(&self.store, &phone, &[right], false).unwrap();
                }
                let runs = match self.provided.check_run {
                    Some(run) if self.provided.fork == (path == FORK_CHECK_RUNS_PATH) => {
                        vec![json!({
                            "id": 11, "name": "build", "status": run.0, "conclusion": run.1,
                            "head_sha": HEAD,
                            "html_url": "https://github.com/group/project/runs/11",
                            "started_at": "2026-12-13T12:00:00Z",
                            "completed_at": "2026-12-13T12:01:00Z"})]
                    }
                    _ => Vec::new(),
                };
                json!({"total_count": runs.len(), "check_runs": runs})
            }
            RUNS_PATH => {
                let runs: Vec<_> = self
                    .provided
                    .workflow_run
                    .iter()
                    .map(|run| {
                        json!({"id": 5, "workflow_id": 3, "event": "pull_request",
                            "name": "release", "head_sha": HEAD, "status": run.0, "conclusion": run.1})
                    })
                    .collect();
                json!({"total_count": runs.len(), "workflow_runs": runs})
            }
            "/repos/fork/project" => json!({"id": 77, "full_name": "fork/project",
                "fork": true, "default_branch": "main",
                "permissions": {"pull": true, "push": false, "admin": false},
                "html_url": "https://github.com/fork/project"}),
            "/repositories/42/branches/main" => {
                json!({"name": "main", "protected": true})
            }
            MERGE_PATH => json!({"merged": true, "sha": "d".repeat(40), "message": "merged"}),
            "/user" => json!({"id": 1, "login": "viewer"}),
            "/api/v4/user" => json!({"id": 1, "username": "viewer"}),
            "/api/v4/personal_access_tokens/self" => {
                json!({"id": 1, "active": true, "scopes": ["api"]})
            }
            "/api/v4/projects/42/issues/9" => json!({"iid": 9, "title": "Issue",
                "description": "body", "state": "opened", "author": {"username": "author"},
                "labels": [], "assignees": [], "user_notes_count": 0,
                "web_url": "https://gitlab.com/group/project/-/issues/9",
                "updated_at": "2026-12-13T12:00:00Z"}),
            ISSUE_PATH => {
                let closes = request.method() == Method::PATCH
                    && self.provided.issue_write != IssueAnswer::LeftOpen;
                let state = if closes { "closed" } else { "open" };
                json!({"number": 9, "title": "Issue", "body": "body", "state": state,
                    "user": {"login": "author"}, "labels": [], "assignees": [], "comments": 0,
                    "html_url": "https://github.com/group/project/issues/9",
                    "updated_at": "2026-12-13T12:00:00Z"})
            }
            "/repos/group/project" => json!({"id": 42, "full_name": "group/project",
                "fork": false, "default_branch": "main",
                "permissions": {"pull": true, "push": true, "admin": false},
                "html_url": "https://github.com/group/project"}),
            PULL_PATH => {
                if let Some(phone) = &self.phone {
                    store::revoke_companion_device(&self.store, phone).unwrap();
                }
                json!({"id": 900, "node_id": "PR_kwDOAAAB", "number": 7, "title": "Review",
                    "body": "body", "state": "open", "draft": false, "user": {"login": "author"},
                    "labels": [], "requested_reviewers": [],
                    "auto_merge": self.provided.auto_merge.then(|| json!({"merge_method": "merge"})),
                    "head": {"repo": source, "ref": "topic", "sha": self.provided.head},
                    "base": {"repo": project, "ref": "main", "sha": self.provided.base},
                    "html_url": "https://github.com/group/project/pull/7",
                    "created_at": "2026-12-13T12:00:00Z", "updated_at": "2026-12-13T12:00:00Z"})
            }
            "/graphql" if merge_query => json!({"data": {
                "viewer": {"databaseId": 1},
                "repository": {"databaseId": 42, "viewerPermission": "WRITE",
                    "autoMergeAllowed": false, "mergeCommitAllowed": true,
                    "squashMergeAllowed": true, "rebaseMergeAllowed": true,
                    "pullRequest": {"id": "PR_kwDOAAAB", "number": 7,
                        "headRefOid": self.provided.head, "state": "OPEN", "isDraft": false,
                        "mergeStateStatus": "CLEAN", "mergeable": "MERGEABLE",
                        "isInMergeQueue": false, "isMergeQueueEnabled": false,
                        "viewerCanEnableAutoMerge": false, "viewerCanDisableAutoMerge": false,
                        "viewerCanMergeAsAdmin": false, "autoMergeRequest": null,
                        "baseRef": {"refUpdateRule": null, "rules": {
                            "pageInfo": {"hasNextPage": false}, "nodes": []}}}},
                "rateLimit": {"cost": 1}}}),
            "/graphql" => json!({"data": {"repository": {"databaseId": 42, "pullRequest": {
                "number": 7, "reviewThreads": {
                    "pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": []}}}}}),
            REVIEWS_PATH if request.method() == Method::POST => json!({"id": 25,
                "node_id": "PRR_kwDOAAAB", "user": {"login": "viewer"}, "state": "APPROVED",
                "body": "", "commit_id": HEAD}),
            _ => json!([]),
        };
        let refuses = self.provided.issue_write == IssueAnswer::Refused
            && path == ISSUE_PATH
            && request.method() == Method::PATCH;
        let status = if refuses { StatusCode::UNPROCESSABLE_ENTITY } else { StatusCode::OK };
        let headers =
            HeaderMap::from_iter([(CONTENT_TYPE, HeaderValue::from_static("application/json"))]);
        let body = body.to_string().into_bytes();
        Box::pin(async move { Ok(HttpResponse { status, headers, body }) })
    }
}

struct Transports(Arc<GitHub>);

impl ProviderTransportFactory for Transports {
    fn for_profile(&self, _: &ProviderProfile) -> Result<Arc<dyn HttpTransport>> {
        Ok(Arc::clone(&self.0) as Arc<dyn HttpTransport>)
    }
}

struct Credentials;

impl ApiCredentialStore for Credentials {
    fn load(&self, _: &AccountScope) -> Result<ApiToken> {
        ApiToken::new("fixture-token")
    }

    fn save(&self, _: &AccountScope, _: &ApiToken) -> Result<()> {
        Ok(())
    }

    fn disconnect(&self, _: &AccountScope) -> Result<()> {
        Ok(())
    }
}

impl OAuthCredentialStore for Credentials {
    fn load(&self, scope: &AccountScope) -> Result<OAuthCredentialEnvelope> {
        Err(Error::MissingCredential { host: scope.id(), username: None })
    }

    fn save(&self, _: &AccountScope, _: &OAuthCredentialEnvelope) -> Result<()> {
        Ok(())
    }

    fn disconnect(&self, _: &AccountScope) -> Result<()> {
        Ok(())
    }
}

struct ReadOnlySignIn;

impl OAuthCredentialStore for ReadOnlySignIn {
    fn load(&self, scope: &AccountScope) -> Result<OAuthCredentialEnvelope> {
        Ok(OAuthCredentialEnvelope::new(
            OAuthSecret::new("fixture-access")?,
            None,
            0,
            Some(FAR_EXPIRY),
            OAuthCredentialBinding {
                scope_id: scope.id(),
                client_id: SIGN_IN_CLIENT.to_owned(),
                grant: ProviderOAuthGrant::DeviceCode,
            },
        ))
    }

    fn save(&self, _: &AccountScope, _: &OAuthCredentialEnvelope) -> Result<()> {
        Ok(())
    }

    fn disconnect(&self, _: &AccountScope) -> Result<()> {
        Ok(())
    }
}

fn read_only_profile() -> ProviderProfile {
    ProviderProfile {
        account: ProviderAccount {
            connection_id: "github|https://api.github.com:443|1".to_owned(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: "1".to_owned(),
            login: "viewer".to_owned(),
            api_origin: "https://api.github.com:443".to_owned(),
            web_origin: "https://github.com:443".to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::OAuth,
        proxy: None,
        trusted_root_pem: None,
        oauth: Some(ProviderOAuthGrantRecord {
            grant: ProviderOAuthGrant::DeviceCode,
            client_id: SIGN_IN_CLIENT.to_owned(),
            scopes: vec!["read:user".to_owned()],
            expires_at: Some(FAR_EXPIRY),
            refreshable: false,
        }),
    }
}

async fn hold_pull_request(
    store: &SqlStore,
    provider: &ProviderService,
    github: Arc<GitHub>,
) -> PullRequestSnapshotKey {
    let (kind, api_origin, web_origin) = if github.provided.gitlab {
        (ProviderKind::GitLab, "https://gitlab.com/api/v4", "https://gitlab.com")
    } else {
        (ProviderKind::GitHub, "https://api.github.com", "https://github.com")
    };
    let request = ProviderConnectRequest {
        kind,
        deployment: ProviderDeployment::Cloud,
        api_origin: api_origin.to_owned(),
        web_origin: web_origin.to_owned(),
        token: "fixture-token".to_owned().into(),
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
    };
    if !github.provided.read_only {
        provider.connect_with_transport(request, github).await.unwrap();
    }
    let account = provider.accounts().await.unwrap().accounts.remove(0).provider_account_id;
    let id = RecordId::generate().unwrap();
    let repository = ProviderRepositoryRecord {
        id: id.clone(),
        provider_account_id: RecordId::parse(&account).unwrap(),
        remote_repository_id: "42".to_owned(),
        display_name: "project".to_owned(),
        full_path: "group/project".to_owned(),
    };
    store.seed_provider_repository(repository).await.unwrap();
    let held = PullRequestSnapshotManifest {
        key: PullRequestSnapshotKey { provider_repository_id: id.as_str().to_owned(), number: 7 },
        provider_account_id: account,
        head_oid: HEAD.to_owned(),
        base_oid: Some(BASE.to_owned()),
        pinned_at: 1,
        resources: Vec::new(),
        pinned: false,
        opened_at: 1,
    };
    let key = held.key.clone();
    store.cache_pull_request_snapshot(held).await.unwrap();
    hold_files(store, &key, Vec::new()).await;
    key
}

async fn hold_files(
    store: &SqlStore,
    key: &PullRequestSnapshotKey,
    upserts: Vec<SnapshotUpsert<ProviderChangedFile>>,
) {
    let delta = SnapshotDelta {
        resource: SnapshotResource::FilesAndDiff,
        synced_head: HEAD.to_owned(),
        mark: SnapshotMark { validator: None, cursor: None, server_at: 1 },
        upserts,
        deletes: Vec::new(),
        replace: true,
    };
    store.commit_snapshot_delta(key.clone(), delta, None).await.unwrap();
}

fn changed_file(
    path: &str,
    kind: DiffFileStatus,
    patch: Option<String>,
) -> SnapshotUpsert<ProviderChangedFile> {
    let added = patch.as_ref().map_or(0, |patch| patch.lines().count() as u64 - 1);
    let body = ProviderChangedFile {
        path: path.to_owned(),
        previous_path: None,
        mode_change: None,
        kind,
        additions: Some(added),
        deletions: Some(0),
        binary: None,
        patch,
        blob_oid: None,
        patch_gap: None,
    };
    SnapshotUpsert { id: path.to_owned(), provider_version: None, body }
}

fn added_lines(line: &str, count: usize) -> Option<String> {
    Some(format!("@@ -0,0 +1,{count} @@\n{}", format!("+{line}\n").repeat(count)))
}

fn comment(id: usize, path: &str, side: &str, body: &str) -> SnapshotUpsert<ProviderReviewComment> {
    let body: ProviderReviewComment = serde_json::from_value(json!({
        "id": id.to_string(), "author": {"login": "mira"}, "body": body,
        "createdAt": "2026-12-22T10:00:00Z", "path": path, "line": 1, "side": side,
        "reactions": []
    }))
    .unwrap();
    SnapshotUpsert { id: id.to_string(), provider_version: None, body }
}

struct Reviewed {
    desktop: Desktop,
    directory: tempfile::TempDir,
    phone: DeviceId,
    key: PullRequestSnapshotKey,
    repository: String,
    provider: Arc<ProviderService>,
    github: Arc<GitHub>,
}

async fn reviewed() -> Reviewed {
    reviewed_with(PROVIDED).await
}

async fn reviewed_with(provided: Provided) -> Reviewed {
    let mut connected = None;
    let desktop = desktop_with(|store| {
        let github = Arc::new(GitHub {
            store: Arc::clone(&store),
            provided,
            bodies: Mutex::new(Vec::new()),
            phone: None,
            sent: Mutex::new(Vec::new()),
        });
        let sign_ins: Arc<dyn OAuthCredentialStore> = if provided.read_only {
            store::put_provider_profile(&store, &read_only_profile()).unwrap();
            Arc::new(ReadOnlySignIn)
        } else {
            Arc::new(Credentials)
        };
        let provider = Arc::new(
            ProviderService::with_dependencies(
                Arc::clone(&store),
                Arc::clone(&store),
                Arc::new(Credentials),
                sign_ins,
                Arc::new(Transports(Arc::clone(&github))),
                SpendCaller::ManualRefresh,
            )
            .unwrap(),
        );
        connected = Some((github, Arc::clone(&provider)));
        ProviderEnvironment::with_provider(store, provider)
    });
    let (github, provider) = connected.unwrap();
    let (directory, phone, _run) = phone_with_run(&desktop).await;
    let host = if provided.gitlab { "gitlab.com" } else { "github.com" };
    git2::Repository::open(directory.path())
        .unwrap()
        .remote("origin", &format!("https://{host}/group/project.git"))
        .unwrap();
    let key = hold_pull_request(&desktop.store, &provider, Arc::clone(&github)).await;
    let record = PullRequestRecord {
        remote_pull_request_id: "900".to_owned(),
        number: 7,
        ..crate::record_seed::open_pull_request(
            RecordId::generate().unwrap(),
            RecordId::parse(&key.provider_repository_id).unwrap(),
            CommitOid::parse(HEAD).unwrap(),
        )
    };
    desktop.store.upsert_pull_request(record).await.unwrap();
    let repository = first_repository(&desktop.host, phone).await;
    Reviewed { desktop, directory, phone, key, repository, provider, github }
}

impl Reviewed {
    async fn reply(&self, request: CompanionRequest) -> Result<CompanionReply> {
        let (replies, mut queued) = mpsc::channel(REPLIES);
        self.desktop.host.answer(self.phone, request, replies).await?;
        let reply = queued.recv().await.unwrap();
        assert!(serde_json::to_vec(&reply).unwrap().len() <= MAX_COMPANION_REPLY_BYTES);
        Ok(reply)
    }

    async fn summary(&self) -> CompanionReviewSummary {
        let repository = self.repository.clone();
        match self.reply(CompanionRequest::ReviewSummary { repository, number: 7 }).await {
            Ok(CompanionReply::ReviewSummary { summary }) => summary,
            reply => panic!("no summary: {reply:?}"),
        }
    }

    async fn file_at(&self, head: &str, file: &str, from: u64) -> Result<CompanionFileDiff> {
        let request = CompanionRequest::ReviewFile {
            repository: self.repository.clone(),
            number: 7,
            head: head.to_owned(),
            file: file.to_owned(),
            from,
        };
        match self.reply(request).await? {
            CompanionReply::ReviewFile { file } => Ok(file),
            reply => panic!("no file: {reply:?}"),
        }
    }

    async fn file(&self, file: &str) -> CompanionFileDiff {
        self.file_at(HEAD, file, 0).await.unwrap()
    }
}

#[tokio::test]
async fn a_phone_reads_one_stored_file_of_a_review_in_parts_within_the_reply_limit() {
    let reviewed = reviewed().await;
    let store = &reviewed.desktop.store;
    let long_path = "p".repeat(LONG_PATH_CHARACTERS);
    let (first_twin, second_twin) = (format!("{long_path}a"), format!("{long_path}b"));
    let wide = format!("\u{200b}{}", "q".repeat(LINE_CHARACTERS * 2));
    let mut binary = changed_file("image.png", DiffFileStatus::Modified, None);
    binary.body.binary = Some(true);
    let mut renamed = changed_file("new.txt", DiffFileStatus::Renamed, None);
    renamed.body.previous_path = Some("old.txt".to_owned());
    let files = vec![
        changed_file(
            "long.txt",
            DiffFileStatus::Added,
            added_lines("\"a\"\t\"b\"", LONG_PATCH_LINES),
        ),
        changed_file("wide.txt", DiffFileStatus::Added, added_lines(&wide, 1)),
        changed_file(&first_twin, DiffFileStatus::Added, added_lines("first", 1)),
        changed_file(&second_twin, DiffFileStatus::Added, added_lines("second", 1)),
        changed_file(
            "crlf.txt",
            DiffFileStatus::Modified,
            Some("@@ -1 +1 @@\n-same\r\n+same\r\r\n".to_owned()),
        ),
        changed_file("large.bin", DiffFileStatus::Added, None),
        binary,
        renamed,
    ];
    let file_count = files.len();
    hold_files(store, &reviewed.key, files).await;
    let body = "\"\n".repeat(2_000);
    let comments = (0..MANY_COMMENTS)
        .map(|id| comment(id, "long.txt", if id == 0 { "old" } else { "new" }, &body))
        .collect();
    let delta = SnapshotDelta {
        resource: SnapshotResource::Threads,
        synced_head: HEAD.to_owned(),
        mark: SnapshotMark { validator: None, cursor: None, server_at: 1 },
        upserts: comments,
        deletes: Vec::new(),
        replace: true,
    };
    store.commit_snapshot_delta(reviewed.key.clone(), delta, None).await.unwrap();

    let summary = reviewed.summary().await;
    assert!(!summary.files_loading);
    assert_eq!(summary.files.len(), file_count);
    assert!(!summary.comments.is_empty() && summary.comments.len() < MANY_COMMENTS);

    let mut rows = Vec::new();
    let mut from = Some(0);
    let mut parts = 0;
    while let Some(start) = from {
        let part = reviewed.file_at(HEAD, "long.txt", start).await.unwrap();
        assert_eq!(part.content, CompanionDiffContent::Text);
        if start == 0 {
            assert!(part.comments[0].old_side && !part.comments[1].old_side);
        }
        rows.extend(part.lines);
        from = part.next;
        parts += 1;
    }
    assert!(parts > 1);
    assert_eq!(rows.len(), LONG_PATCH_LINES + 1);
    assert_eq!(rows[0].kind, CompanionDiffLineKind::Hunk);
    assert_eq!(rows[LONG_PATCH_LINES].new, Some(LONG_PATCH_LINES as u32));
    assert_eq!(rows[1].text, "\"a\"\t\"b\"");

    let line = reviewed.file("wide.txt").await.lines.remove(1);
    assert!(line.cut && line.text.starts_with("\\u{200b}q"));
    assert_eq!(line.text.chars().count(), LINE_CHARACTERS);
    let ending = reviewed.file("crlf.txt").await.lines;
    assert_eq!(ending[1].kind, CompanionDiffLineKind::Deletion);
    assert_eq!(ending[1].text, "same");
    assert_eq!(ending[2].kind, CompanionDiffLineKind::Addition);
    assert_eq!(ending[2].text, "same\\u{d}");
    let first = reviewed.file(&first_twin).await;
    let second = reviewed.file(&second_twin).await;
    assert_eq!(first.path, second.path);
    assert_eq!(first.lines[1].text, "first");
    assert_eq!(second.lines[1].text, "second");
    assert_eq!(reviewed.file("large.bin").await.content, CompanionDiffContent::Omitted);
    assert_eq!(reviewed.file("image.png").await.content, CompanionDiffContent::Binary);
    let moved = reviewed.file("new.txt").await;
    assert_eq!(moved.content, CompanionDiffContent::Unchanged);
    assert_eq!(moved.previous_path.as_deref(), Some("old.txt"));

    let unknown = reviewed.file_at(HEAD, "../secret", 0).await;
    refused(unknown.map(drop), CompanionRejection::ReviewUnknown);
    let stale = reviewed.file_at(&"c".repeat(40), "long.txt", 0).await;
    refused(stale.map(drop), CompanionRejection::StateChanged);
    let elsewhere = CompanionRequest::ReviewFile {
        repository: "other".to_owned(),
        number: 7,
        head: HEAD.to_owned(),
        file: "long.txt".to_owned(),
        from: 0,
    };
    refused(reviewed.reply(elsewhere).await.map(drop), CompanionRejection::RepositoryUnknown);
}

#[tokio::test]
async fn a_head_without_its_files_shows_no_diff_and_takes_no_approval() {
    let reviewed = reviewed().await;
    let store = &reviewed.desktop.store;
    let old = changed_file("old.txt", DiffFileStatus::Added, added_lines("old", 1));
    hold_files(store, &reviewed.key, vec![old]).await;
    let moved = "c".repeat(40);
    let mut manifest =
        store.read_pull_request_snapshot(reviewed.key.clone()).await.unwrap().unwrap();
    manifest.head_oid = moved.clone();
    store.cache_pull_request_snapshot(manifest).await.unwrap();

    let summary = reviewed.summary().await;
    assert!(summary.files_loading);
    assert_eq!(summary.head, moved);
    assert!(summary.files.is_empty());
    let diff = reviewed.file_at(&moved, "old.txt", 0).await;
    refused(diff.map(drop), CompanionRejection::FilesNotLoaded);

    let right = CompanionCapability::SubmitReviews;
    allow_companion(store, &reviewed.phone.to_hex(), &[right], true).unwrap();
    let action = approval(reviewed.repository.clone(), &moved);
    refused(
        ask(&reviewed.desktop.host, reviewed.phone, act(1, action)).await,
        CompanionRejection::FilesNotLoaded,
    );
}

#[tokio::test]
async fn a_phone_revoked_while_the_provider_is_read_submits_no_review() {
    let mut connected = None;
    let desktop = desktop_with(|store| {
        let github = Arc::new(GitHub {
            store: Arc::clone(&store),
            provided: PROVIDED,
            bodies: Mutex::new(Vec::new()),
            phone: Some(DeviceId::from_bytes([1; 32]).to_hex()),
            sent: Mutex::new(Vec::new()),
        });
        let provider = Arc::new(
            ProviderService::with_dependencies(
                Arc::clone(&store),
                Arc::clone(&store),
                Arc::new(Credentials),
                Arc::new(Credentials),
                Arc::new(Transports(Arc::clone(&github))),
                SpendCaller::ManualRefresh,
            )
            .unwrap(),
        );
        connected = Some((github, Arc::clone(&provider)));
        ProviderEnvironment::with_provider(store, provider)
    });
    let (github, provider) = connected.unwrap();
    let (repository, phone, _run) = phone_with_run(&desktop).await;
    git2::Repository::open(repository.path())
        .unwrap()
        .remote("origin", "https://github.com/group/project.git")
        .unwrap();
    hold_pull_request(&desktop.store, &provider, Arc::clone(&github)).await;
    let right = CompanionCapability::SubmitReviews;
    allow_companion(&desktop.store, &phone.to_hex(), &[right], true).unwrap();

    let repository = first_repository(&desktop.host, phone).await;
    let action = approval(repository, HEAD);
    refused(ask(&desktop.host, phone, act(1, action)).await, CompanionRejection::NotPaired);
    let sent = github.sent.lock().unwrap();
    assert!(sent.iter().any(|(_, path)| path == PULL_PATH));
    assert!(!sent.iter().any(|(method, path)| method == Method::POST && path == REVIEWS_PATH));
}

#[tokio::test]
async fn closing_a_repository_ends_a_phone_watching_one_of_its_runs() {
    let desktop = desktop();
    let (_repository, phone, run_id) = phone_with_run(&desktop).await;
    let Desktop { session, host, .. } = &desktop;

    let (replies, mut queued) = mpsc::channel(REPLIES);
    let watching = host.answer(phone, CompanionRequest::WatchRun { run_id }, replies);
    let closing = async {
        assert!(matches!(queued.recv().await, Some(CompanionReply::Step { .. })));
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

struct AccountServer {
    listed: mpsc::UnboundedSender<Vec<String>>,
    outage: Mutex<Option<StatusCode>>,
}

fn answered(status: StatusCode) -> ResponseFuture<'static> {
    Box::pin(async move { Ok(HttpResponse { status, headers: HeaderMap::new(), body: vec![] }) })
}

impl HttpTransport for AccountServer {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        if request.url().path() == "/ping" {
            return answered(StatusCode::OK);
        }
        assert_eq!((request.method(), request.url().path()), (&Method::PUT, "/v1/devices/phones"));
        let body = request.body().unwrap().as_bytes().unwrap();
        let body: serde_json::Value = serde_json::from_slice(body).unwrap();
        self.listed.send(serde_json::from_value(body["phones"].clone()).unwrap()).unwrap();
        let outage = self.outage.lock().unwrap().take();
        answered(outage.unwrap_or(StatusCode::NO_CONTENT))
    }
}

struct ComputerKey;

impl KeyVault for ComputerKey {
    fn read(&self) -> Result<Option<Vec<u8>>> {
        Ok(Some(vec![7; 32]))
    }

    fn write(&self, _: &[u8]) -> Result<()> {
        panic!("existing key")
    }
}

#[tokio::test(start_paused = true)]
async fn the_relay_knows_a_phone_only_while_it_is_paired_and_the_account_relay_is_used() {
    let Desktop { _directory, store, session: _session, host } = desktop();
    let use_relay = |relay| {
        update_app_settings(&store, |settings| {
            settings.presence.relay = relay;
            Ok(())
        })
        .unwrap();
    };
    let origin = RelayOrigin::parse("https://relay.example/").unwrap();
    let accounts = OsGitVaneAccountStore::with_keychain(&origin, Arc::<MemoryKeychain>::default());
    let device_id = "00112233-4455-6677-8899-aabbccddeeff".to_owned();
    let token = OAuthSecret::new("fixture-device-token-never-live").unwrap();
    accounts.save(&DeviceCredential { device_id, token }).unwrap();
    let (listed, mut lists) = mpsc::unbounded_channel();
    let server = Arc::new(AccountServer { listed, outage: Mutex::new(None) });
    let client = RelayClient::new(Arc::clone(&server) as Arc<dyn HttpTransport>, origin);
    let account = GitVaneAccountRelay::with_key_vault(client, accounts, Arc::new(ComputerKey));

    let phone = DeviceId::from_bytes([1; 32]);
    let known = vec![phone.to_hex()];
    let phone_comes_and_goes = async {
        let (link, scan) = offer(&host);
        *server.outage.lock().unwrap() = Some(StatusCode::SERVICE_UNAVAILABLE);
        let (answered, ()) = tokio::join!(ask(&host, phone, pair(&link.secret)), async {
            let waited = waiting(&host, &scan).await;
            assert!(lists.try_recv().is_err());
            host.confirm_pairing(&waited.id).await.unwrap();
        });
        answered.unwrap();
        assert_eq!(lists.recv().await.unwrap(), known);
        assert_eq!(lists.recv().await.unwrap(), known);
        use_relay(TeamRelay::Off);
        assert!(lists.recv().await.unwrap().is_empty());
        use_relay(TeamRelay::Account);
        assert_eq!(lists.recv().await.unwrap(), known);
        host.revoke(phone.to_hex()).await.unwrap();
        assert!(lists.recv().await.unwrap().is_empty());
    };
    tokio::select! {
        () = host.keep_phones_registered(Arc::new(account)) => {}
        () = phone_comes_and_goes => {}
    }
}

const OTHERS_COMMENT: &str = "PRRC_others";
const OWN_COMMENT: &str = "PRRC_own";
const NOTES: &str = "notes.txt";

fn review_write(reviewed: &Reviewed, head: &str, write: CompanionWrite) -> CompanionAction {
    CompanionAction::Review(CompanionReviewWrite {
        repository: reviewed.repository.clone(),
        number: 7,
        head: head.to_owned(),
        write,
    })
}

async fn sent(reviewed: &Reviewed, sequence: u64, head: &str, write: CompanionWrite) -> Result<()> {
    let action = review_write(reviewed, head, write);
    ask(&reviewed.desktop.host, reviewed.phone, act(sequence, action)).await
}

fn may_write(reviewed: &Reviewed, capability: CompanionCapability) {
    let device = reviewed.phone.to_hex();
    allow_companion(&reviewed.desktop.store, &device, &[capability], true).unwrap();
}

fn threaded(id: usize, node: &str, own: bool) -> SnapshotUpsert<ProviderReviewComment> {
    let mut held = comment(id, NOTES, "new", "look here");
    held.body.node_id = Some(node.to_owned());
    held.body.thread_id = Some(format!("thread-{id}"));
    held.body.kind = Some(ProviderCommentKind::ReviewThreadComment);
    held.body.viewer_can_reply = Some(true);
    held.body.viewer_can_resolve = Some(true);
    held.body.permissions = Some(ProviderCommentPermissions {
        update: true,
        delete: true,
        did_author: own,
        ..ProviderCommentPermissions::default()
    });
    held
}

async fn hold_comments(
    store: &SqlStore,
    key: &PullRequestSnapshotKey,
    head: &str,
    upserts: Vec<SnapshotUpsert<ProviderReviewComment>>,
) {
    let delta = SnapshotDelta {
        resource: SnapshotResource::Threads,
        synced_head: head.to_owned(),
        mark: SnapshotMark { validator: None, cursor: None, server_at: 1 },
        upserts,
        deletes: Vec::new(),
        replace: true,
    };
    store.commit_snapshot_delta(key.clone(), delta, None).await.unwrap();
}

#[tokio::test]
async fn a_phone_changes_no_comment_of_another_person_and_needs_the_right_to_write() {
    let reviewed = reviewed().await;
    let store = &reviewed.desktop.store;
    let held = vec![threaded(1, OTHERS_COMMENT, false), threaded(2, OWN_COMMENT, true)];
    hold_comments(store, &reviewed.key, HEAD, held).await;

    let summary = reviewed.summary().await;
    let mut flags = summary
        .comments
        .iter()
        .map(|held| (held.id.clone().unwrap(), held.can_edit, held.can_delete, held.can_reply))
        .collect::<Vec<_>>();
    flags.sort();
    let own = (OWN_COMMENT.to_owned(), true, true, true);
    assert_eq!(flags, vec![(OTHERS_COMMENT.to_owned(), false, false, true), own]);

    let edit = |comment: &str| CompanionWrite::Edit {
        comment: comment.to_owned(),
        body: "changed".to_owned(),
    };
    may_write(&reviewed, CompanionCapability::SubmitReviews);
    let unallowed = sent(&reviewed, 1, HEAD, edit(OWN_COMMENT)).await;
    refused(unallowed, CompanionRejection::CapabilityMissing);
    may_write(&reviewed, CompanionCapability::WriteReviews);
    let edited = sent(&reviewed, 2, HEAD, edit(OTHERS_COMMENT)).await;
    refused(edited, CompanionRejection::CommentNotYours);
    let delete = CompanionWrite::Delete { comment: OTHERS_COMMENT.to_owned() };
    refused(sent(&reviewed, 3, HEAD, delete).await, CompanionRejection::CommentNotYours);
    let moved = sent(&reviewed, 4, &"c".repeat(40), edit(OWN_COMMENT)).await;
    refused(moved, CompanionRejection::StateChanged);
    let reply = CompanionWrite::Reply { thread: "gone".to_owned(), body: "yes".to_owned() };
    refused(sent(&reviewed, 5, HEAD, reply).await, CompanionRejection::StateChanged);
}

async fn committed_head(reviewed: &Reviewed) -> String {
    let store = &reviewed.desktop.store;
    let repository = git2::Repository::open(reviewed.directory.path()).unwrap();
    let author = git2::Signature::now("a", "a@example.com").unwrap();
    let commit = |content: &str, parents: &[&git2::Commit<'_>]| {
        let mut tree = repository.treebuilder(None).unwrap();
        let blob = repository.blob(content.as_bytes()).unwrap();
        tree.insert(NOTES, blob, i32::from(git2::FileMode::Blob)).unwrap();
        let tree = repository.find_tree(tree.write().unwrap()).unwrap();
        repository.commit(None, &author, &author, "notes", &tree, parents).unwrap()
    };
    let base = commit("", &[]);
    let head = commit("one\ntwo\n", &[&repository.find_commit(base).unwrap()]).to_string();

    let mut manifest =
        store.read_pull_request_snapshot(reviewed.key.clone()).await.unwrap().unwrap();
    manifest.head_oid = head.clone();
    manifest.base_oid = Some(base.to_string());
    store.cache_pull_request_snapshot(manifest).await.unwrap();
    let delta = SnapshotDelta {
        resource: SnapshotResource::FilesAndDiff,
        synced_head: head.clone(),
        mark: SnapshotMark { validator: None, cursor: None, server_at: 2 },
        upserts: vec![changed_file(NOTES, DiffFileStatus::Modified, added_lines("x", 2))],
        deletes: Vec::new(),
        replace: true,
    };
    store.commit_snapshot_delta(reviewed.key.clone(), delta, None).await.unwrap();

    let common = repository.path().canonicalize().unwrap();
    let id = RecordId::parse(&reviewed.key.provider_repository_id).unwrap();
    let provider = store.find_provider_repository(id).await.unwrap().unwrap();
    let directory = LocalDirectoryPath::parse(common.to_str().unwrap()).unwrap();
    let known = store.find_repository_by_canonical_git_dir(directory.clone()).await.unwrap();
    let local = known.unwrap_or_else(|| RepositoryRecord {
        id: RecordId::generate().unwrap(),
        canonical_git_dir: directory,
        display_name: "project".to_owned(),
        last_opened_at: 1,
        pinned_rank: None,
    });
    store.relink_repository_provider_link(local, provider, 1).await.unwrap();
    head
}

#[tokio::test]
async fn a_pending_comment_sent_twice_is_held_once_in_the_computers_draft() {
    let reviewed = reviewed().await;
    may_write(&reviewed, CompanionCapability::WriteReviews);
    let head = committed_head(&reviewed).await;
    let add = |line| CompanionWrite::AddDraft {
        anchor: CompanionAnchor { path: NOTES.to_owned(), old_side: false, line, start: None },
        body: "why two?".to_owned(),
    };

    let outside = sent(&reviewed, 1, &head, add(9)).await;
    refused(outside, CompanionRejection::MalformedRequest);
    sent(&reviewed, 2, &head, add(2)).await.unwrap();
    let again = sent(&reviewed, 2, &head, add(2)).await;
    refused(again, CompanionRejection::ActionReplayed);

    let draft = reviewed.summary().await.writing.unwrap().draft.unwrap();
    assert_eq!((draft.comment_count, draft.head.as_str()), (1, head.as_str()));
    let held = &draft.comments[0];
    assert_eq!((held.anchor.line, held.body.as_str(), held.editable), (2, "why two?", true));

    let submit = |revision| CompanionWrite::Submit {
        verdict: CompanionVerdict::Comment,
        body: String::new(),
        revision,
        merge_shown: false,
    };
    let stale = sent(&reviewed, 3, &head, submit(Some("seen-before".to_owned()))).await;
    refused(stale, CompanionRejection::StateChanged);
    let unseen = sent(&reviewed, 4, &head, submit(None)).await;
    refused(unseen, CompanionRejection::StateChanged);

    let remove = |revision: &str| CompanionWrite::RemoveDraft {
        comment: held.id.clone(),
        revision: revision.to_owned(),
    };
    let edit = CompanionWrite::EditDraft {
        comment: held.id.clone(),
        body: "over a newer edit".to_owned(),
        revision: "seen-before".to_owned(),
    };
    refused(sent(&reviewed, 5, &head, edit).await, CompanionRejection::StateChanged);
    let unseen = sent(&reviewed, 6, &head, remove("seen-before")).await;
    refused(unseen, CompanionRejection::StateChanged);
    sent(&reviewed, 7, &head, remove(&draft.revision)).await.unwrap();
    let emptied = reviewed.summary().await.writing.unwrap().draft.unwrap();
    assert_eq!(emptied.comment_count, 0);
}

#[tokio::test]
async fn a_verdict_and_a_comment_review_each_need_their_own_right() {
    let reviewed = reviewed().await;
    let submit = |verdict| CompanionWrite::Submit {
        verdict,
        body: String::new(),
        revision: None,
        merge_shown: false,
    };

    may_write(&reviewed, CompanionCapability::WriteReviews);
    let approved = sent(&reviewed, 1, HEAD, submit(CompanionVerdict::Approve)).await;
    refused(approved, CompanionRejection::CapabilityMissing);
    let empty = sent(&reviewed, 2, HEAD, submit(CompanionVerdict::Comment)).await;
    refused(empty, CompanionRejection::MalformedRequest);
}

#[tokio::test]
async fn a_right_to_approve_alone_does_not_send_pending_comments() {
    let reviewed = reviewed().await;
    may_write(&reviewed, CompanionCapability::WriteReviews);
    let head = committed_head(&reviewed).await;
    let add = CompanionWrite::AddDraft {
        anchor: CompanionAnchor { path: NOTES.to_owned(), old_side: false, line: 1, start: None },
        body: "why?".to_owned(),
    };
    sent(&reviewed, 1, &head, add).await.unwrap();
    let revision = reviewed.summary().await.writing.unwrap().draft.unwrap().revision;
    let device = reviewed.phone.to_hex();
    let store = &reviewed.desktop.store;
    allow_companion(store, &device, &[CompanionCapability::WriteReviews], false).unwrap();
    may_write(&reviewed, CompanionCapability::SubmitReviews);

    let approve = CompanionWrite::Submit {
        verdict: CompanionVerdict::Approve,
        body: String::new(),
        revision: Some(revision),
        merge_shown: false,
    };
    let unallowed = sent(&reviewed, 2, &head, approve).await;
    refused(unallowed, CompanionRejection::CapabilityMissing);
    let unseen = CompanionWrite::Submit {
        verdict: CompanionVerdict::Approve,
        body: String::new(),
        revision: None,
        merge_shown: false,
    };
    refused(sent(&reviewed, 3, &head, unseen).await, CompanionRejection::CapabilityMissing);
    assert_eq!(reviewed.summary().await.writing.unwrap().draft, None);
    may_write(&reviewed, CompanionCapability::WriteReviews);
    let draft = reviewed.summary().await.writing.unwrap().draft.unwrap();
    assert_eq!((draft.locked, draft.comment_count), (false, 1));
}

#[tokio::test]
async fn comments_written_on_an_older_commit_are_marked_and_not_submitted() {
    let reviewed = reviewed().await;
    may_write(&reviewed, CompanionCapability::WriteReviews);
    let head = committed_head(&reviewed).await;
    let add = CompanionWrite::AddDraft {
        anchor: CompanionAnchor { path: NOTES.to_owned(), old_side: false, line: 1, start: None },
        body: "why?".to_owned(),
    };
    sent(&reviewed, 1, &head, add).await.unwrap();
    let store = &reviewed.desktop.store;
    let repository = RecordId::parse(&reviewed.key.provider_repository_id).unwrap();
    let held = store.find_pull_request_by_provider_repository_and_number(repository, 7).await;
    let record = held.unwrap().unwrap().id;
    for moved in ["c".repeat(40), head.clone()] {
        let oid = CommitOid::parse(&moved).unwrap();
        store.advance_pull_request_head(record.clone(), oid, 5).await.unwrap();
    }

    let draft = reviewed.summary().await.writing.unwrap().draft.unwrap();
    assert!(draft.comments[0].outdated);
    let submit = CompanionWrite::Submit {
        verdict: CompanionVerdict::Comment,
        body: String::new(),
        revision: Some(draft.revision),
        merge_shown: false,
    };
    refused(sent(&reviewed, 2, &head, submit).await, CompanionRejection::DraftOutdated);
}

async fn pending_comment(reviewed: &Reviewed) -> (String, ReviewDraftDto) {
    may_write(reviewed, CompanionCapability::WriteReviews);
    let head = committed_head(reviewed).await;
    let add = CompanionWrite::AddDraft {
        anchor: CompanionAnchor { path: NOTES.to_owned(), old_side: false, line: 1, start: None },
        body: "why?".to_owned(),
    };
    sent(reviewed, 1, &head, add).await.unwrap();
    let store = &reviewed.desktop.store;
    let repository = RecordId::parse(&reviewed.key.provider_repository_id).unwrap();
    let held = store.find_pull_request_by_provider_repository_and_number(repository, 7).await;
    let record = held.unwrap().unwrap().id;
    let draft = load_review_draft_impl(store, record.as_str()).await.unwrap().unwrap();
    (head, draft)
}

fn submit_of(verdict: CompanionVerdict, revision: Option<String>) -> CompanionWrite {
    CompanionWrite::Submit { verdict, body: String::new(), revision, merge_shown: false }
}

#[tokio::test]
async fn an_empty_draft_that_is_locked_takes_no_approval() {
    let reviewed = reviewed().await;
    let (head, draft) = pending_comment(&reviewed).await;
    may_write(&reviewed, CompanionCapability::SubmitReviews);
    let comment = draft.comments[0].id.clone();
    let remove = CompanionWrite::RemoveDraft { comment, revision: draft.revision };
    sent(&reviewed, 2, &head, remove).await.unwrap();
    let id = RecordId::parse(&draft.id).unwrap();
    let store = &reviewed.desktop.store;
    store
        .transition_review_draft_state(id, OutboxState::Queued, OutboxState::Sending, 5)
        .await
        .unwrap();

    let approve = submit_of(CompanionVerdict::Approve, None);
    refused(sent(&reviewed, 3, &head, approve).await, CompanionRejection::DraftLocked);
}

#[tokio::test]
async fn a_comment_too_long_to_show_whole_is_not_submitted_from_the_phone() {
    let reviewed = reviewed().await;
    let (head, draft) = pending_comment(&reviewed).await;
    let store = &reviewed.desktop.store;
    let place = DraftPlace {
        pull_request_id: draft.pull_request_id.clone(),
        local_repository_id: draft.local_repository_id.clone(),
        repo_path: String::new(),
        base_oid: None,
        head_oid: head.clone(),
        anchor_base: AnchorBase::Draft,
    };
    let change = DraftChange::Replace {
        id: draft.comments[0].id.clone(),
        body: "a".repeat(TOO_LONG_TO_SHOW),
        revision: None,
    };
    change_review_draft_impl(store, &SystemClock, place, change).await.unwrap();

    let shown = reviewed.summary().await.writing.unwrap().draft.unwrap();
    assert!(shown.comments[0].cut);
    let submit = submit_of(CompanionVerdict::Comment, Some(shown.revision));
    refused(sent(&reviewed, 2, &head, submit).await, CompanionRejection::DraftUnshown);
}

#[tokio::test]
async fn a_draft_that_changes_after_it_was_saved_for_submission_is_not_sent() {
    let reviewed = reviewed().await;
    let (_, draft) = pending_comment(&reviewed).await;
    let Desktop { store, session, .. } = &reviewed.desktop;
    let (late, pull_request) = (Arc::clone(store), draft.pull_request_id.clone());
    let comment = draft.comments[0].id.clone();
    let admit = move || {
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
                let held = load_review_draft_impl(&late, &pull_request).await.unwrap().unwrap();
                let revision = &held.revision;
                remove_review_draft_comment_impl(
                    &late,
                    &SystemClock,
                    &pull_request,
                    &comment,
                    revision,
                )
                .await
                .unwrap();
            });
        })
        .join()
        .unwrap();
        Ok(())
    };
    let account = reviewed.provider.accounts().await.unwrap().accounts.remove(0);
    let submission = DraftSubmission {
        path: reviewed.directory.path().to_path_buf(),
        draft,
        verdict: ReviewDraftVerdictDto::Commented,
        body: String::new(),
        repository: ProviderRepository {
            connection_id: account.connection_id,
            remote_id: "42".to_owned(),
            full_path: "group/project".to_owned(),
            web_url: "https://github.com/group/project".to_owned(),
            can_write: true,
        },
        number: 7,
        on_file: Vec::new(),
    };

    let outcome = submit_review_draft_for_checkout(
        session,
        Arc::clone(store),
        Arc::clone(&reviewed.provider),
        submission,
        admit,
    )
    .await;

    let reason = outcome.err().map(|error| error.to_string());
    let conflict = store::REVIEW_DRAFT_REVISION_CONFLICT;
    assert!(reason.as_ref().is_some_and(|reason| reason.contains(conflict)), "{reason:?}");
}

#[tokio::test]
async fn an_action_left_open_by_an_earlier_run_of_the_computer_is_reported_unknown() {
    let reviewed = reviewed().await;
    may_write(&reviewed, CompanionCapability::WriteReviews);
    let device = reviewed.phone.to_hex();
    let store = &reviewed.desktop.store;
    let left = CompanionActionRecord {
        device: device.clone(),
        fingerprint: reviewed.phone.fingerprint(),
        name: "phone".to_owned(),
        sequence: 1,
        capability: CompanionCapability::WriteReviews,
        approve: None,
        target: "left open".to_owned(),
        at_ms: 1,
        outcome: CompanionOutcome::Started,
    };
    store::begin_companion_action(store, &left).unwrap();
    let running = CompanionActionRecord {
        sequence: 2,
        target: "still running".to_owned(),
        at_ms: now_ms().unwrap(),
        ..left.clone()
    };
    store::begin_companion_action(store, &running).unwrap();

    let CompanionReply::Actions { actions, .. } =
        reviewed.reply(CompanionRequest::Actions).await.unwrap()
    else {
        panic!("no actions");
    };
    let held = actions.iter().find(|action| action.sequence == 1).unwrap();
    let code = "companion_outcome_unknown".to_owned();
    assert_eq!(held.outcome, CompanionOutcome::Failed { code });
    let open = actions.iter().find(|action| action.sequence == 2).unwrap();
    assert_eq!(open.outcome, CompanionOutcome::Started);

    let done = CompanionActionRecord { outcome: CompanionOutcome::Done, ..running };
    store::finish_companion_action(store, &done).unwrap();
    let code = "companion_outcome_unknown".to_owned();
    let late = CompanionActionRecord { outcome: CompanionOutcome::Failed { code }, ..done };
    let kept = store::settle_companion_action(store, &late).unwrap();
    assert_eq!(kept.outcome, CompanionOutcome::Done);
}

async fn changed(
    reviewed: &Reviewed,
    sequence: u64,
    head: &str,
    change: CompanionChange,
) -> Result<()> {
    let action = CompanionAction::PullRequest(CompanionPullRequestWrite {
        repository: reviewed.repository.clone(),
        number: 7,
        head: head.to_owned(),
        change,
    });
    ask(&reviewed.desktop.host, reviewed.phone, act(sequence, action)).await
}

fn provider_writes(reviewed: &Reviewed) -> Vec<serde_json::Value> {
    assert!(!reviewed.github.sent.lock().unwrap().is_empty());
    let bodies = reviewed.github.bodies.lock().unwrap();
    bodies
        .iter()
        .filter(|(path, body)| {
            path != "/graphql"
                || body["query"].as_str().unwrap().trim_start().starts_with("mutation")
        })
        .map(|(_, body)| body.clone())
        .collect()
}

fn merge_into(target_branch: &str) -> CompanionChange {
    let target_branch = target_branch.to_owned();
    CompanionChange::Merge { method: ProviderMergeMethod::Merge, target_branch }
}

async fn shown(reviewed: &Reviewed) -> CompanionPullRequest {
    let repository = reviewed.repository.clone();
    let request = CompanionRequest::PullRequest { repository, number: 7 };
    match reviewed.reply(request).await {
        Ok(CompanionReply::PullRequest { pull_request }) => pull_request,
        reply => panic!("no pull request: {reply:?}"),
    }
}

async fn merge_refused(provided: Provided, target: &str, reason: CompanionRejection) {
    let reviewed = reviewed_with(provided).await;
    may_write(&reviewed, CompanionCapability::MergePullRequests);
    let outcome = changed(&reviewed, 1, HEAD, merge_into(target)).await;
    refused(outcome, reason);
    assert_eq!(provider_writes(&reviewed), Vec::<serde_json::Value>::new());
}

#[tokio::test]
async fn a_merge_needs_its_own_right() {
    let reviewed = reviewed().await;
    may_write(&reviewed, CompanionCapability::ManagePullRequests);
    let unallowed = changed(&reviewed, 1, HEAD, merge_into("main")).await;
    refused(unallowed, CompanionRejection::CapabilityMissing);
    assert_eq!(provider_writes(&reviewed), Vec::<serde_json::Value>::new());
}

#[tokio::test]
async fn a_merge_goes_once_with_the_head_the_phone_showed() {
    let reviewed = reviewed().await;
    may_write(&reviewed, CompanionCapability::MergePullRequests);
    let pull = shown(&reviewed).await;
    assert_eq!((pull.checks_green, pull.merge_blocker), (true, None));
    assert_eq!((pull.source_branch.as_str(), pull.target_branch.as_str()), ("topic", "main"));
    changed(&reviewed, 2, HEAD, merge_into("main")).await.unwrap();
    let again = changed(&reviewed, 2, HEAD, merge_into("main")).await;
    refused(again, CompanionRejection::ActionReplayed);
    assert_eq!(provider_writes(&reviewed), [json!({"merge_method": "merge", "sha": HEAD})]);
}

#[tokio::test]
async fn a_merge_is_refused_unless_every_check_of_the_target_passed() {
    for check_run in [Some(("completed", Some("failure"))), Some(("in_progress", None)), None] {
        let provided = Provided { check_run, ..PROVIDED };
        merge_refused(provided, "main", CompanionRejection::ChecksNotGreen).await;
    }
    let only_in_the_fork = Provided { fork: true, ..PROVIDED };
    merge_refused(only_in_the_fork, "main", CompanionRejection::ChecksNotGreen).await;
}

#[tokio::test]
async fn a_merge_is_refused_when_the_head_the_target_or_the_loaded_files_differ() {
    let moved = Provided { head: "cccccccccccccccccccccccccccccccccccccccc", ..PROVIDED };
    merge_refused(moved, "main", CompanionRejection::StateChanged).await;
    merge_refused(PROVIDED, "release", CompanionRejection::StateChanged).await;
    let rebased = Provided { base: "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee", ..PROVIDED };
    merge_refused(rebased, "main", CompanionRejection::FilesNotLoaded).await;
}

#[tokio::test]
async fn a_right_taken_back_while_the_provider_is_read_stops_the_merge() {
    let provided = Provided { takes_merge_right: true, ..PROVIDED };
    merge_refused(provided, "main", CompanionRejection::CapabilityMissing).await;
}

#[tokio::test]
async fn a_scheduled_merge_takes_no_change_that_could_start_it() {
    let reviewed = reviewed_with(Provided { auto_merge: true, ..PROVIDED }).await;
    may_write(&reviewed, CompanionCapability::ManagePullRequests);
    let changes = [
        CompanionChange::RerunFailed,
        CompanionChange::SetDraft { draft: false },
        CompanionChange::AddReviewer { login: "mira".to_owned() },
        CompanionChange::RemoveReviewer { login: "mira".to_owned() },
        CompanionChange::AddLabel { label: "bug".to_owned() },
        CompanionChange::RemoveLabel { label: "bug".to_owned() },
    ];
    for (sequence, change) in (1..).zip(changes) {
        let outcome = changed(&reviewed, sequence, HEAD, change).await;
        refused(outcome, CompanionRejection::AutoMergeOn);
    }
    assert_eq!(provider_writes(&reviewed), Vec::<serde_json::Value>::new());
}

#[tokio::test]
async fn a_label_change_sent_twice_reaches_the_provider_once() {
    let reviewed = reviewed().await;
    let add = || CompanionChange::AddLabel { label: "bug".to_owned() };
    let unallowed = changed(&reviewed, 1, HEAD, add()).await;
    refused(unallowed, CompanionRejection::CapabilityMissing);
    may_write(&reviewed, CompanionCapability::ManagePullRequests);
    changed(&reviewed, 2, HEAD, add()).await.unwrap();
    let again = changed(&reviewed, 2, HEAD, add()).await;
    refused(again, CompanionRejection::ActionReplayed);
    assert_eq!(provider_writes(&reviewed), [json!({"labels": ["bug"]})]);
}

#[tokio::test]
async fn a_phone_merges_nothing_while_a_workflow_run_of_the_head_has_not_passed() {
    for run in [("completed", Some("action_required")), ("queued", None)] {
        let provided = Provided { workflow_run: Some(run), ..PROVIDED };
        merge_refused(provided, "main", CompanionRejection::ChecksNotGreen).await;
    }
    let provided = Provided { workflow_run: Some(("completed", Some("skipped"))), ..PROVIDED };
    let reviewed = reviewed_with(provided).await;
    assert!(shown(&reviewed).await.checks_green);
}

#[tokio::test]
async fn a_phone_resolves_no_thread_while_a_merge_is_scheduled() {
    let reviewed = reviewed_with(Provided { auto_merge: true, ..PROVIDED }).await;
    let held = vec![threaded(2, OWN_COMMENT, true)];
    hold_comments(&reviewed.desktop.store, &reviewed.key, HEAD, held).await;
    may_write(&reviewed, CompanionCapability::WriteReviews);
    let resolve = CompanionWrite::Resolve { thread: "thread-2".to_owned(), resolved: true };
    refused(sent(&reviewed, 1, HEAD, resolve).await, CompanionRejection::AutoMergeOn);
    assert_eq!(provider_writes(&reviewed), Vec::<serde_json::Value>::new());
}

#[tokio::test]
async fn an_approval_that_would_merge_by_itself_needs_the_right_to_merge() {
    let reviewed = reviewed_with(Provided { auto_merge: true, ..PROVIDED }).await;
    may_write(&reviewed, CompanionCapability::SubmitReviews);
    let approve = |merge_shown| CompanionWrite::Submit {
        verdict: CompanionVerdict::Approve,
        body: String::new(),
        revision: None,
        merge_shown,
    };
    refused(sent(&reviewed, 1, HEAD, approve(true)).await, CompanionRejection::CapabilityMissing);

    may_write(&reviewed, CompanionCapability::MergePullRequests);
    refused(sent(&reviewed, 2, HEAD, approve(false)).await, CompanionRejection::AutoMergeOn);
    assert_eq!(provider_writes(&reviewed), Vec::<serde_json::Value>::new());

    sent(&reviewed, 3, HEAD, approve(true)).await.unwrap();
    assert_eq!(provider_writes(&reviewed).len(), 1);
}

#[tokio::test]
async fn an_approval_without_a_scheduled_merge_needs_only_the_right_to_submit() {
    let reviewed = reviewed().await;
    may_write(&reviewed, CompanionCapability::SubmitReviews);
    let approve = submit_of(CompanionVerdict::Approve, None);
    sent(&reviewed, 1, HEAD, approve).await.unwrap();
    assert_eq!(provider_writes(&reviewed).len(), 1);
}

fn issue_change(
    repository: &str,
    tracker: Option<&str>,
    key: &str,
    change: CompanionIssueChange,
) -> CompanionAction {
    CompanionAction::Issue(CompanionIssueWrite {
        repository: repository.to_owned(),
        tracker: tracker.map(str::to_owned),
        key: key.to_owned(),
        change,
    })
}

fn close_issue() -> CompanionIssueChange {
    CompanionIssueChange::Move { id: "close".to_owned() }
}

#[tokio::test]
async fn a_phone_changes_no_issue_without_the_right() {
    let reviewed = reviewed().await;
    may_write(&reviewed, CompanionCapability::ManagePullRequests);
    let comment = CompanionIssueChange::Comment { body: "done".to_owned() };
    let changes = [
        issue_change(&reviewed.repository, None, "#9", close_issue()),
        issue_change(&reviewed.repository, Some("tracker"), "ABC-1", comment),
    ];
    for (sequence, change) in (1..).zip(changes) {
        let outcome = ask(&reviewed.desktop.host, reviewed.phone, act(sequence, change)).await;
        refused(outcome, CompanionRejection::CapabilityMissing);
    }
    assert_eq!(provider_writes(&reviewed), Vec::<serde_json::Value>::new());
}

#[tokio::test]
async fn an_issue_change_sent_twice_reaches_the_provider_once() {
    let reviewed = reviewed().await;
    may_write(&reviewed, CompanionCapability::WriteIssues);
    let close = || issue_change(&reviewed.repository, None, "#9", close_issue());
    ask(&reviewed.desktop.host, reviewed.phone, act(1, close())).await.unwrap();
    let again = ask(&reviewed.desktop.host, reviewed.phone, act(1, close())).await;
    refused(again, CompanionRejection::ActionReplayed);
    assert_eq!(
        provider_writes(&reviewed),
        [json!({"state": "closed", "state_reason": "completed"})]
    );
}

#[tokio::test]
async fn a_phone_reaches_no_issue_of_a_closed_repository_or_an_unlinked_tracker() {
    let reviewed = reviewed().await;
    may_write(&reviewed, CompanionCapability::WriteIssues);
    let host = &reviewed.desktop.host;
    let elsewhere = "0".repeat(64);
    let query = CompanionIssueQuery {
        repository: elsewhere.clone(),
        closed: false,
        mine: false,
        search: String::new(),
        from: 0,
        refresh: true,
    };
    let listed = ask(host, reviewed.phone, CompanionRequest::Issues(query)).await;
    refused(listed, CompanionRejection::RepositoryUnknown);
    let targets = [
        (elsewhere.as_str(), None, "#9", CompanionRejection::RepositoryUnknown),
        (&reviewed.repository, Some("tracker"), "ABC-1", CompanionRejection::IssueUnknown),
    ];
    for (sequence, (repository, tracker, key, reason)) in (1..).zip(targets) {
        let request = CompanionRequest::Issue {
            repository: repository.to_owned(),
            tracker: tracker.map(str::to_owned),
            key: key.to_owned(),
        };
        refused(ask(host, reviewed.phone, request).await, reason);
        let change = issue_change(repository, tracker, key, close_issue());
        refused(ask(host, reviewed.phone, act(sequence, change)).await, reason);
    }
    assert_eq!(provider_writes(&reviewed), Vec::<serde_json::Value>::new());
}

#[tokio::test]
async fn two_inbox_refreshes_in_a_row_sweep_the_accounts_once() {
    let reviewed = reviewed().await;
    let searches = || {
        let bodies = reviewed.github.bodies.lock().unwrap();
        let queries = bodies.iter().filter_map(|(_, body)| body["query"].as_str());
        queries.filter(|query| query.contains("query PullRequestInboxPage")).count()
    };
    let refresh = || CompanionRequest::Inbox { from: 0, refresh: true };
    reviewed.reply(refresh()).await.unwrap();
    let swept = searches();
    assert!(swept > 0);
    reviewed.reply(refresh()).await.unwrap();
    assert_eq!(searches(), swept);
}

#[tokio::test]
async fn an_issue_change_the_provider_refuses_is_not_reported_as_unknown() {
    let reviewed = reviewed_with(Provided { issue_write: IssueAnswer::Refused, ..PROVIDED }).await;
    may_write(&reviewed, CompanionCapability::WriteIssues);
    let close = issue_change(&reviewed.repository, None, "#9", close_issue());
    let outcome = ask(&reviewed.desktop.host, reviewed.phone, act(1, close)).await;
    refused(outcome, CompanionRejection::IssueChangeRefused);
    assert_eq!(provider_writes(&reviewed).len(), 1);
}

#[tokio::test]
async fn an_issue_change_answered_with_the_old_state_is_reported_as_unknown() {
    let reviewed = reviewed_with(Provided { issue_write: IssueAnswer::LeftOpen, ..PROVIDED }).await;
    may_write(&reviewed, CompanionCapability::WriteIssues);
    let close = issue_change(&reviewed.repository, None, "#9", close_issue());
    let outcome = ask(&reviewed.desktop.host, reviewed.phone, act(1, close)).await;
    refused(outcome, CompanionRejection::OutcomeUnknown);
    assert_eq!(provider_writes(&reviewed).len(), 1);
}

const MORE_THAN_A_PAGE: usize = 55;
const PAGE: usize = 50;
const KEPT: &str = "kept.txt";
const UNTRACKED: &str = "untracked.txt";

fn committed(repository: &git2::Repository, content: &str) -> String {
    let author = git2::Signature::now("a", "a@example.com").unwrap();
    let parent = repository.head().ok().map(|head| head.peel_to_commit().unwrap());
    let mut tree = repository.treebuilder(None).unwrap();
    let blob = repository.blob(content.as_bytes()).unwrap();
    tree.insert(KEPT, blob, i32::from(git2::FileMode::Blob)).unwrap();
    let tree = repository.find_tree(tree.write().unwrap()).unwrap();
    let parents = parent.iter().collect::<Vec<_>>();
    repository.commit(Some("HEAD"), &author, &author, content, &tree, &parents).unwrap().to_string()
}

async fn replied(
    host: &CompanionHost,
    device: DeviceId,
    request: CompanionRequest,
) -> Result<CompanionReply> {
    let (replies, mut queued) = mpsc::channel(REPLIES);
    host.answer(device, request, replies).await?;
    Ok(queued.recv().await.unwrap())
}

struct Browsed {
    desktop: Desktop,
    directory: tempfile::TempDir,
    phone: DeviceId,
    repository: String,
}

async fn browsed() -> Browsed {
    let desktop = desktop();
    let (directory, phone, _run) = phone_with_run(&desktop).await;
    let repository = first_repository(&desktop.host, phone).await;
    Browsed { desktop, directory, phone, repository }
}

impl Browsed {
    async fn ask(&self, request: CompanionRequest) -> Result<CompanionReply> {
        replied(&self.desktop.host, self.phone, request).await
    }

    async fn history(
        &self,
        reference: Option<&str>,
        after: Option<CompanionHistoryCursor>,
    ) -> Result<CompanionHistory> {
        let request = CompanionRequest::History {
            repository: self.repository.clone(),
            reference: reference.map(str::to_owned),
            after,
        };
        match self.ask(request).await? {
            CompanionReply::History { history } => Ok(history),
            reply => panic!("no history: {reply:?}"),
        }
    }

    fn file(&self, commit: &str, stash: bool, file: &str) -> CompanionRequest {
        CompanionRequest::ChangeFile {
            repository: self.repository.clone(),
            commit: commit.to_owned(),
            stash,
            file: file.to_owned(),
            from: 0,
        }
    }
}

#[tokio::test]
async fn a_phone_reads_history_page_by_page_and_only_of_references_that_exist() {
    let browsed = browsed().await;
    let repository = git2::Repository::open(browsed.directory.path()).unwrap();
    let written = (0..MORE_THAN_A_PAGE)
        .map(|index| committed(&repository, &format!("commit {index}")))
        .collect::<Vec<_>>();

    let first = browsed.history(None, None).await.unwrap();
    let second = browsed.history(None, first.next.clone()).await.unwrap();

    assert_eq!(first.commits.len(), PAGE);
    assert_eq!(second.commits.len(), MORE_THAN_A_PAGE - PAGE);
    assert!(second.next.is_none());
    let read = first.commits.iter().chain(&second.commits).map(|commit| &commit.id);
    assert_eq!(read.collect::<Vec<_>>(), written.iter().rev().collect::<Vec<_>>());
    for reference in ["refs/heads/none", "HEAD~1", ":/commit"] {
        let asked = browsed.history(Some(reference), None).await.map(drop);
        refused(asked, CompanionRejection::StateChanged);
    }
}

#[tokio::test]
async fn a_phone_reads_only_files_a_commit_or_a_stash_changed() {
    let browsed = browsed().await;
    let mut repository = git2::Repository::open(browsed.directory.path()).unwrap();
    committed(&repository, "one\n");
    let head = committed(&repository, "two\n");
    repository.checkout_head(Some(git2::build::CheckoutBuilder::new().force())).unwrap();
    std::fs::write(browsed.directory.path().join(UNTRACKED), "new\n").unwrap();
    let author = git2::Signature::now("a", "a@example.com").unwrap();
    let stash = repository
        .stash_save(&author, "wip", Some(git2::StashFlags::INCLUDE_UNTRACKED))
        .unwrap()
        .to_string();

    for (commit, stashed, file) in [(&head, false, KEPT), (&stash, true, UNTRACKED)] {
        let reply = browsed.ask(browsed.file(commit, stashed, file)).await.unwrap();
        let CompanionReply::ReviewFile { file } = reply else { panic!("no diff: {reply:?}") };
        assert!(file.lines.iter().any(|line| line.kind == CompanionDiffLineKind::Addition));
    }
    for (commit, stashed, file) in [(&head, false, "../kept.txt"), (&head, true, KEPT)] {
        let asked = browsed.ask(browsed.file(commit, stashed, file)).await.map(drop);
        refused(asked, CompanionRejection::StateChanged);
    }
    let asked = browsed.ask(browsed.file("HEAD", false, KEPT)).await.map(drop);
    refused(asked, CompanionRejection::MalformedRequest);
}

#[tokio::test]
async fn a_repository_that_is_gone_is_answered_as_unknown() {
    let browsed = browsed().await;
    std::fs::remove_dir_all(browsed.directory.path()).unwrap();

    let asked = browsed.history(None, None).await.map(drop);

    refused(asked, CompanionRejection::RepositoryUnknown);
}

const MANY_BRANCHES: usize = 200;
const HANGING: &str = "refs/heads/hang";

#[tokio::test]
async fn a_phone_sees_the_checked_out_branch_first_and_remote_branches_beside_many_local_ones() {
    let browsed = browsed().await;
    let repository = git2::Repository::open(browsed.directory.path()).unwrap();
    let head = git2::Oid::from_str(&committed(&repository, "one\n")).unwrap();
    for index in 0..MANY_BRANCHES {
        repository.reference(&format!("refs/heads/a{index:03}"), head, false, "test").unwrap();
    }
    repository.reference("refs/remotes/origin/main", head, false, "test").unwrap();
    repository.reference("refs/tags/v1", head, false, "test").unwrap();

    let request = CompanionRequest::Refs { repository: browsed.repository.clone() };
    let reply = browsed.ask(request).await.unwrap();

    let CompanionReply::Refs { refs } = reply else { panic!("no references: {reply:?}") };
    assert_eq!(refs.branch_count, MANY_BRANCHES + 2);
    assert!(refs.branches.first().is_some_and(|branch| branch.current));
    assert!(refs.branches.iter().any(|branch| branch.remote));
    assert_eq!(refs.tags, ["v1"]);
    assert!(!refs.tags_more);
}

#[tokio::test]
async fn a_phone_is_told_that_the_computer_left_tags_out_of_its_own_list() {
    let browsed = browsed().await;
    let repository = git2::Repository::open(browsed.directory.path()).unwrap();
    let head = committed(&repository, "one\n");
    let folder = "t".repeat(200);
    let mut packed = String::from("# pack-refs with: sorted\n");
    let mut bytes = 0;
    for index in 0.. {
        if bytes > git_engine::MAX_LIST_TAG_BYTES {
            break;
        }
        let name = format!("{folder}/{folder}/{index:06}");
        bytes += name.len();
        packed.push_str(&format!("{head} refs/tags/{name}\n"));
    }
    std::fs::write(repository.path().join("packed-refs"), packed).unwrap();

    let request = CompanionRequest::Refs { repository: browsed.repository.clone() };
    let reply = browsed.ask(request).await.unwrap();

    let CompanionReply::Refs { refs } = reply else { panic!("no references: {reply:?}") };
    assert!(refs.tags_more);
    assert!(!refs.tags.is_empty() && refs.tags.len() <= refs.tag_count);
}

#[tokio::test]
async fn a_phone_is_told_how_many_names_a_commit_carries() {
    const TAGS: usize = 7;
    let browsed = browsed().await;
    let repository = git2::Repository::open(browsed.directory.path()).unwrap();
    let head = git2::Oid::from_str(&committed(&repository, "one\n")).unwrap();
    for index in 0..TAGS {
        repository.reference(&format!("refs/tags/v{index}"), head, false, "test").unwrap();
    }

    let history = browsed.history(None, None).await.unwrap();

    let commit = history.commits.first().unwrap();
    assert!(commit.names.len() < commit.name_count);
    assert!(commit.name_count > TAGS);
}

fn answer_hanging_read(fifo: &Path) -> bool {
    let opened = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(fifo);
    match opened {
        Ok(_) => true,
        Err(error) if error.raw_os_error() == Some(libc::ENXIO) => false,
        Err(error) => panic!("the pipe cannot be opened: {error}"),
    }
}

struct ReleasedPipe<'fifo>(&'fifo Path);

impl Drop for ReleasedPipe<'_> {
    fn drop(&mut self) {
        let held = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(self.0);
        let _removed = std::fs::remove_file(self.0);
        drop(held);
    }
}

#[tokio::test]
async fn a_hung_read_of_one_repository_holds_no_read_of_another() {
    let browsed = browsed().await;
    let other = tempfile::tempdir().unwrap();
    committed(&git2::Repository::init(other.path()).unwrap(), "one\n");
    browsed.desktop.session.open_repository(other.path().to_path_buf()).await.unwrap();
    let listed = browsed.ask(CompanionRequest::Repositories).await.unwrap();
    let CompanionReply::Repositories { repositories } = listed else { panic!("{listed:?}") };
    let other = repositories.into_iter().find(|held| held.id != browsed.repository).unwrap();
    let fifo = browsed.directory.path().join(".git").join(HANGING);
    assert!(std::process::Command::new("mkfifo").arg(&fifo).status().unwrap().success());

    let _release = ReleasedPipe(&fifo);
    let mut hung = Box::pin(browsed.history(Some(HANGING), None));
    tokio::select! {
        biased;
        _ = &mut hung => panic!("the read did not hang"),
        () = async {
            let request =
                CompanionRequest::History { repository: other.id, reference: None, after: None };
            let reply = browsed.ask(request).await.unwrap();
            assert!(matches!(reply, CompanionReply::History { history } if history.commits.len() == 1));
            while !answer_hanging_read(&fifo) {
                tokio::task::yield_now().await;
            }
        } => {}
    }
}

const WORKED: &str = "worked.txt";
const SIDE: &str = "side";

struct Worked {
    browsed: Browsed,
    repository: git2::Repository,
}

impl Worked {
    fn write(&self, content: &str) {
        std::fs::write(self.browsed.directory.path().join(WORKED), content).unwrap();
    }

    fn stage(&self) {
        let mut index = self.repository.index().unwrap();
        index.add_path(Path::new(WORKED)).unwrap();
        index.write().unwrap();
    }

    fn commit(&self, content: &str) -> git2::Oid {
        self.write(content);
        self.stage();
        let author = git2::Signature::now("a", "a@example.com").unwrap();
        let tree = self.repository.index().unwrap().write_tree().unwrap();
        let tree = self.repository.find_tree(tree).unwrap();
        let parent = self.repository.head().ok().map(|head| head.peel_to_commit().unwrap());
        let parents = parent.iter().collect::<Vec<_>>();
        self.repository.commit(Some("HEAD"), &author, &author, content, &tree, &parents).unwrap()
    }

    fn head(&self) -> git2::Oid {
        self.repository.head().unwrap().target().unwrap()
    }

    fn branch(&self) -> String {
        self.repository.head().unwrap().shorthand().unwrap().to_owned()
    }

    fn allow(&self, capability: CompanionCapability, allowed: bool) {
        let device = self.browsed.phone.to_hex();
        allow_companion(&self.browsed.desktop.store, &device, &[capability], allowed).unwrap();
    }

    async fn workspace(&self) -> CompanionWorkspace {
        let repository = self.browsed.repository.clone();
        match self.browsed.ask(CompanionRequest::Workspace { repository }).await {
            Ok(CompanionReply::Workspace { workspace }) => workspace,
            reply => panic!("no workspace: {reply:?}"),
        }
    }

    async fn run(
        &self,
        sequence: u64,
        head: git2::Oid,
        work: CompanionRepositoryWork,
    ) -> Result<()> {
        let action = CompanionAction::Repository(CompanionRepositoryWrite {
            repository: self.browsed.repository.clone(),
            head: Some(head.to_string()),
            branch: Some(self.branch()),
            work,
        });
        self.browsed.ask(act(sequence, action)).await.map(drop)
    }
}

async fn worked() -> Worked {
    let browsed = browsed().await;
    let repository = git2::Repository::open(browsed.directory.path()).unwrap();
    let mut config = repository.config().unwrap();
    config.set_str("user.name", "a").unwrap();
    config.set_str("user.email", "a@example.com").unwrap();
    config.set_bool("commit.gpgsign", false).unwrap();
    let worked = Worked { browsed, repository };
    worked.commit("one\n");
    worked.allow(CompanionCapability::ChangeRepository, true);
    worked
}

fn commit_of(workspace: &CompanionWorkspace, message: &str) -> CompanionRepositoryWork {
    let seen = workspace.staged_seen.clone();
    CompanionRepositoryWork::Commit { message: message.to_owned(), seen }
}

#[tokio::test]
async fn a_commit_from_the_phone_takes_only_what_the_phone_saw() {
    let worked = worked().await;
    let first = worked.head();
    worked.write("two\n");
    worked.stage();
    let seen = worked.workspace().await;
    worked.write("three\n");
    worked.stage();

    let changed = worked.run(1, first, commit_of(&seen, "stale")).await;
    refused(changed, CompanionRejection::StateChanged);
    let seen = worked.workspace().await;
    for (sequence, message) in [(2, " \n".to_owned()), (3, "m".repeat(4_001))] {
        let unfit = worked.run(sequence, first, commit_of(&seen, &message)).await;
        refused(unfit, CompanionRejection::MessageInvalid);
    }
    let moved = worked.run(4, git2::Oid::from_str(HEAD).unwrap(), commit_of(&seen, "moved")).await;
    refused(moved, CompanionRejection::StateChanged);

    assert_eq!(worked.head(), first);
    worked.run(5, first, commit_of(&seen, "kept")).await.unwrap();
    assert_ne!(worked.head(), first);
}

#[tokio::test]
async fn one_commit_sequence_from_the_phone_runs_once() {
    let worked = worked().await;
    let first = worked.head();
    worked.write("two\n");
    worked.stage();
    let seen = worked.workspace().await;
    worked.run(1, first, commit_of(&seen, "once")).await.unwrap();
    let committed = worked.head();

    let again = worked.run(1, first, commit_of(&seen, "once")).await;

    refused(again, CompanionRejection::ActionReplayed);
    assert_eq!(worked.head(), committed);
}

#[tokio::test]
async fn a_right_the_phone_lacks_changes_nothing() {
    let worked = worked().await;
    let first = worked.head();
    worked.write("two\n");
    let seen = worked.workspace().await;
    let stage = CompanionRepositoryWork::Stage { file: None, seen: seen.files_seen.clone() };

    let fetched = worked.run(1, first, CompanionRepositoryWork::Fetch).await;
    refused(fetched, CompanionRejection::CapabilityMissing);
    worked.allow(CompanionCapability::ChangeRepository, false);
    let staged = worked.run(2, first, stage).await;

    refused(staged, CompanionRejection::CapabilityMissing);
    assert!(worked.workspace().await.files.iter().all(|file| !file.staged));
}

#[tokio::test]
async fn a_switch_over_local_changes_waits_for_the_choice_of_the_phone() {
    let worked = worked().await;
    let main = worked.branch();
    let start = worked.repository.find_commit(worked.head()).unwrap();
    worked.repository.branch(SIDE, &start, false).unwrap();
    let first = worked.commit("two\n");
    worked.write("local\n");
    let switch = |choice| CompanionRepositoryWork::SwitchBranch {
        target: format!("refs/heads/{SIDE}"),
        choice,
    };

    let blocked = worked.run(1, first, switch(None)).await;
    assert!(matches!(
        blocked,
        Err(Error::Companion {
            reason: CompanionRejection::SwitchBlocked | CompanionRejection::SwitchBlockedCanCarry
        })
    ));
    assert_eq!(worked.branch(), main);

    worked.run(2, first, switch(Some(CompanionSwitchChoice::Stash))).await.unwrap();
    assert_eq!(worked.branch(), SIDE);
}

#[tokio::test]
async fn a_push_the_remote_rejects_is_not_forced() {
    let worked = worked().await;
    let branch = worked.branch();
    let base = worked.repository.find_commit(worked.head()).unwrap();
    let remote_directory = tempfile::tempdir().unwrap();
    let bare = git2::Repository::init_bare(remote_directory.path()).unwrap();
    let url = remote_directory.path().to_str().unwrap();
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    let mut origin = worked.repository.remote("origin", url).unwrap();
    origin.push(&[refspec], None).unwrap();
    let mut config = worked.repository.config().unwrap();
    config.set_str(&format!("branch.{branch}.remote"), "origin").unwrap();
    config.set_str(&format!("branch.{branch}.merge"), &format!("refs/heads/{branch}")).unwrap();
    let author = git2::Signature::now("b", "b@example.com").unwrap();
    let held = bare.find_commit(base.id()).unwrap();
    let theirs = bare
        .commit(
            Some(&format!("refs/heads/{branch}")),
            &author,
            &author,
            "theirs",
            &held.tree().unwrap(),
            &[&held],
        )
        .unwrap();
    let ours = worked.commit("two\n");
    worked.allow(CompanionCapability::SyncRepository, true);

    let seen = worked.workspace().await.push_target.unwrap().seen;
    let push = CompanionRepositoryWork::Push { publish: false, seen };

    let pushed = worked.run(1, ours, push).await;

    refused(pushed, CompanionRejection::PushRefused);
    assert_eq!(bare.refname_to_id(&format!("refs/heads/{branch}")).unwrap(), theirs);
}

fn bare_origin(worked: &Worked) -> (tempfile::TempDir, git2::Repository) {
    let directory = tempfile::tempdir().unwrap();
    let bare = git2::Repository::init_bare(directory.path()).unwrap();
    worked.repository.remote("origin", directory.path().to_str().unwrap()).unwrap();
    (directory, bare)
}

#[tokio::test]
async fn a_push_goes_only_where_the_phone_saw_it_would_go() {
    let worked = worked().await;
    let branch = worked.branch();
    let base = worked.head();
    let (_directory, bare) = bare_origin(&worked);
    let head = format!("refs/heads/{branch}");
    let elsewhere = "refs/heads/elsewhere";
    let refspecs = [format!("{head}:{head}"), format!("{head}:{elsewhere}")];
    worked.repository.find_remote("origin").unwrap().push(&refspecs, None).unwrap();
    let mut config = worked.repository.config().unwrap();
    config.set_str("push.default", "upstream").unwrap();
    config.set_str(&format!("branch.{branch}.remote"), "origin").unwrap();
    config.set_str(&format!("branch.{branch}.merge"), &head).unwrap();
    let ours = worked.commit("two\n");
    worked.allow(CompanionCapability::SyncRepository, true);
    let shown = worked.workspace().await.push_target.unwrap();
    assert_eq!((shown.remote.as_str(), shown.branch.as_str()), ("origin", branch.as_str()));

    config.set_str(&format!("branch.{branch}.merge"), elsewhere).unwrap();
    let push = CompanionRepositoryWork::Push { publish: false, seen: shown.seen };
    let pushed = worked.run(1, ours, push).await;

    refused(pushed, CompanionRejection::StateChanged);
    assert_eq!(bare.refname_to_id(&head).unwrap(), base);
    assert_eq!(bare.refname_to_id(elsewhere).unwrap(), base);
}

#[tokio::test]
async fn a_first_push_sets_the_upstream_and_a_local_remote_is_pulled_on_the_computer() {
    let worked = worked().await;
    let branch = worked.branch();
    let ours = worked.head();
    let (_directory, bare) = bare_origin(&worked);
    let head = format!("refs/heads/{branch}");
    worked.allow(CompanionCapability::SyncRepository, true);
    let seen = worked.workspace().await.push_target.unwrap().seen;

    let publish = CompanionRepositoryWork::Push { publish: true, seen };
    worked.run(1, ours, publish).await.unwrap();

    assert_eq!(bare.refname_to_id(&head).unwrap(), ours);
    assert_eq!(noted(&worked, 1), CompanionOutcome::Done);
    assert_eq!(worked.workspace().await.upstream, Some(format!("origin/{branch}")));

    let pulled = worked.run(2, ours, CompanionRepositoryWork::Pull).await;

    refused(pulled, CompanionRejection::RemoteNeedsComputer);
    assert_eq!(worked.head(), ours);
}

#[tokio::test]
async fn a_right_withdrawn_before_the_effect_changes_nothing() {
    let worked = worked().await;
    let first = worked.head();
    worked.write("two\n");
    let seen = worked.workspace().await.files_seen;
    let stage = CompanionRepositoryWork::Stage { file: None, seen };
    let (release, held) = std::sync::mpsc::channel::<()>();
    let desktop = &worked.browsed.desktop;
    let (entered, inside) = tokio::sync::oneshot::channel::<()>();
    let occupied = desktop.session.mutate_checked(
        worked.browsed.directory.path().to_path_buf(),
        MutationOperation::StagePathspec { paths: vec![String::new()], force: false },
        None,
        move || {
            entered.send(()).unwrap();
            held.recv().unwrap();
            Err(Error::Validation { reason: "only holds the repository".to_owned() })
        },
    );
    let phone = async {
        inside.await.unwrap();
        worked.run(1, first, stage).await
    };
    let withdrawn = async {
        while store::list_companion_actions(&desktop.store, None).unwrap().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        worked.allow(CompanionCapability::ChangeRepository, false);
        release.send(()).unwrap();
    };

    let (occupied, staged, ()) = tokio::join!(occupied, phone, withdrawn);

    assert!(occupied.is_err());
    refused(staged, CompanionRejection::CapabilityMissing);
    assert!(
        worked
            .repository
            .statuses(None)
            .unwrap()
            .iter()
            .all(|entry| { !entry.status().is_index_modified() })
    );
}

fn noted(worked: &Worked, sequence: u64) -> CompanionOutcome {
    let actions = store::list_companion_actions(&worked.browsed.desktop.store, None).unwrap();
    actions.into_iter().find(|action| action.sequence == sequence).unwrap().outcome
}

fn switch_to(branch: &str, choice: Option<CompanionSwitchChoice>) -> CompanionRepositoryWork {
    let target = format!("refs/heads/{branch}");
    CompanionRepositoryWork::SwitchBranch { target, choice }
}

fn leave_for_later(worked: &Worked, branch: &str) {
    let request = SwitchWithChangesRequest {
        target: "refs/heads/other".to_owned(),
        choice: SwitchChangesChoice::StashAndReturn,
        include_untracked: false,
        expected_head_oid: Some(worked.head().to_string()),
        expected_branch: Some(branch.to_owned()),
    };
    let path = worked.browsed.directory.path().to_str().unwrap();
    let environment = git_engine::GitEnvironmentPolicy::ScrubInherited;
    git_engine::switch_with_changes(path, &request, environment).unwrap();
}

#[tokio::test]
async fn a_switch_says_that_changes_stayed_in_a_stash_only_while_they_do() {
    let worked = worked().await;
    let branch = worked.branch();
    let head = worked.head();
    let base = worked.repository.find_commit(head).unwrap();
    worked.repository.branch("other", &base, false).unwrap();
    let kept = CompanionOutcome::Noted { note: CompanionWorkNote::SwitchedStashKept };
    let file = worked.browsed.directory.path().join(WORKED);

    worked.write("two\n");
    leave_for_later(&worked, &branch);
    worked.run(1, head, switch_to(&branch, None)).await.unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "two\n");
    assert_eq!(noted(&worked, 1), CompanionOutcome::Done);

    let stash = Some(CompanionSwitchChoice::Stash);
    worked.run(2, head, switch_to("other", stash)).await.unwrap();
    assert_eq!(noted(&worked, 2), kept);

    worked.run(3, head, switch_to(&branch, None)).await.unwrap();
    worked.write("four\n");
    leave_for_later(&worked, &branch);
    let author = git2::Signature::now("b", "b@example.com").unwrap();
    let blob = worked.repository.blob(b"three\n").unwrap();
    let mut tree = worked.repository.treebuilder(Some(&base.tree().unwrap())).unwrap();
    tree.insert(WORKED, blob, 0o100_644).unwrap();
    let tree = worked.repository.find_tree(tree.write().unwrap()).unwrap();
    let reference = format!("refs/heads/{branch}");
    let moved = worked
        .repository
        .commit(Some(&reference), &author, &author, "theirs", &tree, &[&base])
        .unwrap();
    worked.run(4, head, switch_to(&branch, None)).await.unwrap();

    assert_eq!(worked.head(), moved);
    assert_eq!(noted(&worked, 4), kept);
}

#[tokio::test]
async fn a_stash_that_would_conflict_is_refused_before_any_file_is_written() {
    let worked = worked().await;
    worked.write("two\n");
    let seen = worked.workspace().await.files_seen;
    let save = CompanionRepositoryWork::Stash { message: None, untracked: false, seen };
    worked.run(1, worked.head(), save).await.unwrap();
    let stash = worked.repository.refname_to_id("refs/stash").unwrap().to_string();
    let moved = worked.commit("three\n");

    let applied = worked.run(2, moved, CompanionRepositoryWork::PopStash { stash }).await;

    refused(applied, CompanionRejection::StashConflicts);
    let held = std::fs::read_to_string(worked.browsed.directory.path().join(WORKED)).unwrap();
    assert_eq!(held, "three\n");
    assert!(!worked.repository.index().unwrap().has_conflicts());
}

impl Worked {
    async fn preview(&self, rewrite: CompanionRewrite) -> CompanionRewritePreview {
        let repository = self.browsed.repository.clone();
        match self
            .browsed
            .ask(CompanionRequest::RewritePreview {
                repository,
                rewrite,
                shows_unchecked_protection: true,
            })
            .await
        {
            Ok(CompanionReply::RewritePreview { preview }) => preview,
            reply => panic!("no preview: {reply:?}"),
        }
    }

    fn commit_on_side(&self, content: &str) -> git2::Oid {
        let main = self.repository.head().unwrap().name().unwrap().to_owned();
        let side = format!("refs/heads/{SIDE}");
        if self.repository.find_reference(&side).is_err() {
            let base = self.repository.find_commit(self.head()).unwrap();
            self.repository.branch(SIDE, &base, false).unwrap();
        }
        self.repository.set_head(&side).unwrap();
        self.checkout();
        let commit = self.commit(content);
        self.repository.set_head(&main).unwrap();
        self.checkout();
        commit
    }

    fn checkout(&self) {
        let mut checkout = git2::build::CheckoutBuilder::new();
        checkout.force();
        self.repository.checkout_head(Some(&mut checkout)).unwrap();
    }

    fn content(&self) -> String {
        std::fs::read_to_string(self.browsed.directory.path().join(WORKED)).unwrap()
    }
}

async fn rewriting() -> Worked {
    let worked = worked().await;
    worked.allow(CompanionCapability::RewriteRepository, true);
    worked
}

fn confirmed(
    rewrite: CompanionRewrite,
    shown: &CompanionRewritePreview,
) -> CompanionRepositoryWork {
    CompanionRepositoryWork::Rewrite { rewrite, stamp: shown.stamp.clone() }
}

fn delete_side() -> CompanionRewrite {
    CompanionRewrite::DeleteBranch { reference: format!("refs/heads/{SIDE}") }
}

#[tokio::test]
async fn nothing_is_deleted_without_the_right_or_the_shown_preview() {
    let worked = rewriting().await;
    let head = worked.head();
    worked.commit_on_side("side\n");
    let shown = worked.preview(delete_side()).await;
    let unshown = CompanionRepositoryWork::Rewrite { rewrite: delete_side(), stamp: String::new() };

    let guessed = worked.run(1, head, unshown).await;
    refused(guessed, CompanionRejection::StateChanged);
    worked.allow(CompanionCapability::RewriteRepository, false);
    let withdrawn = worked.run(2, head, confirmed(delete_side(), &shown)).await;
    refused(withdrawn, CompanionRejection::CapabilityMissing);
    let repository = worked.browsed.repository.clone();
    let request = CompanionRequest::RewritePreview {
        repository,
        rewrite: delete_side(),
        shows_unchecked_protection: true,
    };
    refused(worked.browsed.ask(request).await.map(drop), CompanionRejection::CapabilityMissing);

    assert!(worked.repository.find_branch(SIDE, git2::BranchType::Local).is_ok());
}

#[tokio::test]
async fn a_change_after_the_preview_refuses_every_kind_of_rewrite() {
    let worked = rewriting().await;
    worked.commit_on_side("side\n");
    let head = worked.commit("two\n");
    let commit = worked.repository.find_object(head, None).unwrap();
    worked.repository.tag_lightweight("mark", &commit, false).unwrap();
    worked.write("kept\n");
    let mut stashing = git2::Repository::open(worked.browsed.directory.path()).unwrap();
    let author = git2::Signature::now("a", "a@example.com").unwrap();
    let stash = stashing.stash_save(&author, "kept", None).unwrap().to_string();
    worked.write("local\n");
    let rewrites = [
        delete_side(),
        CompanionRewrite::DeleteTag { name: "mark".to_owned() },
        CompanionRewrite::DeleteStash { stash },
        CompanionRewrite::Discard { file: None },
    ];
    let mut shown = Vec::new();
    for rewrite in &rewrites {
        shown.push(worked.preview(rewrite.clone()).await);
    }

    let first = worked.repository.find_commit(head).unwrap().parent_id(0).unwrap();
    let first = worked.repository.find_object(first, None).unwrap();
    worked.repository.branch(SIDE, first.as_commit().unwrap(), true).unwrap();
    worked.repository.tag_lightweight("mark", &first, true).unwrap();
    stashing.stash_drop(0).unwrap();
    worked.write("local, then more\n");

    assert_eq!(rewrites.len(), shown.len());
    for (sequence, (rewrite, shown)) in (1..).zip(rewrites.into_iter().zip(shown)) {
        let ran = worked.run(sequence, head, confirmed(rewrite, &shown)).await;
        refused(ran, CompanionRejection::StateChanged);
    }
    assert_eq!(worked.content(), "local, then more\n");
    assert!(worked.repository.find_reference("refs/tags/mark").is_ok());
}

#[tokio::test]
async fn an_unmerged_branch_is_shown_with_its_commits_and_then_deleted() {
    let worked = rewriting().await;
    worked.commit_on_side("only there\n");

    let shown = worked.preview(delete_side()).await;
    assert_eq!((shown.merged, shown.count), (Some(false), 1));
    assert_eq!(shown.commits[0].subject, "only there");
    worked.run(1, worked.head(), confirmed(delete_side(), &shown)).await.unwrap();

    assert!(worked.repository.find_branch(SIDE, git2::BranchType::Local).is_err());
}

#[tokio::test]
async fn a_discard_from_the_phone_leaves_a_copy_that_can_be_restored() {
    let worked = rewriting().await;
    worked.write("local\n");
    let rewrite = CompanionRewrite::Discard { file: None };

    let shown = worked.preview(rewrite.clone()).await;
    assert_eq!((shown.count, shown.files.clone()), (1, vec![WORKED.to_owned()]));
    worked.run(1, worked.head(), confirmed(rewrite, &shown)).await.unwrap();

    assert_eq!(worked.content(), "one\n");
    let path = worked.browsed.directory.path().to_str().unwrap();
    let saved = git_engine::list_discards(path).unwrap().entries;
    assert_eq!(saved.len(), 1);
    git_engine::restore_discard(path, &saved[0].id).unwrap();
    assert_eq!(worked.content(), "local\n");
}

#[tokio::test]
async fn a_rebase_with_conflicts_leaves_everything_as_before() {
    let worked = rewriting().await;
    worked.commit_on_side("theirs\n");
    let head = worked.commit("ours\n");
    let rewrite = CompanionRewrite::Rebase { onto: format!("refs/heads/{SIDE}") };

    let shown = worked.preview(rewrite.clone()).await;
    assert_eq!(shown.count, 1);
    let ran = worked.run(1, head, confirmed(rewrite, &shown)).await;

    refused(ran, CompanionRejection::RebaseConflicts);
    assert_eq!(worked.head(), head);
    assert_eq!(worked.content(), "ours\n");
    assert_eq!(worked.repository.state(), git2::RepositoryState::Clean);
}

struct Diverged {
    _directory: tempfile::TempDir,
    bare: git2::Repository,
    head: String,
    pushed: git2::Oid,
    ours: git2::Oid,
}

fn diverged(worked: &Worked, default: bool) -> Diverged {
    let origin = bare_origin(worked);
    diverged_from(worked, origin, default)
}

fn diverged_pushing_elsewhere(worked: &Worked) -> Diverged {
    let directory = tempfile::tempdir().unwrap();
    let bare = git2::Repository::init_bare(directory.path()).unwrap();
    let address = directory.path().to_str().unwrap();
    worked.repository.remote_set_pushurl("origin", Some(address)).unwrap();
    diverged_from(worked, (directory, bare), false)
}

fn diverged_from(
    worked: &Worked,
    (directory, bare): (tempfile::TempDir, git2::Repository),
    default: bool,
) -> Diverged {
    let branch = worked.branch();
    let base = worked.head();
    let head = format!("refs/heads/{branch}");
    let trunk = "refs/heads/trunk";
    let pushed = worked.commit("pushed\n");
    let mut origin = worked.repository.find_remote("origin").unwrap();
    origin.push(&[format!("{head}:{head}"), format!("{head}:{trunk}")], None).unwrap();
    bare.set_head(if default { &head } else { trunk }).unwrap();
    let mut config = worked.repository.config().unwrap();
    config.set_str(&format!("branch.{branch}.remote"), "origin").unwrap();
    config.set_str(&format!("branch.{branch}.merge"), &head).unwrap();
    let base = worked.repository.find_object(base, None).unwrap();
    worked.repository.reset(&base, git2::ResetType::Hard, None).unwrap();
    let ours = worked.commit("rewritten\n");
    Diverged { _directory: directory, bare, head, pushed, ours }
}

async fn overwriting() -> Worked {
    let worked = worked().await;
    worked.allow(CompanionCapability::OverwriteRemote, true);
    worked
}

async fn overwrite_refused(worked: &Worked, reason: CompanionRejection) {
    let repository = worked.browsed.repository.clone();
    let rewrite = CompanionRewrite::LeasePush;
    let request =
        CompanionRequest::RewritePreview { repository, rewrite, shows_unchecked_protection: true };
    refused(worked.browsed.ask(request).await.map(drop), reason);
}

#[tokio::test]
async fn a_confirmed_overwrite_moves_the_remote_and_is_recorded() {
    let worked = overwriting().await;
    let remote = diverged(&worked, false);

    let shown = worked.preview(CompanionRewrite::LeasePush).await;
    assert_eq!((shown.count, shown.commits[0].subject.as_str()), (1, "pushed"));
    assert!(shown.protection_unknown);
    let work = confirmed(CompanionRewrite::LeasePush, &shown);
    worked.run(1, remote.ours, work).await.unwrap();

    assert_eq!(remote.bare.refname_to_id(&remote.head).unwrap(), remote.ours);
    let device = worked.browsed.phone.to_hex();
    let logged =
        store::list_companion_actions(&worked.browsed.desktop.store, Some(&device)).unwrap();
    assert_eq!(logged.len(), 1);
    assert_eq!(logged[0].capability, CompanionCapability::OverwriteRemote);
}

#[tokio::test]
async fn the_right_to_rewrite_never_overwrites_the_remote() {
    let worked = rewriting().await;
    let remote = diverged(&worked, false);
    overwrite_refused(&worked, CompanionRejection::CapabilityMissing).await;
    worked.allow(CompanionCapability::OverwriteRemote, true);
    let shown = worked.preview(CompanionRewrite::LeasePush).await;
    worked.allow(CompanionCapability::OverwriteRemote, false);

    let work = confirmed(CompanionRewrite::LeasePush, &shown);
    let ran = worked.run(1, remote.ours, work).await;

    refused(ran, CompanionRejection::CapabilityMissing);
    assert_eq!(remote.bare.refname_to_id(&remote.head).unwrap(), remote.pushed);
}

#[tokio::test]
async fn the_default_branch_is_not_overwritten_from_the_phone() {
    let worked = overwriting().await;
    let remote = diverged(&worked, true);

    overwrite_refused(&worked, CompanionRejection::BranchProtected).await;

    assert_eq!(remote.bare.refname_to_id(&remote.head).unwrap(), remote.pushed);
}

#[tokio::test]
async fn a_phone_that_cannot_show_an_unchecked_branch_gets_no_preview() {
    let worked = overwriting().await;
    let remote = diverged(&worked, false);
    let request = CompanionRequest::RewritePreview {
        repository: worked.browsed.repository.clone(),
        rewrite: CompanionRewrite::LeasePush,
        shows_unchecked_protection: false,
    };

    let asked = worked.browsed.ask(request).await.map(drop);

    refused(asked, CompanionRejection::PushRefused);
    assert_eq!(remote.bare.refname_to_id(&remote.head).unwrap(), remote.pushed);
}

fn environment(reviewed: &Reviewed) -> ProviderEnvironment {
    let store = Arc::clone(&reviewed.desktop.store);
    ProviderEnvironment::with_provider(store, Arc::clone(&reviewed.provider))
}

fn listed(url: &str) -> RemoteEntry {
    let name = "origin".to_owned();
    RemoteEntry { name, sanitized_url: url.to_owned(), for_pull_request: false }
}

#[tokio::test]
async fn protection_is_read_from_the_linked_provider_and_its_failure_is_no_answer() {
    let reviewed = reviewed().await;
    let environment = environment(&reviewed);
    let linked = "https://github.com/group/project.git";

    let protected = remote_branch_protection(&environment, listed(linked), "main").await;
    assert_eq!(protected.unwrap(), BranchProtection::Known(true));
    let failed = remote_branch_protection(&environment, listed(linked), "other").await;
    assert!(failed.is_err());
    let elsewhere = remote_branch_protection(&environment, listed("/no/provider"), "main").await;
    assert_eq!(elsewhere.unwrap(), BranchProtection::NotLinked);
}

#[tokio::test]
async fn protection_is_asked_for_the_push_address_not_the_fetch_address() {
    let reviewed = reviewed().await;
    let directory = reviewed.directory;
    let repository = git2::Repository::open(directory.path()).unwrap();
    let mut config = repository.config().unwrap();
    config.set_str("user.name", "a").unwrap();
    config.set_str("user.email", "a@example.com").unwrap();
    config.set_bool("commit.gpgsign", false).unwrap();
    let browsed = Browsed {
        desktop: reviewed.desktop,
        directory,
        phone: reviewed.phone,
        repository: reviewed.repository,
    };
    let worked = Worked { browsed, repository };
    worked.commit("one\n");
    worked.allow(CompanionCapability::OverwriteRemote, true);
    let remote = diverged_pushing_elsewhere(&worked);
    reviewed.github.sent.lock().unwrap().clear();

    let shown = worked.preview(CompanionRewrite::LeasePush).await;

    assert!(shown.protection_unknown);
    assert_eq!(remote.bare.refname_to_id(&remote.head).unwrap(), remote.pushed);
    let sent = reviewed.github.sent.lock().unwrap();
    assert!(!sent.iter().any(|(_, path)| path.contains("/branches/")));
}

#[tokio::test]
async fn a_forced_push_is_refused_when_the_remote_moved_after_the_preview() {
    let worked = overwriting().await;
    let remote = diverged(&worked, false);
    let (bare, head) = (&remote.bare, &remote.head);

    let shown = worked.preview(CompanionRewrite::LeasePush).await;
    let author = git2::Signature::now("b", "b@example.com").unwrap();
    let held = bare.find_commit(remote.pushed).unwrap();
    let tree = held.tree().unwrap();
    let theirs = bare.commit(Some(head), &author, &author, "theirs", &tree, &[&held]).unwrap();
    let work = confirmed(CompanionRewrite::LeasePush, &shown);
    let ran = worked.run(1, remote.ours, work).await;

    refused(ran, CompanionRejection::StateChanged);
    assert_eq!(bare.refname_to_id(head).unwrap(), theirs);
}

struct Linked {
    _directory: tempfile::TempDir,
    tree: std::path::PathBuf,
    rewrite: CompanionRewrite,
}

async fn linked(worked: &Worked) -> Linked {
    let directory = tempfile::tempdir().unwrap();
    let tree = directory.path().join("tree");
    worked.repository.worktree("tree", &tree, None).unwrap();
    let listed = CompanionRequest::Worktrees { repository: worked.browsed.repository.clone() };
    let worktree = match worked.browsed.ask(listed).await {
        Ok(CompanionReply::Worktrees { worktrees, .. }) => {
            worktrees.into_iter().find(|held| held.name == "tree").unwrap().key
        }
        reply => panic!("no worktrees: {reply:?}"),
    };
    let rewrite = CompanionRewrite::DeleteWorktree { worktree };
    Linked { _directory: directory, tree, rewrite }
}

impl Worked {
    async fn refuses_to_show(&self, rewrite: CompanionRewrite, reason: CompanionRejection) {
        let repository = self.browsed.repository.clone();
        let request = CompanionRequest::RewritePreview {
            repository,
            rewrite,
            shows_unchecked_protection: true,
        };
        refused(self.browsed.ask(request).await.map(drop), reason);
    }
}

#[tokio::test]
async fn a_worktree_with_a_commit_only_it_holds_is_not_deleted() {
    let worked = rewriting().await;
    let linked = linked(&worked).await;
    let held = git2::Repository::open(&linked.tree).unwrap();
    held.set_head_detached(worked.head()).unwrap();

    worked.refuses_to_show(linked.rewrite, CompanionRejection::WorktreeHoldsFiles).await;

    assert!(linked.tree.is_dir());
}

#[tokio::test]
async fn a_worktree_with_an_ignored_file_is_not_deleted() {
    let worked = rewriting().await;
    let linked = linked(&worked).await;
    let info = worked.repository.path().join("info");
    std::fs::create_dir_all(&info).unwrap();
    std::fs::write(info.join("exclude"), ".env\n").unwrap();
    std::fs::write(linked.tree.join(".env"), "secret\n").unwrap();

    worked.refuses_to_show(linked.rewrite, CompanionRejection::WorktreeHoldsFiles).await;

    assert!(linked.tree.join(".env").is_file());
}

#[tokio::test]
async fn an_annotated_tag_written_again_after_the_preview_stays() {
    let worked = rewriting().await;
    let commit = worked.repository.find_object(worked.head(), None).unwrap();
    let author = git2::Signature::now("a", "a@example.com").unwrap();
    worked.repository.tag("mark", &commit, &author, "first", false).unwrap();
    let rewrite = CompanionRewrite::DeleteTag { name: "mark".to_owned() };
    let shown = worked.preview(rewrite.clone()).await;

    worked.repository.tag("mark", &commit, &author, "second", true).unwrap();
    let ran = worked.run(1, worked.head(), confirmed(rewrite, &shown)).await;

    refused(ran, CompanionRejection::StateChanged);
    assert!(worked.repository.find_reference("refs/tags/mark").is_ok());
}

#[tokio::test]
async fn a_rebase_over_a_merge_is_left_to_the_computer() {
    let worked = rewriting().await;
    let side = worked.commit_on_side("side\n");
    let head = worked.repository.find_commit(worked.head()).unwrap();
    let side = worked.repository.find_commit(side).unwrap();
    let author = git2::Signature::now("a", "a@example.com").unwrap();
    let tree = head.tree().unwrap();
    worked
        .repository
        .commit(Some("HEAD"), &author, &author, "merge", &tree, &[&head, &side])
        .unwrap();
    worked.commit_on_side("more\n");

    let rewrite = CompanionRewrite::Rebase { onto: format!("refs/heads/{SIDE}") };
    worked.refuses_to_show(rewrite, CompanionRejection::RebaseOverMerge).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restack_that_would_conflict_is_not_offered_and_moves_nothing() {
    let worked = rewriting().await;
    let trunk = worked.branch();
    let fork = worked.head();
    let feature = worked.commit_on_side("feature\n");
    let moved = worked.commit("trunk\n");
    worked.repository.set_head(&format!("refs/heads/{SIDE}")).unwrap();
    worked.checkout();
    let path = worked.browsed.directory.path().canonicalize().unwrap();
    let identity = git_engine::repository_identity(path.to_str().unwrap()).unwrap();
    let stack = Stack {
        id: StackId::new("phone".to_owned()),
        repository_identity: identity.to_str().unwrap().to_owned(),
        trunk_branch: trunk.clone(),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: vec![StackNode {
            branch_name: SIDE.to_owned(),
            tip_oid: feature.to_string(),
            provider_binding: None,
        }],
        edges: vec![StackEdge {
            child_branch: SIDE.to_owned(),
            parent_branch: trunk.clone(),
            fork_oid: fork.to_string(),
            primary: true,
        }],
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    };
    let store = Arc::clone(&worked.browsed.desktop.store);
    tokio::task::spawn_blocking(move || create_stack_impl(&STACK_SERVICES, store, stack, path))
        .await
        .unwrap()
        .unwrap();

    worked.refuses_to_show(CompanionRewrite::Restack, CompanionRejection::RebaseConflicts).await;

    assert_eq!(worked.repository.refname_to_id(&format!("refs/heads/{SIDE}")).unwrap(), feature);
    assert_eq!(worked.repository.refname_to_id(&format!("refs/heads/{trunk}")).unwrap(), moved);
}

struct Starting {
    browsed: Browsed,
    host: CompanionHost,
    services: Arc<RunServices>,
}

async fn starting() -> Starting {
    let browsed = browsed().await;
    let Desktop { store, session, .. } = &browsed.desktop;
    committed(&git2::Repository::open(browsed.directory.path()).unwrap(), "one");
    let services = services_of(&browsed.desktop);
    let runs = Arc::clone(&services);
    let host = CompanionHost::new(
        Arc::clone(session),
        Arc::new(move || Ok(Arc::clone(&runs))),
        Arc::new(ProviderEnvironment::from_store(Arc::clone(store), SpendCaller::Cli).unwrap()),
        no_routes(),
    );
    let started = Starting { browsed, host, services };
    started.may_start(true);
    started
}

impl Starting {
    fn may_start(&self, allowed: bool) {
        let store = &self.browsed.desktop.store;
        let device = self.browsed.phone.to_hex();
        allow_companion(store, &device, &[CompanionCapability::StartAgents], allowed).unwrap();
    }

    fn choose(&self, choice: RepositoryAgentChoice) {
        let path = self.browsed.directory.path().to_str().unwrap();
        self.services.set_repository_choice(path, choice).unwrap();
    }

    async fn options(&self) -> Result<CompanionAgentOptions> {
        let repository = self.browsed.repository.clone();
        let request = CompanionRequest::AgentOptions { repository, executions_only: false };
        match replied(&self.host, self.browsed.phone, request).await? {
            CompanionReply::AgentOptions { options } => Ok(options),
            reply => panic!("no agent options: {reply:?}"),
        }
    }

    async fn start(&self, sequence: u64, task: CompanionAgentTask) -> Result<()> {
        let work = CompanionAgentWork::StartRun { task, account: None };
        let repository = self.browsed.repository.clone();
        let action = CompanionAction::Agent(CompanionAgentWrite { repository, work });
        ask(&self.host, self.browsed.phone, act(sequence, action)).await
    }
}

fn written(title: &str, instructions: &str, stamp: &str) -> CompanionAgentTask {
    CompanionAgentTask {
        title: title.to_owned(),
        instructions: instructions.to_owned(),
        branch: "main".to_owned(),
        branch_head: HEAD.to_owned(),
        stamp: stamp.to_owned(),
    }
}

#[tokio::test]
async fn a_phone_starts_no_agent_until_the_computer_allowed_them_in_the_repository() {
    let starting = starting().await;

    assert_eq!(starting.options().await.unwrap().place, CompanionAgentPlace::NotChosen);
    let unchosen = starting.start(1, written("Fix", "Do it", "")).await;
    refused(unchosen, CompanionRejection::AgentChoiceNeeded);

    starting.choose(RepositoryAgentChoice::NotAllowed);
    let options = starting.options().await.unwrap();
    assert_eq!(options.place, CompanionAgentPlace::NotAllowed);
    assert!(options.branches.is_empty() && options.accounts.is_empty());
    let barred = starting.start(2, written("Fix", "Do it", "")).await;
    refused(barred, CompanionRejection::AgentChoiceNeeded);
}

#[tokio::test]
async fn a_choice_changed_after_the_phone_showed_the_sheet_starts_nothing() {
    let starting = starting().await;
    starting.choose(RepositoryAgentChoice::OnThisComputer);
    let shown = starting.options().await.unwrap();
    let current = shown.branches.iter().find(|branch| branch.current).unwrap();
    let mut task = written("Fix", "Do it", &shown.stamp);
    task.branch.clone_from(&current.name);
    task.branch_head.clone_from(&current.head);

    starting.choose(RepositoryAgentChoice::InMicroVm);
    refused(starting.start(1, task.clone()).await, CompanionRejection::StateChanged);
    starting.choose(RepositoryAgentChoice::NotAllowed);
    refused(starting.start(2, task).await, CompanionRejection::AgentChoiceNeeded);
}

#[tokio::test]
async fn one_sequence_number_is_one_attempt_to_start() {
    let starting = starting().await;
    let task = written("Fix", "Do it", "");

    refused(starting.start(1, task.clone()).await, CompanionRejection::AgentChoiceNeeded);
    refused(starting.start(1, task).await, CompanionRejection::ActionReplayed);

    let device = starting.browsed.phone.to_hex();
    let store = &starting.browsed.desktop.store;
    let logged = store::list_companion_actions(store, Some(&device)).unwrap();
    assert_eq!(logged.len(), 1);
    assert!(logged[0].target.starts_with(COMPANION_AGENT_START_TARGET));
}

#[tokio::test]
async fn a_phone_whose_right_to_start_was_taken_back_neither_reads_nor_starts() {
    let starting = starting().await;
    starting.choose(RepositoryAgentChoice::OnThisComputer);
    starting.options().await.unwrap();

    starting.may_start(false);

    refused(starting.options().await.map(drop), CompanionRejection::CapabilityMissing);
    let started = starting.start(1, written("Fix", "Do it", "")).await;
    refused(started, CompanionRejection::CapabilityMissing);
}

#[tokio::test]
async fn task_text_from_a_phone_is_bounded_and_holds_no_control_characters() {
    let starting = starting().await;
    let long = "t".repeat(MAX_AUTHOR_TITLE_BYTES + 1);
    let unfit = [
        ("", "Do it"),
        (long.as_str(), "Do it"),
        ("two\nlines", "Do it"),
        ("Fix\u{202e}txt", "Do it"),
        ("Fix", "  "),
        ("Fix", "bell\u{7}"),
    ];

    for (sequence, (title, instructions)) in (1..).zip(unfit) {
        let started = starting.start(sequence, written(title, instructions, "")).await;
        refused(started, CompanionRejection::MessageInvalid);
    }
}

#[tokio::test]
async fn a_phone_starts_five_agents_in_ten_minutes_at_most() {
    let desktop = desktop();
    let (_repository, phone, _run) = phone_with_run(&desktop).await;
    let store = &desktop.store;
    let device = phone.to_hex();
    allow_companion(store, &device, &[CompanionCapability::StartAgents], true).unwrap();
    let begin = |sequence: u64, target: &str, at_ms| {
        let action = CompanionActionRecord {
            device: device.clone(),
            fingerprint: phone.fingerprint(),
            name: "Phone".to_owned(),
            sequence,
            capability: CompanionCapability::StartAgents,
            approve: None,
            target: target.to_owned(),
            at_ms,
            outcome: CompanionOutcome::Started,
        };
        store::begin_companion_action(store, &action).map(drop)
    };
    let start = format!("{COMPANION_AGENT_START_TARGET} next");

    for sequence in 1..=5 {
        begin(sequence, &start, 2 * MINUTE_MS).unwrap();
    }
    refused(begin(6, &start, 11 * MINUTE_MS), CompanionRejection::AgentStartLimit);
    begin(7, "pause", 11 * MINUTE_MS).unwrap();
    begin(8, &start, 12 * MINUTE_MS).unwrap();
}

#[tokio::test]
async fn an_error_after_the_right_was_checked_leaves_the_outcome_unknown() {
    let desktop = desktop();
    let (_repository, phone, run_id) = phone_with_run(&desktop).await;
    let device = phone.to_hex();
    allow_companion(&desktop.store, &device, &[CompanionCapability::StartAgents], true).unwrap();
    let services = services_of(&desktop);
    let host = CompanionHost::new(
        Arc::clone(&desktop.session),
        Arc::new(move || Ok(Arc::clone(&services))),
        Arc::new(
            ProviderEnvironment::from_store(Arc::clone(&desktop.store), SpendCaller::Cli).unwrap(),
        ),
        no_routes(),
    );
    let repository = first_repository(&host, phone).await;
    let work = CompanionAgentWork::PauseRun { run_id, revision: 0 };
    let action = CompanionAction::Agent(CompanionAgentWrite { repository, work });

    refused(ask(&host, phone, act(1, action)).await, CompanionRejection::OutcomeUnknown);
}

#[tokio::test]
async fn the_mark_of_a_phone_is_not_counted_as_a_model_vendor() {
    let desktop = desktop();
    let run_id = AgentRunId::generate().unwrap();
    let mut record = queued_run(run_id, "repository".to_owned());
    record.run.provider = Some(format!("{COMPANION_RUN_ORIGIN}Telephone"));
    desktop.store.insert_agent_run(record).await.unwrap();

    let tools = desktop.store.list_agent_run_tools("repository".to_owned()).await.unwrap();

    assert_eq!(tools.len(), 1);
    assert_eq!(tools[&run_id].provider, None);
}

fn new_pull(reviewed: &Reviewed, source: &str, target: &str, body: &str) -> CompanionAction {
    CompanionAction::NewPullRequest(CompanionNewPullRequest {
        repository: reviewed.repository.clone(),
        source: source.to_owned(),
        target: target.to_owned(),
        title: "New".to_owned(),
        body: body.to_owned(),
        draft: false,
    })
}

fn set_text(reviewed: &Reviewed, stamp: &str, body: &str) -> CompanionAction {
    CompanionAction::PullRequest(CompanionPullRequestWrite {
        repository: reviewed.repository.clone(),
        number: 7,
        head: HEAD.to_owned(),
        change: CompanionChange::SetText {
            title: "New".to_owned(),
            body: body.to_owned(),
            stamp: stamp.to_owned(),
        },
    })
}

fn on_server(reviewed: &Reviewed) {
    let repository = git2::Repository::open(reviewed.directory.path()).unwrap();
    let tip = git2::Oid::from_str(&committed(&repository, "served")).unwrap();
    for name in ["main", "topic"] {
        repository.reference(&format!("refs/remotes/origin/{name}"), tip, true, "").unwrap();
    }
}

fn writes_sent(reviewed: &Reviewed) -> usize {
    let sent = reviewed.github.sent.lock().unwrap();
    sent.iter().filter(|(method, path)| *method != Method::GET && path != "/graphql").count()
}

async fn text_stamp(reviewed: &Reviewed) -> String {
    match shown(reviewed).await.text {
        Some(CompanionPullText::Whole { stamp, .. }) => stamp,
        text => panic!("no whole text: {text:?}"),
    }
}

#[tokio::test]
async fn a_phone_without_the_right_creates_and_edits_no_pull_request() {
    let reviewed = reviewed().await;
    on_server(&reviewed);
    let actions = [new_pull(&reviewed, "topic", "main", ""), set_text(&reviewed, "stamp", "text")];
    for (sequence, action) in (1..).zip(actions) {
        let outcome = ask(&reviewed.desktop.host, reviewed.phone, act(sequence, action)).await;
        refused(outcome, CompanionRejection::CapabilityMissing);
    }
    assert_eq!(writes_sent(&reviewed), 0);
}

#[tokio::test]
async fn a_new_pull_request_takes_two_different_branches_of_the_server() {
    let reviewed = reviewed().await;
    on_server(&reviewed);
    may_write(&reviewed, CompanionCapability::ManagePullRequests);
    let pairs = [("topic", "topic"), ("gone", "main"), ("topic", "gone")];
    for (sequence, (source, target)) in (1..).zip(pairs) {
        let action = new_pull(&reviewed, source, target, "");
        let outcome = ask(&reviewed.desktop.host, reviewed.phone, act(sequence, action)).await;
        refused(outcome, CompanionRejection::StateChanged);
    }
    assert_eq!(writes_sent(&reviewed), 0);
}

#[tokio::test]
async fn a_lost_answer_leaves_the_outcome_unknown_after_one_request() {
    for case in ["new pull request", "set text", "issue comment"] {
        let reviewed = reviewed_with(Provided { lost_writes: true, ..PROVIDED }).await;
        on_server(&reviewed);
        may_write(&reviewed, CompanionCapability::ManagePullRequests);
        may_write(&reviewed, CompanionCapability::WriteIssues);
        let cache_directory = tempfile::tempdir().unwrap();
        let cache = store::open_gui_cache_store(cache_directory.path()).unwrap();
        reviewed.desktop.store.attach_issue_cache(Arc::new(cache)).unwrap();
        let action = match case {
            "new pull request" => new_pull(&reviewed, "topic", "main", ""),
            "set text" => set_text(&reviewed, &text_stamp(&reviewed).await, "text"),
            _ => {
                let comment = CompanionIssueChange::Comment { body: "done".to_owned() };
                issue_change(&reviewed.repository, None, "#9", comment)
            }
        };
        let outcome = ask(&reviewed.desktop.host, reviewed.phone, act(1, action)).await;
        let unknown = matches!(
            &outcome,
            Err(Error::Companion { reason: CompanionRejection::OutcomeUnknown })
        );
        assert!(unknown, "{case}: {outcome:?}");
        assert_eq!(writes_sent(&reviewed), 1, "{case}");
    }
}

#[tokio::test]
async fn an_account_that_may_only_read_refuses_a_new_pull_request_for_certain() {
    let reviewed = reviewed_with(Provided { read_only: true, ..PROVIDED }).await;
    on_server(&reviewed);
    may_write(&reviewed, CompanionCapability::ManagePullRequests);
    let action = new_pull(&reviewed, "topic", "main", "");
    let outcome = ask(&reviewed.desktop.host, reviewed.phone, act(1, action)).await;
    let unavailable = matches!(
        &outcome,
        Err(Error::Companion { reason: CompanionRejection::ReviewActionUnavailable })
    );
    assert!(unavailable, "{outcome:?}");
    assert_eq!(writes_sent(&reviewed), 0);
}

#[tokio::test]
async fn a_text_changed_since_the_phone_showed_it_is_not_overwritten() {
    let reviewed = reviewed().await;
    may_write(&reviewed, CompanionCapability::ManagePullRequests);
    let action = set_text(&reviewed, "older", "text");
    let outcome = ask(&reviewed.desktop.host, reviewed.phone, act(1, action)).await;
    refused(outcome, CompanionRejection::StateChanged);
    assert_eq!(writes_sent(&reviewed), 0);
}

#[tokio::test]
async fn gitlab_gets_no_text_from_a_phone_that_would_run_as_a_command() {
    const COMMAND: &str = "looks good\n/approve";
    let reviewed = reviewed_with(Provided { gitlab: true, ..PROVIDED }).await;
    on_server(&reviewed);
    for right in [
        CompanionCapability::ManagePullRequests,
        CompanionCapability::WriteIssues,
        CompanionCapability::WriteReviews,
        CompanionCapability::SubmitReviews,
    ] {
        may_write(&reviewed, right);
    }
    let comment = CompanionIssueChange::Comment { body: COMMAND.to_owned() };
    let submit = CompanionWrite::Submit {
        verdict: CompanionVerdict::Comment,
        body: COMMAND.to_owned(),
        revision: None,
        merge_shown: false,
    };
    let draft = CompanionWrite::AddDraft {
        anchor: CompanionAnchor { path: NOTES.to_owned(), old_side: false, line: 1, start: None },
        body: COMMAND.to_owned(),
    };
    let actions = [
        issue_change(&reviewed.repository, None, "#9", comment),
        new_pull(&reviewed, "topic", "main", COMMAND),
        set_text(&reviewed, "stamp", COMMAND),
        review_write(&reviewed, HEAD, submit),
        review_write(&reviewed, HEAD, draft),
    ];
    for (sequence, action) in (1..).zip(actions) {
        let outcome = ask(&reviewed.desktop.host, reviewed.phone, act(sequence, action)).await;
        refused(outcome, CompanionRejection::QuickAction);
    }
    assert_eq!(writes_sent(&reviewed), 0);
}

#[tokio::test]
async fn a_file_history_stays_inside_the_repository_and_its_commits() {
    let browsed = browsed().await;
    let repository = git2::Repository::open(browsed.directory.path()).unwrap();
    let tip = committed(&repository, "first");
    let history = |revision: Option<&str>, file: &str| CompanionRequest::FileHistory {
        repository: browsed.repository.clone(),
        revision: revision.map(str::to_owned),
        file: file.to_owned(),
    };
    assert!(browsed.ask(history(Some(&tip), "../x")).await.is_err());
    let unlisted = browsed.ask(history(None, "../x")).await.map(drop);
    refused(unlisted, CompanionRejection::StateChanged);
    let unfetched = browsed.ask(history(Some(&"a".repeat(40)), KEPT)).await.map(drop);
    refused(unfetched, CompanionRejection::CommitsMissing);
    match browsed.ask(history(Some(&tip), "absent.txt")).await {
        Ok(CompanionReply::History { history }) => assert!(history.commits.is_empty()),
        reply => panic!("no empty history: {reply:?}"),
    }
}

#[derive(Clone, Copy)]
enum PhoneAnswerLoss {
    Right,
    Pairing,
}

#[tokio::test]
async fn losing_the_only_phone_answerer_refuses_the_wait_immediately() {
    for loss in [PhoneAnswerLoss::Right, PhoneAnswerLoss::Pairing] {
        let desktop = desktop();
        let (_repository, phone, run_id) = phone_with_run(&desktop).await;
        let device = phone.to_hex();
        allow_companion(&desktop.store, &device, &[CompanionCapability::DecideToolCalls], true)
            .unwrap();
        let refreshed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        for fails in [true, false] {
            let refreshed = Arc::clone(&refreshed);
            desktop
                .store
                .observe_companion_rights(move || {
                    refreshed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    if fails {
                        Err(Error::Validation { reason: "refresh failure".to_owned() })
                    } else {
                        Ok(())
                    }
                })
                .unwrap();
        }
        let services = services_of(&desktop);
        let grant = RunToolGrant::new(run_id, 1, "c".repeat(64), Vec::new(), i64::MAX).unwrap();
        let input: ToolCallInput = serde_json::from_value(json!({
            "name": "commit_diff", "arguments": {"path": ONLY_SHOWN}
        }))
        .unwrap();
        let waiting = services.waiting_tool_calls();
        let mut wait = waiting.register(&grant, 1, &input).await.unwrap();
        let listed = waiting.list_for_companion().unwrap();
        assert_eq!(listed.len(), 1);
        match loss {
            PhoneAnswerLoss::Right => {
                store::set_companion_capabilities(
                    &desktop.store,
                    &device,
                    &[CompanionCapability::DecideToolCalls],
                    false,
                )
                .unwrap();
            }
            PhoneAnswerLoss::Pairing => {
                assert!(store::revoke_companion_device(&desktop.store, &device).unwrap());
            }
        }
        assert_eq!(refreshed.load(std::sync::atomic::Ordering::SeqCst), 2);
        let answer = wait.answer_within(Duration::ZERO).await.unwrap();
        assert!(matches!(answer, CallAnswer::Unavailable));
        assert_eq!(waiting.list_for_companion().unwrap().len(), 0);
        let call = &listed[0];
        let late = shared_types::agent_tooling::ToolCallAnswer {
            call_id: call.call_id.clone(),
            argument_sha256: call.argument_sha256.clone(),
            approve: true,
            by: ToolCallAnswerer::Phone,
            device: Some(device),
        };
        assert!(waiting.answer(late).await.is_err());
    }
}

#[tokio::test]
async fn another_phone_or_a_desktop_that_has_the_question_keeps_the_wait_answerable() {
    for desktop_answers in [false, true] {
        let desktop = desktop();
        let (_repository, phone, run_id) = phone_with_run(&desktop).await;
        let device = phone.to_hex();
        allow_companion(&desktop.store, &device, &[CompanionCapability::DecideToolCalls], true)
            .unwrap();
        let other = DeviceId::from_bytes([2; 32]);
        if !desktop_answers {
            let mut paired = store::companion_device(&desktop.store, &device).unwrap().unwrap();
            paired.id = other.to_hex();
            paired.fingerprint = other.fingerprint();
            store::pair_companion_device(&desktop.store, &paired).unwrap();
        }
        let services = services_of(&desktop);
        let waiting = services.waiting_tool_calls();
        let grant = RunToolGrant::new(run_id, 1, "c".repeat(64), Vec::new(), i64::MAX).unwrap();
        let input: ToolCallInput = serde_json::from_value(json!({
            "name": "commit_diff", "arguments": {"path": ONLY_SHOWN}
        }))
        .unwrap();
        let mut wait = waiting.register(&grant, 1, &input).await.unwrap();
        let calls =
            if desktop_answers { waiting.list() } else { waiting.list_for_companion() }.unwrap();
        assert_eq!(calls.len(), 1);
        revoke_companion(&desktop.store, &device).unwrap();
        assert!(matches!(wait.answer_within(Duration::ZERO).await.unwrap(), CallAnswer::Pending));
        let call = &calls[0];
        let by = if desktop_answers { ToolCallAnswerer::App } else { ToolCallAnswerer::Phone };
        let answer = |device| shared_types::agent_tooling::ToolCallAnswer {
            call_id: call.call_id.clone(),
            argument_sha256: call.argument_sha256.clone(),
            approve: true,
            by,
            device,
        };
        if !desktop_answers {
            let refused = waiting.answer(answer(Some(device))).await.unwrap_err();
            assert!(matches!(refused, Error::Companion { reason: CompanionRejection::NotPaired }));
        }
        waiting.answer(answer((!desktop_answers).then(|| other.to_hex()))).await.unwrap();
        assert!(
            matches!(wait.answer_within(Duration::ZERO).await.unwrap(), CallAnswer::Approved(_, answerer) if answerer == by)
        );
    }
}

#[tokio::test]
async fn a_phone_right_removed_through_another_store_handle_refuses_the_wait() {
    let desktop = desktop();
    let (_repository, phone, run_id) = phone_with_run(&desktop).await;
    let device = phone.to_hex();
    allow_companion(&desktop.store, &device, &[CompanionCapability::DecideToolCalls], true)
        .unwrap();
    let services = services_of(&desktop);
    let waiting = services.waiting_tool_calls();
    let grant = RunToolGrant::new(run_id, 1, "c".repeat(64), Vec::new(), i64::MAX).unwrap();
    let input: ToolCallInput = serde_json::from_value(json!({
        "name": "commit_diff", "arguments": {"path": ONLY_SHOWN}
    }))
    .unwrap();
    let mut wait = waiting.register(&grant, 1, &input).await.unwrap();
    assert_eq!(waiting.list_for_companion().unwrap().len(), 1);
    let peer = store::open_peer_sql_store(desktop._directory.path()).unwrap();
    let answer = async {
        let answer = wait.answer_within(WATCH_ENDS_WITHIN).await.unwrap();
        assert!(matches!(answer, CallAnswer::Unavailable));
    };
    let withdraw = async {
        tokio::task::yield_now().await;
        store::set_companion_capabilities(
            &peer,
            &device,
            &[CompanionCapability::DecideToolCalls],
            false,
        )
        .unwrap();
    };
    tokio::join!(answer, withdraw);
    assert_eq!(waiting.list_for_companion().unwrap().len(), 0);
}
