use crate::common::{self, Fixture, TRACKED, commit_path, json_in};
use git2::Oid;
use serde_json::Value;
use shared_types::bisect::{BisectPhase, BisectState};
use std::fs;
use std::path::Path;

fn history() -> (Fixture, Vec<Oid>) {
    let fixture = common::repository();
    common::configure_noninteractive(&fixture.repo);
    let mut commits = vec![fixture.head];
    for index in 1..=8 {
        commits.push(commit_path(&fixture.repo, TRACKED, index.to_string(), "bisect fixture"));
    }
    (fixture, commits)
}

fn state(reply: &Value) -> BisectState {
    serde_json::from_value(reply["result"].clone()).unwrap()
}

fn start(fixture: &Fixture, commits: &[Oid]) -> BisectState {
    let (exit, reply) = json_in(
        &fixture.path,
        [
            "bisect",
            "start",
            "--good",
            &commits[0].to_string(),
            "--bad",
            &commits.last().unwrap().to_string(),
        ],
    );
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(reply["command"], "bisect.start");
    state(&reply)
}

#[test]
fn complete_search_json_refusals_and_forced_stop_preserve_changes() {
    let (fixture, commits) = history();
    assert!(commits.len() > 7);
    let bug = commits[6];
    let (exit, reply) = json_in(&fixture.path, ["bisect", "log"]);
    assert_eq!(exit, 4, "{reply}");
    assert_eq!(reply["code"], "bisect_refused");
    let (exit, preview) = json_in(
        &fixture.path,
        [
            "bisect",
            "start",
            "--good",
            &commits[0].to_string(),
            "--bad",
            &commits.last().unwrap().to_string(),
            "--preview",
            "--first-parent",
            "--",
            TRACKED,
        ],
    );
    assert_eq!(exit, 0, "{preview}");
    assert!(preview["result"]["commits"].as_u64().unwrap() > 0);
    let (exit, _) = json_in(&fixture.path, ["bisect", "log"]);
    assert_eq!(exit, 4);
    let (exit, _) = json_in(
        &fixture.path,
        ["bisect", "start", "--good", &commits[0].to_string(), "--bad", &commits[0].to_string()],
    );
    assert_eq!(exit, 4);
    let mut current = start(&fixture, &commits);
    let worktree = current.worktree_path.clone();
    assert!(Path::new(&worktree).is_dir());
    assert_eq!(preview["result"]["firstCommit"], current.current.as_deref().unwrap());
    for action in ["skip", "next"] {
        let (exit, reply) = json_in(&fixture.path, ["bisect", action]);
        assert_eq!(exit, 0, "{reply}");
        current = state(&reply);
    }
    for _ in 0..commits.len() {
        if matches!(current.phase, BisectPhase::Found { .. }) {
            break;
        }
        let oid = Oid::from_str(current.current.as_deref().unwrap()).unwrap();
        let action = if oid == bug || fixture.repo.graph_descendant_of(oid, bug).unwrap() {
            "bad"
        } else {
            "good"
        };
        let (exit, reply) = json_in(&fixture.path, ["bisect", action, "--worktree", &worktree]);
        assert_eq!(exit, 0, "{reply}");
        current = state(&reply);
    }
    assert_eq!(current.phase, BisectPhase::Found { commit: bug.to_string() });
    assert!(!current.marks.is_empty());
    assert!(!current.skipped.is_empty());
    let (exit, logged) = json_in(&fixture.path, ["bisect", "log"]);
    assert_eq!(exit, 0, "{logged}");
    assert_eq!(logged["result"].as_array().unwrap().len(), 1);
    assert_eq!(logged["result"][0]["phase"]["commit"], bug.to_string());
    let (exit, _) = json_in(&fixture.path, ["bisect", "stop"]);
    assert_eq!(exit, 4);
    fs::write(Path::new(&worktree).join(TRACKED), "saved tracked\n").unwrap();
    fs::write(Path::new(&worktree).join("untracked.txt"), "saved untracked\n").unwrap();
    let (exit, reply) = json_in(&fixture.path, ["bisect", "stop", "--yes"]);
    assert_eq!(exit, 4, "{reply}");
    let message = reply["message"].as_str().unwrap();
    assert!(message.contains(TRACKED) && message.contains("untracked.txt"), "{reply}");
    assert!(Path::new(&worktree).exists());
    let output = common::gv_in(&fixture.path, ["bisect", "stop", "--yes", "--force"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8(output.stdout).unwrap();
    let (exit, listing) = json_in(&fixture.path, ["discard", "list"]);
    assert_eq!(exit, 0, "{listing}");
    let entries = listing["result"]["data"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{listing}");
    assert!(text.contains("gv discard list"), "{text}");
    assert!(!Path::new(&worktree).exists());
    let (exit, _) = json_in(&fixture.path, ["bisect", "log"]);
    assert_eq!(exit, 4);
}

#[test]
fn two_running_bisects_require_selection_and_current_worktree_wins() {
    let (fixture, commits) = history();
    let mut paths = Vec::new();
    for name in ["first", "second"] {
        let path = fixture.temp.path().join(name).to_str().unwrap().to_owned();
        let (exit, reply) = json_in(
            &fixture.path,
            [
                "worktree",
                "add-detached",
                &path,
                &commits.last().unwrap().to_string(),
                "--name",
                name,
            ],
        );
        assert_eq!(exit, 0, "{reply}");
        let output = std::process::Command::new("git")
            .args([
                "-C",
                &path,
                "bisect",
                "start",
                &commits.last().unwrap().to_string(),
                &commits[0].to_string(),
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        paths.push(path);
    }
    assert_eq!(paths.len(), 2);
    for action in ["good", "bad", "skip", "next", "log"] {
        let (exit, reply) = json_in(&fixture.path, ["bisect", action]);
        assert_eq!(exit, 2, "{reply}");
        let text = reply.to_string();
        for path in &paths {
            assert!(text.contains(path), "{reply}");
        }
    }
    let (exit, reply) = json_in(&fixture.path, ["bisect", "stop", "--yes"]);
    assert_eq!(exit, 2, "{reply}");
    let (exit, reply) = json_in(Path::new(&paths[0]), ["bisect", "log"]);
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(reply["result"].as_array().unwrap().len(), 1);
    assert_eq!(reply["result"][0]["worktreePath"], paths[0]);
    for path in paths {
        let (exit, reply) =
            json_in(&fixture.path, ["bisect", "stop", "--worktree", &path, "--yes"]);
        assert_eq!(exit, 0, "{reply}");
        assert!(reply["result"].is_null());
        assert!(Path::new(&path).is_dir());
    }
}

#[test]
fn ambiguous_search_keeps_json_with_conflict_exit_code() {
    let (fixture, commits) = history();
    let mut current = start(&fixture, &commits);
    for _ in 0..commits.len() {
        let (exit, reply) = json_in(&fixture.path, ["bisect", "skip"]);
        current = state(&reply);
        if matches!(current.phase, BisectPhase::Ambiguous) {
            assert_eq!(exit, 5, "{reply}");
            assert_eq!(reply["class"], "conflict");
            break;
        }
        assert_eq!(exit, 0, "{reply}");
    }
    assert_eq!(current.phase, BisectPhase::Ambiguous);
    assert!(!current.candidates.is_empty());
    let (exit, reply) = json_in(&fixture.path, ["bisect", "log"]);
    assert_eq!(exit, 5, "{reply}");
    assert_eq!(reply["result"][0]["phase"]["kind"], "ambiguous");
    let (exit, reply) = json_in(&fixture.path, ["bisect", "stop", "--yes"]);
    assert_eq!(exit, 0, "{reply}");
}

fn run_command(fixture: &Fixture, words: &[&str]) -> (i32, Value) {
    let data = common::isolated_data_dir(&fixture.path);
    let sql = store::open_app_sql_store(&data).unwrap();
    workspace_runtime::agent_runs::set_repository_choice(
        &sql,
        &fixture.repo.commondir().canonicalize().unwrap(),
        shared_types::RepositoryAgentChoice::OnThisComputer,
    )
    .unwrap();
    drop(sql);
    let mut args = vec!["bisect", "run", "--yes", "--timeout-secs", "10", "--"];
    args.extend_from_slice(words);
    common::json_in_isolated(&fixture.path, args)
}

fn running_state(fixture: &Fixture) -> BisectState {
    let (exit, reply) = json_in(&fixture.path, ["bisect", "log"]);
    assert_eq!(exit, 0, "{reply}");
    let states = reply["result"].as_array().unwrap();
    assert_eq!(states.len(), 1, "{reply}");
    serde_json::from_value(states[0].clone()).unwrap()
}

#[test]
fn automatic_run_finds_first_bad_commit_with_literal_arguments() {
    let (fixture, commits) = history();
    assert!(commits.len() > 6);
    start(&fixture, &commits);
    let (exit, reply) = run_command(
        &fixture,
        &[
            "sh",
            "-c",
            "test \"$#\" -eq 2 && test \"$1\" = 'a;exit 127 $HOME *' && test -z \"$2\" || exit 127; test \"$(cat tracked.txt)\" -lt 6",
            "bisect-test",
            "a;exit 127 $HOME *",
            "",
        ],
    );
    assert_eq!(exit, 0, "{reply}");
    let found = state(&reply);
    assert_eq!(found.phase, BisectPhase::Found { commit: commits[6].to_string() });
    assert!(found.marks.len() > 2, "{reply}");
}

#[test]
fn automatic_run_stops_without_marking_on_exit_127() {
    let (fixture, commits) = history();
    let before = start(&fixture, &commits);
    assert!(!before.marks.is_empty());
    let (exit, reply) = run_command(&fixture, &["exit 127"]);
    assert_eq!(exit, 5, "{reply}");
    assert_eq!(reply["result"]["reason"]["kind"], "commandNotRunnable");
    assert_eq!(reply["result"]["reason"]["exitCode"], 127);
    let after = running_state(&fixture);
    assert_eq!(after.marks, before.marks);
    assert_eq!(after.current, before.current);
}

#[test]
fn automatic_run_stops_without_marking_when_command_changes_tracked_files() {
    let (fixture, commits) = history();
    let before = start(&fixture, &commits);
    assert!(!before.marks.is_empty());
    let (exit, reply) = run_command(&fixture, &["printf 'changed\\n' > tracked.txt"]);
    assert_eq!(exit, 4, "{reply}");
    assert_eq!(reply["code"], "bisect_refused");
    assert!(reply["message"].as_str().unwrap().contains("local changes"), "{reply}");
    let after = running_state(&fixture);
    assert_eq!(after.marks, before.marks);
    assert_eq!(after.current, before.current);
    assert_eq!(
        fs::read_to_string(Path::new(&before.worktree_path).join(TRACKED)).unwrap(),
        "changed\n"
    );
}

#[test]
fn automatic_run_refuses_plain_git_bisect_in_main_checkout_before_execution() {
    let (fixture, commits) = history();
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["bisect", "start", &commits.last().unwrap().to_string(), &commits[0].to_string()])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let log_path = fixture.repo.path().join("BISECT_LOG");
    let before = fs::read(&log_path).unwrap();
    assert!(!before.is_empty());
    let (exit, reply) = run_command(&fixture, &["printf ran > bisect-run-marker"]);
    assert_eq!(exit, 4, "{reply}");
    let message = reply["message"].as_str().unwrap();
    assert!(message.contains("gv bisect start"), "{reply}");
    assert!(message.contains("git bisect run"), "{reply}");
    assert!(!fixture.path.join("bisect-run-marker").exists());
    assert_eq!(fs::read(&log_path).unwrap(), before);
}
