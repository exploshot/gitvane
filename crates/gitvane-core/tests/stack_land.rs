use gitvane_core::stack_commands::{
    NODE_BOUNDARY_CANCELLATION, STACK_SERVICES, StackExecutionScope, StackJobContext,
    StackServices, abort_stack_restack_impl, apply_stack_restack_impl, continue_stack_restack_impl,
    list_incomplete_stack_operations_impl, list_recoverable_stack_operation_candidates_impl,
    preview_stack_restack_impl,
};
use gitvane_core::stack_convert::{stack_to_stored, stack_with_import_to_dto};
use gitvane_core::stack_land::{
    StackLandAction, StackLandApproval, StackLandProvider, StackLandState, StackLandStop,
    StackLandWrite, confirm_listed_with_provider, confirm_stack_land_impl, confirm_with_provider,
    forget_stack_landing_impl, land_with_provider, preview_stack_land_impl, preview_with_provider,
    recall_with_provider, recover_listed_with_provider, recover_stack_land_impl,
    recover_with_provider, recover_with_store, rehearse_with_provider, remembered_stack_landings,
    require_layer_merged_into_trunk,
};
use gitvane_core::stack_submission::{SubmissionConnection, SubmissionProvider};
use providers::contract::dto::{
    BranchAnchor, ChangeRequest, ChangeRequestState, MergeQueueStanding, NativeStackMembership,
    ProviderStack, WriteOutcome,
};
use providers::contract::identity::RemoteRepositoryId;
use providers::contract::time::Timestamp;
use shared_errors::{Error, StackRejection};
use shared_types::provider::{ProviderKind, ProviderRequestState};
use shared_types::{
    JobId, STACK_SCHEMA_VERSION, Stack, StackEdge, StackId, StackNode, StackOperationState,
    StackProvenance, StackProviderBinding,
};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use test_support::commit_blob_tree;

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
const UNREACHABLE: &str = "provider not reachable";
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
    let (directory, repository) = test_support::repository();
    repository.remote(REMOTE, "https://example.invalid/repo.git").unwrap();
    let signature = test_support::signature("fixture", "fixture@example.invalid");
    let root_oid =
        commit_blob_tree(&repository, Some("refs/heads/main"), &[], &[], "root", &signature);
    let first_oid = commit_blob_tree(
        &repository,
        Some("refs/heads/feature/first"),
        &[root_oid],
        &[],
        "first",
        &signature,
    );
    let second_oid = commit_blob_tree(
        &repository,
        Some("refs/heads/feature/second"),
        &[first_oid],
        &[],
        "second",
        &signature,
    );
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
        maintainers_can_edit: None,
        head_oid: oid.to_owned(),
        base_oid: None,
        changed_files: None,
        commit_count: None,
        web_url: format!("https://example.invalid/pull/{number}"),
        created_at: timestamp.clone(),
        updated_at: timestamp,
        display: Default::default(),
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
    queue: Mutex<BTreeMap<u64, MergeQueueStanding>>,
    stop_on_retarget: Option<StackLandStop>,
    unreachable: bool,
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
            queue: Mutex::new(BTreeMap::new()),
            stop_on_retarget: None,
            unreachable: false,
        }
    }

    fn writes(&self) -> Vec<String> {
        self.writes.lock().unwrap().clone()
    }
}

impl StackLandProvider for FakeProvider {
    fn request(&self, binding: &StackProviderBinding) -> shared_errors::Result<ChangeRequest> {
        if self.unreachable {
            return Err(Error::Validation { reason: UNREACHABLE.to_owned() });
        }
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

    fn queue_standing(
        &self,
        binding: &StackProviderBinding,
        _trunk_branch: &str,
    ) -> shared_errors::Result<MergeQueueStanding> {
        Ok(match self.queue.lock().unwrap().get(&binding.change_request_number) {
            Some(standing) => standing.clone(),
            None => MergeQueueStanding::NotRequired,
        })
    }

    fn retarget(
        &self,
        binding: &StackProviderBinding,
        target_branch: &str,
    ) -> shared_errors::Result<WriteOutcome<ChangeRequest>> {
        if let Some(stop) = &self.stop_on_retarget {
            stop.stop();
        }
        self.writes.lock().unwrap().push(format!("retarget:{}", binding.change_request_number));
        let mut requests = self.requests.lock().unwrap();
        let request = requests.get_mut(&binding.change_request_number).unwrap();
        request.target.ref_name = target_branch.to_owned();
        Ok(WriteOutcome::Confirmed(request.clone()))
    }

    fn enqueue(&self, binding: &StackProviderBinding) -> shared_errors::Result<WriteOutcome<()>> {
        self.writes.lock().unwrap().push(format!("enqueue:{}", binding.change_request_number));
        self.queue
            .lock()
            .unwrap()
            .insert(binding.change_request_number, MergeQueueStanding::Queued { position: 1 });
        Ok(WriteOutcome::Confirmed(()))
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
async fn bound_linked_worktree_previews_confirms_and_recovers_land() {
    let fixture = entry_fixture();
    let working = linked_worktree_path(&fixture);
    bound_preview_confirm_and_recover(fixture, working).await;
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
            StackLandApproval { preview: plan.clone(), writes: Vec::new(), queued: None },
            &Default::default(),
        );
        let recover = recover_stack_land_impl(
            store,
            &UnboundProvider,
            &identity,
            &foreign_path,
            StackLandApproval { preview: plan, writes: Vec::new(), queued: None },
            &Default::default(),
        );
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

const THIRD: &str = "feature/third";
const THIRD_NUMBER: u64 = 13;
const FOREIGN_AHEAD_POSITION: i64 = 2;
const REMOVAL_REASON: &str = "failing checks";

fn queued_stack() -> (Fixture, FakeProvider) {
    let mut fixture = fixture();
    let signature = test_support::signature("fixture", "fixture@example.invalid");
    let second_oid = git2::Oid::from_str(&fixture.stack.nodes[1].tip_oid).unwrap();
    let third_oid = commit_blob_tree(
        &fixture.repository,
        Some("refs/heads/feature/third"),
        &[second_oid],
        &[],
        "third",
        &signature,
    );
    let root_oid = fixture.repository.refname_to_id("refs/heads/main").unwrap();
    fixture
        .repository
        .reference("refs/remotes/origin/main", root_oid, true, "queued trunk")
        .unwrap();
    fixture.stack.nodes[0].provider_binding = Some(binding(FIRST_NUMBER, fixture.first_oid, TRUNK));
    fixture.stack.nodes.push(StackNode {
        branch_name: THIRD.to_owned(),
        tip_oid: third_oid.to_string(),
        provider_binding: Some(binding(THIRD_NUMBER, third_oid, SECOND)),
    });
    fixture.stack.edges.push(StackEdge {
        child_branch: THIRD.to_owned(),
        parent_branch: SECOND.to_owned(),
        fork_oid: second_oid.to_string(),
        primary: true,
    });
    let mut provider = FakeProvider::new(&fixture.stack, None);
    provider.live_trunk_tip = root_oid.to_string();
    {
        let mut requests = provider.requests.lock().unwrap();
        requests.insert(THIRD_NUMBER, request(THIRD_NUMBER, THIRD, &third_oid.to_string(), SECOND));
        for request in requests.values_mut() {
            request.native_stack = None;
        }
        requests.get_mut(&FIRST_NUMBER).unwrap().target.ref_name = TRUNK.to_owned();
        let mut queue = provider.queue.lock().unwrap();
        for number in [FIRST_NUMBER, SECOND_NUMBER, THIRD_NUMBER] {
            queue.insert(number, MergeQueueStanding::Absent);
        }
    }
    (fixture, provider)
}

fn merged_by_queue(provider: &mut FakeProvider, number: u64) {
    {
        let mut requests = provider.requests.lock().unwrap();
        let request = requests.get_mut(&number).unwrap();
        request.state = ChangeRequestState::Merged;
        provider.live_trunk_tip = request.head_oid.clone();
    }
    provider.queue.lock().unwrap().insert(number, MergeQueueStanding::Absent);
}

#[test]
fn queued_layers_land_one_after_another() {
    let (fixture, mut provider) = queued_stack();
    let plan = preview(&fixture, &provider);
    assert!(plan.merge_queue);
    assert_eq!(plan.requests_bottom_to_top.len(), 3);
    land_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    recover_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    assert_eq!(provider.writes(), ["enqueue:11"]);
    for number in [FIRST_NUMBER, SECOND_NUMBER] {
        merged_by_queue(&mut provider, number);
        recover_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    }
    merged_by_queue(&mut provider, THIRD_NUMBER);
    let receipt = recover_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    assert!(!receipt.recoverable);
    assert!(
        receipt.results_bottom_to_top.iter().all(|result| result.state == StackLandState::Merged)
    );
    assert_eq!(
        provider.writes(),
        ["enqueue:11", "retarget:12", "enqueue:12", "retarget:13", "enqueue:13"]
    );
}

#[test]
fn layer_thrown_out_of_the_queue_stops_the_rest() {
    let (fixture, mut provider) = queued_stack();
    let plan = preview(&fixture, &provider);
    land_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    merged_by_queue(&mut provider, FIRST_NUMBER);
    recover_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    provider.queue.lock().unwrap().insert(
        SECOND_NUMBER,
        MergeQueueStanding::Removed { reason: Some(REMOVAL_REASON.to_owned()) },
    );
    let receipt = recover_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    let failure = receipt.failure.unwrap();
    assert!(failure.contains(REMOVAL_REASON));
    assert!(failure.contains("back to the merge queue"));
    assert_eq!(receipt.results_bottom_to_top[2].state, StackLandState::Pending);
    assert_eq!(provider.writes(), ["enqueue:11", "retarget:12", "enqueue:12"]);
}

#[test]
fn foreign_pull_request_ahead_only_changes_the_reported_place() {
    let (fixture, provider) = queued_stack();
    let plan = preview(&fixture, &provider);
    land_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    provider
        .queue
        .lock()
        .unwrap()
        .insert(FIRST_NUMBER, MergeQueueStanding::Queued { position: FOREIGN_AHEAD_POSITION });
    let receipt = recover_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    assert_eq!(receipt.results_bottom_to_top[0].queue_position, Some(FOREIGN_AHEAD_POSITION));
    assert_eq!(receipt.results_bottom_to_top[1].state, StackLandState::Pending);
    assert_eq!(provider.writes(), ["enqueue:11"]);
}

#[test]
fn protection_removed_while_waiting_queues_nothing_further() {
    let (fixture, mut provider) = queued_stack();
    let plan = preview(&fixture, &provider);
    land_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    merged_by_queue(&mut provider, FIRST_NUMBER);
    provider.queue.lock().unwrap().insert(SECOND_NUMBER, MergeQueueStanding::NotRequired);
    let receipt = recover_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    assert!(receipt.recoverable);
    assert!(receipt.failure.is_some());
    assert_eq!(provider.writes(), ["enqueue:11"]);
}

#[test]
fn pending_checks_and_conflicts_stop_with_their_own_reason() {
    let (fixture, provider) = queued_stack();
    let plan = preview(&fixture, &provider);
    for (standing, expected) in [
        (
            MergeQueueStanding::ChecksPending,
            StackRejection::LandChecksPending {
                branch_name: FIRST.to_owned(),
                number: FIRST_NUMBER,
            },
        ),
        (
            MergeQueueStanding::Conflicting,
            StackRejection::LandLayerConflicts {
                branch_name: FIRST.to_owned(),
                number: FIRST_NUMBER,
                trunk_branch: TRUNK.to_owned(),
            },
        ),
    ] {
        provider.queue.lock().unwrap().insert(FIRST_NUMBER, standing);
        let receipt = land_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
        assert_eq!(receipt.failure, Some(Error::Stack { reason: expected }.to_string()));
    }
    assert!(provider.writes().is_empty());
}

async fn queued_store(
    fixture: &Fixture,
    provider: &FakeProvider,
) -> (Arc<store::SqlStore>, gitvane_core::stack_land::StackLandPreview) {
    let store = stored_fixture(fixture).await;
    let plan = stored_preview(fixture, provider, &store).await;
    (store, plan)
}

#[tokio::test(flavor = "multi_thread")]
async fn stored_queue_land_continues_after_the_persisted_retarget() {
    let (fixture, mut provider) = queued_stack();
    let (store, plan) = queued_store(&fixture, &provider).await;
    let path = plan.repository_identity.clone();
    confirm_with_provider(&path, &store, &plan, &provider).unwrap();
    merged_by_queue(&mut provider, FIRST_NUMBER);
    recover_with_store(&path, &store, &plan, &provider).unwrap();
    merged_by_queue(&mut provider, SECOND_NUMBER);
    recover_with_store(&path, &store, &plan, &provider).unwrap();
    assert_eq!(
        provider.writes(),
        ["enqueue:11", "retarget:12", "enqueue:12", "retarget:13", "enqueue:13"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn recovery_refuses_a_base_the_preview_did_not_show() {
    let (fixture, provider) = queued_stack();
    let (store, plan) = queued_store(&fixture, &provider).await;
    provider.requests.lock().unwrap().get_mut(&SECOND_NUMBER).unwrap().target.ref_name =
        FIRST_BASE.to_owned();
    let outcome = recover_with_store(&plan.repository_identity, &store, &plan, &provider);
    assert!(matches!(
        outcome,
        Err(Error::Stack { reason: StackRejection::LandPreviewStale { .. } })
    ));
    assert!(provider.writes().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn recovery_refuses_a_reordered_token() {
    let (fixture, provider) = queued_stack();
    let (store, mut plan) = queued_store(&fixture, &provider).await;
    plan.requests_bottom_to_top.reverse();
    let outcome = recover_with_store(&plan.repository_identity, &store, &plan, &provider);
    assert!(matches!(
        outcome,
        Err(Error::Stack { reason: StackRejection::LandPreviewStale { .. } })
    ));
    assert!(provider.writes().is_empty());
}

#[test]
fn layer_merged_into_a_branch_does_not_count_as_landed() {
    let (fixture, mut provider) = queued_stack();
    let plan = preview(&fixture, &provider);
    land_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    merged_by_queue(&mut provider, FIRST_NUMBER);
    provider.requests.lock().unwrap().get_mut(&SECOND_NUMBER).unwrap().state =
        ChangeRequestState::Merged;
    let receipt = recover_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    let expected = StackRejection::LandLayerNotOnTrunk {
        branch_name: SECOND.to_owned(),
        number: SECOND_NUMBER,
        trunk_branch: TRUNK.to_owned(),
    };
    assert_eq!(receipt.failure, Some(Error::Stack { reason: expected }.to_string()));
    assert_eq!(provider.writes(), ["enqueue:11"]);
}

#[test]
fn squashed_lower_layer_stops_before_the_next_one_is_queued() {
    let (fixture, mut provider) = queued_stack();
    let plan = preview(&fixture, &provider);
    land_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    let signature = test_support::signature("fixture", "fixture@example.invalid");
    let root_oid = fixture.repository.refname_to_id("refs/heads/main").unwrap();
    let squashed = commit_blob_tree(
        &fixture.repository,
        Some("refs/heads/squashed"),
        &[root_oid],
        &[],
        "squashed",
        &signature,
    );
    merged_by_queue(&mut provider, FIRST_NUMBER);
    provider.live_trunk_tip = squashed.to_string();
    provider
        .queue
        .lock()
        .unwrap()
        .insert(FIRST_NUMBER, MergeQueueStanding::Merged { commit: squashed.to_string() });
    let receipt = recover_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    assert_eq!(receipt.results_bottom_to_top[0].state, StackLandState::Merged);
    let expected = StackRejection::LandLayerCarriesLower {
        stack_id: plan.stack_id.as_str().to_owned(),
        branch_name: SECOND.to_owned(),
        lower_branch: FIRST.to_owned(),
    };
    assert_eq!(receipt.failure, Some(Error::Stack { reason: expected }.to_string()));
    assert_eq!(provider.writes(), ["enqueue:11"]);
}

#[test]
fn native_layer_leaves_its_stack_before_it_is_queued() {
    let (fixture, provider) = queued_stack();
    provider.requests.lock().unwrap().get_mut(&FIRST_NUMBER).unwrap().native_stack =
        request(FIRST_NUMBER, FIRST, &fixture.stack.nodes[0].tip_oid, TRUNK).native_stack;
    let plan = preview(&fixture, &provider);
    let receipt = land_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    assert!(receipt.results_bottom_to_top[0].unstacked);
    assert_eq!(provider.writes(), ["unstack:11", "enqueue:11"]);
}

struct Restacked;

impl StackJobContext for Restacked {
    fn cancellation_requested(&self) -> shared_errors::Result<bool> {
        Ok(false)
    }

    fn complete_safe_point_cancellation(&self) -> shared_errors::Result<()> {
        Ok(())
    }
}

struct SquashedBottom {
    fixture: Fixture,
    provider: FakeProvider,
    store: Arc<store::SqlStore>,
    path: String,
    root: git2::Oid,
    first: git2::Oid,
    squashed: git2::Oid,
}

async fn squashed_bottom() -> SquashedBottom {
    let mut fixture = entry_fixture();
    test_support::configure_identity(&fixture.repository, "fixture", "fixture@example.invalid");
    let signature = test_support::signature("fixture", "fixture@example.invalid");
    let base = [("base.txt", "base")];
    let lower = [("base.txt", "base"), ("first.txt", "first")];
    let upper = [("base.txt", "base"), ("first.txt", "first"), ("second.txt", "second")];
    let repository = &fixture.repository;
    let commit = |parent: &[git2::Oid], files: &[(&str, &str)], message: &str| {
        commit_blob_tree(repository, None, parent, files, message, &signature)
    };
    let root = commit(&[], &base, "root");
    let first = commit(&[root], &lower, "first");
    let second = commit(&[first], &upper, "second");
    let squashed = commit(&[root], &lower, "squashed");
    point(repository, "refs/heads/main", root);
    point(repository, "refs/remotes/origin/main", root);
    point(repository, "refs/heads/feature/first", first);
    point(repository, "refs/heads/feature/second", second);
    fixture.stack.nodes[0].tip_oid = first.to_string();
    fixture.stack.nodes[0].provider_binding = Some(binding(FIRST_NUMBER, first, TRUNK));
    fixture.stack.nodes[1].tip_oid = second.to_string();
    fixture.stack.nodes[1].provider_binding = Some(binding(SECOND_NUMBER, second, FIRST));
    fixture.stack.edges[0].fork_oid = root.to_string();
    fixture.stack.edges[1].fork_oid = first.to_string();
    let mut provider = FakeProvider::new(&fixture.stack, None);
    provider.live_trunk_tip = root.to_string();
    for (number, request) in provider.requests.lock().unwrap().iter_mut() {
        request.native_stack = None;
        if *number == FIRST_NUMBER {
            request.target.ref_name = TRUNK.to_owned();
        }
        provider.queue.lock().unwrap().insert(*number, MergeQueueStanding::Absent);
    }
    let (store, plan) = queued_store(&fixture, &provider).await;
    let path = fixture.directory.path().to_str().unwrap().to_owned();
    confirm_with_provider(&path, &store, &plan, &provider).unwrap();

    merged_by_queue(&mut provider, FIRST_NUMBER);
    point(repository, "refs/heads/main", squashed);
    point(repository, "refs/remotes/origin/main", squashed);
    provider.live_trunk_tip = squashed.to_string();
    provider
        .queue
        .lock()
        .unwrap()
        .insert(FIRST_NUMBER, MergeQueueStanding::Merged { commit: squashed.to_string() });
    let receipt = recover_with_store(&path, &store, &plan, &provider).unwrap();
    assert!(receipt.failure.unwrap().contains("restack the stack"));

    SquashedBottom { fixture, provider, store, path, root, first, squashed }
}

fn point(repository: &git2::Repository, name: &str, oid: git2::Oid) {
    repository.reference(name, oid, true, "fixture").unwrap();
}

async fn stored_stack(bottom: &SquashedBottom) -> Stack {
    let stored = bottom
        .store
        .load_stack_with_import(
            bottom.fixture.stack.id.as_str().to_owned(),
            bottom.fixture.stack.repository_identity.clone(),
        )
        .await
        .unwrap()
        .unwrap();
    stack_with_import_to_dto(stored).unwrap()
}

fn restack_preview(
    bottom: &SquashedBottom,
    stack: &Stack,
) -> shared_errors::Result<shared_types::StackPreview> {
    let data_dir = tempfile::tempdir().unwrap();
    preview_stack_restack_impl(
        bottom.path.clone(),
        stack.clone(),
        PathBuf::from(&stack.repository_identity),
        data_dir.path(),
    )
}

fn apply_restack(
    bottom: &SquashedBottom,
    stack: Stack,
    restack: shared_types::StackPreview,
) -> shared_errors::Result<shared_types::StackOperation> {
    let scope = StackExecutionScope {
        services: &STACK_SERVICES,
        store: Arc::clone(&bottom.store),
        canonical: PathBuf::from(&bottom.path),
    };
    let job = JobId { query_key: "queued-restack".to_owned(), sequence: 0 };
    apply_stack_restack_impl(scope, stack, restack, job, NODE_BOUNDARY_CANCELLATION, &Restacked)
}

#[tokio::test(flavor = "multi_thread")]
async fn squashed_bottom_layer_leaves_the_stack_and_the_next_one_is_queued() {
    let mut bottom = squashed_bottom().await;
    let merged = stored_stack(&bottom).await;
    let restack = restack_preview(&bottom, &merged).unwrap();
    assert_eq!(restack.leaving_branches, [FIRST]);
    let operation = apply_restack(&bottom, merged, restack).unwrap();
    assert_eq!(operation.state, StackOperationState::Completed);

    let mut submitted = stored_stack(&bottom).await;
    assert_eq!(submitted.nodes.len(), 1);
    assert_eq!(submitted.edges[0].parent_branch, TRUNK);
    let moved = bottom.fixture.repository.refname_to_id("refs/heads/feature/second").unwrap();
    let parent = bottom.fixture.repository.find_commit(moved).unwrap().parent_id(0).unwrap();
    assert_eq!(parent, bottom.squashed);
    submitted.nodes[0].provider_binding = Some(binding(SECOND_NUMBER, moved, TRUNK));
    bottom
        .store
        .write_stack(stack_to_stored(&submitted, TIMESTAMP, TIMESTAMP).unwrap())
        .await
        .unwrap();
    {
        let mut requests = bottom.provider.requests.lock().unwrap();
        let request = requests.get_mut(&SECOND_NUMBER).unwrap();
        request.head_oid = moved.to_string();
        request.target.ref_name = TRUNK.to_owned();
    }
    let mut next =
        preview_with_provider(&bottom.path, &submitted, REMOTE, &bottom.provider).unwrap();
    let identity = submitted.repository_identity.clone();
    next.store_revision = Some(bottom.store.stack_revision(identity).await.unwrap());
    confirm_with_provider(&bottom.path, &bottom.store, &next, &bottom.provider).unwrap();
    assert_eq!(bottom.provider.writes(), ["enqueue:11", "enqueue:12"]);
    bottom.provider.live_trunk_tip = UNKNOWN_TIP_OID.to_owned();
    let receipt = recover_with_provider(&bottom.path, &next, &bottom.provider).unwrap();
    assert!(receipt.failure.unwrap().contains("fetch"));
}

#[tokio::test(flavor = "multi_thread")]
async fn restack_refuses_while_the_local_trunk_lacks_the_merged_layer() {
    let bottom = squashed_bottom().await;
    point(&bottom.fixture.repository, "refs/heads/main", bottom.root);
    let merged = stored_stack(&bottom).await;
    assert!(matches!(
        restack_preview(&bottom, &merged),
        Err(Error::Stack { reason: StackRejection::RestackTrunkBehind { .. } })
    ));
    assert_eq!(stored_stack(&bottom).await, merged);
}

#[tokio::test(flavor = "multi_thread")]
async fn restack_does_not_take_a_reverted_layer_as_held() {
    let bottom = squashed_bottom().await;
    let signature = test_support::signature("fixture", "fixture@example.invalid");
    commit_blob_tree(
        &bottom.fixture.repository,
        Some("refs/heads/main"),
        &[bottom.squashed],
        &[("base.txt", "base")],
        "revert",
        &signature,
    );
    let merged = stored_stack(&bottom).await;
    assert!(matches!(
        restack_preview(&bottom, &merged),
        Err(Error::Stack { reason: StackRejection::RestackTrunkBehind { .. } })
    ));
}

fn crash_on_emptied_stack(
    stack: &Stack,
    created_at_unix_ms: i64,
    updated_at_unix_ms: i64,
) -> shared_errors::Result<store::StackRecord> {
    assert!(!stack.nodes.is_empty(), "crash before completion");
    stack_to_stored(stack, created_at_unix_ms, updated_at_unix_ms)
}

fn fail_on_emptied_stack(
    stack: &Stack,
    created_at_unix_ms: i64,
    updated_at_unix_ms: i64,
) -> shared_errors::Result<store::StackRecord> {
    if stack.nodes.is_empty() {
        return Err(Error::Validation { reason: "interrupted before completion".to_owned() });
    }
    stack_to_stored(stack, created_at_unix_ms, updated_at_unix_ms)
}

async fn apply_restack_of_only_merged_layers(
    stack_to_stored_fault: fn(&Stack, i64, i64) -> shared_errors::Result<store::StackRecord>,
) -> (SquashedBottom, PathBuf, std::thread::Result<bool>) {
    let bottom = squashed_bottom().await;
    let mut merged = stored_stack(&bottom).await;
    merged.nodes.retain(|node| node.branch_name == FIRST);
    merged.edges.retain(|edge| edge.child_branch == FIRST);
    bottom
        .store
        .write_stack(stack_to_stored(&merged, TIMESTAMP, TIMESTAMP).unwrap())
        .await
        .unwrap();
    let restack = restack_preview(&bottom, &merged).unwrap();
    let services = StackServices { stack_to_stored: stack_to_stored_fault, ..STACK_SERVICES };
    let scope = StackExecutionScope {
        services: &services,
        store: Arc::clone(&bottom.store),
        canonical: PathBuf::from(&bottom.path),
    };
    let job = JobId { query_key: "queued-restack".to_owned(), sequence: 0 };
    let identity = PathBuf::from(&merged.repository_identity);
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        apply_stack_restack_impl(
            scope,
            merged,
            restack,
            job,
            NODE_BOUNDARY_CANCELLATION,
            &Restacked,
        )
        .is_err()
    }));
    (bottom, identity, outcome)
}

async fn interrupted_restack_of_only_merged_layers() -> (SquashedBottom, String) {
    let (bottom, identity, outcome) =
        apply_restack_of_only_merged_layers(crash_on_emptied_stack).await;
    assert!(outcome.is_err());
    let mut incomplete =
        list_incomplete_stack_operations_impl(&STACK_SERVICES, &bottom.store, identity)
            .await
            .unwrap();
    assert_eq!(incomplete.len(), 1);
    let operation_id = incomplete.remove(0).id.as_str().to_owned();
    (bottom, operation_id)
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_completion_of_only_merged_layers_is_recoverable_and_aborts_into_completion() {
    let (bottom, identity, outcome) =
        apply_restack_of_only_merged_layers(fail_on_emptied_stack).await;
    assert!(outcome.unwrap());
    let mut candidates =
        list_recoverable_stack_operation_candidates_impl(&STACK_SERVICES, &bottom.store, identity)
            .await
            .unwrap();
    assert_eq!(candidates.len(), 1);
    let failed = candidates.remove(0).operation;
    assert!(matches!(failed.state, StackOperationState::Failed { .. }));
    let job = JobId { query_key: "queued-abort".to_owned(), sequence: 0 };
    let operation = abort_stack_restack_impl(
        &STACK_SERVICES,
        Arc::clone(&bottom.store),
        bottom.path.clone(),
        failed.id.as_str().to_owned(),
        job,
        PathBuf::from(&bottom.path),
        &Restacked,
    )
    .unwrap();
    assert_eq!(operation.state, StackOperationState::Completed);
    assert!(stored_stack(&bottom).await.nodes.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn interrupted_restack_of_only_merged_layers_continues() {
    let (bottom, operation_id) = interrupted_restack_of_only_merged_layers().await;
    let scope = StackExecutionScope {
        services: &STACK_SERVICES,
        store: Arc::clone(&bottom.store),
        canonical: PathBuf::from(&bottom.path),
    };
    let job = JobId { query_key: "queued-continue".to_owned(), sequence: 0 };
    let operation =
        continue_stack_restack_impl(scope, operation_id, FIRST.to_owned(), job, &Restacked)
            .unwrap();
    assert_eq!(operation.state, StackOperationState::Completed);
    assert!(stored_stack(&bottom).await.nodes.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn interrupted_restack_of_only_merged_layers_aborts_into_completion() {
    let (bottom, operation_id) = interrupted_restack_of_only_merged_layers().await;
    let job = JobId { query_key: "queued-abort".to_owned(), sequence: 0 };
    let operation = abort_stack_restack_impl(
        &STACK_SERVICES,
        Arc::clone(&bottom.store),
        bottom.path.clone(),
        operation_id,
        job,
        PathBuf::from(&bottom.path),
        &Restacked,
    )
    .unwrap();
    assert_eq!(operation.state, StackOperationState::Completed);
    assert!(stored_stack(&bottom).await.nodes.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn restack_refuses_a_merged_layer_with_later_commits() {
    let bottom = squashed_bottom().await;
    let signature = test_support::signature("fixture", "fixture@example.invalid");
    commit_blob_tree(
        &bottom.fixture.repository,
        Some("refs/heads/feature/first"),
        &[bottom.first],
        &[("later.txt", "later")],
        "later",
        &signature,
    );
    let merged = stored_stack(&bottom).await;
    let expected =
        StackRejection::RestackMergedLayerChanged { branch_name: FIRST.to_owned(), count: 1 };
    assert!(matches!(
        restack_preview(&bottom, &merged),
        Err(Error::Stack { reason }) if reason == expected
    ));
    assert_eq!(stored_stack(&bottom).await, merged);
}

#[tokio::test(flavor = "multi_thread")]
async fn refused_restack_apply_keeps_the_merged_layer_in_the_record() {
    let bottom = squashed_bottom().await;
    let merged = stored_stack(&bottom).await;
    let mut restack = restack_preview(&bottom, &merged).unwrap();
    restack.affected_refs.clear();
    assert!(apply_restack(&bottom, merged.clone(), restack).is_err());
    assert_eq!(stored_stack(&bottom).await.nodes, merged.nodes);
}

#[test]
fn amended_lower_layer_keeps_the_next_one_out_of_the_queue() {
    let (mut fixture, _) = queued_stack();
    let signature = test_support::signature("fixture", "fixture@example.invalid");
    let root_oid = fixture.repository.refname_to_id("refs/heads/main").unwrap();
    let amended =
        commit_blob_tree(&fixture.repository, None, &[root_oid], &[], "amended first", &signature);
    let squashed =
        commit_blob_tree(&fixture.repository, None, &[root_oid], &[], "squashed", &signature);
    fixture.repository.reference("refs/heads/feature/first", amended, true, "amend").unwrap();
    fixture.stack.nodes[0].tip_oid = amended.to_string();
    fixture.stack.nodes[0].provider_binding = Some(binding(FIRST_NUMBER, amended, TRUNK));
    let mut provider = FakeProvider::new(&fixture.stack, None);
    provider.live_trunk_tip = root_oid.to_string();
    {
        let third_oid = fixture.stack.nodes[2].tip_oid.clone();
        let mut requests = provider.requests.lock().unwrap();
        requests.insert(THIRD_NUMBER, request(THIRD_NUMBER, THIRD, &third_oid, SECOND));
        for request in requests.values_mut() {
            request.native_stack = None;
        }
        requests.get_mut(&FIRST_NUMBER).unwrap().target.ref_name = TRUNK.to_owned();
        let mut queue = provider.queue.lock().unwrap();
        for number in [FIRST_NUMBER, SECOND_NUMBER, THIRD_NUMBER] {
            queue.insert(number, MergeQueueStanding::Absent);
        }
    }
    let plan = preview(&fixture, &provider);
    land_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    merged_by_queue(&mut provider, FIRST_NUMBER);
    provider.live_trunk_tip = squashed.to_string();
    provider
        .queue
        .lock()
        .unwrap()
        .insert(FIRST_NUMBER, MergeQueueStanding::Merged { commit: squashed.to_string() });
    let receipt = recover_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    let expected = StackRejection::LandLayerCarriesLower {
        stack_id: plan.stack_id.as_str().to_owned(),
        branch_name: SECOND.to_owned(),
        lower_branch: FIRST.to_owned(),
    };
    assert_eq!(receipt.failure, Some(Error::Stack { reason: expected }.to_string()));
    assert!(receipt.restack_needed);
    assert_eq!(provider.writes(), ["enqueue:11"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn rehearsal_lists_the_writes_without_making_them() {
    let (fixture, provider) = queued_stack();
    let (_, plan) = queued_store(&fixture, &provider).await;
    let path = plan.repository_identity.clone();
    let rehearsal = rehearse_with_provider(&path, &plan, &provider).unwrap();
    assert_eq!(
        rehearsal.writes[0],
        StackLandWrite {
            branch_name: FIRST.to_owned(),
            change_request_number: FIRST_NUMBER,
            action: StackLandAction::Enqueue,
            later: false,
        }
    );
    assert!(rehearsal.writes[1..].iter().all(|write| write.later));
    assert!(provider.writes().is_empty());

    provider.queue.lock().unwrap().insert(FIRST_NUMBER, MergeQueueStanding::ChecksPending);
    let stopped = rehearse_with_provider(&path, &plan, &provider).unwrap();
    assert!(stopped.writes.is_empty());
    assert!(stopped.stop.is_some());
    let receipt = land_with_provider(&path, &plan, &provider).unwrap();
    assert_eq!(receipt.results_bottom_to_top[0].state, StackLandState::Stopped);
}

#[test]
fn a_fresh_preview_continues_past_a_layer_an_earlier_run_closed() {
    let fixture = fixture();
    let provider = FakeProvider::new(&fixture.stack, None);
    {
        let mut requests = provider.requests.lock().unwrap();
        let first = requests.get_mut(&FIRST_NUMBER).unwrap();
        first.state = ChangeRequestState::Closed;
        first.native_stack = None;
    }
    let plan = preview(&fixture, &provider);
    let receipt = land_with_provider(&plan.repository_identity, &plan, &provider).unwrap();
    assert_eq!(receipt.results_bottom_to_top[0].state, StackLandState::Closed);
    let writes = provider.writes();
    assert!(!writes.is_empty());
    assert!(writes.iter().all(|write| write.ends_with(":12")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_write_that_is_not_on_the_confirmed_list_is_not_made() {
    let (fixture, provider) = queued_stack();
    let (store, plan) = queued_store(&fixture, &provider).await;
    let path = plan.repository_identity.clone();
    let approval = StackLandApproval { preview: plan, writes: Vec::new(), queued: None };
    let receipt =
        confirm_listed_with_provider(&path, &store, approval, &provider, &Default::default())
            .unwrap()
            .receipt;
    assert_eq!(receipt.results_bottom_to_top[0].state, StackLandState::Stopped);
    assert!(receipt.failure.is_some_and(|failure| failure.contains("not on the confirmed list")));
    assert!(provider.writes().is_empty());
}

#[test]
fn a_layer_merged_into_the_layer_below_is_not_marked_as_merged() {
    let fixture = fixture();
    let provider = FakeProvider::new(&fixture.stack, None);
    provider.requests.lock().unwrap().get_mut(&SECOND_NUMBER).unwrap().state =
        ChangeRequestState::Merged;
    let path = fixture.directory.path().to_str().unwrap();
    let refused =
        require_layer_merged_into_trunk(path, &fixture.stack, SECOND, &provider).unwrap_err();
    assert!(matches!(refused, Error::Stack { reason: StackRejection::LandLayerNotOnTrunk { .. } }));
}

async fn approved_queue_landing() -> (Fixture, FakeProvider, Arc<store::SqlStore>, StackLandApproval)
{
    let (fixture, provider) = queued_stack();
    let (store, plan) = queued_store(&fixture, &provider).await;
    let path = plan.repository_identity.clone();
    let writes = rehearse_with_provider(&path, &plan, &provider).unwrap().writes;
    let approval = StackLandApproval { preview: plan, writes, queued: None };
    let started =
        confirm_listed_with_provider(&path, &store, approval, &provider, &Default::default())
            .unwrap();
    (fixture, provider, store, started.approval)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_approved_landing_continues_with_the_listed_writes_only() {
    let (_fixture, mut provider, store, approval) = approved_queue_landing().await;
    let path = approval.preview.repository_identity.clone();
    assert_eq!(approval.writes.len(), 4);
    assert!(approval.writes.iter().all(|write| write.later));
    merged_by_queue(&mut provider, FIRST_NUMBER);
    let next =
        recover_listed_with_provider(&path, &store, approval, &provider, &Default::default())
            .unwrap();
    assert_eq!(provider.writes(), ["enqueue:11", "retarget:12", "enqueue:12"]);
    assert_eq!(next.approval.writes.len(), 2);
    assert_eq!(next.receipt.failure, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn somebody_elses_push_stops_an_approved_landing_before_any_write() {
    let (_fixture, mut provider, store, approval) = approved_queue_landing().await;
    let path = approval.preview.repository_identity.clone();
    merged_by_queue(&mut provider, FIRST_NUMBER);
    provider.requests.lock().unwrap().get_mut(&SECOND_NUMBER).unwrap().head_oid =
        provider.live_trunk_tip.clone();
    assert!(
        recover_listed_with_provider(&path, &store, approval, &provider, &Default::default())
            .is_err()
    );
    assert_eq!(provider.writes(), ["enqueue:11"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_restart_a_fresh_preview_lists_the_remaining_writes_and_makes_none() {
    let (fixture, mut provider, store, _lost) = approved_queue_landing().await;
    merged_by_queue(&mut provider, FIRST_NUMBER);
    let plan = stored_preview(&fixture, &provider, &store).await;
    let path = plan.repository_identity.clone();
    let rehearsal = rehearse_with_provider(&path, &plan, &provider).unwrap();
    assert!(!rehearsal.writes.is_empty());
    assert!(rehearsal.writes.iter().all(|write| write.change_request_number != FIRST_NUMBER));
    assert_eq!(provider.writes(), ["enqueue:11"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_between_retarget_and_enqueue_leaves_the_layer_out_of_the_queue() {
    let (_fixture, mut provider, store, approval) = approved_queue_landing().await;
    let path = approval.preview.repository_identity.clone();
    merged_by_queue(&mut provider, FIRST_NUMBER);
    let stop = StackLandStop::default();
    provider.stop_on_retarget = Some(stop.clone());
    let run = recover_listed_with_provider(&path, &store, approval, &provider, &stop).unwrap();
    assert_eq!(provider.writes(), ["enqueue:11", "retarget:12"]);
    assert!(run.receipt.failure.is_some_and(|failure| failure.contains("was stopped")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_layer_merged_past_the_queue_ends_the_landing() {
    for removal in [Some("manual".to_owned()), None] {
        let (_fixture, mut provider, store, approval) = approved_queue_landing().await;
        let path = approval.preview.repository_identity.clone();
        assert_eq!(approval.queued, Some(FIRST_NUMBER));
        merged_by_queue(&mut provider, FIRST_NUMBER);
        let commit = provider.live_trunk_tip.clone();
        provider
            .queue
            .lock()
            .unwrap()
            .insert(FIRST_NUMBER, MergeQueueStanding::MergedUnproven { commit, removal });
        let outcome =
            recover_listed_with_provider(&path, &store, approval, &provider, &Default::default());
        let message = match outcome {
            Ok(run) => format!("{:?}", run.receipt.failure),
            Err(error) => error.to_string(),
        };
        assert!(message.contains("does not show that the merge queue merged it"), "{message}");
        assert_eq!(provider.writes(), ["enqueue:11"]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queue_merge_the_provider_has_not_finished_showing_keeps_the_landing_waiting() {
    let (_fixture, mut provider, store, approval) = approved_queue_landing().await;
    let path = approval.preview.repository_identity.clone();
    let settle = |provider: &FakeProvider, standing| {
        provider.queue.lock().unwrap().insert(FIRST_NUMBER, standing);
    };
    settle(&provider, MergeQueueStanding::Merging);
    let open =
        recover_listed_with_provider(&path, &store, approval, &provider, &Default::default())
            .unwrap();
    merged_by_queue(&mut provider, FIRST_NUMBER);
    let commit = provider.live_trunk_tip.clone();
    settle(&provider, MergeQueueStanding::MergedUnsettled { commit });
    let merged =
        recover_listed_with_provider(&path, &store, open.approval, &provider, &Default::default())
            .unwrap();
    for run in [&open.receipt, &merged.receipt] {
        assert_eq!(run.failure, None);
        assert!(run.results_bottom_to_top[0].settling);
        assert_eq!(run.results_bottom_to_top[0].state, StackLandState::Queued);
    }
    assert_eq!(merged.approval.queued, Some(FIRST_NUMBER));
    assert_eq!(provider.writes(), ["enqueue:11"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fresh_preview_recognises_the_layer_already_in_the_queue() {
    let (fixture, provider, store, _lost) = approved_queue_landing().await;
    provider.queue.lock().unwrap().insert(FIRST_NUMBER, MergeQueueStanding::Queued { position: 1 });
    let plan = stored_preview(&fixture, &provider, &store).await;
    let path = plan.repository_identity.clone();
    let rehearsal = rehearse_with_provider(&path, &plan, &provider).unwrap();
    assert_eq!(rehearsal.queued, Some(FIRST_NUMBER));
    let approval =
        StackLandApproval { preview: plan, writes: rehearsal.writes, queued: rehearsal.queued };
    confirm_listed_with_provider(&path, &store, approval, &provider, &Default::default()).unwrap();
    assert_eq!(provider.writes(), ["enqueue:11"]);
}

fn remembered(store: &store::SqlStore, identity: &str) -> Vec<StackLandApproval> {
    remembered_stack_landings(store, std::path::Path::new(identity))
        .unwrap()
        .into_iter()
        .map(|(_, approval)| approval.unwrap())
        .collect()
}

fn recalled_states(provider: &FakeProvider, approval: &StackLandApproval) -> Vec<StackLandState> {
    let receipt = recall_with_provider(&approval.preview, provider).unwrap();
    receipt.results_bottom_to_top.iter().map(|result| result.state).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_landing_merged_while_closed_is_recognised_without_a_write() {
    let (_fixture, mut provider, store, approval) = approved_queue_landing().await;
    let identity = approval.preview.repository_identity.clone();
    let [kept]: [StackLandApproval; 1] = remembered(&store, &identity).try_into().unwrap();
    assert_eq!(kept.queued, Some(FIRST_NUMBER));
    assert_eq!(
        recalled_states(&provider, &kept),
        [StackLandState::Queued, StackLandState::NotMerged, StackLandState::NotMerged]
    );
    for number in [FIRST_NUMBER, SECOND_NUMBER, THIRD_NUMBER] {
        merged_by_queue(&mut provider, number);
    }
    assert_eq!(recalled_states(&provider, &kept), [StackLandState::Merged; 3]);
    assert_eq!(provider.writes(), ["enqueue:11"]);
    forget_stack_landing_impl(
        &store,
        std::path::Path::new(&identity),
        kept.preview.stack_id.as_str(),
    )
    .unwrap();
    assert!(remembered(&store, &identity).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_half_merged_landing_continues_from_a_fresh_preview_and_is_then_forgotten() {
    let (fixture, mut provider, store, _lost) = approved_queue_landing().await;
    merged_by_queue(&mut provider, FIRST_NUMBER);
    let plan = stored_preview(&fixture, &provider, &store).await;
    let identity = plan.repository_identity.clone();
    let [kept]: [StackLandApproval; 1] = remembered(&store, &identity).try_into().unwrap();
    assert_eq!(
        recalled_states(&provider, &kept),
        [StackLandState::Merged, StackLandState::NotMerged, StackLandState::NotMerged]
    );
    assert_eq!(provider.writes(), ["enqueue:11"]);
    let writes = rehearse_with_provider(&identity, &plan, &provider).unwrap().writes;
    let approval = StackLandApproval { preview: plan, writes, queued: None };
    let mut run =
        confirm_listed_with_provider(&identity, &store, approval, &provider, &Default::default())
            .unwrap();
    for number in [SECOND_NUMBER, THIRD_NUMBER] {
        assert_eq!(remembered(&store, &identity).len(), 1);
        merged_by_queue(&mut provider, number);
        run = recover_listed_with_provider(
            &identity,
            &store,
            run.approval,
            &provider,
            &Default::default(),
        )
        .unwrap();
    }
    assert!(!run.receipt.recoverable);
    assert!(remembered(&store, &identity).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_layer_removed_from_the_queue_while_closed_is_reported_and_kept() {
    let (_fixture, provider, store, approval) = approved_queue_landing().await;
    let identity = approval.preview.repository_identity.clone();
    provider
        .queue
        .lock()
        .unwrap()
        .insert(FIRST_NUMBER, MergeQueueStanding::Removed { reason: Some("conflict".to_owned()) });
    let receipt = recall_with_provider(&approval.preview, &provider).unwrap();
    assert_eq!(receipt.results_bottom_to_top[0].state, StackLandState::NotMerged);
    assert!(receipt.failure.is_some_and(|failure| failure.contains("conflict")));
    assert_eq!(remembered(&store, &identity).len(), 1);
    assert_eq!(provider.writes(), ["enqueue:11"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pull_request_closed_without_merge_while_closed_is_reported() {
    let (_fixture, provider, store, approval) = approved_queue_landing().await;
    let identity = approval.preview.repository_identity.clone();
    provider.requests.lock().unwrap().get_mut(&FIRST_NUMBER).unwrap().state =
        ChangeRequestState::Closed;
    assert_eq!(recalled_states(&provider, &approval)[0], StackLandState::Closed);
    assert_eq!(remembered(&store, &identity).len(), 1);
    assert_eq!(provider.writes(), ["enqueue:11"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unreachable_provider_leaves_the_remembered_landing() {
    let (_fixture, mut provider, store, approval) = approved_queue_landing().await;
    let identity = approval.preview.repository_identity.clone();
    provider.unreachable = true;
    assert!(recall_with_provider(&approval.preview, &provider).is_err());
    assert_eq!(remembered(&store, &identity).len(), 1);
    assert_eq!(provider.writes(), ["enqueue:11"]);
}
