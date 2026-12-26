use gitvane_core::split_suggestion::{SplitSuggestion, SuggestedSplitCommit};
use gitvane_gpui::model::{ComposerSnapshot, SplitAction, SplitBucket, SplitModel, SplitPlans};
use shared_types::commit_suggestion::SuggestedCommitMessage;
use shared_types::split_changes::{SplitBlock, SplitBlockKind, SplitBlocks, SplitCommit};

const LISTED: &str = "1111111111111111111111111111111111111111";

fn listing(fingerprint: &str) -> SplitBlocks {
    let block = |number| SplitBlock {
        number,
        path: format!("file-{number}"),
        old_path: None,
        kind: SplitBlockKind::Hunk,
        additions: 1,
        deletions: 0,
        old_start: 1,
        new_start: 1,
    };
    SplitBlocks { fingerprint: fingerprint.to_owned(), blocks: (1..=3).map(block).collect() }
}

fn suggestion(commits: &[(&str, &[u32])]) -> SplitSuggestion {
    let commits = commits
        .iter()
        .map(|(title, blocks)| SuggestedSplitCommit {
            blocks: blocks.to_vec(),
            message: Some(SuggestedCommitMessage { title: (*title).to_owned(), body: None }),
        })
        .collect();
    SplitSuggestion { commits, rest: Vec::new() }
}

fn model(summary: &str) -> SplitModel {
    let text = ComposerSnapshot { summary: summary.to_owned(), description: String::new() };
    SplitModel::new(listing(LISTED), text)
}

fn commits(model: &SplitModel) -> Vec<(String, Vec<u32>)> {
    let plan = model.plan().expect("plan");
    plan.commits.into_iter().map(|SplitCommit { message, blocks }| (message, blocks)).collect()
}

fn held(expected: &[(&str, &[u32])]) -> Vec<(String, Vec<u32>)> {
    expected.iter().map(|(message, blocks)| ((*message).to_owned(), blocks.to_vec())).collect()
}

#[test]
fn a_suggestion_fills_only_fields_the_person_left_empty() {
    let mut model = model("mine");
    model.suggest(LISTED, suggestion(&[("first", &[1]), ("second", &[2, 3])])).expect("suggest");
    assert_eq!(commits(&model), held(&[("mine", &[1]), ("second", &[2, 3])]));
    model.suggest(LISTED, suggestion(&[("again", &[1, 2]), ("other", &[3])])).expect("suggest");
    assert_eq!(commits(&model), held(&[("mine", &[1, 2]), ("other", &[3])]));
}

#[test]
fn undo_returns_to_before_the_first_suggestion_and_keeps_later_changes() {
    let mut model = model("");
    model.suggest(LISTED, suggestion(&[("a", &[1]), ("b", &[2, 3])])).expect("suggest");
    model.suggest(LISTED, suggestion(&[("c", &[1, 2]), ("d", &[3])])).expect("suggest");
    model.apply(SplitAction::Rename(0, "renamed".to_owned()));
    model.apply(SplitAction::Select(2));
    model.apply(SplitAction::MoveSelected(SplitBucket::Rest));
    model.apply(SplitAction::UndoSuggestion);
    assert!(!model.can_undo_suggestion());
    assert_eq!(commits(&model), held(&[("renamed", &[1, 3])]));
}

#[test]
fn join_keeps_both_typed_texts() {
    let mut model = model("one");
    model.apply(SplitAction::Select(3));
    model.apply(SplitAction::Add);
    model.apply(SplitAction::Rename(1, "two".to_owned()));
    model.apply(SplitAction::Join(1));
    assert_eq!(commits(&model), held(&[("one\n\ntwo", &[1, 2, 3])]));
}

#[test]
fn undo_after_a_dropped_card_leaves_its_blocks_with_their_present_holder() {
    let mut model = model("one");
    model.apply(SplitAction::Select(2));
    model.apply(SplitAction::Add);
    model.apply(SplitAction::Rename(1, "two".to_owned()));
    model.suggest(LISTED, suggestion(&[("a", &[1, 2, 3])])).expect("suggest");
    model.apply(SplitAction::Join(1));
    model.apply(SplitAction::UndoSuggestion);
    assert_eq!(commits(&model), held(&[("one\n\ntwo", &[1, 2, 3])]));
}

#[test]
fn a_list_changed_meanwhile_refuses_the_suggestion() {
    let mut model = model("kept");
    model.relist(listing("2222222222222222222222222222222222222222"));
    assert!(model.require_listing(LISTED).is_err());
    assert!(model.suggest(LISTED, suggestion(&[("a", &[1, 2, 3])])).is_err());
    assert_eq!(commits(&model), held(&[("kept", &[1, 2, 3])]));
}

#[test]
fn a_closed_plan_stays_until_the_listed_changes_differ() {
    let worktree = std::path::Path::new("/work/tree");
    let mut plans = SplitPlans::default();
    let mut plan = model("mine");
    plan.apply(SplitAction::Rename(0, "typed".to_owned()));
    plans.keep(worktree, Some(plan));

    let mut kept = plans.resume(worktree).expect("the closed plan");
    assert!(!kept.relist(listing(LISTED)));
    assert_eq!(commits(&kept), held(&[("typed", &[1, 2, 3])]));
    assert!(kept.relist(listing("2222222222222222222222222222222222222222")));
}
