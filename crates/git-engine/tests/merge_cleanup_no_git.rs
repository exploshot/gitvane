use git_engine::{
    BranchCleanupCondition, GitEnvironmentPolicy, MergeCleanupCandidate, cleanup_branch,
};
use test_support::{commit_staged_to, configure_identity, signature, stage, write_file};

const NO_GIT_CHILD: &str = "GITVANE_MERGE_CLEANUP_WITHOUT_GIT";
const BRANCH: &str = "merged-topic";
const COMMITTER_NAME: &str = "Test";
const COMMITTER_EMAIL: &str = "test@example.test";

#[test]
fn merge_cleanup_needs_no_git_program() {
    if let Some(root) = std::env::var_os(NO_GIT_CHILD) {
        assert_eq!(
            std::process::Command::new("git").output().unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
        let path = root.to_str().unwrap();
        let repo = git2::Repository::open(path).unwrap();
        let tip = repo.refname_to_id(&format!("refs/heads/{BRANCH}")).unwrap();
        let outcome = cleanup_branch(
            path,
            &MergeCleanupCandidate { branch_name: BRANCH.to_owned(), tip_oid: tip.to_string() },
            &BranchCleanupCondition::Head,
            GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap();
        assert!(outcome.branch_deleted);
        return;
    }
    let (directory, repo) = test_support::repository();
    configure_identity(&repo, COMMITTER_NAME, COMMITTER_EMAIL);
    let sig = signature(COMMITTER_NAME, COMMITTER_EMAIL);
    write_file(directory.path(), "a.txt", "one\n");
    stage(&repo, "a.txt");
    let base = commit_staged_to(&repo, Some("HEAD"), &[], "base", &sig);
    repo.branch(BRANCH, &repo.find_commit(base).unwrap(), false).unwrap();
    write_file(directory.path(), "b.txt", "two\n");
    stage(&repo, "b.txt");
    commit_staged_to(&repo, Some("HEAD"), &[base], "advance", &sig);
    let programs = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("/bin/sh", programs.path().join("sh")).unwrap();
    let output = test_support::test_process(&test_support::this_test())
        .env(NO_GIT_CHILD, directory.path())
        .env("PATH", programs.path())
        .output()
        .unwrap();
    test_support::assert_one_test_ran(&output);
}
