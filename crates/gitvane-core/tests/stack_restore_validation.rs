use git_engine::CommitAncestry;
use gitvane_core::stack_commands::stack_restore_validation_refusal;
use shared_errors::{Error, StackRejection};
use shared_types::{
    STACK_SCHEMA_VERSION, Stack, StackDiscoveryState, StackId, StackProvenance,
    StackRestorePointRefusal, StackRestorePointStatus,
};

const UNRELATED_REASON: &str = "unrelated";
const INVALID_REPOSITORY_PATH: &str = "";

struct UnusedAncestry;

impl CommitAncestry for UnusedAncestry {
    fn is_ancestor(&self, _: &str, _: &str) -> Result<bool, Error> {
        Err(Error::Validation { reason: "ancestry must not be queried".to_string() })
    }
}

#[test]
fn stack_validation_error_maps_to_stack_changed_and_other_errors_propagate() {
    let stack = Stack {
        id: StackId::new(String::new()),
        repository_identity: "repository".to_string(),
        trunk_branch: "main".to_string(),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: Vec::new(),
        edges: Vec::new(),
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    };
    let validation = git_engine::validate_stack(&stack, &UnusedAncestry).unwrap_err();
    assert!(matches!(validation, Error::Stack { reason: StackRejection::StackIdEmpty }));
    let changed = stack_restore_validation_refusal(validation).unwrap();
    assert!(matches!(
        changed,
        StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::StackChanged }
    ));

    let other = Error::Validation { reason: UNRELATED_REASON.to_string() };
    let propagated = stack_restore_validation_refusal(other).unwrap_err();
    assert!(matches!(
        propagated,
        Error::Validation { ref reason } if reason == UNRELATED_REASON
    ));
}

#[tokio::test]
async fn missing_repository_returns_stack_listing_with_typed_discovery_unavailable() {
    let directory = tempfile::tempdir().unwrap();
    let missing_repository = directory.path().join("removed-repository");
    let store = store::open_app_sql_store(directory.path()).unwrap();

    let listing = gitvane_core::stack_commands::list_stacks_for_repository_impl(
        &gitvane_core::stack_commands::STACK_SERVICES,
        &store,
        missing_repository.clone(),
        missing_repository.to_str().unwrap().to_owned(),
    )
    .await
    .unwrap();

    assert_eq!(listing.discovery_state, StackDiscoveryState::RepositoryUnavailable);
}

#[test]
fn invalid_repository_path_retains_validation_error_during_stack_discovery() {
    let result = gitvane_core::stack_commands::discover_stack_listing(
        INVALID_REPOSITORY_PATH,
        INVALID_REPOSITORY_PATH,
    );
    assert!(matches!(result, Err(Error::Validation { .. })));
}

#[tokio::test]
async fn stack_discovery_opens_checkout_when_identity_is_git_directory() {
    let directory = tempfile::tempdir().unwrap();
    let checkout = directory.path().join("checkout");
    let repository = git2::Repository::init(&checkout).unwrap();
    repository.set_head("refs/heads/main").unwrap();
    let tree_id = repository.treebuilder(None).unwrap().write().unwrap();
    let tree = repository.find_tree(tree_id).unwrap();
    let author = git2::Signature::now("Stack fixture", "stack@example.invalid").unwrap();
    repository.commit(Some("HEAD"), &author, &author, "initial", &tree, &[]).unwrap();
    let identity = repository.path().canonicalize().unwrap();
    let store = store::open_app_sql_store(directory.path()).unwrap();

    let listing = gitvane_core::stack_commands::list_stacks_for_repository_impl(
        &gitvane_core::stack_commands::STACK_SERVICES,
        &store,
        identity,
        checkout.to_str().unwrap().to_owned(),
    )
    .await
    .unwrap();

    assert_eq!(listing.discovery_state, StackDiscoveryState::Available);

    let removed_checkout = directory.path().join("removed-checkout");
    let unavailable = gitvane_core::stack_commands::list_stacks_for_repository_impl(
        &gitvane_core::stack_commands::STACK_SERVICES,
        &store,
        repository.path().canonicalize().unwrap(),
        removed_checkout.to_str().unwrap().to_owned(),
    )
    .await
    .unwrap();
    assert_eq!(unavailable.discovery_state, StackDiscoveryState::RepositoryUnavailable);
}
