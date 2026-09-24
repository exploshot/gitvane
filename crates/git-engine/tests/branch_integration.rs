use std::{
    fs,
    path::{Path, PathBuf},
};

use git2::{build::CheckoutBuilder, Oid, Repository, Signature, WorktreeAddOptions};
use shared_errors::{BranchIntegrationRejection, Error};
use shared_types::{
    BranchIntegrationOperation, BranchIntegrationOutcome, BranchIntegrationRequest,
    ConflictResolution, ConflictResolutionChoice,
};
use tempfile::TempDir;

const MAIN: &str = "refs/heads/main";
const FEATURE: &str = "refs/heads/feature";
const ALTERNATE: &str = "refs/heads/alternate";
const FILE: &str = "file.txt";
const OTHER: &str = "other.txt";
const BASE_CONTENT: &str = "base\n";
const FEATURE_CONTENT: &str = "feature\n";
const MAIN_CONTENT: &str = "main\n";

struct Fixture {
    directory: TempDir,
    path: PathBuf,
    repository: Repository,
    base: Oid,
    feature: Oid,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("fixture directory");
        let path = directory.path().join("repo");
        let repository = Repository::init(&path).expect("initialize repository");
        let mut config = repository.config().expect("config");
        config.set_str("user.name", "Branch integration fixture").expect("name");
        config.set_str("user.email", "integration@example.test").expect("email");
        drop(config);
        let base = commit(&repository, MAIN, &[], &[(FILE, BASE_CONTENT)], "base");
        let feature = commit(&repository, FEATURE, &[base], &[(FILE, FEATURE_CONTENT)], "feature");
        repository.set_head(MAIN).expect("main checkout");
        checkout(&repository);
        Self { directory, path, repository, base, feature }
    }

    fn path(&self) -> &str {
        self.path.to_str().expect("utf8 path")
    }

    fn request(
        &self,
        target: &str,
        target_oid: Oid,
        operation: BranchIntegrationOperation,
    ) -> BranchIntegrationRequest {
        BranchIntegrationRequest {
            source_ref: FEATURE.to_owned(),
            target_ref: target.to_owned(),
            expected_source_oid: self.feature.to_string(),
            expected_target_oid: target_oid.to_string(),
            operation,
        }
    }

    fn advance_main(&self, content: &str) -> Oid {
        let main = commit(
            &self.repository,
            MAIN,
            &[self.base],
            &[(FILE, BASE_CONTENT), (OTHER, content)],
            "main",
        );
        checkout(&self.repository);
        main
    }
}

fn commit(
    repository: &Repository,
    reference: &str,
    parents: &[Oid],
    files: &[(&str, &str)],
    message: &str,
) -> Oid {
    let mut builder = repository.treebuilder(None).expect("tree builder");
    for (path, contents) in files {
        let blob = repository.blob(contents.as_bytes()).expect("blob");
        builder.insert(path, blob, 0o100644).expect("tree entry");
    }
    let tree = repository.find_tree(builder.write().expect("write tree")).expect("tree");
    let parent_commits =
        parents.iter().map(|oid| repository.find_commit(*oid).expect("parent")).collect::<Vec<_>>();
    let signature = Signature::now("Branch integration fixture", "integration@example.test")
        .expect("signature");
    repository
        .commit(
            Some(reference),
            &signature,
            &signature,
            message,
            &tree,
            &parent_commits.iter().collect::<Vec<_>>(),
        )
        .expect("commit")
}

fn checkout(repository: &Repository) {
    let mut options = CheckoutBuilder::new();
    options.force();
    repository.checkout_head(Some(&mut options)).expect("checkout tree");
}

fn tip(repository: &Repository, reference: &str) -> Oid {
    repository.refname_to_id(reference).expect("branch tip")
}

#[test]
fn fast_forward_moves_target_and_records_reflog_undo() {
    let fixture = Fixture::new();
    let preview = git_engine::preview_branch_integration(fixture.path(), FEATURE).expect("preview");
    assert!(preview.candidates.len() >= 2);
    let main = preview
        .candidates
        .iter()
        .find(|candidate| candidate.target_ref == MAIN)
        .expect("main candidate");
    assert!(main.fast_forward);
    assert_eq!(main.source_commit_count, 1);
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &fixture.request(MAIN, fixture.base, BranchIntegrationOperation::FastForward),
    )
    .expect("fast-forward");
    let BranchIntegrationOutcome::Applied {
        previous_oid, result_oid, moved_commits, undo_ref, ..
    } = outcome
    else {
        panic!("expected applied outcome")
    };
    assert_eq!(previous_oid, fixture.base.to_string());
    assert_eq!(result_oid, fixture.feature.to_string());
    assert_eq!(moved_commits, 1);
    assert_eq!(undo_ref, format!("{MAIN}@{{1}}"));
    assert_eq!(tip(&fixture.repository, MAIN), fixture.feature);
    assert_eq!(
        fs::read_to_string(Path::new(fixture.path()).join(FILE)).expect("updated file"),
        FEATURE_CONTENT
    );
}

#[test]
fn merge_creates_two_parent_commit_on_diverged_target() {
    let fixture = Fixture::new();
    let main = fixture.advance_main("other\n");
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &fixture.request(MAIN, main, BranchIntegrationOperation::Merge),
    )
    .expect("merge");
    let BranchIntegrationOutcome::Applied { result_oid, moved_commits, .. } = outcome else {
        panic!("expected applied outcome")
    };
    let result = fixture
        .repository
        .find_commit(Oid::from_str(&result_oid).expect("result oid"))
        .expect("result commit");
    assert_eq!(result.parent_count(), 2);
    assert_eq!(result.parent_id(0).expect("target parent"), main);
    assert_eq!(result.parent_id(1).expect("source parent"), fixture.feature);
    assert_eq!(moved_commits, 1);
    assert_eq!(tip(&fixture.repository, MAIN), result.id());
}

#[test]
fn rebase_replays_source_onto_target_without_touching_target() {
    let fixture = Fixture::new();
    let main = fixture.advance_main("other\n");
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &fixture.request(MAIN, main, BranchIntegrationOperation::Rebase),
    )
    .expect("rebase");
    let BranchIntegrationOutcome::Applied {
        branch_ref,
        previous_oid,
        result_oid,
        moved_commits,
        ..
    } = outcome
    else {
        panic!("expected applied outcome")
    };
    assert_eq!(branch_ref, FEATURE);
    assert_eq!(previous_oid, fixture.feature.to_string());
    assert_eq!(moved_commits, 1);
    assert_eq!(tip(&fixture.repository, MAIN), main);
    assert_eq!(tip(&fixture.repository, FEATURE).to_string(), result_oid);
    assert!(fixture
        .repository
        .graph_descendant_of(tip(&fixture.repository, FEATURE), main)
        .expect("descendant"));
}

#[test]
fn merge_conflict_keeps_index_for_the_existing_conflict_surface() {
    let fixture = Fixture::new();
    let main = commit(
        &fixture.repository,
        MAIN,
        &[fixture.base],
        &[(FILE, MAIN_CONTENT)],
        "main conflict",
    );
    checkout(&fixture.repository);
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &fixture.request(MAIN, main, BranchIntegrationOperation::Merge),
    )
    .expect("conflict outcome");
    let BranchIntegrationOutcome::Conflicted { worktree_path, paths, .. } = outcome else {
        panic!("expected conflict outcome")
    };
    assert_eq!(worktree_path, fixture.path());
    assert_eq!(paths, vec![FILE]);
    assert_eq!(tip(&fixture.repository, MAIN), main);
    let conflicts = git_engine::get_merge_conflicts(fixture.path()).expect("conflict surface");
    assert!(conflicts.len() >= 1);
    assert_eq!(conflicts.len(), paths.len());
}

#[test]
fn rebase_conflict_uses_registered_sequencer_for_resolution() {
    let fixture = Fixture::new();
    let main = commit(
        &fixture.repository,
        MAIN,
        &[fixture.base],
        &[(FILE, MAIN_CONTENT)],
        "main conflict",
    );
    checkout(&fixture.repository);
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &fixture.request(MAIN, main, BranchIntegrationOperation::Rebase),
    )
    .expect("rebase conflict outcome");
    let BranchIntegrationOutcome::Conflicted {
        worktree_path,
        source_worktree_path: Some(source_path),
        paths,
        ..
    } = outcome
    else {
        panic!("expected retained rebase conflict")
    };
    assert!(paths.len() >= 1);
    assert_eq!(paths, vec![FILE]);
    let conflicts =
        git_engine::get_branch_integration_conflicts(fixture.path(), &source_path, &worktree_path)
            .expect("registered conflict read");
    assert_eq!(conflicts.len(), paths.len());
    let forged =
        git_engine::get_branch_integration_conflicts(fixture.path(), &source_path, fixture.path());
    assert!(matches!(forged, Err(Error::Validation { .. })));
    git_engine::resolve_branch_integration_conflicts(
        fixture.path(),
        &source_path,
        &worktree_path,
        &[ConflictResolution { path: FILE.to_owned(), choice: ConflictResolutionChoice::Theirs }],
    )
    .expect("resolve retained conflict");
    assert!(git_engine::get_branch_integration_conflicts(
        fixture.path(),
        &source_path,
        &worktree_path
    )
    .expect("resolved conflict read")
    .is_empty());
}

#[test]
fn dirty_target_and_other_worktree_checkout_are_typed_refusals() {
    let fixture = Fixture::new();
    fs::write(Path::new(fixture.path()).join(FILE), "dirty\n").expect("dirty file");
    let request = fixture.request(MAIN, fixture.base, BranchIntegrationOperation::FastForward);
    let error = git_engine::integrate_branches(fixture.path(), &request)
        .expect_err("dirty target must refuse");
    assert!(matches!(
        error,
        Error::BranchIntegration { reason: BranchIntegrationRejection::DirtyTarget { .. } }
    ));
    assert_eq!(tip(&fixture.repository, MAIN), fixture.base);
    checkout(&fixture.repository);
    commit(&fixture.repository, ALTERNATE, &[fixture.base], &[(FILE, BASE_CONTENT)], "alternate");
    let alternate_path = fixture.directory.path().join("other-worktree");
    let alternate = fixture.repository.find_reference(ALTERNATE).expect("alternate reference");
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(&alternate));
    fixture
        .repository
        .worktree("alternate", &alternate_path, Some(&options))
        .expect("other worktree");
    let request = fixture.request(
        ALTERNATE,
        tip(&fixture.repository, ALTERNATE),
        BranchIntegrationOperation::Merge,
    );
    let error = git_engine::integrate_branches(fixture.path(), &request)
        .expect_err("other checkout must refuse");
    assert!(matches!(
        error,
        Error::BranchIntegration { reason: BranchIntegrationRejection::CheckedOutElsewhere { .. } }
    ));
}

#[test]
fn non_fast_forward_refuses_without_moving_target() {
    let fixture = Fixture::new();
    let main = fixture.advance_main("other\n");
    let request = fixture.request(MAIN, main, BranchIntegrationOperation::FastForward);
    let error = git_engine::integrate_branches(fixture.path(), &request)
        .expect_err("non-fast-forward must refuse");
    assert!(matches!(
        error,
        Error::BranchIntegration { reason: BranchIntegrationRejection::NonFastForward { .. } }
    ));
    assert_eq!(tip(&fixture.repository, MAIN), main);
}

#[test]
fn merge_commit_replay_is_disabled_in_preview_and_typed_at_execution() {
    let fixture = Fixture::new();
    let main = fixture.advance_main("other\n");
    let merged = commit(
        &fixture.repository,
        FEATURE,
        &[fixture.feature, main],
        &[(FILE, FEATURE_CONTENT), (OTHER, "other\n")],
        "source merge",
    );
    let preview = git_engine::preview_branch_integration(fixture.path(), FEATURE).expect("preview");
    let candidate = preview
        .candidates
        .iter()
        .find(|candidate| candidate.target_ref == MAIN)
        .expect("target candidate");
    let expected_reason = BranchIntegrationRejection::MergeCommitReplay.to_string();
    assert_eq!(candidate.rebase_reason.as_deref(), Some(expected_reason.as_str()));
    let request = BranchIntegrationRequest {
        source_ref: FEATURE.to_owned(),
        target_ref: MAIN.to_owned(),
        expected_source_oid: merged.to_string(),
        expected_target_oid: main.to_string(),
        operation: BranchIntegrationOperation::Rebase,
    };
    let error = git_engine::integrate_branches(fixture.path(), &request)
        .expect_err("merge commit rebase must refuse");
    assert!(matches!(
        error,
        Error::BranchIntegration { reason: BranchIntegrationRejection::MergeCommitReplay }
    ));
    assert_eq!(tip(&fixture.repository, FEATURE), merged);
}

#[test]
fn locked_target_refuses_and_restores_the_checkout() {
    let fixture = Fixture::new();
    let lock = fixture.repository.path().join("refs/heads/main.lock");
    fs::write(&lock, "held").expect("lock target branch");
    let request = fixture.request(MAIN, fixture.base, BranchIntegrationOperation::FastForward);
    let error = git_engine::integrate_branches(fixture.path(), &request)
        .expect_err("locked target must refuse");
    assert!(matches!(
        error,
        Error::BranchIntegration { reason: BranchIntegrationRejection::Locked { .. } }
    ));
    assert_eq!(tip(&fixture.repository, MAIN), fixture.base);
    assert_eq!(
        fs::read_to_string(Path::new(fixture.path()).join(FILE)).expect("restored file"),
        BASE_CONTENT
    );
}
