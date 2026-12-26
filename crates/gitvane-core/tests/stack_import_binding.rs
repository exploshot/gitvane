use git_engine::StackImportPlan;
use gitvane_core::stack_import_binding::{
    ImportProviderFuture, StackImportProviderAccount, StackImportProviderObservation,
    StackImportProviderRepository, StackImportProviderSource, bind_import_hints,
    bind_import_hints_to_stacks, import_provider_observations,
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
use std::sync::Mutex;

const BRANCH: &str = "feature/import";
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
        maintainers_can_edit: None,
        head_oid: HEAD.to_string(),
        base_oid: None,
        changed_files: None,
        commit_count: None,
        web_url: "https://github.com/example/repo/pull/17".to_string(),
        created_at: time.clone(),
        updated_at: time,
        native_stack: None,
        display: Default::default(),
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

const GITHUB_HOST: &str = "github.com";
const REPOSITORY_PATH: &str = "example/repo";

#[derive(Clone, Copy)]
enum Failure {
    Unavailable,
    RateLimited,
    Unauthorized,
    Forbidden,
    Server,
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
        }
    }
}

struct FakeSource {
    accounts: Vec<StackImportProviderAccount>,
    request_failure: Option<Failure>,
    repository_calls: Mutex<Vec<String>>,
}

impl FakeSource {
    fn new(accounts: Vec<StackImportProviderAccount>) -> Self {
        Self { accounts, request_failure: None, repository_calls: Mutex::new(Vec::new()) }
    }
}

impl StackImportProviderSource for FakeSource {
    fn accounts(&self) -> ImportProviderFuture<'_, Vec<StackImportProviderAccount>> {
        Box::pin(async move { Ok(self.accounts.clone()) })
    }

    fn repository<'a>(
        &'a self,
        connection_id: &'a str,
        locator: &'a RepositoryLocator,
    ) -> ImportProviderFuture<'a, StackImportProviderRepository> {
        Box::pin(async move {
            self.repository_calls.lock().unwrap().push(connection_id.to_string());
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
                    full_path: REPOSITORY_PATH.to_string(),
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
        _number: u64,
    ) -> ImportProviderFuture<'a, ChangeRequest> {
        Box::pin(async move {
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
    RemoteEntry {
        name: name.to_string(),
        sanitized_url: format!("https://{host}/{path}.git"),
        for_pull_request: false,
    }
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
        for_pull_request: false,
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
