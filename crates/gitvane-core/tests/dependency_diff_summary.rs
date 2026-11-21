use gitvane_core::dependency_local::{DEPENDENCY_SOURCE_FILES, is_dependency_source};
use shared_types::DEPENDENCY_ECOSYSTEMS;

const FILES_PER_ECOSYSTEM: usize = 2;

#[test]
fn source_files_match_at_any_depth_and_nothing_else() {
    let mut recognised = 0;
    for name in DEPENDENCY_SOURCE_FILES {
        assert!(is_dependency_source(name), "{name}");
        assert!(is_dependency_source(&format!("nested/dir/{name}")), "{name}");
        assert!(!is_dependency_source(&format!("nested/not-{name}")), "{name}");
        recognised += 1;
    }
    assert!(recognised >= DEPENDENCY_ECOSYSTEMS.len() * FILES_PER_ECOSYSTEM);
    assert!(!is_dependency_source("README.md"));
}
