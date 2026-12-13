use gitvane_core::issue_intake::{IssueCursor, IssueListing, SourceFailure, SourceFailureReason};
use gitvane_gpui::copy;
use gitvane_gpui::model::{
    IssueFilter, IssueOrigin, IssueSort, IssueStateFilter, IssuesAction, IssuesBody, IssuesModel,
    failure_detail, hover_key,
};
use shared_types::provider::{
    ProviderIssue, ProviderIssuePage, ProviderKind, ProviderRepository, ProviderRequestState,
};
use shared_types::{
    BranchCreateRequest, TrackerConnection, TrackerField, TrackerIssueListFailure,
    TrackerIssuePreview, TrackerProject, TrackerSource, TrackerStateCategory,
};
use workspace_runtime::mutations::MutationOperation;

const CONNECTION: &str = "yt";
const SOURCE: (&str, &str) = (CONNECTION, "NGG");
const NEXT_OFFSET: u32 = 20;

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
            issue("NGG-2", "Beta", TrackerStateCategory::Open, Some(40)),
            issue("NGG-1", "Alpha", TrackerStateCategory::Open, Some(30)),
            issue("NGG-3", "Gamma", TrackerStateCategory::InProgress, Some(20)),
        ],
        connections: vec![connection()],
        linked,
        failures: Vec::new(),
        stale: false,
        cursor: IssueCursor::new(),
    }
}

fn more() -> IssueCursor {
    IssueCursor::from([((SOURCE.0.to_owned(), SOURCE.1.to_owned()), NEXT_OFFSET)])
}

fn population(category: Option<TrackerStateCategory>) -> usize {
    listing(true)
        .issues
        .iter()
        .filter(|issue| category.is_none_or(|wanted| issue.state_category == wanted))
        .count()
}

fn loaded(linked: bool) -> IssuesModel {
    let mut model = IssuesModel::default();
    let generation = model.begin_refresh();
    assert!(model.apply(generation, listing(linked), false));
    model
}

fn rows(model: &IssuesModel) -> Vec<String> {
    match model.body() {
        IssuesBody::Rows(rows) => rows.into_iter().map(|row| row.id).collect(),
        other => panic!("expected rows, got {other:?}"),
    }
}

#[test]
fn clicking_a_jira_issue_moves_the_highlight_and_keyboard_cursor() {
    use gitvane_gpui::model::CardMove;

    let mut model = IssuesModel::default();
    let mut page = listing(true);
    page.connections[0].source = TrackerSource::Jira;
    let generation = model.begin_refresh();
    assert!(model.apply(generation, page, false));
    model.move_cursor(CardMove::First);
    assert_eq!(model.cursor_index(), Some(0));

    let _ = model.select(1);
    assert_eq!(model.selected_index(), Some(1));
    assert_eq!(model.cursor_index(), Some(1));
    let IssuesBody::Rows(rows) = model.body() else { panic!("expected issues") };
    assert_eq!(
        rows.iter().filter(|row| row.cursor).map(|row| row.id.as_str()).collect::<Vec<_>>(),
        ["NGG-1"]
    );

    model.move_cursor(CardMove::Previous);
    assert_eq!(model.cursor_index(), Some(0));
    let _ = model.select(1);
    model.set_sort(IssueSort::Title);
    assert_eq!(model.selected_index(), Some(0));
    assert_eq!(model.cursor_index(), Some(0));
}

#[test]
fn rows_sort_by_updated_then_title_then_id() {
    let mut model = loaded(true);
    assert!(population(Some(TrackerStateCategory::Open)) > 1);
    assert_eq!(rows(&model).len(), population(Some(TrackerStateCategory::Open)));
    assert_eq!(rows(&model), ["NGG-2", "NGG-1"]);
    model.set_sort(IssueSort::Title);
    assert_eq!(model.sort(), IssueSort::Title);
    assert_eq!(rows(&model), ["NGG-1", "NGG-2"]);
    model.set_sort(IssueSort::Id);
    assert_eq!(model.sort(), IssueSort::Id);
    assert_eq!(rows(&model), ["NGG-1", "NGG-2"]);
}

#[test]
fn state_filter_and_search_narrow_the_rows() {
    let mut model = loaded(true);
    assert_eq!(model.state(), IssueStateFilter::Open);
    let open = population(Some(TrackerStateCategory::Open));
    assert!(open > 0 && open < population(None));
    assert_eq!(rows(&model).len(), open);
    model.set_state(IssueStateFilter::InProgress);
    assert_eq!(model.state(), IssueStateFilter::InProgress);
    assert_eq!(rows(&model), ["NGG-3"]);
    model.set_draft("gam".to_owned());
    assert_eq!(rows(&model), ["NGG-3"]);
    model.set_draft("nothing matches".to_owned());
    assert_eq!(model.body(), IssuesBody::Filtered(population(None)));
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
            branch_name: "issue/NGG-2-beta".to_owned(),
            start_point: "HEAD".to_owned()
        }
    );
    assert!(model.start_work(population(Some(TrackerStateCategory::Open))).is_none());
}

#[test]
fn unlinked_repository_offers_each_connection_to_link() {
    let mut model = loaded(false);
    model.set_draft("unrelated search".to_owned());
    model.set_prefix(" ngg ".to_owned());
    let IssuesBody::Unlinked(connections) = model.body() else {
        panic!("expected connection rows");
    };
    assert_eq!(connections.len(), listing(false).connections.len());
    assert_eq!(connections[0].actions, [(IssuesAction::Link(0), copy::ISSUE_LINK)]);
    assert!(!model.linked());
    assert_eq!(
        model.link_target(0).and_then(Result::ok),
        Some((CONNECTION.to_owned(), SOURCE.1.to_owned()))
    );
    model.set_prefix("1x".to_owned());
    assert!(model.link_target(0).is_some_and(|target| target.is_err()));
    model.set_prefix(String::new());
    assert!(model.link_target(0).is_some_and(|target| target.is_err()));
    model.clear_prefix();
    assert_eq!(model.prefix(), "");
    assert_eq!(model.draft(), "unrelated search");
    assert!(model.link_target(listing(false).connections.len()).is_none());
}

#[test]
fn missing_connection_and_loading_have_their_own_notices() {
    let mut model = IssuesModel::default();
    let generation = model.begin_refresh();
    assert_eq!(model.body(), IssuesBody::Loading);
    let mut empty = listing(true);
    empty.connections.clear();
    assert!(model.apply(generation, empty, false));
    assert_eq!(model.body(), IssuesBody::Unconnected);
}

#[test]
fn the_no_connection_notice_holds_while_the_provider_loads() {
    let mut model = IssuesModel::default();
    let generation = model.begin_refresh();
    let mut empty = listing(true);
    empty.connections.clear();
    assert!(model.apply(generation, empty, false));
    let Some((provider_generation, None)) = model.begin_provider() else {
        panic!("expected a first provider page");
    };
    assert_eq!(model.body(), IssuesBody::Unconnected);
    model.apply_provider(provider_generation, None, false);
    assert_eq!(model.body(), IssuesBody::Unconnected);
}

#[test]
fn load_more_appends_and_clears_the_cursor() {
    let mut model = loaded(true);
    let generation = model.begin_refresh();
    let mut first = listing(true);
    first.cursor = more();
    assert!(model.apply(generation, first, false));
    let Some((generation, cursor)) = model.begin_more() else {
        panic!("expected a next page");
    };
    assert_eq!(cursor, more());
    let mut second = listing(true);
    second.issues = vec![issue("NGG-4", "Delta", TrackerStateCategory::Open, None)];
    assert!(model.apply(generation, second, true));
    assert!(model.begin_more().is_none());
    assert_eq!(rows(&model).len(), population(Some(TrackerStateCategory::Open)) + 1);
}

#[test]
fn only_the_latest_load_is_applied() {
    let mut model = loaded(true);
    let stale = model.begin_refresh();
    let latest = model.begin_refresh();
    let shown = model.body();
    let mut replacement = listing(true);
    replacement.issues.truncate(1);
    assert!(!model.apply(stale, listing(true), false));
    assert!(!model.apply_failed(stale, false));
    assert_eq!(model.body(), shown);
    assert!(model.apply(latest, replacement, false));
    assert_eq!(rows(&model).len(), 1);
}

#[test]
fn a_page_cannot_start_while_refreshing_and_closing_drops_inflight_results() {
    let mut model = loaded(true);
    let generation = model.begin_refresh();
    assert!(model.begin_more().is_none());
    model.close();
    assert!(!model.apply(generation, listing(true), false));
}

#[test]
fn a_failed_first_load_withholds_the_empty_notice() {
    let mut model = IssuesModel::default();
    let generation = model.begin_refresh();
    assert_eq!(model.body(), IssuesBody::Loading);
    assert!(model.apply_failed(generation, false));
    assert_eq!(model.body(), IssuesBody::Withheld);
}

#[test]
fn failure_detail_is_user_facing_and_deduplicated() {
    let failures = [
        TrackerIssueListFailure::Network,
        TrackerIssueListFailure::Network,
        TrackerIssueListFailure::RateLimited { retry_after_seconds: 30 },
        TrackerIssueListFailure::InvalidResponseField { field_path: "issues[0]".to_owned() },
    ]
    .map(|reason| SourceFailure {
        connection_id: "jira".to_owned(),
        reason: SourceFailureReason::Tracker(reason),
    });
    let detail = failure_detail(&failures, &[]).unwrap_or_default();
    assert_eq!(detail.matches(copy::ISSUES_FAILURE_NETWORK).count(), 1);
    assert!(detail.contains(&copy::issues_failure_rate_limited(30)));
    assert!(detail.contains(&copy::issues_failure_field("issues[0]")));
    assert!(!detail.contains("RateLimited"));
    assert!(failure_detail(&[], &[]).is_none());
}

#[test]
fn the_same_issue_key_on_two_connections_resolves_to_its_own_row() {
    let mut incoming = listing(true);
    let mut twin = issue("NGG-1", "Alpha twin", TrackerStateCategory::Open, Some(30));
    twin.connection_id = "jira".to_owned();
    incoming.issues.push(twin);
    let mut model = IssuesModel::default();
    let generation = model.begin_refresh();
    assert!(model.apply(generation, incoming, false));
    let first = model.index_of(&hover_key(CONNECTION, "NGG-1"));
    let second = model.index_of(&hover_key("jira", "NGG-1"));
    assert!(first.is_some() && second.is_some());
    assert_ne!(first, second);
    assert!(model.index_of("NGG-1").is_none());
}

fn provider_batch(
    numbers: &[u64],
    next: Option<&str>,
) -> Option<(ProviderRepository, ProviderIssuePage)> {
    let repository = ProviderRepository {
        connection_id: "gh".to_owned(),
        remote_id: "1".to_owned(),
        full_path: "owner/repo".to_owned(),
        web_url: "https://github.com/owner/repo".to_owned(),
        can_write: true,
    };
    let items = numbers
        .iter()
        .map(|number| ProviderIssue {
            number: *number,
            id: number.to_string(),
            title: format!("Provider {number}"),
            author: "octo".to_owned(),
            state: ProviderRequestState::Open,
            assignee: None,
            assignees: Vec::new(),
            labels: Vec::new(),
            source: ProviderKind::GitHub,
            web_url: format!("https://github.com/owner/repo/issues/{number}"),
            updated_at_millis: None,
            description: None,
            comment_count: None,
            details: None,
        })
        .collect();
    let page =
        ProviderIssuePage { items, records: Vec::new(), next_cursor: next.map(str::to_owned) };
    Some((repository, page))
}

#[test]
fn provider_issues_page_filter_by_source_and_mention() {
    let mut model = loaded(true);
    let Some((generation, None)) = model.begin_provider() else {
        panic!("expected a first provider page");
    };
    model.apply_provider(generation, provider_batch(&[1, 2], Some("page-2")), false);
    let Some((generation, Some(cursor))) = model.next_provider_page() else {
        panic!("expected a next provider page");
    };
    assert_eq!(cursor, "page-2");
    model.apply_provider(generation, provider_batch(&[3], None), true);
    assert!(model.next_provider_page().is_none());
    assert_eq!(rows(&model).len(), population(Some(TrackerStateCategory::Open)) + 3);
    model.set_source(Some(IssueOrigin::GitHub));
    assert_eq!(rows(&model), ["#1", "#2", "#3"]);
    model.set_branches(vec!["issue/2-fix".to_owned()]);
    model.set_scope(IssueFilter::Mentioned);
    assert_eq!(rows(&model), ["#2"]);
}

fn mentioned_with_first_page(next: &str) -> IssuesModel {
    let mut model = loaded(true);
    model.set_scope(IssueFilter::Mentioned);
    let Some((generation, None)) = model.begin_provider() else {
        panic!("expected a first provider page");
    };
    model.apply_provider(generation, provider_batch(&[1], Some(next)), false);
    model
}

#[test]
fn a_repeated_provider_cursor_is_reported_once_and_stops_provider_paging() {
    let mut model = mentioned_with_first_page("same");
    let Some((generation, Some(_))) = model.next_provider_page() else {
        panic!("expected a continuation page");
    };
    assert!(model.apply_provider(generation, provider_batch(&[2], Some("same")), true));
    assert!(model.next_provider_page().is_none());
}

#[test]
fn triage_filters_local_details_and_resurfaces_changed_tickets() {
    use gitvane_gpui::model::triage::Inbox;
    use store::jira_triage::Snapshot;

    let mut tickets = listing(true).issues;
    let count = tickets.len();
    assert!(count > 1);
    tickets[0].description_excerpt = Some("Charging session".into());
    let selected = tickets[0].issue_id.clone();
    let mut inbox = Inbox::default();
    inbox.views.push(Snapshot {
        issues: tickets,
        selected: Some(selected.clone()),
        reviewed: [(selected.clone(), 40), ("NGG-1".into(), 29)].into(),
        ..Snapshot::default()
    });
    inbox.activate(None);
    assert_eq!(inbox.rows.len(), count);
    assert_eq!(inbox.current().unwrap().issue_id, selected);
    inbox.hide_reviewed = true;
    inbox.filter();
    assert_eq!(inbox.rows.len(), count - 1);
    assert_eq!(inbox.current().unwrap().issue_id, "NGG-1");
    inbox.query = "BETA charging".into();
    inbox.filter();
    assert!(inbox.current().is_none());
    inbox.views[0].issues[0].updated_at_millis = Some(41);
    inbox.activate(None);
    assert_eq!(inbox.rows.len(), 1);
    assert_eq!(inbox.current().unwrap().issue_id, selected);
}

#[test]
fn jira_builder_escapes_selected_values_and_composes_them_with_project_and_sprint() {
    use gitvane_gpui::model::triage::{Facet, Filters};
    use store::jira_triage::Snapshot;
    let mut tickets = listing(true).issues;
    tickets[0].labels = vec![r#"a" OR project = "b"#.to_owned()];
    let views = [Snapshot { issues: tickets, ..Snapshot::default() }];
    let mut filters = Filters::default();
    assert!(filters.set_project("NGG"));
    assert!(!filters.set_project("NGG OR project=ALL"));
    let label =
        Facet::Label.choices(&views).into_iter().find(|item| item.label.starts_with('a')).unwrap();
    let sprint = Facet::Sprint
        .choices(&views)
        .into_iter()
        .find(|item| item.label == copy::TRIAGE_ACTIVE)
        .unwrap();
    filters.selected.insert(Facet::Sprint, sprint);
    filters.selected.insert(Facet::Label, label);
    assert_eq!(
        filters.query(),
        r#"project = "NGG" AND labels = "a\" OR project = \"b" AND sprint in openSprints()"#
    );
}

#[test]
fn jira_refresh_keeps_the_current_key_or_its_next_surviving_neighbor() {
    use gitvane_gpui::model::triage::{Inbox, resume_after_refresh};
    use store::jira_triage::Snapshot;
    let mut inbox = Inbox::default();
    let mut view = Snapshot { issues: listing(true).issues, ..Snapshot::default() };
    assert!(view.issues.len() >= 3);
    inbox.views.push(view.clone());
    inbox.activate(None);
    inbox.select(1);
    view.issues.rotate_right(1);
    assert_eq!(resume_after_refresh(&inbox, &view).as_deref(), Some("NGG-1"));
    view.issues.retain(|issue| issue.issue_id != "NGG-1");
    assert_eq!(resume_after_refresh(&inbox, &view).as_deref(), Some("NGG-3"));
}

#[test]
fn pending_jira_edits_survive_refresh_without_mutating_the_snapshot() {
    use gitvane_gpui::model::triage::Inbox;
    use shared_types::jira_outbox::{JiraEdit, JiraEntry, JiraField, JiraQueue};
    use shared_types::outbox::OutboxState;
    use store::jira_triage::Snapshot;
    let mut tickets = listing(true).issues;
    tickets[0].details = Some(shared_types::IssueDetails {
        jira: None,
        description: None,
        comments: Some(vec![]),
        linked_issues: None,
        linked_pull_requests: None,
        partial: false,
    });
    let original = tickets[0].clone();
    let mut inbox = Inbox::default();
    inbox.views.push(Snapshot { issues: tickets, ..Snapshot::default() });
    inbox.activate(None);
    let entries = [
        (JiraField::Comment, "reviewed offline"),
        (JiraField::Assignee, "alex"),
        (JiraField::Priority, "Urgent"),
        (JiraField::Status, "Resolved"),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (field, value))| JiraEntry {
        id: index as u64 + 1,
        state: OutboxState::Queued,
        remote: None,
        error: None,
        edit: JiraEdit {
            key: original.issue_id.clone(),
            field,
            base: field.current(&original),
            value: value.into(),
            created_at: 42,
        },
    })
    .collect();
    inbox.set_queue(JiraQueue { entries, ..JiraQueue::default() });
    assert!(inbox.pending(0));
    assert_eq!(inbox.views[0].issues[0], original);
    inbox.views[0].issues[0].summary = "New summary".into();
    inbox.query = "new offline alex urgent resolved".into();
    inbox.activate(None);
    assert_eq!(inbox.rows, vec![0]);
    assert_eq!(inbox.current().expect("pending issue").comment_count, Some(1));
    inbox.set_queue(JiraQueue::default());
    assert!(inbox.rows.is_empty());
    assert!(!inbox.pending(0));
    inbox.query.clear();
    inbox.filter();
    assert_eq!(inbox.current(), Some(&inbox.views[0].issues[0]));
}

#[test]
fn cached_mixed_list_survives_offline_and_accepts_repeated_live_cursor() {
    let mut model = IssuesModel::default();
    let tracker = model.begin_refresh();
    let mut data = listing(true);
    data.connections[0].source = TrackerSource::Jira;
    assert!(model.seed_tracker(tracker, data));
    let (generation, _) = model.begin_provider().expect("forge");
    let (repo, page) = provider_batch(&[5], Some("next")).expect("page");
    model.seed_provider(generation, repo, page, ProviderKind::GitHub);
    assert_eq!(rows(&model), ["NGG-2", "NGG-1", "#5"]);
    assert!(model.cached_tracker && model.cached_provider);
    assert!(model.next_provider_page().is_none());
    assert!(model.apply_failed(tracker, false));
    assert!(!model.apply_provider(generation, provider_batch(&[6], Some("next")), false));
    assert!(!model.cached_provider);
    assert_eq!(model.next_provider_page().expect("continuation").1.as_deref(), Some("next"));
    model.set_source(Some(IssueOrigin::Jira));
    assert_eq!(rows(&model), ["NGG-2", "NGG-1"]);
    assert!(!model.seed_tracker(tracker, listing(true)));
    model.set_source(None);
    assert_eq!(rows(&model), ["NGG-2", "NGG-1", "#6"]);
}

#[test]
fn marks_follow_identity_across_refresh_and_updates_resurface() {
    let mut model = loaded(true);
    let load = model.begin_marks();
    let target = model.target(0).expect("tracker");
    model.apply_mark(target.clone(), Some(40));
    model.apply_marks(load, Default::default());
    model.hide_reviewed = true;
    assert_eq!(rows(&model), ["NGG-1"]);
    let mut fresh = listing(true);
    fresh.issues[0].updated_at_millis = Some(41);
    fresh.issues[1].labels.push("platform".to_owned());
    let generation = model.begin_refresh();
    assert!(model.apply(generation, fresh, false));
    assert_eq!(rows(&model), ["NGG-2", "NGG-1"]);
    assert_eq!(model.reviewed(model.visible()[0]), Some(false));
    model.apply_mark(target, None);
    assert_eq!(model.reviewed(model.visible()[0]), None);
    model.set_draft("PLATFORM".to_owned());
    assert_eq!(rows(&model), ["NGG-1"]);
}

#[test]
fn following_the_cursor_preserves_unsent_drafts() {
    let mut model = loaded(true);
    let _ = model.select(0);
    model.set_comment("keep".to_owned());
    model.set_pull_request_url("https://example.org".to_owned());
    assert!(!model.can_follow_cursor());
    let _ = model.select(0);
    assert_eq!(model.comment(), "keep");
    assert_eq!(model.pull_request_url(), "https://example.org");
    model.clear_comment();
    model.clear_pull_request();
    assert!(model.can_follow_cursor());
}

#[test]
fn jira_refresh_retains_loaded_window_and_selection_until_a_live_result_arrives() {
    let mut full = listing(true);
    full.connections[0].source = TrackerSource::Jira;
    full.issues = (1..=60)
        .map(|id| issue(&format!("NGG-{id}"), "Task", TrackerStateCategory::Open, Some(100 - id)))
        .collect();
    let mut model = IssuesModel::default();
    let first = model.begin_refresh();
    assert!(model.seed_tracker(first, full.clone()));
    let _ = model.select(48);
    let target = model.target(48).unwrap();
    let next = model.begin_refresh();
    let mut partial = full.clone();
    partial.issues.truncate(20);
    partial.cursor = more();
    assert!(!model.seed_tracker(next, partial.clone()));
    assert!(!model.apply(first, partial, false));
    assert!(model.begin_more().is_none());
    assert_eq!(model.refresh_depth()[&(CONNECTION.to_owned(), "NGG".to_owned())], 60);
    assert_eq!(model.presentation().1.len(), 60);
    assert_eq!(model.selected(), Some(&target));
    full.issues.remove(0);
    assert!(model.apply(next, full, false));
    assert_eq!(model.presentation().1.len(), 59);
    assert_eq!(model.selected_index(), Some(47));
    assert!(model.begin_more().is_none());
}

#[test]
fn saved_filter_refresh_preserves_the_viewport_independently_of_selection() {
    use gitvane_gpui::model::triage::Inbox;
    use store::jira_triage::Snapshot;
    let mut inbox = Inbox::default();
    let mut view = Snapshot {
        jql: "project = NGG".into(),
        issues: listing(true).issues,
        ..Snapshot::default()
    };
    inbox.views.push(view.clone());
    inbox.activate(None);
    inbox.select(0);
    view.synced_at = 12;
    assert_eq!(inbox.refresh(view.clone(), 2), Some(2));
    assert_eq!(inbox.views[0].synced_at, 12);
    view.issues.insert(0, issue("NGG-4", "New", TrackerStateCategory::Open, Some(50)));
    assert_eq!(inbox.refresh(view.clone(), 2), Some(3));
    assert_eq!(inbox.current().unwrap().issue_id, "NGG-2");
    view.jql = "project = OTHER".into();
    assert_eq!(inbox.refresh(view, 3), None);
}

#[test]
fn jira_preview_only_accepts_supported_bounded_media() {
    use gitvane_gpui::runtime::jira_media::Media;
    for name in ["screenshot.jpg", "screen.PNG", "capture.webp", "export.JPEG", "test.gif"] {
        assert_eq!(Media::classify(name, 144735), Some(Media::Image));
    }
    for name in ["clip.MP4", "recording.mov", "screen.webm", "bug.mkv"] {
        assert_eq!(Media::classify(name, 64 * 1024 * 1024), Some(Media::Video));
    }
    for name in ["file.pdf", "script.svg", "test.mp4.exe", "unknown"] {
        assert_eq!(Media::classify(name, 1), None);
    }
    assert_eq!(Media::classify("large.jpeg", 16 * 1024 * 1024 + 1), None);
    assert_eq!(Media::classify("large.mp4", 64 * 1024 * 1024 + 1), None);
}

#[test]
fn jira_preview_decodes_real_pixels_and_rejects_mislabeled_data() {
    use gitvane_gpui::runtime::jira_media::decode_image;
    use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};
    let mut png = Vec::new();
    PngEncoder::new(&mut png).write_image(&[1, 2, 3, 255], 1, 1, ExtendedColorType::Rgba8).unwrap();
    let preview = decode_image(png).unwrap();
    assert_eq!(preview.as_bytes(0).unwrap(), &[3, 2, 1, 255]);
    assert!(decode_image(b"<html>Sign in</html>".to_vec()).is_err());
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
        .encode(&[1, 2, 3], 1, 1, ExtendedColorType::Rgb8)
        .unwrap();
    assert_eq!(decode_image(jpeg).unwrap().size(0).width.0, 1);
}
