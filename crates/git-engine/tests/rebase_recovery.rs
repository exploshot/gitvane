use std::{
    cell::RefCell,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Barrier},
    thread,
};

use git2::{Oid, Repository};
use shared_types::{RebaseAction, RebasePause, RebasePlan, RebaseRecoveryPhase};
use test_support::{configure_identity, signature};

const COMMITTER_NAME: &str = "Recovery test";
const COMMITTER_EMAIL: &str = "recovery@example.test";
const FILE: &str = "file.txt";
const SESSION: &str = ".git/ngg-rebase-session.json";
const JOURNAL: &str = "ngg-rebase-recoveries";
const SEQUENCER_ROOT: &str = "ngg-rebase-sequencers";
const SEQUENCER_MARKER: &str = ".git/.ngg-rebase-sequencer";
const OPERATION_LOCK: &str = ".git/ngg-rebase-operation.lock";
const RECOVERY_LIMIT: usize = 64;
const RECOVERY_SCAN_LIMIT: usize = 2 * RECOVERY_LIMIT;
const COMPLETED_EXTENSION: &str = "completed";
const REGISTRATION_EXTENSION: &str = "json";
const INVALID_REGISTRATION_DETAIL: &str = "invalid or unregistered rebase recovery journal entry";
const RECOVERY_REF_PREFIX: &str = "refs/ngg/rebase/";
const RECOVERY_REF_SUFFIXES: [&str; 2] = ["original", "result"];
#[cfg(unix)]
const REBASE_SOURCE: &str = include_str!("../src/rebase.rs");
#[cfg(unix)]
const SEQUENCER_CREATION_TOKEN: &str = ".git/.ngg-creation-token";

#[cfg(unix)]
#[test]
fn sequencer_is_populated_and_synced_before_directory_publication() {
    let (_, creation) = REBASE_SOURCE.split_once("fn create_sequencer_directory(").unwrap();
    let (creation, _) = creation.split_once("fn publish_sequencer_directory(").unwrap();
    let populate = creation.find("populate_sequencer(source, &staged_path").unwrap();
    let verify = creation.find("read_sequencer_token(&directory)").unwrap();
    let sync = creation.find(".sync_all()").unwrap();
    let publish = creation.find("publish_sequencer_directory(&parent").unwrap();
    assert!(populate < verify && verify < sync && sync < publish);
    let fixture = Fixture::new();
    let pause = fixture.pause();
    let root = Path::new(&pause.sequencer_path);
    assert!(root.join(SEQUENCER_MARKER).is_file());
    assert!(root.join(SESSION).is_file());
    assert!(root.join(SEQUENCER_CREATION_TOKEN).is_file());
}

struct Fixture {
    directory: tempfile::TempDir,
    repository: Repository,
    plan: RebasePlan,
    retained: RefCell<Vec<PathBuf>>,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let repository = Repository::init(directory.path()).unwrap();
        configure_identity(&repository, COMMITTER_NAME, COMMITTER_EMAIL);
        let base = commit(&repository, b"base\n");
        commit(&repository, b"one\n");
        let head = commit(&repository, b"two\n");
        let plan = git_engine::build_rebase_plan(
            directory.path().to_str().unwrap(),
            &base.to_string(),
            &head.to_string(),
        )
        .unwrap();
        assert!(plan.steps.len() >= 2, "replay step population");
        Self { directory, repository, plan, retained: RefCell::new(Vec::new()) }
    }

    fn path(&self) -> &str {
        self.directory.path().to_str().unwrap()
    }

    fn pause(&self) -> RebasePause {
        let mut plan = self.plan.clone();
        plan.steps[0].action = RebaseAction::Edit;
        let pause = git_engine::execute_rebase_plan(
            self.path(),
            plan,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .unwrap()
        .pause
        .unwrap();
        self.retained.borrow_mut().push(PathBuf::from(&pause.sequencer_path));
        pause
    }

    fn snapshot(&self) -> (Oid, Vec<u8>, Vec<u8>) {
        (
            self.repository.head().unwrap().target().unwrap(),
            fs::read(self.repository.path().join("index")).unwrap(),
            fs::read(self.directory.path().join(FILE)).unwrap(),
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for path in self.retained.get_mut() {
            if path.exists() {
                fs::remove_dir_all(path).unwrap();
            }
        }
    }
}

fn commit(repository: &Repository, contents: &[u8]) -> Oid {
    fs::write(repository.workdir().unwrap().join(FILE), contents).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new(FILE)).unwrap();
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = repository.head().ok().map(|head| head.peel_to_commit().unwrap());
    let signature = signature("Recovery test", "recovery@example.test");
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "fixture",
            &tree,
            &parent.iter().collect::<Vec<_>>(),
        )
        .unwrap()
}

fn edit_session(pause: &RebasePause, change: impl FnOnce(&mut serde_json::Value)) {
    let path = Path::new(&pause.sequencer_path).join(SESSION);
    let mut value: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    change(&mut value);
    fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
}

fn recovery_entries(repo_path: &str) -> Vec<shared_types::RebaseRecoveryEntry> {
    git_engine::list_rebase_recoveries(repo_path).unwrap().entries
}

#[test]
fn bound_rebase_recovery_keeps_registered_sequencer_available() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    let metadata = git_engine::repository_metadata(fixture.path()).unwrap();
    let listing = git_engine::with_repository_binding(fixture.directory.path(), &metadata, || {
        git_engine::list_rebase_recoveries(fixture.path())
    })
    .unwrap();
    assert_eq!(listing.entries.len(), 1);
    let shared_types::RebaseRecoveryEntry::Available(recovery) = &listing.entries[0] else {
        panic!("registered sequencer must remain available under source binding")
    };
    assert_eq!(recovery.execution.pause.as_ref(), Some(&pause));
}

fn available_recoveries(
    repo_path: &str,
) -> Result<Vec<shared_types::RebaseRecovery>, shared_errors::Error> {
    let listing = git_engine::list_rebase_recoveries(repo_path)?;
    Ok(listing
        .entries
        .into_iter()
        .filter_map(|entry| match entry {
            shared_types::RebaseRecoveryEntry::Available(recovery) => Some(recovery),
            shared_types::RebaseRecoveryEntry::Unavailable(_) => None,
        })
        .collect())
}

fn unavailable_recoveries(repo_path: &str) -> Vec<shared_types::RebaseRecoveryUnavailable> {
    recovery_entries(repo_path)
        .into_iter()
        .filter_map(|entry| match entry {
            shared_types::RebaseRecoveryEntry::Unavailable(entry) => Some(entry),
            shared_types::RebaseRecoveryEntry::Available(_) => None,
        })
        .collect()
}

#[test]
fn new_rebase_is_refused_while_a_recovery_is_active() {
    let fixture = Fixture::new();
    let original_plan = fixture.plan.clone();
    let pause = fixture.pause();
    let before = fixture.snapshot();
    let first_recoveries = recovery_entries(fixture.path());
    assert_eq!(first_recoveries.len(), 1);
    assert!(matches!(
        git_engine::build_rebase_plan(
            fixture.path(),
            &original_plan.upstream_oid,
            &original_plan.head_oid
        ),
        Err(shared_errors::Error::RebaseInProgress)
    ));
    assert!(matches!(
        git_engine::execute_rebase_plan(
            fixture.path(),
            original_plan.clone(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        ),
        Err(shared_errors::Error::RebaseInProgress)
    ));
    assert_eq!(fixture.snapshot(), before);
    assert_eq!(recovery_entries(fixture.path()).len(), first_recoveries.len());
    assert_eq!(
        git_engine::abort_rebase(fixture.path(), pause).unwrap().phase,
        RebaseRecoveryPhase::Aborted
    );
    assert!(
        git_engine::build_rebase_plan(
            fixture.path(),
            &original_plan.upstream_oid,
            &original_plan.head_oid
        )
        .is_ok()
    );
    let second = fixture.pause();
    let recoveries = recovery_entries(fixture.path());
    assert_eq!(recoveries.len(), 2);
    assert_eq!(available_recoveries(fixture.path()).unwrap().len(), 2);
    assert_eq!(
        git_engine::abort_rebase(fixture.path(), second).unwrap().phase,
        RebaseRecoveryPhase::Aborted
    );
}

#[test]
fn concurrent_rebase_starts_register_one_session() {
    let fixture = Fixture::new();
    let mut plan = fixture.plan.clone();
    plan.steps[0].action = RebaseAction::Edit;
    let barrier = Arc::new(Barrier::new(3));
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let barrier = Arc::clone(&barrier);
            let path = fixture.path().to_owned();
            let plan = plan.clone();
            thread::spawn(move || {
                barrier.wait();
                git_engine::execute_rebase_plan(
                    &path,
                    plan,
                    git_engine::GitEnvironmentPolicy::ScrubInherited,
                    git_engine::StructuralPolicy::Enabled,
                )
            })
        })
        .collect();
    let attempt_count = handles.len();
    assert!(attempt_count > 0, "start attempt population");
    barrier.wait();
    let results: Vec<_> = handles.into_iter().map(|handle| handle.join().unwrap()).collect();
    assert_eq!(results.len(), attempt_count);
    let mut paused = 0;
    let mut refused = 0;
    for result in results {
        match result {
            Ok(execution) => {
                let pause = execution.pause.unwrap();
                fixture.retained.borrow_mut().push(PathBuf::from(&pause.sequencer_path));
                paused += 1;
            }
            Err(shared_errors::Error::RebaseInProgress) => refused += 1,
            Err(error) => panic!("unexpected concurrent start error: {error}"),
        }
    }
    assert_eq!(paused, 1);
    assert_eq!(refused, 1);
    assert_eq!(recovery_entries(fixture.path()).len(), 1);
}

#[test]
fn contended_source_lock_refuses_registration() {
    let fixture = Fixture::new();
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(fixture.directory.path().join(OPERATION_LOCK))
        .unwrap();
    lock.try_lock().unwrap();
    let mut plan = fixture.plan.clone();
    plan.steps[0].action = RebaseAction::Edit;
    assert!(matches!(
        git_engine::execute_rebase_plan(
            fixture.path(),
            plan.clone(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        ),
        Err(shared_errors::Error::RebaseInProgress)
    ));
    assert!(recovery_entries(fixture.path()).is_empty());
    assert!(!fixture.repository.path().join(JOURNAL).exists());
    lock.unlock().unwrap();
    let pause = git_engine::execute_rebase_plan(
        fixture.path(),
        plan,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap()
    .pause
    .unwrap();
    fixture.retained.borrow_mut().push(PathBuf::from(&pause.sequencer_path));
    assert_eq!(recovery_entries(fixture.path()).len(), 1);
}

#[test]
fn interrupted_pending_registration_does_not_block_start() {
    let fixture = Fixture::new();
    let journal = fixture.repository.path().join(JOURNAL);
    fs::create_dir(&journal).unwrap();
    let pending = journal.join(".pending-interrupted");
    fs::write(&pending, b"partial").unwrap();
    assert!(
        git_engine::build_rebase_plan(
            fixture.path(),
            &fixture.plan.upstream_oid,
            &fixture.plan.head_oid
        )
        .is_ok()
    );
    let mut plan = fixture.plan.clone();
    plan.steps[0].action = RebaseAction::Edit;
    let execution = git_engine::execute_rebase_plan(
        fixture.path(),
        plan,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    let pause = execution.pause.unwrap();
    fixture.retained.borrow_mut().push(PathBuf::from(&pause.sequencer_path));
    assert_eq!(available_recoveries(fixture.path()).unwrap().len(), 1);
    assert_eq!(recovery_entries(fixture.path()).len(), 1);
    assert!(!pending.exists());
}

#[test]
fn pending_registrations_do_not_exhaust_the_recovery_limit() {
    let fixture = Fixture::new();
    let journal = fixture.repository.path().join(JOURNAL);
    fs::create_dir(&journal).unwrap();
    for index in 0..RECOVERY_LIMIT {
        fs::write(journal.join(format!(".pending-{index}")), b"partial").unwrap();
    }
    assert_eq!(recovery_entries(fixture.path()).len(), RECOVERY_LIMIT);
    let mut plan = fixture.plan.clone();
    plan.steps[0].action = RebaseAction::Edit;
    let execution = git_engine::execute_rebase_plan(
        fixture.path(),
        plan,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    let pause = execution.pause.unwrap();
    fixture.retained.borrow_mut().push(PathBuf::from(&pause.sequencer_path));
    assert_eq!(available_recoveries(fixture.path()).unwrap().len(), 1);
    assert_eq!(recovery_entries(fixture.path()).len(), 1);
    assert!(!journal.join(".pending-0").exists());
}

#[test]
fn excess_pending_registrations_are_bounded_and_reclaimed_by_start() {
    let fixture = Fixture::new();
    let journal = fixture.repository.path().join(JOURNAL);
    fs::create_dir(&journal).unwrap();
    let written = 2 * RECOVERY_SCAN_LIMIT;
    for index in 0..written {
        fs::write(journal.join(format!(".pending-{index}")), b"partial").unwrap();
    }
    assert_eq!(fs::read_dir(&journal).unwrap().count(), written);
    assert!(git_engine::list_rebase_recoveries(fixture.path()).is_err());
    let mut plan = fixture.plan.clone();
    plan.steps[0].action = RebaseAction::Edit;
    assert!(
        git_engine::execute_rebase_plan(
            fixture.path(),
            plan.clone(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .is_err()
    );
    assert_eq!(fs::read_dir(&journal).unwrap().count(), written - RECOVERY_SCAN_LIMIT);
    let pause = git_engine::execute_rebase_plan(
        fixture.path(),
        plan,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap()
    .pause
    .unwrap();
    fixture.retained.borrow_mut().push(PathBuf::from(&pause.sequencer_path));
    let files = journal_files(&fixture);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].extension(), Some(std::ffi::OsStr::new(REGISTRATION_EXTENSION)));
    assert_eq!(available_recoveries(fixture.path()).unwrap().len(), 1);
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum CrashPoint {
    Tombstoned,
    RefsRemoved,
    SequencerPartlyRemoved,
    SequencerRemoved,
    RegistrationWithoutSequencer,
}

const CRASH_POINTS: [CrashPoint; 5] = [
    CrashPoint::Tombstoned,
    CrashPoint::RefsRemoved,
    CrashPoint::SequencerPartlyRemoved,
    CrashPoint::SequencerRemoved,
    CrashPoint::RegistrationWithoutSequencer,
];

impl CrashPoint {
    fn keeps_refs(self) -> bool {
        matches!(self, Self::Tombstoned | Self::RegistrationWithoutSequencer)
    }
}

fn journal_files(fixture: &Fixture) -> Vec<PathBuf> {
    let mut files: Vec<_> = fs::read_dir(fixture.repository.path().join(JOURNAL))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    files.sort();
    files
}

fn recovery_refs(repository: &Repository) -> Vec<String> {
    repository
        .references()
        .unwrap()
        .names()
        .map(|name| name.unwrap().to_owned())
        .filter(|name| name.starts_with(RECOVERY_REF_PREFIX))
        .collect()
}

fn simulate_crash(fixture: &Fixture, point: CrashPoint) -> RebasePause {
    let pause = fixture.pause();
    let sequencer = PathBuf::from(&pause.sequencer_path);
    let name = sequencer.file_name().unwrap().to_str().unwrap().to_owned();
    let head = fixture.repository.head().unwrap().target().unwrap();
    for suffix in RECOVERY_REF_SUFFIXES {
        fixture
            .repository
            .reference(&format!("{RECOVERY_REF_PREFIX}{name}/{suffix}"), head, false, "crash")
            .unwrap();
    }
    let files = journal_files(fixture);
    assert_eq!(files.len(), 1);
    if point != CrashPoint::RegistrationWithoutSequencer {
        fs::rename(&files[0], files[0].with_extension(COMPLETED_EXTENSION)).unwrap();
    }
    if !point.keeps_refs() {
        for reference in recovery_refs(&fixture.repository) {
            fixture.repository.find_reference(&reference).unwrap().delete().unwrap();
        }
    }
    match point {
        CrashPoint::Tombstoned | CrashPoint::RefsRemoved => {}
        CrashPoint::SequencerPartlyRemoved => fs::remove_dir_all(sequencer.join(".git")).unwrap(),
        CrashPoint::SequencerRemoved | CrashPoint::RegistrationWithoutSequencer => {
            fs::remove_dir_all(&sequencer).unwrap()
        }
    }
    pause
}

fn expected_refs(point: CrashPoint) -> usize {
    if point.keeps_refs() { RECOVERY_REF_SUFFIXES.len() } else { 0 }
}

fn refs_after_start(point: CrashPoint) -> usize {
    if point == CrashPoint::RegistrationWithoutSequencer { RECOVERY_REF_SUFFIXES.len() } else { 0 }
}

fn stale_recovery_refs(repository: &Repository, stale: &RebasePause) -> Vec<String> {
    let name = Path::new(&stale.sequencer_path).file_name().unwrap().to_str().unwrap().to_owned();
    recovery_refs(repository)
        .into_iter()
        .filter(|reference| reference.starts_with(&format!("{RECOVERY_REF_PREFIX}{name}/")))
        .collect()
}

#[test]
fn every_completion_crash_point_is_retryable_and_does_not_block_start() {
    assert_eq!(CRASH_POINTS.len(), 5);
    for point in CRASH_POINTS {
        let fixture = Fixture::new();
        let pause = simulate_crash(&fixture, point);
        let before = fixture.snapshot();
        assert_eq!(journal_files(&fixture).len(), 1, "{point:?}");
        assert_eq!(recovery_refs(&fixture.repository).len(), expected_refs(point), "{point:?}");
        assert!(available_recoveries(fixture.path()).unwrap().is_empty(), "{point:?}");
        assert_eq!(unavailable_recoveries(fixture.path()).len(), 1, "{point:?}");
        assert!(
            git_engine::build_rebase_plan(
                fixture.path(),
                &fixture.plan.upstream_oid,
                &fixture.plan.head_oid
            )
            .is_ok(),
            "{point:?}"
        );
        git_engine::cleanup_rebase_session(
            fixture.path(),
            pause.clone(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap();
        assert!(journal_files(&fixture).is_empty(), "{point:?}");
        assert!(recovery_refs(&fixture.repository).is_empty(), "{point:?}");
        assert!(!Path::new(&pause.sequencer_path).exists(), "{point:?}");
        assert!(
            git_engine::cleanup_rebase_session(
                fixture.path(),
                pause,
                git_engine::GitEnvironmentPolicy::ScrubInherited
            )
            .is_err(),
            "{point:?}"
        );
        assert_eq!(fixture.snapshot(), before, "{point:?}");
    }
}

#[test]
fn rebase_start_finishes_every_completion_crash_point() {
    assert_eq!(CRASH_POINTS.len(), 5);
    for point in CRASH_POINTS {
        let fixture = Fixture::new();
        let stale = simulate_crash(&fixture, point);
        let stale_refs = stale_recovery_refs(&fixture.repository, &stale);
        assert_eq!(stale_refs.len(), expected_refs(point), "{point:?}");
        assert_eq!(recovery_refs(&fixture.repository), stale_refs, "{point:?}");
        let resumed = fixture.pause();
        assert!(!Path::new(&stale.sequencer_path).exists(), "{point:?}");
        assert!(Path::new(&resumed.sequencer_path).is_dir(), "{point:?}");
        assert_eq!(
            stale_recovery_refs(&fixture.repository, &stale).len(),
            refs_after_start(point),
            "{point:?}"
        );
        assert_eq!(recovery_refs(&fixture.repository).len(), refs_after_start(point), "{point:?}");
        let files = journal_files(&fixture);
        let expected = if point == CrashPoint::RegistrationWithoutSequencer { 2 } else { 1 };
        assert_eq!(files.len(), expected, "{point:?}");
        assert!(files.iter().all(|file| {
            file.extension() == Some(std::ffi::OsStr::new(REGISTRATION_EXTENSION))
        }));
        let available = available_recoveries(fixture.path()).unwrap();
        assert_eq!(available.len(), 1, "{point:?}");
        assert_eq!(
            available[0].execution.pause.as_ref().unwrap().sequencer_path,
            resumed.sequencer_path
        );
    }
}

#[test]
fn rebase_start_removes_the_recovery_refs_of_a_tombstoned_session() {
    let fixture = Fixture::new();
    let stale = simulate_crash(&fixture, CrashPoint::Tombstoned);
    let files = journal_files(&fixture);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].extension(), Some(std::ffi::OsStr::new(COMPLETED_EXTENSION)));
    let stale_refs = stale_recovery_refs(&fixture.repository, &stale);
    assert_eq!(stale_refs.len(), RECOVERY_REF_SUFFIXES.len());
    fixture.pause();
    assert!(stale_recovery_refs(&fixture.repository, &stale).is_empty());
    assert!(!files[0].exists());
    assert!(!Path::new(&stale.sequencer_path).exists());
    assert!(
        git_engine::cleanup_rebase_session(
            fixture.path(),
            stale,
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .is_err()
    );
}

#[test]
fn unregistered_durable_session_is_discovered_and_registered() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    let journal = journal_files(&fixture);
    assert_eq!(journal.len(), 1);
    fs::remove_file(&journal[0]).unwrap();
    assert!(journal_files(&fixture).is_empty());
    assert!(matches!(
        git_engine::execute_rebase_plan(
            fixture.path(),
            fixture.plan.clone(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        ),
        Err(shared_errors::Error::RebaseInProgress)
    ));
    let migrated = journal_files(&fixture);
    assert_eq!(migrated.len(), 1);
    fs::remove_file(&migrated[0]).unwrap();

    let recoveries = available_recoveries(fixture.path()).unwrap();
    assert_eq!(recoveries.len(), 1);
    assert_eq!(
        recoveries[0].execution.pause.as_ref().unwrap().sequencer_path,
        pause.sequencer_path
    );
    assert!(journal_files(&fixture).is_empty());
    assert!(matches!(
        git_engine::build_rebase_plan(
            fixture.path(),
            &fixture.plan.upstream_oid,
            &fixture.plan.head_oid
        ),
        Err(shared_errors::Error::RebaseInProgress)
    ));
    assert!(journal_files(&fixture).is_empty());
    assert_eq!(
        git_engine::abort_rebase(fixture.path(), pause).unwrap().phase,
        RebaseRecoveryPhase::Aborted
    );
    assert_eq!(journal_files(&fixture).len(), 1);
}

#[test]
fn markerless_unjournaled_sequencer_is_reported_preserved_and_does_not_block_start() {
    let fixture = Fixture::new();
    let root = fixture.repository.path().join(SEQUENCER_ROOT);
    let incomplete = root.join("ngg-rebase-sequencer-interrupted");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&incomplete).unwrap();
    fs::create_dir(incomplete.join(".git")).unwrap();
    assert!(!incomplete.join(SEQUENCER_MARKER).exists());
    let entries = recovery_entries(fixture.path());
    assert_eq!(entries.len(), 1);
    let shared_types::RebaseRecoveryEntry::Unavailable(abandoned) = &entries[0] else {
        panic!("markerless sequencer must be unavailable");
    };
    assert_eq!(
        abandoned.reason,
        shared_types::RebaseRecoveryUnavailableReason::AbandonedIncomplete
    );
    assert_eq!(abandoned.sequencer_path, incomplete.to_str().unwrap());
    assert!(abandoned.registration_path.is_empty());
    assert!(!fixture.repository.path().join(JOURNAL).exists());
    assert!(
        git_engine::build_rebase_plan(
            fixture.path(),
            &fixture.plan.upstream_oid,
            &fixture.plan.head_oid
        )
        .is_ok()
    );
    let pause = fixture.pause();
    let entries = recovery_entries(fixture.path());
    assert_eq!(entries.len(), 2);
    assert_eq!(available_recoveries(fixture.path()).unwrap().len(), 1);
    let incomplete_pause = RebasePause {
        sequencer_path: incomplete.to_str().unwrap().to_owned(),
        edit_commit_oid: fixture.plan.head_oid.clone(),
        next_step_index: 0,
    };
    let refused = git_engine::cleanup_rebase_session(
        fixture.path(),
        incomplete_pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    let shared_errors::Error::Rebase { detail, .. } = &refused else {
        panic!("unowned sequencer cleanup must be a rebase error, got {refused:?}");
    };
    assert!(detail.contains(incomplete.to_str().unwrap()), "refusal must name the path: {detail}");
    assert!(incomplete.join(".git").is_dir());
    assert_eq!(recovery_entries(fixture.path()).len(), 2);
    assert_eq!(available_recoveries(fixture.path()).unwrap().len(), 1);
    assert_eq!(
        git_engine::abort_rebase(fixture.path(), pause).unwrap().phase,
        RebaseRecoveryPhase::Aborted
    );
}

#[derive(Clone, Copy, Debug)]
enum MarkerDamage {
    WrongContent,
    WrongLength,
    GitDirectoryFile,
}

impl MarkerDamage {
    const ALL: [Self; 3] = [Self::WrongContent, Self::WrongLength, Self::GitDirectoryFile];

    fn apply(self, sequencer: &Path) {
        match self {
            Self::WrongContent => {
                let marker = sequencer.join(SEQUENCER_MARKER);
                let length = fs::read(&marker).unwrap().len();
                fs::write(&marker, vec![b'x'; length]).unwrap();
            }
            Self::WrongLength => fs::write(sequencer.join(SEQUENCER_MARKER), b"broken").unwrap(),
            Self::GitDirectoryFile => {
                fs::remove_dir_all(sequencer.join(".git")).unwrap();
                fs::write(sequencer.join(".git"), b"gitdir: /elsewhere\n").unwrap();
            }
        }
    }
}

fn rebase_is_blocked(fixture: &Fixture) -> bool {
    matches!(
        git_engine::build_rebase_plan(
            fixture.path(),
            &fixture.plan.upstream_oid,
            &fixture.plan.head_oid
        ),
        Err(shared_errors::Error::RebaseInProgress)
    )
}

#[test]
fn registered_markerless_sequencer_is_reported_cleaned_and_does_not_block_start() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    let sequencer = PathBuf::from(&pause.sequencer_path);
    assert_eq!(journal_files(&fixture).len(), 1);
    fs::remove_file(sequencer.join(SEQUENCER_MARKER)).unwrap();
    let unavailable = unavailable_recoveries(fixture.path());
    assert_eq!(unavailable.len(), 1);
    assert_eq!(
        unavailable[0].reason,
        shared_types::RebaseRecoveryUnavailableReason::AbandonedIncomplete
    );
    assert_eq!(unavailable[0].sequencer_path, pause.sequencer_path);
    assert!(!unavailable[0].registration_path.is_empty());
    assert!(available_recoveries(fixture.path()).unwrap().is_empty());
    assert!(!rebase_is_blocked(&fixture));
    git_engine::cleanup_rebase_session(
        fixture.path(),
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert!(!sequencer.exists());
    assert!(journal_files(&fixture).is_empty());
    assert!(recovery_entries(fixture.path()).is_empty());
}

#[test]
fn registered_sequencer_with_damaged_marker_blocks_until_cleanup() {
    for damage in MarkerDamage::ALL {
        let fixture = Fixture::new();
        let pause = fixture.pause();
        let before = fixture.snapshot();
        let sequencer = PathBuf::from(&pause.sequencer_path);
        assert_eq!(journal_files(&fixture).len(), 1, "{damage:?}");
        damage.apply(&sequencer);
        let unavailable = unavailable_recoveries(fixture.path());
        assert_eq!(unavailable.len(), 1, "{damage:?}");
        assert_eq!(
            unavailable[0].reason,
            shared_types::RebaseRecoveryUnavailableReason::SequencerDamaged,
            "{damage:?}"
        );
        assert_eq!(unavailable[0].sequencer_path, pause.sequencer_path, "{damage:?}");
        assert!(!unavailable[0].registration_path.is_empty(), "{damage:?}");
        assert!(rebase_is_blocked(&fixture), "{damage:?}");
        assert!(
            git_engine::continue_rebase_plan(
                fixture.path(),
                pause.clone(),
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                git_engine::StructuralPolicy::Enabled,
            )
            .is_err()
        );
        git_engine::cleanup_rebase_session(
            fixture.path(),
            pause,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap();
        assert!(!sequencer.exists(), "{damage:?}");
        assert!(journal_files(&fixture).is_empty(), "{damage:?}");
        assert!(recovery_entries(fixture.path()).is_empty(), "{damage:?}");
        assert_eq!(fixture.snapshot(), before, "{damage:?}");
        assert!(!rebase_is_blocked(&fixture), "{damage:?}");
        let resumed = fixture.pause();
        assert_eq!(available_recoveries(fixture.path()).unwrap().len(), 1, "{damage:?}");
        assert_eq!(
            git_engine::abort_rebase(fixture.path(), resumed).unwrap().phase,
            RebaseRecoveryPhase::Aborted
        );
    }
}

#[cfg(unix)]
#[test]
fn registered_sequencer_replaced_by_symlink_is_refused_by_name_without_mutation() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    let original = PathBuf::from(&pause.sequencer_path);
    let moved = original.with_file_name("relocated-session");
    fs::rename(&original, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &original).unwrap();
    let journal = journal_files(&fixture);
    assert_eq!(journal.len(), 1);
    let registration = fs::read(&journal[0]).unwrap();
    let state = fs::read(moved.join(SESSION)).unwrap();
    let unavailable = unavailable_recoveries(fixture.path());
    assert_eq!(unavailable.len(), 1);
    assert_eq!(
        unavailable[0].reason,
        shared_types::RebaseRecoveryUnavailableReason::SequencerDamaged
    );
    let refused = git_engine::cleanup_rebase_session(
        fixture.path(),
        pause.clone(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    let shared_errors::Error::Rebase { detail, .. } = &refused else {
        panic!("symlinked sequencer cleanup must be a rebase error, got {refused:?}");
    };
    assert!(detail.contains(&pause.sequencer_path), "refusal must name the path: {detail}");
    assert!(fs::symlink_metadata(&original).unwrap().file_type().is_symlink());
    assert_eq!(fs::read(moved.join(SESSION)).unwrap(), state);
    assert_eq!(journal_files(&fixture), journal);
    assert_eq!(fs::read(&journal[0]).unwrap(), registration);
    fs::remove_file(&original).unwrap();
    fs::rename(&moved, &original).unwrap();
    assert_eq!(available_recoveries(fixture.path()).unwrap().len(), 1);
    assert_eq!(
        git_engine::abort_rebase(fixture.path(), pause).unwrap().phase,
        RebaseRecoveryPhase::Aborted
    );
}

#[cfg(unix)]
#[test]
fn listing_recoveries_reads_a_read_only_git_directory() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new();
    let pause = fixture.pause();
    let source_git = fixture.repository.path();
    let sequencer_git = Path::new(&pause.sequencer_path).join(".git");
    let source_lock = fixture.directory.path().join(OPERATION_LOCK);
    let sequencer_lock = Path::new(&pause.sequencer_path).join(OPERATION_LOCK);
    let journal = source_git.join(JOURNAL);
    let protected = [source_git, sequencer_git.as_path(), journal.as_path()];
    let saved: Vec<_> =
        protected.iter().map(|path| fs::metadata(path).unwrap().permissions()).collect();
    let lock_files = [source_lock.as_path(), sequencer_lock.as_path()];
    let lock_modes: Vec<_> =
        lock_files.iter().map(|path| fs::metadata(path).unwrap().permissions()).collect();
    for path in protected {
        fs::set_permissions(path, fs::Permissions::from_mode(0o555)).unwrap();
    }
    for path in lock_files {
        fs::set_permissions(path, fs::Permissions::from_mode(0o444)).unwrap();
    }
    let listing = git_engine::list_rebase_recoveries(fixture.path());
    let plan = git_engine::build_rebase_plan(
        fixture.path(),
        &fixture.plan.upstream_oid,
        &fixture.plan.head_oid,
    );
    for (path, permissions) in protected.into_iter().zip(saved) {
        fs::set_permissions(path, permissions).unwrap();
    }
    for (path, permissions) in lock_files.into_iter().zip(lock_modes) {
        fs::set_permissions(path, permissions).unwrap();
    }
    let entries = listing.unwrap().entries;
    assert_eq!(entries.len(), 1);
    assert!(matches!(&entries[0], shared_types::RebaseRecoveryEntry::Available(_)));
    assert!(matches!(plan, Err(shared_errors::Error::RebaseInProgress)));
}

#[test]
fn damaged_session_can_be_cleaned_up_with_or_without_registration() {
    for remove_registration in [false, true] {
        let fixture = Fixture::new();
        let pause = fixture.pause();
        let before = fixture.snapshot();
        if remove_registration {
            let journal = journal_files(&fixture);
            assert_eq!(journal.len(), 1);
            fs::remove_file(&journal[0]).unwrap();
        }
        fs::write(Path::new(&pause.sequencer_path).join(SESSION), b"{broken").unwrap();
        let unavailable = unavailable_recoveries(fixture.path());
        assert_eq!(unavailable.len(), 1);
        assert_eq!(
            unavailable[0].reason,
            shared_types::RebaseRecoveryUnavailableReason::SessionUnreadable
        );
        assert!(
            git_engine::continue_rebase_plan(
                fixture.path(),
                pause.clone(),
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                git_engine::StructuralPolicy::Enabled,
            )
            .is_err()
        );
        assert!(matches!(
            git_engine::build_rebase_plan(
                fixture.path(),
                &fixture.plan.upstream_oid,
                &fixture.plan.head_oid
            ),
            Err(shared_errors::Error::RebaseInProgress)
        ));
        git_engine::cleanup_rebase_session(
            fixture.path(),
            pause,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap();
        assert!(journal_files(&fixture).is_empty());
        assert_eq!(fixture.snapshot(), before);
        assert!(
            git_engine::build_rebase_plan(
                fixture.path(),
                &fixture.plan.upstream_oid,
                &fixture.plan.head_oid
            )
            .is_ok()
        );
    }
}

#[test]
fn completed_session_cannot_be_continued_back_into_the_journal() {
    let fixture = Fixture::new();
    let pause = simulate_crash(&fixture, CrashPoint::RefsRemoved);
    let files = journal_files(&fixture);
    assert_eq!(files.len(), 1);
    let before = fs::read(&files[0]).unwrap();
    let source = fixture.snapshot();
    assert!(
        git_engine::continue_rebase_plan(
            fixture.path(),
            pause.clone(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .is_err()
    );
    assert!(git_engine::abort_rebase(fixture.path(), pause).is_err());
    assert_eq!(journal_files(&fixture), files);
    assert_eq!(fs::read(&files[0]).unwrap(), before);
    assert_eq!(fixture.snapshot(), source);
}

#[test]
fn discovers_paused_rebase_after_reopening_and_continues_it() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    let reopened = Repository::open(fixture.path()).unwrap();
    let recoveries = available_recoveries(reopened.workdir().unwrap().to_str().unwrap()).unwrap();
    assert!(!recoveries.is_empty(), "registered recovery population");
    assert_eq!(recoveries.len(), 1);
    let recovery = &recoveries[0];
    assert_eq!(recovery.phase, RebaseRecoveryPhase::Edit);
    assert!(recovery.can_continue && recovery.can_abort);
    assert_eq!(recovery.execution.pause.as_ref().unwrap().sequencer_path, pause.sequencer_path);
    let result = git_engine::continue_rebase_plan(
        fixture.path(),
        recovery.execution.pause.clone().unwrap(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert!(result.pause.is_none());
    assert_eq!(
        fixture.repository.head().unwrap().target().unwrap().to_string(),
        result.sequencer_head_oid
    );
    assert!(available_recoveries(fixture.path()).unwrap().is_empty());
}

#[test]
fn abort_preserves_source_and_sequencer_edits_and_prevents_continuation() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    fs::write(fixture.directory.path().join(FILE), b"source edits\xff").unwrap();
    let retained_file = Path::new(&pause.sequencer_path).join("review-notes.txt");
    fs::write(&retained_file, b"sequencer edits\xfe").unwrap();
    let snapshot = fixture.snapshot();
    let recovery = git_engine::abort_rebase(fixture.path(), pause.clone()).unwrap();
    assert_eq!(recovery.phase, RebaseRecoveryPhase::Aborted);
    assert!(!recovery.can_continue && !recovery.can_abort);
    assert_eq!(fixture.snapshot(), snapshot);
    assert_eq!(fs::read(&retained_file).unwrap(), b"sequencer edits\xfe");
    assert!(
        git_engine::continue_rebase_plan(
            fixture.path(),
            pause,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .is_err()
    );
    assert_eq!(fixture.snapshot(), snapshot);
    let listed = available_recoveries(fixture.path()).unwrap();
    assert!(!listed.is_empty(), "aborted recovery retained");
    assert_eq!(listed[0].phase, RebaseRecoveryPhase::Aborted);
}

#[test]
fn cross_repository_and_forged_pause_abort_are_rejected_without_source_writes() {
    let source = Fixture::new();
    let other = Fixture::new();
    let pause = source.pause();
    let source_before = source.snapshot();
    let other_before = other.snapshot();
    let session_before = fs::read(Path::new(&pause.sequencer_path).join(SESSION)).unwrap();
    assert!(git_engine::abort_rebase(other.path(), pause.clone()).is_err());
    let mut forged = pause.clone();
    forged.next_step_index += 1;
    assert!(git_engine::abort_rebase(source.path(), forged).is_err());
    assert_eq!(source.snapshot(), source_before);
    assert_eq!(other.snapshot(), other_before);
    assert_eq!(fs::read(Path::new(&pause.sequencer_path).join(SESSION)).unwrap(), session_before);
}

#[test]
fn interrupted_pick_is_inspectable_and_abortable_without_automatic_replay() {
    let fixture = Fixture::new();
    let mut pause = fixture.pause();
    edit_session(&pause, |session| {
        session["phase"] = "Applying".into();
        session["next_step_index"] = 0.into();
        session["applied_step_count"] = 0.into();
    });
    pause.next_step_index = 0;
    let recovery = available_recoveries(fixture.path()).unwrap().remove(0);
    assert_eq!(recovery.phase, RebaseRecoveryPhase::Applying);
    assert!(!recovery.can_continue && recovery.can_abort);
    assert!(
        git_engine::continue_rebase_plan(
            fixture.path(),
            pause.clone(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .is_err()
    );
    assert_eq!(
        git_engine::abort_rebase(fixture.path(), pause).unwrap().phase,
        RebaseRecoveryPhase::Aborted
    );
}

#[test]
fn prepublication_index_lock_retains_an_abortable_replay() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    fs::write(fixture.repository.path().join("index.lock"), b"external lock").unwrap();
    assert!(
        git_engine::continue_rebase_plan(
            fixture.path(),
            pause,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .is_err()
    );
    let listed = available_recoveries(fixture.path()).unwrap();
    assert!(!listed.is_empty(), "publication recovery population");
    let recovery = &listed[0];
    assert_eq!(recovery.phase, RebaseRecoveryPhase::Replay);
    assert!(recovery.can_abort);
    let snapshot = fixture.snapshot();
    fs::remove_file(fixture.repository.path().join("index.lock")).unwrap();
    git_engine::abort_rebase(fixture.path(), recovery.execution.pause.clone().unwrap()).unwrap();
    assert_eq!(fixture.snapshot(), snapshot);
}

#[test]
fn legacy_session_migrates_on_abort_and_unknown_versions_are_rejected() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    edit_session(&pause, |session| {
        session["version"] = 1.into();
        session.as_object_mut().unwrap().remove("aborted");
    });
    assert_eq!(
        git_engine::abort_rebase(fixture.path(), pause.clone()).unwrap().phase,
        RebaseRecoveryPhase::Aborted
    );
    let value: serde_json::Value =
        serde_json::from_slice(&fs::read(Path::new(&pause.sequencer_path).join(SESSION)).unwrap())
            .unwrap();
    assert_eq!(value["version"], 2);
    assert_eq!(value["aborted"], true);
    edit_session(&pause, |session| {
        session["version"] = 999.into();
    });
    assert_eq!(unavailable_recoveries(fixture.path()).len(), 1);
}

fn open_operation_lock(pause: &RebasePause) -> fs::File {
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(Path::new(&pause.sequencer_path).join(OPERATION_LOCK))
        .unwrap()
}

#[test]
fn concurrent_session_lock_rejects_abort_and_preserves_evidence() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    let file = open_operation_lock(&pause);
    file.lock().unwrap();
    assert!(git_engine::abort_rebase(fixture.path(), pause.clone()).is_err());
    file.unlock().unwrap();
    drop(file);
    assert_eq!(
        git_engine::abort_rebase(fixture.path(), pause).unwrap().phase,
        RebaseRecoveryPhase::Aborted
    );
}

// NGG-259: a sibling fork duplicates the open file description.
#[test]
fn released_session_lock_permits_abort_while_a_duplicated_descriptor_stays_open() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    let file = open_operation_lock(&pause);
    file.lock().unwrap();
    let inherited = file.try_clone().unwrap();
    assert!(git_engine::abort_rebase(fixture.path(), pause.clone()).is_err());
    file.unlock().unwrap();
    drop(file);
    assert!(inherited.metadata().unwrap().is_file());
    assert_eq!(
        git_engine::abort_rebase(fixture.path(), pause).unwrap().phase,
        RebaseRecoveryPhase::Aborted
    );
    drop(inherited);
}

#[cfg(unix)]
#[test]
fn symlink_journal_is_refused_without_following_or_deleting_external_files() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    let journal = fixture.repository.path().join(JOURNAL);
    let retained_journal = fixture.repository.path().join("saved-journal");
    fs::rename(&journal, &retained_journal).unwrap();
    let external = tempfile::tempdir().unwrap();
    fs::write(external.path().join("sentinel"), b"untouched").unwrap();
    std::os::unix::fs::symlink(external.path(), &journal).unwrap();
    fs::write(external.path().join(".pending-external"), b"untouched").unwrap();
    assert!(git_engine::list_rebase_recoveries(fixture.path()).is_err());
    assert!(git_engine::abort_rebase(fixture.path(), pause).is_err());
    assert!(
        git_engine::execute_rebase_plan(
            fixture.path(),
            fixture.plan.clone(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .is_err()
    );
    assert_eq!(fs::read(external.path().join("sentinel")).unwrap(), b"untouched");
    assert_eq!(fs::read(external.path().join(".pending-external")).unwrap(), b"untouched");
}

#[test]
fn oversized_reword_is_refused_before_source_or_recovery_journal_changes() {
    let fixture = Fixture::new();
    let before = fixture.snapshot();
    let mut plan = fixture.plan.clone();
    plan.steps[0].action = RebaseAction::Reword;
    plan.steps[0].message = Some("r".repeat(4 * 1024 * 1024));
    plan.steps[1].action = RebaseAction::Edit;
    assert!(!fixture.repository.path().join(JOURNAL).exists());
    let error = git_engine::execute_rebase_plan(
        fixture.path(),
        plan,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();
    assert!(matches!(error, shared_errors::Error::Rebase { .. }));
    assert!(error.to_string().contains("recovery storage budget"));
    assert_eq!(fixture.snapshot(), before);
    assert!(!fixture.repository.path().join(JOURNAL).exists());
    assert!(available_recoveries(fixture.path()).unwrap().is_empty());
}

#[test]
fn encoded_reword_size_is_checked_after_json_escaping() {
    let fixture = Fixture::new();
    let before = fixture.snapshot();
    let mut plan = fixture.plan.clone();
    plan.steps[0].action = RebaseAction::Reword;
    plan.steps[0].message = Some(format!("message{}", "\n".repeat(2 * 1024 * 1024)));
    plan.steps[1].action = RebaseAction::Edit;
    let error = git_engine::execute_rebase_plan(
        fixture.path(),
        plan,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();
    assert!(error.to_string().contains("recovery storage budget"));
    assert_eq!(fixture.snapshot(), before);
    assert!(!fixture.repository.path().join(JOURNAL).exists());
}

const CHILD_REPOSITORY_ENV: &str = "GITVANE_REBASE_TEST_REPOSITORY";
const CHILD_OPERATION_ENV: &str = "GITVANE_REBASE_TEST_OPERATION";
const CHILD_PAUSE_ENV: &str = "GITVANE_REBASE_TEST_PAUSE";
const RETAINED_FILE: &str = "retained.txt";
const RETAINED_BYTES: &[u8] = b"staged sequencer edits\xff\r\n";
const SEQUENCERS: &str = "ngg-rebase-sequencers";

#[test]
fn durable_recovery_subprocess() {
    let Ok(path) = std::env::var(CHILD_REPOSITORY_ENV) else { return };
    let operation = std::env::var(CHILD_OPERATION_ENV).unwrap();
    let repository = Repository::open(&path).unwrap();
    if operation == "pause" {
        let head = repository.head().unwrap().peel_to_commit().unwrap();
        let base = head.parent(0).unwrap().parent(0).unwrap();
        let mut plan =
            git_engine::build_rebase_plan(&path, &base.id().to_string(), &head.id().to_string())
                .unwrap();
        plan.steps[0].action = RebaseAction::Edit;
        let pause = git_engine::execute_rebase_plan(
            &path,
            plan,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .unwrap()
        .pause
        .unwrap();
        fs::write(Path::new(&pause.sequencer_path).join(RETAINED_FILE), RETAINED_BYTES).unwrap();
        git_engine::stage_file(&pause.sequencer_path, RETAINED_FILE).unwrap();
        fs::write(std::env::var(CHILD_PAUSE_ENV).unwrap(), serde_json::to_vec(&pause).unwrap())
            .unwrap();
        return;
    }
    let mut recoveries = available_recoveries(&path).unwrap();
    assert_eq!(recoveries.len(), 1);
    let pause = recoveries.remove(0).execution.pause.unwrap();
    assert_eq!(
        fs::read(Path::new(&pause.sequencer_path).join(RETAINED_FILE)).unwrap(),
        RETAINED_BYTES
    );
    match operation.as_str() {
        "continue" => {
            let execution = git_engine::continue_rebase_plan(
                &path,
                pause,
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                git_engine::StructuralPolicy::Enabled,
            )
            .unwrap();
            assert!(execution.pause.is_none());
            assert_eq!(fs::read(Path::new(&path).join(RETAINED_FILE)).unwrap(), RETAINED_BYTES);
        }
        "abort" => {
            let recovery = git_engine::abort_rebase(&path, pause.clone()).unwrap();
            assert_eq!(recovery.phase, RebaseRecoveryPhase::Aborted);
            assert_eq!(
                fs::read(Path::new(&pause.sequencer_path).join(RETAINED_FILE)).unwrap(),
                RETAINED_BYTES
            );
            assert!(!Path::new(&path).join(RETAINED_FILE).exists());
        }
        other => panic!("unknown subprocess operation {other}"),
    }
}

fn run_recovery_subprocess(repo: &str, temporary: &Path, pause: &Path, operation: &str) {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "rebase_recovery::durable_recovery_subprocess", "--nocapture"])
        .env(CHILD_REPOSITORY_ENV, repo)
        .env(CHILD_OPERATION_ENV, operation)
        .env(CHILD_PAUSE_ENV, pause)
        .env("TMPDIR", temporary)
        .env("TMP", temporary)
        .env("TEMP", temporary)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "subprocess failed: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn recovery_survives_process_restart_and_removal_of_original_temporary_root() {
    for operation in ["continue", "abort"] {
        let fixture = Fixture::new();
        let before = fixture.snapshot();
        let scratch = tempfile::tempdir().unwrap();
        let original = scratch.path().join("original-shell");
        let restarted = scratch.path().join("restarted-shell");
        fs::create_dir(&original).unwrap();
        fs::create_dir(&restarted).unwrap();
        let pause_file = scratch.path().join("pause.json");
        run_recovery_subprocess(fixture.path(), &original, &pause_file, "pause");
        let pause: RebasePause = serde_json::from_slice(&fs::read(&pause_file).unwrap()).unwrap();
        assert_eq!(
            Path::new(&pause.sequencer_path).parent().unwrap(),
            fixture.repository.path().canonicalize().unwrap().join(SEQUENCERS)
        );
        assert!(!Path::new(&pause.sequencer_path).starts_with(&original));
        fs::remove_dir_all(&original).unwrap();
        run_recovery_subprocess(fixture.path(), &restarted, &pause_file, operation);
        if operation == "abort" {
            assert_eq!(fixture.snapshot(), before);
            assert!(Path::new(&pause.sequencer_path).is_dir());
        } else {
            assert!(!Path::new(&pause.sequencer_path).exists());
        }
    }
}

#[test]
fn legacy_temporary_recovery_reports_migration_without_modifying_evidence() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    let temporary = tempfile::tempdir().unwrap();
    let legacy = temporary.path().join("ngg-rebase-sequencer-legacy");
    fs::rename(&pause.sequencer_path, &legacy).unwrap();
    let mut legacy_pause = pause;
    legacy_pause.sequencer_path = legacy.to_str().unwrap().to_string();
    let journal = fixture.repository.path().join(JOURNAL);
    let previous = fs::read_dir(&journal).unwrap().next().unwrap().unwrap().path();
    let mut registration: serde_json::Value =
        serde_json::from_slice(&fs::read(&previous).unwrap()).unwrap();
    registration["sequencer_path"] = serde_json::json!(legacy_pause.sequencer_path);
    let name =
        Oid::hash_object(git2::ObjectType::Blob, legacy.as_os_str().as_encoded_bytes()).unwrap();
    let registration_path = journal.join(format!("{name}.json"));
    fs::write(&registration_path, serde_json::to_vec(&registration).unwrap()).unwrap();
    fs::remove_file(previous).unwrap();
    let before = fs::read(&registration_path).unwrap();
    let session_before = fs::read(legacy.join(SESSION)).unwrap();
    let entry = unavailable_recoveries(fixture.path()).remove(0);
    assert_eq!(entry.reason, shared_types::RebaseRecoveryUnavailableReason::RegistrationInvalid);
    assert!(entry.detail.contains("explicit migration"));
    assert!(
        git_engine::continue_rebase_plan(
            fixture.path(),
            legacy_pause.clone(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .is_err()
    );
    assert!(git_engine::abort_rebase(fixture.path(), legacy_pause).is_err());
    assert_eq!(fs::read(&registration_path).unwrap(), before);
    assert_eq!(fs::read(legacy.join(SESSION)).unwrap(), session_before);
    fs::remove_dir_all(&legacy).unwrap();
    assert_eq!(unavailable_recoveries(fixture.path()).len(), 1);
    assert_eq!(fs::read(&registration_path).unwrap(), before);
}

#[test]
fn durable_sequencer_metadata_stays_out_of_add_all_and_amended_commit() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    let root = Path::new(&pause.sequencer_path);
    assert!(!root.join(".ngg-rebase-sequencer").exists());
    assert!(root.join(".git/.ngg-rebase-sequencer").is_file());
    fs::write(root.join(RETAINED_FILE), RETAINED_BYTES).unwrap();
    let repository = Repository::open(root).unwrap();
    let mut index = repository.index().unwrap();
    index.add_all(["*"], git2::IndexAddOption::DEFAULT, None).unwrap();
    index.write().unwrap();
    assert!(index.get_path(Path::new(RETAINED_FILE), 0).is_some());
    assert!(index.get_path(Path::new(".ngg-rebase-sequencer"), 0).is_none());
    drop(index);
    drop(repository);
    let result = git_engine::continue_rebase_plan(
        fixture.path(),
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert!(result.pause.is_none());
    assert_eq!(fs::read(fixture.directory.path().join(RETAINED_FILE)).unwrap(), RETAINED_BYTES);
    assert!(!fixture.directory.path().join(".ngg-rebase-sequencer").exists());
}

#[cfg(unix)]
#[test]
fn durable_sequencer_root_cannot_redirect_into_an_external_directory() {
    let fixture = Fixture::new();
    let external = tempfile::tempdir().unwrap();
    let before = fixture.snapshot();
    std::os::unix::fs::symlink(external.path(), fixture.repository.path().join(SEQUENCERS))
        .unwrap();
    assert!(
        git_engine::execute_rebase_plan(
            fixture.path(),
            fixture.plan.clone(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .is_err()
    );
    assert_eq!(fixture.snapshot(), before);
    assert_eq!(fs::read_dir(external.path()).unwrap().count(), 0);
    assert!(!fixture.repository.path().join(JOURNAL).exists());
}

#[test]
fn unavailable_durable_sequencer_keeps_its_recovery_registration() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    let path = Path::new(&pause.sequencer_path);
    let hidden = path.with_file_name("temporarily-unavailable");
    let registration = fs::read_dir(fixture.repository.path().join(JOURNAL))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let before = fs::read(&registration).unwrap();
    fs::rename(path, &hidden).unwrap();
    assert_eq!(unavailable_recoveries(fixture.path()).len(), 1);
    assert!(
        git_engine::build_rebase_plan(
            fixture.path(),
            &fixture.plan.upstream_oid,
            &fixture.plan.head_oid
        )
        .is_ok()
    );
    assert_eq!(fs::read(&registration).unwrap(), before);
    fs::rename(hidden, path).unwrap();
    assert_eq!(available_recoveries(fixture.path()).unwrap().len(), 1);
}

// NGG-596: dropping the BuildRebase pre-read from `gv rebase run` must not drop
// the ensure_no_active_rebase_in gate with it (git-engine/src/rebase.rs:551).
#[test]
fn native_rebase_run_is_refused_while_a_legacy_recovery_is_temporarily_unavailable() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    let session_path = Path::new(&pause.sequencer_path).join(SESSION);
    let session = fs::read(&session_path).unwrap();
    fs::write(&session_path, b"{broken").unwrap();
    assert_eq!(available_recoveries(fixture.path()).unwrap().len(), 0);
    assert_eq!(unavailable_recoveries(fixture.path()).len(), 1);

    let before = fixture.snapshot();
    let result = git_engine::run_native_rebase(
        fixture.path(),
        &fixture.plan.upstream_oid,
        &fixture.plan.head_oid,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    );
    assert!(matches!(result, Err(shared_errors::Error::RebaseInProgress)), "{result:?}");
    assert_eq!(fixture.snapshot(), before);

    fs::write(&session_path, session).unwrap();
    assert_eq!(available_recoveries(fixture.path()).unwrap().len(), 1);
}

#[test]
fn explicit_cleanup_removes_only_the_bound_session_and_its_registration() {
    let fixture = Fixture::new();
    let selected = fixture.pause();
    git_engine::abort_rebase(fixture.path(), selected.clone()).unwrap();
    let other = fixture.pause();
    fs::write(fixture.directory.path().join(FILE), b"source edits must remain\xff").unwrap();
    let before = fixture.snapshot();
    git_engine::cleanup_rebase_session(
        fixture.path(),
        selected.clone(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(fixture.snapshot(), before);
    assert!(!Path::new(&selected.sequencer_path).exists());
    assert!(Path::new(&other.sequencer_path).is_dir());
    let remaining = available_recoveries(fixture.path()).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].execution.pause.as_ref().unwrap().sequencer_path, other.sequencer_path);
}

#[test]
fn explicit_cleanup_rejects_cross_repository_and_forged_pause() {
    let fixture = Fixture::new();
    let other = Fixture::new();
    let pause = fixture.pause();
    let before = fixture.snapshot();
    let other_before = other.snapshot();
    assert!(
        git_engine::cleanup_rebase_session(
            other.path(),
            pause.clone(),
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .is_err()
    );
    let mut forged = pause.clone();
    forged.next_step_index += 1;
    assert!(
        git_engine::cleanup_rebase_session(
            fixture.path(),
            forged,
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .is_err()
    );
    assert_eq!(fixture.snapshot(), before);
    assert_eq!(other.snapshot(), other_before);
    assert!(Path::new(&pause.sequencer_path).is_dir());
    assert_eq!(available_recoveries(fixture.path()).unwrap().len(), 1);
}

#[cfg(unix)]
#[test]
fn explicit_cleanup_refuses_symlink_replacement_without_deleting_target() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    let original = Path::new(&pause.sequencer_path);
    let moved = original.with_file_name("preserved-session");
    fs::rename(original, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, original).unwrap();
    let state = fs::read(moved.join(SESSION)).unwrap();
    assert!(
        git_engine::cleanup_rebase_session(
            fixture.path(),
            pause.clone(),
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .is_err()
    );
    assert_eq!(fs::read(moved.join(SESSION)).unwrap(), state);
    fs::remove_file(original).unwrap();
    fs::rename(moved, original).unwrap();
    assert_eq!(available_recoveries(fixture.path()).unwrap().len(), 1);
}

#[test]
fn malformed_and_temporary_registrations_do_not_hide_or_block_a_valid_session() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    let journal = fixture.repository.path().join(JOURNAL);
    let malformed = journal.join("corrupt.json");
    let temporary = journal.join(".pending-interrupted");
    fs::write(&malformed, b"{broken").unwrap();
    fs::write(&temporary, b"partial").unwrap();
    let entries = recovery_entries(fixture.path());
    assert_eq!(entries.len(), 3);
    let available = available_recoveries(fixture.path()).unwrap();
    assert_eq!(available.len(), 1);
    let unavailable = unavailable_recoveries(fixture.path());
    assert_eq!(unavailable.len(), 2);
    for entry in &unavailable {
        assert_eq!(
            entry.reason,
            shared_types::RebaseRecoveryUnavailableReason::RegistrationInvalid
        );
        assert!(entry.sequencer_path.is_empty());
        assert!(
            [malformed.to_str().unwrap(), temporary.to_str().unwrap()]
                .contains(&entry.registration_path.as_str())
        );
    }
    let aborted = git_engine::abort_rebase(fixture.path(), pause.clone()).unwrap();
    assert_eq!(aborted.phase, RebaseRecoveryPhase::Aborted);
    git_engine::cleanup_rebase_session(
        fixture.path(),
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(fs::read(malformed).unwrap(), b"{broken");
    assert_eq!(fs::read(temporary).unwrap(), b"partial");
    assert_eq!(recovery_entries(fixture.path()).len(), 2);
}

#[test]
fn recovery_registration_without_creation_identity_is_unavailable() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    let journal = journal_files(&fixture);
    assert_eq!(journal.len(), 1);
    let registration = &journal[0];
    let mut value: serde_json::Value =
        serde_json::from_slice(&fs::read(registration).unwrap()).unwrap();
    assert_eq!(value["version"], 3);
    assert!(value["sequencer_identity"].is_string());
    assert!(value["sequencer_token"].is_string());
    value["version"] = 1.into();
    value.as_object_mut().unwrap().remove("sequencer_identity");
    value.as_object_mut().unwrap().remove("sequencer_token");
    fs::write(registration, serde_json::to_vec(&value).unwrap()).unwrap();

    let unavailable = unavailable_recoveries(fixture.path());
    assert_eq!(unavailable.len(), 1);
    assert_eq!(
        unavailable[0].reason,
        shared_types::RebaseRecoveryUnavailableReason::RegistrationInvalid
    );
    assert!(available_recoveries(fixture.path()).unwrap().is_empty());
    assert!(matches!(
        git_engine::abort_rebase(fixture.path(), pause),
        Err(shared_errors::Error::Rebase { detail, .. }) if detail == INVALID_REGISTRATION_DETAIL
    ));
}

#[test]
fn repaired_registration_reappears_on_retry_while_other_session_can_continue() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    let journal = fixture.repository.path().join(JOURNAL);
    let files: Vec<_> =
        fs::read_dir(&journal).unwrap().map(|entry| entry.unwrap().path()).collect();
    assert_eq!(files.len(), 1);
    let record = files.first().unwrap();
    let original = fs::read(record).unwrap();
    fs::write(record, b"broken").unwrap();
    assert_eq!(unavailable_recoveries(fixture.path()).len(), 1);
    fs::write(record, &original).unwrap();
    assert_eq!(available_recoveries(fixture.path()).unwrap().len(), 1);
    fs::write(journal.join("unrelated-invalid.json"), b"bad").unwrap();
    let continued = git_engine::continue_rebase_plan(
        fixture.path(),
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert!(continued.pause.is_none());
    assert_eq!(unavailable_recoveries(fixture.path()).len(), 1);
}

#[cfg(unix)]
#[test]
fn non_utf8_registration_names_keep_lossless_display_identity_and_valid_actions() {
    use std::os::unix::ffi::OsStringExt;
    let fixture = Fixture::new();
    let pause = fixture.pause();
    let journal = fixture.repository.path().join(JOURNAL);
    let paths = [
        journal.join(std::ffi::OsString::from_vec(b"bad-\xff.json".to_vec())),
        journal.join(std::ffi::OsString::from_vec(b"bad-\xfe.json".to_vec())),
    ];
    for path in &paths {
        fs::write(path, b"broken").unwrap();
    }
    assert_eq!(recovery_entries(fixture.path()).len(), 3);
    assert_eq!(available_recoveries(fixture.path()).unwrap().len(), 1);
    let entries = unavailable_recoveries(fixture.path());
    assert_eq!(entries.len(), paths.len());
    let identities: std::collections::HashSet<_> = entries
        .iter()
        .map(|entry| {
            assert!(entry.sequencer_path.is_empty());
            assert!(entry.registration_path.starts_with("encoded-path:"));
            entry.registration_path.clone()
        })
        .collect();
    assert_eq!(identities.len(), paths.len());
    git_engine::abort_rebase(fixture.path(), pause.clone()).unwrap();
    git_engine::cleanup_rebase_session(
        fixture.path(),
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(recovery_entries(fixture.path()).len(), paths.len());
    for path in &paths {
        assert_eq!(fs::read(path).unwrap(), b"broken");
    }
}
