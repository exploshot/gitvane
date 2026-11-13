use std::path::Path;

use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{
    ChangeCounts, WORKTREE_RETRY_BASE, WORKTREE_RETRY_CAP, WorktreeFailure, WorktreeHealth,
    retry_delay, worktree_rows, worktree_status_targets,
};
use gpui::{AppContext, SharedString, TestAppContext};
use shared_errors::Error;
use shared_types::{RepositoryUnavailableReason, Worktree};

const POLLS: usize = 50;
const REPOSITORY: &str = "repository";
const CHECKOUT: &str = "/work/main";
const LINKED: &str = "/work/linked";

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

#[gpui::test]
fn a_worktree_removed_on_disk_produces_no_message_and_its_row_disappears(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("temporary root");
    let removed = root.path().join("lane");
    std::fs::create_dir(&removed).expect("lane directory");
    std::fs::remove_dir(&removed).expect("removed lane");
    let removed_text = removed.display().to_string();
    let gone = matches!(removed.try_exists(), Ok(false));
    assert!(gone);
    let failure = WorktreeFailure::classify(&refusal(&removed_text), gone);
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
    let loaded = std::collections::BTreeMap::from([(LINKED.to_owned(), ChangeCounts::default())]);
    let rows = worktree_rows(Path::new(CHECKOUT), None, &listing, &loaded);
    let paths = rows.iter().map(|row| row.path.as_str()).collect::<Vec<_>>();
    assert_eq!(paths, vec![LINKED]);
}

#[gpui::test]
fn an_unreadable_worktree_produces_one_entry_however_many_polls_fail(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("temporary root");
    let present = root.path().display().to_string();
    let failure = WorktreeFailure::classify(&refusal(&present), false);
    assert!(matches!(failure, WorktreeFailure::Unreadable(_)));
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
fn the_entry_clears_after_the_next_successful_read(cx: &mut TestAppContext) {
    let failure = WorktreeFailure::Unreadable("refused".to_owned());
    let messages = cx.new(|_| MessageCentre::new());
    messages.update(cx, |messages, cx| {
        messages.report_worktree_status(SharedString::from(REPOSITORY), LINKED, &failure, cx)
    });
    assert_eq!(messages.read_with(cx, |messages, _| messages.entries().len()), 1);

    let mut health = WorktreeHealth::default();
    health.failed(LINKED.to_owned());
    assert!(health.is_failing(LINKED));
    assert!(health.recovered(LINKED));
    messages.update(cx, |messages, cx| messages.clear_worktree_status(LINKED, cx));
    assert!(messages.read_with(cx, |messages, _| messages.entries().is_empty()));
    assert!(!health.is_failing(LINKED));
}

#[test]
fn failed_reads_retry_with_a_bounded_backoff() {
    let delays = (1..=40u32).map(retry_delay).collect::<Vec<_>>();
    assert_eq!(delays.len(), 40);
    assert_eq!(delays[0], WORKTREE_RETRY_BASE);
    assert!(delays.windows(2).all(|pair| pair[0] <= pair[1]));
    assert!(delays.iter().all(|delay| *delay <= WORKTREE_RETRY_CAP));
    assert_eq!(delays[39], WORKTREE_RETRY_CAP);

    let mut health = WorktreeHealth::default();
    health.failed(LINKED.to_owned());
    assert!(health.awaiting_retry(LINKED));
    assert!(health.retry_due(LINKED));
    assert!(!health.retry_due(LINKED));
    assert_eq!(health.forget_unlisted(&[CHECKOUT.to_owned()]), vec![LINKED.to_owned()]);
}

#[gpui::test]
fn an_unavailable_reason_is_typed_and_silent(cx: &mut TestAppContext) {
    let error = Error::RepositoryPathUnavailable { path: LINKED.into() };
    let failure = WorktreeFailure::classify(&error, false);
    assert_eq!(failure, WorktreeFailure::Unavailable(RepositoryUnavailableReason::Missing));
    let messages = cx.new(|_| MessageCentre::new());
    messages.update(cx, |messages, cx| {
        messages.report_worktree_status(SharedString::from(REPOSITORY), LINKED, &failure, cx)
    });
    assert!(messages.read_with(cx, |messages, _| messages.entries().is_empty()));
}
