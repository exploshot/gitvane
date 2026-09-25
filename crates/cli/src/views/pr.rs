use shared_types::pull_request_ipc::{NormalizedPullRequest, PrPageResponse, PrReviewDecision};

use crate::views::{render_table, sanitize};

const LIST_TITLE: &str = "Pull requests";
const LIST_HEADERS: [&str; 9] =
    ["NUMBER", "TITLE", "STATE", "AUTHOR", "LABELS", "BASE", "HEAD", "REVIEW", "UPDATED"];
const SHOW_FIELDS: [&str; 13] = [
    "Id",
    "Repository",
    "Remote id",
    "Number",
    "Title",
    "State",
    "Author",
    "Base oid",
    "Head oid",
    "Review decision",
    "Labels",
    "Fetched at",
    "Updated at",
];

pub fn pull_request_list(result: &PrPageResponse) -> String {
    let rows = result
        .items
        .iter()
        .map(|item| {
            [
                item.number.to_string(),
                sanitize(&item.title),
                state(&item.state),
                optional(item.author.as_deref()),
                labels(item.labels.as_deref()),
                optional(item.base_oid.as_deref()),
                sanitize(&item.head_oid),
                review_decision(item.review_decision),
                match item.provider_updated_at {
                    Some(value) => value.to_string(),
                    None => String::new(),
                },
            ]
        })
        .collect();
    render_table(LIST_TITLE, LIST_HEADERS, rows)
}

pub fn pull_request_show(result: &NormalizedPullRequest) -> String {
    let values = [
        sanitize(&result.id),
        sanitize(&result.provider_repository_id),
        sanitize(&result.remote_pull_request_id),
        result.number.to_string(),
        sanitize(&result.title),
        state(&result.state),
        optional(result.author.as_deref()),
        optional(result.base_oid.as_deref()),
        sanitize(&result.head_oid),
        review_decision(result.review_decision),
        labels(result.labels.as_deref()),
        result.fetched_at.to_string(),
        match result.provider_updated_at {
            Some(value) => value.to_string(),
            None => String::new(),
        },
    ];
    SHOW_FIELDS.iter().zip(values).map(|(field, value)| format!("{field}: {value}\n")).collect()
}

fn state(value: &shared_types::pr_query::PrQueryState) -> String {
    match value {
        shared_types::pr_query::PrQueryState::Open => "open",
        shared_types::pr_query::PrQueryState::Merged => "merged",
        shared_types::pr_query::PrQueryState::Closed => "closed",
        shared_types::pr_query::PrQueryState::Locked => "locked",
    }
    .to_owned()
}

fn review_decision(value: Option<PrReviewDecision>) -> String {
    match value {
        Some(PrReviewDecision::Approved) => "approved",
        Some(PrReviewDecision::ChangesRequested) => "changes requested",
        Some(PrReviewDecision::ReviewRequired) => "review required",
        None => String::new(),
    }
    .to_owned()
}

fn optional(value: Option<&str>) -> String {
    match value {
        Some(value) => sanitize(value),
        None => String::new(),
    }
}

fn labels(value: Option<&[String]>) -> String {
    match value {
        Some(values) => values.iter().map(|label| sanitize(label)).collect::<Vec<_>>().join(", "),
        None => String::new(),
    }
}
