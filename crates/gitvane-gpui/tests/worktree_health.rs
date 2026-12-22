use std::collections::BTreeMap;
use std::path::Path;

use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{
    ChangeCounts, WorktreeFailure, WorktreeHealth, WorktreeReadout, worktree_rows,
    worktree_status_targets,
};
use gpui::{AppContext, SharedString, TestAppContext};
use shared_errors::Error;
use shared_types::{RepositoryUnavailableReason, Worktree, WorktreeUnavailableReason};

const POLLS: usize = 50;
const REPOSITORY: &str = "repository";
const CHECKOUT: &str = "/work/main";
const LINKED: &str = "/work/linked";
const DELAY_ATTEMPTS: u32 = 40;
const GIT_OPERATION: &str = "status";
const FIRST_DETAIL: &str = "index locked";
const SECOND_DETAIL: &str = "corrupt object";

fn refusal(path: &str) -> Error {
    Error::RepositoryNotInSession { path: Some(path.into()) }
}

fn worktree(path: &str, prunable: bool) -> Worktree {
    Worktree {
        path: path.to_owned(),
        branch_name: None,
        head_oid: None,
        locked: false,
        lock_reason: None,
        prunable,
        is_current: false,
        unavailable_reason: None,
    }
}

fn git_failure(detail: &str) -> WorktreeFailure {
    let error = Error::Git { operation: GIT_OPERATION, detail: detail.to_owned() };
    WorktreeFailure::classify(&error)
}

#[gpui::test]
fn a_worktree_removed_on_disk_produces_no_message_and_its_row_disappears(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("temporary root");
    let removed = root.path().join("lane");
    std::fs::create_dir(&removed).expect("lane directory");
    std::fs::remove_dir(&removed).expect("removed lane");
    let removed_text = removed.display().to_string();
    let failure =
        WorktreeFailure::classify(&Error::RepositoryPathUnavailable { path: removed.clone() });
    assert_eq!(failure, WorktreeFailure::Unavailable(RepositoryUnavailableReason::Missing));

    let messages = cx.new(|_| MessageCentre::new());
    for _ in 0..POLLS {
        messages.update(cx, |messages, cx| {
            messages.report_worktree_status(
                SharedString::from(REPOSITORY),
                &removed_text,
                &failure,
                cx,
            )
        });
    }
    assert!(messages.read_with(cx, |messages, _| messages.entries().is_empty()));
    assert!(messages.read_with(cx, |messages, _| messages.toast_summaries().is_empty()));

    let listing =
        [worktree(CHECKOUT, false), worktree(LINKED, false), worktree(&removed_text, true)];
    let targets = worktree_status_targets(Path::new(CHECKOUT), &listing);
    assert_eq!(targets, vec![LINKED.to_owned()]);
    let loaded =
        BTreeMap::from([(LINKED.to_owned(), WorktreeReadout::Counts(ChangeCounts::default()))]);
    let rows = worktree_rows(Path::new(CHECKOUT), None, &listing, &loaded);
    let paths = rows.iter().map(|row| row.path.as_str()).collect::<Vec<_>>();
    assert_eq!(paths, vec![LINKED]);
}

#[gpui::test]
fn an_unreadable_worktree_produces_one_entry_however_many_polls_fail(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("temporary root");
    let present = root.path().display().to_string();
    let failure = WorktreeFailure::classify(&refusal(&present));
    assert!(matches!(failure, WorktreeFailure::Unreadable { .. }));
    let messages = cx.new(|_| MessageCentre::new());
    for _ in 0..POLLS {
        messages.update(cx, |messages, cx| {
            messages.report_worktree_status(SharedString::from(REPOSITORY), &present, &failure, cx)
        });
    }
    assert_eq!(messages.read_with(cx, |messages, _| messages.entries().len()), 1);
    assert_eq!(messages.read_with(cx, |messages, _| messages.toast_summaries().len()), 1);
}

#[gpui::test]
fn a_second_distinct_git_error_replaces_the_first_and_recovery_clears_it(cx: &mut TestAppContext) {
    let first = git_failure(FIRST_DETAIL);
    let second = git_failure(SECOND_DETAIL);
    assert_ne!(first, second);
    let messages = cx.new(|_| MessageCentre::new());
    let report = |failure: &WorktreeFailure, cx: &mut TestAppContext| {
        messages.update(cx, |messages, cx| {
            messages.report_worktree_status(SharedString::from(REPOSITORY), LINKED, failure, cx)
        });
    };
    report(&first, cx);
    report(&first, cx);
    assert_eq!(messages.read_with(cx, |messages, _| messages.entries().len()), 1);
    report(&second, cx);
    let details = messages.read_with(cx, |messages, _| {
        messages
            .entries()
            .iter()
            .filter_map(|entry| entry.detail.as_ref().map(|detail| detail.to_string()))
            .collect::<Vec<_>>()
    });
    assert_eq!(details.len(), 1);
    assert!(details[0].contains(SECOND_DETAIL));
    messages.update(cx, |messages, cx| messages.dismiss_worktree_status(LINKED, cx));
    assert!(messages.read_with(cx, |messages, _| messages.entries().is_empty()));
}

#[gpui::test]
fn a_dismissed_entry_stays_dismissed_until_the_failure_changes_or_the_worktree_recovers(
    cx: &mut TestAppContext,
) {
    let first = git_failure(FIRST_DETAIL);
    let messages = cx.new(|_| MessageCentre::new());
    let report = |failure: &WorktreeFailure, cx: &mut TestAppContext| {
        messages.update(cx, |messages, cx| {
            messages.report_worktree_status(SharedString::from(REPOSITORY), LINKED, failure, cx)
        });
    };
    report(&first, cx);
    let ids = messages
        .read_with(cx, |messages, _| messages.entries().iter().map(|e| e.id).collect::<Vec<_>>());
    assert_eq!(ids.len(), 1);
    messages.update(cx, |messages, cx| messages.dismiss_entries(&ids, cx));
    for _ in 0..POLLS {
        report(&first, cx);
    }
    assert!(messages.read_with(cx, |messages, _| messages.entries().is_empty()));
    assert!(messages.read_with(cx, |messages, _| messages.toast_summaries().is_empty()));

    report(&git_failure(SECOND_DETAIL), cx);
    assert_eq!(messages.read_with(cx, |messages, _| messages.entries().len()), 1);
    messages.update(cx, |messages, cx| messages.dismiss_worktree_status(LINKED, cx));
    report(&first, cx);
    assert_eq!(messages.read_with(cx, |messages, _| messages.entries().len()), 1);
}

#[gpui::test]
fn the_entry_clears_after_the_next_successful_read(cx: &mut TestAppContext) {
    let failure = git_failure(FIRST_DETAIL);
    let messages = cx.new(|_| MessageCentre::new());
    messages.update(cx, |messages, cx| {
        messages.report_worktree_status(SharedString::from(REPOSITORY), LINKED, &failure, cx)
    });
    assert_eq!(messages.read_with(cx, |messages, _| messages.entries().len()), 1);

    let mut health = WorktreeHealth::default();
    assert!(health.begin_read(LINKED));
    health.finish_read(LINKED);
    let ticket = health.failed(LINKED.to_owned());
    assert!(health.retry_due(LINKED, ticket.token));
    assert!(health.begin_read(LINKED));
    health.recovered(LINKED);
    messages.update(cx, |messages, cx| messages.dismiss_worktree_status(LINKED, cx));
    assert!(messages.read_with(cx, |messages, _| messages.entries().is_empty()));
}

#[test]
fn failed_reads_retry_with_a_bounded_backoff_on_one_chain_per_worktree() {
    let mut health = WorktreeHealth::default();
    assert!(health.retarget(&[CHECKOUT.to_owned(), LINKED.to_owned()]).is_empty());
    assert!(health.is_target(LINKED));
    let tickets = (0..DELAY_ATTEMPTS).map(|_| health.failed(LINKED.to_owned())).collect::<Vec<_>>();
    let delays = tickets.iter().map(|ticket| ticket.delay).collect::<Vec<_>>();
    assert_eq!(delays.len(), usize::try_from(DELAY_ATTEMPTS).expect("attempt count"));
    assert!(delays.windows(2).all(|pair| pair[0] <= pair[1]));
    assert!(delays[0] < delays[delays.len() - 1]);
    assert_eq!(delays[delays.len() - 1], delays[delays.len() - 2]);
    let superseded = tickets.iter().filter(|ticket| health.retry_due(LINKED, ticket.token));
    assert_eq!(superseded.count(), 1);
    assert!(health.retry_due(LINKED, tickets[tickets.len() - 1].token));
    assert_eq!(health.retarget(&[CHECKOUT.to_owned()]), vec![LINKED.to_owned()]);
    assert!(!health.is_target(LINKED));
    assert!(!health.retry_due(LINKED, tickets[tickets.len() - 1].token));
}

#[test]
fn a_read_already_in_flight_blocks_a_second_one_for_the_same_worktree() {
    let mut health = WorktreeHealth::default();
    assert!(health.begin_read(LINKED));
    assert!(!health.begin_read(LINKED));
    health.finish_read(LINKED);
    assert!(health.begin_read(LINKED));
}

#[gpui::test]
fn an_unavailable_reason_is_typed_and_silent(cx: &mut TestAppContext) {
    let error = Error::RepositoryPathUnavailable { path: LINKED.into() };
    let failure = WorktreeFailure::classify(&error);
    assert_eq!(failure, WorktreeFailure::Unavailable(RepositoryUnavailableReason::Missing));
    let messages = cx.new(|_| MessageCentre::new());
    messages.update(cx, |messages, cx| {
        messages.report_worktree_status(SharedString::from(REPOSITORY), LINKED, &failure, cx)
    });
    assert!(messages.read_with(cx, |messages, _| messages.entries().is_empty()));
}

#[test]
fn a_failing_worktree_keeps_its_row_in_the_unavailable_state() {
    let mut denied = worktree(LINKED, false);
    denied.unavailable_reason = Some(WorktreeUnavailableReason::PermissionDenied);
    let listing = [worktree(CHECKOUT, false), denied];
    let loaded = BTreeMap::from([(LINKED.to_owned(), WorktreeReadout::Unavailable(None))]);
    let rows = worktree_rows(Path::new(CHECKOUT), None, &listing, &loaded);
    assert!(!rows.is_empty());
    assert!(rows.iter().all(|row| row.readout == WorktreeReadout::Unavailable(None)));
    assert_eq!(rows.iter().filter(|row| row.path == LINKED).count(), 1);
    let unloaded = worktree_rows(Path::new(CHECKOUT), None, &listing, &BTreeMap::new());
    assert_eq!(unloaded.len(), rows.len());
}

#[test]
fn typed_revision_failure_remains_unreadable() {
    let error = Error::RevisionSpecInvalid { reason: "bad revision".into() };
    assert_eq!(
        WorktreeFailure::classify(&error),
        WorktreeFailure::Unreadable { detail: error.to_string() }
    );
}
