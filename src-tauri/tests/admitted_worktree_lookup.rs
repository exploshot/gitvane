use ngg::ipc::dispatch::{GrantSource, RepositoryScope, repository_identity_from_directory};
use std::path::{Path, PathBuf};

const BROKEN_DIRECTORY: &str = "broken";
const UNMATCHED_COMMON_DIRECTORY: &str = "unmatched/.git";
const DANGLING_DIRECTORY: &str = "dangling";
const SURVIVING_DIRECTORY: &str = "surviving";
const GRANTED_FIXTURE_COUNT: usize = 2;

fn granted_repository(scope: &RepositoryScope, directory: &Path) -> (String, PathBuf) {
    std::fs::create_dir(directory).unwrap();
    git2::Repository::init(directory).unwrap();
    let canonical = directory.canonicalize().unwrap();
    let identity = repository_identity_from_directory(&canonical).unwrap();
    let recorded = identity.as_str().to_owned();
    scope.grant_repository_identity(identity, &canonical, GrantSource::UserDialog).unwrap();
    (recorded, canonical)
}

fn granted_directory_without_a_repository(scope: &RepositoryScope, directory: &Path) -> PathBuf {
    std::fs::create_dir(directory).unwrap();
    git2::Repository::init(directory).unwrap();
    let canonical = directory.canonicalize().unwrap();
    let identity = repository_identity_from_directory(&canonical).unwrap();
    scope.grant_repository_identity(identity, &canonical, GrantSource::UserDialog).unwrap();
    std::fs::remove_dir_all(canonical.join(".git")).unwrap();
    canonical
}

#[test]
fn a_grant_whose_repository_vanished_does_not_hide_the_remaining_worktrees() {
    let root = tempfile::tempdir().unwrap();
    let scope = RepositoryScope::default();
    let (dangling_identity, dangling) =
        granted_repository(&scope, &root.path().join(DANGLING_DIRECTORY));
    let (surviving_identity, surviving) =
        granted_repository(&scope, &root.path().join(SURVIVING_DIRECTORY));
    assert!(
        dangling < surviving,
        "the vanished grant must sort before the surviving one so the scan reaches it first"
    );
    let granted = scope.granted_repository_identities().unwrap();
    assert!(
        granted.contains(&dangling_identity) && granted.contains(&surviving_identity),
        "both fixtures must be granted before the lookup runs: {granted:?}"
    );
    let common = git_engine::repository_identity(surviving.to_str().unwrap()).unwrap();
    std::fs::remove_dir_all(&dangling).unwrap();
    let refusal = scope.admit(&dangling);
    assert!(
        matches!(refusal, Err(shared_errors::Error::RepositoryPathUnavailable { .. })),
        "the vanished grant must refuse as a stale grant: {refusal:?}"
    );

    let resolved = scope.admitted_worktree_for_common_directory(&common);

    assert_eq!(resolved.unwrap(), surviving);
}

#[test]
fn an_unavailable_repository_surfaces_only_when_no_admitted_worktree_matches() {
    let root = tempfile::tempdir().unwrap();
    let scope = RepositoryScope::default();
    let broken =
        granted_directory_without_a_repository(&scope, &root.path().join(BROKEN_DIRECTORY));
    let (_, surviving) = granted_repository(&scope, &root.path().join(SURVIVING_DIRECTORY));
    assert!(
        broken < surviving,
        "the failing grant must sort before the surviving one so the scan reaches it first"
    );
    assert_eq!(
        scope.granted_repository_identities().unwrap().len(),
        GRANTED_FIXTURE_COUNT,
        "both fixtures must be granted before the lookup runs"
    );
    let failure = scope.admit(&broken);
    assert!(
        matches!(failure, Err(shared_errors::Error::RepositoryPathUnavailable { .. })),
        "the fixture must fail admission as unavailable: {failure:?}"
    );
    let common = git_engine::repository_identity(surviving.to_str().unwrap()).unwrap();
    let broken_common = scope.granted_common_for_path(&broken).unwrap().unwrap();

    let resolved = scope.admitted_worktree_for_common_directory(&common);

    assert_eq!(
        resolved.unwrap(),
        surviving,
        "an unreadable grant must not fail the lookup of another admitted repository"
    );

    let unavailable = scope.admitted_worktree_for_common_directory(&broken_common);

    assert!(
        matches!(&unavailable, Err(error) if shared_errors::is_repository_unavailable_code(error.code())),
        "the vanished admitted repository must surface as unavailable: {unavailable:?}"
    );

    let unmatched = root.path().join(UNMATCHED_COMMON_DIRECTORY);
    let missing = scope.admitted_worktree_for_common_directory(&unmatched);

    assert!(
        matches!(&missing, Err(shared_errors::Error::RepositoryNotInSession { .. })),
        "an ungranted path must be refused: {missing:?}"
    );
}
