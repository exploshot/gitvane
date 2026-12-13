use std::time::{Duration, Instant};

use serde_json::json;
use shared_types::provider::ProviderChangedFile;
use shared_types::pull_request_snapshot::{SnapshotDelta, SnapshotMark, SnapshotUpsert};
use store::{SnapshotBody, SqlStore, open_app_sql_store};
use workspace_runtime::pull_request_snapshot::open_pull_request_snapshot;

use crate::pull_request_snapshot_sync::seed;

const FILE_COUNT: usize = 300;
const FIRST_SCREEN_ROWS: usize = 40;
const FIRST_SCREEN_BUDGET: Duration = Duration::from_millis(100);
const OPENED_AT: i64 = 1_700_000_200;
const SYNCED_HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn changed_file(index: usize) -> ProviderChangedFile {
    serde_json::from_value(json!({
        "path": format!("crates/module_{index:04}/src/lib.rs"),
        "kind": "modified",
        "additions": 3,
        "deletions": 1,
        "patch": "@@ -1 +1 @@\n-old\n+new\n"
    }))
    .expect("file")
}

async fn seed_files(
    store: &SqlStore,
    key: &shared_types::pull_request_snapshot::PullRequestSnapshotKey,
) {
    let delta = SnapshotDelta {
        resource: ProviderChangedFile::RESOURCE,
        synced_head: SYNCED_HEAD.to_owned(),
        mark: SnapshotMark { validator: None, cursor: None, server_at: OPENED_AT },
        upserts: (0..FILE_COUNT)
            .map(changed_file)
            .map(|body| SnapshotUpsert {
                id: body.stable_id().to_owned(),
                provider_version: None,
                body,
            })
            .collect(),
        deletes: Vec::new(),
        replace: true,
    };
    store.commit_snapshot_delta(key.clone(), delta, None).await.expect("seed files");
}

#[tokio::test]
async fn first_screen_of_a_300_file_snapshot_is_ready_within_the_budget() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(directory.path()).expect("store");
    let key = seed(&store).await;
    seed_files(&store, &key).await;

    let started = Instant::now();
    open_pull_request_snapshot(&store, key.clone(), "account".to_owned(), OPENED_AT)
        .await
        .expect("open");
    let files = store
        .read_pull_request_snapshot_bodies::<ProviderChangedFile>(key.clone())
        .await
        .expect("files");
    let first_screen: Vec<&ProviderChangedFile> = files.iter().take(FIRST_SCREEN_ROWS).collect();
    let elapsed = started.elapsed();

    assert_eq!(files.len(), FILE_COUNT);
    assert_eq!(first_screen.len(), FIRST_SCREEN_ROWS);
    assert!(first_screen.iter().all(|file| file.patch.is_some()));
    assert!(
        elapsed < FIRST_SCREEN_BUDGET,
        "first screen took {elapsed:?}, budget {FIRST_SCREEN_BUDGET:?}"
    );
}
