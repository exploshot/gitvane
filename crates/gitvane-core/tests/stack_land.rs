use gitvane_core::stack_convert::stack_to_stored;
use gitvane_core::stack_land::{
    StackLandProvider, StackLandState, confirm_stack_land_impl, confirm_with_provider,
    land_with_provider, preview_stack_land_impl, preview_with_provider, recover_stack_land_impl,
    recover_with_provider, recover_with_store,
};
use gitvane_core::stack_submission::{SubmissionConnection, SubmissionProvider};
use providers::contract::dto::{
    BranchAnchor, ChangeRequest, ChangeRequestState, NativeStackMembership, ProviderStack,
    WriteOutcome,
};
use providers::contract::identity::RemoteRepositoryId;
use providers::contract::time::Timestamp;
use shared_errors::{Error, StackRejection};
use shared_types::provider::{ProviderKind, ProviderRequestState};
use shared_types::{
    STACK_SCHEMA_VERSION, Stack, StackEdge, StackId, StackNode, StackProvenance,
    StackProviderBinding,
};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const TRUNK: &str = "main";
const REMOTE: &str = "origin";
const FIRST: &str = "feature/first";
const SECOND: &str = "feature/second";
const FIRST_NUMBER: u64 = 11;
const SECOND_NUMBER: u64 = 12;
const NATIVE_STACK_NUMBER: u64 = 7;
const REPOSITORY_ID: &str = "repository-1";
const FIRST_BASE: &str = "integration";
const TIMESTAMP: i64 = 1_700_000_000;
const FIRST_REQUEST_WRITE_COUNT: usize = 2;
const COMPLETE_PARTIAL_RECOVERY_WRITE_COUNT: usize = 5;
const UNKNOWN_TIP_OID: &str = "ffffffffffffffffffffffffffffffffffffffff";
const LINKED_WORKTREE: &str = "linked-land";
const UNEXPECTED_CONNECTION: &str = "unbound stack requested a provider connection";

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
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: vec![
            StackNode {
                branch_name: FIRST.to_owned(),
                tip_oid: first_oid.to_string(),
                provider_binding: Some(binding(FIRST_NUMBER, first_oid, FIRST_BASE)),
            },
            StackNode {
                branch_name: SECOND.to_owned(),
                tip_oid: second_oid.to_string(),
                provider_binding: Some(binding(SECOND_NUMBER, second_oid, FIRST)),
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

fn binding(number: u64, oid: git2::Oid, target_branch: &str) -> StackProviderBinding {
    StackProviderBinding {
        provider: ProviderKind::GitHub,
        account_id: "account-1".to_owned(),
        remote_repository_id: REPOSITORY_ID.to_owned(),
        source_repository_id: None,
        change_request_number: number,
        last_seen_head_oid: oid.to_string(),
        target_branch: target_branch.to_owned(),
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
            repository_id: Some(RemoteRepositoryId::new(REPOSITORY_ID).unwrap()),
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
        commit_count: None,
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
    uncertain_close: Option<u64>,
    live_trunk_tip: String,
    trunk_tip_after_writes: Option<(usize, String)>,
    store_after_write: Option<(Arc<store::SqlStore>, String, String)>,
    remove_worktree_on_unstack: Option<PathBuf>,
}

impl FakeProvider {
    fn new(stack: &Stack, uncertain_close: Option<u64>) -> Self {
        let first = stack.nodes.first().unwrap();
        let second = stack.nodes.get(1).unwrap();
        Self {
            requests: Mutex::new(BTreeMap::from([
                (FIRST_NUMBER, request(FIRST_NUMBER, FIRST, &first.tip_oid, FIRST_BASE)),
                (SECOND_NUMBER, request(SECOND_NUMBER, SECOND, &second.tip_oid, FIRST)),
            ])),
            writes: Mutex::new(Vec::new()),
            uncertain_close,
            live_trunk_tip: stack.nodes.get(1).unwrap().tip_oid.clone(),
            trunk_tip_after_writes: None,
            store_after_write: None,
            remove_worktree_on_unstack: None,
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

    fn trunk_tip(
        &self,
        _binding: &StackProviderBinding,
        _branch: &str,
    ) -> shared_errors::Result<String> {
        if let Some((count, tip)) = &self.trunk_tip_after_writes
            && self.writes.lock().unwrap().len() >= *count
        {
            return Ok(tip.clone());
        }
        Ok(self.live_trunk_tip.clone())
    }

    fn unstack(
        &self,
        binding: &StackProviderBinding,
        _stack_number: u64,
    ) -> shared_errors::Result<WriteOutcome<ProviderStack>> {
        self.writes.lock().unwrap().push(format!("unstack:{}", binding.change_request_number));
        if let Some(path) = &self.remove_worktree_on_unstack {
            std::fs::remove_dir_all(path).unwrap();
        }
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

    fn close(
        &self,
        binding: &StackProviderBinding,
        _head_oid: &str,
        expected_base: &str,
    ) -> shared_errors::Result<WriteOutcome<ChangeRequest>> {
        self.writes.lock().unwrap().push(format!("close:{}", binding.change_request_number));
        if self.uncertain_close == Some(binding.change_request_number) {
            return Ok(WriteOutcome::uncertain());
        }
        let mut requests = self.requests.lock().unwrap();
        let request = requests.get_mut(&binding.change_request_number).unwrap();
        assert_eq!(request.target.ref_name, expected_base);
        request.state = ChangeRequestState::Closed;
        if binding.change_request_number == FIRST_NUMBER
            && let Some((store, stack_id, repository_identity)) = &self.store_after_write
        {
            let mut stored = gitvane_core::stack_journal::block_on(
                store.load_stack(stack_id.clone(), repository_identity.clone()),
            )?
            .unwrap();
            stored.updated_at_unix_ms += 1;
            gitvane_core::stack_journal::block_on(store.write_stack(stored))?;
        }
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
    let receipt = land_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    assert!(!receipt.recoverable);
    assert_eq!(receipt.results_bottom_to_top.len(), 2);
    assert!(
        receipt.results_bottom_to_top.iter().all(|result| result.state == StackLandState::Closed)
    );
    assert_eq!(
        provider.writes().iter().map(String::as_str).collect::<Vec<_>>(),
        vec!["unstack:11", "close:11", "unstack:12", "close:12"]
    );
}

#[test]
fn fresh_contained_stacked_request_closes_on_old_base_without_retarget() {
    let fixture = fixture();
    let provider = FakeProvider::new(&fixture.stack, None);
    provider.requests.lock().unwrap().get_mut(&FIRST_NUMBER).unwrap().state =
        ChangeRequestState::Merged;
    let plan = preview(&fixture, &provider);
    let receipt = land_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    assert!(!receipt.recoverable);
    assert_eq!(receipt.results_bottom_to_top[1].state, StackLandState::Closed);
    assert!(receipt.results_bottom_to_top[1].unstacked);
    assert!(!receipt.results_bottom_to_top[1].retargeted);
    assert_eq!(provider.writes(), vec!["unstack:12", "close:12"]);
    assert_eq!(provider.requests.lock().unwrap()[&SECOND_NUMBER].target.ref_name, FIRST);
}

#[test]
fn uncontained_head_is_named_before_any_provider_write() {
    let fixture = fixture();
    fixture
        .repository
        .find_branch(&format!("{REMOTE}/{TRUNK}"), git2::BranchType::Remote)
        .unwrap()
        .get_mut()
        .set_target(fixture.first_oid, "old trunk")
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
fn live_trunk_move_refuses_land_before_provider_writes() {
    let fixture = fixture();
    let mut provider = FakeProvider::new(&fixture.stack, None);
    let plan = preview(&fixture, &provider);
    provider.live_trunk_tip = fixture.first_oid.to_string();
    let error = land_with_provider(&plan.repository_identity, &plan, &provider).unwrap_err();
    assert!(matches!(error, Error::Stack { reason: StackRejection::LandPreviewStale { .. } }));
    assert!(provider.writes().is_empty());
}

#[test]
fn live_trunk_rewind_or_unknown_tip_refuses_before_provider_writes() {
    for unknown in [false, true] {
        let fixture = fixture();
        let mut provider = FakeProvider::new(&fixture.stack, None);
        let plan = preview(&fixture, &provider);
        provider.live_trunk_tip =
            if unknown { UNKNOWN_TIP_OID.to_owned() } else { fixture.first_oid.to_string() };
        let error = land_with_provider(&plan.repository_identity, &plan, &provider).unwrap_err();
        if unknown {
            assert!(matches!(
                error,
                Error::Stack { reason: StackRejection::LandTrunkUnavailable { .. } }
            ));
        } else {
            assert!(matches!(
                error,
                Error::Stack { reason: StackRejection::LandPreviewStale { .. } }
            ));
        }
        assert_eq!(provider.writes().len(), 0);
    }
}

#[test]
fn trunk_move_between_requests_stops_with_recoverable_receipt() {
    let fixture = fixture();
    let mut provider = FakeProvider::new(&fixture.stack, None);
    let plan = preview(&fixture, &provider);
    provider.trunk_tip_after_writes =
        Some((FIRST_REQUEST_WRITE_COUNT, fixture.first_oid.to_string()));
    let receipt = land_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    assert!(receipt.recoverable);
    assert_eq!(receipt.results_bottom_to_top[0].state, StackLandState::Closed);
    assert_eq!(receipt.results_bottom_to_top[1].state, StackLandState::Uncertain);
    assert!(
        receipt.failure.as_deref().is_some_and(|failure| failure.contains("no longer matches"))
    );
    assert_eq!(provider.writes(), vec!["unstack:11", "close:11"]);
    assert_eq!(provider.writes().len(), FIRST_REQUEST_WRITE_COUNT);
}

#[test]
fn recovery_refuses_uncontained_head_before_close() {
    let fixture = fixture();
    let mut provider = FakeProvider::new(&fixture.stack, None);
    let mut plan = preview(&fixture, &provider);
    for request in provider.requests.lock().unwrap().values_mut() {
        request.native_stack = None;
        request.target.ref_name = TRUNK.to_owned();
    }
    fixture
        .repository
        .find_branch(&format!("{REMOTE}/{TRUNK}"), git2::BranchType::Remote)
        .unwrap()
        .get_mut()
        .set_target(fixture.first_oid, "old trunk")
        .unwrap();
    plan.trunk_tip_oid = fixture.first_oid.to_string();
    provider.live_trunk_tip = fixture.first_oid.to_string();
    let error = recover_with_provider(&plan.repository_identity, &plan, &provider).unwrap_err();
    assert!(
        matches!(error, Error::Stack { reason: StackRejection::LandHeadsOutsideTrunk { branches, .. } } if branches == vec![SECOND.to_owned()])
    );
    assert_eq!(provider.writes().len(), 0);
}

#[test]
fn recovery_completes_uncertain_unstacked_request_on_old_base() {
    let fixture = fixture();
    let mut provider = FakeProvider::new(&fixture.stack, Some(SECOND_NUMBER));
    provider.requests.lock().unwrap().get_mut(&FIRST_NUMBER).unwrap().state =
        ChangeRequestState::Merged;
    let plan = preview(&fixture, &provider);
    let receipt = land_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    assert!(receipt.recoverable);
    assert_eq!(receipt.results_bottom_to_top[1].state, StackLandState::Uncertain);
    assert!(receipt.results_bottom_to_top[1].unstacked);
    assert_eq!(provider.requests.lock().unwrap()[&SECOND_NUMBER].target.ref_name, FIRST);
    assert_eq!(provider.requests.lock().unwrap()[&SECOND_NUMBER].state, ChangeRequestState::Open);
    provider.uncertain_close = None;
    let recovered = recover_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    assert!(!recovered.recoverable);
    assert_eq!(recovered.results_bottom_to_top[1].state, StackLandState::Closed);
    assert_eq!(provider.writes(), vec!["unstack:12", "close:12", "close:12"]);
    assert_eq!(provider.writes().len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn open_pull_requests_are_closed_and_persisted_as_landed() {
    let fixture = fixture();
    let store = stored_fixture(&fixture).await;
    let provider = FakeProvider::new(&fixture.stack, None);
    let plan = stored_preview(&fixture, &provider, &store).await;
    let (receipt, recovered, writes) = tokio::task::spawn_blocking({
        let store = Arc::clone(&store);
        move || {
            let receipt =
                confirm_with_provider(&plan.repository_identity, &store, &plan, &provider).unwrap();
            let recovered =
                recover_with_store(&plan.repository_identity, &store, &plan, &provider).unwrap();
            (receipt, recovered, provider.writes())
        }
    })
    .await
    .unwrap();
    assert!(!receipt.results_bottom_to_top.is_empty());
    assert!(
        receipt
            .results_bottom_to_top
            .iter()
            .all(|result| { result.state == StackLandState::Closed })
    );
    assert_eq!(writes.len(), 4);
    assert_eq!(writes, vec!["unstack:11", "close:11", "unstack:12", "close:12"]);
    assert!(!recovered.recoverable);
    assert_eq!(recovered.results_bottom_to_top.len(), 2);
    assert_eq!(writes.len(), 4);
    let stored = store
        .load_stack(fixture.stack.id.as_str().to_owned(), fixture.stack.repository_identity.clone())
        .await
        .unwrap()
        .unwrap();
    assert!(stored.nodes.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn recovery_closes_open_pull_requests_already_retargeted_to_trunk() {
    let fixture = fixture();
    let store = stored_fixture(&fixture).await;
    let provider = FakeProvider::new(&fixture.stack, None);
    let plan = stored_preview(&fixture, &provider, &store).await;
    for request in provider.requests.lock().unwrap().values_mut() {
        request.target.ref_name = TRUNK.to_owned();
        request.native_stack = None;
    }
    let (receipt, writes) = tokio::task::spawn_blocking({
        let store = Arc::clone(&store);
        move || {
            let receipt =
                recover_with_store(&plan.repository_identity, &store, &plan, &provider).unwrap();
            (receipt, provider.writes())
        }
    })
    .await
    .unwrap();
    assert!(!receipt.results_bottom_to_top.is_empty());
    assert!(
        receipt
            .results_bottom_to_top
            .iter()
            .all(|result| { result.state == StackLandState::Closed })
    );
    assert_eq!(writes, vec!["close:11", "close:12"]);
    let stored = store
        .load_stack(fixture.stack.id.as_str().to_owned(), fixture.stack.repository_identity.clone())
        .await
        .unwrap()
        .unwrap();
    assert!(stored.nodes.is_empty());
}

#[test]
fn partial_provider_failure_is_recoverable_by_readback() {
    let fixture = fixture();
    let mut provider = FakeProvider::new(&fixture.stack, Some(SECOND_NUMBER));
    let plan = preview(&fixture, &provider);
    let receipt = land_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    assert!(receipt.recoverable);
    assert_eq!(receipt.results_bottom_to_top.len(), 2);
    assert_eq!(receipt.results_bottom_to_top[0].state, StackLandState::Closed);
    assert_eq!(receipt.results_bottom_to_top[1].state, StackLandState::Uncertain);
    let writes = provider.writes();
    provider.uncertain_close = None;
    let recovered = recover_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    assert_eq!(recovered.results_bottom_to_top[0].state, StackLandState::Closed);
    assert_eq!(recovered.results_bottom_to_top[1].state, StackLandState::Closed);
    assert_eq!(writes.len(), 4);
    assert_eq!(provider.writes().len(), 5);
}

#[test]
fn empty_stack_is_refused() {
    let mut fixture = fixture();
    fixture.stack.nodes.clear();
    fixture.stack.edges.clear();
    let provider = FakeProvider {
        requests: Mutex::new(BTreeMap::new()),
        writes: Mutex::new(Vec::new()),
        uncertain_close: None,
        live_trunk_tip: String::new(),
        trunk_tip_after_writes: None,
        store_after_write: None,
        remove_worktree_on_unstack: None,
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

async fn stored_fixture(fixture: &Fixture) -> Arc<store::SqlStore> {
    let store = Arc::new(store::open_app_sql_store(fixture.directory.path()).unwrap());
    store
        .write_stack(stack_to_stored(&fixture.stack, TIMESTAMP, TIMESTAMP).unwrap())
        .await
        .unwrap();
    store
}

struct UnboundProvider;

impl SubmissionProvider for UnboundProvider {
    fn accounts(
        &self,
    ) -> gitvane_core::provider_commands::ProviderFuture<
        '_,
        shared_types::provider::ProviderAccountListing,
    > {
        Box::pin(async {
            Ok(shared_types::provider::ProviderAccountListing {
                accounts: Vec::new(),
                unavailable: Vec::new(),
            })
        })
    }

    fn connection<'a>(
        &'a self,
        _id: &'a str,
    ) -> gitvane_core::provider_commands::ProviderFuture<'a, Arc<dyn SubmissionConnection>> {
        Box::pin(async { Err(Error::Validation { reason: UNEXPECTED_CONNECTION.to_owned() }) })
    }

    fn report_credential_warning(&self, warning: String) {
        panic!("unexpected credential warning: {warning}");
    }
}

fn linked_worktree_path(fixture: &Fixture) -> PathBuf {
    let trunk =
        fixture.repository.find_reference("refs/heads/main").unwrap().peel_to_commit().unwrap();
    let branch =
        fixture.repository.branch(LINKED_WORKTREE, &trunk, false).unwrap().into_reference();
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(&branch));
    let path = fixture.directory.path().join(LINKED_WORKTREE);
    fixture.repository.worktree(LINKED_WORKTREE, &path, Some(&options)).unwrap();
    path
}

fn entry_fixture() -> Fixture {
    let mut fixture = fixture();
    let path = fixture.directory.path().to_str().unwrap();
    fixture.stack.repository_identity =
        git_engine::repository_identity(path).unwrap().to_str().unwrap().to_owned();
    fixture
}

#[tokio::test(flavor = "multi_thread")]
async fn preview_entry_uses_main_and_linked_working_directories() {
    let mut fixture = entry_fixture();
    for node in &mut fixture.stack.nodes {
        node.provider_binding = None;
    }
    let linked = linked_worktree_path(&fixture);
    let store = stored_fixture(&fixture).await;
    let identity = PathBuf::from(&fixture.stack.repository_identity);
    for working in [fixture.directory.path(), linked.as_path()] {
        let store = Arc::clone(&store);
        let identity = identity.clone();
        let working = working.to_path_buf();
        let stack_id = fixture.stack.id.as_str().to_owned();
        let error = tokio::task::spawn_blocking(move || {
            preview_stack_land_impl(&store, &UnboundProvider, &identity, &working, &stack_id)
                .unwrap_err()
        })
        .await
        .unwrap();
        assert!(matches!(
            error,
            Error::Stack { reason: StackRejection::LandBindingMissing { .. } }
        ));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn confirm_entry_uses_main_and_linked_working_directories() {
    let mut fixture = entry_fixture();
    let plan = preview(&fixture, &FakeProvider::new(&fixture.stack, None));
    for node in &mut fixture.stack.nodes {
        node.provider_binding = None;
    }
    let linked = linked_worktree_path(&fixture);
    let store = stored_fixture(&fixture).await;
    let identity = PathBuf::from(&fixture.stack.repository_identity);
    for working in [fixture.directory.path(), linked.as_path()] {
        let store = Arc::clone(&store);
        let identity = identity.clone();
        let working = working.to_path_buf();
        let plan = plan.clone();
        let error = tokio::task::spawn_blocking(move || {
            confirm_stack_land_impl(store, &UnboundProvider, &identity, &working, plan).unwrap_err()
        })
        .await
        .unwrap();
        assert!(matches!(
            error,
            Error::Stack { reason: StackRejection::LandBindingMissing { .. } }
        ));
    }
}

async fn bound_preview_confirm_and_recover(fixture: Fixture, working: PathBuf) {
    let store = stored_fixture(&fixture).await;
    let mut provider = FakeProvider::new(&fixture.stack, Some(SECOND_NUMBER));
    let working_path = working.to_str().unwrap().to_owned();
    let mut plan = preview_with_provider(&working_path, &fixture.stack, REMOTE, &provider).unwrap();
    plan.store_revision =
        Some(store.stack_revision(fixture.stack.repository_identity.clone()).await.unwrap());
    let metadata = git_engine::repository_metadata(&working_path).unwrap();
    let expected_requests = fixture.stack.nodes.len();
    assert!(expected_requests > 0);
    assert_eq!(plan.requests_bottom_to_top.len(), expected_requests);
    let (receipt, recovered, writes) = tokio::task::spawn_blocking({
        let store = Arc::clone(&store);
        move || {
            let receipt = git_engine::with_repository_binding(&working, &metadata, || {
                confirm_with_provider(&working_path, &store, &plan, &provider)
            })
            .unwrap();
            assert!(receipt.results_bottom_to_top[1].unstacked);
            assert_eq!(receipt.results_bottom_to_top[1].state, StackLandState::Uncertain);
            assert_eq!(provider.requests.lock().unwrap()[&SECOND_NUMBER].target.ref_name, FIRST);
            provider.uncertain_close = None;
            let recovered = git_engine::with_repository_binding(&working, &metadata, || {
                recover_with_store(&working_path, &store, &plan, &provider)
            })
            .unwrap();
            (receipt, recovered, provider.writes())
        }
    })
    .await
    .unwrap();
    assert!(receipt.recoverable);
    assert_eq!(receipt.results_bottom_to_top.len(), expected_requests);
    assert!(!recovered.recoverable);
    assert_eq!(recovered.results_bottom_to_top.len(), expected_requests);
    assert!(
        recovered.results_bottom_to_top.iter().all(|result| result.state == StackLandState::Closed)
    );
    assert_eq!(writes.len(), COMPLETE_PARTIAL_RECOVERY_WRITE_COUNT);
    let stored = store
        .load_stack(fixture.stack.id.as_str().to_owned(), fixture.stack.repository_identity.clone())
        .await
        .unwrap()
        .unwrap();
    assert!(stored.nodes.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn bound_main_worktree_previews_confirms_and_recovers_land() {
    let fixture = entry_fixture();
    let working = fixture.directory.path().to_path_buf();
    bound_preview_confirm_and_recover(fixture, working).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn bound_linked_worktree_previews_confirms_and_recovers_land() {
    let fixture = entry_fixture();
    let working = linked_worktree_path(&fixture);
    bound_preview_confirm_and_recover(fixture, working).await;
}

#[test]
fn removed_bound_worktree_refuses_land_and_recovery_after_preview() {
    let fixture = entry_fixture();
    let working = linked_worktree_path(&fixture);
    let repo_path = working.to_str().unwrap();
    let provider = FakeProvider::new(&fixture.stack, None);
    let plan = preview_with_provider(repo_path, &fixture.stack, REMOTE, &provider).unwrap();
    let metadata = git_engine::repository_metadata(repo_path).unwrap();
    std::fs::remove_dir_all(&working).unwrap();
    let land = git_engine::with_repository_binding(&working, &metadata, || {
        land_with_provider(repo_path, &plan, &provider)
    })
    .unwrap_err();
    let recovery = git_engine::with_repository_binding(&working, &metadata, || {
        recover_with_provider(repo_path, &plan, &provider)
    })
    .unwrap_err();
    for error in [land, recovery] {
        assert!(matches!(error, Error::RepositoryPathUnavailable { path } if path == working));
    }
    assert!(provider.writes().is_empty());
}

#[test]
fn removed_bound_worktree_during_land_keeps_typed_error_out_of_receipt() {
    let fixture = entry_fixture();
    let working = linked_worktree_path(&fixture);
    let repo_path = working.to_str().unwrap();
    let mut provider = FakeProvider::new(&fixture.stack, None);
    let plan = preview_with_provider(repo_path, &fixture.stack, REMOTE, &provider).unwrap();
    let metadata = git_engine::repository_metadata(repo_path).unwrap();
    provider.remove_worktree_on_unstack = Some(working.clone());
    let error = git_engine::with_repository_binding(&working, &metadata, || {
        land_with_provider(repo_path, &plan, &provider)
    })
    .unwrap_err();
    assert!(matches!(error, Error::RepositoryPathUnavailable { path } if path == working));
    assert_eq!(provider.writes(), vec![format!("unstack:{FIRST_NUMBER}")]);
}

#[tokio::test(flavor = "multi_thread")]
async fn land_entries_refuse_a_foreign_working_repository_identity() {
    let fixture = entry_fixture();
    let foreign = tempfile::tempdir().unwrap();
    git2::Repository::init(foreign.path()).unwrap();
    let store = stored_fixture(&fixture).await;
    let identity = PathBuf::from(&fixture.stack.repository_identity);
    let plan = preview(&fixture, &FakeProvider::new(&fixture.stack, None));
    let foreign_path = foreign.path().to_path_buf();
    let stack_id = fixture.stack.id.as_str().to_owned();
    let errors = tokio::task::spawn_blocking(move || {
        let preview =
            preview_stack_land_impl(&store, &UnboundProvider, &identity, &foreign_path, &stack_id);
        let confirm = confirm_stack_land_impl(
            Arc::clone(&store),
            &UnboundProvider,
            &identity,
            &foreign_path,
            plan.clone(),
        );
        let recover =
            recover_stack_land_impl(store, &UnboundProvider, &identity, &foreign_path, plan);
        [preview.err(), confirm.err(), recover.err()]
    })
    .await
    .unwrap();
    for error in errors {
        assert!(matches!(
            error,
            Some(Error::Stack { reason: StackRejection::RepositoryIdentityMismatch { .. } })
        ));
    }
}

async fn stored_preview(
    fixture: &Fixture,
    provider: &FakeProvider,
    store: &store::SqlStore,
) -> gitvane_core::stack_land::StackLandPreview {
    let mut plan = preview(fixture, provider);
    plan.store_revision =
        Some(store.stack_revision(fixture.stack.repository_identity.clone()).await.unwrap());
    plan
}

#[tokio::test(flavor = "multi_thread")]
async fn incomplete_operation_refuses_land_before_provider_writes() {
    let fixture = fixture();
    let store = stored_fixture(&fixture).await;
    let provider = FakeProvider::new(&fixture.stack, None);
    let plan = stored_preview(&fixture, &provider, &store).await;
    store
        .begin_stack_operation(store::StackOperationRecord {
            id: store::RecordId::generate().unwrap(),
            stack_id: fixture.stack.id.as_str().to_owned(),
            repository_identity: fixture.stack.repository_identity.clone(),
            kind: store::StoredStackOperationKind::Restack,
            state: store::StackOperationStateRecord::Running,
            steps: Vec::new(),
            merge_base_collapses: Vec::new(),
            created_at_unix_ms: TIMESTAMP,
            updated_at_unix_ms: TIMESTAMP,
        })
        .await
        .unwrap();
    let (attempt, writes) = tokio::task::spawn_blocking(move || {
        let attempt = confirm_with_provider(&plan.repository_identity, &store, &plan, &provider);
        (attempt, provider.writes())
    })
    .await
    .unwrap();
    assert!(matches!(
        attempt,
        Err(Error::Stack { reason: StackRejection::IncompleteOperationsBlockWrite { .. } })
    ));
    assert!(writes.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn changed_store_revision_refuses_land_before_provider_writes() {
    let fixture = fixture();
    let store = stored_fixture(&fixture).await;
    let provider = FakeProvider::new(&fixture.stack, None);
    let plan = stored_preview(&fixture, &provider, &store).await;
    let mut changed = store
        .load_stack(fixture.stack.id.as_str().to_owned(), fixture.stack.repository_identity.clone())
        .await
        .unwrap()
        .unwrap();
    changed.updated_at_unix_ms += 1;
    store.write_stack(changed).await.unwrap();
    let (attempt, writes) = tokio::task::spawn_blocking(move || {
        let attempt = confirm_with_provider(&plan.repository_identity, &store, &plan, &provider);
        (attempt, provider.writes())
    })
    .await
    .unwrap();
    assert!(matches!(
        attempt,
        Err(Error::Stack { reason: StackRejection::LandPreviewStale { .. } })
    ));
    assert!(writes.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn partial_land_preserves_closed_branch_target() {
    let fixture = fixture();
    let store = stored_fixture(&fixture).await;
    let provider = FakeProvider::new(&fixture.stack, Some(SECOND_NUMBER));
    let plan = stored_preview(&fixture, &provider, &store).await;
    let receipt = tokio::task::spawn_blocking({
        let store = Arc::clone(&store);
        move || confirm_with_provider(&plan.repository_identity, &store, &plan, &provider).unwrap()
    })
    .await
    .unwrap();
    assert!(receipt.recoverable);
    assert_eq!(receipt.results_bottom_to_top[0].state, StackLandState::Closed);
    assert!(!receipt.results_bottom_to_top[0].retargeted);
    let stored = store
        .load_stack(fixture.stack.id.as_str().to_owned(), fixture.stack.repository_identity.clone())
        .await
        .unwrap()
        .unwrap();
    let first = stored.nodes.iter().find(|node| node.branch_name == FIRST).unwrap();
    let binding = first.provider_binding.as_ref().unwrap();
    assert_eq!(binding.target_branch, FIRST_BASE);
    assert_eq!(binding.state, store::StoredProviderRequestState::Merged);
}

#[tokio::test(flavor = "multi_thread")]
async fn store_conflict_after_provider_writes_returns_recoverable_receipt() {
    let fixture = fixture();
    let store = stored_fixture(&fixture).await;
    let mut provider = FakeProvider::new(&fixture.stack, None);
    let plan = stored_preview(&fixture, &provider, &store).await;
    provider.store_after_write = Some((
        Arc::clone(&store),
        fixture.stack.id.as_str().to_owned(),
        fixture.stack.repository_identity.clone(),
    ));
    let (receipt, recovered) = tokio::task::spawn_blocking({
        let store = Arc::clone(&store);
        move || {
            let receipt =
                confirm_with_provider(&plan.repository_identity, &store, &plan, &provider).unwrap();
            let recovered =
                recover_with_store(&plan.repository_identity, &store, &plan, &provider).unwrap();
            (receipt, recovered)
        }
    })
    .await
    .unwrap();
    assert!(receipt.recoverable);
    assert!(receipt.failure.is_some());
    assert_eq!(receipt.results_bottom_to_top.len(), 2);
    assert!(
        receipt.results_bottom_to_top.iter().all(|result| result.unstacked && !result.retargeted)
    );
    assert!(!recovered.recoverable);
    let stored = store
        .load_stack(fixture.stack.id.as_str().to_owned(), fixture.stack.repository_identity.clone())
        .await
        .unwrap()
        .unwrap();
    assert!(stored.nodes.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn duplicated_preview_entry_is_refused_without_writes_or_store_changes() {
    let fixture = fixture();
    let store = stored_fixture(&fixture).await;
    let provider = Arc::new(FakeProvider::new(&fixture.stack, None));
    let mut plan = stored_preview(&fixture, &provider, &store).await;
    plan.requests_bottom_to_top[1] = plan.requests_bottom_to_top[0].clone();
    let (attempt, recovery) = tokio::task::spawn_blocking({
        let store = Arc::clone(&store);
        let provider = Arc::clone(&provider);
        let recovery_plan = plan.clone();
        move || {
            let attempt =
                confirm_with_provider(&plan.repository_identity, &store, &plan, provider.as_ref());
            let recovery = recover_with_store(
                &recovery_plan.repository_identity,
                &store,
                &recovery_plan,
                provider.as_ref(),
            );
            (attempt, recovery)
        }
    })
    .await
    .unwrap();
    assert!(matches!(
        attempt,
        Err(Error::Stack { reason: StackRejection::LandPreviewStale { .. } })
    ));
    assert!(matches!(
        recovery,
        Err(Error::Stack { reason: StackRejection::LandPreviewStale { .. } })
    ));
    assert_eq!(provider.writes().len(), 0);
    let stored = store
        .load_stack(fixture.stack.id.as_str().to_owned(), fixture.stack.repository_identity.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.nodes.len(), 2);
    assert_eq!(
        stored.nodes.iter().map(|node| node.branch_name.as_str()).collect::<Vec<_>>(),
        vec![FIRST, SECOND]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn recovery_accepts_fast_forwarded_trunk_after_partial_land() {
    let fixture = fixture();
    let store = stored_fixture(&fixture).await;
    let mut provider = Arc::new(FakeProvider::new(&fixture.stack, Some(SECOND_NUMBER)));
    let plan = stored_preview(&fixture, &provider, &store).await;
    let first = fixture
        .repository
        .find_commit(fixture.repository.refname_to_id("refs/remotes/origin/main").unwrap())
        .unwrap();
    let tree = first.tree().unwrap();
    let signature = git2::Signature::now("fixture", "fixture@example.invalid").unwrap();
    let fast_forward_tip = fixture
        .repository
        .commit(None, &signature, &signature, "trunk fast-forward", &tree, &[&first])
        .unwrap();
    drop(tree);
    drop(first);
    let initial = tokio::task::spawn_blocking({
        let store = Arc::clone(&store);
        let provider = Arc::clone(&provider);
        let plan = plan.clone();
        move || {
            confirm_with_provider(&plan.repository_identity, &store, &plan, provider.as_ref())
                .unwrap()
        }
    })
    .await
    .unwrap();
    assert!(initial.recoverable);
    fixture
        .repository
        .reference("refs/remotes/origin/main", fast_forward_tip, true, "fast-forward trunk")
        .unwrap();
    let provider_mut = Arc::get_mut(&mut provider).unwrap();
    provider_mut.live_trunk_tip = fast_forward_tip.to_string();
    provider_mut.uncertain_close = None;
    let recovered = tokio::task::spawn_blocking({
        let store = Arc::clone(&store);
        let provider = Arc::clone(&provider);
        let plan = plan.clone();
        move || {
            recover_with_store(&plan.repository_identity, &store, &plan, provider.as_ref()).unwrap()
        }
    })
    .await
    .unwrap();
    assert!(!recovered.recoverable);
    assert_eq!(provider.writes().len(), COMPLETE_PARTIAL_RECOVERY_WRITE_COUNT);
    assert_eq!(
        provider.writes(),
        vec!["unstack:11", "close:11", "unstack:12", "close:12", "close:12",]
    );
    let stored = store
        .load_stack(fixture.stack.id.as_str().to_owned(), fixture.stack.repository_identity.clone())
        .await
        .unwrap()
        .unwrap();
    assert!(stored.nodes.is_empty());
}

#[test]
fn fork_source_repository_is_refused_in_preview_land_and_recovery() {
    let fixture = fixture();
    let provider = FakeProvider::new(&fixture.stack, None);
    let plan = preview(&fixture, &provider);
    provider.requests.lock().unwrap().get_mut(&FIRST_NUMBER).unwrap().source.repository_id =
        Some(RemoteRepositoryId::new("fork-repository").unwrap());
    let error = preview_with_provider(
        fixture.directory.path().to_str().unwrap(),
        &fixture.stack,
        REMOTE,
        &provider,
    )
    .unwrap_err();
    assert!(matches!(
        error,
        Error::Stack {
            reason: StackRejection::LandSourceRepositoryMismatch {
                branch_name,
                number: FIRST_NUMBER
            }
        } if branch_name == FIRST
    ));
    let landed = land_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    assert_eq!(landed.results_bottom_to_top[0].state, StackLandState::Uncertain);
    let recovered = recover_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    assert_eq!(recovered.results_bottom_to_top[0].state, StackLandState::Uncertain);
    assert!(provider.writes().is_empty());
}
