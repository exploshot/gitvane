use shared_types::{
    DependencyIdentity, DependencyInventory, DependencyInventoryRead, DependencyNode,
    DependencyNotice, DependencyRelation, Ecosystem, PackageSource,
};
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine};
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
        license_concerns: Vec::new(),
        inventory: DependencyInventory {
            packages: Default::default(),
            revision_oid: commit.to_owned(),
            ecosystems: vec![Ecosystem::CratesIo],
            manifests: Vec::new(),
            nodes: vec![DependencyNode {
                identity: identity("serde"),
                resolved_version: "1.0.0".to_owned(),
                requires: Vec::new(),
                used_by: 0,
                used_in: Vec::new(),
                relation: DependencyRelation::Transitive { depth: 2 },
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

    put_dependency_inventory(&engine, REPOSITORY, FIRST_COMMIT, &ecosystems, &first)
        .expect("first put");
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
