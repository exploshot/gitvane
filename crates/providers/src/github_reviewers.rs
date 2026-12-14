use shared_errors::Result;
use shared_types::provider::{ProviderReviewerCandidate, REVIEWER_CANDIDATE_LIMIT};

use crate::contract::identity::RepositoryIdentity;
use crate::github::{GithubAdapter, github_login};
use crate::github_graphql::{RepositoryCollaborators, repository_collaborators as collaborators};
use crate::wire;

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
        let data = self
            .client()
            .execute_github_query::<RepositoryCollaborators>(collaborators::Variables {
                owner: owner.to_owned(),
                name: name.to_owned(),
                query: wire::bounded_text(query, "reviewer query")?,
                first: i64::from(REVIEWER_CANDIDATE_LIMIT),
            })
            .await?;
        let repository = data.repository.ok_or_else(|| wire::rejected("repository"))?;
        repository
            .collaborators
            .ok_or_else(|| wire::rejected("repository collaborators"))?
            .nodes
            .into_iter()
            .flatten()
            .flatten()
            .map(|user| {
                let name = user
                    .name
                    .filter(|name| !name.is_empty())
                    .map(|name| wire::bounded_text(&name, "reviewer name"))
                    .transpose()?;
                Ok(ProviderReviewerCandidate { login: github_login(&user.login)?, name })
            })
            .collect()
    }
}
