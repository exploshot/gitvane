#![cfg(unix)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use git_engine::{CloneProcess, CredentialSource, MissingCredentialSource, RepositoryCredentials};
use shared_errors::{Error, RemoteCloneRefusal};
use shared_types::remote_clone::{
    CloneCompletion, CloneCredentialMode, CloneDepthMode, CloneDestination, CloneFailure,
    CloneProgressUpdate, CloneStage, CloneTransport, CloneUrl,
};

const CLONE_SHIM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/clone-shim.sh");
const MANIFEST_ENV: &str = "CARGO_MANIFEST_DIR";
const DESTINATION_NAME: &str = "dest";
const STAGING_PREFIX: &str = ".gitvane-clone-";
const SYMLINK_NAME: &str = "outside-link";
const OUTSIDE_MARKER: &str = "outside-marker";
const LOCAL_SOURCE_NAME: &str = "local-source";
const LOCAL_TRACKED_FILE: &str = "tracked.txt";
const LOCAL_TRACKED_CONTENT: &str = "fixture\n";
const ATTRIBUTES_FILE: &str = ".gitattributes";
const SHALLOW_SOURCE_COMMITS: u32 = 3;
const ORIGIN_REMOTE: &str = "origin";
const SECRET: &str = "s3cr3ttoken";
const REDACTED_AUTHORITY: &str = "***@example.test";
const UNSET_MARKER: &str = "<unset>";
const CLONE_SUBCOMMAND: &str = "clone";
const NO_CHECKOUT_FLAG: &str = "--no-checkout";
const PROGRESS_FLAG: &str = "--progress";
const ARGUMENT_TERMINATOR: &str = "--";
const CANCEL_DEADLINE: Duration = Duration::from_secs(10);
// see NGG-291
const STDERR_DRAIN_HANG_GUARD: Duration = Duration::from_secs(15);
const CHILD_EXITED_MARKER: &str = "child-exited";
const MARKER_POLL_INTERVAL: Duration = Duration::from_millis(1);
const EXPECTED_STAGE_COUNT: usize = 6;
const EXPECTED_UPDATE_COUNT: usize = 9;
const EXPECTED_ARGUMENT_COUNT: usize = 6;
const EXPECTED_ENVIRONMENT_LINES: usize = 8;

struct NoStoredCredentials;

impl RepositoryCredentials for NoStoredCredentials {
    fn for_repository(&self, _: &Path, _: Arc<AtomicBool>) -> Arc<dyn CredentialSource> {
        Arc::new(MissingCredentialSource)
    }
}

struct Fixture {
    root: tempfile::TempDir,
    source: PathBuf,
    head: git2::Oid,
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
        let (source, head) = local_source(root.path(), "");
        Self { root, source, head }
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
        clone_process(self.source.to_str().unwrap(), &self.destination_path(), CloneDepthMode::Full)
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

fn local_source(root: &Path, attributes: &str) -> (PathBuf, git2::Oid) {
    let source = root.join(LOCAL_SOURCE_NAME);
    let repository = git2::Repository::init(&source).unwrap();
    std::fs::write(source.join(LOCAL_TRACKED_FILE), LOCAL_TRACKED_CONTENT).unwrap();
    std::fs::write(source.join(ATTRIBUTES_FILE), attributes).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new(LOCAL_TRACKED_FILE)).unwrap();
    index.add_path(Path::new(ATTRIBUTES_FILE)).unwrap();
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let head =
        repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    (source, head)
}

fn clone_process(url: &str, destination: &Path, depth_mode: CloneDepthMode) -> CloneProcess {
    CloneProcess::new(
        CloneUrl::try_from(url.to_owned()).unwrap(),
        CloneDestination::try_from(destination.to_str().unwrap().to_owned()).unwrap(),
        CloneCredentialMode::HostCredentials,
        depth_mode,
        Arc::new(NoStoredCredentials),
    )
}

fn assert_cloned(completion: CloneCompletion, destination: &Path, head: git2::Oid) {
    assert_eq!(
        completion,
        CloneCompletion::Succeeded {
            head_oid: Some(head.to_string()),
            destination: CloneDestination::try_from(destination.to_str().unwrap().to_owned())
                .unwrap(),
            checkout_failure: None,
        }
    );
    assert_eq!(
        std::fs::read_to_string(destination.join(LOCAL_TRACKED_FILE)).unwrap(),
        LOCAL_TRACKED_CONTENT
    );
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
    assert_cloned(completion, &destination, fixture.head);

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

    let fixture = Fixture::new("success");
    let path = std::env::var("PATH").unwrap();
    let home = std::env::var("HOME").unwrap();
    fixture.process().run(|_update| {}).unwrap();

    let arguments = fixture.arguments();
    assert_eq!(arguments.len(), EXPECTED_ARGUMENT_COUNT);
    assert_eq!(
        &arguments[..EXPECTED_ARGUMENT_COUNT - 1],
        vec![
            CLONE_SUBCOMMAND.to_owned(),
            NO_CHECKOUT_FLAG.to_owned(),
            PROGRESS_FLAG.to_owned(),
            ARGUMENT_TERMINATOR.to_owned(),
            fixture.source.to_str().unwrap().to_owned(),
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
fn clone_process_redacts_credentials_from_the_failure_detail() {
    if !isolated_case("clone_process_redacts_credentials_from_the_failure_detail") {
        return;
    }
    let fixture = Fixture::new("refused");
    let completion = fixture.process().run(|_update| {}).unwrap();
    match completion {
        CloneCompletion::Failed { failure, detail } => {
            assert_eq!(failure, CloneFailure::GitFailed);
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
    for (mode, stage) in
        [("stall", CloneStage::Counting), ("stall-checkout", CloneStage::CheckingOut)]
    {
        let fixture = Fixture::new(mode);
        let process = fixture.process();
        let cancel = process.cancel_handle();
        let mut stages: Vec<CloneStage> = Vec::new();
        let started = Instant::now();
        let completion = process
            .run(|update| {
                stages.push(update.stage);
                if update.stage == stage {
                    cancel.cancel();
                }
            })
            .unwrap();

        assert_eq!(completion, CloneCompletion::Cancelled, "{mode}");
        assert!(started.elapsed() < CANCEL_DEADLINE, "{mode}");
        assert!(stages.contains(&stage), "{mode}");
        assert!(fixture.destination_path().symlink_metadata().is_err(), "{mode}");
        assert!(fixture.staging_directories().is_empty(), "{mode}");
    }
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

    assert_cloned(completion, &destination, fixture.head);
    assert!(started.elapsed() < CANCEL_DEADLINE);
    assert!(stages.contains(&CloneStage::Counting));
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
        let completion = fixture.process().run(|_update| {}).unwrap();
        assert_cloned(completion, &fixture.destination_path(), fixture.head);
        sender.send(()).unwrap();
    });
    receiver.recv_timeout(STDERR_DRAIN_HANG_GUARD).unwrap();
    worker.join().unwrap();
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

// see NGG-2705
#[test]
fn clone_process_keeps_the_repository_when_a_required_filter_fails_the_checkout() {
    if !isolated_case(
        "clone_process_keeps_the_repository_when_a_required_filter_fails_the_checkout",
    ) {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("HOME", root.path()) };
    std::fs::write(
        root.path().join(".gitconfig"),
        "[filter \"broken\"]\n\tclean = cat\n\tsmudge = false\n\trequired = true\n",
    )
    .unwrap();
    let attributes = format!("{LOCAL_TRACKED_FILE} filter=broken\n");
    let (source, head) = local_source(root.path(), &attributes);
    let parent = root.path().join("clones");
    std::fs::create_dir(&parent).unwrap();
    let destination = parent.join(DESTINATION_NAME);

    let completion = clone_process(source.to_str().unwrap(), &destination, CloneDepthMode::Full)
        .run(|_update| {})
        .unwrap();

    let CloneCompletion::Succeeded {
        head_oid,
        destination: reported,
        checkout_failure: Some(failure),
    } = completion
    else {
        panic!("unexpected completion {completion:?}");
    };
    assert_eq!(head_oid, Some(head.to_string()));
    assert_eq!(reported.as_str(), destination.to_str().unwrap());
    let detail = failure.detail.unwrap();
    assert!(detail.as_str().contains("smudge filter broken failed"), "{}", detail.as_str());
    assert_eq!(std::fs::read_dir(&parent).unwrap().count(), 1);
    let kept = git2::Repository::open(&destination).unwrap();
    assert_eq!(kept.head().unwrap().target(), Some(head));

    let retried = std::process::Command::new("git")
        .args(["-c", "filter.broken.smudge=cat", "checkout", "--force", "HEAD"])
        .current_dir(&destination)
        .output()
        .unwrap();
    assert!(retried.status.success(), "{}", String::from_utf8_lossy(&retried.stderr));
    assert_eq!(
        std::fs::read_to_string(destination.join(LOCAL_TRACKED_FILE)).unwrap(),
        LOCAL_TRACKED_CONTENT
    );
}

#[test]
fn clone_process_clones_an_absolute_local_path_source_with_real_git() {
    let root = tempfile::tempdir().unwrap();
    let (source, head) = local_source(root.path(), "");
    let source_text = source.to_str().unwrap();
    assert_eq!(
        CloneUrl::try_from(source_text.to_owned()).unwrap().transport(),
        CloneTransport::Local
    );
    let destination = root.path().join(DESTINATION_NAME);

    let completion =
        clone_process(source_text, &destination, CloneDepthMode::Full).run(|_update| {}).unwrap();

    assert_cloned(completion, &destination, head);
    let cloned = git2::Repository::open(&destination).unwrap();
    assert_eq!(cloned.find_remote(ORIGIN_REMOTE).unwrap().url().unwrap(), source_text);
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
    let url = format!("file://{}", source.display());
    let destination = root.path().join(DESTINATION_NAME);

    let completion =
        clone_process(&url, &destination, CloneDepthMode::Shallow).run(|_update| {}).unwrap();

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
