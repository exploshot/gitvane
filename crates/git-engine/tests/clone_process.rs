#![cfg(unix)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use git_engine::{
    CloneCancelHandle, CloneProcess, GIT_PROGRAM, STDERR_FAILURE_MARKERS, classify_clone_failure,
    parse_clone_progress_record,
};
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
const CANCEL_RACE_ATTEMPTS: u32 = 25;
const CHILD_EXITED_MARKER: &str = "child-exited";
const MARKER_POLL_INTERVAL: Duration = Duration::from_millis(1);
const HEX_OID_LENGTH: usize = 40;
const EXPECTED_STAGE_COUNT: usize = 6;
const EXPECTED_UPDATE_COUNT: usize = 9;
const EXPECTED_ARGUMENT_COUNT: usize = 5;
const EXPECTED_ENVIRONMENT_LINES: usize = 8;
const EXPECTED_MARKER_COUNT: usize = 9;
const EXPECTED_MARKER_KINDS: usize = 3;
const EXPECTED_FAILURE_MODE_COUNT: usize = 4;
const EXPECTED_REFUSAL_COUNT: usize = 5;
const EXPECTED_PROGRESS_RECORD_COUNT: usize = 8;
const EXPECTED_NON_PROGRESS_COUNT: usize = 5;

const PROGRESS_RECORDS: [(&str, CloneStage, u32, Option<u32>); EXPECTED_PROGRESS_RECORD_COUNT] = [
    ("remote: Enumerating objects: 120, done.", CloneStage::Counting, 120, None),
    ("remote: Counting objects: 100% (120/120), done.", CloneStage::Counting, 120, Some(120)),
    ("remote: Compressing objects:  50% (30/60)", CloneStage::Compressing, 30, Some(60)),
    (
        "Receiving objects:  50% (60/120), 1.00 MiB | 500.00 KiB/s",
        CloneStage::Receiving,
        60,
        Some(120),
    ),
    (
        "Receiving objects: 100% (120/120), 2.00 MiB | 1.00 MiB/s, done.",
        CloneStage::Receiving,
        120,
        Some(120),
    ),
    ("Resolving deltas: 100% (40/40), done.", CloneStage::Resolving, 40, Some(40)),
    ("Updating files: 100% (75/75), done.", CloneStage::CheckingOut, 75, Some(75)),
    ("Checking out files: 100% (75/75), done.", CloneStage::CheckingOut, 75, Some(75)),
];

const NON_PROGRESS_RECORDS: [&str; EXPECTED_NON_PROGRESS_COUNT] = [
    "Cloning into 'fixture'...",
    "remote: Total 120 (delta 40), reused 0",
    "fatal: Could not read from remote repository.",
    "Receiving objects: 200% (200/100)",
    "",
];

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
    CloneProcess::with_program(
        PathBuf::from(CLONE_SHIM),
        CloneUrl::try_from(FIXTURE_URL.to_owned()).unwrap(),
        destination,
        CloneCredentialMode::HostCredentials,
        CloneDepthMode::Full,
    )
}

fn shareable<T: Send + Sync + Clone>(value: T) -> T {
    value
}

#[test]
fn clone_process_emits_every_stage_and_reports_success() {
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
fn clone_process_resolves_head_after_a_successful_clone() {
    let fixture = Fixture::new("repository");
    let completion = fixture.process().run(|_update| {}).unwrap();
    completion.validate().unwrap();
    match completion {
        CloneCompletion::Succeeded { head_oid, .. } => {
            let oid = head_oid.unwrap();
            assert_eq!(oid.len(), HEX_OID_LENGTH);
            assert!(oid.chars().all(|character| character.is_ascii_hexdigit()));
        }
        other => panic!("unexpected completion {other:?}"),
    }
}

#[test]
fn clone_process_classifies_failed_exits_from_stderr() {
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

// see NGG-291
#[test]
fn clone_process_cancel_racing_a_fast_exit_never_hangs_or_deletes_a_finished_clone() {
    for _ in 0..CANCEL_RACE_ATTEMPTS {
        let fixture = Fixture::new("success");
        let destination = fixture.destination_path();
        let process = fixture.process();
        let cancel = process.cancel_handle();
        let racer = std::thread::spawn(move || cancel.cancel());
        let started = Instant::now();
        let completion = process.run(|_update| {}).unwrap();
        racer.join().unwrap();

        assert!(started.elapsed() < CANCEL_DEADLINE);
        match completion {
            CloneCompletion::Succeeded { destination: reported, .. } => {
                assert_eq!(reported.as_str(), destination.to_str().unwrap());
            }
            CloneCompletion::Cancelled => {
                assert!(destination.symlink_metadata().is_err());
            }
            other => panic!("unexpected completion {other:?}"),
        }
    }
}

// see NGG-291
#[test]
fn clone_process_refuses_a_destination_created_by_another_process_after_guarding() {
    let fixture = Fixture::new("success");
    let destination = fixture.destination_path();
    let foreign = destination.join("foreign.txt");
    let result = fixture.process().run_with_parent_guard(
        |_update| {},
        |_, _| {
            std::fs::create_dir(&destination).unwrap();
            std::fs::write(&foreign, b"keep").unwrap();
            Ok(())
        },
    );
    assert!(matches!(
        result,
        Err(Error::RemoteClone { reason: RemoteCloneRefusal::InvalidDestination })
    ));
    assert_eq!(std::fs::read(&foreign).unwrap(), b"keep");
    assert!(fixture.staging_directories().is_empty());
}

#[test]
fn clone_process_refuses_an_existing_destination_before_staging() {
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
fn clone_process_cleans_staging_when_destination_appears_after_spawn() {
    let fixture = Fixture::new("success");
    let destination = fixture.destination_path();
    let foreign = destination.join("foreign.txt");
    let mut staging_observed = false;
    let result = fixture.process().run(|update| {
        if update.stage == CloneStage::Starting {
            assert_eq!(fixture.staging_directories().len(), 1);
            staging_observed = true;
            std::fs::create_dir(&destination).unwrap();
            std::fs::write(&foreign, b"keep").unwrap();
        }
    });
    assert!(matches!(
        result,
        Err(Error::RemoteClone { reason: RemoteCloneRefusal::InvalidDestination })
    ));
    assert!(staging_observed);
    assert_eq!(std::fs::read(&foreign).unwrap(), b"keep");
    assert!(fixture.staging_directories().is_empty());
}

#[test]
fn clone_process_cancel_preserves_a_foreign_destination() {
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
fn clone_process_refuses_unusable_destinations() {
    let root = tempfile::tempdir().unwrap();
    let existing = root.path().join("existing");
    std::fs::create_dir(&existing).unwrap();
    let regular = root.path().join("regular");
    std::fs::write(&regular, b"fixture").unwrap();
    let link = root.path().join("link");
    std::os::unix::fs::symlink(&existing, &link).unwrap();

    let candidates = [
        root.path().join("absent").join(DESTINATION_NAME),
        link.join(DESTINATION_NAME),
        existing,
        regular,
        link,
    ];
    assert_eq!(candidates.len(), EXPECTED_REFUSAL_COUNT);
    let mut refused = 0;
    for candidate in candidates {
        match clone_process(candidate.clone()).run(|_update| {}) {
            Err(Error::RemoteClone { reason: RemoteCloneRefusal::InvalidDestination }) => {
                refused += 1;
            }
            other => panic!("unexpected outcome for {candidate:?}: {other:?}"),
        }
    }
    assert_eq!(refused, EXPECTED_REFUSAL_COUNT);
    assert!(root.path().join("existing").symlink_metadata().is_ok());
}

#[test]
fn stderr_failure_markers_classify_every_documented_diagnostic() {
    assert!(!STDERR_FAILURE_MARKERS.is_empty());
    assert_eq!(STDERR_FAILURE_MARKERS.len(), EXPECTED_MARKER_COUNT);
    let mut kinds: Vec<CloneFailure> = Vec::new();
    for (marker, failure) in STDERR_FAILURE_MARKERS {
        assert!(!marker.is_empty());
        assert_eq!(classify_clone_failure(marker), failure, "{marker}");
        assert_eq!(classify_clone_failure(&marker.to_uppercase()), failure, "{marker}");
        assert_eq!(classify_clone_failure(&format!("fatal: {marker}\n")), failure, "{marker}");
        if !kinds.contains(&failure) {
            kinds.push(failure);
        }
    }
    assert_eq!(kinds.len(), EXPECTED_MARKER_KINDS);
    assert_eq!(classify_clone_failure(""), CloneFailure::GitFailed);
    assert_eq!(
        classify_clone_failure("fatal: a diagnostic the classifier has never seen"),
        CloneFailure::GitFailed
    );
}

#[test]
fn clone_progress_records_parse_the_git_dialect() {
    let mut parsed = 0;
    for (record, stage, completed, total) in PROGRESS_RECORDS {
        let update = parse_clone_progress_record(record).unwrap();
        update.validate().unwrap();
        assert_eq!(update.stage, stage, "{record}");
        assert_eq!(update.completed_units, completed, "{record}");
        assert_eq!(update.total_units, total, "{record}");
        parsed += 1;
    }
    assert_eq!(parsed, EXPECTED_PROGRESS_RECORD_COUNT);
    let stages: BTreeSet<CloneStage> =
        PROGRESS_RECORDS.iter().map(|(_, stage, _, _)| *stage).collect();
    assert_eq!(stages.len(), EXPECTED_STAGE_COUNT - 1);
    assert!(!stages.contains(&CloneStage::Starting));

    let mut rejected = 0;
    for record in NON_PROGRESS_RECORDS {
        assert!(parse_clone_progress_record(record).is_none(), "{record}");
        rejected += 1;
    }
    assert_eq!(rejected, EXPECTED_NON_PROGRESS_COUNT);
}

#[test]
fn clone_cancel_handle_is_shareable_across_threads() {
    let handle = shareable(CloneCancelHandle::new());
    let remote = handle.clone();
    assert!(!handle.is_cancelled());
    assert!(std::thread::spawn(move || remote.cancel()).join().is_ok());
    assert!(handle.is_cancelled());
    assert!(!GIT_PROGRAM.is_empty());
    assert!(!GIT_PROGRAM.contains('/'));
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
