use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use gitvane_core::dependency_local::{ReleaseFetch, ReleaseLookup, fetch_release_rows};
use shared_errors::Error;
use shared_types::{
    DependencyInsightSettings, DependencyPolicyState, Ecosystem, PackageSource,
    ReleaseAvailability, ReleaseState, ResolvedVersion,
};

#[tokio::test]
async fn cached_registry_versions_reach_rows_without_a_network_lookup() {
    let documents = BTreeMap::from([
        (
            "package.json".to_owned(),
            br#"{"dependencies":{"cached":"^1","uncached":"^1"}}"#.to_vec(),
        ),
        (".npmrc".to_owned(), b"registry=https://registry.npmjs.org/\n".to_vec()),
    ]);
    let mut rows = dependency_insights::revision::analyze(&documents, &[Ecosystem::Npm])
        .map(|(rows, _)| rows)
        .expect("dependency rows");
    for row in &mut rows {
        row.resolved = Some(ResolvedVersion {
            version: "1.0.0".to_owned(),
            span: None,
            lockfile_path: "package-lock.json".to_owned(),
        });
    }
    let population = rows.len();
    assert_eq!(population, 2);
    assert!(rows.iter().all(|row| row.identity.source == PackageSource::Registry));
    let cached = rows.iter().find(|row| row.identity.name == "cached").expect("cached row");
    let cache = store::open_in_memory().expect("cache store");
    let now = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_secs();
    let parts = [Ecosystem::Npm.name(), "cached", cached.declared.raw.as_str(), "1.0.0"];
    let availability = ReleaseAvailability {
        latest_within_constraint: Some("1.4.0".to_owned()),
        latest_stable_overall: Some("2.1.0".to_owned()),
        major_upgrade: true,
        state: ReleaseState::Known,
        latest_release_day: Some(20_000),
        release_days: BTreeMap::new(),
        license: None,
    };
    store::put_registry_release_cache(&cache, &parts, now, &availability).expect("cache entry");
    let settings = DependencyInsightSettings::default();

    let fetch = fetch_release_rows(
        &rows,
        &DependencyPolicyState::default(),
        &cache,
        ReleaseLookup::Cached,
        || async { Ok::<_, Error>(settings.clone()) },
        || Ok::<(), Error>(()),
    )
    .await
    .expect("cached release rows");

    let ReleaseFetch::Fetched(fetched) = fetch else {
        panic!("cached release rows reported offline");
    };
    assert_eq!(fetched.rows.len() + fetched.unchecked, population);
    let row = fetched.rows.first().expect("cached release row");
    assert_eq!(row.identity.name, "cached");
    assert_eq!(row.latest, "2.1.0");
    assert_eq!(row.wanted.as_deref(), Some("1.4.0"));
    assert_eq!(row.latest_release_day, Some(20_000));
    assert!(row.update.is_some());
    assert_eq!(fetched.unchecked, 1);
    assert_eq!(fetched.failures(), 0);
}
