use gitvane_gpui::copy;
use gitvane_gpui::model::{
    PlanContext, PlanEffect, PlanSeed, PlanSourceKind, PullRequestBarAction, PullRequestBarEffect,
    PullRequestBarState, PullRequestHead, StackPlanModel,
};

use crate::pull_request_support::{listed_rows, pull_request};

const BRANCH: &str = "feature/parser";

fn seed(branch: &str) -> PlanSeed {
    PlanSeed { branch: branch.to_owned(), title: "Add the parser".to_owned() }
}

fn context() -> PlanContext<'static> {
    PlanContext { branches: vec![BRANCH], commits: Vec::new(), owned: Default::default() }
}

#[test]
fn the_pull_request_bar_starts_a_stack_from_the_pull_request_branch() {
    let mut row = listed_rows(vec![pull_request(7, false)]).remove(0);
    row.head = Some(PullRequestHead { branch: Some(BRANCH.to_owned()), oid: "head".to_owned() });
    let mut bar = PullRequestBarState::default();
    let effect = bar.apply(PullRequestBarAction::StartStack, &row, true);
    let PullRequestBarEffect::StartStack(started) = effect else {
        panic!("no stack start: {effect:?}");
    };
    assert_eq!((started.branch, started.title), (BRANCH.to_owned(), row.title.clone()));

    row.head = None;
    assert!(matches!(
        bar.apply(PullRequestBarAction::StartStack, &row, true),
        PullRequestBarEffect::Refused(reason) if reason == copy::PR_START_STACK_UNAVAILABLE
    ));
}

#[test]
fn a_seeded_plan_opens_with_the_branch_as_its_layer() {
    let mut model = StackPlanModel::default();
    assert_eq!(model.loaded(None), PlanEffect::Unchanged);
    model.seed(seed(BRANCH));
    model.opened("main".to_owned()).unwrap();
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
    model.opened("main".to_owned()).unwrap();
    model.seed(seed("feature/other"));
    assert!(model.opened("main".to_owned()).is_err());
    assert_eq!(model.view(&context()).unwrap().layers[0].picked_branch, BRANCH);
}
