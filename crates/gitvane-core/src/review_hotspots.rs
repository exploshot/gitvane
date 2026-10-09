use std::collections::BTreeMap;

use review_analysis::{ReviewAnalysisPhaseDurations, analyze_pull_request_with_rules_and_hotspots};
use shared_errors::{Result, ReviewOrderRuleSource};
use shared_types::{
    ReviewAnalysis, ReviewAnalysisInventory, ReviewAnalysisPage, ReviewOrderRuleTable,
};
use workspace_runtime::file_hotspots::{FileHotspots, from_indexed_commits};

const REVIEW_HOTSPOT_WINDOW_SECONDS: i64 = 90 * 24 * 60 * 60;
const REVIEW_HOTSPOT_TIME_OUT_OF_RANGE: &str = "review hotspot window is outside timestamp range";

pub fn analyze_with_repository_hotspots(
    repo_path: &str,
    inventory: &ReviewAnalysisInventory,
    rule_table: &ReviewOrderRuleTable,
    table_source: &ReviewOrderRuleSource,
    analyzed_at: i64,
    checkpoint: &dyn Fn() -> Result<()>,
    progress: &mut impl FnMut(usize, usize, Option<usize>, Option<usize>) -> Result<()>,
    begin: &mut dyn FnMut(&ReviewAnalysis) -> Result<String>,
    publish: &mut dyn FnMut(ReviewAnalysisPage) -> Result<()>,
) -> Result<(ReviewAnalysis, ReviewAnalysisPhaseDurations)> {
    let since = analyzed_at.checked_sub(REVIEW_HOTSPOT_WINDOW_SECONDS).ok_or_else(|| {
        shared_errors::Error::Validation { reason: REVIEW_HOTSPOT_TIME_OUT_OF_RANGE.to_owned() }
    })?;
    checkpoint()?;
    let commits = git_engine::get_commit_graph(repo_path)?;
    checkpoint()?;
    let scores = if commits.len() >= git_engine::MAX_COMMIT_GRAPH_NODES {
        BTreeMap::new()
    } else {
        match from_indexed_commits(repo_path, &commits, since, checkpoint)? {
            FileHotspots::Available { files, .. } => files
                .into_iter()
                .filter(|file| file.hotspot)
                .map(|file| (file.path, file.commit_count))
                .collect(),
            FileHotspots::Unavailable { .. } => BTreeMap::new(),
        }
    };
    checkpoint()?;
    analyze_pull_request_with_rules_and_hotspots(
        repo_path,
        inventory,
        rule_table,
        table_source,
        &scores,
        progress,
        begin,
        publish,
    )
}
