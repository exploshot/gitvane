use gitvane_core::stack_land::{
    StackLandProvider, StackLandState, land_with_provider, preview_with_provider,
    recover_with_provider,
};
use providers::contract::dto::{
    BranchAnchor, ChangeRequest, ChangeRequestState, NativeStackMembership, ProviderStack,
    WriteOutcome,
};
use providers::contract::time::Timestamp;
use shared_errors::{Error, StackRejection};
use shared_types::provider::{ProviderKind, ProviderRequestState};
use shared_types::{
    STACK_SCHEMA_VERSION, Stack, StackEdge, StackId, StackNode, StackProvenance,
    StackProviderBinding,
};
use std::collections::BTreeMap;
use std::sync::Mutex;

const TRUNK: &str = "main";
const REMOTE: &str = "origin";
const FIRST: &str = "feature/first";
const SECOND: &str = "feature/second";
const FIRST_NUMBER: u64 = 11;
const SECOND_NUMBER: u64 = 12;
const NATIVE_STACK_NUMBER: u64 = 7;
const TIMESTAMP: i64 = 1_700_000_000;

struct Fixture {
    directory: tempfile::TempDir,
    repository: git2::Repository,
    stack: Stack,
    first_oid: git2::Oid,
}

fn fixture() -> Fixture {
    let directory = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(directory.path()).unwrap();
    repository.remote(REMOTE, "https://example.invalid/repo.git").unwrap();
    let signature = git2::Signature::now("fixture", "fixture@example.invalid").unwrap();
    let tree_oid = repository.treebuilder(None).unwrap().write().unwrap();
    let tree = repository.find_tree(tree_oid).unwrap();
    let root_oid = repository
        .commit(Some("refs/heads/main"), &signature, &signature, "root", &tree, &[])
        .unwrap();
    let root = repository.find_commit(root_oid).unwrap();
    let first_oid = repository
        .commit(Some("refs/heads/feature/first"), &signature, &signature, "first", &tree, &[&root])
        .unwrap();
    let first = repository.find_commit(first_oid).unwrap();
    let second_oid = repository
        .commit(
            Some("refs/heads/feature/second"),
            &signature,
            &signature,
            "second",
            &tree,
            &[&first],
        )
        .unwrap();
    repository.reference("refs/remotes/origin/main", second_oid, true, "fixture trunk").unwrap();
    let stack = Stack {
        id: StackId::new("stack-land-fixture".to_owned()),
        repository_identity: directory.path().to_str().unwrap().to_owned(),
        trunk_branch: TRUNK.to_owned(),
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: vec![
            StackNode {
                branch_name: FIRST.to_owned(),
                tip_oid: first_oid.to_string(),
                provider_binding: Some(binding(FIRST_NUMBER, first_oid)),
            },
            StackNode {
                branch_name: SECOND.to_owned(),
                tip_oid: second_oid.to_string(),
                provider_binding: Some(binding(SECOND_NUMBER, second_oid)),
            },
        ],
        edges: vec![
            StackEdge {
                child_branch: FIRST.to_owned(),
                parent_branch: TRUNK.to_owned(),
                fork_oid: root_oid.to_string(),
                primary: true,
            },
            StackEdge {
                child_branch: SECOND.to_owned(),
                parent_branch: FIRST.to_owned(),
                fork_oid: first_oid.to_string(),
                primary: true,
            },
        ],
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    };
    drop(first);
    drop(root);
    drop(tree);
    Fixture { directory, repository, stack, first_oid }
}

fn binding(number: u64, oid: git2::Oid) -> StackProviderBinding {
    StackProviderBinding {
        provider: ProviderKind::GitHub,
        account_id: "account-1".to_owned(),
        remote_repository_id: "repository-1".to_owned(),
        source_repository_id: None,
        change_request_number: number,
        last_seen_head_oid: oid.to_string(),
        target_branch: TRUNK.to_owned(),
        state: ProviderRequestState::Open,
    }
}

fn request(number: u64, branch: &str, oid: &str, base: &str) -> ChangeRequest {
    let timestamp = Timestamp::from_epoch_seconds(TIMESTAMP).unwrap();
    ChangeRequest {
        id: format!("request-{number}"),
        number,
        title: branch.to_owned(),
        body: String::new(),
        state: ChangeRequestState::Open,
        draft: false,
        author: "fixture".to_owned(),
        source: BranchAnchor {
            repository_id: None,
            full_path: None,
            ref_name: branch.to_owned(),
            commit_oid: Some(oid.to_owned()),
        },
        target: BranchAnchor {
            repository_id: None,
            full_path: None,
            ref_name: base.to_owned(),
            commit_oid: None,
        },
        from_fork: false,
        head_oid: oid.to_owned(),
        base_oid: None,
        changed_files: None,
        web_url: format!("https://example.invalid/pull/{number}"),
        created_at: timestamp.clone(),
        updated_at: timestamp,
        native_stack: Some(NativeStackMembership {
            id: NATIVE_STACK_NUMBER,
            number: NATIVE_STACK_NUMBER,
            base_ref: Some(TRUNK.to_owned()),
            base_oid: None,
            size: None,
            position: None,
        }),
    }
}

struct FakeProvider {
    requests: Mutex<BTreeMap<u64, ChangeRequest>>,
    writes: Mutex<Vec<String>>,
    uncertain_retarget: Option<u64>,
}

impl FakeProvider {
    fn new(stack: &Stack, uncertain_retarget: Option<u64>) -> Self {
        let first = stack.nodes.first().unwrap();
        let second = stack.nodes.get(1).unwrap();
        Self {
            requests: Mutex::new(BTreeMap::from([
                (FIRST_NUMBER, request(FIRST_NUMBER, FIRST, &first.tip_oid, "integration")),
                (SECOND_NUMBER, request(SECOND_NUMBER, SECOND, &second.tip_oid, FIRST)),
            ])),
            writes: Mutex::new(Vec::new()),
            uncertain_retarget,
        }
    }

    fn writes(&self) -> Vec<String> {
        self.writes.lock().unwrap().clone()
    }
}

impl StackLandProvider for FakeProvider {
    fn request(&self, binding: &StackProviderBinding) -> shared_errors::Result<ChangeRequest> {
        Ok(self.requests.lock().unwrap().get(&binding.change_request_number).unwrap().clone())
    }

    fn unstack(
        &self,
        binding: &StackProviderBinding,
        _stack_number: u64,
    ) -> shared_errors::Result<WriteOutcome<ProviderStack>> {
        self.writes.lock().unwrap().push(format!("unstack:{}", binding.change_request_number));
        self.requests
            .lock()
            .unwrap()
            .get_mut(&binding.change_request_number)
            .unwrap()
            .native_stack = None;
        Ok(WriteOutcome::Confirmed(ProviderStack {
            number: NATIVE_STACK_NUMBER,
            base_ref: TRUNK.to_owned(),
            open: true,
            pull_requests: Vec::new(),
        }))
    }

    fn retarget(
        &self,
        binding: &StackProviderBinding,
        _head_oid: &str,
        trunk_branch: &str,
    ) -> shared_errors::Result<WriteOutcome<ChangeRequest>> {
        self.writes.lock().unwrap().push(format!("retarget:{}", binding.change_request_number));
        if self.uncertain_retarget == Some(binding.change_request_number) {
            return Ok(WriteOutcome::uncertain());
        }
        let mut requests = self.requests.lock().unwrap();
        let request = requests.get_mut(&binding.change_request_number).unwrap();
        request.target.ref_name = trunk_branch.to_owned();
        request.state = ChangeRequestState::Merged;
        Ok(WriteOutcome::Confirmed(request.clone()))
    }
}

fn preview(
    fixture: &Fixture,
    provider: &FakeProvider,
) -> gitvane_core::stack_land::StackLandPreview {
    preview_with_provider(
        fixture.directory.path().to_str().unwrap(),
        &fixture.stack,
        REMOTE,
        provider,
    )
    .unwrap()
}

#[test]
fn contained_heads_land_every_pull_request_bottom_up() {
    let fixture = fixture();
    let provider = FakeProvider::new(&fixture.stack, None);
    let plan = preview(&fixture, &provider);
    assert_eq!(plan.requests_bottom_to_top.len(), 2);
    assert_eq!(plan.requests_bottom_to_top[0].branch_name, FIRST);
    assert_eq!(plan.requests_bottom_to_top[1].branch_name, SECOND);
    let receipt = land_with_provider(&plan, &provider);
    assert!(!receipt.recoverable);
    assert_eq!(receipt.results_bottom_to_top.len(), 2);
    assert!(
        receipt.results_bottom_to_top.iter().all(|result| result.state == StackLandState::Merged)
    );
    assert_eq!(
        provider.writes().iter().map(String::as_str).collect::<Vec<_>>(),
        vec!["unstack:11", "retarget:11", "unstack:12", "retarget:12"]
    );
}

#[test]
fn uncontained_head_is_named_before_any_provider_write() {
    let fixture = fixture();
    fixture
        .repository
        .reference("refs/remotes/origin/main", fixture.first_oid, true, "old trunk")
        .unwrap();
    let provider = FakeProvider::new(&fixture.stack, None);
    let error = preview_with_provider(
        fixture.directory.path().to_str().unwrap(),
        &fixture.stack,
        REMOTE,
        &provider,
    )
    .unwrap_err();
    assert!(
        matches!(error, Error::Stack { reason: StackRejection::LandHeadsOutsideTrunk { branches, .. } } if branches == vec![SECOND.to_owned()])
    );
    assert!(provider.writes().is_empty());
}

#[test]
fn partial_provider_failure_is_recoverable_by_readback() {
    let fixture = fixture();
    let provider = FakeProvider::new(&fixture.stack, Some(SECOND_NUMBER));
    let plan = preview(&fixture, &provider);
    let receipt = land_with_provider(&plan, &provider);
    assert!(receipt.recoverable);
    assert_eq!(receipt.results_bottom_to_top.len(), 2);
    assert_eq!(receipt.results_bottom_to_top[0].state, StackLandState::Merged);
    assert_eq!(receipt.results_bottom_to_top[1].state, StackLandState::Uncertain);
    let writes = provider.writes();
    let recovered = recover_with_provider(&plan, &provider);
    assert_eq!(recovered.results_bottom_to_top[0].state, StackLandState::Merged);
    assert_eq!(recovered.results_bottom_to_top[1].state, StackLandState::NotMerged);
    assert_eq!(provider.writes(), writes);
}

#[test]
fn empty_stack_is_refused() {
    let mut fixture = fixture();
    fixture.stack.nodes.clear();
    fixture.stack.edges.clear();
    let provider = FakeProvider {
        requests: Mutex::new(BTreeMap::new()),
        writes: Mutex::new(Vec::new()),
        uncertain_retarget: None,
    };
    let error = preview_with_provider(
        fixture.directory.path().to_str().unwrap(),
        &fixture.stack,
        REMOTE,
        &provider,
    )
    .unwrap_err();
    assert!(matches!(error, Error::Stack { reason: StackRejection::LandEmpty { .. } }));
    assert!(provider.writes().is_empty());
}

#[test]
fn gitlab_is_refused_before_any_provider_write() {
    let mut fixture = fixture();
    let provider = FakeProvider::new(&fixture.stack, None);
    for node in &mut fixture.stack.nodes {
        node.provider_binding.as_mut().unwrap().provider = ProviderKind::GitLab;
    }
    let error = preview_with_provider(
        fixture.directory.path().to_str().unwrap(),
        &fixture.stack,
        REMOTE,
        &provider,
    )
    .unwrap_err();
    assert!(matches!(
        error,
        Error::Stack { reason: StackRejection::LandProviderUnsupported { .. } }
    ));
    assert!(provider.writes().is_empty());
}
