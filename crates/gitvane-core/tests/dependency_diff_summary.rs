use std::path::Path;

use git2::{Repository, Signature, Time};
use gitvane_core::dependency_local::{DEPENDENCY_SOURCE_FILES, diff_summary, is_dependency_source};
use shared_types::{AdvisoryFreshness, DEPENDENCY_ECOSYSTEMS, DependencyInsightSettings};

const MANIFEST: &str = "Cargo.toml";
const UNTOUCHED_MANIFEST: &str = "package.json";
const BASE_MANIFEST: &str = "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\n";
const HEAD_MANIFEST: &str =
    "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\n\n[dependencies]\nserde = \"1\"\n";
const COMMIT_TIME: i64 = 1_700_000_000;
const FILES_PER_ECOSYSTEM: usize = 2;

fn commit(repository: &Repository, content: &str, parent: Option<git2::Oid>) -> String {
    let root = repository.workdir().expect("fixture workdir");
    std::fs::write(root.join(MANIFEST), content).expect("write manifest");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new(MANIFEST)).expect("stage manifest");
    index.write().expect("write index");
    let tree = repository.find_tree(index.write_tree().expect("tree oid")).expect("tree");
    let signature = Signature::new("Fixture", "fixture@example.test", &Time::new(COMMIT_TIME, 0))
        .expect("signature");
    let parents: Vec<git2::Commit<'_>> =
        parent.into_iter().map(|oid| repository.find_commit(oid).expect("parent commit")).collect();
    let parent_refs: Vec<&git2::Commit<'_>> = parents.iter().collect();
    repository
        .commit(Some("HEAD"), &signature, &signature, "manifest", &tree, &parent_refs)
        .expect("commit")
        .to_string()
}

#[test]
fn diff_summary_counts_the_dependencies_a_manifest_commit_adds() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let repository = Repository::init(directory.path()).expect("fixture repository");
    let base = commit(&repository, BASE_MANIFEST, None);
    let base_oid = git2::Oid::from_str(&base).expect("base oid");
    let head = commit(&repository, HEAD_MANIFEST, Some(base_oid));
    let store = tempfile::tempdir().expect("corpus directory");
    let paths = vec![MANIFEST.to_owned(), UNTOUCHED_MANIFEST.to_owned()];

    let summary = diff_summary(
        directory.path(),
        &head,
        Some(&base),
        &paths,
        store.path(),
        &DependencyInsightSettings::default(),
    )
    .expect("diff summary");

    assert_eq!(summary.files.len(), paths.len());
    assert!(!summary.online);
    let changed = summary.files.iter().find(|file| file.path == MANIFEST).expect("manifest row");
    assert_eq!(changed.dependencies, 1);
    assert_eq!(summary.insights.len(), changed.dependencies);
    assert!(changed.status.is_some());
    assert_ne!(changed.freshness, AdvisoryFreshness::Fresh);
    let untouched =
        summary.files.iter().find(|file| file.path == UNTOUCHED_MANIFEST).expect("untouched row");
    assert_eq!(untouched.dependencies, 0);
    assert_eq!(untouched.status, None);
}

#[test]
fn diff_summary_rejects_a_malformed_revision() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let repository = Repository::init(directory.path()).expect("fixture repository");
    commit(&repository, BASE_MANIFEST, None);
    let store = tempfile::tempdir().expect("corpus directory");

    let outcome = diff_summary(
        directory.path(),
        "not-a-revision",
        None,
        &[MANIFEST.to_owned()],
        store.path(),
        &DependencyInsightSettings::default(),
    );

    assert!(outcome.is_err());
}

#[test]
fn source_files_match_at_any_depth_and_nothing_else() {
    let mut recognised = 0;
    for name in DEPENDENCY_SOURCE_FILES {
        assert!(is_dependency_source(name), "{name}");
        assert!(is_dependency_source(&format!("nested/dir/{name}")), "{name}");
        assert!(!is_dependency_source(&format!("nested/not-{name}")), "{name}");
        recognised += 1;
    }
    assert_eq!(recognised, DEPENDENCY_ECOSYSTEMS.len() * FILES_PER_ECOSYSTEM);
    assert!(!is_dependency_source("README.md"));
}
