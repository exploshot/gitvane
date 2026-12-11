use std::collections::BTreeMap;

use shared_errors::{Error, Result, TeamDocumentRejection};
use shared_types::provider::ProviderReviewComment;
use team_docs::{ProviderThread, ThreadComment, ThreadOrigin};

pub fn provider_threads(
    provider: &str,
    comments: &[ProviderReviewComment],
) -> Result<Vec<ProviderThread>> {
    let mut grouped: BTreeMap<String, Vec<&ProviderReviewComment>> = BTreeMap::new();
    for comment in comments {
        let thread_id = comment
            .thread_id
            .clone()
            .ok_or(Error::TeamDocument { reason: TeamDocumentRejection::UnknownThread })?;
        grouped.entry(thread_id).or_default().push(comment);
    }
    grouped
        .into_iter()
        .map(|(thread_id, members)| {
            let root = members
                .first()
                .ok_or(Error::TeamDocument { reason: TeamDocumentRejection::UnknownThread })?;
            Ok(ProviderThread {
                origin: ThreadOrigin { provider: provider.to_owned(), thread_id },
                path: root.path.clone(),
                line: root.line,
                resolved: members.iter().any(|member| member.resolved == Some(true)),
                comments: members
                    .iter()
                    .map(|member| ThreadComment {
                        external_id: Some(member.id.clone()),
                        author: member.author.login.clone(),
                        body: member.body.clone(),
                    })
                    .collect(),
            })
        })
        .collect()
}
