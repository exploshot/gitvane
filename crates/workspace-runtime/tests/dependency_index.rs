use dependency_insights::revision::document_limit;
use shared_types::dependency_actions::MAX_USAGES;
use shared_types::{
    DEPENDENCY_ECOSYSTEMS, DependencyIdentity, DependencyInventoryOutcome, DependencyOriginOutcome,
    DependencyReadLimit, DependencyRevision, DependencyUsageQuery, Ecosystem,
};
use workspace_runtime::dependency_reads::{
    DependencyIndex, read_inventory, read_locations, read_origin, read_usages,
};

const MANIFEST: &str = "[package]\nname = \"app\"\nversion = \"1.0.0\"\n\n[dependencies]\nserde = \"1\"\nlog = \"0.4\"\n";
const LOCK: &str = "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"1.0.0\"\ndependencies = [\"log\", \"serde\"]\n\n[[package]]\nname = \"log\"\nversion = \"0.4.22\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n\n[[package]]\nname = \"serde\"\nversion = \"1.0.100\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n";
const MANIFEST_PATH: &str = "Cargo.toml";
const TRACKED_FILES: usize = 3;

fn repository_at(source: &str, directory: &str) -> (tempfile::TempDir, String) {
    repository_locked(source, directory, LOCK)
}

fn repository_locked(source: &str, directory: &str, lock: &str) -> (tempfile::TempDir, String) {
    let (root, repo) = git_fixtures::repository();
    let package = root.path().join(directory);
    std::fs::create_dir_all(package.join("src")).expect("src");
    std::fs::write(package.join(MANIFEST_PATH), MANIFEST).expect("manifest");
    std::fs::write(package.join("Cargo.lock"), lock).expect("lock");
    std::fs::write(package.join("src/main.rs"), source).expect("source");
    git_fixtures::stage_all(&repo);
    let signature = git_fixtures::signature("test", "test@example.com");
    git_fixtures::commit_staged_to(&repo, Some("HEAD"), &[], "init", &signature);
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
        read_inventory(path, revision, &DEPENDENCY_ECOSYSTEMS, None, index, false, &|| Ok(()))
            .expect("inventory")
    else {
        panic!("inventory unavailable");
    };
    read.direct.into_iter().map(|row| row.identity).collect()
}

#[test]
fn a_transitive_second_version_is_not_located_at_the_direct_declaration() {
    let lock = LOCK.replace(
        "version = \"0.4.22\"\n",
        "version = \"0.4.22\"\ndependencies = [\"serde 0.9.0\"]\n",
    );
    let lock = lock.replace("\"log\", \"serde\"", "\"log\", \"serde 1.0.100\"");
    let older = "\n[[package]]\nname = \"serde\"\nversion = \"0.9.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n";
    let (_root, path) = repository_locked("", "", &format!("{lock}{older}"));
    let revision = DependencyRevision::try_new("HEAD".to_owned()).expect("revision");
    let index = DependencyIndex::default();
    let serde = ready(&path, &revision, &index)
        .into_iter()
        .find(|identity| identity.name == "serde")
        .expect("serde");
    let located = |version: &str| {
        let identity = DependencyIdentity { version: Some(version.to_owned()), ..serde.clone() };
        read_locations(&path, &revision, &identity, None, &index).expect("locations")
    };
    let (direct, transitive) = (located("1.0.100"), located("0.9.0"));
    assert!(direct.manifest.is_some());
    assert!(transitive.manifest.is_none());
    assert_ne!(direct.lockfile.expect("direct").line, transitive.lockfile.expect("older").line);
}

#[test]
fn a_flooding_package_neither_hides_another_nor_fails() {
    let flood = "use serde::Serialize;\n".repeat(MAX_USAGES + 1);
    let (root, repo) = git_fixtures::repository();
    for (file, content) in [
        ("nested/Cargo.toml", MANIFEST),
        ("nested/Cargo.lock", LOCK),
        ("nested/benches/flood.rs", flood.as_str()),
        ("nested/src/main.rs", "log::info!(\"late\");\n"),
    ] {
        let file = root.path().join(file);
        std::fs::create_dir_all(file.parent().expect("parent")).expect("directory");
        std::fs::write(file, content).expect("write");
    }
    git_fixtures::stage_all(&repo);
    let signature = git_fixtures::signature("test", "test@example.com");
    git_fixtures::commit_staged_to(&repo, Some("HEAD"), &[], "init", &signature);
    let path = root.path().to_string_lossy().into_owned();
    let revision = DependencyRevision::try_new("HEAD".to_owned()).expect("revision");
    let index = DependencyIndex::default();
    let direct = ready(&path, &revision, &index);
    assert_eq!(direct.len(), 2);
    let usages = |name: &str| {
        let identity = direct.iter().find(|identity| identity.name == name).expect("package");
        let query = DependencyUsageQuery {
            revision: Some(revision.as_str().to_owned()),
            identity: identity.clone(),
            roots: vec!["nested/src".to_owned()],
        };
        read_usages(&path, &query, None, &index, &|| Ok(())).expect("usages")
    };
    let flooded = usages("serde");
    assert!(flooded.usages.is_empty() && flooded.truncated);
    assert_eq!(delete_blobs(&path), TRACKED_FILES + 1);
    let late = usages("log");
    assert_eq!(late.usages.len(), 1);
    assert!(!late.truncated);
}

#[test]
fn a_version_which_no_own_manifest_declares_has_no_usages() {
    let lock = LOCK.replace(
        "version = \"0.4.22\"\n",
        "version = \"0.4.22\"\ndependencies = [\"serde 0.9.0\"]\n",
    );
    let lock = lock.replace("\"log\", \"serde\"", "\"log\", \"serde 1.0.100\"");
    let older = "\n[[package]]\nname = \"serde\"\nversion = \"0.9.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n";
    let (_root, path) = repository_locked("use serde::Serialize;", "", &format!("{lock}{older}"));
    let revision = DependencyRevision::try_new("HEAD".to_owned()).expect("revision");
    let index = DependencyIndex::default();
    let serde = ready(&path, &revision, &index)
        .into_iter()
        .find(|identity| identity.name == "serde")
        .expect("serde");
    let usages = |version: &str| {
        let query = DependencyUsageQuery {
            revision: Some(revision.as_str().to_owned()),
            identity: DependencyIdentity { version: Some(version.to_owned()), ..serde.clone() },
            roots: Vec::new(),
        };
        read_usages(&path, &query, None, &index, &|| Ok(())).expect("usages")
    };
    let (own, foreign) = (usages("1.0.100"), usages("0.9.0"));
    assert_eq!(own.usages.len(), 1);
    assert!(!own.not_declared);
    assert!(foreign.usages.is_empty() && foreign.not_declared && !foreign.truncated);
}

#[test]
fn a_later_registry_download_updates_the_same_revision() {
    const CHILD: &str = "GITVANE_LICENSE_REFRESH_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let home = tempfile::tempdir().expect("cargo home");
        let output = git_fixtures::test_process(&git_fixtures::this_test())
            .arg("--nocapture")
            .env(CHILD, "1")
            .env("CARGO_HOME", home.path())
            .output()
            .expect("isolated license test");
        git_fixtures::assert_one_test_ran(&output);
        return;
    }
    let (_root, path) = repository_at("", "");
    let revision = DependencyRevision::try_new("HEAD".to_owned()).expect("revision");
    let index = DependencyIndex::default();
    let read = || {
        let DependencyInventoryOutcome::Ready(read) =
            read_inventory(&path, &revision, &DEPENDENCY_ECOSYSTEMS, None, &index, false, &|| {
                Ok(())
            })
            .expect("inventory")
        else {
            panic!("inventory unavailable");
        };
        assert_eq!(read.inventory.nodes.len(), 2);
        read
    };
    let license = |read: &shared_types::DependencyInventoryRead| {
        read.inventory
            .nodes
            .iter()
            .find(|node| node.identity.name == "serde")
            .expect("fixture crate")
            .license
            .clone()
    };
    let tree = || {
        workspace_runtime::dependency_reads::read_tree(
            &path,
            &revision,
            MANIFEST_PATH,
            None,
            &index,
            &|| Ok(()),
        )
        .expect("tree")
    };
    let tree_license = |tree: shared_types::DependencyTreeView| {
        tree.nodes
            .into_iter()
            .find(|node| node.identity.name == "serde")
            .expect("tree crate")
            .license
    };
    let before = read();
    assert_eq!(tree_license(tree()), None);
    assert_eq!(license(&before), None);
    assert_eq!(delete_blobs(&path), TRACKED_FILES);
    let package = std::path::PathBuf::from(std::env::var_os("CARGO_HOME").expect("cargo home"))
        .join("registry/src/index.crates.io-fixture/serde-1.0.100");
    std::fs::create_dir_all(&package).expect("downloaded package");
    std::fs::write(package.join(MANIFEST_PATH), "[package]\nlicense='MIT'")
        .expect("downloaded manifest");
    let after = read();
    assert_eq!(before.inventory.revision_oid, after.inventory.revision_oid);
    assert_eq!(license(&after).as_deref(), Some("MIT"));
    assert_eq!(tree_license(tree()).as_deref(), Some("MIT"));
}

#[test]
fn dotnet_files_leave_the_other_ecosystems_their_own_file_limit() {
    let (root, path) = repository_at("", "nested");
    for index in 0..=document_limit(Ecosystem::NuGet) {
        std::fs::write(root.path().join(format!("a{index}.csproj")), "<Project/>")
            .expect("project");
    }
    let repo = git2::Repository::open(&path).expect("open");
    git_fixtures::stage_all(&repo);
    let signature = git_fixtures::signature("test", "test@example.com");
    let parent = repo.head().expect("head").peel_to_commit().expect("commit").id();
    git_fixtures::commit_staged_to(&repo, Some("HEAD"), &[parent], "dotnet", &signature);
    let revision = DependencyRevision::try_new("HEAD".to_owned()).expect("revision");
    let index = DependencyIndex::default();
    let read = |ecosystems: &[Ecosystem]| {
        let DependencyInventoryOutcome::Ready(read) =
            read_inventory(&path, &revision, ecosystems, None, &index, false, &|| Ok(()))
                .expect("inventory")
        else {
            panic!("inventory unavailable");
        };
        (read.direct.len(), read.incomplete)
    };
    assert_eq!(read(&DEPENDENCY_ECOSYSTEMS), (2, Some(DependencyReadLimit::PackageListing)));
    assert_eq!(read(&[Ecosystem::CratesIo]), (2, None));
    let required = "module github.com/acme/app\nrequire github.com/google/uuid v1.6.0\n";
    for (file, text) in [
        ("go.work", "use (\n./app\n./lib\n)\n"),
        ("app/go.mod", required),
        ("lib/go.mod", "module github.com/acme/lib\n"),
    ] {
        let target = root.path().join(file);
        std::fs::create_dir_all(target.parent().expect("parent")).expect("directory");
        std::fs::write(target, text).expect("go file");
    }
    git_fixtures::stage_all(&repo);
    let parent = repo.head().expect("head").peel_to_commit().expect("commit").id();
    git_fixtures::commit_staged_to(&repo, Some("HEAD"), &[parent], "go", &signature);
    let index = DependencyIndex::default();
    let identity = ready(&path, &revision, &index)
        .into_iter()
        .find(|identity| identity.ecosystem == Ecosystem::Go)
        .expect("go row");
    let origin =
        read_origin(&path, &revision, "app/go.mod", &identity, &index, &|| Ok(())).expect("origin");
    assert!(matches!(origin, DependencyOriginOutcome::Found(_)), "{origin:?}");
}

#[test]
fn installed_licences_are_read_once_for_the_checked_out_revision() {
    let (root, repo) = git_fixtures::repository();
    let lock = "lockfileVersion: '9.0'\nimporters:\n  .:\n    dependencies:\n      left:\n        specifier: 1.0.0\n        version: 1.0.0\npackages:\n  left@1.0.0:\n    resolution: {integrity: sha512-left}\nsnapshots:\n  left@1.0.0: {}\n";
    let manifest = r#"{"dependencies":{"left":"1.0.0"}}"#;
    std::fs::write(root.path().join("package.json"), manifest).expect("manifest");
    std::fs::write(root.path().join("pnpm-lock.yaml"), lock).expect("lock");
    git_fixtures::stage_all(&repo);
    let signature = git_fixtures::signature("test", "test@example.com");
    git_fixtures::commit_staged_to(&repo, Some("HEAD"), &[], "init", &signature);
    let older = repo.head().expect("head").peel_to_commit().expect("commit").id();
    git_fixtures::commit_staged_to(&repo, Some("HEAD"), &[older], "next", &signature);
    let package = root.path().join("node_modules/left");
    std::fs::create_dir_all(&package).expect("package folder");
    let installed = r#"{"name":"left","version":"1.0.0","license":"MIT"}"#;
    std::fs::write(package.join("package.json"), installed).expect("installed");
    let path = root.path().to_string_lossy().into_owned();
    let index = DependencyIndex::default();
    let license = |revision: &str, installed: bool| {
        let revision = DependencyRevision::try_new(revision.to_owned()).expect("revision");
        let DependencyInventoryOutcome::Ready(read) = read_inventory(
            &path,
            &revision,
            &[Ecosystem::Npm],
            None,
            &index,
            installed,
            &|| Ok(()),
        )
        .expect("inventory") else {
            panic!("inventory unavailable");
        };
        assert_eq!(read.inventory.nodes.len(), 1);
        read.inventory.nodes[0].license.clone()
    };
    assert_eq!(license("HEAD", false), None);
    assert_eq!(license("HEAD", true).as_deref(), Some("MIT"));
    std::fs::remove_dir_all(&package).expect("uninstalled");
    assert_eq!(license("HEAD", false).as_deref(), Some("MIT"));
    assert_eq!(license(&older.to_string(), true), None);
}
