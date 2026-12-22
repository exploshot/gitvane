use dependency_insights::npm::{RegistryContext, parse_manifest};
use shared_errors::{DependencyInsightsRejection, Error};
use shared_types::dependency_insights::MAX_DEPENDENCY_PATH_BYTES;

const CARGO_MANIFEST: &str = "[package]\nname = 'sample'\nversion = '1.0.0'\n";
const NPM_MANIFEST: &[u8] = b"{}";

fn cargo_path_is_accepted(path: &str) -> bool {
    dependency_insights::revision::analyze(
        &std::collections::BTreeMap::from([(path.to_owned(), CARGO_MANIFEST.as_bytes().to_vec())]),
        &[shared_types::dependency_insights::Ecosystem::CratesIo],
    )
    .and_then(dependency_insights::revision::reject_notices)
    .is_ok()
}

fn npm_path_is_accepted(path: &str) -> bool {
    parse_manifest(path, NPM_MANIFEST, None, &RegistryContext::default()).is_ok()
}

#[test]
fn cargo_and_npm_reject_the_same_unsafe_path_forms() {
    let invalid_paths = [
        "../Cargo.toml",
        "folder//Cargo.toml",
        "folder/./Cargo.toml",
        "folder/../Cargo.toml",
        "folder\\name/Cargo.toml",
        "folder:name/Cargo.toml",
        "folder\nname/Cargo.toml",
    ];

    let mut rejected = 0;
    for path in invalid_paths {
        let cargo_path = path;
        let npm_path = path.replace("Cargo.toml", "package.json");
        assert!(!cargo_path_is_accepted(cargo_path));
        assert!(!npm_path_is_accepted(&npm_path));
        rejected += 1;
    }
    assert_eq!(rejected, 7);

    let oversized = format!("{}/Cargo.toml", "a".repeat(MAX_DEPENDENCY_PATH_BYTES));
    let oversized_npm = oversized.replace("Cargo.toml", "package.json");
    assert!(matches!(
        dependency_insights::revision::analyze(
            &std::collections::BTreeMap::from([(
                oversized.to_owned(),
                CARGO_MANIFEST.as_bytes().to_vec()
            ),]),
            &[shared_types::dependency_insights::Ecosystem::CratesIo],
        ),
        Err(Error::DependencyInsights {
            reason: DependencyInsightsRejection::ManifestParseFailed { .. }
        })
    ));
    assert!(!npm_path_is_accepted(&oversized_npm));
}

#[test]
fn cargo_allows_an_empty_workspace_root() {
    assert!(cargo_path_is_accepted("Cargo.toml"));
}
