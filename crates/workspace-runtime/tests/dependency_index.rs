use shared_types::{
    DEPENDENCY_ECOSYSTEMS, DependencyIdentity, DependencyInventoryOutcome, DependencyOriginOutcome,
    DependencyRevision, DependencyUsageQuery,
};
use workspace_runtime::dependency_reads::{
    DependencyIndex, read_inventory, read_locations, read_origin, read_paths, read_tree,
    read_usages,
};

const MANIFEST: &str = "[package]\nname = \"app\"\nversion = \"1.0.0\"\n\n[dependencies]\nserde = \"1\"\nlog = \"0.4\"\n";
const LOCK: &str = "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"1.0.0\"\ndependencies = [\"log\", \"serde\"]\n\n[[package]]\nname = \"log\"\nversion = \"0.4.22\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n\n[[package]]\nname = \"serde\"\nversion = \"1.0.100\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n";
const SOURCE: &str = "use serde::Serialize;\n\nfn main() {\n    log::info!(\"start\");\n}\n";
const MANIFEST_PATH: &str = "Cargo.toml";
const HOT_PATH: &str = "src/hot.rs";
const HOT_LINE: &str = "use serde::Serialize;\n";
const SHARED_HIT_CAP: usize = 4 * git_engine::MAX_GREP_MATCHES;

fn repository(hot_lines: usize) -> (tempfile::TempDir, String) {
    let root = tempfile::tempdir().expect("tempdir");
    let repo = git2::Repository::init(root.path()).expect("init");
    std::fs::create_dir(root.path().join("src")).expect("src");
    std::fs::write(root.path().join(MANIFEST_PATH), MANIFEST).expect("manifest");
    std::fs::write(root.path().join("Cargo.lock"), LOCK).expect("lock");
    std::fs::write(root.path().join("src/main.rs"), SOURCE).expect("source");
    std::fs::write(root.path().join(HOT_PATH), HOT_LINE.repeat(hot_lines)).expect("hot");
    let mut index = repo.index().expect("index");
    index.add_all(["*"], git2::IndexAddOption::DEFAULT, None).expect("add");
    let tree = repo.find_tree(index.write_tree().expect("tree")).expect("find tree");
    let signature = git2::Signature::now("test", "test@example.com").expect("signature");
    repo.commit(Some("HEAD"), &signature, &signature, "init", &tree, &[]).expect("commit");
    let path = root.path().to_string_lossy().into_owned();
    (root, path)
}

fn select(
    path: &str,
    revision: &DependencyRevision,
    identity: &DependencyIdentity,
    index: &DependencyIndex,
) {
    read_tree(path, revision, MANIFEST_PATH, None, index).expect("tree");
    read_paths(path, revision, identity, None, index).expect("paths");
    read_locations(path, revision, identity, None, index).expect("locations");
    let query = DependencyUsageQuery {
        revision: Some(revision.as_str().to_owned()),
        identity: identity.clone(),
        roots: Vec::new(),
    };
    let report = read_usages(path, &query, None, index, &|| Ok(())).expect("usages");
    assert_eq!(report.usages.len(), 1);
    let detail =
        read_inventory(path, revision, &DEPENDENCY_ECOSYSTEMS, None, index).expect("detail");
    assert!(matches!(detail, DependencyInventoryOutcome::Ready(_)));
    let origin =
        read_origin(path, revision, MANIFEST_PATH, identity, index, &|| Ok(())).expect("origin");
    assert!(matches!(origin, DependencyOriginOutcome::Found(_)));
}

#[test]
fn selecting_a_second_package_reuses_the_revision_index() {
    let (_root, path) = repository(0);
    let revision = DependencyRevision::try_new("HEAD".to_owned()).expect("revision");
    let index = DependencyIndex::default();
    let DependencyInventoryOutcome::Ready(read) =
        read_inventory(&path, &revision, &DEPENDENCY_ECOSYSTEMS, None, &index).expect("inventory")
    else {
        panic!("inventory unavailable");
    };
    assert_eq!(read.direct.len(), 2);
    select(&path, &revision, &read.direct[0].identity, &index);
    let first = index.computations();
    assert!(first > 0);
    select(&path, &revision, &read.direct[1].identity, &index);
    assert_eq!(index.computations(), first);
}

#[test]
fn a_repeat_click_after_the_shared_usage_cap_does_not_rescan() {
    let (_root, path) = repository(SHARED_HIT_CAP + 1);
    let revision = DependencyRevision::try_new("HEAD".to_owned()).expect("revision");
    let index = DependencyIndex::default();
    let DependencyInventoryOutcome::Ready(read) =
        read_inventory(&path, &revision, &DEPENDENCY_ECOSYSTEMS, None, &index).expect("inventory")
    else {
        panic!("inventory unavailable");
    };
    let serde = read
        .direct
        .iter()
        .find(|row| row.identity.name == "serde")
        .expect("serde row")
        .identity
        .clone();
    let query = DependencyUsageQuery {
        revision: Some(revision.as_str().to_owned()),
        identity: serde,
        roots: Vec::new(),
    };
    let first = read_usages(&path, &query, None, &index, &|| Ok(())).expect("first usages");
    assert!(first.truncated);
    assert!(!first.usages.is_empty());
    let computed = index.computations();
    let repeat = read_usages(&path, &query, None, &index, &|| Ok(())).expect("repeat usages");
    assert_eq!(repeat, first);
    assert_eq!(index.computations(), computed);
}
