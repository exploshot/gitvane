use shared_types::preview::PreviewIdentity;
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine, PULL_REQUESTS, RecordKey, WriteSet};

pub fn current_pull_request(store: &store::SqlStore, identity: &PreviewIdentity) {
    let pull_id = store::RecordId::parse(&identity.pull_request_id).expect("pull request id");
    let provider_id =
        store::RecordId::parse(&identity.provider_repository_id).expect("provider id");
    let key = RecordKey::new().text(pull_id.as_str());
    let engine =
        Engine::open(store.database_path(), DEFAULT_COMMIT_LIMITS).expect("fixture engine");
    let present = engine
        .snapshot()
        .expect("snapshot")
        .get(&PULL_REQUESTS, &key)
        .expect("pull request")
        .is_some();
    if !present {
        let stored = serde_json::from_value(serde_json::json!({
            "view": {
                "id": pull_id,
                "provider_repository_id": provider_id,
                "remote_pull_request_id": "preview-fixture",
                "number": 1,
                "title": "preview fixture",
                "state": store::PullRequestState::Open,
                "head_oid": store::CommitOid::parse(&identity.revision).expect("revision"),
                "fetched_at": 1
            },
            "conflict_attempts": 0
        }))
        .expect("stored pull request");
        let mut writes = WriteSet::new();
        writes.put(&PULL_REQUESTS, &key, &stored).expect("fixture pull request");
        engine.submit(writes).expect("submit fixture").wait().expect("commit fixture");
    }
    engine.close().expect("close fixture engine");
}
