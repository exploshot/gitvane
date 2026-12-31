use gitvane_core::issue_intake::{IssueCursor, IssueListing};
use gitvane_gpui::copy;
use gitvane_gpui::model::{IssueFilter, IssueOrigin, IssuesBody, IssuesModel, hover_key};
use shared_types::provider::{
    ProviderIssue, ProviderIssuePage, ProviderKind, ProviderRepository, ProviderRequestState,
};
use shared_types::{
    TrackerConnection, TrackerField, TrackerIssuePreview, TrackerProject, TrackerSource,
    TrackerStateCategory,
};

const CONNECTION: &str = "yt";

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
        project: TrackerProject { key: "PROJ".to_owned(), name: "PROJ".to_owned(), icon: None },
        issue_type: None,
        state: Some(TrackerField { name: "Open".to_owned(), color: None }),
        state_category: category,
        priority: None,
        assignees: Vec::new(),
        labels: Vec::new(),
        more_assignees: false,
        more_labels: false,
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
            issue("PROJ-2", "Beta", TrackerStateCategory::Open, Some(40)),
            issue("PROJ-1", "Alpha", TrackerStateCategory::Open, Some(30)),
            issue("PROJ-3", "Gamma", TrackerStateCategory::InProgress, Some(20)),
        ],
        connections: vec![connection()],
        linked,
        failures: Vec::new(),
        stale: false,
        cursor: IssueCursor::new(),
    }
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
fn the_same_issue_key_on_two_connections_resolves_to_its_own_row() {
    let mut incoming = listing(true);
    let mut twin = issue("PROJ-1", "Alpha twin", TrackerStateCategory::Open, Some(30));
    twin.connection_id = "jira".to_owned();
    incoming.issues.push(twin);
    let mut model = IssuesModel::default();
    let generation = model.begin_refresh();
    assert!(model.apply(generation, incoming, false));
    let first = model.index_of(&hover_key(CONNECTION, "PROJ-1"));
    let second = model.index_of(&hover_key("jira", "PROJ-1"));
    assert!(first.is_some() && second.is_some());
    assert_ne!(first, second);
    assert!(model.index_of("PROJ-1").is_none());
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
            more_assignees: false,
            more_labels: false,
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
fn an_interrupted_provider_issue_load_resumes_and_a_late_page_keeps_the_complete_details() {
    let mut model = loaded(true);
    let (listed, _) = model.begin_provider().expect("provider listing");
    model.apply_provider(listed, provider_batch(&[1], None), false);
    let index = model.index_of(&hover_key("gh", "#1")).expect("provider row");
    let (generation, repository, number) =
        model.begin_provider_detail(index).expect("first detail load");
    let mut page = provider_batch(&[number], None).expect("page").1.items.remove(0);
    let details = shared_types::IssueDetails {
        jira: None,
        description: None,
        comments: Some(Vec::new()),
        linked_issues: None,
        linked_pull_requests: None,
        partial: true,
    };
    page.details = Some(details.clone());
    model.apply_provider_comment_page(generation, &page);

    let (resumed, ..) = model.begin_provider_detail(index).expect("partial details load again");
    assert_eq!(repository.connection_id, "gh");
    let mut complete = page.clone();
    complete.details = Some(shared_types::IssueDetails {
        linked_issues: Some(Vec::new()),
        linked_pull_requests: Some(Vec::new()),
        partial: false,
        ..details
    });
    model.apply_provider_detail(resumed, &complete);
    model.apply_provider_comment_page(resumed, &page);

    assert!(model.begin_provider_detail(index).is_none());

    model.select(index);
    let shown = |model: &IssuesModel| {
        model.visible()[index].details.as_ref().is_some_and(|kept| kept.comments.is_some())
    };
    model.begin_refresh();
    let (refreshed, _) = model.begin_provider().expect("provider refresh");
    model.apply_provider(refreshed, provider_batch(&[1], None), false);
    assert!(shown(&model));
    assert_eq!(model.outdated_provider_detail(), None);

    let mut changed = provider_batch(&[1], None).expect("page");
    changed.1.items[0].comment_count = Some(1);
    model.begin_refresh();
    let (refreshed, _) = model.begin_provider().expect("provider refresh");
    model.apply_provider(refreshed, Some(changed), false);
    assert!(shown(&model));
    assert_eq!(model.outdated_provider_detail(), Some(index));
}

#[test]
fn jira_builder_escapes_selected_values_and_composes_them_with_project_and_sprint() {
    use gitvane_gpui::model::triage::{Facet, Filters};
    use store::jira_triage::Snapshot;
    let mut tickets = listing(true).issues;
    tickets[0].labels = vec![r#"a" OR project = "b"#.to_owned()];
    let views = [Snapshot { issues: tickets, ..Snapshot::default() }];
    let mut filters = Filters::default();
    assert!(filters.set_project("PROJ"));
    assert!(!filters.set_project("PROJ OR project=ALL"));
    let label =
        Facet::Label.choices(&views).into_iter().find(|item| item.label.starts_with('a')).unwrap();
    let sprint = Facet::Sprint
        .choices(&views)
        .into_iter()
        .find(|item| item.label == copy::TRIAGE_ACTIVE.as_str())
        .unwrap();
    filters.selected.insert(Facet::Sprint, sprint);
    filters.selected.insert(Facet::Label, label);
    assert_eq!(
        filters.query(),
        r#"project = "PROJ" AND labels = "a\" OR project = \"b" AND sprint in openSprints()"#
    );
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
    assert_eq!(rows(&model), ["PROJ-2", "PROJ-1", "#5"]);
    assert!(model.cached_tracker && model.cached_provider);
    assert!(model.next_provider_page().is_none());
    assert!(model.apply_failed(tracker, false));
    assert!(!model.apply_provider(generation, provider_batch(&[6], Some("next")), false));
    assert!(!model.cached_provider);
    assert_eq!(model.next_provider_page().expect("continuation").1.as_deref(), Some("next"));
    model.set_source(Some(IssueOrigin::Jira));
    assert_eq!(rows(&model), ["PROJ-2", "PROJ-1"]);
    assert!(!model.seed_tracker(tracker, listing(true)));
    model.set_source(None);
    assert_eq!(rows(&model), ["PROJ-2", "PROJ-1", "#6"]);
}

#[test]
fn following_the_cursor_preserves_unsent_drafts() {
    let mut model = loaded(true);
    let _ = model.select(0);
    model.set_comment("keep".to_owned());
    model.pull_request_url = "https://example.org".to_owned();
    assert!(!model.can_follow_cursor());
    let _ = model.select(0);
    assert_eq!(model.comment(), "keep");
    assert_eq!(model.pull_request_url, "https://example.org");
    let target = model.selected().expect("selected").clone();
    model.settle_comment(&target, "posted earlier");
    let _ = model.select(1);
    assert_eq!(model.comment(), "");
    let _ = model.select(0);
    assert_eq!(model.comment(), "keep");
    model.set_comment("keep and this too".to_owned());
    model.settle_comment(&target, "keep");
    assert_eq!(model.comment(), "and this too");
    model.settle_comment(&target, "and this");
    assert_eq!(model.comment(), "too");
    model.settle_comment(&target, "too");
    model.clear_pull_request();
    assert!(model.can_follow_cursor());
}

#[test]
fn jira_preview_only_accepts_supported_bounded_images() {
    use gitvane_gpui::runtime::jira_media::previewable;
    for name in ["screenshot.jpg", "screen.PNG", "capture.webp", "export.JPEG", "test.gif"] {
        assert!(previewable(name, 144735));
    }
    for name in ["file.pdf", "script.svg", "test.mp4.exe", "unknown", "clip.MP4", "bug.mkv"] {
        assert!(!previewable(name, 1));
    }
    assert!(!previewable("large.jpeg", 16 * 1024 * 1024 + 1));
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

#[test]
fn a_stored_issue_detail_shows_with_its_age_and_is_still_asked_for_again() {
    let mut model = loaded(true);
    let (listed, _) = model.begin_provider().expect("provider listing");
    model.apply_provider(listed, provider_batch(&[1], None), false);
    let index = model.index_of(&hover_key("gh", "#1")).expect("provider row");
    let (generation, _, number) = model.begin_provider_detail(index).expect("first detail load");
    let mut stored = provider_batch(&[number], None).expect("page").1.items.remove(0);
    stored.details = Some(shared_types::IssueDetails {
        jira: None,
        description: None,
        comments: Some(Vec::new()),
        linked_issues: Some(Vec::new()),
        linked_pull_requests: Some(Vec::new()),
        partial: false,
    });
    model.apply_stored_detail(generation, &stored, 0);
    model.select(index);

    assert!(model.visible()[index].details.is_some());
    let notice = model.stored_notice(3_600).expect("age of the stored copy");
    assert!(notice.contains("Stored copy from 1h ago"), "{notice}");
    assert!(model.begin_provider_detail(index).is_some());
}

#[test]
fn a_stored_detail_opened_again_after_another_keeps_its_age_and_is_asked_again() {
    let mut model = loaded(true);
    let (listed, _) = model.begin_provider().expect("provider listing");
    model.apply_provider(listed, provider_batch(&[1, 2], None), false);
    let open = |model: &mut IssuesModel, id: &str, fetched: i64| {
        let index = model.index_of(&hover_key("gh", id)).expect("provider row");
        model.select(index);
        let (generation, _, number) = model.begin_provider_detail(index).expect("detail load");
        let mut stored = provider_batch(&[number], None).expect("page").1.items.remove(0);
        stored.details = Some(shared_types::IssueDetails {
            jira: None,
            description: None,
            comments: Some(Vec::new()),
            linked_issues: Some(Vec::new()),
            linked_pull_requests: Some(Vec::new()),
            partial: false,
        });
        model.apply_stored_detail(generation, &stored, fetched);
    };
    open(&mut model, "#1", 0);
    open(&mut model, "#2", 3_000_000);

    let index = model.index_of(&hover_key("gh", "#1")).expect("provider row");
    model.select(index);
    assert!(model.begin_provider_detail(index).is_some());
    let notice = model.stored_notice(3_600).expect("age of the stored copy");
    assert!(notice.contains("Stored copy from 1h ago"), "{notice}");
}
