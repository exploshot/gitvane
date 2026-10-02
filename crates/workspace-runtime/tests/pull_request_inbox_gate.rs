use std::sync::Arc;

use workspace_runtime::pull_request_inbox_sweep::PullRequestInboxGate;

const RETIRED_ACCOUNTS: usize = 64;

#[tokio::test]
async fn retired_account_locks_do_not_accumulate() {
    let gate = PullRequestInboxGate::default();
    let mut created = 0;
    for index in 0..RETIRED_ACCOUNTS {
        let connection_id = format!("retired-{index}");
        let lock = gate.account_lock(&connection_id).await;
        created += 1;
        let weak = Arc::downgrade(&lock);
        drop(lock);
        gate.retire_account(&connection_id).await;
        assert!(weak.upgrade().is_none());
    }
    assert!(created > 1, "account population");
    assert_eq!(gate.retained_account_count().await, 0);
}

#[tokio::test]
async fn retirement_waits_for_an_active_account_lock() {
    let gate = Arc::new(PullRequestInboxGate::default());
    let lock = gate.account_lock("active-account").await;
    assert_eq!(gate.retained_account_count().await, 1, "active account population");
    let held = Arc::clone(&lock).lock_owned().await;
    let weak = Arc::downgrade(&lock);
    drop(lock);
    let retiring = Arc::clone(&gate);
    let task = tokio::spawn(async move { retiring.retire_account("active-account").await });
    tokio::task::yield_now().await;
    assert!(!task.is_finished());
    assert!(weak.upgrade().is_some());
    drop(held);
    task.await.expect("retirement task");
    assert!(weak.upgrade().is_none());
    assert_eq!(gate.retained_account_count().await, 0);
}

#[tokio::test]
async fn retiring_account_clears_its_poll_schedule() {
    let gate = PullRequestInboxGate::default();
    let connection_id = "reconnected-account";
    let lock = gate.account_lock(connection_id).await;
    gate.schedule_account_poll(connection_id, i64::MAX).await;
    assert!(!gate.account_poll_due(connection_id, 0).await);
    drop(lock);

    gate.retire_account(connection_id).await;

    assert!(gate.account_poll_due(connection_id, 0).await);
}
