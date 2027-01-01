use engine_git::{GitEnvironmentPolicy, branch_push_target};

#[test]
fn a_target_follows_configuration_then_the_remembered_remote_then_origin() {
    let (root, repo) = test_support::repository();
    let signature = test_support::signature("Fixture", "fixture@example.invalid");
    let oid = test_support::commit_path(&repo, "file", "original\n", "seed", &signature);
    repo.branch("7-topic", &repo.find_commit(oid).unwrap(), false).unwrap();
    for remote in ["origin", "fork"] {
        repo.remote(remote, &format!("https://example.invalid/{remote}.git")).unwrap();
    }
    let path = root.path().to_str().unwrap();
    let target = |remembered| {
        let found = branch_push_target(
            path,
            Some("7-topic"),
            remembered,
            GitEnvironmentPolicy::HonourCaller,
        )
        .unwrap();
        (found.remote_name, found.destination_branch)
    };
    let to = |remote: &str, branch: &str| (remote.to_owned(), branch.to_owned());
    assert_eq!(target(Some("fork")), to("fork", "7-topic"));
    assert_eq!(target(Some("gone")), to("origin", "7-topic"));
    let mut config = repo.config().unwrap();
    for (key, value) in [("remote", "fork"), ("merge", "refs/heads/topic"), ("pushRemote", "fork")]
    {
        config.set_str(&format!("branch.7-topic.{key}"), value).unwrap();
    }
    let asked =
        || branch_push_target(path, Some("7-topic"), None, GitEnvironmentPolicy::HonourCaller);
    assert!(asked().is_err());
    config.set_str("branch.7-topic.gitvanePushRef", "refs/heads/topic").unwrap();
    assert_eq!(target(Some("origin")), to("fork", "topic"));
    config.set_str("branch.7-topic.merge", "refs/heads/moved").unwrap();
    assert!(asked().is_err());
    config.set_str("branch.7-topic.merge", "refs/heads/7-topic").unwrap();
    assert_eq!(target(None), to("fork", "7-topic"));
    config.set_multivar("branch.7-topic.merge", "^$", "refs/heads/7-topic").unwrap();
    assert!(asked().is_err());
}
