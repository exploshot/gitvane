use std::collections::BTreeMap;

use gitvane_core::dependency_local::{
    MAX_ONLINE_SCAN_ROWS, ONLINE_BATCH_ROWS, ReleaseFetch, ReleaseLookup, ReleaseScan,
    fetch_release_rows,
};
use shared_errors::Error;
use shared_types::{DependencyInsightSettings, DependencyPolicyState, Ecosystem, ResolvedVersion};

const INVENTORY_ROWS: usize = 1100;

#[tokio::test]
async fn one_cache_pass_plans_capped_online_batches() {
    let dependencies: Vec<String> =
        (0..INVENTORY_ROWS).map(|index| format!("\"dep{index}\":\"^1\"")).collect();
    let manifest = format!("{{\"dependencies\":{{{}}}}}", dependencies.join(","));
    let documents = BTreeMap::from([
        ("package.json".to_owned(), manifest.into_bytes()),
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
    assert_eq!(population, INVENTORY_ROWS);
    let cache = store::open_in_memory().expect("cache store");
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
    .expect("cached pass");
    let ReleaseFetch::Fetched(fetched) = fetch else {
        panic!("cached pass must fetch");
    };
    assert_eq!(fetched.unchecked, population);
    assert_eq!(fetched.uncached.len(), MAX_ONLINE_SCAN_ROWS);

    let mut scan = ReleaseScan::begin(*fetched);
    let mut batches = Vec::new();
    while let Some(batch) = scan.next_batch() {
        batches.push(batch.len());
    }
    assert_eq!(batches.len(), MAX_ONLINE_SCAN_ROWS.div_ceil(ONLINE_BATCH_ROWS));
    assert_eq!(batches.iter().sum::<usize>(), MAX_ONLINE_SCAN_ROWS);
    assert!(batches.iter().all(|size| *size <= ONLINE_BATCH_ROWS));
}
