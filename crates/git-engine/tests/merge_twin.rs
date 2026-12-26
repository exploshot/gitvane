#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use git_engine::{GitEnvironmentPolicy, MergeStatus, StructuralPolicy, start_merge};
use git2::Oid;

use crate::common::git_twin::{
    TwinRepos, assert_commits_match, assert_index_matches, assert_refs_match,
    assert_state_files_match, assert_worktree_matches, real_git, real_git_output,
    spawn_gitvane_child,
};

fn assert_all_cases_succeed(marker_env: &str, cases: &[&str], exact_test_path: &str) {
    let failures: Vec<String> = cases
        .iter()
        .filter_map(|case| {
            let output = spawn_gitvane_child(marker_env, case, exact_test_path);
            (!output.status.success()).then(|| {
                format!(
                    "{case}:\nstdout:\n{}\nstderr:\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                )
            })
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{} of {} cases failed:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n---\n")
    );
}

fn prepare_repository(path: &Path) {
    real_git(path, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    real_git(path, &["config", "core.logAllRefUpdates", "true"]);
}

fn commit_file(path: &Path, name: &str, content: &str, message: &str) {
    fs::write(path.join(name), content).expect("write fixture file");
    real_git(path, &["add", "--", name]);
    real_git(path, &["commit", "-qm", message]);
}

fn make_executable(path: &Path) {
    let mut permissions = fs::metadata(path).expect("fixture metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).expect("mark fixture executable");
}

fn assert_complete(twin: &TwinRepos) {
    assert_refs_match(twin);
    assert_index_matches(twin);
    assert_worktree_matches(twin);
    assert_state_files_match(twin);
}

fn build_case(path: &Path, case: &str) {
    prepare_repository(path);
    match case {
        "text-clean" => {
            commit_file(path, "a.txt", "one\ntwo\nthree\n", "base");
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            commit_file(path, "b.txt", "topic file\n", "topic adds b");
            real_git(path, &["checkout", "-q", "main"]);
            commit_file(path, "c.txt", "main file\n", "main adds c");
        }
        "text-conflict" => {
            commit_file(path, "a.txt", "one\ntwo\nthree\n", "base");
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            commit_file(path, "a.txt", "one\nTWO\nthree\n", "topic edits line two");
            real_git(path, &["checkout", "-q", "main"]);
            commit_file(path, "a.txt", "one\ntwo-main\nthree\n", "main edits line two");
        }
        "crlf" => {
            commit_file(path, "a.txt", "one\r\ntwo\r\nthree\r\n", "base crlf");
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            commit_file(path, "a.txt", "one\r\ntwo\r\nfour\r\n", "topic edits crlf");
            real_git(path, &["checkout", "-q", "main"]);
            commit_file(path, "b.txt", "main file\n", "main adds b");
        }
        "no-trailing-newline" => {
            commit_file(path, "a.txt", "one\ntwo", "base no trailing newline");
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            commit_file(path, "b.txt", "topic file\n", "topic adds b");
            real_git(path, &["checkout", "-q", "main"]);
            commit_file(path, "c.txt", "main file\n", "main adds c");
        }
        "both-added-same-content" => {
            commit_file(path, "base.txt", "base\n", "base");
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            commit_file(path, "shared.txt", "same\n", "topic adds shared");
            real_git(path, &["checkout", "-q", "main"]);
            commit_file(path, "shared.txt", "same\n", "main adds shared");
        }
        "both-added-different-content" => {
            commit_file(path, "base.txt", "base\n", "base");
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            commit_file(path, "shared.txt", "topic version\n", "topic adds shared");
            real_git(path, &["checkout", "-q", "main"]);
            commit_file(path, "shared.txt", "main version\n", "main adds shared");
        }
        "delete-modify" => {
            commit_file(path, "a.txt", "one\ntwo\nthree\n", "base");
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            real_git(path, &["rm", "-q", "a.txt"]);
            real_git(path, &["commit", "-qm", "topic deletes a"]);
            real_git(path, &["checkout", "-q", "main"]);
            commit_file(path, "a.txt", "one\nTWO\nthree\n", "main edits a");
        }
        "modify-delete" => {
            commit_file(path, "a.txt", "one\ntwo\nthree\n", "base");
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            commit_file(path, "a.txt", "one\nTWO\nthree\n", "topic edits a");
            real_git(path, &["checkout", "-q", "main"]);
            real_git(path, &["rm", "-q", "a.txt"]);
            real_git(path, &["commit", "-qm", "main deletes a"]);
        }
        "rename-edit" => {
            commit_file(
                path,
                "old.txt",
                "line one\nline two\nline three\nline four\nline five\n",
                "base",
            );
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            real_git(path, &["mv", "old.txt", "new.txt"]);
            real_git(path, &["commit", "-qm", "topic renames"]);
            real_git(path, &["checkout", "-q", "main"]);
            commit_file(
                path,
                "old.txt",
                "line one\nline two\nedited\nline four\nline five\n",
                "main edits",
            );
        }
        "rename-rename-same-name" => {
            commit_file(path, "old.txt", "line one\nline two\nline three\n", "base");
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            real_git(path, &["mv", "old.txt", "renamed.txt"]);
            real_git(path, &["commit", "-qm", "topic renames"]);
            real_git(path, &["checkout", "-q", "main"]);
            real_git(path, &["mv", "old.txt", "renamed.txt"]);
            real_git(path, &["commit", "-qm", "main renames the same way"]);
        }
        "rename-rename-different-names" => {
            commit_file(path, "old.txt", "line one\nline two\nline three\n", "base");
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            real_git(path, &["mv", "old.txt", "topic-name.txt"]);
            real_git(path, &["commit", "-qm", "topic renames"]);
            real_git(path, &["checkout", "-q", "main"]);
            real_git(path, &["mv", "old.txt", "main-name.txt"]);
            real_git(path, &["commit", "-qm", "main renames differently"]);
        }
        "rename-delete" => {
            commit_file(path, "old.txt", "line one\nline two\nline three\n", "base");
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            real_git(path, &["mv", "old.txt", "new.txt"]);
            real_git(path, &["commit", "-qm", "topic renames"]);
            real_git(path, &["checkout", "-q", "main"]);
            real_git(path, &["rm", "-q", "old.txt"]);
            real_git(path, &["commit", "-qm", "main deletes"]);
        }
        "directory-rename" => {
            fs::create_dir_all(path.join("src")).expect("make src dir");
            fs::write(path.join("src/mod.rs"), "fn a() {}\n").expect("write src file");
            real_git(path, &["add", "."]);
            real_git(path, &["commit", "-qm", "base"]);
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            real_git(path, &["mv", "src", "lib"]);
            real_git(path, &["commit", "-qm", "topic renames dir"]);
            real_git(path, &["checkout", "-q", "main"]);
            fs::write(path.join("src/extra.rs"), "fn b() {}\n").expect("write extra file");
            real_git(path, &["add", "."]);
            real_git(path, &["commit", "-qm", "main adds a file in the directory"]);
        }
        "file-directory-clash" => {
            commit_file(path, "thing", "file content\n", "base file");
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            real_git(path, &["rm", "-q", "thing"]);
            fs::create_dir_all(path.join("thing")).expect("make clash dir");
            fs::write(path.join("thing/inner"), "dir content\n").expect("write clash file");
            real_git(path, &["add", "."]);
            real_git(path, &["commit", "-qm", "topic turns thing into a directory"]);
            real_git(path, &["checkout", "-q", "main"]);
            commit_file(path, "other", "main file\n", "main adds other");
        }
        "mode-only" => {
            commit_file(path, "script.sh", "#!/bin/sh\necho hi\n", "base");
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            make_executable(&path.join("script.sh"));
            real_git(path, &["add", "script.sh"]);
            real_git(path, &["commit", "-qm", "topic makes it executable"]);
            real_git(path, &["checkout", "-q", "main"]);
            commit_file(path, "other", "main file\n", "main adds other");
        }
        "symlink" => {
            commit_file(path, "target.txt", "target\n", "base target");
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            std::os::unix::fs::symlink("target.txt", path.join("link")).expect("make symlink");
            real_git(path, &["add", "link"]);
            real_git(path, &["commit", "-qm", "topic adds symlink"]);
            real_git(path, &["checkout", "-q", "main"]);
            commit_file(path, "other", "main file\n", "main adds other");
        }
        "ancestor-up-to-date" => {
            commit_file(path, "a.txt", "one\n", "base");
            real_git(path, &["branch", "topic"]);
            commit_file(path, "a.txt", "one\ntwo\n", "main advances past topic");
        }
        "mode-and-content-clean" => {
            commit_file(path, "script.sh", "#!/bin/sh\necho base\n", "base");
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            make_executable(&path.join("script.sh"));
            real_git(path, &["add", "script.sh"]);
            real_git(path, &["commit", "-qm", "topic makes it executable"]);
            real_git(path, &["checkout", "-q", "main"]);
            commit_file(
                path,
                "script.sh",
                "#!/bin/sh\necho base\necho more\n",
                "main edits content",
            );
        }
        "directory-rename-conflict" => {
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
        }
        "mode-and-edit-mixed" => {
            commit_file(
                path,
                "a.sh",
                "line1\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nline10\n",
                "base",
            );
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            commit_file(
                path,
                "a.sh",
                "line1\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nline10-topic\n",
                "topic edits line 10",
            );
            real_git(path, &["checkout", "-q", "main"]);
            make_executable(&path.join("a.sh"));
            real_git(path, &["add", "a.sh"]);
            real_git(path, &["commit", "-qam", "main chmod+x and edits line 1"]);
            commit_file(
                path,
                "a.sh",
                "line1-main\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nline10\n",
                "main edits line 1",
            );
        }
        "same-directory-rename-no-conflict" => {
            fs::create_dir_all(path.join("src")).expect("make src dir");
            fs::write(path.join("src/foo.rs"), "a\n").expect("write src file");
            real_git(path, &["add", "."]);
            real_git(path, &["commit", "-qm", "base"]);
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            fs::write(path.join("src/new.rs"), "new\n").expect("write topic file");
            real_git(path, &["add", "."]);
            real_git(path, &["commit", "-qm", "topic adds src/new.rs"]);
            real_git(path, &["checkout", "-q", "main"]);
            real_git(path, &["mv", "src/foo.rs", "src/bar.rs"]);
            real_git(path, &["commit", "-qm", "main renames foo.rs to bar.rs within src"]);
        }
        "partial-directory-move-no-conflict" => {
            fs::create_dir_all(path.join("src")).expect("make src dir");
            fs::write(path.join("src/a.txt"), "a\n").expect("write a");
            fs::write(path.join("src/b.txt"), "b\n").expect("write b");
            fs::write(path.join("src/c.txt"), "c\n").expect("write c");
            real_git(path, &["add", "."]);
            real_git(path, &["commit", "-qm", "base"]);
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            fs::write(path.join("src/new.txt"), "new\n").expect("write topic file");
            real_git(path, &["add", "."]);
            real_git(path, &["commit", "-qm", "topic adds src/new.txt"]);
            real_git(path, &["checkout", "-q", "main"]);
            fs::create_dir_all(path.join("dest")).expect("make dest dir");
            real_git(path, &["mv", "src/a.txt", "dest/a.txt"]);
            real_git(path, &["mv", "src/b.txt", "dest/b.txt"]);
            real_git(path, &["commit", "-qm", "main moves a.txt and b.txt, c.txt stays"]);
        }
        "gitlink-add-with-unrelated-rename" => {
            commit_file(path, "old.txt", "line one\nline two\nline three\n", "base");
            let gitlink_oid = real_git(path, &["rev-parse", "HEAD"]);
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            real_git(path, &["mv", "old.txt", "new.txt"]);
            real_git(path, &["commit", "-qm", "topic renames old.txt"]);
            real_git(path, &["checkout", "-q", "main"]);
            fs::write(
                path.join(".gitmodules"),
                "[submodule \"dep\"]\n\tpath = dep\n\turl = ./dep\n",
            )
            .expect("write gitmodules");
            real_git(
                path,
                &["update-index", "--add", "--cacheinfo", &format!("160000,{gitlink_oid},dep")],
            );
            real_git(path, &["add", ".gitmodules"]);
            real_git(path, &["commit", "-qm", "main adds a gitlink"]);
        }
        "assume-unchanged-dirty-is-ignored" => {
            commit_file(path, "keep.txt", "keep\n", "base keep");
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            commit_file(path, "topic.txt", "topic\n", "topic adds file");
            real_git(path, &["checkout", "-q", "main"]);
            commit_file(path, "main.txt", "main\n", "main adds file");
            real_git(path, &["update-index", "--assume-unchanged", "keep.txt"]);
            fs::write(path.join("keep.txt"), "dirty-assume-unchanged\n")
                .expect("dirty the assume-unchanged file");
        }
        "ignored-file-is-overwritten" => {
            commit_file(path, "common.txt", "base\n", "base");
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            commit_file(path, "ignored.txt", "added-by-topic\n", "topic adds ignored.txt");
            real_git(path, &["checkout", "-q", "main"]);
            commit_file(path, "common.txt", "main-change\n", "main edits common.txt");
            fs::write(path.join(".gitignore"), "ignored.txt\n").expect("write gitignore");
            fs::write(path.join("ignored.txt"), "local-ignored-content\n")
                .expect("write ignored local file");
        }
        "binary-conflict" => {
            fs::write(path.join("data.bin"), [0u8, 1, 2, 3, 255]).expect("write base binary");
            real_git(path, &["add", "."]);
            real_git(path, &["commit", "-qm", "base binary"]);
            real_git(path, &["branch", "topic"]);
            real_git(path, &["checkout", "-q", "topic"]);
            fs::write(path.join("data.bin"), [0u8, 1, 2, 3, 254]).expect("write topic binary");
            real_git(path, &["add", "."]);
            real_git(path, &["commit", "-qm", "topic edits binary"]);
            real_git(path, &["checkout", "-q", "main"]);
            fs::write(path.join("data.bin"), [0u8, 1, 2, 3, 100]).expect("write main binary");
            real_git(path, &["add", "."]);
            real_git(path, &["commit", "-qm", "main edits binary"]);
        }
        other => panic!("unknown merge table case {other}"),
    }
}

const CHILD: &str = "GITVANE_MERGE_TABLE_TWIN_CASE";
const TEST: &str = "merge_twin::merge_table_matches_stock_git";
const CASES: &[&str] = &[
    "text-clean",
    "text-conflict",
    "crlf",
    "no-trailing-newline",
    "both-added-same-content",
    "both-added-different-content",
    "delete-modify",
    "modify-delete",
    "rename-edit",
    "rename-rename-same-name",
    "rename-rename-different-names",
    "rename-delete",
    "directory-rename",
    "file-directory-clash",
    "mode-only",
    "symlink",
    "binary-conflict",
    "ancestor-up-to-date",
    "mode-and-content-clean",
    "directory-rename-conflict",
    "mode-and-edit-mixed",
    "same-directory-rename-no-conflict",
    "partial-directory-move-no-conflict",
    "gitlink-add-with-unrelated-rename",
    "assume-unchanged-dirty-is-ignored",
    "ignored-file-is-overwritten",
];

#[test]
fn merge_table_matches_stock_git() {
    let Ok(case) = std::env::var(CHILD) else {
        assert_all_cases_succeed(CHILD, CASES, TEST);
        return;
    };
    assert!(CASES.contains(&case.as_str()), "unregistered merge table case {case}");
    let twin = TwinRepos::init(&format!("merge-table-{case}"));
    build_case(&twin.gitvane_path, &case);
    build_case(&twin.git_path, &case);
    let before = real_git(&twin.git_path, &["rev-parse", "HEAD"]);
    let control = real_git_output(&twin.git_path, &["merge", "--no-edit", "topic"]);
    let path = twin.gitvane_path.to_str().expect("utf8 path");
    let result = start_merge(
        path,
        "topic",
        false,
        None,
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    );
    let outcome = match result {
        Ok(outcome) => outcome,
        Err(error) => panic!(
            "{case}: gitvane merge failed: {error:?} control stderr={}",
            String::from_utf8_lossy(&control.stderr)
        ),
    };
    let gitvane_conflicted = matches!(outcome.status, MergeStatus::Conflicted);
    let control_conflicted = !control.status.success();
    assert_eq!(
        gitvane_conflicted,
        control_conflicted,
        "{case}: gitvane conflicted={gitvane_conflicted} control conflicted={control_conflicted} control stderr={}",
        String::from_utf8_lossy(&control.stderr)
    );
    if control_conflicted {
        assert_eq!(outcome.head_oid, before, "{case}: a conflicted merge must not move HEAD");
    } else {
        let git_head = real_git(&twin.git_path, &["rev-parse", "HEAD"]);
        if git_head == before {
            // A merge of an ancestor is a no-op: "Already up to date." moves
            // no ref on either side. See NGG-4248 (review B H1).
            assert_eq!(
                outcome.head_oid, before,
                "{case}: real git made no new commit but gitvane moved HEAD"
            );
        } else {
            assert_ne!(before, outcome.head_oid, "{case}: merge produced no new commit");
        }
        assert_eq!(outcome.head_oid, git_head, "{case}: head diverged");
        assert_commits_match(
            &twin,
            Oid::from_str(&outcome.head_oid).expect("parse gitvane head"),
            Oid::from_str(&git_head).expect("parse git head"),
        );
    }
    assert_complete(&twin);
}

struct Prng(u64);

impl Prng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn range(&mut self, bound: u64) -> u64 {
        self.next_u64() % bound
    }
}

const RANDOM_SEED: u64 = 0x5EED_F00D_1234_5678;
const RANDOM_PAIR_COUNT: u64 = 48;

struct RandomPlan {
    files: Vec<String>,
    main_edits: Vec<(usize, u64)>,
    topic_edits: Vec<(usize, u64)>,
}

fn random_plan(index: u64) -> RandomPlan {
    let mut rng = Prng(RANDOM_SEED.wrapping_add(index.wrapping_mul(0x9E37_79B9_7F4A_7C15)));
    let file_count = 2 + rng.range(3) as usize;
    let files: Vec<String> =
        (0..file_count).map(|position| format!("file-{position}.txt")).collect();
    let main_count = 1 + rng.range(3) as usize;
    let topic_count = 1 + rng.range(3) as usize;
    let main_edits =
        (0..main_count).map(|_| (rng.range(file_count as u64) as usize, rng.next_u64())).collect();
    let topic_edits =
        (0..topic_count).map(|_| (rng.range(file_count as u64) as usize, rng.next_u64())).collect();
    RandomPlan { files, main_edits, topic_edits }
}

fn apply_random_plan(path: &Path, plan: &RandomPlan) {
    prepare_repository(path);
    for file in &plan.files {
        commit_file(path, file, "base\n", &format!("base {file}"));
    }
    real_git(path, &["branch", "topic"]);
    real_git(path, &["checkout", "-q", "topic"]);
    for (index, token) in &plan.topic_edits {
        let file = &plan.files[*index];
        fs::write(path.join(file), format!("topic-{token}\n")).expect("write topic edit");
        if token % 5 == 0 {
            make_executable(&path.join(file));
        }
        real_git(path, &["add", "--", file]);
        real_git(path, &["commit", "-qm", &format!("topic edits {file}")]);
    }
    real_git(path, &["checkout", "-q", "main"]);
    for (index, token) in &plan.main_edits {
        let file = &plan.files[*index];
        fs::write(path.join(file), format!("main-{token}\n")).expect("write main edit");
        if token % 7 == 0 {
            make_executable(&path.join(file));
        }
        real_git(path, &["add", "--", file]);
        real_git(path, &["commit", "-qm", &format!("main edits {file}")]);
    }
}

const RANDOM_CHILD: &str = "GITVANE_RANDOM_MERGE_TWIN_INDEX";
const RANDOM_TEST: &str = "merge_twin::random_histories_match_git";

#[test]
fn random_histories_match_git() {
    println!("random_histories_match_git seed = {RANDOM_SEED:#x} pairs = {RANDOM_PAIR_COUNT}");
    let Ok(index) = std::env::var(RANDOM_CHILD) else {
        let cases: Vec<String> = (0..RANDOM_PAIR_COUNT).map(|index| index.to_string()).collect();
        let case_refs: Vec<&str> = cases.iter().map(String::as_str).collect();
        assert_all_cases_succeed(RANDOM_CHILD, &case_refs, RANDOM_TEST);
        return;
    };
    let index: u64 = index.parse().expect("numeric random pair index");
    let plan = random_plan(index);
    let twin = TwinRepos::init(&format!("merge-random-{index}"));
    apply_random_plan(&twin.gitvane_path, &plan);
    apply_random_plan(&twin.git_path, &plan);
    let before = real_git(&twin.git_path, &["rev-parse", "HEAD"]);
    let control = real_git_output(&twin.git_path, &["merge", "--no-edit", "topic"]);
    let path = twin.gitvane_path.to_str().expect("utf8 path");
    let result = start_merge(
        path,
        "topic",
        false,
        None,
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    );
    let outcome = match result {
        Ok(outcome) => outcome,
        Err(error) => panic!(
            "pair {index}: gitvane merge failed: {error:?} control stderr={}",
            String::from_utf8_lossy(&control.stderr)
        ),
    };
    let gitvane_conflicted = matches!(outcome.status, MergeStatus::Conflicted);
    let control_conflicted = !control.status.success();
    assert_eq!(
        gitvane_conflicted,
        control_conflicted,
        "pair {index}: gitvane conflicted={gitvane_conflicted} control conflicted={control_conflicted} control stderr={}",
        String::from_utf8_lossy(&control.stderr)
    );
    if control_conflicted {
        assert_eq!(outcome.head_oid, before, "pair {index}: a conflicted merge must not move HEAD");
    } else {
        assert_ne!(before, outcome.head_oid, "pair {index}: merge produced no new commit");
        let git_head = real_git(&twin.git_path, &["rev-parse", "HEAD"]);
        assert_eq!(outcome.head_oid, git_head, "pair {index}: head diverged");
        assert_commits_match(
            &twin,
            Oid::from_str(&outcome.head_oid).expect("parse gitvane head"),
            Oid::from_str(&git_head).expect("parse git head"),
        );
    }
    assert_complete(&twin);
}
