use std::collections::BTreeSet;
use std::path::PathBuf;

use gitvane_gpui::copy;
use gitvane_gpui::model::{
    ChangeCounts, CommitDrafts, CommitMoment, ComposerField, ComposerModel, ComposerRefusal,
    DiffModel, HeadChip, HunkAction, SUMMARY_LIMIT, WorkingEffect, WorkingGroup, WorkingMutation,
    WorkingStatus, WorkingTreeModel,
};
use shared_errors::Error;
use shared_types::{
    CommitIdentity, DiffFile, DiffFileStats, DiffHunk, DiffTarget, HunkLineSelection,
    HunkSelection, IdentityValues, RepositoryStatus, RepositoryUnavailableReason, StatusEntry,
    WorkingTreeStatus,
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
        jujutsu: false,
        lore: false,
        stale: false,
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
            hunks: vec![hunk(Some(selection)), hunk(None)],
            ..crate::diff_support::file("a.rs", Vec::new())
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
fn composer_refuses_when_nothing_is_staged() {
    let mut composer = ComposerModel::default();
    composer.set_active_text("subject".to_owned());
    assert_eq!(
        composer.submit(0, Some(&identity()), Some(HEAD), MOMENT).err(),
        Some(ComposerRefusal::NothingStaged)
    );
}

#[test]
fn composer_commits_with_the_typed_author_when_git_has_none() {
    let mut composer = ComposerModel::default();
    composer.set_active_text("subject".to_owned());
    composer.use_author(identity());
    assert!(composer.submit(1, None, Some(HEAD), MOMENT).is_ok());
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

fn author_of(operation: MutationOperation) -> (String, String) {
    match operation {
        MutationOperation::CreateCommit { request } => (request.author.name, request.author.email),
        other => panic!("unexpected operation {other:?}"),
    }
}

#[test]
fn an_author_chosen_for_one_commit_is_committed_until_the_configured_one_is_taken_back() {
    let mut composer = composer_with_summary();
    composer.use_author(CommitIdentity {
        name: " Grace ".to_owned(),
        email: "grace@example.com".to_owned(),
    });
    let operation = composer.submit(1, Some(&identity()), Some(HEAD), MOMENT).expect("operation");
    assert_eq!(author_of(operation), ("Grace".to_owned(), "grace@example.com".to_owned()));
    composer.use_configured_author();
    assert!(!composer.author_editing());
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
fn list_position_counts_the_headings_above_a_row() {
    let model = loaded(vec![
        entry("a.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Modified),
        entry("d.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Modified),
    ]);
    let second_unstaged = index_of(&model, WorkingGroup::Unstaged, "d.rs");
    assert_eq!(model.list_position(second_unstaged), Some(2));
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
        chosen: Default::default(),
        stash: Default::default(),
        checkout: Default::default(),
    };
    let menu = items(&target, None);
    let ignore = menu
        .iter()
        .find(|item| item.command == ContextCommand::IgnoreFile)
        .expect("Ignore menu item");
    assert!(ignore.enabled);
}

#[test]
fn a_typed_commit_message_is_asked_about_before_quit() {
    use gitvane_gpui::model::{CommitDrafts, ComposerModel, UnsavedWork};
    let mut composer = ComposerModel::default();
    let mut drafts = CommitDrafts::default();
    drafts.keep("/repo".into(), &composer);
    assert!(
        !composer.holds_text()
            && UnsavedWork::of_quit(drafts.holds_text_where(|_, _| true), Vec::new()).is_empty()
    );
    composer.set_active_text("half a message".into());
    drafts.keep("/repo".into(), &composer);
    let work = UnsavedWork::of_quit(drafts.holds_text_where(|_, _| true), Vec::new());
    assert_eq!(work.names(), gitvane_gpui::copy::COMMON_COMMIT_MESSAGE.as_str());
}

#[test]
fn a_commit_message_is_kept_under_the_worktree_whose_composer_is_shown() {
    use gitvane_gpui::model::{CommitDrafts, CommitSuggestionModel, ComposerModel};
    let (main, linked) = (std::path::Path::new("/repo"), std::path::Path::new("/linked"));
    let mut drafts = CommitDrafts::default();
    let mut suggestion = CommitSuggestionModel::default();
    let mut shown = ComposerModel::default();
    shown.set_active_text("for main".into());
    drafts.switch(&mut shown, &mut suggestion, main.into(), linked);
    assert!(!shown.holds_text());
    shown.set_active_text("for linked".into());
    drafts.keep(linked.into(), &shown);
    drafts.relocate(main, std::path::Path::new("/moved"));
    let summaries = [linked, std::path::Path::new("/moved")]
        .map(|path| drafts.take(path).map(|kept| kept.summary().to_owned()));
    assert_eq!(summaries, [Some("for linked".to_owned()), Some("for main".to_owned())]);
}

#[test]
fn a_committed_message_leaves_a_composer_that_still_shows_it() {
    use gitvane_gpui::model::{CommitDrafts, ComposerModel};
    let path = std::path::Path::new("/repo");
    let mut drafts = CommitDrafts::default();
    let mut composer = ComposerModel::default();
    composer.set_active_text("sent".into());
    drafts.note_written(path, false);
    assert!(drafts.unsaved(path));
    drafts.note_committed(path, "sent", composer.stored_draft());
    assert!(!drafts.unsaved(path));
    assert!(drafts.settle_committed(path, &mut composer));
    assert!(!composer.holds_text());
}

#[test]
fn a_commit_keeps_the_typed_stash_message_as_unsent_text() {
    use gitvane_gpui::model::{CommitDrafts, ComposerField, ComposerModel};
    let path = std::path::Path::new("/repo");
    let mut drafts = CommitDrafts::default();
    let mut composer = ComposerModel::default();
    composer.set_active_text("sent".into());
    composer.focus(ComposerField::StashMessage);
    composer.set_active_text("later".into());
    drafts.keep(path.to_path_buf(), &composer);
    drafts.note_committed(path, "sent", composer.stored_draft());
    let kept = drafts.take(path).expect("kept for the stash message");
    assert_eq!((kept.summary(), kept.stash_message()), ("", "later"));
    assert!(kept.holds_text());
}

#[test]
fn the_identity_dialog_opens_where_the_shown_identity_comes_from() {
    use gitvane_gpui::model::{IdentityForm, IdentityScope};
    let named = |name: &str| IdentityValues {
        name: Some(name.to_owned()),
        email: Some("ada@example.com".to_owned()),
    };
    let own = IdentityForm::new(IdentityValues::default(), named("Own"), true, false, Vec::new());
    assert_eq!((own.scope, own.name.as_str()), (IdentityScope::Repository, "Own"));
    let global = IdentityForm::new(named("Ada"), named("Ada"), true, false, Vec::new());
    assert_eq!((global.scope, global.name.as_str()), (IdentityScope::Everywhere, "Ada"));
}

#[test]
fn the_counter_follows_the_guideline_of_the_repository() {
    let composer = composer_with_summary();
    let length = composer.summary().chars().count();
    assert_eq!(composer.summary_remaining(Some(length)), 0);
    assert_eq!(composer.summary_remaining(None), (SUMMARY_LIMIT - length) as i64);
}

#[test]
fn a_closed_agent_task_text_comes_back_for_its_repository_only() {
    use gitvane_gpui::model::{AgentTaskDraft, TaskDrafts, TaskField};
    let (first, second) = (std::path::Path::new("/first"), std::path::Path::new("/second"));
    let mut typed = AgentTaskDraft::default();
    typed.set(TaskField::Instructions, "look at the parser".into());
    let mut drafts = TaskDrafts::default();
    drafts.keep(Some(first), Some(typed.clone()));
    assert_eq!(drafts.resume(Some(second)), Some(AgentTaskDraft::default()));
    assert_eq!(drafts.resume(Some(first)), Some(typed));
}

#[test]
fn a_one_commit_author_and_an_unedited_suggestion_are_not_unsaved_text() {
    use gitvane_gpui::model::{ComposerModel, ComposerSnapshot};
    let mut composer = ComposerModel::default();
    composer.use_author(identity());
    assert!(composer.holds_text());
    composer.reset_commit();
    assert!(!composer.author_editing());
    assert_eq!(composer.author_name(), "");
    assert!(!composer.holds_text());
    composer.suggest(ComposerSnapshot { summary: "generated".into(), description: String::new() });
    assert!(!composer.holds_text());
    composer.set_active_text("generated, then edited".into());
    assert!(composer.holds_text());
}

#[test]
fn a_kept_address_carries_no_user_password_or_token() {
    use gitvane_gpui::model::without_credentials;
    for (typed, kept) in [
        ("https://user:token@host/repo?key=secret", "https://host/repo"),
        ("https://token@host:8443/repo", "https://host:8443/repo"),
        ("https://user:pa/ss@host/repo", ""),
        ("ssh://git:secret@host/repo", "ssh://git@host/repo"),
        ("git@host:owner/repo", "git@host:owner/repo"),
        ("user:password@proxy:3128", ""),
    ] {
        assert_eq!(without_credentials(typed), kept, "{typed}");
    }
}

#[test]
fn a_selection_spans_rows_and_survives_a_refresh() {
    let mut model = mixed();
    model.select(index_of(&model, WorkingGroup::Staged, "b.rs"));
    model.extend(index_of(&model, WorkingGroup::Untracked, "c.rs"));
    assert_eq!(model.selection_paths(), ["b.rs", "a.rs", "c.rs"]);
    let generation = model.begin();
    let refreshed = status(vec![
        entry("a.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Modified),
        entry("c.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Untracked),
    ]);
    assert!(matches!(model.apply(generation, Ok(refreshed)), WorkingEffect::Applied));
    assert_eq!(model.selection_paths(), ["a.rs", "c.rs"]);
    model.toggle_group(WorkingGroup::Unstaged);
    assert_eq!(model.selection_paths(), ["c.rs"]);
}

#[test]
fn three_selected_files_are_staged_in_one_operation() {
    let mut model = loaded(
        ["a.rs", "b.rs", "c[1].rs"]
            .map(|path| entry(path, WorkingTreeStatus::Unmodified, WorkingTreeStatus::Modified))
            .into(),
    );
    model.mark_all();
    let plan = model.move_selected(WorkingGroup::Unstaged).expect("plan");
    assert_eq!(
        paths(&plan),
        [(true, ":(literal)a.rs,:(literal)b.rs,:(literal)c[1].rs".to_owned())]
    );
}

#[test]
fn a_branch_without_commits_keeps_its_name_and_says_so_beside_it() {
    let chip = HeadChip {
        color: 0,
        id: String::new(),
        name: "master".to_owned(),
        tracking: None,
        changes: Some(0),
        unborn: true,
    };
    assert_eq!(chip.name, "master");
    assert_eq!(chip.status(), copy::COMMON_NO_COMMITS_YET.as_str());
    assert_eq!(chip.label(), copy::unborn_branch_label("master"));
}

#[test]
fn a_typed_commit_message_is_stored_and_restored_only_into_an_untouched_composer() {
    let mut written = ComposerModel::default();
    assert_eq!(written.stored_draft(), None);
    written.set_active_text("subject".to_owned());
    let stored = written.stored_draft().expect("typed text is stored");
    assert_eq!((stored.summary.as_str(), stored.author_name.as_str()), ("subject", ""));

    let mut reopened = ComposerModel::default();
    reopened.restore(stored.clone());
    assert_eq!(reopened.stored_draft(), Some(stored.clone()));

    let mut busy = ComposerModel::default();
    busy.set_active_text("newer".to_owned());
    busy.restore(stored);
    assert_eq!(busy.summary(), "newer");

    written.reset_commit();
    assert_eq!(written.stored_draft(), None);
}

type Layout = Vec<(WorkingGroup, usize, bool, bool, Vec<(usize, String)>)>;

fn layout(model: &WorkingTreeModel) -> (Layout, [usize; 4], Option<String>) {
    let sections = model
        .listed_sections()
        .map(|section| {
            let files =
                section.files.iter().map(|(index, row)| (*index, row.path.clone())).collect();
            (section.group, section.count, section.filtered, section.collapsed, files)
        })
        .collect();
    let counts = [
        model.matched_count(),
        model.tracked_count(),
        model.staged_count(),
        model.bulk_count(WorkingGroup::Unstaged),
    ];
    (sections, counts, model.head_sha().map(str::to_owned))
}

#[test]
fn a_stored_status_is_laid_out_like_the_equal_real_read() {
    let kept = status(vec![
        entry("a.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Modified),
        entry("b.rs", WorkingTreeStatus::Added, WorkingTreeStatus::Unmodified),
        entry("c.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Untracked),
    ]);
    let only_staged =
        status(vec![entry("b.rs", WorkingTreeStatus::Added, WorkingTreeStatus::Unmodified)]);
    let only_untracked =
        status(vec![entry("c.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Untracked)]);
    for (read, filter, folded) in [
        (&kept, "", None),
        (&kept, "a", None),
        (&kept, "", Some(WorkingGroup::Unstaged)),
        (&only_staged, "", None),
        (&only_untracked, "", None),
    ] {
        let mut model = WorkingTreeModel::default();
        let generation = model.begin();
        assert!(model.show_stored(read, 1));
        model.set_filter(filter.to_owned());
        if let Some(group) = folded {
            model.toggle_group(group);
        }
        let stored = layout(&model);
        assert!(!stored.0.is_empty());
        assert!(matches!(model.apply(generation, Ok(read.clone())), WorkingEffect::Applied));
        assert_eq!(layout(&model), stored);
    }
}

#[test]
fn nothing_acts_on_a_stored_status() {
    let mut model = WorkingTreeModel::default();
    model.begin();
    let kept = status(vec![
        entry("a.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Modified),
        entry("b.rs", WorkingTreeStatus::Added, WorkingTreeStatus::Unmodified),
    ]);
    assert!(model.show_stored(&kept, 1));
    assert_eq!(model.stored_at(), Some(1));
    assert!(model.change_count().is_none());
    assert!(model.row(0).is_none());
    assert!(model.select(0).is_none());
    model.mark(0);
    model.mark_all();
    assert!(!model.is_highlighted(0));
    assert!(model.selection().is_empty());
    assert!(model.toggle(0).is_none());
    assert!(model.ignore(0).is_none());
    assert!(model.bulk(WorkingGroup::Unstaged).is_none());
    assert!(model.bulk(WorkingGroup::Staged).is_none());
    assert_eq!(model.row_paths().count(), 0);
    assert!(model.touched_paths().is_empty());
    assert!(model.staged_paths().is_empty());
    assert!(!model.show_stored(&kept, 2));
}

#[test]
fn a_lost_read_leaves_nothing_to_merge_into_or_to_keep_counted() {
    let modified = |path| entry(path, WorkingTreeStatus::Unmodified, WorkingTreeStatus::Modified);
    let entries = vec![modified("a.rs"), modified("b.rs")];
    let counted = |path: &str| DiffFileStats::Ready {
        path: path.to_owned(),
        additions: 1,
        deletions: 0,
        binary: false,
        old_bytes: 1,
        new_bytes: 2,
    };
    let named = |path: &str| BTreeSet::from([PathBuf::from(path)]);
    let mut model = loaded(entries.clone());
    model.begin();
    assert!(model.take_listed().is_none());
    let generation = model.begin();
    model.forget_listed();
    let outcome = Ok(status(entries));
    assert!(matches!(model.apply(generation, outcome), WorkingEffect::Applied));
    assert!(model.take_listed().is_none());
    assert!(model.counts_for(None).is_none());
    assert!(model.counts_for(Some(&named("a.rs"))).is_none());
    let both = Ok(vec![counted("a.rs"), counted("b.rs")]);
    model.apply_stats(generation, &DiffTarget::WorkdirToIndex, None, both);
    assert_eq!(model.counts_for(Some(&named("a.rs"))), Some(vec!["a.rs".to_owned()]));
    let later = model.counts_for(Some(&named("b.rs")));
    assert_eq!(later, Some(vec!["a.rs".to_owned(), "b.rs".to_owned()]));
}
