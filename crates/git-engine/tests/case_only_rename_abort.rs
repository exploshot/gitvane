use git2::Repository;
use git2::build::CheckoutBuilder;

fn switch_to(repo: &Repository, refname: &str) {
    let target = repo.find_reference(refname).unwrap().peel_to_tree().unwrap();
    repo.checkout_tree(target.as_object(), Some(CheckoutBuilder::new().force())).unwrap();
    repo.set_head(refname).unwrap();
}

#[test]
fn abort_merge_allows_a_genuine_case_only_rename_with_ignorecase() {
    let (temp, repo) = test_support::repository();
    let path = temp.path().to_str().unwrap();
    test_support::configure_identity(&repo, "Test Author", "author@example.test");
    repo.config().unwrap().set_bool("core.ignorecase", true).unwrap();
    test_support::commit_file_at(&repo, "README.md", "original\n");
    let original_head = repo.head().unwrap().name().unwrap().to_owned();
    let base = repo.head().unwrap().peel_to_commit().unwrap();
    repo.branch("theirs", &base, false).unwrap();
    drop(base);

    switch_to(&repo, "refs/heads/theirs");
    test_support::git(temp.path(), &["mv", "README.md", "readme.md"]);
    std::fs::write(temp.path().join("readme.md"), "theirs\n").unwrap();
    test_support::git(temp.path(), &["commit", "-qam", "rename"]);

    switch_to(&repo, &original_head);
    std::fs::write(temp.path().join("README.md"), "ours\n").unwrap();
    test_support::git(temp.path(), &["commit", "-qam", "edit"]);

    let outcome = git_engine::start_merge(
        path,
        "theirs",
        false,
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Disabled,
    )
    .unwrap();
    assert!(matches!(outcome.status, git_engine::MergeStatus::Conflicted), "{outcome:?}");

    git_engine::abort_merge(path, git_engine::GitEnvironmentPolicy::ScrubInherited)
        .expect("abort must not refuse a legitimate case-only rename");
    assert_eq!(std::fs::read_to_string(temp.path().join("README.md")).unwrap(), "ours\n");
    assert!(!temp.path().join("readme.md").exists());
}

// Real git (git 2.54.0) never refuses here: a case-sensitive disk writes
// "File.txt" and "file.txt" through distinct exact-byte paths regardless of
// core.ignorecase, so `git merge --abort` cannot lose either one. Proof:
// /home/dev/privat/ngg-wt/logs/exp-caseonly7 (dual real conflict on
// both names, `git merge --abort` exits 0, both files restored correctly).
// Setting ignorecase before the fixture commits also hits an unrelated git
// bug (`commit -a`/`add -A` silently drops the upper-case path's staged
// change under core.ignorecase with a genuine collision, see
// exp-caseonly..6), so ignorecase is turned on only once the fixture is
// built, matching what main's (subprocess) abort_merge actually does. See
// NGG-4248.
#[test]
fn abort_merge_restores_pre_existing_case_colliding_files_on_a_case_sensitive_disk() {
    let (temp, repo) = test_support::repository();
    let path = temp.path().to_str().unwrap();
    test_support::configure_identity(&repo, "Test Author", "author@example.test");
    std::fs::write(temp.path().join("File.txt"), "A\n").unwrap();
    std::fs::write(temp.path().join("file.txt"), "B\n").unwrap();
    test_support::git(temp.path(), &["add", "File.txt", "file.txt"]);
    test_support::git(temp.path(), &["commit", "-qm", "base"]);
    let original_head = repo.head().unwrap().name().unwrap().to_owned();
    let base = repo.head().unwrap().peel_to_commit().unwrap();
    repo.branch("theirs", &base, false).unwrap();
    drop(base);

    repo.set_head("refs/heads/theirs").unwrap();
    repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    std::fs::write(temp.path().join("File.txt"), "A-theirs\n").unwrap();
    std::fs::write(temp.path().join("file.txt"), "B-theirs\n").unwrap();
    test_support::git(temp.path(), &["commit", "-qam", "theirs"]);

    repo.set_head(&original_head).unwrap();
    repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    std::fs::write(temp.path().join("File.txt"), "A-ours\n").unwrap();
    std::fs::write(temp.path().join("file.txt"), "B-ours\n").unwrap();
    test_support::git(temp.path(), &["commit", "-qam", "ours"]);
    repo.config().unwrap().set_bool("core.ignorecase", true).unwrap();

    let outcome = git_engine::start_merge(
        path,
        "theirs",
        false,
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Disabled,
    )
    .unwrap();
    assert!(matches!(outcome.status, git_engine::MergeStatus::Conflicted), "{outcome:?}");

    git_engine::abort_merge(path, git_engine::GitEnvironmentPolicy::ScrubInherited)
        .expect("abort must not refuse pre-existing case-colliding files on a real disk");
    assert_eq!(std::fs::read_to_string(temp.path().join("File.txt")).unwrap(), "A-ours\n");
    assert_eq!(std::fs::read_to_string(temp.path().join("file.txt")).unwrap(), "B-ours\n");
}
