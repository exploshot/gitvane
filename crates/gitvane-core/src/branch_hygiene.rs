use shared_errors::Result;
use shared_types::BranchHygieneReport;

pub fn classify(repo_path: &str, base_ref: &str) -> Result<BranchHygieneReport> {
    git_engine::classify_local_branches(
        repo_path,
        base_ref,
        git_engine::BranchHygieneLimits::standard(),
    )
}
