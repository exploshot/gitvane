use dependency_insights::revision::{MANIFEST_NAMES, RELATED_NAMES};
use gitvane_core::dependency_local::{DEPENDENCY_SOURCE_FILES, diff_summary, is_dependency_source};
use shared_errors::Error;
use shared_types::{DependencyInsightSettings, DependencyUnavailable};
use std::path::Path;
use workspace_runtime::reads::{ReadOperation, ReadResult};

#[test]
fn list_policy_caps_only_requested_transitive_nodes_and_marks_truncation() {
    use gitvane_core::dependency_local::{LIST_ROW_LIMIT, list_nodes, truncate_listing};
    use shared_types::{
        DependencyIdentity, DependencyNode, DependencyRelation, Ecosystem, PackageSource,
    };

    let node = DependencyNode {
        identity: DependencyIdentity {
            ecosystem: Ecosystem::Npm,
            name: "dependency".to_owned(),
            alias_of: None,
            source: PackageSource::Registry,
            version: None,
            manifest_path: "package.json".to_owned(),
            workspace_root: String::new(),
        },
        resolved_version: "1.0.0".to_owned(),
        relation: DependencyRelation::Transitive { depth: 1, parents: Vec::new() },
        manifest: "package.json".to_owned(),
        lockfile: None,
        span: None,
        license: None,
    };
    let mut population = vec![node; LIST_ROW_LIMIT + 1];
    let mut direct = population[0].clone();
    direct.relation = DependencyRelation::Direct;
    population.push(direct);
    assert_eq!(population.len(), LIST_ROW_LIMIT + 2);
    assert!(list_nodes(population.clone(), false).is_empty());
    let mut nodes = list_nodes(population, true);
    assert_eq!(nodes.len(), LIST_ROW_LIMIT + 1);
    let mut rows = Vec::new();
    assert!(truncate_listing(&mut rows, &mut nodes));
    assert_eq!(nodes.len(), LIST_ROW_LIMIT);
    assert!(!truncate_listing(&mut rows, &mut nodes));
}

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

#[tokio::test]
async fn missing_head_revision_is_an_unavailable_summary_not_an_error() {
    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
    let manifest = "Cargo.toml".to_owned();
    let read = |_operation: ReadOperation| async {
        Err::<ReadResult, _>(Error::RevisionNotFound { revision: HEAD.to_owned() })
    };
    let summary = diff_summary(
        &read,
        Path::new("."),
        HEAD,
        std::slice::from_ref(&manifest),
        Path::new("."),
        &DependencyInsightSettings::default(),
    )
    .await
    .expect("typed unavailable state");
    assert_eq!(summary.unavailable, Some(DependencyUnavailable::Revision));
    assert!(summary.insights.is_empty());
    assert_eq!(summary.files.len(), 1);
}
