use shared_types::StackDiscoveryState;
use test_support::commit_blob_tree;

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

#[tokio::test]
async fn stack_discovery_opens_checkout_when_identity_is_git_directory() {
    let directory = tempfile::tempdir().unwrap();
    let checkout = directory.path().join("checkout");
    let repository = git2::Repository::init(&checkout).unwrap();
    repository.set_head("refs/heads/main").unwrap();
    let author = test_support::signature("Stack fixture", "stack@example.invalid");
    commit_blob_tree(&repository, Some("HEAD"), &[], &[], "initial", &author);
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
