use std::{
    cell::RefCell,
    fs,
    path::{Path, PathBuf},
};

use git2::{Oid, Repository, Signature};
use shared_types::{RebaseAction, RebasePause, RebasePlan, RebaseRecoveryPhase};

const FILE: &str = "file.txt";
const SESSION: &str = ".git/ngg-rebase-session.json";
const JOURNAL: &str = "ngg-rebase-recoveries";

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
        let pause = git_engine::execute_rebase_plan(self.path(), plan).unwrap().pause.unwrap();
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
    let signature = Signature::now("Recovery test", "recovery@example.test").unwrap();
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

#[test]
fn discovers_paused_rebase_after_reopening_and_continues_it() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    let reopened = Repository::open(fixture.path()).unwrap();
    let recoveries =
        git_engine::list_rebase_recoveries(reopened.workdir().unwrap().to_str().unwrap()).unwrap();
    assert!(!recoveries.is_empty(), "registered recovery population");
    assert_eq!(recoveries.len(), 1);
    let recovery = &recoveries[0];
    assert_eq!(recovery.phase, RebaseRecoveryPhase::Edit);
    assert!(recovery.can_continue && recovery.can_abort);
    assert_eq!(recovery.execution.pause.as_ref().unwrap().sequencer_path, pause.sequencer_path);
    let result =
        git_engine::continue_rebase_plan(fixture.path(), recovery.execution.pause.clone().unwrap())
            .unwrap();
    assert!(result.pause.is_none());
    assert_eq!(
        fixture.repository.head().unwrap().target().unwrap().to_string(),
        result.sequencer_head_oid
    );
    assert!(git_engine::list_rebase_recoveries(fixture.path()).unwrap().is_empty());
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
    assert!(git_engine::continue_rebase_plan(fixture.path(), pause).is_err());
    assert_eq!(fixture.snapshot(), snapshot);
    let listed = git_engine::list_rebase_recoveries(fixture.path()).unwrap();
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
    let recovery = git_engine::list_rebase_recoveries(fixture.path()).unwrap().remove(0);
    assert_eq!(recovery.phase, RebaseRecoveryPhase::Applying);
    assert!(!recovery.can_continue && recovery.can_abort);
    assert!(git_engine::continue_rebase_plan(fixture.path(), pause.clone()).is_err());
    assert_eq!(
        git_engine::abort_rebase(fixture.path(), pause).unwrap().phase,
        RebaseRecoveryPhase::Aborted
    );
}

#[test]
fn publication_interruption_is_not_reported_as_abortable_or_rolled_back() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    fs::write(fixture.repository.path().join("index.lock"), b"external lock").unwrap();
    assert!(git_engine::continue_rebase_plan(fixture.path(), pause).is_err());
    let listed = git_engine::list_rebase_recoveries(fixture.path()).unwrap();
    assert!(!listed.is_empty(), "publication recovery population");
    let recovery = &listed[0];
    assert_eq!(recovery.phase, RebaseRecoveryPhase::Publishing);
    assert!(!recovery.can_abort);
    let snapshot = fixture.snapshot();
    assert!(git_engine::abort_rebase(fixture.path(), recovery.execution.pause.clone().unwrap())
        .is_err());
    assert_eq!(fixture.snapshot(), snapshot);
    assert!(Path::new(&recovery.execution.pause.as_ref().unwrap().sequencer_path).exists());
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
    assert!(git_engine::list_rebase_recoveries(fixture.path()).is_err());
}

#[test]
fn concurrent_session_lock_rejects_abort_and_preserves_evidence() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(Path::new(&pause.sequencer_path).join(".git/ngg-rebase-operation.lock"))
        .unwrap();
    file.lock().unwrap();
    assert!(git_engine::abort_rebase(fixture.path(), pause.clone()).is_err());
    drop(file);
    assert_eq!(
        git_engine::abort_rebase(fixture.path(), pause).unwrap().phase,
        RebaseRecoveryPhase::Aborted
    );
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
    assert!(git_engine::list_rebase_recoveries(fixture.path()).is_err());
    assert!(git_engine::abort_rebase(fixture.path(), pause).is_err());
    assert_eq!(fs::read(external.path().join("sentinel")).unwrap(), b"untouched");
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
    let error = git_engine::execute_rebase_plan(fixture.path(), plan).unwrap_err();
    assert!(matches!(error, shared_errors::Error::Rebase { .. }));
    assert!(error.to_string().contains("recovery storage budget"));
    assert_eq!(fixture.snapshot(), before);
    assert!(!fixture.repository.path().join(JOURNAL).exists());
    assert!(git_engine::list_rebase_recoveries(fixture.path()).unwrap().is_empty());
}

#[test]
fn encoded_reword_size_is_checked_after_json_escaping() {
    let fixture = Fixture::new();
    let before = fixture.snapshot();
    let mut plan = fixture.plan.clone();
    plan.steps[0].action = RebaseAction::Reword;
    plan.steps[0].message = Some(format!("message{}", "\n".repeat(2 * 1024 * 1024)));
    plan.steps[1].action = RebaseAction::Edit;
    let error = git_engine::execute_rebase_plan(fixture.path(), plan).unwrap_err();
    assert!(error.to_string().contains("recovery storage budget"));
    assert_eq!(fixture.snapshot(), before);
    assert!(!fixture.repository.path().join(JOURNAL).exists());
}
