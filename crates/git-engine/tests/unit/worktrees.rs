use super::{get_worktree_states, get_worktree_states_with_hook};
use crate::repository::{repository_metadata, with_repository_binding};
use git2::{Repository, Signature, WorktreeAddOptions};
use shared_errors::Error;

#[test]
fn bulk_worktree_states_propagates_linked_metadata_race_without_row_error() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let linked = root.path().join("linked");
    let repository = Repository::init(&checkout).expect("repository");
    let signature = Signature::now("Fixture", "fixture@example.test").expect("signature");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("tree");
    let tree = repository.find_tree(tree_id).expect("tree lookup");
    let initial = repository
        .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("initial commit");
    let parent = repository.find_commit(initial).expect("initial lookup");
    let branch = repository.branch("linked", &parent, false).expect("linked branch");
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    repository.worktree("linked", &linked, Some(&options)).expect("linked worktree");
    let checkout = checkout.canonicalize().expect("canonical checkout");
    let linked = linked.canonicalize().expect("canonical linked checkout");
    let selected_metadata =
        repository_metadata(checkout.to_str().expect("checkout path")).expect("selected metadata");
    let linked_metadata =
        repository_metadata(linked.to_str().expect("linked path")).expect("linked metadata");
    let parked = root.path().join("parked-linked");
    let paths = vec![linked.to_str().expect("linked path").to_owned()];
    let registered_population = repository.worktrees().expect("registered worktrees").len();
    assert!(registered_population > 0);
    assert_eq!(paths.len(), registered_population);

    with_repository_binding(&checkout, &selected_metadata, || {
        let raced = get_worktree_states_with_hook(
            checkout.to_str().expect("checkout path"),
            &paths,
            |path| {
                assert_eq!(path, linked.as_path());
                std::fs::rename(&linked, &parked).expect("park linked checkout");
                std::fs::create_dir(&linked).expect("replace linked checkout");
                let failure = with_repository_binding(&linked, &linked_metadata, || Ok(()));
                std::fs::remove_dir(&linked).expect("remove replacement checkout");
                std::fs::rename(&parked, &linked).expect("restore linked checkout");
                failure
            },
        );
        assert!(matches!(raced, Err(Error::RepositoryMetadataChanged { .. })));
        let restored = get_worktree_states(checkout.to_str().expect("checkout path"), &paths)?;
        assert_eq!(restored.len(), registered_population);
        assert!(restored[0].state.is_some());
        assert!(restored[0].error.is_none());
        Ok(())
    })
    .expect("linked state refresh");
}
