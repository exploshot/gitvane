use dependency_insights::revision::{MANIFEST_NAMES, RELATED_NAMES};
use gitvane_core::dependency_local::{DEPENDENCY_SOURCE_FILES, is_dependency_source};

const LOCKFILE_EXTENSIONS: [&str; 3] = [".lock", ".json", ".yaml"];

#[test]
fn source_files_match_at_any_depth_and_nothing_else() {
    let lockfiles = RELATED_NAMES
        .iter()
        .filter(|name| LOCKFILE_EXTENSIONS.iter().any(|extension| name.ends_with(extension)))
        .count();
    let mut recognised = 0;
    for name in DEPENDENCY_SOURCE_FILES {
        assert!(is_dependency_source(name), "{name}");
        assert!(is_dependency_source(&format!("nested/dir/{name}")), "{name}");
        assert!(!is_dependency_source(&format!("nested/not-{name}")), "{name}");
        recognised += 1;
    }
    assert_eq!(recognised, MANIFEST_NAMES.len() + lockfiles);
    assert!(!is_dependency_source("README.md"));
}
