use shared_types::{
    DEPENDENCY_ECOSYSTEMS, DependencyIdentity, DependencyInventoryOutcome, DependencyRevision,
    DependencyUsageQuery,
};
use workspace_runtime::dependency_reads::{DependencyIndex, read_inventory, read_usages};

const MANIFEST: &str = "[package]\nname = \"app\"\nversion = \"1.0.0\"\n\n[dependencies]\nserde = \"1\"\nlog = \"0.4\"\n";
const LOCK: &str = "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"1.0.0\"\ndependencies = [\"log\", \"serde\"]\n\n[[package]]\nname = \"log\"\nversion = \"0.4.22\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n\n[[package]]\nname = \"serde\"\nversion = \"1.0.100\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n";
const MANIFEST_PATH: &str = "Cargo.toml";
const TRACKED_FILES: usize = 3;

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
