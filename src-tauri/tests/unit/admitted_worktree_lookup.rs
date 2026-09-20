use super::*;

const DANGLING_DIRECTORY: &str = "dangling";
const SURVIVING_DIRECTORY: &str = "surviving";

fn granted_repository(directory: &Path) -> (String, PathBuf) {
    std::fs::create_dir(directory).unwrap();
    git2::Repository::init(directory).unwrap();
    let canonical = directory.canonicalize().unwrap();
    let identity = repository_identity_from_directory(&canonical).unwrap();
    let recorded = identity.as_str().to_owned();
    grant_repository_identity(identity, &canonical, GrantSource::UserDialog).unwrap();
    (recorded, canonical)
}

#[test]
fn a_grant_whose_repository_vanished_does_not_hide_the_remaining_worktrees() {
    let root = tempfile::tempdir().unwrap();
    let (dangling_identity, dangling) = granted_repository(&root.path().join(DANGLING_DIRECTORY));
    let (surviving_identity, surviving) =
        granted_repository(&root.path().join(SURVIVING_DIRECTORY));
    assert!(
        dangling < surviving,
        "the vanished grant must sort before the surviving one so the scan reaches it first"
    );
    let granted = granted_repository_identities().unwrap();
    assert!(
        granted.contains(&dangling_identity) && granted.contains(&surviving_identity),
        "both fixtures must be granted before the lookup runs: {granted:?}"
    );
    let common = git_engine::repository_identity(surviving.to_str().unwrap()).unwrap();
    std::fs::remove_dir_all(&dangling).unwrap();
    assert!(repository_scope().admit(&dangling).is_err(), "the vanished grant must not admit");

    let resolved = admitted_worktree_for_common_directory(&common);

    remove_repository_grant(&dangling_identity).unwrap();
    remove_repository_grant(&surviving_identity).unwrap();
    assert_eq!(resolved.unwrap(), surviving);
}
