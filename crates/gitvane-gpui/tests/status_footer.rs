use std::path::Path;

use std::time::{Duration, SystemTime};

use gitvane_gpui::copy;
use gitvane_gpui::messages::{Message, MessageKey, MessageKind, MessageSeverity};
use gitvane_gpui::model::{FooterBranch, FooterHead, group_messages, unread_rows};
use gitvane_gpui::organisms::repository_label;
use workspace_runtime::dashboard::{RepositorySummary, Tracking};

const OPENED: &str = "/work/gitvane";

#[test]
fn label_is_the_empty_copy_without_a_current_repository() {
    assert_eq!(repository_label(None).as_ref(), copy::NO_REPOSITORY);
}

#[test]
fn label_is_the_current_repository_path_when_one_is_open() {
    let label = repository_label(Some(Path::new(OPENED)));
    assert_eq!(label.as_ref(), OPENED);
    assert_ne!(label.as_ref(), copy::NO_REPOSITORY);
}

#[test]
fn footer_branch_models_head_and_divergence() {
    let cases = [
        (summary(Some("main"), false, Some(2), Some(0), 0), true, "main"),
        (summary(Some("main"), false, Some(0), Some(0), 3), false, "main"),
        (summary(None, true, None, None, 0), false, ""),
        (summary(None, false, None, None, 0), false, ""),
        (summary(Some("main"), false, Some(0), Some(4), 1), true, "main"),
    ];
    let expected_cases = cases.len();
    let mut checked = 0;
    for (summary, diverged, name) in cases {
        let branch = FooterBranch::from_summary(&summary);
        assert_eq!(branch.diverged(), diverged);
        assert_eq!(branch.ahead, summary.ahead);
        assert_eq!(branch.behind, summary.behind);
        assert_eq!(branch.changes, summary.entries);
        match (&branch.head, summary.head.is_some(), summary.detached) {
            (FooterHead::Branch(head), true, _) => assert_eq!(head, name),
            (FooterHead::Detached, false, true) | (FooterHead::Unborn, false, false) => {}
            other => panic!("unexpected head {other:?}"),
        }
        checked += 1;
    }
    assert!(checked > 0);
    assert_eq!(checked, expected_cases);
}

fn summary(
    head: Option<&str>,
    detached: bool,
    ahead: Option<u32>,
    behind: Option<u32>,
    dirty: usize,
) -> RepositorySummary {
    RepositorySummary {
        head: head.map(str::to_owned),
        detached,
        changed: dirty,
        conflicts: 0,
        dirty,
        entries: dirty,
        ahead,
        behind,
        tracking: Tracking::Upstream,
    }
}

#[test]
fn change_count_copy_pluralises_and_keeps_zero() {
    let cases = [(0, "0 changes"), (1, "1 change"), (2, "2 changes"), (12, "12 changes")];
    let mut checked = 0;
    for (count, expected) in cases {
        assert_eq!(copy::change_count(count), expected);
        checked += 1;
    }
    assert!(checked > 0);
    assert_eq!(checked, cases.len());
}

fn message(id: u64, severity: MessageSeverity, summary: &str, age_seconds: u64) -> Message {
    Message {
        id,
        severity,
        at: SystemTime::UNIX_EPOCH + Duration::from_secs(1_000 - age_seconds),
        summary: summary.to_owned().into(),
        detail: None,
        key: None,
        action: None,
        source: copy::MESSAGE_SOURCE_OPERATION,
        repository: None,
    }
}

#[test]
fn messages_group_within_the_window_newest_first() {
    let window = Duration::from_secs(30);
    let entries = [
        message(0, MessageSeverity::Error, "stale", 100),
        message(1, MessageSeverity::Error, "stale", 5),
        message(2, MessageSeverity::Error, "stale", 3),
        message(3, MessageSeverity::Warning, "stale", 2),
        message(4, MessageSeverity::Error, "other", 1),
    ];
    let rows = group_messages(&entries, window);
    assert_eq!(rows.len(), 4);
    let heads: Vec<u64> = rows.iter().map(|row| row.head.id).collect();
    assert_eq!(heads, [4, 3, 2, 0]);
    assert_eq!(rows[2].members, [2, 1]);
    assert_eq!(rows[2].count(), 2);
    assert_eq!(rows[3].count(), 1);
    let members: usize = rows.iter().map(|row| row.count()).sum();
    assert_eq!(members, entries.len());
}

#[test]
fn unread_counts_grouped_rows_with_any_unread_member() {
    let entries = [
        message(0, MessageSeverity::Error, "same", 5),
        message(1, MessageSeverity::Error, "same", 4),
        message(2, MessageSeverity::Error, "same", 3),
        message(3, MessageSeverity::Warning, "other", 2),
    ];
    let rows = group_messages(&entries, Duration::from_secs(30));
    let raw_errors = entries.iter().filter(|m| m.severity == MessageSeverity::Error).count();
    assert_eq!(raw_errors, 3);
    assert_eq!(unread_rows(&rows, 0, MessageSeverity::Error), 1);
    assert_eq!(unread_rows(&rows, 2, MessageSeverity::Error), 1);
    assert_eq!(unread_rows(&rows, 3, MessageSeverity::Error), 0);
    assert_eq!(unread_rows(&rows, 0, MessageSeverity::Warning), 1);
    assert_eq!(unread_rows(&rows, 0, MessageSeverity::Info), 0);
}

#[test]
fn keyed_messages_do_not_group_with_unkeyed_ones() {
    let mut keyed = message(1, MessageSeverity::Error, "same", 4);
    keyed.key =
        Some(MessageKey { group: "group".to_owned(), kind: MessageKind::SyncFailed, code: None });
    let entries = [message(0, MessageSeverity::Error, "same", 5), keyed];
    let rows = group_messages(&entries, Duration::from_secs(30));
    assert_eq!(rows.len(), entries.len());
}
