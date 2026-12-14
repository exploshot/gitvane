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

fn candidates<'a>(
    users: impl IntoIterator<Item = (&'a str, Option<String>)>,
) -> Result<Vec<ProviderReviewerCandidate>> {
    users
        .into_iter()
        .map(|(login, name)| {
            let name = name
                .filter(|name| !name.is_empty())
                .map(|name| wire::bounded_text(&name, "reviewer name"))
                .transpose()?;
            Ok(ProviderReviewerCandidate { login: github_login(login)?, name })
        })
        .collect()
}

impl GithubAdapter {
    pub async fn assignable_reviewers(
        &self,
        repository: &RepositoryIdentity,
        query: &str,
    ) -> Result<Vec<ProviderReviewerCandidate>> {
        use viewer_permission::RepositoryPermission as Permission;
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
        match permission {
            Some(Permission::ADMIN | Permission::MAINTAIN | Permission::WRITE) => {
                let nodes = self
                    .client()
                    .execute_github_query::<RepositoryCollaborators>(collaborators::Variables {
                        owner: owner.to_owned(),
                        name: name.to_owned(),
                        query,
                        first,
                    })
                    .await?
                    .repository
                    .ok_or_else(|| wire::rejected("repository"))?
                    .collaborators
                    .ok_or_else(|| wire::rejected("repository collaborators"))?
                    .nodes;
                candidates(
                    nodes.iter().flatten().flatten().map(|u| (u.login.as_str(), u.name.clone())),
                )
            }
            Some(
                Permission::TRIAGE
                | Permission::TRIAGE_PLUS
                | Permission::MODERATE
                | Permission::READ,
            ) => {
                let nodes = self
                    .client()
                    .execute_github_query::<RepositoryAssignableUsers>(assignable::Variables {
                        owner: owner.to_owned(),
                        name: name.to_owned(),
                        query,
                        first,
                    })
                    .await?
                    .repository
                    .ok_or_else(|| wire::rejected("repository"))?
                    .assignable_users
                    .nodes;
                candidates(
                    nodes.iter().flatten().flatten().map(|u| (u.login.as_str(), u.name.clone())),
                )
            }
            Some(Permission::Other(_)) | None => Err(wire::rejected("viewer permission")),
        }
    }
}
