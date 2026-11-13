use std::path::Path;
use std::sync::{Arc, Barrier};
use std::thread;

use shared_errors::Error;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::{ReadOperation, ReadResult, ReadServices, execute_read};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, RestoredGrant, repository_identity_from_directory,
};

const EXPECTED_WORKTREES: usize = 2;
const EXPECTED_GRANTS: usize = 2;
const GRANT_RACE_ATTEMPTS: usize = 256;
const SIBLING_ORDER_ATTEMPTS: usize = 32;
const EXPECTED_SIBLING_GRANTS: usize = 2;
const LINKED_NAME: &str = "linked";
const FRESH_NAME: &str = "fresh";
const REMOVED_NAME: &str = "removed";
const PRESENT_NAME: &str = "present";
const EXPECTED_OUTSIDE_WORKTREES: usize = 4;
const CORRUPT_HEAD: &str = "corrupt";
const SIBLING_NAME: &str = "sibling";
const EXPECTED_READABLE_WORKTREES: usize = 2;

#[test]
fn linked_checkout_batch_grants_registered_paths_and_rejects_unrelated_paths() {
    let (root, main, linked) = fixture();
    let repository = git2::Repository::open(&main).expect("main repository");
    let second = root.path().join("second");
    repository.worktree("second", &second, None).expect("second linked checkout");
    let unrelated = root.path().join("unrelated");
    git2::Repository::init(&unrelated).expect("unrelated repository");
    let scope = RepositoryScope::default();
    grant(&scope, &main);
    let common = git_engine::repository_identity(main.to_str().expect("main path"))
        .expect("common directory");
    let paths = [linked.as_path(), second.as_path()];
    scope.grant_linked_worktrees(&main, &common, &paths).expect("batch grant");
    for path in paths {
        let identity = repository_identity_from_directory(path).expect("linked identity");
        assert_eq!(
            scope.lookup(&identity).expect("linked lookup").expect("linked grant").granted,
            GrantSource::LinkedWorktree
        );
        assert!(scope.admit(path).is_ok());
    }
    assert!(matches!(
        scope.grant_linked_worktrees(&main, &common, &[unrelated.as_path()]),
        Err(Error::RepositoryNotInSession { .. })
    ));
    assert_eq!(scope.list().expect("grants").len(), paths.len() + 1);
}

#[test]
fn a_path_that_is_not_a_worktree_of_the_repository_is_refused_access() {
    let (root, main, linked) = fixture();
    let unrelated = root.path().join("unrelated");
    git2::Repository::init(&unrelated).expect("unrelated repository");
    let removed = root.path().join("removed");
    let nested = main.join("nested");
    std::fs::create_dir(&nested).expect("nested directory");
    let scope = RepositoryScope::default();
    grant(&scope, &main);
    assert!(scope.admit(&linked).is_ok());
    let refused = [unrelated, removed, nested];
    let refusals = refused
        .iter()
        .filter(|path| matches!(scope.admit(path), Err(Error::RepositoryNotInSession { .. })))
        .count();
    assert!(refusals > 0);
    assert_eq!(refusals, refused.len());
}

#[test]
fn concurrent_linked_grant_preserves_explicit_grant() {
    let (_root, main, linked) = fixture();
    let identity = repository_identity_from_directory(&linked).expect("linked identity");
    let common = git_engine::repository_identity(main.to_str().expect("main path"))
        .expect("common directory");
    for _ in 0..GRANT_RACE_ATTEMPTS {
        let scope = RepositoryScope::default();
        let barrier = Barrier::new(2);
        thread::scope(|threads| {
            threads.spawn(|| {
                barrier.wait();
                scope.grant_linked_worktree(&common, &linked).expect("linked grant");
            });
            threads.spawn(|| {
                barrier.wait();
                scope
                    .grant_repository_identity(identity.clone(), &linked, GrantSource::UserDialog)
                    .expect("explicit grant");
            });
        });
        assert_eq!(
            scope.lookup(&identity).expect("grant lookup").expect("grant").granted,
            GrantSource::UserDialog
        );
    }
}

#[test]
fn rejected_linked_worktree_batch_does_not_grant_earlier_paths() {
    let (root, main, linked) = fixture();
    let unrelated = root.path().join("unrelated");
    git2::Repository::init(&unrelated).expect("unrelated repository");
    let scope = RepositoryScope::default();
    grant(&scope, &main);
    let common = git_engine::repository_identity(main.to_str().expect("main path"))
        .expect("common directory");
    let paths = [linked.as_path(), unrelated.as_path()];
    assert!(paths.len() >= EXPECTED_WORKTREES);

    assert!(matches!(
        scope.grant_linked_worktrees(&main, &common, &paths),
        Err(Error::RepositoryNotInSession { .. })
    ));

    let grants = scope.list().expect("source grant remains");
    assert!(!grants.is_empty());
    assert_eq!(grants.len(), 1);
    let linked_identity = repository_identity_from_directory(&linked).expect("linked identity");
    assert!(scope.lookup(&linked_identity).expect("linked lookup").is_none());
}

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
    assert!(listed.len() >= EXPECTED_WORKTREES);
    assert_eq!(listed.len(), EXPECTED_WORKTREES);

    let scope = RepositoryScope::default();
    grant(&scope, &main);
    let nonrepository = root.path().join("nonrepository");
    std::fs::create_dir(&nonrepository).expect("nonrepository directory");
    let identity = repository_identity_from_directory(&nonrepository).expect("directory identity");
    assert!(
        scope.grant_repository_identity(identity, &nonrepository, GrantSource::UserDialog).is_err()
    );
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
fn replaced_repository_metadata_is_typed_unavailable() {
    let (root, main, _) = fixture();
    let scope = RepositoryScope::default();
    grant(&scope, &main);
    let admitted = scope.admit(&main).expect("original admission");
    std::fs::rename(main.join(".git"), root.path().join("original-git"))
        .expect("displace repository metadata");
    let replacement = root.path().join("replacement");
    git2::Repository::init(&replacement).expect("replacement repository metadata");
    std::fs::write(main.join(".git"), format!("gitdir: {}\n", replacement.join(".git").display()))
        .expect("repoint repository metadata");
    assert!(matches!(
        scope.validate_repository_admission(&admitted),
        Err(Error::RepositoryPathUnavailable { path }) if path == main
    ));
}

#[test]
fn granted_repository_identity_lookup_errors_are_propagated_during_worktree_admission() {
    let (root, main, source) = fixture();
    let candidate = root.path().join("candidate");
    git2::Repository::open(&main)
        .expect("main repository")
        .worktree("candidate", &candidate, None)
        .expect("candidate linked checkout");
    let scope = RepositoryScope::default();
    grant(&scope, &source);
    let missing_gitdir = root.path().join("missing-gitdir");
    std::fs::write(source.join(".git"), format!("gitdir: {}\n", missing_gitdir.display()))
        .expect("invalidate granted repository gitdir");
    assert!(matches!(
        git_engine::repository_identity(source.to_str().expect("source path")),
        Err(error) if shared_errors::is_repository_unavailable_code(error.code())
    ));

    assert!(matches!(
        scope.admit(&candidate),
        Err(error) if shared_errors::is_repository_unavailable_code(error.code())
    ));
}

#[test]
fn unreadable_grant_does_not_block_a_matching_worktree_grant() {
    let (root, main, source) = fixture();
    let stale = root.path().join("stale");
    let candidate = root.path().join("candidate");
    let repository = git2::Repository::open(&main).expect("main repository");
    git2::Repository::init(&stale).expect("unrelated repository");
    repository.worktree("candidate", &candidate, None).expect("candidate linked checkout");
    let scope = RepositoryScope::default();
    grant(&scope, &source);
    grant(&scope, &stale);
    let grants = scope.list().expect("grants");
    assert_eq!(grants.len(), EXPECTED_GRANTS);
    let missing_gitdir = root.path().join("missing-gitdir");
    std::fs::rename(stale.join(".git"), stale.join(".git-unavailable"))
        .expect("invalidate unrelated repository metadata");
    std::fs::write(stale.join(".git"), format!("gitdir: {}\n", missing_gitdir.display()))
        .expect("invalidate granted repository gitdir");
    assert!(matches!(
        git_engine::repository_identity(stale.to_str().expect("source path")),
        Err(error) if shared_errors::is_repository_unavailable_code(error.code())
    ));

    let admission = scope.admit(&candidate).expect("matching grant admits candidate");
    assert_eq!(admission.canonical(), candidate.as_path());
    scope.validate_repository_admission(&admission).expect("candidate admission remains valid");
}

fn repointed_source_grant_cannot_expand(grant_source: GrantSource) {
    let (_original_root, _original_main, source) = fixture();
    let (_other_root, other_main, other_worktree) = fixture();
    let scope = RepositoryScope::default();
    let source_identity = repository_identity_from_directory(&source).expect("source identity");
    match grant_source {
        GrantSource::UserDialog => grant(&scope, &source),
        GrantSource::RestoredGrant => {
            assert_eq!(
                scope
                    .restore_repository_grant(source_identity.as_str(), &source)
                    .expect("restore source grant"),
                RestoredGrant::Granted
            );
        }
        _ => unreachable!(),
    }
    let expected_grants = 1;
    assert_eq!(scope.list().expect("grants").len(), expected_grants);
    std::fs::write(source.join(".git"), format!("gitdir: {}\n", other_main.join(".git").display()))
        .expect("repoint source repository");
    assert_eq!(
        repository_identity_from_directory(&source).expect("source identity after repoint"),
        source_identity
    );
    let source_text = source.to_str().expect("source path");
    let other_common = git_engine::repository_identity(other_main.to_str().expect("other path"))
        .expect("other repository");
    assert_eq!(
        git_engine::repository_identity(source_text).expect("repointed source"),
        other_common
    );
    let registered = git_engine::list_worktrees(source_text).expect("other registered worktrees");
    assert!(registered.len() >= EXPECTED_WORKTREES);
    assert!(registered.iter().any(|worktree| Path::new(&worktree.path) == other_worktree));
    assert!(matches!(
        scope.admit(&other_worktree),
        Err(Error::RepositoryNotInSession { path: Some(refused) }) if refused == other_worktree
    ));
    assert_eq!(scope.list().expect("grants after refusal").len(), expected_grants);
}

#[test]
fn repointed_user_dialog_grant_cannot_expand_to_another_repository_worktree() {
    repointed_source_grant_cannot_expand(GrantSource::UserDialog);
}

#[test]
fn repointed_restored_grant_cannot_expand_to_another_repository_worktree() {
    repointed_source_grant_cannot_expand(GrantSource::RestoredGrant);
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
        Err(Error::RepositoryNotInSession { .. })
    ));
}

fn corrupt_registration_head(main: &Path, name: &str) -> (std::path::PathBuf, String) {
    let head = main.join(".git").join("worktrees").join(name).join("HEAD");
    let original = std::fs::read_to_string(&head).expect("registration HEAD");
    std::fs::write(&head, CORRUPT_HEAD).expect("corrupt registration HEAD");
    (head, original)
}

#[test]
fn transient_git_failure_on_a_granted_linked_worktree_is_typed_unavailable() {
    let (_root, main, linked) = fixture();
    let scope = RepositoryScope::default();
    grant(&scope, &main);
    let common = git_engine::repository_identity(main.to_str().expect("main path"))
        .expect("common directory");
    scope.grant_linked_worktree(&common, &linked).expect("linked grant");
    scope.admit(&linked).expect("admitted before the transient failure");
    corrupt_registration_head(&main, LINKED_NAME);

    let failure = scope.admit(&linked).expect_err("linked HEAD is unreadable");

    assert!(
        shared_errors::is_repository_unavailable_code(failure.code()),
        "transient failure must be typed unavailable, got {failure:?}"
    );
}

#[test]
fn reopening_a_linked_worktree_after_a_transient_unavailable_state_is_admitted() {
    let (_root, main, linked) = fixture();
    let scope = RepositoryScope::default();
    grant(&scope, &main);
    let common = git_engine::repository_identity(main.to_str().expect("main path"))
        .expect("common directory");
    scope.grant_linked_worktree(&common, &linked).expect("linked grant");
    let (head, original) = corrupt_registration_head(&main, LINKED_NAME);
    let failure = scope.admit(&linked).expect_err("linked HEAD is unreadable");
    assert!(shared_errors::is_repository_unavailable_code(failure.code()));
    std::fs::write(&head, original).expect("restore registration HEAD");

    let reopened = scope.admit(&linked);

    assert!(
        reopened.is_ok(),
        "reopen after recovery must not be RepositoryNotInSession, got {:?}",
        reopened.err()
    );
}

#[test]
fn opening_a_registered_worktree_ignores_an_unavailable_granted_sibling() {
    for _ in 0..SIBLING_ORDER_ATTEMPTS {
        let (root, main, linked) = fixture();
        let repository = git2::Repository::open(&main).expect("main repository");
        let fresh = root.path().join(FRESH_NAME);
        repository.worktree(FRESH_NAME, &fresh, None).expect("fresh linked checkout");
        let scope = RepositoryScope::default();
        grant(&scope, &main);
        let common = git_engine::repository_identity(main.to_str().expect("main path"))
            .expect("common directory");
        scope.grant_linked_worktree(&common, &linked).expect("sibling grant");
        corrupt_registration_head(&main, LINKED_NAME);
        assert_eq!(scope.list().expect("grants").len(), EXPECTED_SIBLING_GRANTS);

        let admitted = scope.admit(&fresh);

        assert!(admitted.is_ok(), "fresh sibling must be admitted, got {:?}", admitted.err());
    }
}

#[test]
fn a_listed_worktree_outside_the_granted_parent_is_readable_and_a_gone_one_is_unavailable() {
    let (_root, main, linked) = fixture();
    let outside = tempfile::tempdir().expect("outside root");
    let outside_path = outside.path().canonicalize().expect("canonical outside root");
    let repository = git2::Repository::open(&main).expect("main repository");
    let removed = outside_path.join(REMOVED_NAME);
    let present = outside_path.join(PRESENT_NAME);
    repository.worktree(REMOVED_NAME, &removed, None).expect("removed linked checkout");
    repository.worktree(PRESENT_NAME, &present, None).expect("present linked checkout");
    std::fs::remove_dir_all(&removed).expect("remove checkout from disk");
    let listed = git_engine::list_worktrees(linked.to_str().expect("linked path")).expect("list");
    assert_eq!(listed.len(), EXPECTED_OUTSIDE_WORKTREES);
    assert!(listed.iter().any(|tree| tree.prunable && Path::new(&tree.path) == removed));
    let scope = RepositoryScope::default();
    grant(&scope, &linked);
    let admitted = [&main, &present];

    let refusals = admitted.iter().filter(|path| scope.admit(path).is_err()).count();
    let gone = scope.admit(&removed);
    let after_gone = scope.admit(&present);

    assert_eq!(refusals, 0);
    assert!(
        matches!(gone, Err(Error::RepositoryPathUnavailable { .. })),
        "a registered worktree that is gone is typed unavailable, got {:?}",
        gone.err()
    );
    assert!(after_gone.is_ok(), "a worktree after a gone one stays readable");
}

const GITDIR_POINTER: &str = ".git";
const MOVED_POINTER: &str = ".git.moved";

#[test]
fn a_granted_worktree_with_a_broken_gitdir_pointer_is_unavailable_and_heals() {
    let (_root, main, linked) = fixture();
    let scope = RepositoryScope::default();
    grant(&scope, &main);
    scope.admit(&linked).expect("linked worktree is granted on first admission");
    let pointer = linked.join(GITDIR_POINTER);
    let moved = linked.join(MOVED_POINTER);
    std::fs::rename(&pointer, &moved).expect("break gitdir pointer");
    let listed = git_engine::list_worktrees(main.to_str().expect("main path")).expect("list");
    let canonical_linked = linked.canonicalize().expect("canonical linked path");
    assert!(listed.iter().any(|tree| {
        tree.unavailable_reason.is_some() && Path::new(&tree.path) == canonical_linked
    }));

    let broken = scope.admit(&linked);

    assert!(
        matches!(broken, Err(Error::RepositoryPathUnavailable { .. })),
        "a listed worktree with a broken pointer is typed unavailable, got {:?}",
        broken.err()
    );
    std::fs::rename(&moved, &pointer).expect("restore gitdir pointer");
    let healed = scope.admit(&linked);
    assert!(healed.is_ok(), "a recovered worktree is admitted again, got {:?}", healed.err());
}

#[test]
fn an_unlisted_path_is_refused_without_revealing_whether_it_exists() {
    let (root, main, _linked) = fixture();
    let scope = RepositoryScope::default();
    grant(&scope, &main);
    let existing = root.path().join("unlisted-existing");
    std::fs::create_dir(&existing).expect("unlisted directory");
    let missing = root.path().join("unlisted-missing");

    let existing_error = scope.admit(&existing).expect_err("unlisted existing path");
    let missing_error = scope.admit(&missing).expect_err("unlisted missing path");

    assert!(matches!(existing_error, Error::RepositoryNotInSession { .. }));
    assert!(matches!(missing_error, Error::RepositoryNotInSession { .. }));
}

#[tokio::test]
async fn an_opened_linked_worktree_reads_status_of_its_sibling_and_main_checkout() {
    let (root, main, linked) = fixture();
    let sibling = root.path().join(SIBLING_NAME);
    git2::Repository::open(&main)
        .expect("main repository")
        .worktree(SIBLING_NAME, &sibling, None)
        .expect("sibling linked checkout");
    let unlisted = root.path().join("unlisted");
    git2::Repository::init(&unlisted).expect("unlisted repository");
    let scope = Arc::new(RepositoryScope::default());
    grant(&scope, &linked);
    let scheduler = GitScheduler::new(Default::default()).expect("scheduler");
    let read = |path: &Path| {
        execute_read(
            Arc::clone(&scope),
            &scheduler,
            ReadServices::default(),
            path.to_path_buf(),
            ReadOperation::Status {},
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
    };

    let mut readable = 0;
    for path in [&main, &sibling] {
        let result = read(path).await;
        assert!(
            matches!(result, Ok(ReadResult::Status(_))),
            "status of {} must be readable, got {:?}",
            path.display(),
            result.err()
        );
        readable += 1;
    }
    let refused = read(&unlisted).await;

    assert!(readable > 0);
    assert_eq!(readable, EXPECTED_READABLE_WORKTREES);
    assert!(matches!(refused, Err(Error::RepositoryNotInSession { .. })));
}
