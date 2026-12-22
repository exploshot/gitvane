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
const TRACKED_FILES: usize = 3;

fn repository(source: &str) -> (tempfile::TempDir, String) {
    repository_at(source, "")
}

fn repository_at(source: &str, directory: &str) -> (tempfile::TempDir, String) {
    let root = tempfile::tempdir().expect("tempdir");
    let repo = git2::Repository::init(root.path()).expect("init");
    let package = root.path().join(directory);
    std::fs::create_dir_all(package.join("src")).expect("src");
    std::fs::write(package.join(MANIFEST_PATH), MANIFEST).expect("manifest");
    std::fs::write(package.join("Cargo.lock"), LOCK).expect("lock");
    std::fs::write(package.join("src/main.rs"), source).expect("source");
    let mut index = repo.index().expect("index");
    index.add_all(["*"], git2::IndexAddOption::DEFAULT, None).expect("add");
    index.write().expect("write index");
    let tree = repo.find_tree(index.write_tree().expect("tree")).expect("find tree");
    let signature = git2::Signature::now("test", "test@example.com").expect("signature");
    repo.commit(Some("HEAD"), &signature, &signature, "init", &tree, &[]).expect("commit");
    let path = root.path().to_string_lossy().into_owned();
    (root, path)
}

fn delete_blobs(path: &str) -> usize {
    let repo = git2::Repository::open(path).expect("open");
    let index = repo.index().expect("index");
    for entry in index.iter() {
        let oid = entry.id.to_string();
        let (directory, file) = oid.split_at(2);
        std::fs::remove_file(repo.path().join("objects").join(directory).join(file))
            .expect("remove blob");
    }
    index.len()
}

fn ready(
    path: &str,
    revision: &DependencyRevision,
    index: &DependencyIndex,
) -> Vec<DependencyIdentity> {
    let DependencyInventoryOutcome::Ready(read) =
        read_inventory(path, revision, &DEPENDENCY_ECOSYSTEMS, None, index).expect("inventory")
    else {
        panic!("inventory unavailable");
    };
    read.direct.into_iter().map(|row| row.identity).collect()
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
fn selecting_a_second_package_reads_no_blob_again() {
    let (_root, path) = repository(SOURCE);
    let revision = DependencyRevision::try_new("HEAD".to_owned()).expect("revision");
    let index = DependencyIndex::default();
    let direct = ready(&path, &revision, &index);
    assert_eq!(direct.len(), 2);
    select(&path, &revision, &direct[0], &index);
    assert_eq!(delete_blobs(&path), TRACKED_FILES);
    select(&path, &revision, &direct[1], &index);
}

#[test]
fn root_packages_past_the_shared_cap_scan_no_blob_again() {
    let serde_lines = "use serde::Serialize;\n".repeat(4 * git_engine::MAX_GREP_MATCHES + 1);
    let (_root, path) = repository(&format!("log::info!(\"start\");\n{serde_lines}"));
    let revision = DependencyRevision::try_new("HEAD".to_owned()).expect("revision");
    let index = DependencyIndex::default();
    let direct = ready(&path, &revision, &index);
    assert_eq!(direct.len(), 2);
    let usages = |identity: &DependencyIdentity| {
        let query = DependencyUsageQuery {
            revision: Some(revision.as_str().to_owned()),
            identity: identity.clone(),
            roots: Vec::new(),
        };
        let report = read_usages(&path, &query, None, &index, &|| Ok(())).expect("usages");
        assert!(report.truncated);
        assert!(!report.usages.is_empty());
    };
    usages(&direct[0]);
    assert_eq!(delete_blobs(&path), TRACKED_FILES);
    usages(&direct[0]);
    usages(&direct[1]);
}

#[test]
fn reopened_inventory_cache_reuses_the_tree_without_reading_blobs() {
    let (_root, path) = repository(SOURCE);
    let directory = tempfile::tempdir().expect("cache directory");
    let revision = DependencyRevision::try_new("HEAD".to_owned()).expect("revision");
    let cache = store::open_cache_engine(directory.path()).expect("cache");
    let DependencyInventoryOutcome::Ready(mut expected) = read_inventory(
        &path,
        &revision,
        &DEPENDENCY_ECOSYSTEMS,
        Some(&cache),
        &DependencyIndex::default(),
    )
    .expect("inventory") else {
        panic!("inventory unavailable")
    };
    assert_eq!(expected.direct.len(), 2);
    assert!(!expected.inventory.nodes.is_empty());
    cache.close().expect("close cache");
    let repo = git2::Repository::open(&path).expect("repository");
    let parent = repo.head().expect("head").peel_to_commit().expect("commit");
    let signature = git2::Signature::now("test", "test@example.com").expect("signature");
    let next = repo
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "same dependency tree",
            &parent.tree().expect("tree"),
            &[&parent],
        )
        .expect("commit");
    expected.inventory.revision_oid = next.to_string();
    assert_eq!(delete_blobs(&path), TRACKED_FILES);
    let cache = store::open_cache_engine(directory.path()).expect("reopen cache");
    let cached = read_inventory(
        &path,
        &revision,
        &DEPENDENCY_ECOSYSTEMS,
        Some(&cache),
        &DependencyIndex::default(),
    )
    .expect("cached inventory without blobs");
    assert_eq!(cached, DependencyInventoryOutcome::Ready(expected));
}

#[test]
fn saturated_usage_scan_reports_a_resource_limit_without_inventing_a_line_count() {
    let source = format!(
        "{}log::info!(\"last\");\n",
        "use serde::Serialize;\n".repeat(4 * git_engine::MAX_GREP_MATCHES + 1)
    );
    let (_root, path) = repository(&source);
    let revision = DependencyRevision::try_new("HEAD".to_owned()).expect("revision");
    let index = DependencyIndex::default();
    let direct = ready(&path, &revision, &index);
    assert_eq!(direct.len(), 2);
    let identity = direct.into_iter().find(|identity| identity.name == "log").expect("log");
    let query = DependencyUsageQuery {
        revision: Some(revision.as_str().to_owned()),
        identity,
        roots: Vec::new(),
    };
    let error = read_usages(&path, &query, None, &index, &|| Ok(())).expect_err("scan capped");
    assert_eq!(
        error.to_string(),
        "dependency insights rejected: dependency usage scan reached a resource limit"
    );
    assert!(matches!(error, shared_errors::Error::DependencyInsights { .. }));
}

#[test]
fn nested_packages_past_the_shared_cap_scan_no_blob_again() {
    let source = format!(
        "log::info!(\"first\");\n{}",
        "use serde::Serialize;\n".repeat(4 * git_engine::MAX_GREP_MATCHES + 1)
    );
    let (_root, path) = repository_at(&source, "nested");
    let revision = DependencyRevision::try_new("HEAD".to_owned()).expect("revision");
    let index = DependencyIndex::default();
    let direct = ready(&path, &revision, &index);
    assert_eq!(direct.len(), 2);
    let usages = |name| {
        let identity = direct.iter().find(|identity| identity.name == name).expect("package");
        assert_eq!(identity.manifest_path, "nested/Cargo.toml");
        let query = DependencyUsageQuery {
            revision: Some(revision.as_str().to_owned()),
            identity: identity.clone(),
            roots: Vec::new(),
        };
        let report = read_usages(&path, &query, None, &index, &|| Ok(())).expect("cached usages");
        assert!(!report.usages.is_empty());
        assert!(report.truncated);
        assert!(report.usages.iter().all(|hit| hit.path.starts_with("nested/")));
    };
    usages("serde");
    assert_eq!(delete_blobs(&path), TRACKED_FILES);
    usages("log");
    usages("serde");
}
#[test]
fn malformed_revision_is_an_unavailable_dependency_inventory() {
    let (_root, path) = repository(SOURCE);
    let revision = DependencyRevision::try_new("HEAD^{bogus}".into()).unwrap();
    assert!(matches!(
        git_engine::resolve_revision(&path, revision.as_str()),
        Err(shared_errors::Error::RevisionSpecInvalid { .. })
    ));
    let outcome =
        read_inventory(&path, &revision, &DEPENDENCY_ECOSYSTEMS, None, &DependencyIndex::default())
            .unwrap();
    assert_eq!(
        outcome,
        DependencyInventoryOutcome::Unavailable {
            reason: shared_types::DependencyUnavailable::Revision
        }
    );
}
