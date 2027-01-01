use crate::common;
use crate::common::local_pull_request_signature as signature;
use test_support::commit_blob_tree;

use std::fs;
use std::path::{Path, PathBuf};

use engine_git::{
    CreateLocalPullRequestOutcome, CreateLocalPullRequestRequest, LocalCheckVerdict,
    LocalMergeGate, LocalMergeRefusal, LocalMergeStrategy, LocalPullRequestId,
    MergeLocalPullRequestOutcome, MergeLocalPullRequestRequest, OpenLocalPullRequestOutcome,
    create_local_pull_request, merge_local_pull_request_on_target_with_rendezvous,
    merge_local_pull_request_with_rendezvous, open_local_pull_request,
};
use git2::{Oid, Repository, WorktreeAddOptions};
use shared_errors::{BranchIntegrationRejection, Error};
use tempfile::TempDir;

const BASE_REF: &str = "refs/heads/main";
const HEAD_REF: &str = "refs/heads/review";
const ROOT_REF: &str = "refs/heads/root";
const FILE_NAME: &str = "fixture.txt";
const STRUCTURAL_FILE_NAME: &str = "sample.rs";
const STRUCTURAL_CORPUS: &str = "tests/fixtures/stack_restack_source/rs_adjacent_functions";
const FILE_MODE: i32 = 0o100644;
const ID: &str = "merge-review";
const TITLE: &str = "Merge review";
const SQUASH_MESSAGE: &str = "Squashed local review";
const CHECK_NAME: &str = "unit-tests";
const WORKTREE_NAME: &str = "target-worktree";
const ROOT_CONTENT: &str = "root\n";
const BASE_CONTENT: &str = "base\n";
const FIRST_CONTENT: &str = "first review commit\n";
const SECOND_CONTENT: &str = "second review commit\n";
const CONFLICT_CONTENT: &str = "conflicting review commit\n";
const DIRTY_CONTENT: &str = "dirty\n";
const USER_NAME: &str = "Desktop User";
const USER_EMAIL: &str = "desktop@example.test";
const HOOK_FILE: &str = "prepare-commit-msg";
const HOOK_SCRIPT: &str = "#!/bin/sh\nexit 1\n";
const SECOND_PR_ID: &str = "second-task";
const THIRD_PR_ID: &str = "third-task";
const SECOND_FILE_NAME: &str = "second.txt";
const THIRD_FILE_NAME: &str = "third.txt";
const SECOND_TASK_CONTENT: &str = "second task\n";
const THIRD_TASK_CONTENT: &str = "third task\n";
const SHORT_BASE_BRANCH: &str = "main";
const WORKTREE_POPULATION_FLOOR: usize = 1;

struct Fixture {
    _directory: TempDir,
    repository: Repository,
    path: PathBuf,
    root: Oid,
    base: Oid,
    head: Oid,
}

impl Fixture {
    fn linear() -> Self {
        Self::new(false)
    }

    fn conflicting() -> Self {
        Self::new(true)
    }

    fn structural() -> Self {
        let directory = tempfile::tempdir().expect("fixture directory");
        let path = directory.path().join("repository");
        let repository = Repository::init(&path).expect("repository");
        test_support::configure_identity(&repository, USER_NAME, USER_EMAIL);
        let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(STRUCTURAL_CORPUS);
        let content = |side: &str| {
            fs::read_to_string(source.join(format!("{side}.rs"))).expect("structural corpus")
        };
        let root = commit_named(
            &repository,
            Some(ROOT_REF),
            &[],
            STRUCTURAL_FILE_NAME,
            &content("base"),
            "root",
        );
        let base = commit_named(
            &repository,
            Some(BASE_REF),
            &[root],
            STRUCTURAL_FILE_NAME,
            &content("ours"),
            "base",
        );
        let head = commit_named(
            &repository,
            Some(HEAD_REF),
            &[root],
            STRUCTURAL_FILE_NAME,
            &content("theirs"),
            "review",
        );
        repository.set_head(HEAD_REF).expect("head");
        let fixture = Self { _directory: directory, repository, path, root, base, head };
        fixture.create_pull_request();
        fixture
    }

    fn new(conflicting: bool) -> Self {
        let directory = tempfile::tempdir().expect("fixture directory");
        let path = directory.path().join("repository");
        let repository = Repository::init(&path).expect("repository");
        test_support::configure_identity(&repository, USER_NAME, USER_EMAIL);
        let root = commit(&repository, Some(ROOT_REF), &[], ROOT_CONTENT, "root");
        let base = commit(&repository, Some(BASE_REF), &[root], BASE_CONTENT, "base");
        let head_parent = if conflicting { root } else { base };
        let first = commit(
            &repository,
            Some(HEAD_REF),
            &[head_parent],
            if conflicting { CONFLICT_CONTENT } else { FIRST_CONTENT },
            "review one",
        );
        let head = commit(
            &repository,
            Some(HEAD_REF),
            &[first],
            if conflicting { CONFLICT_CONTENT } else { SECOND_CONTENT },
            "review two",
        );
        repository.set_head(HEAD_REF).expect("head");
        let fixture = Self { _directory: directory, repository, path, root, base, head };
        fixture.create_pull_request();
        fixture
    }

    fn path(&self) -> &str {
        self.path.to_str().expect("utf8 fixture path")
    }

    fn id(&self) -> LocalPullRequestId {
        LocalPullRequestId::parse(ID).expect("canonical id")
    }

    fn create_pull_request(&self) {
        let request = CreateLocalPullRequestRequest {
            id: self.id(),
            title: TITLE.to_owned(),
            base: self.base.to_string(),
            head: self.head.to_string(),
        };
        let outcome = create_local_pull_request(
            self.path(),
            &request,
            engine_git::GitEnvironmentPolicy::ScrubInherited,
        )
        .expect("create local pr");
        assert!(matches!(outcome, CreateLocalPullRequestOutcome::Created(_)));
    }

    fn independent_pull_request(
        &self,
        id: &str,
        file_name: &str,
        content: &str,
    ) -> MergeLocalPullRequestRequest {
        let parent = self.repository.find_commit(self.base).expect("task base");
        let parent_tree = parent.tree().expect("base tree");
        let blob = self.repository.blob(content.as_bytes()).expect("task blob");
        let mut builder = self.repository.treebuilder(Some(&parent_tree)).expect("task tree");
        builder.insert(file_name, blob, FILE_MODE).expect("task file");
        let tree_oid = builder.write().expect("write task tree");
        let tree = self.repository.find_tree(tree_oid).expect("task tree");
        let head = self
            .repository
            .commit(None, &signature(), &signature(), id, &tree, &[&parent])
            .expect("task commit");
        let pull_request_id = LocalPullRequestId::parse(id).expect("task id");
        let request = CreateLocalPullRequestRequest {
            id: pull_request_id.clone(),
            title: id.to_owned(),
            base: self.base.to_string(),
            head: head.to_string(),
        };
        assert!(matches!(
            create_local_pull_request(
                self.path(),
                &request,
                engine_git::GitEnvironmentPolicy::ScrubInherited,
            )
            .expect("task pull request"),
            CreateLocalPullRequestOutcome::Created(_)
        ));
        MergeLocalPullRequestRequest {
            id: pull_request_id,
            strategy: LocalMergeStrategy::Merge,
            expected_head_oid: head.to_string(),
            expected_base_oid: self.base.to_string(),
            target_branch: BASE_REF.to_owned(),
            squash_message: None,
        }
    }

    fn request(&self, strategy: LocalMergeStrategy) -> MergeLocalPullRequestRequest {
        MergeLocalPullRequestRequest {
            id: self.id(),
            strategy,
            expected_head_oid: self.head.to_string(),
            expected_base_oid: self.base.to_string(),
            target_branch: BASE_REF.to_owned(),
            squash_message: None,
        }
    }

    fn revision_oid(&self) -> String {
        match open_local_pull_request(self.path(), &self.id()).expect("open local pr") {
            OpenLocalPullRequestOutcome::Found(record) => record.revision_oid,
            outcome => panic!("unexpected open outcome: {outcome:?}"),
        }
    }

    fn target_oid(&self) -> Oid {
        self.repository.refname_to_id(BASE_REF).expect("target oid")
    }

    fn linked_target_worktree(&self) -> PathBuf {
        let path = self._directory.path().join(WORKTREE_NAME);
        let reference = self.repository.find_reference(BASE_REF).expect("target ref");
        let mut options = WorktreeAddOptions::new();
        options.reference(Some(&reference));
        self.repository.worktree(WORKTREE_NAME, &path, Some(&options)).expect("linked worktree");
        path
    }
}

fn commit(
    repository: &Repository,
    reference: Option<&str>,
    parents: &[Oid],
    content: &str,
    message: &str,
) -> Oid {
    commit_named(repository, reference, parents, FILE_NAME, content, message)
}

fn commit_named(
    repository: &Repository,
    reference: Option<&str>,
    parents: &[Oid],
    path: &str,
    content: &str,
    message: &str,
) -> Oid {
    commit_blob_tree(repository, reference, parents, &[(path, content)], message, &signature())
}

#[test]
fn desktop_merge_resolves_independent_functions_only_when_enabled() {
    common::configure_real_structural_helper();
    let fixture = Fixture::structural();
    let before_index = fixture.repository.index().expect("index").write_tree().expect("tree");
    let expected = fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(STRUCTURAL_CORPUS).join("expected.rs"),
    )
    .expect("expected merge");
    let oid = merged_oid(
        merge_local_pull_request_with_rendezvous(
            fixture.path(),
            &fixture.request(LocalMergeStrategy::Merge),
            &green_gate(),
            engine_git::GitEnvironmentPolicy::ScrubInherited,
            || Ok(0),
            engine_git::StructuralPolicy::Enabled,
        )
        .expect("desktop merge"),
    );
    let commit = fixture.repository.find_commit(oid).expect("merged commit");
    let tree = commit.tree().expect("merged tree");
    let entry = tree.get_name(STRUCTURAL_FILE_NAME).expect("merged path");
    let blob = fixture.repository.find_blob(entry.id()).expect("merged blob");
    assert_eq!(blob.content(), expected);
    assert_eq!(
        fixture.repository.index().expect("index").write_tree().expect("tree"),
        before_index
    );
    assert!(!fixture.path.join(STRUCTURAL_FILE_NAME).exists());

    let disabled = Fixture::structural();
    let target = disabled.target_oid();
    let reason = refused(
        merge_local_pull_request_with_rendezvous(
            disabled.path(),
            &disabled.request(LocalMergeStrategy::Merge),
            &green_gate(),
            engine_git::GitEnvironmentPolicy::ScrubInherited,
            || Ok(0),
            engine_git::StructuralPolicy::Disabled,
        )
        .expect("stock conflict"),
    );
    assert!(matches!(reason, LocalMergeRefusal::Conflicts { .. }));
    assert_eq!(disabled.target_oid(), target);
}

#[cfg(unix)]
#[test]
fn structurally_resolved_desktop_merge_respects_rejecting_commit_hook() {
    let fixture = Fixture::structural();
    let hooks = fixture._directory.path().join("hooks");
    fs::create_dir(&hooks).expect("hooks directory");
    let hook = hooks.join(HOOK_FILE);
    common::script_fixture::write_executable(&hook, HOOK_SCRIPT);
    fixture
        .repository
        .config()
        .expect("config")
        .set_str("core.hooksPath", hooks.to_str().expect("hooks path"))
        .expect("hooks configuration");
    let target = fixture.target_oid();
    let revision = fixture.revision_oid();
    let result = merge_local_pull_request_with_rendezvous(
        fixture.path(),
        &fixture.request(LocalMergeStrategy::Merge),
        &green_gate(),
        engine_git::GitEnvironmentPolicy::ScrubInherited,
        || Ok(0),
        engine_git::StructuralPolicy::Enabled,
    );
    assert!(result.is_err(), "rejecting hook must stop the merge: {result:?}");
    assert_unchanged(&fixture, target, &revision);
}

#[cfg(unix)]
#[test]
fn merge_hooks_see_the_merged_files_and_the_configuration_stays() {
    const HOOK: &str = "#!/bin/sh\ngit add -u && cat fixture.txt >> \"$(dirname \"$0\")/seen\"\n";
    // Both strategies run the pre-commit hook, not pre-merge-commit: see
    // HookPolicy in local_pull_request_merge.rs.
    for (strategy, name) in
        [(LocalMergeStrategy::Merge, "merge"), (LocalMergeStrategy::Squash, "squash")]
    {
        let fixture = Fixture::linear();
        let target = fixture.linked_target_worktree();
        let hooks = target.join("hooks");
        fs::create_dir(&hooks).expect("hooks directory");
        fs::write(fixture.repository.path().join("info/exclude"), "hooks\n").expect("exclude");
        common::script_fixture::write_executable(&hooks.join("pre-commit"), HOOK);
        fixture
            .repository
            .config()
            .expect("config")
            .set_str("core.hooksPath", "hooks")
            .expect("hooks configuration");
        let config = fixture.repository.path().join("config");
        let before = fs::read(&config).expect("configuration");
        let request = fixture.request(strategy);
        let oid = merged_oid(
            merge_local_pull_request_with_rendezvous(
                fixture.path(),
                &request,
                &green_gate(),
                engine_git::GitEnvironmentPolicy::ScrubInherited,
                || Ok(0),
                engine_git::StructuralPolicy::Disabled,
            )
            .expect("merge"),
        );
        assert_eq!(fs::read(&config).expect("configuration"), before, "{name}");
        let seen = fs::read_to_string(hooks.join("seen")).expect("the hook ran");
        let head = fixture.repository.find_commit(fixture.head).expect("head");
        let merged = fixture.repository.find_commit(oid).expect("merge commit");
        assert_eq!(seen, SECOND_CONTENT, "{name}");
        assert_eq!(merged.tree_id(), head.tree_id(), "{name}");
    }
}

fn green_gate() -> LocalMergeGate {
    LocalMergeGate { checks: LocalCheckVerdict::Green }
}

fn assert_unchanged(fixture: &Fixture, target: Oid, revision: &str) {
    assert_eq!(fixture.target_oid(), target);
    assert_eq!(fixture.revision_oid(), revision);
}

fn refused(outcome: MergeLocalPullRequestOutcome) -> LocalMergeRefusal {
    match outcome {
        MergeLocalPullRequestOutcome::Refused(reason) => reason,
        outcome => panic!("unexpected merge outcome: {outcome:?}"),
    }
}

fn merged_oid(outcome: MergeLocalPullRequestOutcome) -> Oid {
    match outcome {
        MergeLocalPullRequestOutcome::Merged { merge_oid, target_branch } => {
            assert_eq!(target_branch, BASE_REF);
            Oid::from_str(&merge_oid).expect("merge oid")
        }
        outcome => panic!("unexpected merge outcome: {outcome:?}"),
    }
}

#[test]
fn short_target_merges_a_non_checked_out_local_branch() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::linear();
    let worktrees = engine_git::list_worktrees(fixture.path())?;
    assert!(worktrees.len() >= WORKTREE_POPULATION_FLOOR);
    assert!(worktrees.iter().all(|tree| tree.branch_name.as_deref() != Some(SHORT_BASE_BRANCH)));
    let mut request = fixture.request(LocalMergeStrategy::Merge);
    request.target_branch = SHORT_BASE_BRANCH.to_owned();
    let oid = merged_oid(merge_local_pull_request_on_target_with_rendezvous(
        fixture.path(),
        &request,
        &fixture.base.to_string(),
        &green_gate(),
        engine_git::GitEnvironmentPolicy::ScrubInherited,
        || Ok(0),
        engine_git::StructuralPolicy::Disabled,
    )?);
    assert_eq!(fixture.target_oid(), oid);
    assert_eq!(fixture.repository.head()?.name()?, HEAD_REF);
    assert_eq!(fixture.repository.refname_to_id(HEAD_REF)?, fixture.head);
    let OpenLocalPullRequestOutcome::Found(record) =
        open_local_pull_request(fixture.path(), &fixture.id())?
    else {
        return Err("merged local PR is missing".into());
    };
    assert_eq!(record.state, engine_git::LocalPullRequestState::Merged);
    assert_eq!(record.merge_oid, Some(oid.to_string()));
    Ok(())
}

#[test]
fn short_target_preserves_dirty_linked_worktree_refusal() -> Result<(), Box<dyn std::error::Error>>
{
    let fixture = Fixture::linear();
    let worktree = fixture.linked_target_worktree();
    fs::write(worktree.join(FILE_NAME), DIRTY_CONTENT)?;
    let revision = fixture.revision_oid();
    let mut request = fixture.request(LocalMergeStrategy::Merge);
    request.target_branch = SHORT_BASE_BRANCH.to_owned();
    let outcome = merge_local_pull_request_with_rendezvous(
        fixture.path(),
        &request,
        &green_gate(),
        engine_git::GitEnvironmentPolicy::ScrubInherited,
        || Ok(0),
        engine_git::StructuralPolicy::Disabled,
    );
    assert_dirty_target(outcome);
    assert_unchanged(&fixture, fixture.base, &revision);
    assert_eq!(fs::read_to_string(worktree.join(FILE_NAME))?, DIRTY_CONTENT);
    Ok(())
}

#[test]
fn independent_task_pull_requests_merge_in_order_after_partial_delivery_retry() {
    let fixture = Fixture::linear();
    let second =
        fixture.independent_pull_request(SECOND_PR_ID, SECOND_FILE_NAME, SECOND_TASK_CONTENT);
    let third = fixture.independent_pull_request(THIRD_PR_ID, THIRD_FILE_NAME, THIRD_TASK_CONTENT);
    let first_merge = merged_oid(
        merge_local_pull_request_with_rendezvous(
            fixture.path(),
            &fixture.request(LocalMergeStrategy::Merge),
            &green_gate(),
            engine_git::GitEnvironmentPolicy::ScrubInherited,
            || Ok(0),
            engine_git::StructuralPolicy::Enabled,
        )
        .expect("merge first task"),
    );
    let stale = refused(
        merge_local_pull_request_on_target_with_rendezvous(
            fixture.path(),
            &second,
            &fixture.base.to_string(),
            &green_gate(),
            engine_git::GitEnvironmentPolicy::ScrubInherited,
            || Ok(0),
            engine_git::StructuralPolicy::Enabled,
        )
        .expect("stale target refusal"),
    );
    assert!(matches!(stale, LocalMergeRefusal::TargetMoved { .. }));
    let red_gate =
        LocalMergeGate { checks: LocalCheckVerdict::Red { failed: vec![CHECK_NAME.to_owned()] } };
    let refused_second = refused(
        merge_local_pull_request_on_target_with_rendezvous(
            fixture.path(),
            &second,
            &first_merge.to_string(),
            &red_gate,
            engine_git::GitEnvironmentPolicy::ScrubInherited,
            || Ok(0),
            engine_git::StructuralPolicy::Enabled,
        )
        .expect("failed second gate"),
    );
    assert!(matches!(refused_second, LocalMergeRefusal::ChecksRed { .. }));
    assert_eq!(fixture.target_oid(), first_merge);
    let second_merge = merged_oid(
        merge_local_pull_request_on_target_with_rendezvous(
            fixture.path(),
            &second,
            &first_merge.to_string(),
            &green_gate(),
            engine_git::GitEnvironmentPolicy::ScrubInherited,
            || Ok(0),
            engine_git::StructuralPolicy::Enabled,
        )
        .expect("retry second task"),
    );
    let third_merge = merged_oid(
        merge_local_pull_request_on_target_with_rendezvous(
            fixture.path(),
            &third,
            &second_merge.to_string(),
            &green_gate(),
            engine_git::GitEnvironmentPolicy::ScrubInherited,
            || Ok(0),
            engine_git::StructuralPolicy::Enabled,
        )
        .expect("merge third task"),
    );
    assert_eq!(fixture.target_oid(), third_merge);
    let merged = fixture.repository.find_commit(third_merge).expect("delivered commit");
    assert_eq!(merged.parent_id(0).expect("target parent"), second_merge);
    let tree = merged.tree().expect("delivered tree");
    assert!(tree.len() >= 3);
    for (file_name, expected) in [
        (FILE_NAME, SECOND_CONTENT),
        (SECOND_FILE_NAME, SECOND_TASK_CONTENT),
        (THIRD_FILE_NAME, THIRD_TASK_CONTENT),
    ] {
        let entry = tree.get_name(file_name).expect("delivered file");
        let content = fixture.repository.find_blob(entry.id()).expect("delivered blob");
        assert_eq!(content.content(), expected.as_bytes());
    }
}

#[test]
fn merge_commit_has_two_parents_and_moves_the_target_branch() {
    let fixture = Fixture::linear();
    let outcome = merge_local_pull_request_with_rendezvous(
        fixture.path(),
        &fixture.request(LocalMergeStrategy::Merge),
        &green_gate(),
        engine_git::GitEnvironmentPolicy::ScrubInherited,
        || Ok(0),
        engine_git::StructuralPolicy::Enabled,
    )
    .expect("merge");
    let oid = merged_oid(outcome);
    let commit = fixture.repository.find_commit(oid).expect("merge commit");
    assert_eq!(commit.parent_count(), 2);
    assert_eq!(commit.parent_id(0).expect("base parent"), fixture.base);
    assert_eq!(commit.parent_id(1).expect("head parent"), fixture.head);
    assert_eq!(fixture.target_oid(), oid);
    assert_eq!(commit.summary().ok().flatten(), Some("Merge local pull request: Merge review"));
    match open_local_pull_request(fixture.path(), &fixture.id()).expect("open merged pr") {
        OpenLocalPullRequestOutcome::Found(record) => {
            assert_eq!(record.state, engine_git::LocalPullRequestState::Merged);
            assert_eq!(record.merge_oid, Some(oid.to_string()));
        }
        outcome => panic!("unexpected open outcome: {outcome:?}"),
    }
}

#[test]
fn squash_creates_one_commit_with_requested_message_and_pr_tree() {
    let fixture = Fixture::linear();
    let mut request = fixture.request(LocalMergeStrategy::Squash);
    request.squash_message = Some(SQUASH_MESSAGE.to_owned());
    let oid = merged_oid(
        merge_local_pull_request_with_rendezvous(
            fixture.path(),
            &request,
            &green_gate(),
            engine_git::GitEnvironmentPolicy::ScrubInherited,
            || Ok(0),
            engine_git::StructuralPolicy::Enabled,
        )
        .expect("squash"),
    );
    let commit = fixture.repository.find_commit(oid).expect("squash commit");
    assert_eq!(commit.parent_count(), 1);
    assert_eq!(commit.message().expect("squash message"), format!("{SQUASH_MESSAGE}\n"));
    let head = fixture.repository.find_commit(fixture.head).expect("head");
    assert_eq!(commit.tree_id(), head.tree_id());
}

fn leftover_detached_worktree(fixture: &Fixture) -> PathBuf {
    let path = fixture._directory.path().join("leftover-merge-worktree");
    let status = test_support::git_command(fixture.path())
        .args(["worktree", "add", "--detach", "--"])
        .arg(&path)
        .arg(fixture.base.to_string())
        .status()
        .expect("spawn git worktree add");
    assert!(status.success());
    path
}

fn commit_in_leftover_worktree(path: &Path, reflog_action: Option<&str>) -> Oid {
    fs::write(path.join(FILE_NAME), "stray squash output\n").expect("write stray content");
    let mut command = test_support::git_command(path);
    if let Some(action) = reflog_action {
        command.env("GIT_REFLOG_ACTION", action);
    }
    command.args(["commit", "--allow-empty", "-am", "stray squash output"]);
    assert!(command.status().expect("spawn git commit").success());
    Repository::open(path)
        .expect("open leftover worktree")
        .head()
        .expect("leftover worktree head")
        .peel_to_commit()
        .expect("leftover worktree head commit")
        .id()
}

#[test]
fn leftover_merge_worktree_commit_with_own_reflog_action_is_not_own_commit() {
    let fixture = Fixture::linear();
    let worktree_path = leftover_detached_worktree(&fixture);
    let oid = commit_in_leftover_worktree(&worktree_path, Some("gitvane-local-merge-worktree"));
    let is_own =
        engine_git::is_own_commit(fixture.path(), &oid.to_string()).expect("is_own_commit");
    assert!(!is_own, "a surviving temporary merge worktree must never vouch for its own commit");
}

#[test]
fn leftover_merge_worktree_commit_with_default_reflog_action_is_own_commit() {
    let fixture = Fixture::linear();
    let worktree_path = leftover_detached_worktree(&fixture);
    let oid = commit_in_leftover_worktree(&worktree_path, None);
    let is_own =
        engine_git::is_own_commit(fixture.path(), &oid.to_string()).expect("is_own_commit");
    assert!(is_own, "a plain git commit reflog message must still be recognised as made here");
}

#[test]
fn red_checks_refuse_without_moving_refs() {
    let fixture = Fixture::linear();
    let target = fixture.target_oid();
    let revision = fixture.revision_oid();
    let gate =
        LocalMergeGate { checks: LocalCheckVerdict::Red { failed: vec![CHECK_NAME.to_owned()] } };
    let reason = refused(
        merge_local_pull_request_with_rendezvous(
            fixture.path(),
            &fixture.request(LocalMergeStrategy::Merge),
            &gate,
            engine_git::GitEnvironmentPolicy::ScrubInherited,
            || Ok(0),
            engine_git::StructuralPolicy::Enabled,
        )
        .expect("refusal"),
    );
    assert!(matches!(reason, LocalMergeRefusal::ChecksRed { .. }));
    assert_unchanged(&fixture, target, &revision);
}

#[test]
fn merged_pull_request_refuses_a_second_merge_without_moving_refs() {
    let fixture = Fixture::linear();
    let request = fixture.request(LocalMergeStrategy::Merge);
    merged_oid(
        merge_local_pull_request_with_rendezvous(
            fixture.path(),
            &request,
            &green_gate(),
            engine_git::GitEnvironmentPolicy::ScrubInherited,
            || Ok(0),
            engine_git::StructuralPolicy::Enabled,
        )
        .expect("merge"),
    );
    let target = fixture.target_oid();
    let revision = fixture.revision_oid();
    let reason = refused(
        merge_local_pull_request_with_rendezvous(
            fixture.path(),
            &request,
            &green_gate(),
            engine_git::GitEnvironmentPolicy::ScrubInherited,
            || Ok(0),
            engine_git::StructuralPolicy::Enabled,
        )
        .expect("refusal"),
    );
    assert_eq!(reason, LocalMergeRefusal::NotOpen);
    assert_unchanged(&fixture, target, &revision);
}

#[test]
fn moved_target_branch_refuses_without_moving_metadata() {
    let fixture = Fixture::linear();
    fixture.repository.reference(BASE_REF, fixture.root, true, "move target").expect("move target");
    let target = fixture.target_oid();
    let revision = fixture.revision_oid();
    let reason = refused(
        merge_local_pull_request_with_rendezvous(
            fixture.path(),
            &fixture.request(LocalMergeStrategy::Merge),
            &green_gate(),
            engine_git::GitEnvironmentPolicy::ScrubInherited,
            || Ok(0),
            engine_git::StructuralPolicy::Enabled,
        )
        .expect("refusal"),
    );
    assert!(matches!(reason, LocalMergeRefusal::TargetMoved { .. }));
    assert_unchanged(&fixture, target, &revision);
}

#[test]
fn conflict_reports_bounded_paths_without_moving_refs() {
    let fixture = Fixture::conflicting();
    let target = fixture.target_oid();
    let revision = fixture.revision_oid();
    let reason = refused(
        merge_local_pull_request_with_rendezvous(
            fixture.path(),
            &fixture.request(LocalMergeStrategy::Merge),
            &green_gate(),
            engine_git::GitEnvironmentPolicy::ScrubInherited,
            || Ok(0),
            engine_git::StructuralPolicy::Enabled,
        )
        .expect("refusal"),
    );
    match reason {
        LocalMergeRefusal::Conflicts { paths, truncated } => {
            assert!(!paths.is_empty(), "conflict fixture must produce paths");
            assert_eq!(paths, vec![FILE_NAME.to_owned()]);
            assert!(!truncated);
        }
        reason => panic!("unexpected refusal: {reason:?}"),
    }
    assert_unchanged(&fixture, target, &revision);
}

#[test]
fn dirty_checked_out_target_refuses_naming_the_file_and_moves_nothing() {
    let fixture = Fixture::linear();
    let worktree = fixture.linked_target_worktree();
    fs::write(worktree.join(FILE_NAME), DIRTY_CONTENT).expect("dirty worktree");
    let target = fixture.target_oid();
    let revision = fixture.revision_oid();
    let outcome = merge_local_pull_request_with_rendezvous(
        fixture.path(),
        &fixture.request(LocalMergeStrategy::Merge),
        &green_gate(),
        engine_git::GitEnvironmentPolicy::ScrubInherited,
        || Ok(0),
        engine_git::StructuralPolicy::Enabled,
    );
    assert_dirty_target(outcome);
    assert_unchanged(&fixture, target, &revision);
    assert_eq!(fs::read_to_string(worktree.join(FILE_NAME)).expect("local edit"), DIRTY_CONTENT);
}

#[test]
fn checked_out_target_is_left_at_the_merged_commit() {
    let fixture = Fixture::linear();
    let worktree = fixture.linked_target_worktree();
    let merge = merged_oid(
        merge_local_pull_request_with_rendezvous(
            fixture.path(),
            &fixture.request(LocalMergeStrategy::Merge),
            &green_gate(),
            engine_git::GitEnvironmentPolicy::ScrubInherited,
            || Ok(0),
            engine_git::StructuralPolicy::Enabled,
        )
        .expect("merge into checked out branch"),
    );
    assert_eq!(fs::read_to_string(worktree.join(FILE_NAME)).expect("merged"), SECOND_CONTENT);
    let checkout = Repository::open(&worktree).expect("target worktree");
    assert_eq!(checkout.head().expect("head").target(), Some(merge));
    assert!(checkout.statuses(None).expect("status").is_empty());
}

#[test]
fn unrelated_local_changes_survive_a_merge_into_a_checked_out_target() {
    let fixture = Fixture::linear();
    let worktree = fixture.linked_target_worktree();
    fs::write(worktree.join(SECOND_FILE_NAME), DIRTY_CONTENT).expect("staged file");
    fs::write(worktree.join(THIRD_FILE_NAME), DIRTY_CONTENT).expect("untracked file");
    let checkout = Repository::open(&worktree).expect("target worktree");
    let mut index = checkout.index().expect("index");
    index.add_path(Path::new(SECOND_FILE_NAME)).expect("stage");
    index.write().expect("write index");
    merged_oid(
        merge_local_pull_request_with_rendezvous(
            fixture.path(),
            &fixture.request(LocalMergeStrategy::Merge),
            &green_gate(),
            engine_git::GitEnvironmentPolicy::ScrubInherited,
            || Ok(0),
            engine_git::StructuralPolicy::Enabled,
        )
        .expect("merge beside local changes"),
    );
    assert_eq!(fs::read_to_string(worktree.join(FILE_NAME)).expect("merged"), SECOND_CONTENT);
    let checkout = Repository::open(&worktree).expect("target worktree");
    let status = |name| checkout.status_file(Path::new(name)).expect("status");
    assert_eq!(status(SECOND_FILE_NAME), git2::Status::INDEX_NEW);
    assert_eq!(status(THIRD_FILE_NAME), git2::Status::WT_NEW);
}

fn assert_dirty_target(outcome: Result<MergeLocalPullRequestOutcome, Error>) {
    match outcome {
        Err(Error::BranchIntegration {
            reason: BranchIntegrationRejection::DirtyTarget { paths, omitted },
        }) => {
            assert_eq!(paths, vec![FILE_NAME.to_owned()]);
            assert_eq!(omitted, 0);
        }
        outcome => panic!("unexpected merge outcome: {outcome:?}"),
    }
}
