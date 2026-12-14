use shared_types::provider::ProviderReviewerCandidate;

use crate::model::PullRequestRowView;

pub const REVIEWER_QUERY_MIN_CHARS: usize = 2;
pub const REVIEWER_SUGGESTION_LIMIT: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewerSuggestion {
    pub login: String,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReviewerPool {
    past: Vec<String>,
    excluded: Vec<String>,
}

impl ReviewerPool {
    pub fn of<'a>(
        rows: impl IntoIterator<Item = &'a PullRequestRowView>,
        current: &PullRequestRowView,
    ) -> Self {
        let excluded: Vec<String> = current
            .detail
            .reviewers
            .iter()
            .flatten()
            .map(|reviewer| reviewer.login.clone())
            .chain(current.author.clone())
            .collect();
        let mut past: Vec<String> = Vec::new();
        for row in rows.into_iter().filter(|row| {
            row.connection_id == current.connection_id
                && row.repository_remote_id == current.repository_remote_id
        }) {
            for reviewer in row.detail.reviewers.iter().flatten().filter(|reviewer| !reviewer.team)
            {
                let known = past
                    .iter()
                    .chain(&excluded)
                    .any(|login| login.eq_ignore_ascii_case(&reviewer.login));
                if !known {
                    past.push(reviewer.login.clone());
                }
            }
        }
        Self { past, excluded }
    }
}

fn matches(text: &str, query: &str) -> bool {
    text.to_lowercase().contains(query)
}

pub fn rank_reviewer_suggestions(
    query: &str,
    pool: &ReviewerPool,
    provider: &[ProviderReviewerCandidate],
) -> Vec<ReviewerSuggestion> {
    let query = query.trim().to_lowercase();
    if query.chars().count() < REVIEWER_QUERY_MIN_CHARS {
        return Vec::new();
    }
    let mut ranked: Vec<ReviewerSuggestion> = pool
        .past
        .iter()
        .filter(|login| matches(login, &query))
        .map(|login| ReviewerSuggestion { login: login.clone(), detail: None })
        .collect();
    for candidate in provider.iter().filter(|candidate| {
        matches(&candidate.login, &query)
            || candidate.name.as_deref().is_some_and(|name| matches(name, &query))
    }) {
        let known = ranked
            .iter()
            .map(|suggestion| &suggestion.login)
            .chain(&pool.excluded)
            .any(|login| login.eq_ignore_ascii_case(&candidate.login));
        if !known {
            ranked.push(ReviewerSuggestion {
                login: candidate.login.clone(),
                detail: candidate.name.clone(),
            });
        }
    }
    ranked.truncate(REVIEWER_SUGGESTION_LIMIT);
    ranked
}

pub fn accepted_reviewer<'a>(
    login: &str,
    suggestions: &'a [ReviewerSuggestion],
) -> Option<&'a str> {
    suggestions
        .iter()
        .find(|suggestion| suggestion.login.eq_ignore_ascii_case(login))
        .map(|suggestion| suggestion.login.as_str())
}
