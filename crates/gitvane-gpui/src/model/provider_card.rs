use gitvane_core::ci_finished::{
    CHECK_FAILURE_STATES, CHECK_NEUTRAL_STATES, CHECK_SUCCESS_STATES, check_state,
};
use shared_types::provider::{
    ProviderCheckPage, ProviderIssue, ProviderKind, ProviderReferenceOutcome,
    ProviderReviewDiagnostic, ProviderReviewDiagnosticKind,
};
use shared_types::{
    PrReviewDecision, TrackerAssignee, TrackerColor, TrackerField, TrackerIssuePreview,
};

use super::provider_review::{state_label, state_tone};
use super::stack::{review_label, review_tone};
use super::{IssueView, assignee_label, is_browsable};
use crate::atoms::BadgeTone;
use crate::copy;

#[derive(Debug, Clone)]
pub enum ProviderReference {
    Preview(Box<ProviderReferenceOutcome>),
    Link(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct CardValue {
    pub text: String,
    pub color: Option<u32>,
    pub avatar: Option<String>,
    pub chip: bool,
    pub tag: Option<String>,
}

impl From<String> for CardValue {
    fn from(text: String) -> Self {
        Self { text, color: None, avatar: None, chip: false, tag: None }
    }
}

fn plain(lines: impl IntoIterator<Item = String>) -> Vec<CardValue> {
    lines.into_iter().map(CardValue::from).collect()
}

fn chips(labels: impl IntoIterator<Item = String>) -> Vec<CardValue> {
    labels.into_iter().map(|label| CardValue { chip: true, ..CardValue::from(label) }).collect()
}

pub fn colour_code(color: TrackerColor) -> u32 {
    (u32::from(color.red) << 16) | (u32::from(color.green) << 8) | u32::from(color.blue)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardTarget {
    Issue,
    PullRequest(u64),
    Link(String),
    Reference(String),
    Commit { oid: String, url: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct CardView {
    pub target: CardTarget,
    pub heading: String,
    pub description: Option<String>,
    pub badges: Vec<(&'static str, BadgeTone)>,
    pub sections: Vec<(&'static str, Vec<CardValue>)>,
}

#[derive(Debug, Clone)]
pub enum PillCardBody {
    Tracker(Box<TrackerIssuePreview>),
    Provider(CardView),
}

impl PillCardBody {
    pub fn source_label(&self, connection_label: impl Fn(&str) -> Option<String>) -> String {
        match self {
            Self::Tracker(issue) => match connection_label(&issue.connection_id) {
                Some(connection) => copy::issue_source_label(&connection, &issue.project.name),
                None => issue.project.name.clone(),
            },
            Self::Provider(card) => card.heading.clone(),
        }
    }

    pub fn card(&self, branches: Vec<String>) -> CardView {
        match self {
            Self::Tracker(issue) => {
                CardView::tracker(&IssueView { branches, ..IssueView::previewed(issue) }, issue)
            }
            Self::Provider(card) => card.clone(),
        }
    }
}

impl CardView {
    pub fn tracker(view: &IssueView, issue: &TrackerIssuePreview) -> Self {
        let named = |label, field: &Option<TrackerField>| {
            let value = |field: &TrackerField| CardValue {
                color: field.color.map(colour_code),
                ..CardValue::from(field.name.clone())
            };
            (label, field.iter().map(value).collect::<Vec<_>>())
        };
        let people = |users: &[TrackerAssignee]| {
            users
                .iter()
                .map(|user| CardValue {
                    avatar: Some(assignee_label(user).to_owned()),
                    ..CardValue::from(assignee_label(user).to_owned())
                })
                .collect::<Vec<_>>()
        };
        let details = issue.details.as_ref();
        let comments = details
            .and_then(|details| details.comments.as_ref())
            .into_iter()
            .flatten()
            .map(|comment| copy::issue_comment_line(comment.author.as_deref(), &comment.body));
        let pull_requests = details
            .and_then(|details| details.linked_pull_requests.as_ref())
            .into_iter()
            .flatten()
            .map(|linked| copy::issue_linked_line(&linked.relationship, &linked.id, &linked.title));
        Self {
            target: CardTarget::Issue,
            heading: copy::provider_card_link(&view.id, &view.summary),
            description: view.description.clone(),
            badges: Vec::new(),
            sections: vec![
                (copy::ISSUE_FIELD_PROJECT, plain([issue.project.name.clone()])),
                named(copy::ISSUE_FIELD_TYPE, &issue.issue_type),
                named(copy::ISSUE_FIELD_STATE, &issue.state),
                named(copy::ISSUES_COLUMN_PRIORITY, &issue.priority),
                (copy::ISSUE_FIELD_REPORTER, people(issue.reporter.as_slice())),
                (copy::ISSUE_FIELD_ASSIGNEES, people(&issue.assignees)),
                (copy::ISSUE_LABELS, chips(issue.labels.clone())),
                (copy::ISSUE_BRANCHES, plain(view.branches.clone())),
                (
                    copy::ISSUE_LINKED_ISSUES,
                    issue
                        .linked_issues
                        .iter()
                        .map(|linked| CardValue {
                            tag: linked.state.as_ref().map(|state| state.name.clone()),
                            ..CardValue::from(copy::issue_linked_line(
                                &linked.link_type,
                                &linked.issue_id,
                                &linked.summary,
                            ))
                        })
                        .collect(),
                ),
                (copy::ISSUE_LINKED_PULL_REQUESTS, plain(pull_requests)),
                (copy::ISSUE_COMMENTS, plain(comments)),
            ],
        }
    }

    pub fn of(reference: &ProviderReference, key: &str) -> Option<Self> {
        let url = match reference {
            ProviderReference::Link(url) => url,
            ProviderReference::Preview(outcome) => match &**outcome {
                ProviderReferenceOutcome::Issue { issue } => &issue.web_url,
                ProviderReferenceOutcome::PullRequest { request, .. } => &request.web_url,
            },
        };
        if !is_browsable(url) {
            return None;
        }
        Some(match reference {
            ProviderReference::Link(url) => Self::link(key, url),
            ProviderReference::Preview(outcome) => match &**outcome {
                ProviderReferenceOutcome::Issue { issue } => Self::issue(key, issue),
                ProviderReferenceOutcome::PullRequest {
                    request,
                    checks,
                    statuses,
                    review_decision,
                    diagnostics,
                } => {
                    let review = review_badge(*review_decision, diagnostics);
                    let badges = [
                        Some((state_label(request.state), state_tone(request.state))),
                        request.draft.then_some((copy::PR_DRAFT, BadgeTone::Neutral)),
                        review,
                    ];
                    Self {
                        target: CardTarget::PullRequest(request.number),
                        heading: copy::provider_card_link(key, &request.title),
                        description: None,
                        badges: badges.into_iter().flatten().collect(),
                        sections: [
                            (copy::PROVIDER_CARD_AUTHOR, plain([request.author.clone()])),
                            (
                                copy::PROVIDER_CARD_BRANCHES,
                                plain([copy::repo_pr_branches(
                                    &request.source_branch,
                                    &request.target_branch,
                                )]),
                            ),
                            (
                                copy::PROVIDER_CARD_CHECKS,
                                plain(checks_line(checks.as_ref(), statuses.as_ref())),
                            ),
                        ]
                        .into(),
                    }
                }
            },
        })
    }

    fn link(key: &str, url: &str) -> Self {
        Self {
            target: CardTarget::Link(url.to_owned()),
            heading: key.to_owned(),
            description: None,
            badges: Vec::new(),
            sections: Vec::new(),
        }
    }

    fn issue(key: &str, issue: &ProviderIssue) -> Self {
        let source = match issue.source {
            ProviderKind::GitHub => copy::ISSUES_SOURCE_GITHUB,
            ProviderKind::GitLab => copy::ISSUES_SOURCE_GITLAB,
        };
        let linked = issue
            .details
            .iter()
            .filter_map(|details| details.linked_issues.as_ref())
            .flatten()
            .map(|link| copy::provider_card_link(&link.id, &link.title));
        Self {
            target: CardTarget::Issue,
            heading: copy::provider_card_link(key, &issue.title),
            description: None,
            badges: vec![
                (state_label(issue.state), state_tone(issue.state)),
                (source, BadgeTone::Neutral),
            ],
            sections: [
                (copy::ISSUE_FIELD_ASSIGNEES, plain(issue.assignees.clone())),
                (copy::ISSUE_LABELS, chips(issue.labels.clone())),
                (copy::ISSUE_LINKED_ISSUES, plain(linked)),
            ]
            .into(),
        }
    }
}

fn review_badge(
    decision: Option<PrReviewDecision>,
    diagnostics: &[ProviderReviewDiagnostic],
) -> Option<(&'static str, BadgeTone)> {
    match decision {
        Some(decision) => Some((review_label(decision), review_tone(decision))),
        None if diagnostics
            .iter()
            .any(|diagnostic| diagnostic.kind == ProviderReviewDiagnosticKind::Approvals) =>
        {
            None
        }
        None => Some((copy::PROVIDER_CARD_NO_REVIEW, BadgeTone::Neutral)),
    }
}

fn checks_line(
    checks: Option<&ProviderCheckPage>,
    statuses: Option<&ProviderCheckPage>,
) -> Option<String> {
    let (checks, statuses) = checks.zip(statuses)?;
    let complete =
        |page: &ProviderCheckPage| page.next_cursor.is_none() && page.diagnostics.is_empty();
    if !complete(checks) || !complete(statuses) {
        return None;
    }
    let states: Vec<&str> = checks.items.iter().chain(&statuses.items).map(check_state).collect();
    let counted =
        |set: &[&str]| -> i64 { states.iter().map(|state| i64::from(set.contains(state))).sum() };
    let total: i64 = states.iter().map(|_| 1).sum();
    let success = counted(&CHECK_SUCCESS_STATES);
    let failure = counted(&CHECK_FAILURE_STATES);
    let neutral = counted(&CHECK_NEUTRAL_STATES);
    Some(copy::provider_card_checks(success, failure, neutral, total - success - failure - neutral))
}
