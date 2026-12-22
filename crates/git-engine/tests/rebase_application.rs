use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use git2::{Oid, Repository};
use shared_errors::Error;
use shared_types::{
    RebaseAction, RebaseExecution, RebasePause, RebasePlan, RebaseRecoveryEntry,
    RebaseRecoveryPhase,
};
use tempfile::TempDir;
use test_support::{commit_path, configure_identity, signature};

const COMMITTER_NAME: &str = "Rebase fixture";
const COMMITTER_EMAIL: &str = "rebase@example.test";
struct Fixture {
    directory: TempDir,
    repository: Repository,
    plan: RebasePlan,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let repository = Repository::init(directory.path()).unwrap();
        configure_identity(&repository, COMMITTER_NAME, COMMITTER_EMAIL);
        let base = commit(&repository, "base", "base\n");
        for contents in ["one\n", "two\n", "three\n", "four\n"] {
            commit(&repository, contents, contents);
        }
        let head = repository.head().unwrap().target().unwrap();
        let plan = git_engine::build_rebase_plan(
            directory.path().to_str().unwrap(),
            &base.to_string(),
            &head.to_string(),
        )
        .unwrap();
        let mut walk = repository.revwalk().unwrap();
        walk.push(head).unwrap();
        walk.hide(base).unwrap();
        let population = walk.collect::<Result<Vec<_>, _>>().unwrap().len();
        assert!(population > 0);
        assert_eq!(plan.steps.len(), population);
        Self { directory, repository, plan }
    }

    fn path(&self) -> &str {
        self.directory.path().to_str().unwrap()
    }

    fn pause(&self) -> RebasePause {
        let mut plan = self.plan.clone();
        plan.steps[0].action = RebaseAction::Edit;
        git_engine::execute_rebase_plan(
            self.path(),
            plan,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .unwrap()
        .pause
        .unwrap()
    }

    fn snapshot(&self) -> (Oid, Oid, Vec<u8>) {
        (
            self.repository.head().unwrap().target().unwrap(),
            self.repository.index().unwrap().write_tree().unwrap(),
            fs::read(self.directory.path().join("file.txt")).unwrap(),
        )
    }
}

fn stage(repository: &Repository, path: &str, contents: &str) {
    fs::write(repository.workdir().unwrap().join(path), contents).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new(path)).unwrap();
    index.write().unwrap();
}

fn commit(repository: &Repository, message: &str, contents: &str) -> Oid {
    let author = signature("Rebase fixture", "rebase@example.test");
    commit_path(repository, "file.txt", contents, message, &author)
}

fn session_pause(path: &Path) -> RebasePause {
    let state: serde_json::Value =
        serde_json::from_slice(&fs::read(path.join(".git/ngg-rebase-session.json")).unwrap())
            .unwrap();
    RebasePause {
        sequencer_path: path.to_str().unwrap().to_string(),
        edit_commit_oid: state["edit_commit_oid"].as_str().unwrap().to_string(),
        next_step_index: state["next_step_index"].as_u64().unwrap().try_into().unwrap(),
    }
}

fn resolve(error: Error, contents: &str) -> RebasePause {
    let Error::RebaseConflict { commit_oid, paths, sequencer_path } = error else {
        panic!("expected conflict, got {error:?}");
    };
    let repository = Repository::open(&sequencer_path).unwrap();
    let population = repository
        .index()
        .unwrap()
        .conflicts()
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
        .len();
    assert!(population > 0);
    assert_eq!(paths.len(), population);
    assert_eq!(paths, vec!["file.txt"]);
    let pause = session_pause(&sequencer_path);
    assert_eq!(pause.edit_commit_oid, commit_oid);
    stage(&repository, "file.txt", contents);
    assert!(!repository.index().unwrap().has_conflicts());
    pause
}

fn assert_complete(fixture: &Fixture, execution: &RebaseExecution, contents: &str) {
    let repository = Repository::open(fixture.path()).unwrap();
    let head = repository.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(head.id().to_string(), execution.sequencer_head_oid);
    assert_eq!(repository.index().unwrap().write_tree().unwrap(), head.tree_id());
    assert_eq!(fs::read_to_string(fixture.directory.path().join("file.txt")).unwrap(), contents);
    let population = repository.index().unwrap().len();
    assert!(population > 0);
    assert!(repository.statuses(None).unwrap().is_empty());
    let branches =
        repository.references_glob("refs/heads/*").unwrap().collect::<Result<Vec<_>, _>>().unwrap();
    assert!(!branches.is_empty());
    let refs = repository
        .references_glob("refs/ngg/rebase/*/*")
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(refs.is_empty());
    let branch = repository.head().unwrap();
    let log = repository.reflog(branch.name().unwrap()).unwrap();
    assert!(!log.is_empty());
    assert_eq!(log.get(0).unwrap().id_new(), head.id());
}

#[test]
pub(super) fn completed_rebase_updates_branch_index_worktree_and_removes_recovery_refs() {
    let fixture = Fixture::new();
    let mut plan = fixture.plan.clone();
    plan.steps.last_mut().unwrap().action = RebaseAction::Drop;
    let execution = git_engine::execute_rebase_plan(
        fixture.path(),
        plan,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert_complete(&fixture, &execution, "three\n");
}

#[test]
pub(super) fn completed_rebase_under_a_repository_binding_updates_the_source() {
    let fixture = Fixture::new();
    let mut plan = fixture.plan.clone();
    plan.steps.last_mut().unwrap().action = RebaseAction::Drop;
    let metadata = git_engine::repository_metadata(fixture.path()).unwrap();
    let execution =
        git_engine::with_repository_binding(fixture.directory.path(), &metadata, || {
            git_engine::execute_rebase_plan(
                fixture.path(),
                plan,
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                git_engine::StructuralPolicy::Enabled,
            )
        })
        .unwrap();
    assert_complete(&fixture, &execution, "three\n");
}

#[test]
fn moved_source_tip_refusal_preserves_branch_index_and_worktree() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    commit(&fixture.repository, "concurrent", "concurrent\n");
    let snapshot = fixture.snapshot();
    let error = git_engine::continue_rebase_plan(
        fixture.path(),
        pause.clone(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();
    assert!(
        matches!(error, Error::Rebase { detail, .. } if detail.contains("source branch or tip changed"))
    );
    assert_eq!(fixture.snapshot(), snapshot);
    assert!(Path::new(&pause.sequencer_path).is_dir());
    git_engine::cleanup_rebase_session(
        fixture.path(),
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
}

#[test]
fn dirty_worktree_refusal_preserves_unstaged_and_staged_edits() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    stage(&fixture.repository, "file.txt", "staged\n");
    fs::write(fixture.directory.path().join("file.txt"), "unstaged\n").unwrap();
    let snapshot = fixture.snapshot();
    let error = git_engine::continue_rebase_plan(
        fixture.path(),
        pause.clone(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();
    assert!(matches!(error, Error::Rebase { detail, .. } if detail.contains("local changes")));
    assert_eq!(fixture.snapshot(), snapshot);
    git_engine::cleanup_rebase_session(
        fixture.path(),
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
}

#[test]
fn detached_head_is_explicitly_refused() {
    let fixture = Fixture::new();
    fixture.repository.set_head_detached(Oid::from_str(&fixture.plan.head_oid).unwrap()).unwrap();
    let snapshot = fixture.snapshot();
    let error = git_engine::execute_rebase_plan(
        fixture.path(),
        fixture.plan.clone(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();
    assert!(matches!(error, Error::Rebase { detail, .. } if detail.contains("detached HEAD")));
    assert_eq!(fixture.snapshot(), snapshot);
}

#[test]
fn conflict_resumes_in_another_process_and_completes_remaining_steps() {
    let fixture = Fixture::new();
    let mut plan = fixture.plan.clone();
    plan.steps[0].action = RebaseAction::Drop;
    let error = git_engine::execute_rebase_plan(
        fixture.path(),
        plan,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();
    let pause = resolve(error, "two\n");
    let output_directory = tempfile::tempdir().unwrap();
    let output = output_directory.path().join("continued.json");
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "rebase_application::restart_continuation_worker", "--nocapture"])
        .env("NGG_REBASE_TEST_SOURCE", fixture.path())
        .env("NGG_REBASE_TEST_PAUSE", serde_json::to_string(&pause).unwrap())
        .env("NGG_REBASE_TEST_OUTPUT", &output)
        .output()
        .unwrap();
    assert!(child.status.success(), "{}", String::from_utf8_lossy(&child.stderr));
    let execution: RebaseExecution = serde_json::from_slice(&fs::read(output).unwrap()).unwrap();
    assert_eq!(execution.applied_step_count as usize, fixture.plan.steps.len() - 1);
    assert_complete(&fixture, &execution, "four\n");
    assert!(!Path::new(&pause.sequencer_path).exists());
}

#[test]
fn restart_continuation_worker() {
    let Ok(source) = std::env::var("NGG_REBASE_TEST_SOURCE") else {
        return;
    };
    let pause = serde_json::from_str(&std::env::var("NGG_REBASE_TEST_PAUSE").unwrap()).unwrap();
    let execution = git_engine::continue_rebase_plan(
        &source,
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    fs::write(
        std::env::var("NGG_REBASE_TEST_OUTPUT").unwrap(),
        serde_json::to_vec(&execution).unwrap(),
    )
    .unwrap();
}

#[test]
fn repeated_conflicts_checkpoint_each_new_step() {
    let fixture = Fixture::new();
    let mut plan = fixture.plan.clone();
    plan.steps[0].action = RebaseAction::Drop;
    let first = resolve(
        git_engine::execute_rebase_plan(
            fixture.path(),
            plan,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .unwrap_err(),
        "custom\n",
    );
    let second = resolve(
        git_engine::continue_rebase_plan(
            fixture.path(),
            first.clone(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .unwrap_err(),
        "three\n",
    );
    assert!(second.next_step_index > first.next_step_index);
    assert_ne!(second.edit_commit_oid, first.edit_commit_oid);
    let execution = git_engine::continue_rebase_plan(
        fixture.path(),
        second,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert_complete(&fixture, &execution, "four\n");
}

#[test]
fn conflicted_edit_pauses_before_replaying_remaining_steps() {
    let fixture = Fixture::new();
    let mut plan = fixture.plan.clone();
    plan.steps[0].action = RebaseAction::Drop;
    plan.steps[1].action = RebaseAction::Edit;
    let pause = resolve(
        git_engine::execute_rebase_plan(
            fixture.path(),
            plan,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .unwrap_err(),
        "two\n",
    );
    let edited = git_engine::continue_rebase_plan(
        fixture.path(),
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    let pause = edited.pause.unwrap();
    let repository = Repository::open(&pause.sequencer_path).unwrap();
    stage(&repository, "edited.txt", "edit retained\n");
    drop(repository);
    let completed = git_engine::continue_rebase_plan(
        fixture.path(),
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert_complete(&fixture, &completed, "four\n");
    assert_eq!(
        fs::read_to_string(fixture.directory.path().join("edited.txt")).unwrap(),
        "edit retained\n"
    );
}

#[test]
fn checkout_failure_rolls_back_publication_and_retries() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    let repository = Repository::open(&pause.sequencer_path).unwrap();
    stage(&repository, "edited.txt", "durable\n");
    drop(repository);
    let snapshot = fixture.snapshot();
    let lock = fixture.repository.path().join("index.lock");
    fs::write(&lock, "injected checkout failure").unwrap();
    git_engine::continue_rebase_plan(
        fixture.path(),
        pause.clone(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();
    assert_eq!(fixture.repository.head().unwrap().target().unwrap(), snapshot.0);
    assert!(Path::new(&pause.sequencer_path).is_dir());
    let state: serde_json::Value = serde_json::from_slice(
        &fs::read(Path::new(&pause.sequencer_path).join(".git/ngg-rebase-session.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(state["phase"], "Replay");
    let name = Path::new(&pause.sequencer_path).file_name().unwrap().to_str().unwrap();
    for suffix in ["original", "result"] {
        assert!(
            fixture.repository.find_reference(&format!("refs/ngg/rebase/{name}/{suffix}")).is_err()
        );
    }
    fs::remove_file(lock).unwrap();
    let retry = session_pause(Path::new(&pause.sequencer_path));
    let completed = git_engine::continue_rebase_plan(
        fixture.path(),
        retry,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert_complete(&fixture, &completed, "four\n");
}

#[test]
fn paused_rebase_checkout_collision_remains_abortable() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    let sequencer = Repository::open(&pause.sequencer_path).unwrap();
    stage(&sequencer, "edited.txt", "replayed\n");
    drop(sequencer);
    let collider = fixture.directory.path().join("edited.txt");
    fs::write(&collider, "untracked\n").unwrap();
    let snapshot = fixture.snapshot();

    let error = git_engine::continue_rebase_plan(
        fixture.path(),
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();

    assert!(matches!(error, Error::Rebase { detail, .. } if detail.contains("edited.txt")));
    assert_eq!(fixture.snapshot(), snapshot);
    assert_eq!(fs::read_to_string(&collider).unwrap(), "untracked\n");
    let listing = git_engine::list_rebase_recoveries(fixture.path()).unwrap();
    assert_eq!(listing.entries.len(), 1);
    let RebaseRecoveryEntry::Available(recovery) = &listing.entries[0] else {
        panic!("expected available recovery");
    };
    assert_eq!(recovery.phase, RebaseRecoveryPhase::Replay);
    assert!(recovery.can_abort);
    assert_eq!(
        git_engine::abort_rebase(fixture.path(), recovery.execution.pause.clone().unwrap())
            .unwrap()
            .phase,
        RebaseRecoveryPhase::Aborted
    );
}

#[test]
fn interrupted_original_recovery_ref_does_not_skip_collision_preflight() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    let sequencer = Repository::open(&pause.sequencer_path).unwrap();
    stage(&sequencer, "edited.txt", "replayed\n");
    drop(sequencer);
    let name = Path::new(&pause.sequencer_path).file_name().unwrap().to_str().unwrap();
    let original_ref = format!("refs/ngg/rebase/{name}/original");
    let result_ref = format!("refs/ngg/rebase/{name}/result");
    let original = Oid::from_str(&fixture.plan.head_oid).unwrap();
    fixture
        .repository
        .reference(&original_ref, original, false, "interrupted publication")
        .unwrap();
    assert!(fixture.repository.find_reference(&result_ref).is_err());
    let collider = fixture.directory.path().join("edited.txt");
    fs::write(&collider, "untracked\n").unwrap();
    let snapshot = fixture.snapshot();

    let error = git_engine::continue_rebase_plan(
        fixture.path(),
        pause.clone(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();

    assert!(matches!(error, Error::Rebase { detail, .. } if detail.contains("edited.txt")));
    assert_eq!(fixture.snapshot(), snapshot);
    assert_eq!(fs::read_to_string(&collider).unwrap(), "untracked\n");
    assert!(fixture.repository.find_reference(&result_ref).is_err());
    let listing = git_engine::list_rebase_recoveries(fixture.path()).unwrap();
    assert_eq!(listing.entries.len(), 1);
    let RebaseRecoveryEntry::Available(recovery) = &listing.entries[0] else {
        panic!("expected available recovery");
    };
    assert_eq!(recovery.phase, RebaseRecoveryPhase::Replay);
    assert!(recovery.can_abort);
    git_engine::abort_rebase(fixture.path(), recovery.execution.pause.clone().unwrap()).unwrap();
}

#[test]
fn failure_after_object_copy_preserves_source_and_retains_result() {
    let fixture = Fixture::new();
    let pause = fixture.pause();
    let sequencer = Repository::open(&pause.sequencer_path).unwrap();
    stage(&sequencer, "copied.txt", "new object must be copied\n");
    drop(sequencer);
    let name = Path::new(&pause.sequencer_path).file_name().unwrap().to_str().unwrap();
    let lock = fixture.repository.path().join(format!("refs/ngg/rebase/{name}/original.lock"));
    fs::create_dir_all(lock.parent().unwrap()).unwrap();
    fs::write(&lock, "injected recovery reference failure").unwrap();
    let snapshot = fixture.snapshot();
    git_engine::continue_rebase_plan(
        fixture.path(),
        pause.clone(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();
    assert_eq!(fixture.snapshot(), snapshot);
    let state: serde_json::Value = serde_json::from_slice(
        &fs::read(Path::new(&pause.sequencer_path).join(".git/ngg-rebase-session.json")).unwrap(),
    )
    .unwrap();
    let result = state["phase"]["Complete"]["head_oid"].as_str().unwrap();
    assert_ne!(result, fixture.plan.head_oid);
    fixture.repository.find_commit(Oid::from_str(result).unwrap()).unwrap();
    fs::remove_file(lock).unwrap();
    let completed = git_engine::continue_rebase_plan(
        fixture.path(),
        session_pause(Path::new(&pause.sequencer_path)),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert_eq!(completed.sequencer_head_oid, result);
    assert_complete(&fixture, &completed, "four\n");
}

fn fail_ref_publication(fixture: &Fixture) -> (RebasePause, PathBuf, Vec<u8>) {
    let pause = fixture.pause();
    let sequencer = Repository::open(&pause.sequencer_path).unwrap();
    stage(&sequencer, "edited.txt", "survives publication failure\n");
    drop(sequencer);
    let branch = fixture.repository.head().unwrap().name().unwrap().to_string();
    let log_path = fixture.repository.path().join("logs").join(branch);
    let log = fs::read(&log_path).unwrap();
    fs::remove_file(&log_path).unwrap();
    fs::create_dir(&log_path).unwrap();
    fs::write(log_path.join("blocker"), "injected ref publication failure").unwrap();
    git_engine::continue_rebase_plan(
        fixture.path(),
        pause.clone(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();
    (pause, log_path, log)
}

#[test]
fn abort_after_a_failed_ref_publication_restores_the_original_checkout() {
    let fixture = Fixture::new();
    let original = fixture.snapshot();
    let (pause, _, _) = fail_ref_publication(&fixture);
    let edited = fixture.directory.path().join("edited.txt");
    let rebased = fs::read_to_string(&edited).unwrap();
    let source = Repository::open(fixture.path()).unwrap();
    stage(&source, "edited.txt", "staged only\n");
    let staged = source.index().unwrap().write_tree().unwrap();
    fs::write(&edited, &rebased).unwrap();

    let refused = git_engine::abort_rebase(fixture.path(), pause.clone()).unwrap_err();

    assert!(matches!(refused, Error::Rebase { detail, .. } if detail.contains("local changes")));
    let source = Repository::open(fixture.path()).unwrap();
    assert_eq!(source.index().unwrap().write_tree().unwrap(), staged);
    stage(&source, "edited.txt", &rebased);

    let recovery = git_engine::abort_rebase(fixture.path(), pause).unwrap();

    assert_eq!(recovery.phase, RebaseRecoveryPhase::Aborted);
    assert_eq!(fixture.snapshot(), original);
    assert!(!edited.exists());
    assert!(Repository::open(fixture.path()).unwrap().statuses(None).unwrap().is_empty());
}

#[test]
fn ref_publication_failure_after_checkout_retries_retained_result() {
    let fixture = Fixture::new();
    let old = fixture.repository.head().unwrap().target().unwrap();
    let (pause, log_path, log) = fail_ref_publication(&fixture);
    assert_eq!(fixture.repository.head().unwrap().target(), Some(old));
    let state: serde_json::Value = serde_json::from_slice(
        &fs::read(Path::new(&pause.sequencer_path).join(".git/ngg-rebase-session.json")).unwrap(),
    )
    .unwrap();
    let head = state["phase"]["Complete"]["head_oid"].as_str().unwrap();
    let repository = Repository::open(fixture.path()).unwrap();
    let result_tree = repository.find_commit(Oid::from_str(head).unwrap()).unwrap().tree_id();
    assert_eq!(repository.index().unwrap().write_tree().unwrap(), result_tree);
    assert_eq!(
        fs::read_to_string(fixture.directory.path().join("edited.txt")).unwrap(),
        "survives publication failure\n"
    );
    fs::remove_dir_all(&log_path).unwrap();
    fs::write(log_path, log).unwrap();
    let completed = git_engine::continue_rebase_plan(
        fixture.path(),
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert_eq!(completed.sequencer_head_oid, head);
    assert_complete(&fixture, &completed, "four\n");
}
