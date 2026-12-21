use shared_types::{
    DEPENDENCY_INSIGHTS_SCHEMA_VERSION, DEPENDENCY_RESOLVER_VERSION, DependencyIdentity,
    DependencyInventory, DependencyInventoryRead, DependencyNode, DependencyNotice,
    DependencyRelation, Ecosystem, PackageSource,
};
use store::engine::{DEFAULT_COMMIT_LIMITS, DEPENDENCY_INVENTORY, Engine, RecordKey, WriteSet};
use store::{get_dependency_inventory, put_dependency_inventory};

const REPOSITORY: &str = "/repo/one/.git";
const FIRST_COMMIT: &str = "1111111111111111111111111111111111111111";
const SECOND_COMMIT: &str = "2222222222222222222222222222222222222222";

fn identity(name: &str) -> DependencyIdentity {
    DependencyIdentity {
        ecosystem: Ecosystem::CratesIo,
        name: name.to_owned(),
        alias_of: None,
        source: PackageSource::Registry,
        version: None,
        manifest_path: "Cargo.toml".to_owned(),
        workspace_root: String::new(),
    }
}

fn read(commit: &str) -> DependencyInventoryRead {
    DependencyInventoryRead {
        inventory: DependencyInventory {
            revision_oid: commit.to_owned(),
            ecosystems: vec![Ecosystem::CratesIo],
            nodes: vec![DependencyNode {
                identity: identity("serde"),
                resolved_version: "1.0.0".to_owned(),
                relation: DependencyRelation::Transitive {
                    depth: 2,
                    parents: vec![identity("root")],
                },
                manifest: "Cargo.toml".to_owned(),
                lockfile: Some("Cargo.lock".to_owned()),
                span: None,
                license: None,
            }],
            truncated: false,
        },
        direct: Vec::new(),
        incomplete: None,
        notices: vec![DependencyNotice::UnreadableLockfile {
            manifest: "Cargo.toml".to_owned(),
            lockfile: "Cargo.lock".to_owned(),
            detail: "malformed".to_owned(),
        }],
    }
}

#[test]
fn non_empty_inventory_with_tagged_enums_round_trips_across_a_second_put() {
    let directory = tempfile::tempdir().expect("tempdir");
    let engine =
        Engine::open(&directory.path().join("engine.redb"), DEFAULT_COMMIT_LIMITS).expect("open");
    let ecosystems = [Ecosystem::CratesIo];
    let first = read(FIRST_COMMIT);
    let second = read(SECOND_COMMIT);

    let legacy_key = RecordKey::new()
        .text(REPOSITORY)
        .text(FIRST_COMMIT)
        .u32(DEPENDENCY_INSIGHTS_SCHEMA_VERSION)
        .u32(DEPENDENCY_RESOLVER_VERSION)
        .text(Ecosystem::CratesIo.name());
    let encoded = serde_json::to_vec(&first).expect("encode legacy inventory");
    let legacy = serde_json::from_value(serde_json::json!(encoded)).expect("legacy record");
    let mut write = WriteSet::new();
    write.put(&DEPENDENCY_INVENTORY, &legacy_key, &legacy).expect("legacy put");
    engine.submit(write).expect("submit").wait().expect("persist");
    assert_eq!(
        get_dependency_inventory(&engine, REPOSITORY, FIRST_COMMIT, FIRST_COMMIT, &ecosystems)
            .expect("migrate legacy commit key"),
        Some(first.clone())
    );
    let mut delete = WriteSet::new();
    delete.delete(&DEPENDENCY_INVENTORY, &legacy_key).expect("remove legacy key");
    engine.submit(delete).expect("submit").wait().expect("persist");
    put_dependency_inventory(&engine, REPOSITORY, SECOND_COMMIT, &ecosystems, &second)
        .expect("second put scans the first");

    engine.close().expect("close");
    let engine =
        Engine::open(&directory.path().join("engine.redb"), DEFAULT_COMMIT_LIMITS).expect("reopen");
    assert_eq!(
        get_dependency_inventory(&engine, REPOSITORY, FIRST_COMMIT, FIRST_COMMIT, &ecosystems)
            .expect("get"),
        Some(first.clone())
    );
    assert_eq!(
        get_dependency_inventory(&engine, REPOSITORY, SECOND_COMMIT, SECOND_COMMIT, &ecosystems)
            .expect("get"),
        Some(second)
    );
    let mut reused = first;
    reused.inventory.revision_oid = SECOND_COMMIT.to_owned();
    assert_eq!(
        get_dependency_inventory(&engine, REPOSITORY, FIRST_COMMIT, SECOND_COMMIT, &ecosystems)
            .expect("same tree at another revision"),
        Some(reused)
    );
}
