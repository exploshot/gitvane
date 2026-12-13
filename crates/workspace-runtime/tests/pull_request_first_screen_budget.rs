use std::time::{Duration, Instant};

use serde_json::json;
use shared_types::provider::ProviderChangedFile;
use shared_types::pull_request_snapshot::{
    PullRequestSnapshotKey, SnapshotDelta, SnapshotMark, SnapshotUpsert,
};
use store::{SnapshotBody, SqlStore, open_app_sql_store};
use workspace_runtime::pull_request_snapshot::open_pull_request_snapshot;

use crate::pull_request_snapshot_sync::seed;

const FILE_COUNT: usize = 300;
const FIRST_SCREEN_ROWS: usize = 40;
const FIRST_SCREEN_BUDGET: Duration = Duration::from_millis(100);
const TIMED_RUNS: usize = 5;
const OPENED_AT: i64 = 1_700_000_200;
const SYNCED_HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const ACCOUNT_ID: &str = "account";
const FILE_KIND: &str = "modified";
const FILE_ADDITIONS: u64 = 3;
const FILE_DELETIONS: u64 = 1;
const FILE_PATCH: &str = "@@ -1 +1 @@\n-old\n+new\n";

struct FirstScreen {
    files: usize,
    rows: usize,
    rows_with_patch: usize,
}

fn changed_file(index: usize) -> ProviderChangedFile {
    serde_json::from_value(json!({
        "path": format!("crates/module_{index:04}/src/lib.rs"),
        "kind": FILE_KIND,
        "additions": FILE_ADDITIONS,
        "deletions": FILE_DELETIONS,
        "patch": FILE_PATCH
    }))
    .expect("file")
}

async fn seed_files(store: &SqlStore, key: &PullRequestSnapshotKey) {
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

async fn open_first_screen(store: &SqlStore, key: &PullRequestSnapshotKey) -> FirstScreen {
    open_pull_request_snapshot(store, key.clone(), ACCOUNT_ID.to_owned(), OPENED_AT)
        .await
        .expect("open");
    let files = store
        .read_pull_request_snapshot_bodies::<ProviderChangedFile>(key.clone())
        .await
        .expect("files");
    let rows: Vec<&ProviderChangedFile> = files.iter().take(FIRST_SCREEN_ROWS).collect();
    FirstScreen {
        files: files.len(),
        rows: rows.len(),
        rows_with_patch: rows.iter().filter(|file| file.patch.is_some()).count(),
    }
}

#[tokio::test]
async fn fastest_warm_first_screen_of_a_300_file_snapshot_is_within_the_budget() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(directory.path()).expect("store");
    let key = seed(&store).await;
    open_pull_request_snapshot(&store, key.clone(), ACCOUNT_ID.to_owned(), OPENED_AT)
        .await
        .expect("create manifest");
    seed_files(&store, &key).await;
    open_first_screen(&store, &key).await;

    let mut fastest = Duration::MAX;
    let mut observed = open_first_screen(&store, &key).await;
    for _ in 0..TIMED_RUNS {
        let started = Instant::now();
        observed = open_first_screen(&store, &key).await;
        fastest = fastest.min(started.elapsed());
    }

    assert_eq!(observed.files, FILE_COUNT);
    assert_eq!(observed.rows, FIRST_SCREEN_ROWS);
    assert_eq!(observed.rows_with_patch, FIRST_SCREEN_ROWS);
    assert!(
        fastest < FIRST_SCREEN_BUDGET,
        "fastest first screen took {fastest:?}, budget {FIRST_SCREEN_BUDGET:?}"
    );
}
