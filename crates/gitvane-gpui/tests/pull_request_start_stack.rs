use gitvane_gpui::copy;
use gitvane_gpui::model::{
    PlanContext, PlanEffect, PlanSeed, PlanSourceKind, PullRequestBarAction, PullRequestBarEffect,
    PullRequestBarState, PullRequestHead, StackPlanModel,
};
use shared_types::{BranchRef, RefKind};

use crate::pull_request_support::{listed_rows, pull_request};

const BRANCH: &str = "feature/parser";
const HEAD: &str = "head";
const OTHER_TIP: &str = "other";

fn seed(branch: &str) -> PlanSeed {
    PlanSeed {
        branch: branch.to_owned(),
        title: "Add the parser".to_owned(),
        head_oid: HEAD.to_owned(),
    }
}

fn local(name: &str, tip: &str) -> BranchRef {
    BranchRef {
        name: name.to_owned(),
        full_name: format!("refs/heads/{name}"),
        kind: RefKind::LocalBranch,
        remote_name: None,
        target_sha: tip.to_owned(),
        is_head: false,
        upstream: None,
        upstream_gone: None,
        ahead: 0,
        behind: 0,
        conflicted: false,
    }
}

fn head(from_fork: bool) -> PullRequestHead {
    PullRequestHead { branch: Some(BRANCH.to_owned()), oid: HEAD.to_owned(), from_fork }
}

fn branches() -> [BranchRef; 2] {
    [local(BRANCH, HEAD), local("feature/other", HEAD)]
}

fn context() -> PlanContext<'static> {
    PlanContext { branches: vec![BRANCH], commits: Vec::new(), owned: Default::default() }
}

#[test]
fn the_pull_request_bar_starts_a_stack_from_the_pull_request_branch() {
    let mut row = listed_rows(vec![pull_request(7, false)]).remove(0);
    row.head = Some(head(false));
    let mut bar = PullRequestBarState::default();
    let effect = bar.apply(PullRequestBarAction::StartStack, &row, true);
    let PullRequestBarEffect::StartStack(started) = effect else {
        panic!("no stack start: {effect:?}");
    };
    assert_eq!((started.branch, started.title), (BRANCH.to_owned(), row.title.clone()));

    row.head = None;
    assert!(matches!(
        bar.apply(PullRequestBarAction::StartStack, &row, true),
        PullRequestBarEffect::Refused(reason) if reason == copy::PR_START_STACK_UNAVAILABLE.as_str()
    ));
}

#[test]
fn a_fork_pull_request_starts_no_stack() {
    let mut row = listed_rows(vec![pull_request(7, false)]).remove(0);
    row.head = Some(head(true));
    let effect = PullRequestBarState::default().apply(PullRequestBarAction::StartStack, &row, true);
    assert!(matches!(effect, PullRequestBarEffect::Failed(_)), "{effect:?}");
}

#[test]
fn a_local_branch_at_another_commit_is_not_taken_for_the_pull_request() {
    let mut model = StackPlanModel::default();
    model.loaded(None);
    model.seed(seed(BRANCH));
    assert!(model.opened("main".to_owned(), &[local(BRANCH, OTHER_TIP)]).is_err());
    assert_eq!(model.view(&context()).unwrap().layers[0].picked_branch, "");
}

#[test]
fn a_dropped_seed_does_not_fill_a_later_plan() {
    let mut model = StackPlanModel::default();
    model.loaded(None);
    model.seed(seed(BRANCH));
    model.drop_seed();
    model.opened("main".to_owned(), &[local(BRANCH, HEAD)]).unwrap();
    assert_eq!(model.view(&context()).unwrap().layers[0].picked_branch, "");
}

#[test]
fn a_seeded_plan_opens_with_the_branch_as_its_layer() {
    let mut model = StackPlanModel::default();
    assert_eq!(model.loaded(None), PlanEffect::Unchanged);
    model.seed(seed(BRANCH));
    model.opened("main".to_owned(), &branches()).unwrap();
    let view = model.view(&context()).unwrap();
    assert_eq!(view.name, "Add the parser");
    assert_eq!(view.layers.len(), 1);
    assert_eq!(view.layers[0].kind, PlanSourceKind::Existing);
    assert_eq!(view.layers[0].picked_branch, BRANCH);
    assert!(view.ready);
}

#[test]
fn another_pull_request_does_not_replace_the_draft() {
    let mut model = StackPlanModel::default();
    model.loaded(None);
    model.seed(seed(BRANCH));
    model.opened("main".to_owned(), &branches()).unwrap();
    model.seed(seed("feature/other"));
    assert!(model.opened("main".to_owned(), &branches()).is_err());
    assert_eq!(model.view(&context()).unwrap().layers[0].picked_branch, BRANCH);
}
