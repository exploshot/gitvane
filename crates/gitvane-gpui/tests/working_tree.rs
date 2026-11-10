use std::path::PathBuf;

use gitvane_gpui::model::{
    CommitMoment, ComposerField, ComposerModel, ComposerRefusal, DiffModel, WorkingEffect,
    WorkingGroup, WorkingItem, WorkingStatus, WorkingTreeModel,
};
use shared_errors::Error;
use shared_types::{
    CommitIdentity, DiffFile, DiffFileStatus, DiffHunk, DiffTarget, HunkLineSelection,
    HunkSelection, RepositoryStatus, RepositoryUnavailableReason, StatusEntry, WorkingTreeStatus,
};
use workspace_runtime::mutations::MutationOperation;

const MOMENT: CommitMoment = CommitMoment { timestamp: 1_700_000_000, offset_minutes: 60 };
const HUNK_ID: &str = "hunk-1";

fn entry(path: &str, index: WorkingTreeStatus, worktree: WorkingTreeStatus) -> StatusEntry {
    StatusEntry {
        path: path.to_owned(),
        orig_path: None,
        index_status: index,
        worktree_status: worktree,
    }
}

fn status(entries: Vec<StatusEntry>) -> RepositoryStatus {
    RepositoryStatus {
        head: Some("main".to_owned()),
        head_sha: None,
        detached: false,
        merge_state: None,
        entries,
    }
}

fn identity() -> CommitIdentity {
    CommitIdentity { name: "Ada".to_owned(), email: "ada@example.com".to_owned() }
}

fn loaded(entries: Vec<StatusEntry>) -> WorkingTreeModel {
    let mut model = WorkingTreeModel::default();
    let generation = model.begin();
    assert!(matches!(model.apply(generation, Ok(status(entries))), WorkingEffect::Applied));
    model
}

#[test]
fn rows_group_into_conflicted_staged_and_unstaged() {
    let model = loaded(vec![
        entry("a.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Modified),
        entry("b.rs", WorkingTreeStatus::Added, WorkingTreeStatus::Unmodified),
        entry("c.rs", WorkingTreeStatus::Modified, WorkingTreeStatus::Modified),
        entry("d.rs", WorkingTreeStatus::Conflicted, WorkingTreeStatus::Conflicted),
        entry("e.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Untracked),
    ]);
    let groups = model
        .items()
        .iter()
        .filter_map(|item| match item {
            WorkingItem::Header { group, count } => Some((*group, *count)),
            WorkingItem::File(_) => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        groups,
        vec![(WorkingGroup::Conflicted, 1), (WorkingGroup::Staged, 2), (WorkingGroup::Unstaged, 3)]
    );
    assert_eq!(model.staged_count(), 2);
    assert!(!model.is_empty());
}

#[test]
fn group_targets_pick_the_matching_diff_side() {
    assert!(matches!(WorkingGroup::Staged.diff_target(), DiffTarget::IndexToHead));
    assert!(matches!(WorkingGroup::Unstaged.diff_target(), DiffTarget::WorkdirToIndex));
    assert_eq!(WorkingGroup::Conflicted.action_label(), None);
    assert_ne!(WorkingGroup::Staged.action_label(), WorkingGroup::Unstaged.action_label());
}

#[test]
fn selection_follows_the_row_group() {
    let mut model =
        loaded(vec![entry("c.rs", WorkingTreeStatus::Modified, WorkingTreeStatus::Modified)]);
    let index = model
        .items()
        .iter()
        .filter_map(|item| match item {
            WorkingItem::File(index) => Some(*index),
            WorkingItem::Header { .. } => None,
        })
        .last();
    let index = index.expect("two file rows");
    let row = model.select(index).expect("row");
    assert_eq!(row.group, WorkingGroup::Unstaged);
    assert!(model.is_selected(index));
    assert_eq!(model.selected_group(), Some(WorkingGroup::Unstaged));
}

#[test]
fn stale_status_is_dropped() {
    let mut model = WorkingTreeModel::default();
    let first = model.begin();
    let second = model.begin();
    assert!(matches!(model.apply(first, Ok(status(Vec::new()))), WorkingEffect::Stale));
    assert!(matches!(model.apply(second, Ok(status(Vec::new()))), WorkingEffect::Applied));
    assert!(model.is_empty());
}

#[test]
fn vanished_repository_is_a_typed_unavailable_state() {
    let mut model =
        loaded(vec![entry("a.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Modified)]);
    let generation = model.begin();
    let outcome = Err(Error::RepositoryNotFound { path: PathBuf::from("/gone") });
    assert!(matches!(model.apply(generation, outcome), WorkingEffect::Unavailable));
    assert_eq!(model.status(), WorkingStatus::Unavailable(RepositoryUnavailableReason::Missing));
    assert!(model.items().is_empty());
}

#[test]
fn invalid_repository_is_unavailable_and_other_errors_fail() {
    let mut model = WorkingTreeModel::default();
    let generation = model.begin();
    let invalid = Err(Error::Validation { reason: "bad".to_owned() });
    assert!(matches!(model.apply(generation, invalid), WorkingEffect::Unavailable));
    assert_eq!(
        model.status(),
        WorkingStatus::Unavailable(RepositoryUnavailableReason::InvalidRepository)
    );
    let generation = model.begin();
    let failed = Err(Error::Git { operation: "status", detail: "boom".to_owned() });
    assert!(matches!(model.apply(generation, failed), WorkingEffect::Failed(_)));
    assert_eq!(model.status(), WorkingStatus::Failed);
}

#[test]
fn watch_event_marks_the_tree_unavailable() {
    let mut model = loaded(Vec::new());
    model.mark_unavailable(RepositoryUnavailableReason::PermissionDenied);
    assert_eq!(
        model.status(),
        WorkingStatus::Unavailable(RepositoryUnavailableReason::PermissionDenied)
    );
}

fn hunk(selection: Option<HunkSelection>) -> DiffHunk {
    DiffHunk {
        selection,
        header: "@@ -1 +1 @@".to_owned(),
        old_start: 1,
        old_lines: 1,
        new_start: 1,
        new_lines: 1,
        lines: Vec::new(),
    }
}

#[test]
fn hunk_selection_resolves_only_for_actionable_hunks() {
    let selection = HunkSelection { id: HUNK_ID.to_owned(), lines: HunkLineSelection::WholeHunk };
    let mut model = DiffModel::default();
    let generation = model.begin("working");
    model.apply(
        generation,
        Ok(vec![DiffFile {
            context: None,
            context_unavailable_reason: None,
            old_path: Some("a.rs".to_owned()),
            new_path: Some("a.rs".to_owned()),
            status: DiffFileStatus::Modified,
            binary: false,
            old_blob: None,
            new_blob: None,
            hunks: vec![hunk(Some(selection)), hunk(None)],
        }]),
    );
    let resolved = model.hunk_selection(0, 0).expect("selection");
    assert_eq!(resolved.id, HUNK_ID);
    assert!(model.hunk_selection(0, 1).is_none());
    assert!(model.hunk_selection(0, 2).is_none());
    assert!(model.hunk_selection(1, 0).is_none());
    assert_eq!(model.file_title(0).as_deref(), Some("a.rs"));
}

#[test]
fn composer_refuses_an_empty_message() {
    let composer = ComposerModel::default();
    assert_eq!(
        composer.submit(1, Some(&identity()), MOMENT).err(),
        Some(ComposerRefusal::EmptyMessage)
    );
}

#[test]
fn composer_refuses_when_nothing_is_staged() {
    let mut composer = ComposerModel::default();
    composer.set_active_text("subject".to_owned());
    assert_eq!(
        composer.submit(0, Some(&identity()), MOMENT).err(),
        Some(ComposerRefusal::NothingStaged)
    );
}

#[test]
fn composer_refuses_without_an_identity() {
    let mut composer = ComposerModel::default();
    composer.set_active_text("subject".to_owned());
    assert_eq!(composer.submit(1, None, MOMENT).err(), Some(ComposerRefusal::IdentityMissing));
}

#[test]
fn composer_creates_a_commit_with_summary_and_description() {
    let mut composer = ComposerModel::default();
    composer.set_active_text("subject".to_owned());
    composer.focus(ComposerField::Description);
    composer.set_active_text("body".to_owned());
    let operation = composer.submit(1, Some(&identity()), MOMENT).expect("operation");
    let MutationOperation::CreateCommit { request } = operation else {
        panic!("expected create");
    };
    assert_eq!(request.message, "subject\n\nbody");
    assert_eq!(request.author.name, "Ada");
    assert_eq!(request.author.timestamp, MOMENT.timestamp);
}

#[test]
fn composer_amends_without_staged_files_and_resets() {
    let mut composer = ComposerModel::default();
    composer.set_active_text("reworded".to_owned());
    composer.toggle_amend();
    assert!(composer.amend());
    let operation = composer.submit(0, Some(&identity()), MOMENT).expect("operation");
    assert!(matches!(operation, MutationOperation::AmendCommit { .. }));
    composer.reset();
    assert!(!composer.amend());
    assert!(composer.summary().is_empty());
    assert_eq!(composer.field(), ComposerField::Summary);
}

#[test]
fn stage_unstage_dispatch_follows_the_group() {
    let model = loaded(vec![
        entry("a.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Modified),
        entry("b.rs", WorkingTreeStatus::Added, WorkingTreeStatus::Unmodified),
    ]);
    let groups = (0..2)
        .map(|index| model.row(index).map(|row| (row.group, row.path.clone())))
        .collect::<Vec<_>>();
    assert_eq!(
        groups,
        vec![
            Some((WorkingGroup::Staged, "b.rs".to_owned())),
            Some((WorkingGroup::Unstaged, "a.rs".to_owned())),
        ]
    );
    assert!(model.row(2).is_none());
}
