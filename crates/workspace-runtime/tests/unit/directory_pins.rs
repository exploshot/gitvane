use super::*;

const SEQUENCER_TEST_ROOT: &str = ".git/ngg-rebase-sequencers/replacement";
const SEQUENCER_TEST_MARKER: &str = ".git/.ngg-rebase-sequencer";
const SEQUENCER_TEST_MARKER_CONTENT: &str = "ngg-rebase-sequencer-v1";

fn entry(path: &Path) -> ScopeEntry {
    ScopeEntry {
        endpoint: parse_repository_endpoint(path.to_str().unwrap()).unwrap(),
        canonical: path.to_path_buf(),
        granted: GrantSource::UserDialog,
    }
}

#[test]
fn swapped_registered_directory_is_refused_after_grant_before_pin() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    let parked = root.path().join("parked");
    let replacement = root.path().join("replacement");
    git2::Repository::init(&path).unwrap();
    git2::Repository::init(&replacement).unwrap();
    let identity = repository_identity_from_directory(&path).unwrap();
    let scope = RepositoryScope::default();
    scope.insert(identity.clone(), entry(&path)).unwrap();
    let grant = scope.authorization(&identity).unwrap().unwrap();
    std::fs::rename(&path, &parked).unwrap();
    std::fs::rename(&replacement, &path).unwrap();

    assert!(matches!(
        pin_authorized_directory(&path, &path, &grant),
        Err(shared_errors::Error::RepositoryNotInSession { .. })
    ));
}

#[test]
fn retained_sequencer_replacement_outside_granted_common_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    git2::Repository::init(&path).unwrap();
    let identity = repository_identity_from_directory(&path).unwrap();
    let scope = RepositoryScope::default();
    scope.grant_repository_identity(identity.clone(), &path, GrantSource::UserDialog).unwrap();
    let grant = scope.authorization(&identity).unwrap().unwrap();
    let sequencer = path.join(SEQUENCER_TEST_ROOT);
    std::fs::create_dir_all(sequencer.parent().unwrap()).unwrap();
    let replacement = root.path().join("replacement");
    git2::Repository::init(&replacement).unwrap();
    std::fs::write(replacement.join(SEQUENCER_TEST_MARKER), SEQUENCER_TEST_MARKER_CONTENT).unwrap();
    std::os::unix::fs::symlink(&replacement, &sequencer).unwrap();

    assert!(matches!(
        pin_authorized_directory(&sequencer, &replacement, &grant),
        Err(shared_errors::Error::RepositoryNotInSession { .. })
    ));
}
