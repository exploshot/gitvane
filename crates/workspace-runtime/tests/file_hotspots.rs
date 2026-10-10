use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use shared_errors::Error;
use workspace_runtime::file_hotspots::{
    FileHotspots, MAX_HOTSPOT_SOURCE_BYTES, from_indexed_commits,
};

const SINCE: i64 = 1_700_000_000;
const COMMIT_TIME: &str = "1700000100 +0000";
const EXPECTED_COMMITS: usize = 5;
const EXPECTED_FILES: usize = 3;
const DIFF_CHECKPOINT_CALL: usize = 3;
const DIFF_REPOSITORY_REMOVAL_CHECKPOINT: usize = 2;

fn git(path: &Path, args: &[&str]) {
    let output = Command::new("git").arg("-C").arg(path).args(args).output().expect("git ran");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

fn commit(path: &Path, file: &str, content: &str) {
    std::fs::write(path.join(file), content).expect("fixture file written");
    git(path, &["add", file]);
    let output = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["commit", "-m", file])
        .env("GIT_AUTHOR_DATE", COMMIT_TIME)
        .env("GIT_COMMITTER_DATE", COMMIT_TIME)
        .output()
        .expect("git commit ran");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn fixture_churn_ranks_by_commits_lines_and_path_on_ties() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let path = directory.path();
    git(path, &["init", "-b", "main"]);
    git(path, &["config", "user.name", "Hotspot fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    commit(path, "a.txt", "one\ntwo\nthree\nfour\nfive\n");
    commit(path, "b.txt", "one\ntwo\nthree\nfour\nfive\n");
    commit(path, "z.txt", "one\ntwo\nthree\nfour\nfive\n");
    commit(path, "a.txt", "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten\n");
    commit(path, "b.txt", "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten\n");
    let repo = path.to_str().expect("UTF-8 path");
    let commits = git_engine::get_commit_graph(repo).expect("indexed fixture commits");
    assert_eq!(commits.len(), EXPECTED_COMMITS);
    let result =
        from_indexed_commits(repo, &commits, SINCE, &|| Ok(())).expect("hotspots computed");
    let FileHotspots::Available { files, .. } = result else { panic!("hotspots unavailable") };
    assert_eq!(files.len(), EXPECTED_FILES);
    assert_eq!(
        files.iter().map(|row| row.path.as_str()).collect::<Vec<_>>(),
        ["a.txt", "b.txt", "z.txt"]
    );
    assert_eq!(files[0].commit_count, 2);
    assert_eq!(files[0].insertions, 10);
    assert_eq!(files[0].deletions, 0);
    assert!(files[0].hotspot);
    assert_eq!(files[1].insertions, files[0].insertions);
    assert_eq!(files[2].commit_count, 1);
}

#[test]
fn newer_window_excludes_fixture_commits() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let path = directory.path();
    git(path, &["init", "-b", "main"]);
    git(path, &["config", "user.name", "Hotspot fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    commit(path, "a.txt", "one\n");
    let repo = path.to_str().expect("UTF-8 path");
    let commits = git_engine::get_commit_graph(repo).expect("indexed fixture commits");
    assert!(!commits.is_empty());
    let result =
        from_indexed_commits(repo, &commits, SINCE + 200, &|| Ok(())).expect("hotspots computed");
    let FileHotspots::Available { files, .. } = result else { panic!("hotspots unavailable") };
    assert!(files.is_empty());
}

#[test]
fn missing_repository_returns_typed_unavailable_hotspots() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let path = directory.path();
    git(path, &["init", "-b", "main"]);
    git(path, &["config", "user.name", "Hotspot fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    commit(path, "a.txt", "one\n");
    let repo = path.to_str().expect("UTF-8 path");
    let commits = git_engine::get_commit_graph(repo).expect("fixture commits");
    assert!(!commits.is_empty());
    let missing = path.join("missing");
    let result =
        from_indexed_commits(missing.to_str().expect("UTF-8 path"), &commits, SINCE, &|| Ok(()))
            .expect("typed outcome");
    assert!(matches!(result, FileHotspots::Unavailable { .. }));
}

#[test]
fn missing_repository_with_no_recent_commits_returns_typed_unavailable_hotspots() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let path = directory.path();
    git(path, &["init", "-b", "main"]);
    git(path, &["config", "user.name", "Hotspot fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    commit(path, "a.txt", "one\n");
    let repo = path.to_str().expect("UTF-8 path");
    let commits = git_engine::get_commit_graph(repo).expect("fixture commits");
    assert!(!commits.is_empty());
    let missing = path.join("missing");
    let result =
        from_indexed_commits(missing.to_str().expect("UTF-8 path"), &commits, SINCE + 200, &|| {
            Ok(())
        })
        .expect("typed outcome");
    assert!(matches!(result, FileHotspots::Unavailable { .. }));
    std::fs::remove_dir_all(path.join(".git")).expect("remove Git metadata");
    let result = from_indexed_commits(repo, &[], SINCE, &|| Ok(())).expect("typed outcome");
    assert!(matches!(result, FileHotspots::Unavailable { .. }));
    std::fs::write(path.join(".git"), "invalid Git metadata").expect("replace Git metadata");
    let result = from_indexed_commits(path.to_str().expect("UTF-8 path"), &[], SINCE, &|| Ok(()))
        .expect("typed outcome");
    assert!(matches!(result, FileHotspots::Unavailable { .. }));
}

#[test]
fn cancellation_during_diff_is_propagated() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let path = directory.path();
    git(path, &["init", "-b", "main"]);
    git(path, &["config", "user.name", "Hotspot fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    commit(path, "a.txt", "one\n");
    let repo = path.to_str().expect("UTF-8 path");
    let commits = git_engine::get_commit_graph(repo).expect("fixture commits");
    assert!(!commits.is_empty());
    let calls = AtomicUsize::new(0);
    let result = from_indexed_commits(repo, &commits, SINCE, &|| {
        if calls.fetch_add(1, Ordering::SeqCst) + 1 == DIFF_CHECKPOINT_CALL {
            return Err(Error::ReviewAnalysisCancelled);
        }
        Ok(())
    });
    assert!(calls.load(Ordering::SeqCst) >= DIFF_CHECKPOINT_CALL);
    assert!(matches!(result, Err(Error::ReviewAnalysisCancelled)));
    let calls = AtomicUsize::new(0);
    let result = from_indexed_commits(repo, &commits, SINCE, &|| {
        if calls.fetch_add(1, Ordering::SeqCst) + 1 == DIFF_REPOSITORY_REMOVAL_CHECKPOINT {
            std::fs::remove_dir_all(path.join(".git")).expect("remove Git metadata");
        }
        Ok(())
    });
    assert!(calls.load(Ordering::SeqCst) >= DIFF_REPOSITORY_REMOVAL_CHECKPOINT);
    assert!(matches!(result, Ok(FileHotspots::Unavailable { .. })));
}

#[test]
fn oversized_indexed_commit_returns_typed_unavailable_hotspots() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let path = directory.path();
    git(path, &["init", "-b", "main"]);
    git(path, &["config", "user.name", "Hotspot fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    commit(path, "a.txt", "one\n");
    let repo = path.to_str().expect("UTF-8 path");
    let mut commits = git_engine::get_commit_graph(repo).expect("fixture commits");
    assert!(!commits.is_empty());
    commits[0].body = Some("x".repeat(MAX_HOTSPOT_SOURCE_BYTES + 1));
    let result = from_indexed_commits(repo, &commits, SINCE, &|| Ok(())).expect("typed outcome");
    assert!(matches!(result, FileHotspots::Unavailable { .. }));
}
