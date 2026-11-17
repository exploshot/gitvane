use shared_types::provider::{
    ProviderCheck, ProviderCheckPage, ProviderIssue, ProviderKind, ProviderReferenceOutcome,
    ProviderReviewDiagnostic, ProviderReviewDiagnosticKind,
};
use shared_types::{PrReviewDecision, TrackerIssuePreview};

use super::provider_review::{state_label, state_tone};
use super::stack::{review_label, review_tone};
use super::{IssueView, is_browsable};
use crate::atoms::BadgeTone;
use crate::copy;

const CHECK_SUCCESS_STATES: [&str; 1] = ["success"];
const CHECK_FAILURE_STATES: [&str; 4] = ["failure", "failed", "error", "timed_out"];
const CHECK_NEUTRAL_STATES: [&str; 3] = ["neutral", "skipped", "cancelled"];

#[derive(Debug, Clone)]
pub enum ProviderReference {
    Preview(Box<ProviderReferenceOutcome>),
    Link(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderCardView {
    pub title: Option<String>,
    pub badges: Vec<(&'static str, BadgeTone)>,
    pub sections: Vec<(&'static str, Vec<String>)>,
    pub web_url: String,
}

#[derive(Debug, Clone)]
pub enum PillCardBody {
    Tracker { view: IssueView, issue: Box<TrackerIssuePreview> },
    Provider(ProviderCardView),
}

impl PillCardBody {
    pub fn tracker(issue: Box<TrackerIssuePreview>) -> Self {
        Self::Tracker { view: IssueView::previewed(&issue), issue }
    }
}

impl ProviderCardView {
    pub fn of(reference: &ProviderReference) -> Option<Self> {
        let card = match reference {
            ProviderReference::Link(url) => Self::link(url),
            ProviderReference::Preview(outcome) => match &**outcome {
                ProviderReferenceOutcome::Issue { issue } => Self::issue(issue),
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
                        title: Some(request.title.clone()),
                        badges: badges.into_iter().flatten().collect(),
                        sections: [
                            (copy::PROVIDER_CARD_AUTHOR, vec![request.author.clone()]),
                            (
                                copy::PROVIDER_CARD_BRANCHES,
                                vec![copy::repo_pr_branches(
                                    &request.source_branch,
                                    &request.target_branch,
                                )],
                            ),
                            (
                                copy::PROVIDER_CARD_CHECKS,
                                checks_line(checks.as_ref(), statuses.as_ref())
                                    .into_iter()
                                    .collect(),
                            ),
                        ]
                        .into_iter()
                        .filter(|(_, lines)| !lines.is_empty())
                        .collect(),
                        web_url: request.web_url.clone(),
                    }
                }
            },
        };
        is_browsable(&card.web_url).then_some(card)
    }

    fn link(url: &str) -> Self {
        Self { title: None, badges: Vec::new(), sections: Vec::new(), web_url: url.to_owned() }
    }

    fn issue(issue: &ProviderIssue) -> Self {
        let source = match issue.source {
            ProviderKind::GitHub => copy::ISSUES_SOURCE_GITHUB,
            ProviderKind::GitLab => copy::ISSUES_SOURCE_GITLAB,
        };
        let linked = issue
            .details
            .iter()
            .filter_map(|details| details.linked_issues.as_ref())
            .flatten()
            .map(|link| copy::provider_card_link(&link.id, &link.title))
            .collect();
        Self {
            title: Some(issue.title.clone()),
            badges: vec![
                (state_label(issue.state), state_tone(issue.state)),
                (source, BadgeTone::Neutral),
            ],
            sections: [
                (copy::ISSUE_FIELD_ASSIGNEES, issue.assignees.clone()),
                (copy::ISSUE_LABELS, issue.labels.clone()),
                (copy::ISSUE_LINKED_ISSUES, linked),
            ]
            .into_iter()
            .filter(|(_, lines)| !lines.is_empty())
            .collect(),
            web_url: issue.web_url.clone(),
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
    Some(copy::repo_pr_checks(success, failure, total - success - failure - neutral))
}

fn check_state(check: &ProviderCheck) -> &str {
    if let Some(conclusion) = &check.conclusion { conclusion } else { &check.status }
}
