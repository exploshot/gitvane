use review_analysis::{
    ReviewAnalysisCallbacks, ReviewAnalysisPhaseDurations, ReviewHotspotInput,
    ReviewOrderRuleInput, analyze_pull_request_with_rules_and_hotspots,
};
use shared_errors::{Error, Result, ReviewRepositoryRejection};
use shared_types::{ReviewAnalysis, ReviewAnalysisInventory, ReviewAnalysisPage};
use workspace_runtime::file_hotspots::{FileHotspots, from_indexed_commits};

pub const REVIEW_HOTSPOT_WINDOW_SECONDS: i64 = 90 * 24 * 60 * 60;
const REVIEW_HOTSPOT_TIME_OUT_OF_RANGE: &str = "review hotspot window is outside timestamp range";
const REVIEW_HOTSPOT_GRAPH_LIMIT: &str = "commit graph exceeds the hotspot analysis limit";
const REVIEW_HOTSPOT_HISTORY_CHANGED: &str = "repository history changed during review analysis";

fn hotspot_error(error: Error) -> Result<ReviewHotspotInput> {
    match error {
        Error::ReviewAnalysisCancelled
        | Error::JobCancelled { .. }
        | Error::ReviewRepository { reason: ReviewRepositoryRejection::Interrupted } => Err(error),
        error => Ok(ReviewHotspotInput::Unavailable { reason: error.to_string() }),
    }
}

#[derive(Clone, Copy)]
pub struct ReviewHotspotWindow<'a> {
    pub analyzed_at: i64,
    pub checkpoint: &'a dyn Fn() -> Result<()>,
}

pub fn analyze_with_repository_hotspots(
    repo_path: &str,
    inventory: &ReviewAnalysisInventory,
    rules: ReviewOrderRuleInput<'_>,
    window: ReviewHotspotWindow<'_>,
    progress: &mut impl FnMut(usize, usize, Option<usize>, Option<usize>) -> Result<()>,
    begin: &mut dyn FnMut(&ReviewAnalysis) -> Result<String>,
    publish: &mut dyn FnMut(ReviewAnalysisPage) -> Result<()>,
) -> Result<(ReviewAnalysis, ReviewAnalysisPhaseDurations)> {
    let ReviewHotspotWindow { analyzed_at, checkpoint } = window;
    let since = analyzed_at.checked_sub(REVIEW_HOTSPOT_WINDOW_SECONDS).ok_or_else(|| {
        shared_errors::Error::Validation { reason: REVIEW_HOTSPOT_TIME_OUT_OF_RANGE.to_owned() }
    })?;
    checkpoint()?;
    let commits = match git_engine::get_commit_graph(repo_path) {
        Ok(commits) => commits,
        Err(error) => {
            let availability = hotspot_error(error)?;
            checkpoint()?;
            return analyze_pull_request_with_rules_and_hotspots(
                repo_path,
                inventory,
                rules,
                &availability,
                ReviewAnalysisCallbacks { progress, begin, publish },
            );
        }
    };
    checkpoint()?;
    let availability = if commits.len() >= git_engine::MAX_COMMIT_GRAPH_NODES {
        ReviewHotspotInput::Unavailable { reason: REVIEW_HOTSPOT_GRAPH_LIMIT.to_owned() }
    } else {
        match from_indexed_commits(repo_path, &commits, since, checkpoint) {
            Ok(FileHotspots::Available { files, .. }) => ReviewHotspotInput::Available(
                files
                    .into_iter()
                    .filter(|file| file.hotspot)
                    .map(|file| (file.path, file.commit_count))
                    .collect(),
            ),
            Ok(FileHotspots::Unavailable { reason }) => ReviewHotspotInput::Unavailable { reason },
            Ok(FileHotspots::IndexBuilding | FileHotspots::SnapshotReplaced) => {
                ReviewHotspotInput::Unavailable {
                    reason: REVIEW_HOTSPOT_HISTORY_CHANGED.to_owned(),
                }
            }
            Err(error) => hotspot_error(error)?,
        }
    };
    checkpoint()?;
    analyze_pull_request_with_rules_and_hotspots(
        repo_path,
        inventory,
        rules,
        &availability,
        ReviewAnalysisCallbacks { progress, begin, publish },
    )
}
