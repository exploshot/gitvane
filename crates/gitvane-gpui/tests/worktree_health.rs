use std::collections::BTreeMap;
use std::path::Path;

use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{
    ChangeCounts, WORKTREE_RETRY_BASE, WORKTREE_RETRY_CAP, WorktreeFailure, WorktreeHealth,
    WorktreeReadout, retry_delay, worktree_rows, worktree_status_targets,
};
use gpui::{AppContext, SharedString, TestAppContext};
use shared_errors::Error;
use shared_types::{RepositoryUnavailableReason, Worktree, WorktreeUnavailableReason};

const POLLS: usize = 50;
const REPOSITORY: &str = "repository";
const CHECKOUT: &str = "/work/main";
const LINKED: &str = "/work/linked";
const DELAY_ATTEMPTS: u32 = 40;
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
        unavailable_reason: None,
    }
}

fn unreadable(code: &'static str, detail: &str) -> WorktreeFailure {
    WorktreeFailure::Unreadable { code, detail: detail.to_owned() }
}

#[gpui::test]
fn a_worktree_removed_on_disk_produces_no_message_and_its_row_disappears(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("temporary root");
    let removed = root.path().join("lane");
    std::fs::create_dir(&removed).expect("lane directory");
    std::fs::remove_dir(&removed).expect("removed lane");
    let removed_text = removed.display().to_string();
    let failure = WorktreeFailure::classify(&refusal(&removed_text), &removed);
    assert_eq!(failure, WorktreeFailure::Gone);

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
    let failure = WorktreeFailure::classify(&refusal(&present), root.path());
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
fn a_second_distinct_error_replaces_the_first_and_recovery_clears_every_code(
    cx: &mut TestAppContext,
) {
    let messages = cx.new(|_| MessageCentre::new());
    let report = |failure: WorktreeFailure, cx: &mut TestAppContext| {
        messages.update(cx, |messages, cx| {
            messages.report_worktree_status(SharedString::from(REPOSITORY), LINKED, &failure, cx)
        });
    };
    report(unreadable("git", FIRST_DETAIL), cx);
    report(unreadable("git", FIRST_DETAIL), cx);
    assert_eq!(messages.read_with(cx, |messages, _| messages.entries().len()), 1);
    report(unreadable("repo", SECOND_DETAIL), cx);
    let entries = messages.read_with(cx, |messages, _| messages.entries().len());
    assert_eq!(entries, 1);
    let details = messages.read_with(cx, |messages, _| {
        messages
            .entries()
            .iter()
            .filter_map(|entry| entry.detail.as_ref().map(|detail| detail.to_string()))
            .collect::<Vec<_>>()
    });
    assert_eq!(details, vec![SECOND_DETAIL.to_owned()]);
    messages.update(cx, |messages, cx| messages.dismiss_worktree_status(LINKED, cx));
    assert!(messages.read_with(cx, |messages, _| messages.entries().is_empty()));
}

#[gpui::test]
fn the_entry_clears_after_the_next_successful_read(cx: &mut TestAppContext) {
    let failure = unreadable("git", FIRST_DETAIL);
    let messages = cx.new(|_| MessageCentre::new());
    messages.update(cx, |messages, cx| {
        messages.report_worktree_status(SharedString::from(REPOSITORY), LINKED, &failure, cx)
    });
    assert_eq!(messages.read_with(cx, |messages, _| messages.entries().len()), 1);

    let mut health = WorktreeHealth::default();
    health.failed(LINKED.to_owned());
    assert!(health.awaiting_retry(LINKED));
    assert!(health.recovered(LINKED));
    messages.update(cx, |messages, cx| messages.dismiss_worktree_status(LINKED, cx));
    assert!(messages.read_with(cx, |messages, _| messages.entries().is_empty()));
    assert!(!health.awaiting_retry(LINKED));
}

#[test]
fn failed_reads_retry_with_a_bounded_backoff() {
    let delays = (1..=DELAY_ATTEMPTS).map(retry_delay).collect::<Vec<_>>();
    assert_eq!(delays.len(), usize::try_from(DELAY_ATTEMPTS).expect("attempt count"));
    assert_eq!(delays[0], WORKTREE_RETRY_BASE);
    assert!(delays.windows(2).all(|pair| pair[0] <= pair[1]));
    assert!(delays.iter().all(|delay| *delay <= WORKTREE_RETRY_CAP));
    assert_eq!(delays.last().copied(), Some(WORKTREE_RETRY_CAP));
    assert!(delays.iter().any(|delay| *delay > WORKTREE_RETRY_BASE));

    let mut health = WorktreeHealth::default();
    assert_eq!(health.retarget(&[CHECKOUT.to_owned(), LINKED.to_owned()]).len(), 0);
    assert!(health.is_target(LINKED));
    health.failed(LINKED.to_owned());
    assert!(health.awaiting_retry(LINKED));
    assert!(health.retry_due(LINKED));
    assert!(!health.retry_due(LINKED));
    assert!(health.awaiting_retry(LINKED));
    assert_eq!(health.retarget(&[CHECKOUT.to_owned()]), vec![LINKED.to_owned()]);
    assert!(!health.is_target(LINKED));
}

#[gpui::test]
fn an_unavailable_reason_is_typed_and_silent(cx: &mut TestAppContext) {
    let error = Error::RepositoryPathUnavailable { path: LINKED.into() };
    let failure = WorktreeFailure::classify(&error, Path::new(LINKED));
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
    let loaded = BTreeMap::from([(LINKED.to_owned(), WorktreeReadout::Unavailable)]);
    let rows = worktree_rows(Path::new(CHECKOUT), None, &listing, &loaded);
    assert!(!rows.is_empty());
    assert!(rows.iter().all(|row| row.readout == WorktreeReadout::Unavailable));
    assert_eq!(rows.iter().filter(|row| row.path == LINKED).count(), 1);
    let unloaded = worktree_rows(Path::new(CHECKOUT), None, &listing, &BTreeMap::new());
    assert_eq!(unloaded.len(), rows.len());
}
