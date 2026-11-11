use gitvane_core::issue_intake::{IssueListing, work_branch_name};
use gitvane_gpui::copy;
use gitvane_gpui::model::{IssueSort, IssueStateFilter, IssuesAction, IssuesBody, IssuesModel};
use shared_types::{
    BranchCreateRequest, TrackerConnection, TrackerField, TrackerIssuePreview, TrackerProject,
    TrackerSource, TrackerStateCategory,
};
use workspace_runtime::mutations::MutationOperation;

const CONNECTION: &str = "yt";
const EXPECTED_ISSUES: usize = 3;
const EXPECTED_OPEN: usize = 1;
const SLUG_LIMIT: usize = 48;

fn issue(
    id: &str,
    summary: &str,
    category: TrackerStateCategory,
    updated: Option<i64>,
) -> TrackerIssuePreview {
    TrackerIssuePreview {
        connection_id: CONNECTION.to_owned(),
        issue_id: id.to_owned(),
        summary: summary.to_owned(),
        project: TrackerProject { key: "NGG".to_owned(), name: "NGG".to_owned(), icon: None },
        issue_type: None,
        state: Some(TrackerField { name: "Open".to_owned(), color: None }),
        state_category: category,
        priority: None,
        assignees: Vec::new(),
        labels: Vec::new(),
        due_date_millis: None,
        resolved_at_millis: None,
        description_excerpt: None,
        reporter: None,
        created_at_millis: None,
        updated_at_millis: updated,
        linked_issues: Vec::new(),
        subtask_progress: None,
        estimate_minutes: None,
        spent_minutes: None,
        comment_count: None,
        latest_comment: None,
        details: None,
    }
}

fn connection() -> TrackerConnection {
    TrackerConnection {
        connection_id: CONNECTION.to_owned(),
        base_url: "https://tracker.example.com/".to_owned(),
        label: "Tracker".to_owned(),
        source: TrackerSource::YouTrack,
    }
}

fn listing(linked: bool) -> IssueListing {
    IssueListing {
        issues: vec![
            issue("NGG-2", "Beta", TrackerStateCategory::Open, Some(10)),
            issue("NGG-1", "Alpha", TrackerStateCategory::Closed, Some(30)),
            issue("NGG-3", "Gamma", TrackerStateCategory::InProgress, Some(20)),
        ],
        connections: vec![connection()],
        linked,
        failures: Vec::new(),
        stale: false,
        next_offset: None,
    }
}

fn loaded(linked: bool) -> IssuesModel {
    let mut model = IssuesModel::default();
    model.open();
    model.apply(listing(linked), false);
    model
}

fn rows(model: &IssuesModel) -> Vec<String> {
    match model.body() {
        IssuesBody::Rows(rows) => rows.into_iter().map(|row| row.label).collect(),
        other => panic!("expected rows, got {other:?}"),
    }
}

#[test]
fn branch_name_follows_the_vue_work_branch_rules() {
    assert_eq!(
        work_branch_name("NGG-2474", "Issue intake: link/create!").ok().as_deref(),
        Some("issue/NGG-2474-issue-intake-link-create")
    );
    assert_eq!(work_branch_name("NGG-7", "!!!").ok().as_deref(), Some("issue/NGG-7-work"));
    let long = work_branch_name("NGG-7", &"a".repeat(SLUG_LIMIT * 2)).unwrap_or_default();
    assert_eq!(long.len(), "issue/NGG-7-".len() + SLUG_LIMIT);
    assert!(work_branch_name("ngg-7", "x").is_err());
    assert!(work_branch_name("NGG-0", "x").is_err());
    assert!(work_branch_name("7", "x").is_err());
}

#[test]
fn rows_sort_by_updated_then_title_then_id() {
    let mut model = loaded(true);
    assert_eq!(rows(&model).len(), EXPECTED_ISSUES);
    assert_eq!(rows(&model), ["NGG-1", "NGG-3", "NGG-2"]);
    model.cycle_sort();
    assert_eq!(model.sort(), IssueSort::Title);
    assert_eq!(rows(&model), ["NGG-1", "NGG-2", "NGG-3"]);
    model.cycle_sort();
    assert_eq!(model.sort(), IssueSort::Id);
    assert_eq!(rows(&model), ["NGG-1", "NGG-2", "NGG-3"]);
}

#[test]
fn state_filter_and_search_narrow_the_rows() {
    let mut model = loaded(true);
    model.cycle_state();
    assert_eq!(model.state(), IssueStateFilter::Open);
    assert_eq!(rows(&model).len(), EXPECTED_OPEN);
    model.cycle_state();
    model.cycle_state();
    model.cycle_state();
    assert_eq!(model.state(), IssueStateFilter::All);
    model.set_draft("gam".to_owned());
    assert_eq!(rows(&model), ["NGG-3"]);
    model.set_draft("nothing matches".to_owned());
    assert_eq!(model.body(), IssuesBody::Notice(copy::ISSUES_NO_RESULTS));
}

#[test]
fn start_work_plans_a_branch_at_head() {
    let model = loaded(true);
    let Some(Ok(MutationOperation::CreateBranch { request })) = model.start_work(0) else {
        panic!("expected a create branch plan");
    };
    assert_eq!(
        request,
        BranchCreateRequest {
            branch_name: "issue/NGG-1-alpha".to_owned(),
            start_point: "HEAD".to_owned()
        }
    );
    assert!(model.start_work(EXPECTED_ISSUES).is_none());
}

#[test]
fn unlinked_repository_offers_each_connection_to_link() {
    let mut model = loaded(false);
    model.set_draft(" NGG ".to_owned());
    let IssuesBody::Rows(connections) = model.body() else {
        panic!("expected connection rows");
    };
    assert_eq!(connections.len(), 1);
    assert_eq!(connections[0].actions, [(IssuesAction::Link(0), copy::ISSUE_LINK)]);
    assert_eq!(model.link_target(0), Some((CONNECTION.to_owned(), "NGG".to_owned())));
    assert!(model.link_target(1).is_none());
}

#[test]
fn missing_connection_and_loading_have_their_own_notices() {
    let mut model = IssuesModel::default();
    model.open();
    assert_eq!(model.body(), IssuesBody::Loading);
    let mut empty = listing(true);
    empty.connections.clear();
    model.apply(empty, false);
    assert_eq!(model.body(), IssuesBody::Notice(copy::ISSUES_NO_CONNECTION));
}

#[test]
fn load_more_appends_and_clears_the_next_offset() {
    let mut model = loaded(true);
    let mut first = listing(true);
    first.next_offset = Some(20);
    model.apply(first, false);
    assert_eq!(model.next_offset(), Some(20));
    let mut second = listing(true);
    second.issues = vec![issue("NGG-4", "Delta", TrackerStateCategory::Open, None)];
    model.apply(second, true);
    assert_eq!(model.next_offset(), None);
    assert_eq!(rows(&model).len(), EXPECTED_ISSUES + 1);
}
