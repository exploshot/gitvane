use crate::common::{self, Fixture, TRACKED, json_in};
use clap::{CommandFactory, Parser, error::ErrorKind};
use gitvane_cli::{Cli, Command};
use std::fs;
use std::path::Path;

const SOURCE_BRANCH: &str = "refs/heads/cherry-pick-source";
const AFTER_PATH: &str = "after.txt";
const TARGET_PATH: &str = "target.txt";
const PICKED_CONTENT: &str = "picked\n";
const AFTER_CONTENT: &str = "after\n";
const TARGET_CONTENT: &str = "target\n";
const FIRST_MESSAGE: &str = "first pick\n";
const SECOND_MESSAGE: &str = "second pick\n";
const TARGET_MESSAGE: &str = "target change\n";
const MINIMUM_HISTORY: usize = 4;
const EXPECTED_REJECTED_ARGUMENT_CASES: usize = 14;
const SPACED_REVISION: &str = ":/first pick ";

fn commit(fixture: &Fixture, file: &str, content: &str, message: &str) -> git2::Oid {
    fs::write(fixture.path.join(file), content).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(file)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let parent = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    fixture.repo.commit(Some("HEAD"), &signature, &signature, message, &tree, &[&parent]).unwrap()
}

fn sequence(conflict: bool) -> (Fixture, [git2::Oid; 2], git2::Oid) {
    let fixture = common::repository();
    let mut config = fixture.repo.config().unwrap();
    config.set_str("user.name", common::AUTHOR).unwrap();
    config.set_str("user.email", common::EMAIL).unwrap();
    config.set_bool("commit.gpgsign", false).unwrap();
    config.set_str("core.editor", "true").unwrap();
    let target_ref = fixture.repo.head().unwrap().name().unwrap().to_owned();
    fixture.repo.reference(SOURCE_BRANCH, fixture.head, false, "fixture").unwrap();
    fixture.repo.set_head(SOURCE_BRANCH).unwrap();
    let first = commit(&fixture, TRACKED, PICKED_CONTENT, FIRST_MESSAGE);
    let second = commit(&fixture, AFTER_PATH, AFTER_CONTENT, SECOND_MESSAGE);
    fixture.repo.set_head(&target_ref).unwrap();
    fixture.repo.checkout_head(Some(git2::build::CheckoutBuilder::new().force())).unwrap();
    let file = if conflict { TRACKED } else { TARGET_PATH };
    let target = commit(&fixture, file, TARGET_CONTENT, TARGET_MESSAGE);
    (fixture, [first, second], target)
}

fn history(fixture: &Fixture) -> Vec<git2::Oid> {
    let mut walk = fixture.repo.revwalk().unwrap();
    walk.push_head().unwrap();
    walk.set_sorting(git2::Sort::TOPOLOGICAL).unwrap();
    walk.collect::<Result<Vec<_>, _>>().unwrap()
}

#[test]
fn cherry_pick_parses_ordered_revisions_and_each_remote_control() {
    let parsed = Cli::try_parse_from(["gv", "cherry-pick", "topic~1", "topic"]).unwrap();
    let Command::CherryPick { args } = parsed.command else { panic!("cherry-pick required") };
    assert_eq!(args.revisions.len(), 2);
    assert_eq!(args.revisions, ["topic~1", "topic"]);
    let parsed = Cli::try_parse_from(["gv", "cherry-pick", SPACED_REVISION]).unwrap();
    let Command::CherryPick { args } = parsed.command else { panic!("cherry-pick required") };
    assert_eq!(args.revisions.len(), 1);
    assert_eq!(args.revisions, [SPACED_REVISION]);
    let command = Cli::command();
    let cherry_pick = command.find_subcommand("cherry-pick").expect("cherry-pick command");
    let flags: Vec<_> = cherry_pick
        .get_arguments()
        .filter_map(|argument| argument.get_long())
        .filter(|name| matches!(*name, "continue" | "abort" | "skip"))
        .collect();
    assert!(flags.len() >= 3);
    for flag in flags {
        let cli = Cli::try_parse_from([
            "gv",
            "--remote",
            "/tmp/cherry-pick-daemon",
            "--grant",
            "fixture",
            "cherry-pick",
            &format!("--{flag}"),
        ])
        .unwrap();
        let Command::CherryPick { args } = cli.command else { panic!("cherry-pick required") };
        assert!(cli.global.remote.is_some());
        assert_eq!(args.continue_cherry_pick, flag == "continue");
        assert_eq!(args.abort_cherry_pick, flag == "abort");
        assert_eq!(args.skip_cherry_pick, flag == "skip");
    }
}

#[test]
fn cherry_pick_rejects_missing_revisions_and_conflicting_modes() {
    let mut rejected = 0;
    for (arguments, expected_error) in [
        (vec!["gv", "cherry-pick"], ErrorKind::MissingRequiredArgument),
        (vec!["gv", "cherry-pick", "HEAD", "--continue"], ErrorKind::ArgumentConflict),
        (vec!["gv", "cherry-pick", "HEAD", "--abort"], ErrorKind::ArgumentConflict),
        (vec!["gv", "cherry-pick", "HEAD", "--skip"], ErrorKind::ArgumentConflict),
        (vec!["gv", "cherry-pick", "--continue", "--abort"], ErrorKind::ArgumentConflict),
        (vec!["gv", "cherry-pick", "--continue", "--skip"], ErrorKind::ArgumentConflict),
        (vec!["gv", "cherry-pick", "--abort", "--skip"], ErrorKind::ArgumentConflict),
        (vec!["gv", "cherry-pick", " "], ErrorKind::ValueValidation),
        (vec!["gv", "cherry-pick", ""], ErrorKind::ValueValidation),
        (vec!["gv", "cherry-pick", "\t"], ErrorKind::ValueValidation),
        (vec!["gv", "cherry-pick", "\n"], ErrorKind::ValueValidation),
        (vec!["gv", "cherry-pick", " \t\r\n"], ErrorKind::ValueValidation),
        (vec!["gv", "cherry-pick", "HEAD", " "], ErrorKind::ValueValidation),
        (vec!["gv", "cherry-pick", " ", "HEAD"], ErrorKind::ValueValidation),
    ] {
        let result = Cli::try_parse_from(&arguments);
        assert!(result.is_err(), "{arguments:?}: {result:?}");
        rejected += usize::from(result.is_err());
        assert_eq!(result.unwrap_err().kind(), expected_error, "{arguments:?}");
    }
    assert_eq!(rejected, EXPECTED_REJECTED_ARGUMENT_CASES);
}

#[test]
fn cherry_pick_applies_multiple_revisions_in_order_with_revert_style_json() {
    let (fixture, picks, target) = sequence(false);
    let (exit, reply) =
        json_in(&fixture.path, ["cherry-pick", &picks[0].to_string(), &picks[1].to_string()]);
    assert_eq!(exit, 0, "{reply}");
    common::assert_success(&reply, "cherry-pick", "cherryPickCommits");
    let history = history(&fixture);
    assert!(history.len() >= MINIMUM_HISTORY);
    assert_eq!(reply["result"]["data"]["commit"]["commitOid"], history[0].to_string());
    assert_eq!(fixture.repo.find_commit(history[0]).unwrap().message().unwrap(), SECOND_MESSAGE);
    assert_eq!(fixture.repo.find_commit(history[1]).unwrap().message().unwrap(), FIRST_MESSAGE);
    assert_eq!(history[2], target);
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), PICKED_CONTENT);
    assert_eq!(fs::read_to_string(fixture.path.join(AFTER_PATH)).unwrap(), AFTER_CONTENT);
    assert_eq!(fs::read_to_string(fixture.path.join(TARGET_PATH)).unwrap(), TARGET_CONTENT);
}

#[test]
fn cherry_pick_resolves_with_existing_conflict_command_and_continues_remaining_commits() {
    let (fixture, picks, target) = sequence(true);
    let (exit, reply) =
        json_in(&fixture.path, ["cherry-pick", &picks[0].to_string(), &picks[1].to_string()]);
    assert_ne!(exit, 0, "{reply}");
    assert!(reply["result"]["data"]["conflict"].is_string(), "{reply}");
    assert!(git_engine::cherry_pick_in_progress(fixture.path.to_str().unwrap()).unwrap());
    let (exit, conflicts) = json_in(&fixture.path, ["conflicts", "list"]);
    assert_eq!(exit, 0, "{conflicts}");
    let conflicts = conflicts["result"]["data"].as_array().unwrap();
    assert!(!conflicts.is_empty());
    assert_eq!(conflicts[0]["path"], TRACKED);
    let (exit, reply) = json_in(&fixture.path, ["conflicts", "resolve", TRACKED, "--theirs"]);
    assert_eq!(exit, 0, "{reply}");
    let (exit, reply) = json_in(&fixture.path, ["cherry-pick", "--continue"]);
    assert_eq!(exit, 0, "{reply}");
    common::assert_success(&reply, "cherry-pick", "continueCherryPick");
    let history = history(&fixture);
    assert!(history.len() >= MINIMUM_HISTORY);
    assert_eq!(history[2], target);
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), PICKED_CONTENT);
    assert_eq!(fs::read_to_string(fixture.path.join(AFTER_PATH)).unwrap(), AFTER_CONTENT);
    assert!(!git_engine::cherry_pick_in_progress(fixture.path.to_str().unwrap()).unwrap());
}

#[test]
fn cherry_pick_abort_restores_head_before_an_already_applied_prefix() {
    let (fixture, picks, target) = sequence(true);
    let (exit, reply) =
        json_in(&fixture.path, ["cherry-pick", &picks[1].to_string(), &picks[0].to_string()]);
    assert_ne!(exit, 0, "{reply}");
    assert!(reply["result"]["data"]["conflict"].is_string(), "{reply}");
    assert_ne!(fixture.repo.head().unwrap().target(), Some(target));
    assert!(fixture.path.join(AFTER_PATH).exists());
    let conflicts = git_engine::get_merge_conflicts(fixture.path.to_str().unwrap()).unwrap();
    assert!(!conflicts.is_empty());
    let (exit, reply) = json_in(&fixture.path, ["cherry-pick", "--abort"]);
    assert_eq!(exit, 0, "{reply}");
    common::assert_success(&reply, "cherry-pick", "abortCherryPick");
    assert_eq!(reply["result"]["data"]["commitOid"], target.to_string());
    assert_eq!(fixture.repo.head().unwrap().target(), Some(target));
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), TARGET_CONTENT);
    assert!(!fixture.path.join(AFTER_PATH).exists());
    assert!(!git_engine::cherry_pick_in_progress(fixture.path.to_str().unwrap()).unwrap());
}

#[test]
fn cherry_pick_skip_applies_the_next_commit_and_preserves_ours() {
    let (fixture, picks, target) = sequence(true);
    let (exit, reply) =
        json_in(&fixture.path, ["cherry-pick", &picks[0].to_string(), &picks[1].to_string()]);
    assert_ne!(exit, 0, "{reply}");
    assert!(reply["result"]["data"]["conflict"].is_string(), "{reply}");
    assert!(git_engine::cherry_pick_in_progress(fixture.path.to_str().unwrap()).unwrap());
    let (exit, reply) = json_in(&fixture.path, ["cherry-pick", "--skip"]);
    assert_eq!(exit, 0, "{reply}");
    common::assert_success(&reply, "cherry-pick", "skipCherryPick");
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(head.parent_id(0).unwrap(), target);
    assert_eq!(head.message().unwrap(), SECOND_MESSAGE);
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), TARGET_CONTENT);
    assert_eq!(fs::read_to_string(fixture.path.join(AFTER_PATH)).unwrap(), AFTER_CONTENT);
    assert!(!git_engine::cherry_pick_in_progress(fixture.path.to_str().unwrap()).unwrap());
}

#[cfg(unix)]
#[tokio::test]
async fn remote_cherry_pick_executes_through_daemon_grant_with_the_same_json_envelope() {
    use agents::{LeaseService, SystemLeaseClock};
    use daemon_binding::DaemonReadBinding;
    use providers_remote::{AuthSecret, RemoteServer, TransportLimits};
    use shared_types::remote_protocol::{ProtocolText, RemoteIncarnationId};
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;
    use tokio::net::UnixListener;
    use workspace_runtime::jobs::GitScheduler;
    use workspace_runtime::reads::ReadServices;
    use workspace_runtime::repository_scope::{
        GrantSource, RepositoryScope, repository_identity_from_directory,
    };

    const TOKEN: [u8; 32] = [42; 32];
    const LABEL: &str = "cherry-pick fixture";
    const INCARNATION: &str = "cherry-pick-test-incarnation";
    const PRIVATE_MODE: u32 = 0o700;
    const LEASE_CAPACITY: usize = 1;

    let (fixture, picks, target) = sequence(false);
    let runtime = fixture.temp.path().join("cherry-pick-runtime");
    fs::create_dir(&runtime).unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(PRIVATE_MODE)).unwrap();
    fs::write(runtime.join("token"), TOKEN).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&fixture.path).unwrap(),
            &fixture.path,
            GrantSource::HostConfiguration,
        )
        .unwrap();
    let admission = Arc::new(scope.admit(&fixture.path).unwrap());
    let binding = DaemonReadBinding::with_repositories(
        scope,
        GitScheduler::new(Default::default()).unwrap(),
        ReadServices::default(),
        Arc::new(LeaseService::new(LEASE_CAPACITY, Arc::new(SystemLeaseClock)).unwrap()),
        std::env::temp_dir(),
        vec![(ProtocolText::try_from(LABEL.to_owned()).unwrap(), admission)],
    )
    .unwrap();
    let server = Arc::new(
        RemoteServer::new(
            binding,
            AuthSecret::from_bytes(TOKEN),
            RemoteIncarnationId::try_from(INCARNATION.to_owned()).unwrap(),
            ProtocolText::try_from("fixture-version".to_owned()).unwrap(),
            TransportLimits::default(),
        )
        .unwrap(),
    );
    let listener = UnixListener::bind(runtime.join("gitvane.sock")).unwrap();
    let serving = tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let server = Arc::clone(&server);
            tokio::spawn(async move { server.serve_private_stream(stream).await });
        }
    });
    let output = tokio::task::spawn_blocking(move || {
        std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(runtime)
            .args(["--grant", LABEL, "--json", "cherry-pick"])
            .args(picks.map(|oid| oid.to_string()))
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    serving.abort();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    common::assert_success(&reply, "cherry-pick", "cherryPickCommits");
    let history = history(&fixture);
    assert!(history.len() >= MINIMUM_HISTORY);
    assert_eq!(history[2], target);
    assert_eq!(reply["result"]["data"]["commit"]["commitOid"], history[0].to_string());
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), PICKED_CONTENT);
    assert_eq!(fs::read_to_string(fixture.path.join(AFTER_PATH)).unwrap(), AFTER_CONTENT);
}
