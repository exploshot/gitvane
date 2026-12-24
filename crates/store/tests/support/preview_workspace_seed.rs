use shared_types::preview::PreviewIdentity;
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine, RecordKey, WriteSet};

pub fn workspace(
    store: &store::SqlStore,
    identity: &PreviewIdentity,
    common_path: &str,
    name: &str,
    path: &str,
) {
    let engine =
        Engine::open(store.database_path(), DEFAULT_COMMIT_LIMITS).expect("fixture engine");
    let key = RecordKey::new()
        .text(&identity.repository_identity)
        .text(&identity.provider_repository_id)
        .text(&identity.pull_request_id)
        .text(&identity.revision);
    let mut stored = engine
        .snapshot()
        .expect("snapshot")
        .get(&store::engine::PREVIEW_SESSIONS, &key)
        .expect("stored session")
        .expect("session")
        .value;
    stored.workspace = Some(
        serde_json::from_value(serde_json::json!({
            "common_path": common_path,
            "name": name,
            "path": path
        }))
        .expect("stored workspace"),
    );
    let mut writes = WriteSet::new();
    writes.put(&store::engine::PREVIEW_SESSIONS, &key, &stored).expect("workspace fixture");
    engine.submit(writes).expect("submit fixture").wait().expect("commit fixture");
    engine.close().expect("close fixture engine");
}
