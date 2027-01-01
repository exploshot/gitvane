use std::future::ready;

use shared_types::{
    DependencyInventoryOutcome, DependencyRevision, DependencyUnavailable, Ecosystem,
};
use workspace_runtime::dependency_reads::{
    DependencyIndex, fetch_dependency_inventory, read_inventory,
};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const MISSING_DIRECTORY: &str = "vanished-repository";
const HEAD: &str = "HEAD";

#[tokio::test]
async fn missing_path_is_the_same_typed_state_locally_and_remotely() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(MISSING_DIRECTORY).to_string_lossy().into_owned();
    let revision = DependencyRevision::try_new(HEAD.to_owned()).unwrap();
    let ecosystems = [Ecosystem::Npm];
    let local = read_inventory(
        &path,
        &revision,
        &ecosystems,
        None,
        &DependencyIndex::default(),
        false,
        &|| Ok(()),
    )
    .unwrap();
    let wire = serde_json::to_string(&ReadResult::DependencyInventory(local.clone())).unwrap();
    let decoded: ReadResult = serde_json::from_str(&wire).unwrap();
    let remote = fetch_dependency_inventory(
        &|operation: ReadOperation| {
            assert!(matches!(operation, ReadOperation::DependencyInventory { .. }));
            ready(Ok(decoded.clone()))
        },
        revision,
        ecosystems.to_vec(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        local,
        DependencyInventoryOutcome::Unavailable { reason: DependencyUnavailable::Path }
    );
    assert_eq!(remote, local);
}
