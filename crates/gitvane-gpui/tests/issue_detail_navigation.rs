use gitvane_core::issue_intake::{IssueCursor, IssueListing};
use gitvane_core::issue_references::ReferenceBinding;
use gitvane_gpui::model::{GITVANE_ISSUE_LINK_SCHEME, IssuesModel, linkify_issue_references};
use gpui::{point, px};
use shared_types::{
    TrackerConnection, TrackerField, TrackerIssuePreview, TrackerProject, TrackerSource,
    TrackerStateCategory,
};

const CONNECTION: &str = "yt";

fn issue(id: &str, summary: &str) -> TrackerIssuePreview {
    TrackerIssuePreview {
        connection_id: CONNECTION.to_owned(),
        issue_id: id.to_owned(),
        summary: summary.to_owned(),
        project: TrackerProject { key: "PROJ".to_owned(), name: "PROJ".to_owned(), icon: None },
        issue_type: None,
        state: Some(TrackerField { name: "Open".to_owned(), color: None }),
        state_category: TrackerStateCategory::Open,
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
        updated_at_millis: None,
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

fn loaded() -> IssuesModel {
    let listing = IssueListing {
        issues: vec![issue("PROJ-1", "Alpha"), issue("PROJ-2", "Beta")],
        connections: vec![connection()],
        linked: true,
        failures: Vec::new(),
        stale: false,
        cursor: IssueCursor::new(),
    };
    let mut model = IssuesModel::default();
    let generation = model.begin_refresh();
    assert!(model.apply(generation, listing, false));
    model
}

#[test]
fn opening_a_linked_issue_from_behind_a_saved_query_resumes_the_saved_query_on_back() {
    let mut model = loaded();
    assert!(!model.saved_query_suspended());
    model.suspend_saved_query();
    model.navigate_to(1);
    assert!(model.pop_trail().is_none());
    assert!(model.saved_query_suspended());
    assert!(model.resume_saved_query());
    assert!(!model.saved_query_suspended());
    assert!(!model.resume_saved_query());
}

#[test]
fn going_back_restores_the_previous_issue_and_its_scroll_offset() {
    let mut model = loaded();
    model.select(0);
    let origin = model.selected().cloned().expect("an issue is selected");
    let offset = point(px(0.0), px(-240.0));
    model.push_trail_entry(origin.clone(), offset);
    model.navigate_to(1);
    assert_ne!(model.selected().cloned(), Some(origin.clone()));
    let (restored_target, restored_offset) = model.pop_trail().expect("a trail entry exists");
    assert_eq!(restored_target, origin);
    assert_eq!(restored_offset, offset);
    assert_eq!(model.position_of(&restored_target), Some(0));
    assert!(model.pop_trail().is_none());
}

#[test]
fn a_recognized_ticket_key_in_text_becomes_an_in_app_link() {
    let prefixes = vec!["PROJ".to_owned()];
    let binding = ReferenceBinding { prefixes: &prefixes, provider_path: None };
    let linked = linkify_issue_references("fixes PROJ-1 today", binding);
    assert_eq!(linked, format!("fixes [PROJ-1]({GITVANE_ISSUE_LINK_SCHEME}PROJ-1) today"));
}

#[test]
fn an_unbound_word_is_left_as_plain_text() {
    let prefixes: Vec<String> = Vec::new();
    let binding = ReferenceBinding { prefixes: &prefixes, provider_path: None };
    let text = "fixes PROJ-1 today";
    assert_eq!(linkify_issue_references(text, binding), text);
}

#[test]
fn a_key_inside_an_inline_code_span_is_left_untouched() {
    let prefixes = vec!["PROJ".to_owned()];
    let binding = ReferenceBinding { prefixes: &prefixes, provider_path: None };
    let text = "see `PROJ-1` for context";
    assert_eq!(linkify_issue_references(text, binding), text);
}

#[test]
fn a_key_inside_a_fenced_code_block_is_left_untouched() {
    let prefixes = vec!["PROJ".to_owned()];
    let binding = ReferenceBinding { prefixes: &prefixes, provider_path: None };
    let text = "```\nPROJ-1\n```";
    assert_eq!(linkify_issue_references(text, binding), text);
}

#[test]
fn a_key_already_used_as_a_markdown_link_label_is_left_untouched() {
    let prefixes = vec!["PROJ".to_owned()];
    let binding = ReferenceBinding { prefixes: &prefixes, provider_path: None };
    let text = "[PROJ-1](https://tracker.example.com/PROJ-1)";
    assert_eq!(linkify_issue_references(text, binding), text);
}

#[test]
fn a_key_inside_a_bare_url_is_left_untouched() {
    let prefixes = vec!["PROJ".to_owned()];
    let binding = ReferenceBinding { prefixes: &prefixes, provider_path: None };
    let text = "see https://tracker.example.com/issue/PROJ-1 for context";
    assert_eq!(linkify_issue_references(text, binding), text);
}

#[test]
fn comment_order_toggle_does_not_change_which_comment_is_expanded() {
    let mut model = loaded();
    model.select(0);
    model.toggle_comment(1);
    assert!(model.comment_expanded().contains(&1));
    model.toggle_comment_order();
    assert!(model.comment_expanded().contains(&1));
    assert!(!model.comment_expanded().contains(&0));
}

#[test]
fn navigating_to_a_different_issue_queues_a_top_scroll_restore() {
    let mut model = loaded();
    model.select(0);
    assert_eq!(model.take_scroll_restore(), Some(point(px(0.0), px(0.0))));
    model.select(0);
    assert_eq!(model.take_scroll_restore(), None);
}

#[test]
fn a_trail_entry_pushed_from_the_async_lookup_path_is_still_reachable_on_back() {
    let mut model = loaded();
    model.select(0);
    let origin = model.selected().cloned().expect("an issue is selected");
    let offset = point(px(0.0), px(-120.0));
    model.push_trail_entry(origin.clone(), offset);
    model.navigate_to(1);
    let (restored_target, restored_offset) = model.pop_trail().expect("a trail entry exists");
    assert_eq!(restored_target, origin);
    assert_eq!(restored_offset, offset);
}

#[test]
fn a_no_break_space_before_a_key_does_not_panic_and_still_links() {
    let prefixes = vec!["PROJ".to_owned()];
    let binding = ReferenceBinding { prefixes: &prefixes, provider_path: None };
    let text = "see\u{a0}PROJ-1 today";
    let linked = linkify_issue_references(text, binding);
    assert_eq!(linked, format!("see\u{a0}[PROJ-1]({GITVANE_ISSUE_LINK_SCHEME}PROJ-1) today"));
}

#[test]
fn linkify_cache_key_includes_the_reference_binding() {
    let model = loaded();
    let text = "see PROJ-9";
    let bound_prefixes = vec!["PROJ".to_owned()];
    let bound = ReferenceBinding { prefixes: &bound_prefixes, provider_path: None };
    let linked = model.linkify("shared-id", text, bound);
    assert_eq!(linked, format!("see [PROJ-9]({GITVANE_ISSUE_LINK_SCHEME}PROJ-9)"));
    let other_prefixes = vec!["OTHER".to_owned()];
    let unbound = ReferenceBinding { prefixes: &other_prefixes, provider_path: None };
    let plain = model.linkify("shared-id", text, unbound);
    assert_eq!(plain, text);
}

#[test]
fn closing_a_linked_issue_restores_the_search_of_the_list() {
    let mut model = loaded();
    model.set_draft("needle".to_owned());
    model.request("PROJ-2");
    let index = model.reference_index("PROJ-2", None).expect("the linked issue is loaded");
    model.navigate_to(index);
    assert_ne!(model.draft(), "needle");
    model.deselect();
    assert_eq!(model.draft(), "needle");
}

#[test]
fn requesting_a_key_before_an_async_lookup_keeps_the_result_claimable() {
    let mut model = loaded();
    model.request("PROJ-9");
    assert!(model.requested("PROJ-9"));
    assert!(!model.requested("PROJ-2"));
    assert_eq!(model.clear_request(), Some("PROJ-9".to_owned()));
    assert!(!model.requested("PROJ-9"));
}
