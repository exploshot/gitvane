use git2::ObjectType;
use shared_errors::{BisectRejection, Error};
use shared_types::bisect::{BisectPreview, BisectRequest};

use crate::GitEnvironmentPolicy;

const PREVIEW_OPERATION: &str = "preview_bisect";
const NO_WORKTREE: &str = "bisect requires a repository worktree";
const NO_PARENT_DIRECTORY: &str = "repository has no parent directory";
const PATH_NOT_UTF8: &str = "predicted worktree path is not valid UTF-8";

pub fn preview_bisect(
    repo_path: &str,
    request: &BisectRequest,
    environment: GitEnvironmentPolicy,
) -> Result<BisectPreview, Error> {
    let repo = crate::repository::open_repository(repo_path)?;
    super::validate_bisect_paths(&request.paths)?;
    let good_id = crate::revision::revparse_peeled(&repo, &request.good, ObjectType::Commit)?.id();
    let bad_id = crate::revision::revparse_peeled(&repo, &request.bad, ObjectType::Commit)?.id();
    let merge_base_first = super::classify_pair(&repo, good_id, bad_id, PREVIEW_OPERATION)?;
    let (first_commit, commits, steps) = if merge_base_first {
        let merge_base = repo
            .merge_base(good_id, bad_id)
            .map_err(|error| crate::repository::git_err(PREVIEW_OPERATION, error))?;
        (merge_base.to_string(), 1, None)
    } else {
        let bad_text = bad_id.to_string();
        let good_text = vec![good_id.to_string()];
        let query = super::read::BisectRangeQuery {
            bad: &bad_text,
            good: &good_text,
            first_parent: request.first_parent,
            paths: &request.paths,
        };
        let vars = super::read::bisect_vars(&repo, environment, &query, &|| Ok(()))?;
        let Some(next) = vars.next_commit else {
            return Err(Error::Bisect { reason: BisectRejection::NothingToTest });
        };
        let Some(commits) = vars.remaining else {
            return Err(Error::Bisect {
                reason: BisectRejection::Git {
                    detail: "rev-list --bisect-vars produced no bisect_all count".to_owned(),
                },
            });
        };
        (next, commits, vars.steps)
    };
    let (_, folder_name) = super::bisect_worktree_names(&repo, bad_id)?;
    let workdir =
        repo.workdir().ok_or_else(|| Error::Validation { reason: NO_WORKTREE.to_owned() })?;
    let parent = workdir
        .parent()
        .ok_or_else(|| Error::Validation { reason: NO_PARENT_DIRECTORY.to_owned() })?;
    let predicted_path = parent.join(&folder_name);
    let worktree_path = predicted_path
        .to_str()
        .ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_owned() })?
        .to_owned();
    Ok(BisectPreview {
        good: good_id.to_string(),
        bad: bad_id.to_string(),
        first_commit,
        commits,
        steps,
        merge_base_first,
        worktree_path,
    })
}
