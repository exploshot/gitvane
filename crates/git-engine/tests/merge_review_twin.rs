use std::path::Path;
use std::process::Command;

use git_engine::{
    GitEnvironmentPolicy, MergeOutcome, MergeStatus, StructuralPolicy, abort_merge,
    add_worktree_from_start, checkout_branch, reset_branch, start_merge,
};
use shared_errors::Error;
use shared_types::{CheckoutRequest, ResetMode, ResetRequest};

use crate::common::git_twin::{
    TwinRepos, apply_fixed_environment, assert_child_succeeded, assert_head_matches,
    assert_index_matches, assert_refs_match, assert_state_files_match, assert_worktree_matches,
    child_failure, real_git, real_git_output, spawn_gitvane_child,
};

const SHELL_HELPERS: &str = r#"
git symbolic-ref HEAD refs/heads/main
git config core.logAllRefUpdates true
lines() { awk -v name="$1" 'BEGIN { for (n = 1; n <= 40; n++) print "line number", name, n }'; }
edit() {
    awk -v at="$2" -v with="$3" '{ print (NR == at) ? $0 " " with : $0 }' "$1" > .git/edited
    cat .git/edited > "$1"
}
commit() { git add -A; git commit -qm "$1"; }
topic() { commit base; git checkout -q -b topic; }
main() { commit topic; git checkout -q main; }
gitlink() { git update-index --add --cacheinfo "160000,1111111111111111111111111111111111111111,$1"; }
submodule() {
    git init -q sub
    TREE=$(git -C sub mktree < /dev/null)
    FIRST=$(git -C sub commit-tree "$TREE" -m 1)
    SECOND=$(git -C sub commit-tree "$TREE" -p "$FIRST" -m 2)
    THIRD=$(git -C sub commit-tree "$TREE" -p "$SECOND" -m 3)
    printf '[submodule "sub"]\n\tpath = sub\n\turl = ./sub\n' > .gitmodules
    git add .gitmodules
}
submodule_at() {
    git -C sub update-ref HEAD "$1"
    git update-index --add --cacheinfo "160000,$1,sub"
    git commit -qm "$2"
}
cross() { TOPIC=$(git rev-parse topic); MAIN=$(git rev-parse main); }
merge_and() { git merge -q "$1" -m "$3" > /dev/null 2>&1 || true; eval "$2"; git add -A; git commit -q --allow-empty -m "$3"; }
"#;

fn shell(path: &Path, script: &str) {
    let mut command = Command::new("sh");
    command.current_dir(path).args(["-ec", &format!("{SHELL_HELPERS}\n{script}")]);
    apply_fixed_environment(&mut command);
    let output = command.output().expect("fixture shell");
    assert!(output.status.success(), "{script}\n{}", String::from_utf8_lossy(&output.stderr));
}

const MODIFY_DELETE_CROSS: &str =
    "echo 1 > f; echo k > k; topic; echo 2 > f; main; git rm -q f; commit main; cross
    merge_and $TOPIC 'git rm -qf f' left
    git checkout -q topic; merge_and $MAIN 'echo 2 > f' right; git checkout -q main";
const SWAP_BRANCHES: &str =
    "git branch -m main other; git branch -m topic main; git branch -m other topic";

const CASES: &[(&str, &str)] = &[
    (
        "directory-becomes-file-in-theirs",
        "mkdir a; echo x > a/x; echo o > o; topic; rm -r a; echo file > a; main; echo oo > o; commit main",
    ),
    (
        "directory-becomes-file-in-ours",
        "mkdir a; echo x > a/x; echo o > o; topic; echo oo > o; main; rm -r a; echo file > a; commit main",
    ),
    (
        "directory-becomes-symlink",
        "mkdir a; echo x > a/x; echo o > o; topic; rm -r a; ln -s o a; main; echo oo > o; commit main",
    ),
    (
        "directory-becomes-gitlink",
        "mkdir a; echo x > a/x; echo o > o; commit base; git checkout -q -b topic
         git rm -rq a; gitlink a; git commit -qm topic; git checkout -q main; echo oo > o; commit main",
    ),
    (
        "directory-rename-target-exists",
        "mkdir a b; lines q > a/x; lines z > b/f; topic; echo new > a/f; main; git mv a/x b/x; commit main",
    ),
    (
        "directory-rename-target-added-by-us",
        "mkdir a; lines q > a/x; topic; echo new > a/f; main; mkdir b; git mv a/x b/x; echo own > b/f; commit main",
    ),
    (
        "directory-rename-applied-target-exists",
        "git config merge.directoryRenames true
         mkdir a b; lines q > a/x; lines z > b/f; topic; echo new > a/f; main; git mv a/x b/x; commit main",
    ),
    (
        "directory-rename-target-is-a-directory",
        "mkdir -p a b/f; lines q > a/x; echo z > b/f/z; topic; echo new > a/f; main; git mv a/x b/x; commit main",
    ),
    (
        "two-directories-renamed-into-one",
        "mkdir a c; lines q > a/x; lines z > c/y; topic; echo 1 > a/f; echo 2 > c/f; main
         mkdir b; git mv a/x b/x; git mv c/y b/y; commit main",
    ),
    (
        "directory-rename-split",
        "mkdir a; lines q > a/x; lines z > a/y; topic; echo new > a/f; main
         mkdir b d; git mv a/x b/x; git mv a/y d/y; commit main",
    ),
    (
        "nested-directory-rename",
        "mkdir -p a/s; lines q > a/s/x; topic; echo 1 > a/f; echo 2 > a/s/f; main; git mv a b; commit main",
    ),
    (
        "directory-renamed-to-the-root",
        "mkdir a; lines q > a/x; topic; echo new > a/f; main; git mv a/x x; commit main",
    ),
    (
        "file-moved-into-a-renamed-directory",
        "mkdir a; lines q > a/x; lines z > o; topic; git mv o a/o; main; mkdir b; git mv a/x b/x; commit main",
    ),
    ("cross-merged-modify-delete", MODIFY_DELETE_CROSS),
    ("cross-merged-delete-modify", MODIFY_DELETE_CROSS),
    (
        "cross-merged-binary",
        r"printf '0\0' > f; echo k > k; topic; printf '2\0' > f; main; printf '1\0' > f; commit main; cross
         merge_and $TOPIC 'printf 1\\0 > f' left
         git checkout -q topic; merge_and $MAIN 'printf 2\\0 > f' right; git checkout -q main",
    ),
    (
        "cross-merged-symlink",
        "echo k > k; ln -s k s; topic; ln -sfn r s; main; ln -sfn l s; commit main; cross
         merge_and $TOPIC 'ln -sfn l s' left
         git checkout -q topic; merge_and $MAIN 'ln -sfn r s' right; git checkout -q main",
    ),
    (
        "cross-merged-twice",
        "echo O > g; topic; echo b > b1; main; echo a > a1; commit main; cross
         git merge -q $TOPIC -m left; echo X1 > g; commit left
         git checkout -q topic; git merge -q $MAIN -m right; echo y > y1; commit right; cross
         git checkout -q main; git merge -q $TOPIC -m left; git checkout -q topic; git merge -q $MAIN -m right
         echo B > g; commit right; git checkout -q main; echo x2 > x2; commit left",
    ),
    (
        "renamed-file-with-a-new-first-line",
        "lines q > a; topic; edit a 30 topic; main; git mv a b; { echo first; lines q; } > b; commit main",
    ),
    (
        "renamed-file-with-new-line-ends",
        r#"lines q > a; topic; echo t > t; main; git rm -q a; lines q | awk '{ printf "%s\r\n", $0 }' > b; commit main"#,
    ),
    (
        "renamed-binary-file",
        r"{ printf 'x\0'; lines q; } > a; topic; chmod +x a; main; git mv a b; edit b 3 main; commit main",
    ),
    (
        "file-half-kept-is-renamed",
        "awk 'BEGIN { for (n = 100; n < 120; n++) print n }' > a; topic; chmod +x a; main; git rm -q a
         awk 'BEGIN { for (n = 100; n < 120; n++) print n < 110 ? n : n + 100 }' > b; commit main",
    ),
    (
        "same-file-name-wins-over-a-closer-copy",
        "mkdir d; lines q > d/f; topic; edit d/f 30 topic; main; git rm -q d/f; mkdir e
         lines q > e/other; edit e/other 3 y; lines q > e/f; edit e/f 3 x; edit e/f 4 x; edit e/f 5 x; commit main",
    ),
    (
        "directory-partly-moved-and-edited",
        "mkdir a b; lines 1 > a/1; lines 2 > a/2; lines 3 > a/3; echo k > b/k; topic; echo n > a/new; main
         git mv a/1 a/2 b/; echo edit >> a/3; commit main",
    ),
    (
        "directory-moved-and-filled-again",
        "mkdir a b; lines 1 > a/1; lines 2 > a/2; echo k > b/k; topic; echo n > a/new; main
         git mv a/1 a/2 b/; mkdir -p a; echo stub > a/stub; commit main",
    ),
    (
        "rename-meets-a-copy-and-an-edit",
        "lines q > a; topic; cp a cc; edit a 30 edited; main; git mv a cc; commit main",
    ),
    (
        "rename-meets-an-added-file-and-an-edit",
        "lines q > a; topic; lines z > cc; edit a 30 edited; main; git mv a cc; commit main",
    ),
    (
        "rename-meets-an-added-file-and-a-conflict",
        "lines q > a; topic; lines z > cc; edit a 30 topic; main; git mv a cc; edit cc 30 main; commit main",
    ),
    (
        "rename-meets-an-added-file-and-a-delete",
        "lines q > a; topic; git rm -q a; lines z > b; main; git mv a b; commit main",
    ),
    (
        "two-files-renamed-to-one-name",
        "lines q > a; lines z > b; topic; git mv a cc; edit b 3 topic; main; git mv b cc; edit a 3 main; commit main",
    ),
    (
        "one-file-renamed-twice-with-edits",
        "lines q > a; topic; git mv a t; edit t 30 topic; main; git mv a o; edit o 3 main; commit main",
    ),
    (
        "renamed-file-conflict-names-both-paths",
        "git config merge.conflictStyle diff3; lines q > a; topic; edit a 30 topic; main; git mv a b; edit b 30 main; commit main",
    ),
    (
        "empty-file-is-no-rename",
        "mkdir a b; : > a/__init__.py; echo k > b/k; topic; echo n > a/__init__.py; main
         git rm -q a/__init__.py; : > b/__init__.py; commit main",
    ),
    (
        "renamed-file-without-text-merge",
        "echo '*.lock -merge' > .gitattributes; lines q > f.lock; topic; edit f.lock 3 topic; main
         git mv f.lock g.lock; edit g.lock 30 main; commit main",
    ),
    (
        "renamed-file-with-union-merge",
        "echo 'b merge=union' > .gitattributes; lines q > a; topic; edit a 3 topic; main
         git mv a b; edit b 3 main; commit main",
    ),
    (
        "rename-meets-a-gitlink",
        "lines q > a; commit base; git checkout -q -b topic; git rm -q a; gitlink b; git commit -qm topic
         git checkout -q main; git mv a b; commit main",
    ),
    (
        "file-becomes-symlink-and-is-deleted",
        "echo 1 > f; echo k > k; topic; git rm -q f; main; rm f; ln -s k f; commit main",
    ),
    (
        "renamed-file-becomes-symlink",
        "lines q > f; echo k > k; topic; rm f; ln -s k f; main; git mv f g; commit main",
    ),
    ("file-meets-symlink", "echo k > k; topic; ln -s k s; main; echo s > s; commit main"),
    (
        "edited-file-becomes-symlink",
        "echo k > k; lines s > s; topic; rm s; ln -s k s; main; echo e >> s; commit main",
    ),
    (
        "edited-file-becomes-directory",
        "echo k > k; lines s > a; topic; rm a; mkdir a; echo x > a/x; main; echo e >> a; commit main",
    ),
    (
        "name-beside-a-directory-is-taken",
        "echo k > k; echo busy > 'a~HEAD'; topic; mkdir a; echo x > a/x; main; echo e > a; commit main",
    ),
    (
        "both-added-with-different-modes",
        "echo k > k; topic; echo s > s; chmod +x s; main; echo s > s; commit main",
    ),
    (
        "same-edit-on-both-sides-is-dirty",
        "echo 1 > f; echo k > k; topic; echo 2 > f; echo kk > k; main; echo 2 > f; commit main; echo mine > f",
    ),
    (
        "submodule-sides-behind-the-base",
        "submodule; submodule_at $THIRD base; git checkout -q -b topic; submodule_at $SECOND topic
         git checkout -q main; submodule_at $FIRST main",
    ),
    (
        "submodule-fast-forwards",
        "submodule; submodule_at $FIRST base; git checkout -q -b topic; submodule_at $THIRD topic
         git checkout -q main; submodule_at $SECOND main",
    ),
];
const CHILD: &str = "GITVANE_MERGE_REVIEW_TWIN_CASE";
const TEST: &str = "merge_review_twin::reviewed_merges_match_stock_git";

fn merge_topic(path: &Path) -> Result<MergeOutcome, Error> {
    start_merge(
        path.to_str().expect("UTF-8 repository"),
        "topic",
        false,
        None,
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    )
}

fn build(twin: &TwinRepos, script: &str) {
    for path in [&twin.gitvane_path, &twin.git_path] {
        shell(path, script);
    }
}

fn assert_repositories_match(twin: &TwinRepos) {
    assert_refs_match(twin);
    assert_index_matches(twin);
    assert_worktree_matches(twin);
    assert_state_files_match(twin);
}

#[test]
fn reviewed_merges_match_stock_git() {
    let Ok(name) = std::env::var(CHILD) else {
        assert!(CASES.len() >= 46, "the case table must be populated");
        let failures: Vec<String> = CASES
            .iter()
            .filter_map(|(case, _)| {
                child_failure(&spawn_gitvane_child(CHILD, case, TEST))
                    .map(|failure| format!("{case}:\n{failure}"))
            })
            .collect();
        assert!(failures.is_empty(), "{}", failures.join("\n---\n"));
        return;
    };
    let (_, script) = CASES.iter().find(|(case, _)| *case == name).expect("registered case");
    let twin = TwinRepos::init(&format!("merge-review-{name}"));
    build(&twin, script);
    if name == "cross-merged-delete-modify" {
        build(&twin, SWAP_BRANCHES);
        for path in [&twin.gitvane_path, &twin.git_path] {
            real_git(path, &["checkout", "-qf", "main"]);
        }
    }
    let control = real_git_output(&twin.git_path, &["merge", "--no-edit", "topic"]);
    let outcome = merge_topic(&twin.gitvane_path).expect("GitVane merge");
    assert_eq!(
        matches!(outcome.status, MergeStatus::Conflicted),
        !control.status.success(),
        "{}",
        String::from_utf8_lossy(&control.stdout)
    );
    assert_repositories_match(&twin);
}

fn as_child(name: &str) -> bool {
    if std::env::var(CHILD).is_ok() {
        return true;
    }
    assert_child_succeeded(&spawn_gitvane_child(
        CHILD,
        name,
        &format!("merge_review_twin::{name}"),
    ));
    false
}

const TEXT_CONFLICT: &str =
    "lines q > a; topic; edit a 30 topic; echo n > n; main; edit a 30 main; commit main";

#[test]
fn a_held_index_lock_leaves_files_and_index_alone() {
    if !as_child("a_held_index_lock_leaves_files_and_index_alone") {
        return;
    }
    let twin = TwinRepos::init("merge-review-held-lock");
    build(&twin, TEXT_CONFLICT);
    let locks = [&twin.gitvane_path, &twin.git_path].map(|path| path.join(".git/index.lock"));
    for lock in &locks {
        std::fs::write(lock, "").expect("hold the index lock");
    }
    let control = real_git_output(&twin.git_path, &["merge", "--no-edit", "topic"]);
    assert!(!control.status.success(), "git must refuse a held index lock");
    let error = merge_topic(&twin.gitvane_path).expect_err("a held index lock must refuse");
    assert!(matches!(error, Error::WorktreeLockedByAgent { .. }), "{error:?}");
    for lock in &locks {
        std::fs::remove_file(lock).expect("release the index lock");
    }
    assert_refs_match(&twin);
    assert_index_matches(&twin);
    assert_worktree_matches(&twin);
    assert!(!twin.gitvane_path.join(".git/MERGE_HEAD").exists());
}

#[test]
fn merge_head_never_exists_beside_an_index_without_the_conflict() {
    if !as_child("merge_head_never_exists_beside_an_index_without_the_conflict") {
        return;
    }
    let twin = TwinRepos::init("merge-review-hook-order");
    build(&twin, TEXT_CONFLICT);
    shell(
        &twin.gitvane_path,
        r#"git config --unset core.hooksPath
        mkdir -p .git/hooks
        cat > .git/hooks/post-index-change <<'HOOK'
#!/bin/sh
if test -f .git/MERGE_HEAD; then state=merging; else state=before; fi
echo "$state $(git ls-files -u | wc -l | tr -d ' ')" >> .git/observed
HOOK
        chmod +x .git/hooks/post-index-change"#,
    );
    let outcome = merge_topic(&twin.gitvane_path).expect("GitVane merge");
    assert!(matches!(outcome.status, MergeStatus::Conflicted), "{outcome:?}");
    let observed = std::fs::read_to_string(twin.gitvane_path.join(".git/observed"))
        .expect("the hook must have run");
    assert!(observed.lines().any(|line| line.ends_with(" 3")), "{observed}");
    assert!(!observed.lines().any(|line| line == "merging 0"), "{observed}");
}

#[test]
fn an_autostash_keeps_a_directory_that_became_a_file() {
    if !as_child("an_autostash_keeps_a_directory_that_became_a_file") {
        return;
    }
    let twin = TwinRepos::init("merge-review-autostash");
    build(
        &twin,
        "git config merge.autoStash true; mkdir a; echo x > a/x; echo o > o; topic; echo oo > o; main
         echo k > k; commit main; git rm -rq a; echo file > a; git add a",
    );
    real_git(&twin.git_path, &["merge", "--no-edit", "topic"]);
    let outcome = merge_topic(&twin.gitvane_path).expect("GitVane merge");
    assert!(matches!(outcome.status, MergeStatus::Merged), "{outcome:?}");
    assert_worktree_matches(&twin);
    assert_eq!(std::fs::read(twin.gitvane_path.join("a")).expect("stashed file"), b"file\n");
}

// NGG-4248 review C L1: aborting a conflicted merge must still restore the
// autostash, not lose it to a window opened by clearing state too early.
#[test]
fn merge_abort_restores_the_autostash() {
    if !as_child("merge_abort_restores_the_autostash") {
        return;
    }
    let twin = TwinRepos::init("merge-review-abort-autostash");
    build(&twin, TEXT_CONFLICT);
    build(&twin, "git config merge.autoStash true; echo local > local; git add local");
    let control = real_git_output(&twin.git_path, &["merge", "--no-edit", "topic"]);
    assert!(!control.status.success(), "the merge must conflict");
    real_git(&twin.git_path, &["merge", "--abort"]);
    let outcome = merge_topic(&twin.gitvane_path).expect("GitVane merge");
    assert!(matches!(outcome.status, MergeStatus::Conflicted), "{outcome:?}");
    let ours = twin.gitvane_path.to_str().expect("utf-8 path");
    abort_merge(ours, GitEnvironmentPolicy::HonourCaller).expect("abort restores the autostash");
    assert!(!twin.gitvane_path.join(".git/MERGE_HEAD").exists());
    assert_worktree_matches(&twin);
    assert_eq!(std::fs::read(twin.gitvane_path.join("local")).expect("restored stash"), b"local\n");
}

fn hard_reset(path: &Path, target: &str) -> Result<(), Error> {
    let request = ResetRequest {
        branch_name: "main".to_owned(),
        target_oid: real_git(path, &["rev-parse", target]),
        target_expression: None,
        mode: ResetMode::Hard,
        expected_oid: None,
        confirm_without_backup: true,
        confirmed_unsaved_paths: Vec::new(),
    };
    let path = path.to_str().expect("UTF-8 repository");
    reset_branch(path, &request, GitEnvironmentPolicy::HonourCaller).map(|_| ())
}

#[test]
fn a_tree_with_git_directory_entries_never_reaches_the_disk() {
    if !as_child("a_tree_with_git_directory_entries_never_reaches_the_disk") {
        return;
    }
    for (index, folder) in [".git", ".GIT", "git~1"].into_iter().enumerate() {
        let twin = TwinRepos::init(&format!("merge-review-evil-{index}"));
        build(
            &twin,
            &format!(
                r#"echo a > a; commit base
                hook=$(printf '#!/bin/sh\necho ran > ran\n' | git hash-object -w --stdin)
                hooks=$(printf '100755 blob %s\tPOST-index-change\n100755 blob %s\tpost-index-change\n' "$hook" "$hook" | git mktree)
                inner=$(printf '040000 tree %s\thooks\n' "$hooks" | git mktree)
                evil=$(printf '040000 tree %s\t{folder}\n' "$inner" | git mktree)
                git branch topic "$(git commit-tree "$evil" -p HEAD -m evil)"
                git config core.ignorecase true"#
            ),
        );
        let hook = twin.gitvane_path.join(".git/hooks/post-index-change");
        assert!(!real_git_output(&twin.git_path, &["reset", "--hard", "topic"]).status.success());
        assert!(!real_git_output(&twin.git_path, &["merge", "topic"]).status.success());
        hard_reset(&twin.gitvane_path, "topic").expect_err("an invalid path must refuse");
        merge_topic(&twin.gitvane_path).expect_err("an invalid path must refuse");
        assert!(!hook.exists(), "{folder}: a tree wrote into .git");
        assert!(!twin.gitvane_path.join("ran").exists(), "{folder}: a fetched hook ran");
        assert_refs_match(&twin);
        assert_index_matches(&twin);
        assert_worktree_matches(&twin);
    }
}

#[test]
fn a_filtered_checkout_refuses_git_directory_entries() {
    if !as_child("a_filtered_checkout_refuses_git_directory_entries") {
        return;
    }
    let entries = [".git", ".GIT", "git~1"].map(|name| [(name, "tree"), (name, "link")]);
    for (index, (folder, kind)) in entries.concat().into_iter().chain([("..", "tree")]).enumerate()
    {
        let twin = TwinRepos::init(&format!("merge-review-evil-filter-{index}"));
        let entry = match kind {
            "tree" => format!(r"040000 tree %s\t{folder}\n' $inner"),
            _ => format!(r"160000 commit %s\t{folder}\n' $(git rev-parse HEAD)"),
        };
        build(
            &twin,
            &format!(
                r#"echo '*.f filter=up' > .gitattributes; echo a > a.f; commit base
                git config filter.up.clean cat; git config filter.up.smudge cat
                blob=$(echo b | git hash-object -w --stdin)
                inner=$(printf '100644 blob %s\tplanted\n' "$blob" | git mktree)
                evil=$({{ git ls-tree HEAD .gitattributes; printf '100644 blob %s\ta.f\n' "$blob"
                printf '{entry}; }} | git mktree --missing)
                git branch topic "$(git commit-tree "$evil" -p HEAD -m evil)""#
            ),
        );
        let ours = twin.gitvane_path.to_str().expect("UTF-8 repository");
        let request = CheckoutRequest { target: "topic".to_owned() };
        let policy = GitEnvironmentPolicy::HonourCaller;
        assert!(!real_git_output(&twin.git_path, &["checkout", "topic"]).status.success());
        checkout_branch(ours, &request, policy).expect_err("an invalid path must refuse");
        add_worktree_from_start(ours, "linked", "linked", "linked", "topic", policy)
            .expect_err("an invalid path must refuse in a new checkout too");
        let mut names: Vec<_> = std::fs::read_dir(&twin.gitvane_path)
            .expect("repository folder")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        names.sort();
        assert_eq!(names, [".git", ".gitattributes", "a.f"], "{folder} as {kind}");
        assert!(!twin.gitvane_path.join(".git/planted").exists(), "{folder} as {kind}");
        assert!(!twin.gitvane_path.with_file_name("planted").exists(), "{folder} as {kind}");
        assert_head_matches(&twin);
        assert_index_matches(&twin);
        assert_worktree_matches(&twin);
    }
}

#[test]
fn a_filtered_checkout_never_writes_through_a_symlink() {
    if !as_child("a_filtered_checkout_never_writes_through_a_symlink") {
        return;
    }
    let twin = TwinRepos::init("merge-review-filter-symlink");
    for path in [&twin.gitvane_path, &twin.git_path] {
        std::fs::create_dir(path.with_extension("away")).expect("folder outside the repository");
    }
    build(
        &twin,
        r#"echo '*.f filter=up' > .gitattributes; echo a > a.f; mkdir in; echo x > in/x.f; commit base
        git config filter.up.clean cat; git config filter.up.smudge cat
        git checkout -q -b topic; echo y > in/x.f; echo n > in/n.f; commit topic; git checkout -q main
        rm -r in; away=$(pwd).away; echo keep > "$away/x.f"; ln -s "$away" in"#,
    );
    let ours = twin.gitvane_path.to_str().expect("UTF-8 repository");
    let request = CheckoutRequest { target: "topic".to_owned() };
    checkout_branch(ours, &request, GitEnvironmentPolicy::HonourCaller)
        .expect_err("a symlink in place of the folder must refuse");
    let outside = twin.gitvane_path.with_extension("away");
    assert_eq!(std::fs::read(outside.join("x.f")).expect("outside file"), b"keep\n");
    assert!(!outside.join("n.f").exists());
}

#[test]
fn a_hard_reset_never_writes_through_a_symlink() {
    if !as_child("a_hard_reset_never_writes_through_a_symlink") {
        return;
    }
    let twin = TwinRepos::init("merge-review-symlink");
    build(
        &twin,
        "echo secret > ../outside; ln -s ../outside Foo; topic; rm Foo; echo pay > Foo; echo q > foo; main
         git config core.ignorecase true",
    );
    real_git(&twin.git_path, &["reset", "-q", "--hard", "topic"]);
    hard_reset(&twin.gitvane_path, "topic").expect("GitVane hard reset");
    let outside = twin.gitvane_path.with_file_name("outside");
    assert_eq!(std::fs::read(outside).expect("outside file"), b"secret\n");
    assert_index_matches(&twin);
    assert_worktree_matches(&twin);
}

#[test]
fn a_hard_reset_keeps_a_file_below_a_symlink_outside_the_sparse_cone() {
    if !as_child("a_hard_reset_keeps_a_file_below_a_symlink_outside_the_sparse_cone") {
        return;
    }
    let twin = TwinRepos::init("merge-review-sparse-symlink");
    for path in [&twin.gitvane_path, &twin.git_path] {
        std::fs::create_dir(path.with_extension("away")).expect("folder outside the repository");
    }
    build(
        &twin,
        "mkdir in d; echo k > in/k; echo z > d/z; topic; git checkout -q main; echo z2 > d/z; commit main
         git sparse-checkout set --cone in; away=$(pwd).away; echo keep > \"$away/z\"; ln -s \"$away\" d",
    );
    real_git(&twin.git_path, &["reset", "-q", "--hard", "topic"]);
    hard_reset(&twin.gitvane_path, "topic").expect("GitVane hard reset");
    let outside = twin.gitvane_path.with_extension("away").join("z");
    assert_eq!(std::fs::read(outside).expect("outside file"), b"keep\n");
    assert_index_matches(&twin);
    assert_worktree_matches(&twin);
}

// see NGG-4248
#[test]
fn aborting_a_merge_keeps_an_own_file_outside_the_sparse_cone() {
    if !as_child("aborting_a_merge_keeps_an_own_file_outside_the_sparse_cone") {
        return;
    }
    for filtered in [false, true] {
        let twin = TwinRepos::init(&format!("merge-review-own-file-{filtered}"));
        let attributes = if filtered {
            "git config filter.x.clean cat; git config filter.x.smudge cat; echo '* filter=x' > .gitattributes"
        } else {
            ":"
        };
        build(
            &twin,
            &format!(
                "{attributes}; mkdir in d; echo k > in/i; echo z > d/z; topic; git rm -q d/z; echo t > in/i; main
                 echo m > in/i; commit main; git sparse-checkout set --cone in"
            ),
        );
        assert!(!real_git_output(&twin.git_path, &["merge", "topic"]).status.success());
        let outcome = merge_topic(&twin.gitvane_path).expect("GitVane merge");
        assert!(matches!(outcome.status, MergeStatus::Conflicted), "{outcome:?}");
        for path in [&twin.gitvane_path, &twin.git_path] {
            std::fs::create_dir_all(path.join("d")).expect("own folder");
            std::fs::write(path.join("d/z"), "own\n").expect("own file");
        }
        real_git(&twin.git_path, &["merge", "--abort"]);
        let ours = twin.gitvane_path.to_str().expect("UTF-8 repository");
        abort_merge(ours, GitEnvironmentPolicy::HonourCaller).expect("GitVane abort");
        let own = std::fs::read(twin.gitvane_path.join("d/z")).expect("own file after the abort");
        assert_eq!(own, b"own\n");
        assert_index_matches(&twin);
        assert_worktree_matches(&twin);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn aborting_a_merged_case_only_rename_works_where_the_disk_folds_case() {
    if !as_child("aborting_a_merged_case_only_rename_works_where_the_disk_folds_case") {
        return;
    }
    let twin = TwinRepos::init("merge-review-case-rename");
    build(
        &twin,
        "lines q > README.md; git config core.ignorecase true; topic; git mv README.md readme.md; edit readme.md 30 topic
         main; edit README.md 30 main; commit main",
    );
    if !twin.gitvane_path.join("readme.md").exists() {
        eprintln!("skipping: the disk does not fold case");
        return;
    }
    let before = std::fs::read(twin.gitvane_path.join("README.md")).expect("file before the merge");
    let outcome = merge_topic(&twin.gitvane_path).expect("GitVane merge");
    assert!(matches!(outcome.status, MergeStatus::Conflicted), "{outcome:?}");
    let path = twin.gitvane_path.to_str().expect("UTF-8 repository");
    git_engine::abort_merge(path, GitEnvironmentPolicy::HonourCaller).expect("abort");
    assert_eq!(std::fs::read(twin.gitvane_path.join("README.md")).expect("file"), before);
}
