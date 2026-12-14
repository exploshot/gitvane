use shared_errors::Result;
use shared_types::provider::{ProviderReviewerCandidate, REVIEWER_CANDIDATE_LIMIT};

use crate::contract::identity::RepositoryIdentity;
use crate::github::{GithubAdapter, github_login};
use crate::github_graphql::{
    RepositoryAssignableUsers, RepositoryCollaborators, RepositoryViewerPermission,
    repository_assignable_users as assignable, repository_collaborators as collaborators,
    repository_viewer_permission as viewer_permission,
};
use crate::wire;

#[derive(Clone, Copy)]
enum ReviewerSource {
    Collaborators,
    AssignableUsers,
}

impl ReviewerSource {
    fn for_permission(permission: Option<viewer_permission::RepositoryPermission>) -> Result<Self> {
        use viewer_permission::RepositoryPermission as Permission;
        match permission {
            Some(Permission::ADMIN | Permission::MAINTAIN | Permission::WRITE) => {
                Ok(Self::Collaborators)
            }
            Some(Permission::TRIAGE | Permission::READ) => Ok(Self::AssignableUsers),
            Some(Permission::Other(_)) | None => Err(wire::rejected("viewer permission")),
        }
    }
}

fn candidate(login: &str, name: Option<String>) -> Result<ProviderReviewerCandidate> {
    let name = name
        .filter(|name| !name.is_empty())
        .map(|name| wire::bounded_text(&name, "reviewer name"))
        .transpose()?;
    Ok(ProviderReviewerCandidate { login: github_login(login)?, name })
}

impl GithubAdapter {
    pub async fn assignable_reviewers(
        &self,
        repository: &RepositoryIdentity,
        query: &str,
    ) -> Result<Vec<ProviderReviewerCandidate>> {
        if repository.scope() != self.scope() {
            return Err(wire::rejected("repository account scope"));
        }
        let (owner, name) = repository.locator().require_flat()?;
        let query = wire::bounded_text(query, "reviewer query")?;
        let first = i64::from(REVIEWER_CANDIDATE_LIMIT);
        let permission = self
            .client()
            .execute_github_query::<RepositoryViewerPermission>(viewer_permission::Variables {
                owner: owner.to_owned(),
                name: name.to_owned(),
            })
            .await?
            .repository
            .ok_or_else(|| wire::rejected("repository"))?
            .viewer_permission;
        match ReviewerSource::for_permission(permission)? {
            ReviewerSource::Collaborators => {
                let data = self
                    .client()
                    .execute_github_query::<RepositoryCollaborators>(collaborators::Variables {
                        owner: owner.to_owned(),
                        name: name.to_owned(),
                        query,
                        first,
                    })
                    .await?;
                data.repository
                    .ok_or_else(|| wire::rejected("repository"))?
                    .collaborators
                    .ok_or_else(|| wire::rejected("repository collaborators"))?
                    .nodes
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|user| candidate(&user.login, user.name))
                    .collect()
            }
            ReviewerSource::AssignableUsers => {
                let data = self
                    .client()
                    .execute_github_query::<RepositoryAssignableUsers>(assignable::Variables {
                        owner: owner.to_owned(),
                        name: name.to_owned(),
                        query,
                        first,
                    })
                    .await?;
                data.repository
                    .ok_or_else(|| wire::rejected("repository"))?
                    .assignable_users
                    .nodes
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|user| candidate(&user.login, user.name))
                    .collect()
            }
        }
    }
}
