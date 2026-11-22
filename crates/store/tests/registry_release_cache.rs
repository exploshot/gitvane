use shared_types::dependency_insights::RegistryReleases;

const NOW: u64 = 1_000_000;
const MAX_AGE: u64 = 60;

#[test]
fn registry_release_cache_expires_and_isolates_keys() {
    let db = store::open_in_memory().expect("cache");
    let key = store::registry_release_cache_key("npm", "left-pad", "^1", "1.0.0");
    let other = store::registry_release_cache_key("npm", "left-pad", "^1", "1.0.1");
    assert_ne!(key, other);
    assert!(store::get_registry_release_cache(&db, &key, NOW, MAX_AGE).expect("miss").is_none());
    let mut releases = RegistryReleases::default();
    releases.published.insert("1.0.0".to_owned(), "2024-01-02T02:04:05Z".to_owned());
    store::put_registry_release_cache(&db, &key, NOW, &releases).expect("put");
    assert_eq!(
        store::get_registry_release_cache(&db, &key, NOW + MAX_AGE, MAX_AGE).expect("hit"),
        Some(releases)
    );
    assert!(
        store::get_registry_release_cache(&db, &key, NOW + MAX_AGE + 1, MAX_AGE)
            .expect("stale")
            .is_none()
    );
    assert!(store::get_registry_release_cache(&db, &other, NOW, MAX_AGE).expect("other").is_none());
}
