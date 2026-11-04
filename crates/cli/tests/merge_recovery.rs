use crate::common::{TRACKED, assert_failure, assert_success, json_in};
use crate::merge::conflicting;
use git2::{Repository, RepositoryState};
use serde_json::Value;
use std::path::Path;

fn start(path: &Path) {
    let (exit, reply) = json_in(path, ["merge", "start", "theirs"]);
    assert_eq!(exit, 5, "{reply}");
    assert_failure(&reply, "merge_conflict", "conflict");
    let state = status(path);
    assert_eq!(state["kind"], "conflicted");
    assert_eq!(state["pendingConflicts"][0], TRACKED);
}

fn status(path: &Path) -> Value {
    let (exit, reply) = json_in(path, ["merge", "status"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "merge.status", "mergeRecovery");
    reply["result"]["data"].clone()
}

fn conflict_population(repo: &Repository) -> usize {
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    let conflicts: Vec<_> = index.conflicts().unwrap().map(Result::unwrap).collect();
    assert!(!conflicts.is_empty());
    conflicts.len()
}

#[test]
fn merge_recovery_survives_cli_exit_and_resumes_with_the_original_session() {
    let (fixture, ours, theirs) = conflicting();
    start(&fixture.path);
    let population = conflict_population(&fixture.repo);
    let state = status(&fixture.path);
    assert_eq!(state["kind"], "conflicted");
    let paths = state["pendingConflicts"].as_array().unwrap();
    assert_eq!(paths.len(), population);
    assert_eq!(paths[0], TRACKED);
    assert_eq!(state["session"]["worktreePath"], fixture.path.to_str().unwrap());
    assert_eq!(state, status(&fixture.path));
    let session = state["session"].to_string();

    let (exit, resolved) = json_in(&fixture.path, ["conflicts", "resolve", TRACKED, "--theirs"]);
    assert_eq!(exit, 0, "{resolved}");
    let ready = status(&fixture.path);
    assert_eq!(ready["kind"], "ready");
    assert_eq!(ready["session"], state["session"]);
    let (exit, resumed) = json_in(&fixture.path, ["merge", "resume", "--session-json", &session]);
    assert_eq!(exit, 0, "{resumed}");
    assert_success(&resumed, "merge.continue", "continueMerge");
    let repo = Repository::open(&fixture.path).unwrap();
    let head = repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(head.parent_count(), 2);
    assert_eq!(head.parent_id(0).unwrap(), ours);
    assert_eq!(head.parent_id(1).unwrap(), theirs);
    assert_eq!(status(&fixture.path)["kind"], "idle");
}

#[test]
fn merge_recovery_in_a_linked_lane_is_discoverable_without_affecting_the_root() {
    let (fixture, ours, _) = conflicting();
    let ours_commit = fixture.repo.find_commit(ours).unwrap();
    let branch = fixture.repo.branch("lane", &ours_commit, false).unwrap();
    let lane = fixture.temp.path().canonicalize().unwrap().join("lane");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    fixture.repo.worktree("lane", &lane, Some(&options)).unwrap();
    start(&lane);
    let repo = Repository::open(&lane).unwrap();
    let population = conflict_population(&repo);
    let state = status(&lane);
    assert_eq!(state["pendingConflicts"].as_array().unwrap().len(), population);
    assert_eq!(state["session"]["worktreePath"], lane.to_str().unwrap());
    assert_eq!(state["session"]["headRef"], "refs/heads/lane");
    assert_eq!(status(&fixture.path)["kind"], "idle");
    let (exit, refused) =
        json_in(&fixture.path, ["merge", "abort", "--session-json", &state["session"].to_string()]);
    assert_ne!(exit, 0, "{refused}");
    assert_failure(&refused, "merge_recovery_refused", "refused");
    assert_eq!(repo.state(), RepositoryState::Merge);
    let (exit, aborted) =
        json_in(&lane, ["merge", "abort", "--session-json", &state["session"].to_string()]);
    assert_eq!(exit, 0, "{aborted}");
    assert_eq!(repo.head().unwrap().target(), Some(ours));
    assert_eq!(fixture.repo.head().unwrap().target(), Some(ours));
}

#[test]
fn merge_abort_recovery_preserves_untracked_files_and_refuses_staged_changes() {
    let (fixture, ours, _) = conflicting();
    start(&fixture.path);
    let population = conflict_population(&fixture.repo);
    let state = status(&fixture.path);
    assert_eq!(state["pendingConflicts"].as_array().unwrap().len(), population);
    let session = state["session"].to_string();
    let notes = fixture.path.join("notes.txt");
    std::fs::write(&notes, "keep my notes\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new("notes.txt")).unwrap();
    index.write().unwrap();
    let before = std::fs::read(fixture.repo.path().join("index")).unwrap();
    assert!(!before.is_empty());
    let (exit, refused) = json_in(&fixture.path, ["merge", "abort", "--session-json", &session]);
    assert_eq!(exit, 4, "{refused}");
    assert_failure(&refused, "merge_recovery_refused", "refused");
    assert_eq!(std::fs::read(fixture.repo.path().join("index")).unwrap(), before);
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "keep my notes\n");
    index.read(true).unwrap();
    index.remove_path(Path::new("notes.txt")).unwrap();
    index.write().unwrap();
    let (exit, aborted) = json_in(&fixture.path, ["merge", "abort", "--session-json", &session]);
    assert_eq!(exit, 0, "{aborted}");
    assert_eq!(fixture.repo.head().unwrap().target(), Some(ours));
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "keep my notes\n");
    assert_eq!(std::fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), "ours\n");
    assert_eq!(status(&fixture.path)["kind"], "idle");
}

#[test]
fn merge_recovery_refuses_a_token_from_an_aborted_and_restarted_merge() {
    let (fixture, ours, _) = conflicting();
    start(&fixture.path);
    let original = status(&fixture.path);
    let session = original["session"].to_string();
    let (exit, aborted) = json_in(&fixture.path, ["merge", "abort", "--session-json", &session]);
    assert_eq!(exit, 0, "{aborted}");
    start(&fixture.path);
    let current = status(&fixture.path);
    let population = conflict_population(&fixture.repo);
    assert_eq!(current["pendingConflicts"].as_array().unwrap().len(), population);
    assert_ne!(current["session"], original["session"]);
    let index = std::fs::read(fixture.repo.path().join("index")).unwrap();
    let content = std::fs::read(fixture.path.join(TRACKED)).unwrap();
    assert!(!index.is_empty());
    assert!(!content.is_empty());
    for command in ["resume", "abort"] {
        let (exit, refused) =
            json_in(&fixture.path, ["merge", command, "--session-json", &session]);
        assert_eq!(exit, 4, "{refused}");
        assert_failure(&refused, "merge_recovery_refused", "refused");
        assert_eq!(std::fs::read(fixture.repo.path().join("index")).unwrap(), index);
        assert_eq!(std::fs::read(fixture.path.join(TRACKED)).unwrap(), content);
    }
    assert_eq!(fixture.repo.head().unwrap().target(), Some(ours));
    assert_eq!(fixture.repo.state(), RepositoryState::Merge);
}

#[test]
fn merge_recovery_refuses_replaying_a_session_with_an_alternate_index() {
    let (fixture, _, _) = conflicting();
    start(&fixture.path);
    let state = status(&fixture.path);
    let session = state["session"].to_string();
    let population = conflict_population(&fixture.repo);
    assert_eq!(state["pendingConflicts"].as_array().unwrap().len(), population);
    let default_index = fixture.repo.path().join("index");
    let alternate_index = fixture.temp.path().join("alternate-index");
    let before = std::fs::read(&default_index).unwrap();
    assert!(!before.is_empty());
    std::fs::write(&alternate_index, &before).unwrap();
    for operation in ["resume", "abort"] {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--repo")
            .arg(&fixture.path)
            .env("GIT_INDEX_FILE", &alternate_index)
            .env("GITVANE_DATA_DIR", fixture.temp.path().join("app-data"))
            .args(["--json", "merge", operation, "--session-json", &session])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(4));
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_failure(&reply, "merge_recovery_refused", "refused");
    }
    assert_eq!(std::fs::read(&default_index).unwrap(), before);
    assert_eq!(std::fs::read(&alternate_index).unwrap(), before);
    assert_eq!(fixture.repo.state(), RepositoryState::Merge);
}
