use std::path::Path;

use shared_errors::Error;
use workspace_runtime::repository_scope::{
    repository_identity_from_directory, GrantSource, RepositoryScope,
};

fn fixture() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let root = tempfile::tempdir().expect("temporary root");
    let main = root.path().join("main");
    let linked = root.path().join("linked");
    let repository = git2::Repository::init(&main).expect("main checkout");
    std::fs::write(main.join("tracked.txt"), "fixture\n").expect("tracked file");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new("tracked.txt")).expect("indexed file");
    let tree = repository.find_tree(index.write_tree().expect("tree id")).expect("tree");
    let signature = git2::Signature::now("Fixture", "fixture@example.test").expect("signature");
    repository
        .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("initial commit");
    repository.worktree("linked", &linked, None).expect("linked checkout");
    (root, main, linked)
}

fn grant(scope: &RepositoryScope, path: &Path) {
    let identity = repository_identity_from_directory(path).expect("directory identity");
    scope.grant_repository_identity(identity, path, GrantSource::UserDialog).expect("grant");
}

#[test]
fn admitted_main_and_linked_checkout_resolve_through_the_gitdir_file() {
    let (root, main, linked) = fixture();
    assert!(main.join(".git").is_dir());
    assert!(linked.join(".git").is_file());
    let listed = git_engine::list_worktrees(main.to_str().expect("main path")).expect("worktrees");
    const EXPECTED_WORKTREES: usize = 2;
    assert!(listed.len() >= EXPECTED_WORKTREES);
    assert_eq!(listed.len(), EXPECTED_WORKTREES);

    let scope = RepositoryScope::default();
    grant(&scope, &main);
    let nonrepository = root.path().join("nonrepository");
    std::fs::create_dir(&nonrepository).expect("nonrepository directory");
    grant(&scope, &nonrepository);
    let main_admission = scope.admit(&main).expect("main admission");
    let linked_admission = scope.admit(&linked).expect("linked admission");
    assert_eq!(main_admission.common(), linked_admission.common());
    scope.validate_repository_admission(&main_admission).expect("main validation");
    scope.validate_repository_admission(&linked_admission).expect("linked validation");

    let unrelated = root.path().join("unrelated");
    git2::Repository::init(&unrelated).expect("unrelated checkout");
    assert!(matches!(scope.admit(&unrelated), Err(Error::RepositoryNotInSession { .. })));
}

#[test]
fn granted_linked_checkout_can_admit_the_registered_main_checkout() {
    let (_root, main, linked) = fixture();
    assert!(linked.join(".git").is_file());
    let scope = RepositoryScope::default();
    grant(&scope, &linked);
    let linked_admission = scope.admit(&linked).expect("linked admission");
    let main_admission = scope.admit(&main).expect("main admission");
    assert_eq!(main_admission.common(), linked_admission.common());
    scope.validate_repository_admission(&main_admission).expect("main validation");
}

#[test]
fn linked_grant_refuses_a_gitdir_rewritten_to_an_unrelated_repository() {
    let (root, main, linked) = fixture();
    let unrelated = root.path().join("unrelated");
    git2::Repository::init(&unrelated).expect("unrelated repository");
    let scope = RepositoryScope::default();
    grant(&scope, &main);
    let admitted = scope.admit(&linked).expect("linked admission");
    let original_identity =
        repository_identity_from_directory(&linked).expect("directory identity");
    std::fs::write(linked.join(".git"), format!("gitdir: {}\n", unrelated.join(".git").display()))
        .expect("rewrite gitdir");
    assert_eq!(
        repository_identity_from_directory(&linked).expect("same directory"),
        original_identity
    );
    assert!(matches!(scope.admit(&linked), Err(Error::RepositoryNotInSession { .. })));
    assert!(matches!(
        scope.validate_repository_admission(&admitted),
        Err(Error::RepositoryNotInSession { .. })
    ));
    assert!(scope.admit(&main).is_ok());
}

#[test]
fn a_gitdir_file_pointing_to_separate_metadata_is_a_valid_main_checkout() {
    let root = tempfile::tempdir().expect("temporary root");
    let checkout = root.path().join("checkout");
    let metadata = root.path().join("metadata.git");
    std::fs::create_dir(&checkout).expect("checkout directory");
    let output = std::process::Command::new("git")
        .arg("init")
        .arg("--separate-git-dir")
        .arg(&metadata)
        .arg(&checkout)
        .output()
        .expect("git init");
    assert!(output.status.success());
    assert!(checkout.join(".git").is_file());
    assert!(metadata.is_dir());
    let scope = RepositoryScope::default();
    grant(&scope, &checkout);
    let admission = scope.admit(&checkout).expect("separate gitdir admission");
    let canonical_metadata = metadata.canonicalize().expect("metadata path");
    assert_eq!(admission.common(), canonical_metadata.as_path());
    scope.validate_repository_admission(&admission).expect("separate gitdir validation");
}

#[test]
fn a_stale_saved_checkout_has_a_specific_error_and_cannot_be_admitted() {
    let (root, main, linked) = fixture();
    let scope = RepositoryScope::default();
    grant(&scope, &main);
    std::fs::remove_dir_all(&linked).expect("remove linked checkout");
    assert!(!linked.exists());
    let error = scope.admit(&linked).expect_err("stale selection");
    assert!(matches!(error, Error::RepositoryPathUnavailable { path } if path == linked));
    assert!(scope.admit(&main).is_ok());
    assert!(matches!(
        scope.admit(&root.path().join("unrelated")),
        Err(Error::RepositoryPathUnavailable { .. })
    ));
}
