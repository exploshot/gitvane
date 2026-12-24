use std::collections::BTreeMap;

use review_analysis::{
    ReviewAnalysisCallbacks, ReviewHotspotInput, ReviewOrderRuleInput,
    analyze_pull_request_with_rules_and_hotspots,
};
use shared_errors::ReviewOrderRuleSource;
use shared_types::{
    ReviewAnalysis, ReviewAnalysisInventory, ReviewAnalysisScope, ReviewFileLineCoverage,
    ReviewInventoryCompleteness, ReviewInventoryFile, ReviewOrderRuleTable, provider::ProviderKind,
};
use test_support::{commit_worktree, write_files};

pub fn analyze_changes(base: &[(&str, &str)], sources: &[(&str, &str)]) -> ReviewAnalysis {
    analyze_with_worktree(base, sources, &[])
}

pub fn analyze_with_worktree(
    base: &[(&str, &str)],
    sources: &[(&str, &str)],
    working: &[(&str, &str)],
) -> ReviewAnalysis {
    let (directory, repository) = test_support::repository();
    write_files(directory.path(), base);
    let base_oid = commit_worktree(&repository, "base");
    write_files(directory.path(), sources);
    let head_oid = commit_worktree(&repository, "head");
    write_files(directory.path(), working);
    let inventory = ReviewAnalysisInventory {
        scope: ReviewAnalysisScope {
            provider_kind: ProviderKind::GitHub,
            provider_account_id: "account-1".to_owned(),
            provider_repository_id: "repository-1".to_owned(),
            pull_request_id: "pull-request-1".to_owned(),
            base_oid,
            head_oid,
        },
        completeness: ReviewInventoryCompleteness::Complete,
        files: sources
            .iter()
            .enumerate()
            .map(|(index, (path, _))| ReviewInventoryFile {
                id: format!("file-{index}"),
                path: (*path).to_owned(),
                previous_path: None,
                line_coverage: ReviewFileLineCoverage::Complete,
            })
            .collect(),
    };
    let repository_path = directory.path().to_str().expect("fixture path");
    let evidence = git_engine::exact_tree_to_tree_review_evidence(
        repository_path,
        &inventory.scope.base_oid,
        &inventory.scope.head_oid,
    )
    .expect("fixture evidence");
    let (analysis, _) = analyze_pull_request_with_rules_and_hotspots(
        repository_path,
        &inventory,
        ReviewOrderRuleInput {
            table: &ReviewOrderRuleTable::default(),
            source: &ReviewOrderRuleSource::Global,
        },
        &ReviewHotspotInput::Available(BTreeMap::new()),
        evidence,
        ReviewAnalysisCallbacks {
            progress: &mut |_, _, _, _| Ok(()),
            begin: &mut |_| Ok("generation".to_owned()),
            publish: &mut |_| Ok(()),
        },
    )
    .expect("fixture analysis");
    assert_eq!(analysis.files.len(), sources.len());
    analysis
}
