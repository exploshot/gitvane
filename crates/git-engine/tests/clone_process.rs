#![cfg(unix)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use git_engine::CloneProcess;
use shared_errors::{Error, RemoteCloneRefusal};
use shared_types::remote_clone::{
    CloneCompletion, CloneCredentialMode, CloneDepthMode, CloneDestination, CloneFailure,
    CloneProgressUpdate, CloneStage, CloneTransport, CloneUrl,
};

const CLONE_SHIM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/clone-shim.sh");
const HELPER: &str = "clone_process::clone_process_repository_helper";
const DESTINATION_ENV: &str = "GITVANE_CLONE_DESTINATION";
const MANIFEST_ENV: &str = "CARGO_MANIFEST_DIR";
const DESTINATION_NAME: &str = "dest";
const STAGING_PREFIX: &str = ".gitvane-clone-";
const SYMLINK_NAME: &str = "outside-link";
const OUTSIDE_MARKER: &str = "outside-marker";
const FIXTURE_URL: &str = "https://fixture.example.test/srv/repo.git";
const LOCAL_SOURCE_NAME: &str = "local-source";
const LOCAL_TRACKED_FILE: &str = "tracked.txt";
const LOCAL_TRACKED_CONTENT: &str = "fixture\n";
const SHALLOW_SOURCE_COMMITS: u32 = 3;
const ORIGIN_REMOTE: &str = "origin";
const SECRET: &str = "s3cr3ttoken";
const REDACTED_AUTHORITY: &str = "***@example.test";
const UNSET_MARKER: &str = "<unset>";
const CLONE_SUBCOMMAND: &str = "clone";
const PROGRESS_FLAG: &str = "--progress";
const ARGUMENT_TERMINATOR: &str = "--";
const CANCEL_DEADLINE: Duration = Duration::from_secs(10);
// see NGG-291
const STDERR_DRAIN_HANG_GUARD: Duration = Duration::from_secs(15);
const CHILD_EXITED_MARKER: &str = "child-exited";
const MARKER_POLL_INTERVAL: Duration = Duration::from_millis(1);
const EXPECTED_STAGE_COUNT: usize = 6;
const EXPECTED_UPDATE_COUNT: usize = 9;
const EXPECTED_ARGUMENT_COUNT: usize = 5;
const EXPECTED_ENVIRONMENT_LINES: usize = 8;
const EXPECTED_FAILURE_MODE_COUNT: usize = 4;

const FAILURE_MODES: [(&str, CloneFailure); EXPECTED_FAILURE_MODE_COUNT] = [
    ("authentication", CloneFailure::AuthenticationRejected),
    ("unreachable", CloneFailure::HostUnreachable),
    ("conflict", CloneFailure::DestinationConflict),
    ("opaque", CloneFailure::GitFailed),
];

struct Fixture {
    root: tempfile::TempDir,
}

impl Fixture {
    fn new(mode: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::os::unix::fs::symlink(CLONE_SHIM, bin.join("git")).unwrap();
        let mut paths = vec![bin];
        paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
        unsafe { std::env::set_var("PATH", std::env::join_paths(paths).unwrap()) };
        std::fs::write(root.path().join("mode"), mode).unwrap();
        std::fs::write(
            root.path().join("shim-executable"),
            std::env::current_exe().unwrap().to_str().unwrap(),
        )
        .unwrap();
        std::fs::write(root.path().join("shim-helper"), HELPER).unwrap();
        Self { root }
    }

    fn destination_path(&self) -> PathBuf {
        self.root.path().join(DESTINATION_NAME)
    }

    fn root_path(&self) -> PathBuf {
        self.root.path().to_path_buf()
    }

    fn staging_directories(&self) -> Vec<PathBuf> {
        std::fs::read_dir(self.root.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.file_name().unwrap().to_str().unwrap().starts_with(STAGING_PREFIX))
            .collect()
    }

    fn process(&self) -> CloneProcess {
        clone_process(self.destination_path())
    }

    fn arguments(&self) -> Vec<String> {
        let bytes = std::fs::read(self.root.path().join("argv")).unwrap();
        bytes
            .split(|byte| *byte == 0)
            .filter(|part| !part.is_empty())
            .map(|part| String::from_utf8(part.to_vec()).unwrap())
            .collect()
    }

    fn environment(&self) -> BTreeMap<String, String> {
        let text = std::fs::read_to_string(self.root.path().join("environment")).unwrap();
        text.lines()
            .filter_map(|line| line.split_once('='))
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect()
    }
}

fn wait_for_marker(path: &std::path::Path, deadline: Instant) {
    while !path.exists() {
        assert!(Instant::now() < deadline, "child-exit marker never appeared: {path:?}");
        std::thread::sleep(MARKER_POLL_INTERVAL);
    }
}

fn clone_process(destination: PathBuf) -> CloneProcess {
    let destination = CloneDestination::try_from(destination.to_str().unwrap().to_owned()).unwrap();
    CloneProcess::new(
        CloneUrl::try_from(FIXTURE_URL.to_owned()).unwrap(),
        destination,
        CloneCredentialMode::HostCredentials,
        CloneDepthMode::Full,
    )
}

#[test]
fn clone_process_emits_every_stage_and_reports_success() {
    if !isolated_case("clone_process_emits_every_stage_and_reports_success") {
        return;
    }
    let fixture = Fixture::new("success");
    let destination = fixture.destination_path();
    let mut updates: Vec<CloneProgressUpdate> = Vec::new();
    let completion = fixture.process().run(|update| updates.push(update)).unwrap();

    completion.validate().unwrap();
    match completion {
        CloneCompletion::Succeeded { head_oid, destination: reported } => {
            assert!(head_oid.is_none());
            assert_eq!(reported.as_str(), destination.to_str().unwrap());
        }
        other => panic!("unexpected completion {other:?}"),
    }

    for update in &updates {
        update.validate().unwrap();
    }
    assert_eq!(updates.len(), EXPECTED_UPDATE_COUNT);
    let observed: BTreeSet<CloneStage> = updates.iter().map(|update| update.stage).collect();
    assert_eq!(observed.len(), EXPECTED_STAGE_COUNT);
    assert_eq!(
        observed,
        BTreeSet::from([
            CloneStage::Starting,
            CloneStage::Counting,
            CloneStage::Compressing,
            CloneStage::Receiving,
            CloneStage::Resolving,
            CloneStage::CheckingOut,
        ])
    );
    let ranks: Vec<u8> = updates.iter().map(|update| update.stage.rank()).collect();
    let mut ascending = ranks.clone();
    ascending.sort_unstable();
    assert_eq!(ranks, ascending);
}

#[test]
fn clone_process_spawns_an_argument_vector_with_a_scrubbed_environment() {
    if !isolated_case("clone_process_spawns_an_argument_vector_with_a_scrubbed_environment") {
        return;
    }
    let inherited_manifest = std::env::var(MANIFEST_ENV).unwrap();
    assert!(!inherited_manifest.is_empty());
    let path = std::env::var("PATH").unwrap();
    let home = std::env::var("HOME").unwrap();

    let fixture = Fixture::new("success");
    fixture.process().run(|_update| {}).unwrap();

    let arguments = fixture.arguments();
    assert_eq!(arguments.len(), EXPECTED_ARGUMENT_COUNT);
    assert_eq!(
        &arguments[..EXPECTED_ARGUMENT_COUNT - 1],
        vec![
            CLONE_SUBCOMMAND.to_owned(),
            PROGRESS_FLAG.to_owned(),
            ARGUMENT_TERMINATOR.to_owned(),
            FIXTURE_URL.to_owned(),
        ]
    );
    assert!(arguments.last().unwrap().starts_with(STAGING_PREFIX));
    assert!(fixture.staging_directories().is_empty());

    let environment = fixture.environment();
    assert_eq!(environment.len(), EXPECTED_ENVIRONMENT_LINES);
    assert_eq!(environment.get("PATH"), Some(&path));
    assert_eq!(environment.get("HOME"), Some(&home));
    assert_eq!(environment.get("GIT_TERMINAL_PROMPT").map(String::as_str), Some("0"));
    assert_eq!(environment.get("GIT_ASKPASS").map(String::as_str), Some(""));
    assert_eq!(environment.get("SSH_ASKPASS").map(String::as_str), Some(""));
    assert_eq!(environment.get("LC_ALL").map(String::as_str), Some("C"));
    assert_eq!(environment.get(MANIFEST_ENV).map(String::as_str), Some(UNSET_MARKER));
    let forwarded = environment.get("SSH_AUTH_SOCK").map(String::as_str);
    match std::env::var("SSH_AUTH_SOCK") {
        Ok(socket) => assert_eq!(forwarded, Some(socket.as_str())),
        Err(_) => assert_eq!(forwarded, Some(UNSET_MARKER)),
    }
}

#[test]
fn clone_process_classifies_failed_exits_from_stderr() {
    if !isolated_case("clone_process_classifies_failed_exits_from_stderr") {
        return;
    }
    assert_eq!(FAILURE_MODES.len(), EXPECTED_FAILURE_MODE_COUNT);
    let mut classified = 0;
    for (mode, expected) in FAILURE_MODES {
        let fixture = Fixture::new(mode);
        let completion = fixture.process().run(|_update| {}).unwrap();
        completion.validate().unwrap();
        match completion {
            CloneCompletion::Failed { failure, detail } => {
                assert_eq!(failure, expected, "{mode}");
                assert!(detail.is_some(), "{mode}");
                classified += 1;
            }
            other => panic!("unexpected completion for {mode}: {other:?}"),
        }
        assert!(fixture.destination_path().symlink_metadata().is_err(), "{mode}");
    }
    assert_eq!(classified, EXPECTED_FAILURE_MODE_COUNT);
}

#[test]
fn clone_process_redacts_credentials_from_the_failure_detail() {
    if !isolated_case("clone_process_redacts_credentials_from_the_failure_detail") {
        return;
    }
    let fixture = Fixture::new("authentication");
    let completion = fixture.process().run(|_update| {}).unwrap();
    match completion {
        CloneCompletion::Failed { failure, detail } => {
            assert_eq!(failure, CloneFailure::AuthenticationRejected);
            let text = detail.unwrap();
            assert!(!text.as_str().contains(SECRET), "{}", text.as_str());
            assert!(text.as_str().contains(REDACTED_AUTHORITY), "{}", text.as_str());
        }
        other => panic!("unexpected completion {other:?}"),
    }
}

#[test]
fn clone_process_cancel_terminates_the_child_and_removes_the_partial_destination() {
    if !isolated_case(
        "clone_process_cancel_terminates_the_child_and_removes_the_partial_destination",
    ) {
        return;
    }
    let fixture = Fixture::new("stall");
    let destination = fixture.destination_path();
    let process = fixture.process();
    let cancel = process.cancel_handle();
    let mut stages: Vec<CloneStage> = Vec::new();
    let started = Instant::now();
    let completion = process
        .run(|update| {
            stages.push(update.stage);
            if update.stage == CloneStage::Counting {
                cancel.cancel();
            }
        })
        .unwrap();

    assert_eq!(completion, CloneCompletion::Cancelled);
    assert!(started.elapsed() < CANCEL_DEADLINE);
    assert!(stages.contains(&CloneStage::Counting));
    assert!(destination.symlink_metadata().is_err());
    assert!(fixture.staging_directories().is_empty());
}

// see NGG-285 (F6)
#[test]
fn clone_process_cancel_observed_after_a_successful_exit_keeps_the_clone() {
    if !isolated_case("clone_process_cancel_observed_after_a_successful_exit_keeps_the_clone") {
        return;
    }
    let fixture = Fixture::new("linger");
    let destination = fixture.destination_path();
    let marker = fixture.root_path().join(CHILD_EXITED_MARKER);
    let process = fixture.process();
    let cancel = process.cancel_handle();
    let started = Instant::now();
    let deadline = started + CANCEL_DEADLINE;
    // see NGG-285 (F6): the shim writes the marker only after its own pid
    // is reaped, so it appears strictly after drive() records a success;
    // a watcher thread cancels so on_progress never blocks that reap.
    let watcher = std::thread::spawn(move || {
        wait_for_marker(&marker, deadline);
        cancel.cancel();
    });
    let mut stages: Vec<CloneStage> = Vec::new();
    let completion = process.run(|update| stages.push(update.stage)).unwrap();
    watcher.join().unwrap();

    match completion {
        CloneCompletion::Succeeded { head_oid, destination: reported } => {
            assert!(head_oid.is_none());
            assert_eq!(reported.as_str(), destination.to_str().unwrap());
        }
        other => panic!("unexpected completion {other:?}"),
    }
    assert!(started.elapsed() < CANCEL_DEADLINE);
    assert!(stages.contains(&CloneStage::Counting));
    assert!(destination.symlink_metadata().is_ok());
}

// see NGG-291
#[test]
fn clone_process_returns_once_the_child_exits_even_if_a_grandchild_holds_stderr_open() {
    if !isolated_case(
        "clone_process_returns_once_the_child_exits_even_if_a_grandchild_holds_stderr_open",
    ) {
        return;
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let fixture = Fixture::new("orphaned");
        let destination = fixture.destination_path();
        let completion = fixture.process().run(|_update| {});
        sender.send((completion, destination)).unwrap();
    });
    let (completion, destination) = receiver.recv_timeout(STDERR_DRAIN_HANG_GUARD).unwrap();
    worker.join().unwrap();
    let completion = completion.unwrap();
    match completion {
        CloneCompletion::Succeeded { destination: reported, .. } => {
            assert_eq!(reported.as_str(), destination.to_str().unwrap());
        }
        other => panic!("unexpected completion {other:?}"),
    }
}

#[test]
fn clone_process_refuses_an_existing_destination_before_staging() {
    if !isolated_case("clone_process_refuses_an_existing_destination_before_staging") {
        return;
    }
    let fixture = Fixture::new("success");
    let destination = fixture.destination_path();
    std::fs::create_dir(&destination).unwrap();
    let foreign = destination.join("foreign.txt");
    std::fs::write(&foreign, b"keep").unwrap();
    let mut updates = Vec::new();
    let result = fixture.process().run(|update| updates.push(update));
    assert!(matches!(
        result,
        Err(Error::RemoteClone { reason: RemoteCloneRefusal::InvalidDestination })
    ));
    assert_eq!(std::fs::read(&foreign).unwrap(), b"keep");
    // see NGG-1926
    assert!(updates.is_empty());
    assert!(!fixture.root_path().join("argv").exists());
    assert!(fixture.staging_directories().is_empty());
}

#[test]
fn clone_process_cancel_preserves_a_foreign_destination() {
    if !isolated_case("clone_process_cancel_preserves_a_foreign_destination") {
        return;
    }
    let fixture = Fixture::new("stall");
    let destination = fixture.destination_path();
    let foreign = destination.join("foreign.txt");
    let process = fixture.process();
    let cancel = process.cancel_handle();
    let result = process.run(|update| {
        if update.stage == CloneStage::Counting && !cancel.is_cancelled() {
            std::fs::create_dir(&destination).unwrap();
            std::fs::write(&foreign, b"keep").unwrap();
            cancel.cancel();
        }
    });
    assert_eq!(result.unwrap(), CloneCompletion::Cancelled);
    assert_eq!(std::fs::read(&foreign).unwrap(), b"keep");
    assert!(fixture.staging_directories().is_empty());
}

#[test]
fn clone_process_cleanup_does_not_follow_a_staging_symlink() {
    if !isolated_case("clone_process_cleanup_does_not_follow_a_staging_symlink") {
        return;
    }
    let fixture = Fixture::new("stall");
    let outside = tempfile::tempdir().unwrap();
    let marker = outside.path().join(OUTSIDE_MARKER);
    std::fs::write(&marker, b"keep").unwrap();
    let process = fixture.process();
    let cancel = process.cancel_handle();
    let completion = process
        .run(|update| {
            if update.stage == CloneStage::Counting && !cancel.is_cancelled() {
                let staging = fixture.staging_directories();
                assert_eq!(staging.len(), 1);
                std::os::unix::fs::symlink(outside.path(), staging[0].join(SYMLINK_NAME)).unwrap();
                cancel.cancel();
            }
        })
        .unwrap();
    assert_eq!(completion, CloneCompletion::Cancelled);
    assert_eq!(std::fs::read(marker).unwrap(), b"keep");
    assert!(fixture.staging_directories().is_empty());
    assert!(!fixture.destination_path().exists());
}

#[test]
#[ignore = "child process fixture launched only by the clone shim"]
fn clone_process_repository_helper() {
    let destination = std::env::var(DESTINATION_ENV).unwrap();
    let repository = git2::Repository::init(&destination).unwrap();
    let mut index = repository.index().unwrap();
    let tree_id = index.write_tree().unwrap();
    let tree = repository.find_tree(tree_id).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
}

#[test]
fn clone_process_clones_an_absolute_local_path_source_with_real_git() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join(LOCAL_SOURCE_NAME);
    let repository = git2::Repository::init(&source).unwrap();
    std::fs::write(source.join(LOCAL_TRACKED_FILE), LOCAL_TRACKED_CONTENT).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new(LOCAL_TRACKED_FILE)).unwrap();
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let head =
        repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    let source_text = source.to_str().unwrap().to_owned();
    let url = CloneUrl::try_from(source_text.clone()).unwrap();
    assert_eq!(url.transport(), CloneTransport::Local);
    let destination = root.path().join(DESTINATION_NAME);
    let process = CloneProcess::new(
        url,
        CloneDestination::try_from(destination.to_str().unwrap().to_owned()).unwrap(),
        CloneCredentialMode::HostCredentials,
        CloneDepthMode::Full,
    );

    let completion = process.run(|_update| {}).unwrap();

    match completion {
        CloneCompletion::Succeeded { head_oid, destination: reported } => {
            assert_eq!(head_oid, Some(head.to_string()));
            assert_eq!(reported.as_str(), destination.to_str().unwrap());
        }
        other => panic!("unexpected completion {other:?}"),
    }
    let cloned = git2::Repository::open(&destination).unwrap();
    assert_eq!(cloned.find_remote(ORIGIN_REMOTE).unwrap().url().unwrap(), source_text.as_str());
    assert_eq!(
        std::fs::read_to_string(destination.join(LOCAL_TRACKED_FILE)).unwrap(),
        LOCAL_TRACKED_CONTENT
    );
}

#[test]
fn clone_process_shallow_depth_fetches_one_commit_from_a_file_url_with_real_git() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join(LOCAL_SOURCE_NAME);
    let repository = git2::Repository::init(&source).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let mut parents = Vec::new();
    for round in 0..SHALLOW_SOURCE_COMMITS {
        std::fs::write(source.join(LOCAL_TRACKED_FILE), format!("{round}\n")).unwrap();
        let mut index = repository.index().unwrap();
        index.add_path(Path::new(LOCAL_TRACKED_FILE)).unwrap();
        index.write().unwrap();
        let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
        let parent_refs: Vec<&git2::Commit> = parents.iter().collect();
        let commit = repository
            .commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &parent_refs)
            .unwrap();
        parents = vec![repository.find_commit(commit).unwrap()];
    }
    let url = CloneUrl::try_from(format!("file://{}", source.display())).unwrap();
    let destination = root.path().join(DESTINATION_NAME);
    let process = CloneProcess::new(
        url,
        CloneDestination::try_from(destination.to_str().unwrap().to_owned()).unwrap(),
        CloneCredentialMode::HostCredentials,
        CloneDepthMode::Shallow,
    );

    let completion = process.run(|_update| {}).unwrap();

    assert!(matches!(completion, CloneCompletion::Succeeded { .. }));
    let cloned = git2::Repository::open(&destination).unwrap();
    assert!(cloned.is_shallow());
    let mut walk = cloned.revwalk().unwrap();
    walk.push_head().unwrap();
    assert_eq!(walk.count(), 1);
}

const ISOLATED_CASE_ENV: &str = "GITVANE_CLONE_PROCESS_TEST";

fn isolated_case(name: &str) -> bool {
    if std::env::var(ISOLATED_CASE_ENV).as_deref() == Ok(name) {
        return true;
    }
    let full_name = format!("clone_process::{name}");
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &full_name, "--test-threads=1"])
        .env(ISOLATED_CASE_ENV, name)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains(&format!("test {full_name} ... ok")));
    false
}
