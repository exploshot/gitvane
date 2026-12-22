use std::cell::Cell;
use std::rc::Rc;

use gitvane_gpui::atoms::ActionHandler;
use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    DEPENDENCIES_REF_BASE_SELECTOR, DEPENDENCIES_REF_HEAD_SELECTOR, SWITCHER_TITLE_SELECTOR,
    choice_id, graph_heat_metric_id,
};
use gitvane_gpui::messages::MessageSeverity;
use gitvane_gpui::model::{
    CommandKind, CommandReport, CommandsModel, DependencyAction, DependencyInventoryView,
    DependencyRefsView, GraphHeat, GraphInsights, RefSide,
};
use gitvane_gpui::organisms::{
    DependencySidebar, GraphInsightsProps, dependency_sidebar, graph_insights,
};
use gpui::prelude::*;
use gpui::{App, Context, Entity, Render, TestAppContext, Window, div};
use gpui_component::input::InputState;
use shared_types::repository_insights::{
    GRAPH_HEAT_RANGE_LIMIT, GraphHeatMetric, GraphHeatPoint, GraphHeatRange,
};
use shared_types::{RemoteEntry, RepositoryCommandOptions};

use crate::{click_support, support};

const SNAPSHOT: &str = "snapshot";
const BRANCH: &str = "main";
const TRACKING: &str = "refs/remotes/origin/main";

fn commands_with_success() -> CommandsModel {
    let mut commands = CommandsModel::default();
    commands.set_options(RepositoryCommandOptions::default());
    let report = CommandReport {
        tone: MessageSeverity::Info,
        summary: "Pulled".into(),
        details: vec![copy::pull_upstream(TRACKING)],
    };
    commands.record_pull_outcome(Some(BRANCH), &report);
    assert_eq!(commands.pull_outcome_for(Some(BRANCH)).len(), 1);
    commands
}

#[test]
fn remote_folder_skip_copy_includes_unresolved_rows() {
    assert_eq!(
        copy::folder_subject("topic", 2, Some("origin"), 1),
        "2 branches in topic on remote origin, 1 skipped (remote HEAD, unresolved row or no commit)"
    );
}

struct RefsHost {
    filter: Entity<InputState>,
    side: RefSide,
}

impl Render for RefsHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let on_action: ActionHandler<DependencyAction> = Rc::new(|_, _| {});
        div().size_full().child(dependency_sidebar(
            DependencySidebar {
                view: &DependencyInventoryView::default(),
                comparing: true,
                group_by_risk: false,
                refs: Some(DependencyRefsView {
                    base: Some("base".into()),
                    head: "head".into(),
                    menu: Some(self.side),
                    choices: vec![(0, BRANCH.into())],
                }),
                ref_filter: Some(self.filter.clone()),
                config_available: false,
            },
            &on_action,
        ))
    }
}

#[test]
fn dependency_ref_pickers_omit_the_duplicate_inner_heading() {
    for (side, selector) in [
        (RefSide::Base, DEPENDENCIES_REF_BASE_SELECTOR),
        (RefSide::Head, DEPENDENCIES_REF_HEAD_SELECTOR),
    ] {
        let mut cx = TestAppContext::single();
        cx.update(gpui_component::init);
        let (_, window) = cx.add_window_view(move |window, cx| RefsHost {
            filter: cx.new(|cx| InputState::new(window, cx)),
            side,
        });
        support::redraw(window);
        assert!(support::bounds(window, choice_id(selector, 0).to_string()).is_some());
        assert!(support::bounds(window, SWITCHER_TITLE_SELECTOR.to_owned()).is_none());
    }
}

#[test]
fn starting_another_pull_clears_success_even_when_it_never_completes() {
    let mut commands = commands_with_success();
    let remotes = vec![RemoteEntry {
        name: "origin".into(),
        sanitized_url: "https://example.test/repo.git".into(),
    }];
    commands.run(CommandKind::Pull, &remotes, Some(BRANCH)).unwrap();
    assert_eq!(commands.running(), Some(CommandKind::Pull));
    assert!(commands.pull_outcome_for(Some(BRANCH)).is_empty());
    commands.finish();
    assert!(commands.pull_outcome_for(Some(BRANCH)).is_empty());
}

#[test]
fn failed_heat_ranges_wait_for_a_changed_span_without_repeating_the_failure_notice() {
    let mut heat = GraphHeat::default();
    heat.select(Some(GraphHeatMetric::Churn));
    let request = heat.plan(SNAPSHOT, 0..10).unwrap();
    assert!(heat.is_wanted(&request));
    assert!(heat.first_failure(&request));
    for _ in 0..GRAPH_HEAT_RANGE_LIMIT {
        assert_eq!(heat.plan(SNAPSHOT, 0..10), None);
        assert!(!heat.first_failure(&request));
    }
    let newer = heat.plan(SNAPSHOT, 10..20).unwrap();
    assert!(!heat.first_failure(&request));
    assert!(heat.is_wanted(&newer));
    assert!(!heat.first_failure(&newer));
    assert_eq!(heat.plan(SNAPSHOT, 10..20), None);
    let returned = heat.plan(SNAPSHOT, 0..10).unwrap();
    assert_eq!(returned, request);
    assert!(!heat.first_failure(&returned));
    let capped_span = 0..u64::from(GRAPH_HEAT_RANGE_LIMIT);
    let capped = heat.plan(SNAPSHOT, capped_span.clone()).unwrap();
    assert!(!heat.first_failure(&capped));
    assert_eq!(heat.plan(SNAPSHOT, capped_span), None);
    assert_eq!(heat.plan(SNAPSHOT, 0..u64::from(GRAPH_HEAT_RANGE_LIMIT) + 1), Some(capped));
    let refreshed = heat.plan("new snapshot", 0..10).unwrap();
    assert!(heat.first_failure(&refreshed));
    assert_eq!(heat.plan("new snapshot", 0..10), None);
    heat.select(Some(GraphHeatMetric::FilesChanged));
    let changed_metric = heat.plan("new snapshot", 0..10).unwrap();
    assert!(heat.first_failure(&changed_metric));
    assert_eq!(heat.plan("new snapshot", 0..10), None);
    assert_eq!(heat.plan("empty snapshot", 0..0), None);
    assert!(!heat.is_wanted(&changed_metric));
}

struct HeatHost {
    state: GraphInsights,
    heat: GraphHeat,
    chosen: Rc<Cell<Option<GraphHeatMetric>>>,
}

impl Render for HeatHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let chosen = self.chosen.clone();
        div().size_full().children(graph_insights(&GraphInsightsProps {
            state: &self.state,
            on_toggle: &(Rc::new(|_: &mut App| {}) as _),
            on_pick: &(Rc::new(|_, _: &mut App| {}) as _),
            on_clear: &(Rc::new(|_: &mut App| {}) as _),
            heat: &self.heat,
            on_metric: &(Rc::new(move |metric, _: &mut App| chosen.set(metric)) as _),
        }))
    }
}

#[test]
fn failed_date_map_keeps_the_active_heat_control_available() {
    let mut state = GraphInsights::default();
    state.toggle();
    state.begin_load();
    state.finish_load(None);
    let mut heat = GraphHeat::default();
    heat.select(Some(GraphHeatMetric::Churn));
    assert!(state.is_enabled());
    assert_eq!(heat.metric(), Some(GraphHeatMetric::Churn));
    let chosen = Rc::new(Cell::new(heat.metric()));
    let observed = chosen.clone();
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (_, window) = cx.add_window_view(move |_, _| HeatHost { state, heat, chosen });
    support::redraw(window);
    assert!(support::bounds(window, graph_heat_metric_id(1).to_string()).is_some());
    click_support::click(window, graph_heat_metric_id(0).to_string());
    assert_eq!(observed.get(), None);
}

#[test]
fn reselecting_the_active_heat_metric_keeps_cached_values() {
    let mut heat = GraphHeat::default();
    heat.select(Some(GraphHeatMetric::Churn));
    heat.plan(SNAPSHOT, 0..1).unwrap();
    let range = GraphHeatRange {
        snapshot: SNAPSHOT.into(),
        start: 0,
        metric: GraphHeatMetric::Churn,
        points: vec![GraphHeatPoint { position: 0, value: 100 }],
    };
    assert_eq!(range.points.len(), 1);
    heat.apply(range);
    let before = heat.percent(SNAPSHOT, 0).unwrap();
    heat.select(Some(GraphHeatMetric::Churn));
    assert_eq!(heat.percent(SNAPSHOT, 0), Some(before));
    assert!(heat.plan(SNAPSHOT, 0..1).is_none());
}
