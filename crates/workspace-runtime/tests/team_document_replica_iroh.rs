use std::time::Duration;
use workspace_runtime::multiplan_actions::{create, goal_set};

#[tokio::test(start_paused = true)]
async fn local_changes_coalesce_without_sync_snapshot_feedback() {
    let root = tempfile::tempdir().unwrap();
    let store = store::open_peer_sql_store(root.path()).unwrap();
    let wake = store.multiplan_changes();
    let created = create(&store, "Rollout".to_owned(), 1).unwrap().snapshot.multiplan;
    tokio::time::timeout(Duration::from_secs(1), wake.notified())
        .await
        .expect("creation wakes sync");
    let edited = goal_set(&store, &created.id, "First goal", created.revision, 2).await.unwrap();
    let edited =
        goal_set(&store, &created.id, "Second goal", edited.snapshot.multiplan.revision, 3)
            .await
            .unwrap();
    assert_eq!(store::load_multiplan(&store, &created.id).unwrap().unwrap(), edited.snapshot);
    tokio::time::timeout(Duration::from_secs(1), wake.notified())
        .await
        .expect("real edits must wake sync before the 15 second interval");
    assert!(
        tokio::time::timeout(Duration::from_secs(1), wake.notified()).await.is_err(),
        "bursts coalesce"
    );
    store::merge_team_snapshot(&store, &created.id, |_| Ok(b"received".to_vec())).unwrap();
    assert!(
        tokio::time::timeout(Duration::from_secs(1), wake.notified()).await.is_err(),
        "received merges must not wake sync"
    );
    goal_set(&store, &created.id, "During sync", edited.snapshot.multiplan.revision, 4)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(1), wake.notified())
        .await
        .expect("edits during sync retain a wake");
}
