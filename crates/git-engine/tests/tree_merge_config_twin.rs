#![cfg(unix)]

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use git_engine::{GitEnvironmentPolicy, MergeStatus, StructuralPolicy, start_merge};
use git2::{Oid, Repository};

use crate::common::git_twin::{
    TwinRepos, apply_fixed_environment, assert_head_matches, assert_index_matches,
    assert_refs_match, assert_state_files_match, assert_worktree_matches, real_git,
    real_git_output,
};

fn prepare_repository(path: &Path) {
    real_git(path, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    real_git(path, &["config", "core.logAllRefUpdates", "true"]);
}

fn commit_file(path: &Path, name: &str, content: &str, message: &str) {
    fs::write(path.join(name), content).expect("write fixture file");
    real_git(path, &["add", "--", name]);
    real_git(path, &["commit", "-qm", message]);
}

fn head_tree_id(path: &Path) -> Oid {
    let repository = Repository::open(path).expect("open repository");
    let head = repository.head().expect("HEAD");
    let commit = head.peel_to_commit().expect("HEAD commit");
    commit.tree().expect("HEAD tree").id()
}

fn mktree(path: &Path, lines: &str) -> String {
    let mut command = Command::new("git");
    command.arg("-C").arg(path).arg("mktree");
    apply_fixed_environment(&mut command);
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().expect("spawn git mktree");
    child
        .stdin
        .take()
        .expect("mktree stdin")
        .write_all(lines.as_bytes())
        .expect("write mktree input");
    let output = child.wait_with_output().expect("git mktree output");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).trim_end().to_owned()
}

// git accepts "copy"/"copies" for merge.renames, the same as diff.renames;
// a plain boolean parser must not fail the merge outright.
// NGG-4248 (review M M1).
#[test]
fn merge_renames_copies_setting_does_not_fail_a_rename_merge() {
    let twin = TwinRepos::init("merge-renames-copies");
    for path in [&twin.gitvane_path, &twin.git_path] {
        prepare_repository(path);
        commit_file(path, "old.txt", "line one\nline two\nline three\n", "base");
        real_git(path, &["branch", "topic"]);
        real_git(path, &["checkout", "-q", "topic"]);
        real_git(path, &["mv", "old.txt", "new.txt"]);
        real_git(path, &["commit", "-qm", "topic renames"]);
        real_git(path, &["checkout", "-q", "main"]);
        commit_file(path, "main-only.txt", "main\n", "main adds a file");
        real_git(path, &["config", "merge.renames", "copies"]);
    }
    real_git(&twin.git_path, &["merge", "-q", "topic", "-m", "merge topic"]);
    let outcome = start_merge(
        twin.gitvane_path.to_str().expect("utf8 path"),
        "topic",
        false,
        Some("merge topic"),
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    )
    .expect("merge.renames=copies must not fail the merge");
    assert!(matches!(outcome.status, MergeStatus::Merged));
    assert!(!twin.gitvane_path.join("old.txt").exists());
    assert_eq!(
        fs::read_to_string(twin.gitvane_path.join("new.txt")).expect("read gitvane new.txt"),
        "line one\nline two\nline three\n"
    );
    assert_eq!(
        head_tree_id(&twin.gitvane_path),
        head_tree_id(&twin.git_path),
        "merged tree diverged from real git"
    );
    assert_index_matches(&twin);
    assert_worktree_matches(&twin);
}

// A failure to even build the reapplied merge (an unparsable merge.renames)
// must still land the autostashed changes in the stash list, not only in
// the MERGE_AUTOSTASH state file this path was about to remove.
// NGG-4248 (review M M1).
#[test]
fn merge_autostash_reapply_failure_lands_edits_in_the_stash_list() {
    let twin = TwinRepos::init("merge-autostash-reapply-failure");
    let path = twin.gitvane_path.as_path();
    prepare_repository(path);
    commit_file(path, "file.txt", "base\n", "base");
    real_git(path, &["branch", "topic"]);
    real_git(path, &["checkout", "-q", "topic"]);
    commit_file(path, "topic-only.txt", "topic\n", "topic adds a file");
    real_git(path, &["checkout", "-q", "main"]);
    commit_file(path, "main-only.txt", "main\n", "main adds a file");
    fs::write(path.join("file.txt"), "local edit queued for the stash\n")
        .expect("write local edit");
    real_git(path, &["config", "merge.autostash", "true"]);
    real_git(path, &["config", "merge.renames", "sideways"]);

    let result = start_merge(
        path.to_str().expect("utf8 path"),
        "topic",
        false,
        None,
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    );
    assert!(result.is_err(), "an unparsable merge.renames must fail the merge outright");
    assert!(
        !path.join(".git/MERGE_AUTOSTASH").exists(),
        "a reapply failure must clear the pending autostash marker"
    );
    assert!(
        !real_git(path, &["stash", "list"]).is_empty(),
        "a reapply failure must leave the local edit recoverable from the stash list"
    );
    real_git(path, &["config", "--unset", "merge.renames"]);
    assert_eq!(real_git(path, &["show", "stash@{0}:file.txt"]), "local edit queued for the stash");
}

// git normalises a regular file's mode when reading a tree entry; a legacy
// or hostile raw mode (not one of git2's own enum values) must not panic
// the merge. NGG-4248 (review M M3).
#[test]
fn merge_with_a_legacy_raw_filemode_does_not_panic() {
    let twin = TwinRepos::init("merge-legacy-filemode");
    for path in [&twin.gitvane_path, &twin.git_path] {
        prepare_repository(path);
        commit_file(path, "file.txt", "base\n", "base");
        fs::write(path.join("file.txt"), "topic\n").expect("write topic content");
        let blob = real_git(path, &["hash-object", "-w", "--", "file.txt"]);
        let tree = mktree(path, &format!("100664 blob {blob}\tfile.txt\n"));
        let base_commit = real_git(path, &["rev-parse", "HEAD"]);
        let topic_commit = real_git(
            path,
            &["commit-tree", &tree, "-p", &base_commit, "-m", "topic uses a legacy mode"],
        );
        real_git(path, &["update-ref", "refs/heads/topic", &topic_commit]);
        real_git(path, &["checkout", "--", "file.txt"]);
        commit_file(path, "main-only.txt", "main\n", "main adds a file");
    }
    real_git(&twin.git_path, &["merge", "-q", "topic", "-m", "merge topic"]);
    let outcome = start_merge(
        twin.gitvane_path.to_str().expect("utf8 path"),
        "topic",
        false,
        Some("merge topic"),
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    )
    .expect("a legacy raw filemode must not panic or fail the merge");
    assert!(matches!(outcome.status, MergeStatus::Merged));
    assert_eq!(
        fs::read_to_string(twin.gitvane_path.join("file.txt")).expect("read gitvane file.txt"),
        "topic\n"
    );
    assert_eq!(
        head_tree_id(&twin.gitvane_path),
        head_tree_id(&twin.git_path),
        "merged tree diverged from real git"
    );
    assert_index_matches(&twin);
    assert_worktree_matches(&twin);
}

// merge.directoryRenames is a tri-state: "conflict" plus any git boolean
// spelling, not only the literal strings "true"/"false". NGG-4248 (review
// M L2).
#[test]
fn directory_renames_negative_spellings_disable_relocation() {
    for value in ["no", "off", "0"] {
        let twin = TwinRepos::init(&format!("directory-renames-{value}"));
        for path in [&twin.gitvane_path, &twin.git_path] {
            prepare_repository(path);
            fs::create_dir_all(path.join("olddir")).expect("make olddir");
            fs::write(path.join("olddir/a.txt"), "a\n").expect("write olddir file");
            real_git(path, &["add", "."]);
            real_git(path, &["commit", "-qm", "base"]);
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            fs::write(path.join("olddir/b.txt"), "b\n").expect("write added file");
            real_git(path, &["add", "."]);
            real_git(path, &["commit", "-qm", "topic adds file in olddir"]);
            real_git(path, &["checkout", "-q", "main"]);
            real_git(path, &["mv", "olddir", "newdir"]);
            real_git(path, &["commit", "-qm", "main renames olddir to newdir"]);
            real_git(path, &["config", "merge.directoryRenames", value]);
        }
        real_git(&twin.git_path, &["merge", "-q", "topic", "-m", "merge topic"]);
        let outcome = start_merge(
            twin.gitvane_path.to_str().expect("utf8 path"),
            "topic",
            false,
            Some("merge topic"),
            GitEnvironmentPolicy::HonourCaller,
            StructuralPolicy::Disabled,
        )
        .expect("a disabled directory-rename policy must not block the merge");
        assert!(matches!(outcome.status, MergeStatus::Merged), "value {value}");
        assert!(
            twin.gitvane_path.join("olddir/b.txt").exists(),
            "value {value}: b.txt must stay in olddir, not be relocated to newdir"
        );
        assert_eq!(
            head_tree_id(&twin.gitvane_path),
            head_tree_id(&twin.git_path),
            "value {value}: merged tree diverged from real git"
        );
        assert_index_matches(&twin);
        assert_worktree_matches(&twin);
    }
}

// git falls back to the default conflict marker width on an unparsable
// conflict-marker-size attribute instead of failing the whole merge.
// NGG-4248 (review M L4).
#[test]
fn unparsable_conflict_marker_size_falls_back_to_the_default() {
    let twin = TwinRepos::init("conflict-marker-size-fallback");
    for path in [&twin.gitvane_path, &twin.git_path] {
        prepare_repository(path);
        commit_file(path, "file.txt", "one\ntwo\nthree\n", "base");
        fs::write(path.join(".gitattributes"), "file.txt conflict-marker-size=banana\n")
            .expect("write gitattributes");
        real_git(path, &["add", ".gitattributes"]);
        real_git(path, &["commit", "-qm", "base sets a bad conflict-marker-size"]);
        real_git(path, &["branch", "topic"]);
        real_git(path, &["checkout", "-q", "topic"]);
        commit_file(path, "file.txt", "one\nTOPIC\nthree\n", "topic edits line two");
        real_git(path, &["checkout", "-q", "main"]);
        commit_file(path, "file.txt", "one\nMAIN\nthree\n", "main edits line two");
    }
    let control = real_git_output(&twin.git_path, &["merge", "topic"]);
    assert!(
        !control.status.success(),
        "fixture bug: real git must see a conflict here\nstderr={}",
        String::from_utf8_lossy(&control.stderr)
    );
    let outcome = start_merge(
        twin.gitvane_path.to_str().expect("utf8 path"),
        "topic",
        false,
        None,
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    )
    .expect("an unparsable conflict-marker-size must not fail the merge");
    assert!(matches!(outcome.status, MergeStatus::Conflicted));
    assert_head_matches(&twin);
    assert_refs_match(&twin);
    assert_index_matches(&twin);
    assert_worktree_matches(&twin);
    assert_state_files_match(&twin);
}
