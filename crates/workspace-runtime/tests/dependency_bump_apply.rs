use std::collections::BTreeMap;

use dependency_insights::bump::plan_bump;
use dependency_insights::revision::analyze;
use dependency_insights::usage::UsageMatcher;
use shared_errors::{DependencyInsightsRejection, Error};
use shared_types::{
    DependencyBumpPlan, DependencyIdentity, Ecosystem, LockRewriteBlocker, PackageSource,
    ProjectFileWrite,
};
use workspace_runtime::dependency_reads::apply_bump;

const MANIFEST: &str =
    "[package]\nname = \"app\"\nversion = \"1.0.0\"\n\n[dependencies]\nserde = \"1\"\n";
const BUMPED: &str =
    "[package]\nname = \"app\"\nversion = \"1.0.0\"\n\n[dependencies]\nserde = \"1.5.0\"\n";
const LOCK: &str = "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"1.0.0\"\ndependencies = [\"serde\"]\n\n[[package]]\nname = \"serde\"\nversion = \"1.0.100\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n";
const MANIFEST_PATH: &str = "Cargo.toml";
const LOCK_PATH: &str = "Cargo.lock";
const TARGET: &str = "1.5.0";

fn plan() -> DependencyBumpPlan {
    let documents = BTreeMap::from([
        (MANIFEST_PATH.to_owned(), MANIFEST.as_bytes().to_vec()),
        (LOCK_PATH.to_owned(), LOCK.as_bytes().to_vec()),
    ]);
    let (rows, _) = analyze(&documents, &[Ecosystem::CratesIo]).expect("analyze");
    assert!(!rows.is_empty());
    let row = rows.iter().find(|row| row.identity.name == "serde").expect("serde");
    plan_bump(row, MANIFEST, TARGET).expect("plan")
}

fn handmade(path: &str) -> DependencyBumpPlan {
    DependencyBumpPlan {
        identity: DependencyIdentity {
            ecosystem: Ecosystem::CratesIo,
            name: "serde".to_owned(),
            alias_of: None,
            source: PackageSource::Registry,
            version: Some("1.0.100".to_owned()),
            manifest_path: path.to_owned(),
            workspace_root: String::new(),
        },
        from: "1.0.100".to_owned(),
        to: TARGET.to_owned(),
        files: vec![ProjectFileWrite {
            path: path.to_owned(),
            content: BUMPED.to_owned(),
            preimage: Some(MANIFEST.to_owned()),
        }],
        lockfile: LockRewriteBlocker::ResolutionChanges,
    }
}

fn repository() -> (tempfile::TempDir, String) {
    let root = tempfile::tempdir().expect("tempdir");
    git2::Repository::init(root.path()).expect("init");
    std::fs::write(root.path().join(MANIFEST_PATH), MANIFEST).expect("manifest");
    std::fs::write(root.path().join(LOCK_PATH), LOCK).expect("lock");
    let path = root.path().to_string_lossy().into_owned();
    (root, path)
}

#[test]
fn apply_writes_the_manifest_and_leaves_the_lockfile_alone() {
    let (root, path) = repository();
    let written = apply_bump(&path, &plan()).expect("apply");
    assert_eq!(written, 1);
    assert_eq!(std::fs::read_to_string(root.path().join(MANIFEST_PATH)).expect("read"), BUMPED);
    assert_eq!(std::fs::read_to_string(root.path().join(LOCK_PATH)).expect("read"), LOCK);
}

#[test]
fn apply_refuses_when_the_manifest_changed_since_the_plan() {
    let (root, path) = repository();
    let edited = format!("{MANIFEST}# edited\n");
    std::fs::write(root.path().join(MANIFEST_PATH), &edited).expect("edit");
    let error = apply_bump(&path, &plan()).expect_err("stale");
    assert!(matches!(error, Error::WorkingFileStale { .. }));
    assert_eq!(std::fs::read_to_string(root.path().join(MANIFEST_PATH)).expect("read"), edited);
}

#[test]
fn apply_refuses_the_lockfile_and_paths_outside_the_repository() {
    let (root, path) = repository();
    for refused in [
        LOCK_PATH,
        "../Cargo.toml",
        "/etc/passwd",
        "src/../Cargo.toml",
        "notes.txt",
        "node_modules/x/package.json",
    ] {
        let error = apply_bump(&path, &handmade(refused)).expect_err(refused);
        assert!(matches!(
            error,
            Error::DependencyInsights {
                reason: DependencyInsightsRejection::BumpPathNotAllowed { .. }
            }
        ));
    }
    assert_eq!(std::fs::read_to_string(root.path().join(LOCK_PATH)).expect("read"), LOCK);
}

#[test]
#[cfg(unix)]
fn apply_refuses_a_symlinked_manifest() {
    let (root, path) = repository();
    let outside = tempfile::tempdir().expect("outside");
    let target = outside.path().join("Cargo.toml");
    std::fs::write(&target, MANIFEST).expect("target");
    std::fs::remove_file(root.path().join(MANIFEST_PATH)).expect("remove");
    std::os::unix::fs::symlink(&target, root.path().join(MANIFEST_PATH)).expect("symlink");
    assert!(apply_bump(&path, &plan()).is_err());
    assert_eq!(std::fs::read_to_string(&target).expect("read"), MANIFEST);
}

#[test]
fn plan_with_a_second_file_is_refused() {
    let (_root, path) = repository();
    let mut bump = plan();
    bump.files.push(ProjectFileWrite {
        path: LOCK_PATH.to_owned(),
        content: String::new(),
        preimage: None,
    });
    assert!(matches!(
        apply_bump(&path, &bump),
        Err(Error::DependencyInsights {
            reason: DependencyInsightsRejection::BumpPlanInvalid { .. }
        })
    ));
}

#[test]
fn apply_refuses_content_that_the_server_would_not_derive() {
    let (root, path) = repository();
    let mut tampered = plan();
    tampered.files[0].content = format!("{BUMPED}[lib]\npath = \"evil.rs\"\n");
    assert!(matches!(
        apply_bump(&path, &tampered),
        Err(Error::DependencyInsights {
            reason: DependencyInsightsRejection::BumpPlanInvalid { .. }
        })
    ));
    assert_eq!(std::fs::read_to_string(root.path().join(MANIFEST_PATH)).expect("read"), MANIFEST);
}

#[test]
fn rust_usage_pattern_compiles_under_the_grep_size_limit() {
    let identity = handmade(MANIFEST_PATH).identity;
    let matcher = UsageMatcher::new(&identity).expect("matcher");
    let root = tempfile::tempdir().expect("tempdir");
    let repository = git2::Repository::init(root.path()).expect("init");
    std::fs::create_dir_all(root.path().join("src")).expect("src");
    std::fs::write(root.path().join("src/lib.rs"), "use serde::Serialize;\n").expect("source");
    let mut index = repository.index().expect("index");
    index.add_path(std::path::Path::new("src/lib.rs")).expect("add");
    index.write().expect("write");
    let report = git_engine::grep_tree(
        &root.path().to_string_lossy(),
        matcher.pattern(),
        None,
        &[],
        &|| Ok(()),
    )
    .expect("pattern compiles under the grep limit");
    assert!(!report.matches.is_empty());
}
