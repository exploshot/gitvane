use std::{fs, path::Path};

use git2::{Oid, Repository, ResetType, Signature, Sort, build::CheckoutBuilder};
use shared_errors::Error;
use shared_types::{CommitMoveDirection, ConsequenceBlocker, DestructiveOperation, HistoryEdit};
use tempfile::TempDir;

const USER_NAME_KEY: &str = "user.name";
const USER_EMAIL_KEY: &str = "user.email";
const LINEAR_MESSAGES: [&str; 5] = ["base", "one", "two", "three", "four"];
const MIN_LINEAR_COMMITS: usize = 5;
const MIN_MERGE_COMMITS: usize = 5;
const MIN_REWRITTEN_DESCENDANTS: usize = 2;
const REWORDED: &str = "reworded two";
const OLDEST_REFUSAL: &str = "already the oldest";
const ROOT_REFUSAL: &str = "root commit";
const NEWEST_REFUSAL: &str = "already the newest";
const UNREACHABLE_REFUSAL: &str = "not reachable";
const HEAD_REF: &str = "HEAD";
const SIGNATURE_NAME: &str = "History fixture";
const SIGNATURE_EMAIL: &str = "history@example.test";
const SIDE_BRANCH: &str = "side";
const SIDE_MESSAGE: &str = "side";
const MERGE_MESSAGE: &str = "merge";
const AFTER_MERGE_MESSAGE: &str = "after-merge";
const DROPPED_COMMITS: usize = 1;
const SINGLE_MATCH: usize = 1;
const SINGLE_PARENT: usize = 1;
const ONE_DISCARDED_COMMIT: usize = 1;
const ONE_BLOCKER: usize = 1;
const NO_BLOCKERS: usize = 0;
const SKIP_TARGET: usize = 1;

struct Fixture {
    directory: TempDir,
    repository: Repository,
}

impl Fixture {
    fn linear() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let repository = Repository::init(directory.path()).unwrap();
        configure_committer(&repository);
        for message in LINEAR_MESSAGES {
            commit(&repository, message);
        }
        Self { directory, repository }
    }

    fn merged() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let repository = Repository::init(directory.path()).unwrap();
        configure_committer(&repository);
        let base = commit(&repository, LINEAR_MESSAGES[0]);
        let first = commit(&repository, LINEAR_MESSAGES[1]);
        let trunk = repository.head().unwrap().name().unwrap().to_string();
        repository.branch(SIDE_BRANCH, &repository.find_commit(base).unwrap(), false).unwrap();
        checkout(&repository, &format!("refs/heads/{SIDE_BRANCH}"), base);
        let side = commit(&repository, SIDE_MESSAGE);
        checkout(&repository, &trunk, first);
        merge(&repository, MERGE_MESSAGE, first, side);
        commit(&repository, AFTER_MERGE_MESSAGE);
        Self { directory, repository }
    }

    fn path(&self) -> &str {
        self.directory.path().to_str().unwrap()
    }

    fn oid_of(&self, message: &str) -> Oid {
        let found: Vec<Oid> = walk(&self.repository)
            .into_iter()
            .filter(|oid| summary(&self.repository, *oid) == message)
            .collect();
        assert_eq!(found.len(), SINGLE_MATCH);
        found[0]
    }

    fn fork_unreachable_commit(&self) -> Oid {
        let trunk = self.repository.head().unwrap().name().unwrap().to_string();
        let tip = self.repository.head().unwrap().peel_to_commit().unwrap().id();
        let root = self.oid_of(LINEAR_MESSAGES[0]);
        self.repository
            .branch(SIDE_BRANCH, &self.repository.find_commit(root).unwrap(), false)
            .unwrap();
        checkout(&self.repository, &format!("refs/heads/{SIDE_BRANCH}"), root);
        let unreachable = commit(&self.repository, SIDE_MESSAGE);
        checkout(&self.repository, &trunk, tip);
        assert!(!walk(&self.repository).contains(&unreachable));
        unreachable
    }
}

fn checkout(repository: &Repository, reference: &str, target: Oid) {
    repository.set_head(reference).unwrap();
    let object = repository.find_commit(target).unwrap().into_object();
    let mut builder = CheckoutBuilder::new();
    builder.force();
    repository.reset(&object, ResetType::Hard, Some(&mut builder)).unwrap();
}

fn commit(repository: &Repository, message: &str) -> Oid {
    let path = format!("{message}.txt");
    fs::write(repository.workdir().unwrap().join(&path), message).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new(&path)).unwrap();
    index.write().unwrap();
    let tree_oid = index.write_tree().unwrap();
    let tree = repository.find_tree(tree_oid).unwrap();
    let parent = repository.head().ok().map(|head| head.peel_to_commit().unwrap());
    let signature = Signature::now(SIGNATURE_NAME, SIGNATURE_EMAIL).unwrap();
    repository
        .commit(
            Some(HEAD_REF),
            &signature,
            &signature,
            message,
            &tree,
            &parent.iter().collect::<Vec<_>>(),
        )
        .unwrap()
}

fn merge(repository: &Repository, message: &str, first: Oid, second: Oid) -> Oid {
    let first_commit = repository.find_commit(first).unwrap();
    let second_commit = repository.find_commit(second).unwrap();
    let mut index = repository.merge_commits(&first_commit, &second_commit, None).unwrap();
    assert!(!index.has_conflicts());
    let tree_oid = index.write_tree_to(repository).unwrap();
    let tree = repository.find_tree(tree_oid).unwrap();
    let signature = Signature::now(SIGNATURE_NAME, SIGNATURE_EMAIL).unwrap();
    let oid = repository
        .commit(
            Some(HEAD_REF),
            &signature,
            &signature,
            message,
            &tree,
            &[&first_commit, &second_commit],
        )
        .unwrap();
    let object = repository.find_commit(oid).unwrap().into_object();
    let mut builder = CheckoutBuilder::new();
    builder.force();
    repository.reset(&object, ResetType::Hard, Some(&mut builder)).unwrap();
    oid
}

fn walk(repository: &Repository) -> Vec<Oid> {
    let mut revwalk = repository.revwalk().unwrap();
    revwalk.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE).unwrap();
    revwalk.push_head().unwrap();
    revwalk.map(|oid| oid.unwrap()).collect()
}

fn summary(repository: &Repository, oid: Oid) -> String {
    repository.find_commit(oid).unwrap().summary().unwrap().unwrap().to_string()
}

fn summaries(repository: &Repository) -> Vec<String> {
    walk(repository).into_iter().map(|oid| summary(repository, oid)).collect()
}

fn descendants_of(repository: &Repository, message: &str) -> Vec<Oid> {
    walk(repository)
        .into_iter()
        .skip_while(|oid| summary(repository, *oid) != message)
        .skip(SKIP_TARGET)
        .collect()
}

fn refusal_detail(error: Error) -> String {
    match error {
        Error::HistoryEditRefused { detail, .. } => detail,
        other => panic!("expected a history edit refusal, got {other:?}"),
    }
}

#[test]
fn reword_replaces_the_message_and_rewrites_descendants() {
    let fixture = Fixture::linear();
    let before = summaries(&fixture.repository);
    assert!(before.len() >= MIN_LINEAR_COMMITS);
    let descendants_before = descendants_of(&fixture.repository, LINEAR_MESSAGES[2]);
    assert!(descendants_before.len() >= MIN_REWRITTEN_DESCENDANTS);

    let execution = git_engine::apply_history_edit(
        fixture.path(),
        &HistoryEdit::Reword {
            commit_oid: fixture.oid_of(LINEAR_MESSAGES[2]).to_string(),
            message: REWORDED.to_string(),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert!(execution.pause.is_none());

    let after = summaries(&fixture.repository);
    assert_eq!(after.len(), before.len());
    assert_eq!(
        after,
        before
            .iter()
            .map(|message| if message == LINEAR_MESSAGES[2] {
                REWORDED.to_string()
            } else {
                message.clone()
            })
            .collect::<Vec<String>>()
    );
    let descendants_after = descendants_of(&fixture.repository, REWORDED);
    assert_eq!(descendants_after.len(), descendants_before.len());
    for (rewritten, original) in descendants_after.iter().zip(descendants_before.iter()) {
        assert_ne!(rewritten, original);
    }
}

#[test]
fn drop_removes_exactly_one_commit_and_preserves_the_rest() {
    let fixture = Fixture::linear();
    let before = summaries(&fixture.repository);
    assert!(before.len() >= MIN_LINEAR_COMMITS);

    git_engine::apply_history_edit(
        fixture.path(),
        &HistoryEdit::Drop { commit_oid: fixture.oid_of(LINEAR_MESSAGES[2]).to_string() },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();

    let after = summaries(&fixture.repository);
    assert_eq!(after.len(), before.len() - DROPPED_COMMITS);
    assert_eq!(
        after,
        before
            .iter()
            .filter(|message| message.as_str() != LINEAR_MESSAGES[2])
            .cloned()
            .collect::<Vec<String>>()
    );
}

#[test]
fn move_older_swaps_the_commit_with_its_preceding_neighbour() {
    let fixture = Fixture::linear();
    let before = summaries(&fixture.repository);
    assert!(before.len() >= MIN_LINEAR_COMMITS);

    git_engine::apply_history_edit(
        fixture.path(),
        &HistoryEdit::Move {
            commit_oid: fixture.oid_of(LINEAR_MESSAGES[3]).to_string(),
            direction: CommitMoveDirection::Older,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();

    let after = summaries(&fixture.repository);
    assert_eq!(after.len(), before.len());
    assert_eq!(
        after,
        vec![
            LINEAR_MESSAGES[0].to_string(),
            LINEAR_MESSAGES[1].to_string(),
            LINEAR_MESSAGES[3].to_string(),
            LINEAR_MESSAGES[2].to_string(),
            LINEAR_MESSAGES[4].to_string(),
        ]
    );
}

#[test]
fn move_newer_swaps_the_commit_with_its_following_neighbour() {
    let fixture = Fixture::linear();
    let before = summaries(&fixture.repository);
    assert!(before.len() >= MIN_LINEAR_COMMITS);

    git_engine::apply_history_edit(
        fixture.path(),
        &HistoryEdit::Move {
            commit_oid: fixture.oid_of(LINEAR_MESSAGES[2]).to_string(),
            direction: CommitMoveDirection::Newer,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();

    let after = summaries(&fixture.repository);
    assert_eq!(after.len(), before.len());
    assert_eq!(
        after,
        vec![
            LINEAR_MESSAGES[0].to_string(),
            LINEAR_MESSAGES[1].to_string(),
            LINEAR_MESSAGES[3].to_string(),
            LINEAR_MESSAGES[2].to_string(),
            LINEAR_MESSAGES[4].to_string(),
        ]
    );
}

#[test]
fn move_older_refuses_the_oldest_commit_and_its_immediate_successor() {
    let fixture = Fixture::linear();
    let before = summaries(&fixture.repository);
    assert!(before.len() >= MIN_LINEAR_COMMITS);

    let root = git_engine::apply_history_edit(
        fixture.path(),
        &HistoryEdit::Move {
            commit_oid: fixture.oid_of(LINEAR_MESSAGES[0]).to_string(),
            direction: CommitMoveDirection::Older,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();
    assert!(refusal_detail(root).contains(OLDEST_REFUSAL));

    let successor = git_engine::apply_history_edit(
        fixture.path(),
        &HistoryEdit::Move {
            commit_oid: fixture.oid_of(LINEAR_MESSAGES[1]).to_string(),
            direction: CommitMoveDirection::Older,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();
    assert!(refusal_detail(successor).contains(ROOT_REFUSAL));
    assert_eq!(summaries(&fixture.repository), before);
}

#[test]
fn move_newer_refuses_the_newest_commit() {
    let fixture = Fixture::linear();
    let before = summaries(&fixture.repository);
    assert!(before.len() >= MIN_LINEAR_COMMITS);

    let error = git_engine::apply_history_edit(
        fixture.path(),
        &HistoryEdit::Move {
            commit_oid: fixture.oid_of(LINEAR_MESSAGES[4]).to_string(),
            direction: CommitMoveDirection::Newer,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();

    assert!(refusal_detail(error).contains(NEWEST_REFUSAL));
    assert_eq!(summaries(&fixture.repository), before);
}

#[test]
fn move_refuses_when_the_neighbour_is_a_merge_commit() {
    let fixture = Fixture::merged();
    let before = summaries(&fixture.repository);
    assert!(before.len() >= MIN_MERGE_COMMITS);
    let merges: Vec<Oid> = walk(&fixture.repository)
        .into_iter()
        .filter(|oid| fixture.repository.find_commit(*oid).unwrap().parent_count() > SINGLE_PARENT)
        .collect();
    assert_eq!(merges.len(), SINGLE_MATCH);

    let error = git_engine::apply_history_edit(
        fixture.path(),
        &HistoryEdit::Move {
            commit_oid: fixture.oid_of(AFTER_MERGE_MESSAGE).to_string(),
            direction: CommitMoveDirection::Older,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();

    assert!(
        matches!(&error, Error::RebaseRangeContainsMerge { merge_oid } if *merge_oid == merges[0].to_string()),
        "expected typed merge refusal, got {error:?}"
    );
    assert_eq!(summaries(&fixture.repository), before);
}

#[test]
fn a_commit_outside_the_rewritable_range_is_refused() {
    let fixture = Fixture::linear();
    let unreachable = fixture.fork_unreachable_commit();
    let before = summaries(&fixture.repository);
    assert!(before.len() >= MIN_LINEAR_COMMITS);

    let error = git_engine::apply_history_edit(
        fixture.path(),
        &HistoryEdit::Drop { commit_oid: unreachable.to_string() },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();

    assert!(refusal_detail(error).contains(UNREACHABLE_REFUSAL));
    assert_eq!(summaries(&fixture.repository), before);
}

#[test]
fn drop_preview_reports_the_single_discarded_commit_without_blockers() {
    let fixture = Fixture::linear();
    let population = summaries(&fixture.repository);
    assert!(population.len() >= MIN_LINEAR_COMMITS);
    let target = fixture.oid_of(LINEAR_MESSAGES[2]);

    let consequence = git_engine::preview_drop_commit(fixture.path(), &target.to_string()).unwrap();

    assert!(matches!(
        consequence.operation,
        DestructiveOperation::DropCommit { ref commit_oid } if commit_oid == &target.to_string()
    ));
    assert_eq!(consequence.discarded_commits.len(), ONE_DISCARDED_COMMIT);
    assert_eq!(consequence.discarded_commits[0].sha, target.to_string());
    assert_eq!(consequence.discarded_commits[0].summary, LINEAR_MESSAGES[2]);
    assert_eq!(consequence.blockers.len(), NO_BLOCKERS);
    assert!(!consequence.truncated);
    assert!(consequence.deleted_refs.is_empty());
    assert!(consequence.discarded_paths.is_empty());
    assert!(consequence.removed_worktree_paths.is_empty());
    assert_eq!(summaries(&fixture.repository), population);
}

#[test]
fn drop_preview_blocks_a_commit_outside_the_rewritable_range() {
    let fixture = Fixture::linear();
    let unreachable = fixture.fork_unreachable_commit();
    let population = summaries(&fixture.repository);
    assert!(population.len() >= MIN_LINEAR_COMMITS);

    let consequence =
        git_engine::preview_drop_commit(fixture.path(), &unreachable.to_string()).unwrap();

    assert_eq!(consequence.discarded_commits.len(), ONE_DISCARDED_COMMIT);
    assert_eq!(consequence.blockers.len(), ONE_BLOCKER);
    assert!(matches!(
        consequence.blockers[0],
        ConsequenceBlocker::CommitOutsideRewritableRange { ref commit_oid }
            if commit_oid == &unreachable.to_string()
    ));
    assert!(!consequence.truncated);
}

#[test]
fn drop_preview_blocks_a_merge_commit_inside_the_rewrite_range() {
    let fixture = Fixture::merged();
    let population = summaries(&fixture.repository);
    assert!(population.len() >= MIN_MERGE_COMMITS);
    let merge_oid = fixture.oid_of(MERGE_MESSAGE);
    let target = fixture.oid_of(LINEAR_MESSAGES[1]);

    let consequence = git_engine::preview_drop_commit(fixture.path(), &target.to_string()).unwrap();

    assert_eq!(consequence.discarded_commits.len(), ONE_DISCARDED_COMMIT);
    assert_eq!(consequence.blockers.len(), ONE_BLOCKER);
    assert!(matches!(
        consequence.blockers[0],
        ConsequenceBlocker::MergeCommitUnsupported { ref commit_oid }
            if commit_oid == &merge_oid.to_string()
    ));
    assert!(!consequence.truncated);
}

fn configure_committer(repository: &Repository) {
    let mut config = repository.config().unwrap();
    config.set_str(USER_NAME_KEY, SIGNATURE_NAME).unwrap();
    config.set_str(USER_EMAIL_KEY, SIGNATURE_EMAIL).unwrap();
}
