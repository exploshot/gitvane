use crate::guarded_mutation_execution::execute_mutation;
use crate::guarded_mutation_execution::granted_fixture as fixture;
use shared_types::RevertRequest;
use workspace_runtime::mutations::MutationOperation;

#[tokio::test]
async fn gui_revert_conflict_restores_clean_checkout() {
    let (_root, path, scope, scheduler) = fixture();
    let repo = git2::Repository::open(&path).unwrap();
    let mut config = repo.config().unwrap();
    config.set_str("user.name", "Fixture").unwrap();
    config.set_str("user.email", "fixture@example.test").unwrap();
    drop(config);
    let mut previous = repo.head().unwrap().peel_to_commit().unwrap().id();
    let mut reverted = previous;
    for (content, message) in [("second\n", "second"), ("third\n", "third")] {
        std::fs::write(path.join("file.txt"), content).unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(std::path::Path::new("file.txt")).unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let parent = repo.find_commit(previous).unwrap();
        let signature = repo.signature().unwrap();
        previous =
            repo.commit(Some("HEAD"), &signature, &signature, message, &tree, &[&parent]).unwrap();
        if message == "second" {
            reverted = previous;
        }
    }

    let result = execute_mutation(
        scope,
        &scheduler,
        path.clone(),
        MutationOperation::RevertCommit {
            request: RevertRequest {
                commit_oid: reverted.to_string(),
                mainline_parent_index: Some(1),
            },
        },
        None,
    )
    .await;

    assert!(matches!(result, Err(shared_errors::Error::RevertConflict { .. })));
    assert_eq!(repo.state(), git2::RepositoryState::Clean);
    assert_eq!(repo.head().unwrap().target(), Some(previous));
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    assert!(!index.has_conflicts());
    assert_eq!(std::fs::read_to_string(path.join("file.txt")).unwrap(), "third\n");
}
