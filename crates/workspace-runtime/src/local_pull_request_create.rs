use shared_errors::{Error, Result};

const ID_PREFIX: &str = "local-";
const CREATE_BUSY: &str = "The local pull request reference is busy; try again";
const CREATE_EXISTS: &str = "A local pull request with this id already exists";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPullRequestDraft {
    pub title: String,
    pub base: String,
    pub head: String,
}

pub fn create_local_pull_request(
    repo_path: &str,
    draft: LocalPullRequestDraft,
) -> Result<git_engine::LocalPullRequest> {
    let generated = store::RecordId::generate()?;
    let request = git_engine::CreateLocalPullRequestRequest {
        id: git_engine::LocalPullRequestId::parse(&format!("{ID_PREFIX}{}", generated.as_str()))?,
        title: draft.title,
        base: draft.base,
        head: draft.head,
    };
    match git_engine::create_local_pull_request(
        repo_path,
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )? {
        git_engine::CreateLocalPullRequestOutcome::Created(record) => Ok(record),
        git_engine::CreateLocalPullRequestOutcome::Refused(
            git_engine::LocalPullRequestCreateRefusal::Busy,
        ) => Err(Error::Validation { reason: CREATE_BUSY.to_owned() }),
        git_engine::CreateLocalPullRequestOutcome::Refused(
            git_engine::LocalPullRequestCreateRefusal::AlreadyExists { .. },
        ) => Err(Error::Validation { reason: CREATE_EXISTS.to_owned() }),
    }
}
