use std::path::PathBuf;

use gitvane_gpui::model::{
    CardMove, ChangeCounts, CommitDrafts, CommitMoment, ComposerField, ComposerModel,
    ComposerRefusal, DiffModel, HunkAction, WorkingEffect, WorkingGroup, WorkingMutation,
    WorkingStatus, WorkingTreeModel,
};
use shared_errors::Error;
use shared_types::{
    CommitIdentity, DiffFile, DiffFileStatus, DiffHunk, DiffTarget, HunkLineSelection,
    HunkSelection, RepositoryStatus, RepositoryUnavailableReason, StatusEntry, WorkingTreeStatus,
};
use workspace_runtime::mutations::MutationOperation;

const MOMENT: CommitMoment = CommitMoment { timestamp: 1_700_000_000, offset_minutes: 60 };
const HEAD: &str = "abc123";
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
        head_sha: Some(HEAD.to_owned()),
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
fn rows_group_into_staged_unstaged_and_untracked_sections() {
    let model = loaded(vec![
        entry("a.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Modified),
        entry("b.rs", WorkingTreeStatus::Added, WorkingTreeStatus::Unmodified),
        entry("c.rs", WorkingTreeStatus::Modified, WorkingTreeStatus::Modified),
        entry("d.rs", WorkingTreeStatus::Conflicted, WorkingTreeStatus::Conflicted),
        entry("e.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Untracked),
    ]);
    let groups =
        model.sections().iter().map(|section| (section.group, section.count)).collect::<Vec<_>>();
    assert_eq!(
        groups,
        vec![(WorkingGroup::Staged, 2), (WorkingGroup::Unstaged, 3), (WorkingGroup::Untracked, 1)]
    );
    assert_eq!(model.staged_count(), 2);
    let files = model
        .sections()
        .iter()
        .flat_map(|section| section.files.iter().map(|(index, row)| (*index, row)))
        .collect::<Vec<_>>();
    assert_eq!(files.len(), 6);
    assert!(files.iter().all(|(index, row)| model.row(*index) == Some(row.as_ref())));
}

#[test]
fn group_targets_pick_the_matching_diff_side() {
    assert!(matches!(WorkingGroup::Staged.diff_target(), DiffTarget::IndexToHead));
    assert!(matches!(WorkingGroup::Unstaged.diff_target(), DiffTarget::WorkdirToIndex));
    assert_eq!(WorkingGroup::Conflicted.action_label(), WorkingGroup::Unstaged.action_label());
    assert_ne!(WorkingGroup::Staged.action_label(), WorkingGroup::Unstaged.action_label());
}

#[test]
fn selection_follows_the_row_group() {
    let mut model =
        loaded(vec![entry("c.rs", WorkingTreeStatus::Modified, WorkingTreeStatus::Modified)]);
    let index = model
        .sections()
        .iter()
        .flat_map(|section| section.files.iter().map(|(index, _)| *index))
        .next_back();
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
    assert_eq!(model.sections().len(), 3);
    assert!(model.sections().iter().all(|section| section.count == 0));
}

#[test]
fn vanished_repository_is_a_typed_unavailable_state() {
    let mut model =
        loaded(vec![entry("a.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Modified)]);
    let generation = model.begin();
    let outcome = Err(Error::RepositoryNotFound { path: PathBuf::from("/gone") });
    assert!(matches!(model.apply(generation, outcome), WorkingEffect::Unavailable));
    assert_eq!(model.status(), WorkingStatus::Unavailable(RepositoryUnavailableReason::Missing));
    assert!(model.sections().iter().all(|section| section.files.is_empty()));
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
            encoding: None,
            hunks: vec![hunk(Some(selection)), hunk(None)],
        }]),
    );
    let resolved = model.hunk_selection(0, 0).expect("selection");
    assert_eq!(resolved.id, HUNK_ID);
    assert!(model.hunk_selection(0, 1).is_none());
    assert!(model.hunk_selection(0, 2).is_none());
    assert!(model.hunk_selection(1, 0).is_none());
    let target = model.discard_target(0, 0).expect("discard target");
    assert_eq!(target.subject, "a.rs");
    assert_eq!(target.selection.id, HUNK_ID);
    assert!(model.discard_target(0, 1).is_none());
}

#[test]
fn composer_refuses_an_empty_message() {
    let composer = ComposerModel::default();
    assert_eq!(
        composer.submit(1, Some(&identity()), Some(HEAD), MOMENT).err(),
        Some(ComposerRefusal::EmptyMessage)
    );
}

#[test]
fn composer_refuses_when_nothing_is_staged() {
    let mut composer = ComposerModel::default();
    composer.set_active_text("subject".to_owned());
    assert_eq!(
        composer.submit(0, Some(&identity()), Some(HEAD), MOMENT).err(),
        Some(ComposerRefusal::NothingStaged)
    );
}

#[test]
fn composer_refuses_without_an_identity() {
    let mut composer = ComposerModel::default();
    composer.set_active_text("subject".to_owned());
    assert_eq!(
        composer.submit(1, None, Some(HEAD), MOMENT).err(),
        Some(ComposerRefusal::IdentityMissing)
    );
}

#[test]
fn composer_creates_a_commit_with_summary_and_description() {
    let mut composer = ComposerModel::default();
    composer.set_active_text("subject".to_owned());
    composer.focus(ComposerField::Description);
    composer.set_active_text("body".to_owned());
    let operation = composer.submit(1, Some(&identity()), Some(HEAD), MOMENT).expect("operation");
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
    composer.toggle_amend(Some(HEAD));
    assert!(composer.amend());
    let operation = composer.submit(0, Some(&identity()), Some(HEAD), MOMENT).expect("operation");
    assert!(matches!(operation, MutationOperation::AmendCommit { .. }));
    composer.reset_commit();
    assert!(!composer.amend());
    assert!(composer.summary().is_empty());
    assert_eq!(composer.field(), ComposerField::Summary);
}

fn paths(plan: &WorkingMutation) -> Vec<(bool, String)> {
    plan.operations
        .iter()
        .map(|operation| match operation {
            MutationOperation::StageFile { path } => (true, path.clone()),
            MutationOperation::UnstagePaths { paths } => (false, paths.join(",")),
            MutationOperation::StagePathspec { paths, .. } => (true, paths.join(",")),
            other => panic!("unexpected operation {other:?}"),
        })
        .collect()
}

fn mixed() -> WorkingTreeModel {
    loaded(vec![
        entry("a.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Modified),
        entry("b.rs", WorkingTreeStatus::Added, WorkingTreeStatus::Unmodified),
        entry("c.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Untracked),
    ])
}

fn index_of(model: &WorkingTreeModel, group: WorkingGroup, path: &str) -> usize {
    (0..)
        .map_while(|index| model.row(index).map(|row| (index, row)))
        .find(|(_, row)| row.group == group && row.path == path)
        .map(|(index, _)| index)
        .expect("row")
}

#[test]
fn toggle_stages_unstaged_and_unstages_staged_rows() {
    let model = mixed();
    let staged = model.toggle(index_of(&model, WorkingGroup::Staged, "b.rs")).expect("plan");
    assert_eq!(paths(&staged), vec![(false, "b.rs".to_owned())]);
    let unstaged = model.toggle(index_of(&model, WorkingGroup::Unstaged, "a.rs")).expect("plan");
    assert_eq!(paths(&unstaged), vec![(true, "a.rs".to_owned())]);
    assert!(model.toggle(99).is_none());
}

#[test]
fn bulk_moves_every_row_of_the_group_and_nothing_else() {
    let model = mixed();
    let stage_all = model.bulk(WorkingGroup::Unstaged).expect("plan");
    assert_eq!(paths(&stage_all), vec![(true, String::new())]);
    let unstage_all = model.bulk(WorkingGroup::Staged).expect("plan");
    assert_eq!(paths(&unstage_all), vec![(false, "b.rs".to_owned())]);
    assert_eq!(
        model.bulk(WorkingGroup::Conflicted).map(|plan| paths(&plan)),
        Some(paths(&stage_all))
    );
}

#[test]
fn staged_count_ignores_the_filter() {
    let mut model = mixed();
    assert_eq!(model.staged_count(), 1);
    model.set_filter("a.rs".to_owned());
    assert!(model.row(0).is_some_and(|row| row.group != WorkingGroup::Staged));
    assert_eq!(model.staged_count(), 1);
}

#[test]
fn bulk_respects_the_filter() {
    let mut model = mixed();
    model.set_filter("c.rs".to_owned());
    let plan = model.bulk(WorkingGroup::Unstaged).expect("plan");
    assert_eq!(paths(&plan), vec![(true, "c.rs".to_owned())]);
    assert!(model.bulk(WorkingGroup::Staged).is_none());
    model.set_filter("zzz".to_owned());
    assert_eq!(model.sections().len(), 3);
    assert!(model.sections().iter().all(|section| section.files.is_empty()));
    assert!(model.bulk(WorkingGroup::Unstaged).is_none());
    model.set_filter(String::new());
    assert!(model.sections().iter().any(|section| !section.files.is_empty()));
}

#[test]
fn selection_follows_a_row_across_groups() {
    let mut model = mixed();
    let index = index_of(&model, WorkingGroup::Unstaged, "a.rs");
    model.select(index);
    let plan = model.toggle(index).expect("plan");
    assert_eq!(plan.follow, Some((WorkingGroup::Staged, "a.rs".to_owned())));
    model.follow(plan.follow);
    assert_eq!(model.selected_group(), Some(WorkingGroup::Staged));
    let other = model.toggle(index_of(&model, WorkingGroup::Untracked, "c.rs")).expect("plan");
    assert_eq!(other.follow, None);
}

#[test]
fn mutations_do_not_overlap() {
    let mut model = mixed();
    assert!(model.start(model_plan(), false).is_some());
    assert!(model.start(model_plan(), false).is_none());
    model.finish();
    assert!(model.start(model_plan(), false).is_some());
}

fn model_plan() -> WorkingMutation {
    WorkingMutation::for_hunk(
        HunkAction::Stage,
        HunkSelection { id: HUNK_ID.to_owned(), lines: HunkLineSelection::WholeHunk },
    )
}

fn composer_with_summary() -> ComposerModel {
    let mut composer = ComposerModel::default();
    composer.set_active_text("subject".to_owned());
    composer
}

#[test]
fn submitted_commit_dispatches_and_reenables_after_success_and_failure() {
    let mut model = mixed();
    let composer = composer_with_summary();
    for _ in 0..2 {
        let plan = model.submit_commit(&composer, Some(&identity()), MOMENT).expect("plan");
        assert!(matches!(plan.operations.as_slice(), [MutationOperation::CreateCommit { .. }]));
        assert!(model.committing());
        model.finish();
        assert!(!model.committing());
    }
}

#[test]
fn commit_while_another_mutation_runs_is_refused_and_does_not_disable_the_button() {
    let mut model = mixed();
    let composer = composer_with_summary();
    assert!(model.start(model_plan(), false).is_some());
    assert_eq!(
        model.submit_commit(&composer, Some(&identity()), MOMENT).err(),
        Some(ComposerRefusal::Busy)
    );
    assert!(!model.committing());
    model.finish();
    assert!(model.submit_commit(&composer, Some(&identity()), MOMENT).is_ok());
}

#[test]
fn refused_commit_does_not_take_the_guard() {
    let mut model = mixed();
    let composer = ComposerModel::default();
    assert_eq!(
        model.submit_commit(&composer, Some(&identity()), MOMENT).err(),
        Some(ComposerRefusal::EmptyMessage)
    );
    assert!(!model.committing());
    assert!(model.start(model_plan(), false).is_some());
}

#[test]
fn ignore_is_offered_for_untracked_rows_only_not_staged() {
    let model = mixed();
    let plan = model.ignore(index_of(&model, WorkingGroup::Untracked, "c.rs")).expect("plan");
    assert!(matches!(
        plan.operations.as_slice(),
        [MutationOperation::IgnoreFile { file }] if file == "c.rs"
    ));
    assert!(model.ignore(index_of(&model, WorkingGroup::Staged, "b.rs")).is_none());
}

#[test]
fn hunk_plans_map_each_action_to_its_operation() {
    let selection =
        || HunkSelection { id: HUNK_ID.to_owned(), lines: HunkLineSelection::WholeHunk };
    let stage = WorkingMutation::for_hunk(HunkAction::Stage, selection());
    let unstage = WorkingMutation::for_hunk(HunkAction::Unstage, selection());
    let discard = WorkingMutation::for_hunk(HunkAction::Discard, selection());
    assert!(matches!(stage.operations[0], MutationOperation::StageHunk { .. }));
    assert!(matches!(unstage.operations[0], MutationOperation::UnstageHunk { .. }));
    assert!(matches!(discard.operations[0], MutationOperation::DiscardHunk { .. }));
    assert_ne!(stage.job, unstage.job);
    assert_ne!(discard.failure, stage.failure);
}

#[test]
fn commit_plan_wraps_the_operation() {
    let mut composer = ComposerModel::default();
    composer.set_active_text("subject".to_owned());
    let operation = composer.submit(1, Some(&identity()), Some(HEAD), MOMENT).expect("operation");
    let plan = WorkingMutation::commit(operation);
    assert!(matches!(plan.operations.as_slice(), [MutationOperation::CreateCommit { .. }]));
}

#[test]
fn amend_is_refused_when_head_is_unknown_or_moved() {
    let mut composer = ComposerModel::default();
    composer.set_active_text("reworded".to_owned());
    composer.toggle_amend(None);
    assert_eq!(
        composer.submit(0, Some(&identity()), Some(HEAD), MOMENT).err(),
        Some(ComposerRefusal::AmendHeadChanged)
    );
    composer.toggle_amend(None);
    composer.toggle_amend(Some(HEAD));
    assert_eq!(
        composer.submit(0, Some(&identity()), None, MOMENT).err(),
        Some(ComposerRefusal::AmendHeadUnknown)
    );
    assert_eq!(
        composer.submit(0, Some(&identity()), Some("other"), MOMENT).err(),
        Some(ComposerRefusal::AmendHeadChanged)
    );
}

#[test]
fn drafts_survive_a_reopen_and_blank_drafts_are_dropped() {
    let path = PathBuf::from("/repo");
    let mut drafts = CommitDrafts::default();
    let mut composer = ComposerModel::default();
    composer.set_active_text("wip".to_owned());
    drafts.keep(path.clone(), &composer);
    let restored = drafts.take(&path).expect("draft");
    assert_eq!(restored.summary(), "wip");
    assert!(drafts.take(&path).is_none());
    drafts.keep(path.clone(), &ComposerModel::default());
    assert!(drafts.take(&path).is_none());
}

#[test]
fn move_selected_stages_only_from_the_unstaged_group_and_unstages_only_from_staged() {
    let mut model = loaded(vec![
        entry("a.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Modified),
        entry("b.rs", WorkingTreeStatus::Added, WorkingTreeStatus::Unmodified),
    ]);
    assert!(model.move_selected(WorkingGroup::Unstaged).is_none());
    let index_of = |model: &WorkingTreeModel, group: WorkingGroup| {
        model
            .sections()
            .iter()
            .flat_map(|section| &section.files)
            .find_map(|(index, row)| (row.group == group).then_some(*index))
    };
    let staged = index_of(&model, WorkingGroup::Staged);
    let unstaged = index_of(&model, WorkingGroup::Unstaged);
    assert!(model.select(unstaged.expect("unstaged row")).is_some());
    let stage = model.move_selected(WorkingGroup::Unstaged).expect("stage plan");
    assert_eq!(paths(&stage), [(true, "a.rs".to_owned())]);
    assert!(model.move_selected(WorkingGroup::Staged).is_none());
    assert!(model.select(staged.expect("staged row")).is_some());
    let unstage = model.move_selected(WorkingGroup::Staged).expect("unstage plan");
    assert_eq!(paths(&unstage), [(false, "b.rs".to_owned())]);
    assert!(model.move_selected(WorkingGroup::Unstaged).is_none());
}

fn author_composer() -> ComposerModel {
    let mut composer = composer_with_summary();
    composer.toggle_author(Some(&identity()));
    composer
}

fn author_of(operation: MutationOperation) -> (String, String) {
    match operation {
        MutationOperation::CreateCommit { request } => (request.author.name, request.author.email),
        other => panic!("unexpected operation {other:?}"),
    }
}

#[test]
fn author_override_prefills_from_the_identity_and_commits_the_edited_author() {
    let mut composer = author_composer();
    assert!(composer.author_editing());
    assert_eq!(composer.author_name(), "Ada");
    assert_eq!(composer.author_email(), "ada@example.com");
    composer.focus(ComposerField::AuthorName);
    composer.set_active_text(" Grace ".to_owned());
    composer.focus(ComposerField::AuthorEmail);
    composer.set_active_text("grace@example.com".to_owned());
    let operation = composer.submit(1, Some(&identity()), Some(HEAD), MOMENT).expect("operation");
    assert_eq!(author_of(operation), ("Grace".to_owned(), "grace@example.com".to_owned()));
}

#[test]
fn author_override_refuses_a_blank_field_and_replaces_a_missing_identity() {
    let mut composer = author_composer();
    composer.focus(ComposerField::AuthorEmail);
    composer.set_active_text("  ".to_owned());
    assert_eq!(
        composer.submit(1, Some(&identity()), Some(HEAD), MOMENT).err(),
        Some(ComposerRefusal::AuthorIncomplete)
    );
    composer.set_active_text("ada@example.com".to_owned());
    let operation = composer.submit(1, None, Some(HEAD), MOMENT).expect("operation");
    assert_eq!(author_of(operation).0, "Ada");
}

#[test]
fn author_override_toggles_off_resets_and_survives_a_draft() {
    let mut composer = author_composer();
    let mut drafts = CommitDrafts::default();
    let path = std::path::PathBuf::from("/repo");
    drafts.keep(path.clone(), &composer);
    let restored = drafts.take(&path).expect("draft kept for an open author override");
    assert!(restored.author_editing());
    composer.toggle_author(Some(&identity()));
    assert!(!composer.author_editing());
    assert!(composer.author_name().is_empty());
    let operation = composer.submit(1, Some(&identity()), Some(HEAD), MOMENT).expect("operation");
    assert_eq!(author_of(operation).0, "Ada");
    let mut editing = author_composer();
    editing.reset_commit();
    assert!(!editing.author_editing());
}

#[test]
fn only_staged_and_unstaged_rows_select_lines_and_only_unstaged_edit() {
    let groups = [
        WorkingGroup::Conflicted,
        WorkingGroup::Staged,
        WorkingGroup::Unstaged,
        WorkingGroup::Untracked,
    ];
    let selecting: Vec<WorkingGroup> =
        groups.into_iter().filter(|group| group.selects_lines()).collect();
    let editing: Vec<WorkingGroup> =
        groups.into_iter().filter(|group| group.edits_source()).collect();
    assert_eq!(selecting, [WorkingGroup::Staged, WorkingGroup::Unstaged, WorkingGroup::Untracked]);
    assert_eq!(editing, [WorkingGroup::Unstaged, WorkingGroup::Untracked]);
}

#[test]
fn staged_paths_list_only_the_staged_group() {
    let model = loaded(vec![
        entry("a.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Modified),
        entry("b.rs", WorkingTreeStatus::Added, WorkingTreeStatus::Unmodified),
        entry("c.rs", WorkingTreeStatus::Modified, WorkingTreeStatus::Modified),
        entry("d.rs", WorkingTreeStatus::Conflicted, WorkingTreeStatus::Conflicted),
    ]);
    let staged = model.staged_count();
    assert_eq!(staged, 2);
    assert_eq!(model.staged_paths().len(), staged);
    assert_eq!(model.staged_paths(), vec!["b.rs".to_owned(), "c.rs".to_owned()]);
}

#[test]
fn the_change_count_is_unknown_until_loaded_and_counts_distinct_paths() {
    assert_eq!(WorkingTreeModel::default().change_count(), None);
    let model = loaded(vec![
        entry("a.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Modified),
        entry("b.rs", WorkingTreeStatus::Added, WorkingTreeStatus::Unmodified),
        entry("c.rs", WorkingTreeStatus::Modified, WorkingTreeStatus::Modified),
    ]);
    assert!(model.sections().iter().any(|section| !section.files.is_empty()));
    assert_eq!(model.change_count(), Some(3));
}

#[test]
fn change_counts_classify_each_path_once_with_conflicts_winning() {
    let model = loaded(vec![
        entry("a.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Modified),
        entry("b.rs", WorkingTreeStatus::Added, WorkingTreeStatus::Modified),
        entry("c.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Deleted),
        entry("d.rs", WorkingTreeStatus::Conflicted, WorkingTreeStatus::Conflicted),
        entry("e.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Untracked),
    ]);
    let counts = model.change_counts();
    let paths = model.change_count();
    assert_eq!(paths, Some(5));
    assert_eq!(counts, Some(ChangeCounts { conflicted: 1, modified: 1, added: 2, deleted: 1 }));
    assert_eq!(counts.map(ChangeCounts::total), paths);
}
#[test]
fn change_counts_are_absent_until_the_status_is_ready() {
    assert_eq!(WorkingTreeModel::default().change_counts(), None);
    assert_eq!(loaded(Vec::new()).change_counts(), Some(ChangeCounts::default()));
}

#[test]
fn card_moves_step_the_working_file_selection() {
    let mut model = mixed();
    let visible = model
        .sections()
        .iter()
        .flat_map(|section| section.files.iter().map(|(index, _)| *index))
        .collect::<Vec<_>>();
    assert_eq!(visible.len(), 3);
    model.select(visible[0]).expect("first row");
    let moves = [
        (CardMove::Next, 1),
        (CardMove::Next, 2),
        (CardMove::Next, 2),
        (CardMove::Previous, 1),
        (CardMove::Last, 2),
        (CardMove::First, 0),
    ];
    for (movement, expected) in moves {
        let target = model.move_target(movement).expect("target");
        assert_eq!(target, visible[expected], "{movement:?}");
        model.select(target).expect("row");
        assert!(model.is_selected(visible[expected]));
    }
}

#[test]
fn section_position_counts_rows_within_their_own_section() {
    let model = loaded(vec![
        entry("a.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Modified),
        entry("b.rs", WorkingTreeStatus::Added, WorkingTreeStatus::Unmodified),
        entry("d.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Modified),
    ]);
    let second_unstaged = index_of(&model, WorkingGroup::Unstaged, "d.rs");
    assert_eq!(model.section_position(second_unstaged), Some((1, 1)));
}

#[test]
fn a_conflicted_row_offers_only_the_ignore_pattern_mutation_without_enabling_source_edits() {
    use gitvane_gpui::model::{ContextCommand, ContextTarget, items};
    let model = loaded(vec![entry(
        "conflict.rs",
        WorkingTreeStatus::Conflicted,
        WorkingTreeStatus::Conflicted,
    )]);
    let index = index_of(&model, WorkingGroup::Conflicted, "conflict.rs");
    let plan = model.ignore(index).expect("ignore pattern plan");
    assert!(
        matches!(plan.operations.as_slice(), [MutationOperation::IgnoreFile { file }] if file == "conflict.rs")
    );
    assert!(!WorkingGroup::Conflicted.edits_source());
    let target = ContextTarget::WorkingFile {
        path: "conflict.rs".to_owned(),
        group: WorkingGroup::Conflicted,
    };
    let menu = items(&target, None);
    let ignore = menu
        .iter()
        .find(|item| item.command == ContextCommand::IgnoreFile)
        .expect("Ignore menu item");
    assert!(ignore.enabled);
}
