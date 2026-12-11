use git_engine::StackImportPlan;
use gitvane_core::stack_import_binding::{
    ImportProviderFuture, StackImportProviderAccount, StackImportProviderObservation,
    StackImportProviderRepository, StackImportProviderSource, bind_import_hints,
    bind_import_hints_to_stacks, import_provider_observations, validate_import_preview_hints,
};
use providers::contract::dto::{
    BranchAnchor, ChangeRequest, ChangeRequestState, RepositoryPermissions, RepositorySummary,
};
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind as ContractProviderKind,
    RemoteRepositoryId, RepositoryIdentity, RepositoryLocator,
};
use providers::contract::time::Timestamp;
use providers::transport::origin::InstanceOrigin;
use shared_errors::Error;
use shared_types::provider::ProviderKind;
use shared_types::{
    ForeignStackTool, RemoteEntry, STACK_SCHEMA_VERSION, Stack, StackEdge, StackForeignSnapshot,
    StackId, StackImportBindingHint, StackImportPreview, StackImportRecord,
    StackImportVerificationReason, StackNode, StackProvenance,
};
use std::collections::HashSet;
use std::sync::Mutex;

const BRANCH: &str = "feature/import";
const CHILD_BRANCH: &str = "feature/child";
const TRUNK: &str = "main";
const OBSERVED_BASE: &str = "release";
const HEAD: &str = "1234567890abcdef1234567890abcdef12345678";
const REMOTE_ID: &str = "42";
const FORK_SOURCE_ID: &str = "99";
const ACCOUNT_ID: &str = "account-1";
const REQUEST_NUMBER: u64 = 17;
const TIMESTAMP: i64 = 1_700_000_000;

fn snapshot() -> StackForeignSnapshot {
    StackForeignSnapshot {
        tool: ForeignStackTool::GhStack,
        location: "fixture".to_string(),
        detected_format: "gh-stack-json".to_string(),
        detected_version: "1".to_string(),
        digest: "fixture-digest".to_string(),
    }
}

fn hint() -> StackImportBindingHint {
    StackImportBindingHint {
        branch_name: BRANCH.to_string(),
        change_request_number: REQUEST_NUMBER,
    }
}

fn plan() -> StackImportPlan {
    let record = StackImportRecord { snapshot: snapshot(), imported_at_unix_ms: TIMESTAMP };
    StackImportPlan {
        record: record.clone(),
        imported_stacks: vec![Stack {
            id: StackId::new("imported-fixture".to_string()),
            repository_identity: "fixture-repository".to_string(),
            trunk_branch: TRUNK.to_string(),
            display_name: None,
            schema_version: STACK_SCHEMA_VERSION,
            provenance: StackProvenance::Imported { record },
            nodes: vec![StackNode {
                branch_name: BRANCH.to_string(),
                tip_oid: HEAD.to_string(),
                provider_binding: None,
            }],
            edges: vec![StackEdge {
                child_branch: BRANCH.to_string(),
                parent_branch: TRUNK.to_string(),
                fork_oid: HEAD.to_string(),
                primary: true,
            }],
            native_chain_overrides: Vec::new(),
            frozen_branches: Vec::new(),
        }],
        rewritten_existing_stacks: Vec::new(),
        emptied_existing_stack_ids: Vec::new(),
    }
}

fn request() -> ChangeRequest {
    let time = Timestamp::from_epoch_seconds(TIMESTAMP).unwrap();
    ChangeRequest {
        id: "request-17".to_string(),
        number: REQUEST_NUMBER,
        title: "fixture".to_string(),
        body: String::new(),
        state: ChangeRequestState::Open,
        draft: false,
        author: "fixture".to_string(),
        source: BranchAnchor {
            repository_id: Some(RemoteRepositoryId::new(REMOTE_ID).unwrap()),
            full_path: None,
            ref_name: BRANCH.to_string(),
            commit_oid: Some(HEAD.to_string()),
        },
        target: BranchAnchor {
            repository_id: Some(RemoteRepositoryId::new(REMOTE_ID).unwrap()),
            full_path: None,
            ref_name: TRUNK.to_string(),
            commit_oid: None,
        },
        from_fork: false,
        head_oid: HEAD.to_string(),
        base_oid: None,
        changed_files: None,
        commit_count: None,
        web_url: "https://github.com/example/repo/pull/17".to_string(),
        created_at: time.clone(),
        updated_at: time,
        native_stack: None,
    }
}

fn observation(request: ChangeRequest) -> StackImportProviderObservation {
    StackImportProviderObservation {
        provider: ProviderKind::GitHub,
        account_id: ACCOUNT_ID.to_string(),
        remote_repository_id: REMOTE_ID.to_string(),
        repository_writable: false,
        request,
    }
}

#[test]
fn verified_provider_request_binds_imported_node() {
    let mut plan = plan();
    let unresolved = bind_import_hints(&mut plan, &[hint()], &[observation(request())]);
    assert_eq!(plan.imported_stacks.len(), 1);
    assert_eq!(plan.imported_stacks[0].nodes.len(), 1);
    assert_eq!(unresolved.len(), 0);
    let binding = plan.imported_stacks[0].nodes[0].provider_binding.as_ref().unwrap();
    assert_eq!(binding.account_id, ACCOUNT_ID);
    assert_eq!(binding.remote_repository_id, REMOTE_ID);
    assert_eq!(binding.change_request_number, REQUEST_NUMBER);
    assert_eq!(binding.last_seen_head_oid, HEAD);
    assert_eq!(binding.target_branch, TRUNK);
}

#[test]
fn verified_request_refuses_a_base_different_from_the_stack_parent() {
    let mut request = request();
    request.target.ref_name = OBSERVED_BASE.to_owned();
    let mut plan = plan();
    assert_eq!(plan.imported_stacks[0].edges[0].parent_branch, TRUNK);
    let issues = bind_import_hints(&mut plan, &[hint()], &[observation(request)]);
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].hint, hint());
    assert_eq!(issues[0].reason, StackImportVerificationReason::BaseMismatch);
    assert!(plan.imported_stacks[0].nodes[0].provider_binding.is_none());
}

#[test]
fn verified_child_request_uses_its_primary_parent_as_the_expected_base() {
    let mut plan = plan();
    plan.imported_stacks[0].nodes.push(StackNode {
        branch_name: CHILD_BRANCH.to_owned(),
        tip_oid: HEAD.to_owned(),
        provider_binding: None,
    });
    plan.imported_stacks[0].edges.push(StackEdge {
        child_branch: CHILD_BRANCH.to_owned(),
        parent_branch: BRANCH.to_owned(),
        fork_oid: HEAD.to_owned(),
        primary: true,
    });
    let child_hint = StackImportBindingHint {
        branch_name: CHILD_BRANCH.to_owned(),
        change_request_number: REQUEST_NUMBER,
    };
    let mut child_request = request();
    child_request.source.ref_name = CHILD_BRANCH.to_owned();
    child_request.target.ref_name = BRANCH.to_owned();
    let issues = bind_import_hints(
        &mut plan,
        std::slice::from_ref(&child_hint),
        &[observation(child_request)],
    );
    assert!(issues.is_empty());
    assert_eq!(
        plan.imported_stacks[0].nodes[1].provider_binding.as_ref().unwrap().target_branch,
        BRANCH
    );
    plan.imported_stacks[0].nodes[1].provider_binding = None;
    let mut wrong_base = request();
    wrong_base.source.ref_name = CHILD_BRANCH.to_owned();
    let issues =
        bind_import_hints(&mut plan, std::slice::from_ref(&child_hint), &[observation(wrong_base)]);
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].hint, child_hint);
    assert_eq!(issues[0].reason, StackImportVerificationReason::BaseMismatch);
    assert!(plan.imported_stacks[0].nodes[1].provider_binding.is_none());
}

#[test]
fn fork_request_binds_only_when_target_repository_matches_remote() {
    let mut fork_request = request();
    fork_request.from_fork = true;
    fork_request.source.repository_id = Some(RemoteRepositoryId::new(FORK_SOURCE_ID).unwrap());
    let mut imported = plan();
    let issues = bind_import_hints(&mut imported, &[hint()], &[observation(fork_request.clone())]);
    assert!(imported.imported_stacks.iter().map(|stack| stack.nodes.len()).sum::<usize>() >= 1);
    assert!(issues.is_empty());
    let binding = imported.imported_stacks[0].nodes[0].provider_binding.as_ref().unwrap();
    assert_eq!(binding.remote_repository_id, REMOTE_ID);
    assert_eq!(binding.source_repository_id.as_deref(), Some(FORK_SOURCE_ID));

    fork_request.target.repository_id = Some(RemoteRepositoryId::new(FORK_SOURCE_ID).unwrap());
    let mut mismatched = plan();
    let issues = bind_import_hints(&mut mismatched, &[hint()], &[observation(fork_request)]);
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].reason, StackImportVerificationReason::NoMatchingRequest);
    assert!(mismatched.imported_stacks[0].nodes[0].provider_binding.is_none());
}

#[test]
fn fork_flag_must_match_repository_identity_difference() {
    let mut inconsistent = request();
    inconsistent.from_fork = true;
    let observations = vec![observation(inconsistent)];

    let mut imported = plan();
    let issues = bind_import_hints(&mut imported, &[hint()], &observations);

    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].hint, hint());
    assert_eq!(issues[0].reason, StackImportVerificationReason::NoMatchingRequest);
    assert!(imported.imported_stacks[0].nodes[0].provider_binding.is_none());
}

#[test]
fn mismatched_requests_remain_unverified() {
    let mut wrong_number = request();
    wrong_number.number += 1;
    let mut wrong_branch = request();
    wrong_branch.source.ref_name = "someone-else".to_string();
    let mut wrong_head = request();
    wrong_head.head_oid = "abcdef1234567890abcdef1234567890abcdef12".to_string();
    let mut wrong_source_head = request();
    wrong_source_head.source.commit_oid =
        Some("abcdef1234567890abcdef1234567890abcdef12".to_string());
    let mut wrong_source = request();
    wrong_source.source.repository_id = Some(RemoteRepositoryId::new(FORK_SOURCE_ID).unwrap());
    let mut wrong_repository = request();
    wrong_repository.target.repository_id = Some(RemoteRepositoryId::new(FORK_SOURCE_ID).unwrap());
    let cases = vec![
        vec![],
        vec![observation(wrong_number)],
        vec![observation(wrong_branch)],
        vec![observation(wrong_head)],
        vec![observation(wrong_source_head)],
        vec![observation(wrong_source)],
        vec![observation(wrong_repository)],
    ];
    assert!(cases.len() > 1);
    for observations in cases {
        let mut plan = plan();
        let unresolved = bind_import_hints(&mut plan, &[hint()], &observations);
        assert_eq!(plan.imported_stacks.len(), 1);
        assert_eq!(plan.imported_stacks[0].nodes.len(), 1);
        assert_eq!(unresolved.len(), 1);
        assert_eq!(unresolved[0].hint, hint());
        assert!(plan.imported_stacks[0].nodes[0].provider_binding.is_none());
    }
}

#[test]
fn preview_hints_must_name_an_imported_node() {
    let plan = plan();
    let preview = StackImportPreview {
        snapshot: snapshot(),
        stacks: plan.imported_stacks,
        unimportable: Vec::new(),
        membership_choices: Vec::new(),
        binding_hints: vec![hint()],
        frozen_branches: Vec::new(),
    };
    assert_eq!(preview.stacks.len(), 1);
    assert_eq!(preview.binding_hints.len(), 1);
    assert!(validate_import_preview_hints(ForeignStackTool::GhStack, &preview).is_ok());
    let mut invalid = preview.clone();
    invalid.binding_hints[0].branch_name = "missing".to_string();
    assert!(validate_import_preview_hints(ForeignStackTool::GhStack, &invalid).is_err());
    assert!(validate_import_preview_hints(ForeignStackTool::Graphite, &preview).is_err());
}

#[test]
fn later_exact_hint_binds_without_reporting_other_hints_as_unbound() {
    let mut wrong = hint();
    wrong.change_request_number += 1;
    let hints = vec![wrong, hint()];
    let mut plan = plan();
    let issues = bind_import_hints(&mut plan, &hints, &[observation(request())]);
    assert_eq!(hints.len(), 2);
    assert!(issues.is_empty());
    assert_eq!(
        plan.imported_stacks[0].nodes[0].provider_binding.as_ref().unwrap().change_request_number,
        REQUEST_NUMBER
    );
}

#[test]
fn open_request_wins_over_earlier_closed_request() {
    let mut closed = request();
    closed.number += 1;
    closed.state = ChangeRequestState::Closed;
    let mut closed_hint = hint();
    closed_hint.change_request_number = closed.number;
    let hints = vec![closed_hint, hint()];
    let mut plan = plan();
    let issues =
        bind_import_hints(&mut plan, &hints, &[observation(closed), observation(request())]);
    assert_eq!(hints.len(), 2);
    assert!(issues.is_empty());
    let binding = plan.imported_stacks[0].nodes[0].provider_binding.as_ref().unwrap();
    assert_eq!(binding.change_request_number, REQUEST_NUMBER);
    assert_eq!(binding.state, shared_types::provider::ProviderRequestState::Open);
}

#[test]
fn accounts_observing_one_request_bind_the_same_pr_deterministically() {
    let mut preferred = observation(request());
    preferred.account_id = "account-a".to_string();
    preferred.repository_writable = true;
    let mut other = observation(request());
    other.account_id = "account-z".to_string();
    let orders = [vec![other.clone(), preferred.clone()], vec![preferred, other]];
    assert!(!orders.is_empty());
    for observations in orders {
        assert!(!observations.is_empty());
        let mut plan = plan();
        let issues = bind_import_hints(&mut plan, &[hint()], &observations);
        assert!(issues.is_empty());
        let binding = plan.imported_stacks[0].nodes[0].provider_binding.as_ref().unwrap();
        assert_eq!(binding.account_id, "account-a");
        assert_eq!(binding.change_request_number, REQUEST_NUMBER);
    }
}

#[test]
fn writable_account_is_preferred_when_accounts_observe_the_same_request() {
    let mut read_only = observation(request());
    read_only.account_id = "account-a-read-only".to_string();
    let mut writable = observation(request());
    writable.account_id = "account-z-writable".to_string();
    writable.repository_writable = true;
    let observations = vec![read_only, writable];
    let populated_accounts: HashSet<_> =
        observations.iter().map(|observation| observation.account_id.as_str()).collect();
    assert!(populated_accounts.len() >= 2);
    let mut plan = plan();
    let issues = bind_import_hints(&mut plan, &[hint()], &observations);
    assert!(issues.is_empty());
    let binding = plan.imported_stacks[0].nodes[0].provider_binding.as_ref().unwrap();
    assert_eq!(binding.account_id, "account-z-writable");
}

#[test]
fn two_open_exact_requests_leave_all_hints_ambiguous() {
    let mut second = request();
    second.number += 1;
    let mut second_hint = hint();
    second_hint.change_request_number = second.number;
    let hints = vec![hint(), second_hint];
    let mut plan = plan();
    let issues =
        bind_import_hints(&mut plan, &hints, &[observation(request()), observation(second)]);
    assert_eq!(hints.len(), 2);
    assert_eq!(issues.len(), hints.len());
    assert!(issues.iter().all(|issue| issue.reason == StackImportVerificationReason::Ambiguous));
    assert!(plan.imported_stacks[0].nodes[0].provider_binding.is_none());
}

#[test]
fn native_stack_binding_prefers_open_request_over_merged_request() {
    let mut stacks = plan().imported_stacks;
    stacks[0].provenance = StackProvenance::Native {};
    let mut merged = request();
    merged.number += 1;
    merged.state = ChangeRequestState::Merged;
    let hints = vec![
        hint(),
        StackImportBindingHint {
            branch_name: BRANCH.to_owned(),
            change_request_number: merged.number,
        },
    ];
    let issues = bind_import_hints_to_stacks(
        &mut stacks,
        &hints,
        &[observation(merged), observation(request())],
    );
    assert_eq!(stacks.len(), 1);
    assert_eq!(hints.len(), 2);
    assert!(issues.is_empty());
    assert_eq!(
        stacks[0].nodes[0].provider_binding.as_ref().unwrap().change_request_number,
        REQUEST_NUMBER
    );
}

#[test]
fn native_stack_binding_refuses_two_open_requests_for_one_head() {
    let mut stacks = plan().imported_stacks;
    stacks[0].provenance = StackProvenance::Native {};
    let mut second = request();
    second.number += 1;
    let hints = vec![
        hint(),
        StackImportBindingHint {
            branch_name: BRANCH.to_owned(),
            change_request_number: second.number,
        },
    ];
    let issues = bind_import_hints_to_stacks(
        &mut stacks,
        &hints,
        &[observation(request()), observation(second)],
    );
    assert_eq!(stacks.len(), 1);
    assert_eq!(hints.len(), 2);
    assert_eq!(issues.len(), hints.len());
    assert!(issues.iter().all(|issue| issue.reason == StackImportVerificationReason::Ambiguous));
    assert!(stacks[0].nodes[0].provider_binding.is_none());
}

const GITHUB_HOST: &str = "github.com";
const OTHER_HOST: &str = "gitlab.example";
const REPOSITORY_PATH: &str = "example/repo";

#[derive(Clone, Copy)]
enum Failure {
    Unavailable,
    RateLimited,
    Unauthorized,
    Forbidden,
    Server,
    NotFound,
}

impl Failure {
    fn error(self) -> Error {
        match self {
            Self::Unavailable => {
                Error::Provider { provider: "fixture".to_string(), detail: "offline".to_string() }
            }
            Self::RateLimited => Error::RateLimited {
                provider: "fixture".to_string(),
                kind: shared_errors::RateLimitKind::Primary,
                detail: "limited".to_string(),
                reset_at: None,
            },
            Self::Unauthorized => Error::ProviderResponse {
                provider: "fixture".to_string(),
                status_code: 401,
                detail: "unauthorized".to_string(),
            },
            Self::Forbidden => Error::ProviderResponse {
                provider: "fixture".to_string(),
                status_code: 403,
                detail: "forbidden".to_string(),
            },
            Self::Server => Error::ProviderResponse {
                provider: "fixture".to_string(),
                status_code: 503,
                detail: "unavailable".to_string(),
            },
            Self::NotFound => Error::ProviderResponse {
                provider: "fixture".to_string(),
                status_code: 404,
                detail: "missing".to_string(),
            },
        }
    }
}

struct FakeSource {
    accounts: Vec<StackImportProviderAccount>,
    account_failure: Option<Failure>,
    repository_failure: Option<Failure>,
    request_failure: Option<Failure>,
    repository_path: &'static str,
    repository_calls: Mutex<Vec<String>>,
    request_calls: Mutex<Vec<u64>>,
}

impl FakeSource {
    fn new(accounts: Vec<StackImportProviderAccount>) -> Self {
        Self {
            accounts,
            account_failure: None,
            repository_failure: None,
            request_failure: None,
            repository_path: REPOSITORY_PATH,
            repository_calls: Mutex::new(Vec::new()),
            request_calls: Mutex::new(Vec::new()),
        }
    }
}

impl StackImportProviderSource for FakeSource {
    fn accounts(&self) -> ImportProviderFuture<'_, Vec<StackImportProviderAccount>> {
        Box::pin(async move {
            if let Some(failure) = self.account_failure {
                return Err(failure.error());
            }
            Ok(self.accounts.clone())
        })
    }

    fn repository<'a>(
        &'a self,
        connection_id: &'a str,
        locator: &'a RepositoryLocator,
    ) -> ImportProviderFuture<'a, StackImportProviderRepository> {
        Box::pin(async move {
            self.repository_calls.lock().unwrap().push(connection_id.to_string());
            if let Some(failure) = self.repository_failure {
                return Err(failure.error());
            }
            let scope = AccountScope::new(
                ProviderInstance::new(
                    ContractProviderKind::GitHub,
                    Deployment::Cloud,
                    InstanceOrigin::parse("https://api.github.com").unwrap(),
                    InstanceOrigin::parse("https://github.com").unwrap(),
                ),
                AccountId::new("fixture").unwrap(),
            );
            let remote_id = RemoteRepositoryId::new(REMOTE_ID).unwrap();
            Ok(StackImportProviderRepository {
                identity: RepositoryIdentity::new(scope, remote_id.clone(), locator.clone()),
                summary: RepositorySummary {
                    remote_id,
                    full_path: self.repository_path.to_string(),
                    default_branch: Some(TRUNK.to_string()),
                    is_fork: false,
                    upstream: None,
                    upstream_full_path: None,
                    permissions: RepositoryPermissions::default(),
                    web_url: "https://github.com/example/repo".to_string(),
                },
            })
        })
    }

    fn request<'a>(
        &'a self,
        _connection_id: &'a str,
        _identity: &'a RepositoryIdentity,
        number: u64,
    ) -> ImportProviderFuture<'a, ChangeRequest> {
        Box::pin(async move {
            self.request_calls.lock().unwrap().push(number);
            if let Some(failure) = self.request_failure {
                return Err(failure.error());
            }
            Ok(request())
        })
    }
}

fn account(host: &str) -> StackImportProviderAccount {
    let mut account = account_at(host, DEFAULT_HTTPS_PORT, host);
    account.account_id = ACCOUNT_ID.to_string();
    account
}

const DEFAULT_HTTPS_PORT: u16 = 443;
const NON_DEFAULT_HTTPS_PORT: u16 = 8443;

fn account_at(host: &str, origin_port: u16, connection_id: &str) -> StackImportProviderAccount {
    StackImportProviderAccount {
        connection_id: connection_id.to_string(),
        provider: ProviderKind::GitHub,
        account_id: connection_id.to_string(),
        host: host.to_string(),
        origin_port,
    }
}

fn preview() -> StackImportPreview {
    StackImportPreview {
        snapshot: snapshot(),
        stacks: plan().imported_stacks,
        unimportable: Vec::new(),
        membership_choices: Vec::new(),
        binding_hints: vec![hint()],
        frozen_branches: Vec::new(),
    }
}

fn remote(name: &str, host: &str, path: &str) -> RemoteEntry {
    RemoteEntry { name: name.to_string(), sanitized_url: format!("https://{host}/{path}.git") }
}

#[tokio::test]
async fn observations_select_account_by_remote_port() {
    let source = FakeSource::new(vec![
        account_at(GITHUB_HOST, DEFAULT_HTTPS_PORT, "default-port"),
        account_at(GITHUB_HOST, NON_DEFAULT_HTTPS_PORT, "custom-port"),
    ]);
    let remotes = vec![RemoteEntry {
        name: "origin".to_string(),
        sanitized_url: format!(
            "https://{GITHUB_HOST}:{NON_DEFAULT_HTTPS_PORT}/{REPOSITORY_PATH}.git"
        ),
    }];
    let result =
        import_provider_observations(&source, &remotes, ForeignStackTool::GhStack, &preview())
            .await
            .unwrap();
    assert_eq!(result.observations.len(), 1);
    assert_eq!(result.observations[0].account_id, "custom-port");
    assert_eq!(*source.repository_calls.lock().unwrap(), vec!["custom-port"]);
}

#[tokio::test]
async fn observations_select_origin_and_matching_host_without_touching_other_accounts() {
    let source = FakeSource::new(vec![account(OTHER_HOST), account(GITHUB_HOST)]);
    let remotes = vec![
        remote("mirror", OTHER_HOST, "other/repo"),
        remote("origin", GITHUB_HOST, REPOSITORY_PATH),
    ];
    let result =
        import_provider_observations(&source, &remotes, ForeignStackTool::GhStack, &preview())
            .await
            .unwrap();
    assert_eq!(remotes.len(), 2);
    assert_eq!(source.accounts.len(), 2);
    assert_eq!(result.observations.len(), 1);
    assert!(result.issues.is_empty());
    assert_eq!(*source.repository_calls.lock().unwrap(), vec![GITHUB_HOST]);
    assert_eq!(*source.request_calls.lock().unwrap(), vec![REQUEST_NUMBER]);
}

#[tokio::test]
async fn observations_use_single_non_origin_remote() {
    let source = FakeSource::new(vec![account(GITHUB_HOST)]);
    let remotes = vec![remote("upstream", GITHUB_HOST, REPOSITORY_PATH)];
    let result =
        import_provider_observations(&source, &remotes, ForeignStackTool::GhStack, &preview())
            .await
            .unwrap();
    assert_eq!(remotes.len(), 1);
    assert_eq!(result.observations.len(), 1);
    assert_eq!(source.repository_calls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn mismatched_repository_path_and_missing_request_report_reasons() {
    let remotes = vec![remote("origin", GITHUB_HOST, REPOSITORY_PATH)];
    let mut source = FakeSource::new(vec![account(GITHUB_HOST)]);
    source.repository_path = "other/repo";
    let mismatch =
        import_provider_observations(&source, &remotes, ForeignStackTool::GhStack, &preview())
            .await
            .unwrap();
    assert_eq!(mismatch.observations.len(), 0);
    assert_eq!(mismatch.issues.len(), 1);
    assert_eq!(mismatch.issues[0].reason, StackImportVerificationReason::NoMatchingRepository);
    assert!(source.request_calls.lock().unwrap().is_empty());

    source.repository_path = REPOSITORY_PATH;
    source.request_failure = Some(Failure::NotFound);
    let missing =
        import_provider_observations(&source, &remotes, ForeignStackTool::GhStack, &preview())
            .await
            .unwrap();
    assert_eq!(missing.observations.len(), 0);
    assert_eq!(missing.issues.len(), 1);
    assert_eq!(missing.issues[0].reason, StackImportVerificationReason::NotFound);

    source.request_failure = None;
    source.repository_failure = Some(Failure::NotFound);
    let missing_repository =
        import_provider_observations(&source, &remotes, ForeignStackTool::GhStack, &preview())
            .await
            .unwrap();
    assert_eq!(missing_repository.observations.len(), 0);
    assert_eq!(missing_repository.issues.len(), 1);
    assert_eq!(missing_repository.issues[0].reason, StackImportVerificationReason::NotFound);
}

#[tokio::test]
async fn ambiguous_remote_and_unmatched_host_report_local_reasons() {
    let source = FakeSource::new(vec![account(OTHER_HOST)]);
    let remotes = vec![
        remote("first", GITHUB_HOST, REPOSITORY_PATH),
        remote("second", GITHUB_HOST, REPOSITORY_PATH),
    ];
    let no_remote =
        import_provider_observations(&source, &remotes, ForeignStackTool::GhStack, &preview())
            .await
            .unwrap();
    assert_eq!(remotes.len(), 2);
    assert_eq!(no_remote.observations.len(), 0);
    assert_eq!(no_remote.issues.len(), 1);
    assert_eq!(no_remote.issues[0].reason, StackImportVerificationReason::NoRemote);

    let one_remote = vec![remote("origin", GITHUB_HOST, REPOSITORY_PATH)];
    let no_account =
        import_provider_observations(&source, &one_remote, ForeignStackTool::GhStack, &preview())
            .await
            .unwrap();
    assert_eq!(one_remote.len(), 1);
    assert_eq!(no_account.observations.len(), 0);
    assert_eq!(no_account.issues.len(), 1);
    assert_eq!(no_account.issues[0].reason, StackImportVerificationReason::NoMatchingAccount);
    assert!(source.repository_calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn unsupported_remote_reports_unverified_hints_without_provider_access() {
    let source = FakeSource::new(vec![account(GITHUB_HOST)]);
    let remotes = [format!("https://{GITHUB_HOST}/owner"), "/local/fixture.git".to_owned()];
    assert_eq!(remotes.len(), 2);
    for sanitized_url in remotes {
        let remote = vec![RemoteEntry { name: "origin".to_owned(), sanitized_url }];
        let result =
            import_provider_observations(&source, &remote, ForeignStackTool::GhStack, &preview())
                .await
                .expect("unsupported remote remains importable");
        assert!(result.observations.is_empty());
        assert_eq!(result.issues.len(), 1);
        assert_eq!(result.issues[0].reason, StackImportVerificationReason::UnsupportedRemote);
    }
    assert!(source.repository_calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn invalid_preview_aborts_before_provider_access() {
    let source = FakeSource::new(vec![account(GITHUB_HOST)]);
    let remotes = vec![remote("origin", GITHUB_HOST, REPOSITORY_PATH)];
    let result =
        import_provider_observations(&source, &remotes, ForeignStackTool::Graphite, &preview())
            .await;
    assert_eq!(remotes.len(), 1);
    assert!(matches!(result, Err(Error::Validation { .. })));
    assert!(source.repository_calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn provider_failures_report_unverified_reasons_without_aborting_import() {
    let remotes = vec![remote("origin", GITHUB_HOST, REPOSITORY_PATH)];
    let cases = [
        (Failure::Unavailable, StackImportVerificationReason::ProviderUnavailable),
        (Failure::RateLimited, StackImportVerificationReason::RateLimited),
        (Failure::Unauthorized, StackImportVerificationReason::Unauthorized),
        (Failure::Forbidden, StackImportVerificationReason::Forbidden),
        (Failure::Server, StackImportVerificationReason::ServerError),
    ];
    assert!(cases.len() > 1);
    for (failure, reason) in cases {
        let mut source = FakeSource::new(vec![account(GITHUB_HOST)]);
        source.request_failure = Some(failure);
        let result =
            import_provider_observations(&source, &remotes, ForeignStackTool::GhStack, &preview())
                .await
                .unwrap();
        assert_eq!(result.observations.len(), 0);
        assert_eq!(result.issues.len(), 1);
        assert_eq!(result.issues[0].reason, reason);
    }
}

#[tokio::test]
async fn account_and_repository_failures_also_leave_hints_unverified() {
    let remotes = vec![remote("origin", GITHUB_HOST, REPOSITORY_PATH)];
    let mut source = FakeSource::new(vec![account(GITHUB_HOST)]);
    source.account_failure = Some(Failure::Unavailable);
    let account_result =
        import_provider_observations(&source, &remotes, ForeignStackTool::GhStack, &preview())
            .await
            .unwrap();
    assert_eq!(account_result.issues.len(), 1);
    assert_eq!(account_result.issues[0].reason, StackImportVerificationReason::ProviderUnavailable);
    assert!(source.repository_calls.lock().unwrap().is_empty());

    source.account_failure = None;
    source.repository_failure = Some(Failure::RateLimited);
    let repository_result =
        import_provider_observations(&source, &remotes, ForeignStackTool::GhStack, &preview())
            .await
            .unwrap();
    assert_eq!(repository_result.issues.len(), 1);
    assert_eq!(repository_result.issues[0].reason, StackImportVerificationReason::RateLimited);
    assert_eq!(source.repository_calls.lock().unwrap().len(), 1);
}
