use git2::{BranchType, Repository, Signature};
use shared_errors::{BranchUpstreamRejection, Error};
use shared_types::BranchUpstreamRequest;
use std::{collections::BTreeMap, fs, path::Path, time::SystemTime};

fn fixture() -> (tempfile::TempDir, Repository) {
    let root = tempfile::tempdir().unwrap();
    let repo = Repository::init(root.path()).unwrap();
    fs::write(root.path().join("file"), "original\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("file")).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = Signature::now("Fixture", "fixture@example.invalid").unwrap();
    let oid = repo.commit(Some("HEAD"), &signature, &signature, "seed", &tree, &[]).unwrap();
    repo.branch("topic", &repo.find_commit(oid).unwrap(), false).unwrap();
    for remote in ["origin", "other"] {
        repo.remote(remote, &format!("https://example.invalid/{remote}.git")).unwrap();
        repo.reference(&format!("refs/remotes/{remote}/topic"), oid, false, "fixture").unwrap();
    }
    drop(tree);
    drop(index);
    (root, repo)
}
fn snapshot(path: &Path) -> BTreeMap<std::path::PathBuf, (Vec<u8>, SystemTime)> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(path).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(snapshot(&path));
        } else {
            files.insert(
                path.clone(),
                (fs::read(&path).unwrap(), path.metadata().unwrap().modified().unwrap()),
            );
        }
    }
    files
}
fn request(target: &str) -> BranchUpstreamRequest {
    BranchUpstreamRequest { branch_name: "topic".into(), upstream_ref: target.into() }
}

#[test]
fn local_branch_upstream_uses_the_local_repository() {
    let (root, repo) = fixture();
    let commit = repo.head().unwrap().peel_to_commit().unwrap();
    repo.branch("base", &commit, false).unwrap();
    git_engine::set_branch_upstream(root.path().to_str().unwrap(), &request("base")).unwrap();
    let branch = repo.find_branch("topic", BranchType::Local).unwrap();
    assert_eq!(branch.upstream().unwrap().get().name().unwrap(), "refs/heads/base");
    let config = repo.config().unwrap();
    assert_eq!(config.get_string("branch.topic.remote").unwrap(), ".");
    assert_eq!(config.get_string("branch.topic.merge").unwrap(), "refs/heads/base");
}

#[test]
fn fully_qualified_local_branch_upstream_is_accepted() {
    let (root, repo) = fixture();
    let commit = repo.head().unwrap().peel_to_commit().unwrap();
    repo.branch("base", &commit, false).unwrap();
    git_engine::set_branch_upstream(root.path().to_str().unwrap(), &request("refs/heads/base"))
        .unwrap();
    assert_eq!(
        repo.find_branch("topic", BranchType::Local)
            .unwrap()
            .upstream()
            .unwrap()
            .get()
            .name()
            .unwrap(),
        "refs/heads/base"
    );
}

#[test]
fn short_remote_tracking_upstream_selects_the_named_remote() {
    let (root, repo) = fixture();
    git_engine::set_branch_upstream(root.path().to_str().unwrap(), &request("other/topic"))
        .unwrap();
    assert_eq!(
        repo.find_branch("topic", BranchType::Local)
            .unwrap()
            .upstream()
            .unwrap()
            .get()
            .name()
            .unwrap(),
        "refs/remotes/other/topic"
    );
    let config = repo.config().unwrap();
    assert_eq!(config.get_string("branch.topic.remote").unwrap(), "other");
    assert_eq!(config.get_string("branch.topic.merge").unwrap(), "refs/heads/topic");
}

#[test]
fn selects_exact_remote_and_preserves_head_index_worktree_and_other_configuration() {
    let (root, repo) = fixture();
    repo.config().unwrap().set_str("fixture.keep", "unchanged").unwrap();
    let mut before = snapshot(root.path());
    assert!(before.len() > 3);
    let config = repo.path().join("config");
    assert!(before.remove(&config).is_some());
    let head = repo.head().unwrap().target();
    git_engine::set_branch_upstream(
        root.path().to_str().unwrap(),
        &request("refs/remotes/other/topic"),
    )
    .unwrap();
    let mut after = snapshot(root.path());
    assert!(after.remove(&config).is_some());
    assert_eq!(after, before);
    assert_eq!(repo.head().unwrap().target(), head);
    assert_eq!(
        repo.find_branch("topic", BranchType::Local)
            .unwrap()
            .upstream()
            .unwrap()
            .get()
            .name()
            .unwrap(),
        "refs/remotes/other/topic"
    );
    let config = repo.config().unwrap();
    assert_eq!(config.get_string("branch.topic.remote").unwrap(), "other");
    assert_eq!(config.get_string("branch.topic.merge").unwrap(), "refs/heads/topic");
    assert_eq!(config.get_string("fixture.keep").unwrap(), "unchanged");
}

#[test]
fn missing_malformed_symbolic_and_ambiguous_targets_refuse_without_writes() {
    let (root, repo) = fixture();
    repo.reference_symbolic(
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/topic",
        false,
        "fixture",
    )
    .unwrap();
    repo.branch("origin/topic", &repo.head().unwrap().peel_to_commit().unwrap(), false).unwrap();
    let before = snapshot(root.path());
    assert!(before.len() > 3);
    let cases = [
        ("refs/remotes/other/missing", BranchUpstreamRejection::TargetMissing),
        ("refs/tags/topic", BranchUpstreamRejection::InvalidTarget),
        ("refs/remotes/origin/HEAD", BranchUpstreamRejection::TargetNotCommit),
        ("refs/remotes/origin/topic", BranchUpstreamRejection::RemoteMappingInvalid),
    ];
    let mut checked = 0;
    for (target, expected) in cases {
        let error =
            git_engine::set_branch_upstream(root.path().to_str().unwrap(), &request(target))
                .unwrap_err();
        assert!(matches!(error, Error::BranchUpstreamRefused { reason, .. } if reason == expected));
        assert_eq!(snapshot(root.path()), before);
        checked += 1;
    }
    assert!(checked > 0);
}

#[test]
fn custom_fetch_mapping_roundtrips_to_exact_selected_tracking_ref() {
    let (root, repo) = fixture();
    repo.remote_with_fetch(
        "custom",
        "https://example.invalid/custom.git",
        "+refs/heads/*:refs/remotes/custom-alias/*",
    )
    .unwrap();
    let oid = repo.head().unwrap().target().unwrap();
    repo.reference("refs/remotes/custom-alias/topic", oid, false, "fixture").unwrap();
    git_engine::set_branch_upstream(
        root.path().to_str().unwrap(),
        &request("refs/remotes/custom-alias/topic"),
    )
    .unwrap();
    assert_eq!(
        repo.find_branch("topic", BranchType::Local)
            .unwrap()
            .upstream()
            .unwrap()
            .get()
            .name()
            .unwrap(),
        "refs/remotes/custom-alias/topic"
    );
    assert_eq!(repo.config().unwrap().get_string("branch.topic.remote").unwrap(), "custom");
    assert_eq!(
        repo.config().unwrap().get_string("branch.topic.merge").unwrap(),
        "refs/heads/topic"
    );
}

#[test]
fn non_bijective_and_cross_remote_fetch_mappings_refuse_without_config_writes() {
    let (root, repo) = fixture();
    repo.remote_add_fetch("origin", "+refs/heads/*:refs/remotes/alias/*").unwrap();
    let oid = repo.head().unwrap().target().unwrap();
    repo.reference("refs/remotes/alias/topic", oid, false, "fixture").unwrap();
    let before = snapshot(root.path());
    assert!(before.len() > 3);
    let error = git_engine::set_branch_upstream(
        root.path().to_str().unwrap(),
        &request("refs/remotes/alias/topic"),
    )
    .unwrap_err();
    assert!(matches!(
        error,
        Error::BranchUpstreamRefused { reason: BranchUpstreamRejection::RemoteMappingInvalid, .. }
    ));
    assert_eq!(snapshot(root.path()), before);
    repo.remote_add_fetch("other", "+refs/heads/*:refs/remotes/origin/*").unwrap();
    let before = snapshot(root.path());
    let error = git_engine::set_branch_upstream(
        root.path().to_str().unwrap(),
        &request("refs/remotes/origin/topic"),
    )
    .unwrap_err();
    assert!(matches!(
        error,
        Error::BranchUpstreamRefused { reason: BranchUpstreamRejection::RemoteMappingInvalid, .. }
    ));
    assert_eq!(snapshot(root.path()), before);
}
