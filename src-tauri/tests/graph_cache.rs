use std::sync::Arc;

#[test]
fn desktop_adapter_uses_the_headless_cache_service() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_or_create(&directory.path().join("state.redb")).unwrap());
    let service: ngg::graph_cache::GraphCacheService =
        workspace_runtime::graph_cache::GraphCacheService::new(database).unwrap();
    service.shutdown().unwrap();
}
