use shared_types::check_outcome::{CheckOutcome, FORK_PIPELINE_NOT_COUNTED};
use shared_types::provider::{
    ProviderCheckPage, ProviderIssue, ProviderKind, ProviderReferenceOutcome,
    ProviderReviewDiagnostic, ProviderReviewDiagnosticKind,
};
use shared_types::{
    PrReviewDecision, TrackerAssignee, TrackerColor, TrackerField, TrackerIssuePreview,
    TrackerLinkedIssue,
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

impl From<&TrackerLinkedIssue> for CardValue {
    fn from(linked: &TrackerLinkedIssue) -> Self {
        Self {
            tag: linked.state.as_ref().map(|state| state.name.clone()),
            ..Self::from(copy::issue_linked_line(
                &linked.link_type,
                &linked.issue_id,
                &linked.summary,
            ))
        }
    }
}

fn plain(lines: impl IntoIterator<Item = String>) -> Vec<CardValue> {
    lines.into_iter().map(CardValue::from).collect()
}

fn and_more(mut values: Vec<CardValue>, more: bool) -> Vec<CardValue> {
    values.extend(more.then(|| CardValue::from(copy::ISSUE_MORE_NOT_SHOWN.to_owned())));
    values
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
                (copy::ISSUE_FIELD_PROJECT.as_str(), plain([issue.project.name.clone()])),
                named(copy::ISSUE_FIELD_TYPE.as_str(), &issue.issue_type),
                named(copy::ISSUE_FIELD_STATE.as_str(), &issue.state),
                named(copy::ISSUES_COLUMN_PRIORITY.as_str(), &issue.priority),
                (copy::ISSUE_FIELD_REPORTER.as_str(), people(issue.reporter.as_slice())),
                (
                    copy::ISSUE_FIELD_ASSIGNEES.as_str(),
                    and_more(people(&issue.assignees), issue.more_assignees),
                ),
                (
                    copy::ISSUE_LABELS.as_str(),
                    and_more(chips(issue.labels.clone()), issue.more_labels),
                ),
                (copy::ISSUE_BRANCHES.as_str(), plain(view.branches.clone())),
                (
                    copy::ISSUE_LINKED_ISSUES.as_str(),
                    issue.linked_issues.iter().map(CardValue::from).collect(),
                ),
                (copy::ISSUE_LINKED_PULL_REQUESTS.as_str(), plain(pull_requests)),
                (copy::ISSUE_COMMENTS.as_str(), plain(comments)),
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
                        Some((state_label(request.state).as_str(), state_tone(request.state))),
                        request.draft.then_some((copy::PR_DRAFT.as_str(), BadgeTone::Neutral)),
                        review,
                    ];
                    Self {
                        target: CardTarget::PullRequest(request.number),
                        heading: copy::provider_card_link(key, &request.title),
                        description: None,
                        badges: badges.into_iter().flatten().collect(),
                        sections: [
                            (copy::PROVIDER_CARD_AUTHOR.as_str(), plain([request.author.clone()])),
                            (
                                copy::PROVIDER_CARD_BRANCHES.as_str(),
                                plain([copy::repo_pr_branches(
                                    request.source_branch.as_deref(),
                                    &request.target_branch,
                                )]),
                            ),
                            (
                                copy::PROVIDER_CARD_CHECKS.as_str(),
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
            ProviderKind::GitHub => copy::ISSUES_SOURCE_GITHUB.as_str(),
            ProviderKind::GitLab => copy::ISSUES_SOURCE_GITLAB.as_str(),
            ProviderKind::Forgejo => copy::ISSUES_SOURCE_FORGEJO.as_str(),
        };
        Self {
            target: CardTarget::Issue,
            heading: copy::provider_card_link(key, &issue.title),
            description: None,
            badges: vec![
                (state_label(issue.state).as_str(), state_tone(issue.state)),
                (source, BadgeTone::Neutral),
            ],
            sections: [
                (
                    copy::ISSUE_FIELD_ASSIGNEES.as_str(),
                    and_more(plain(issue.assignees.clone()), issue.more_assignees),
                ),
                (
                    copy::ISSUE_LABELS.as_str(),
                    and_more(chips(issue.labels.clone()), issue.more_labels),
                ),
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
        Some(decision) => Some((review_label(decision).as_str(), review_tone(decision))),
        None if diagnostics
            .iter()
            .any(|diagnostic| diagnostic.kind == ProviderReviewDiagnosticKind::Approvals) =>
        {
            None
        }
        None => Some((copy::PROVIDER_CARD_NO_REVIEW.as_str(), BadgeTone::Neutral)),
    }
}

fn checks_line(
    checks: Option<&ProviderCheckPage>,
    statuses: Option<&ProviderCheckPage>,
) -> Option<String> {
    let (checks, statuses) = checks.zip(statuses)?;
    let complete = |page: &ProviderCheckPage| {
        page.next_cursor.is_none()
            && page.diagnostics.iter().all(|note| note.message == FORK_PIPELINE_NOT_COUNTED)
    };
    if !complete(checks) || !complete(statuses) {
        return None;
    }
    if checks.only_in_fork() && statuses.items.is_empty() {
        return Some(copy::PR_ACTION_CHECKS_FORK.to_owned());
    }
    let (mut passed, mut failed, mut cancelled, mut neutral, mut pending) = (0, 0, 0, 0, 0);
    for check in checks.items.iter().chain(&statuses.items).filter(|check| !check.superseded) {
        match CheckOutcome::of_check(check) {
            CheckOutcome::Passed => passed += 1,
            CheckOutcome::Failed => failed += 1,
            CheckOutcome::Cancelled => cancelled += 1,
            CheckOutcome::Neutral => neutral += 1,
            CheckOutcome::Running | CheckOutcome::Pending | CheckOutcome::Unknown => pending += 1,
        }
    }
    Some(copy::provider_card_checks(passed, failed, cancelled, neutral, pending))
}
