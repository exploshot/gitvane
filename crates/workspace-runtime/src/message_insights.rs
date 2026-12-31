use serde::{Deserialize, Serialize};
use shared_types::{
    CommitNode, MessageAvailability, MessageInsights, MessageUnavailableReason, MessageWarning,
    RepositoryStatus, TicketPosition, WorkingTreeStatus,
};
use std::collections::BTreeMap;

pub const SAMPLE_LIMIT: u32 = 500;
pub const MESSAGE_MAX_BYTES: usize = 16_384;
const CONVENTIONAL_THRESHOLD_PERCENT: usize = 50;
const SUBJECT_PERCENTILE: usize = 95;
const PERCENT: usize = 100;
const MIN_SUBJECT_LIMIT: usize = 50;
const MAX_SUBJECT_LIMIT: usize = 120;
const TEST_TYPE: &str = "test";
const DOCS_TYPE: &str = "docs";
const TEST_PATH: &str = "test";
const TESTS_PATH: &str = "tests";
const TEST_SUFFIX: &str = ".test.ts";
const SPEC_SUFFIX: &str = ".spec.ts";
const RUST_TEST_SUFFIX: &str = "_test.rs";
const DOCS_PATH: &str = "docs";
const MARKDOWN_EXTENSION: &str = ".md";
const MIN_TICKET_PROJECT_BYTES: usize = 2;
const MAX_TICKET_PROJECT_BYTES: usize = 12;
const TICKET_THRESHOLD_PERCENT: usize = 50;

pub fn ticket_key(word: &str) -> Option<&str> {
    let candidate = word.trim_matches(|ch| matches!(ch, '[' | ']' | '(' | ')' | ':'));
    let (project, number) = candidate.split_once('-')?;
    if valid_ticket_project(project)
        && !number.is_empty()
        && number.bytes().all(|ch| ch.is_ascii_digit())
    {
        Some(candidate)
    } else {
        None
    }
}

pub fn title_ticket(title: &str) -> Option<&str> {
    let (head, _) = title.split_once(": ")?;
    let numbered = head.strip_prefix('#').is_some_and(|number| {
        !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
    });
    (numbered || ticket_key(head) == Some(head)).then_some(head)
}

fn valid_ticket_project(value: &str) -> bool {
    (MIN_TICKET_PROJECT_BYTES..=MAX_TICKET_PROJECT_BYTES).contains(&value.len())
        && value.bytes().all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit())
}

fn valid_conventional_type(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|ch| ch.is_ascii_lowercase())
}

fn valid_conventional_scope(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_' | b'/' | b'.'))
}

fn conventional(subject: &str) -> Option<(&str, Option<&str>)> {
    let (prefix, body) = subject.split_once(": ")?;
    if body.is_empty() {
        return None;
    }
    let prefix = match prefix.strip_suffix('!') {
        Some(value) => value,
        None => prefix,
    };
    let (kind, scope) = match prefix.split_once('(') {
        Some((kind, rest)) => (kind, Some(rest.strip_suffix(')')?)),
        None => (prefix, None),
    };
    if !valid_conventional_type(kind) {
        return None;
    }
    if scope.is_some_and(|value| !valid_conventional_scope(value)) {
        return None;
    }
    Some((kind, scope))
}

type ConventionalPrefix<'a> = (&'a str, Option<&'a str>);
type TicketReference<'a> = (&'a str, TicketPosition);

fn classified(subject: &str) -> (Option<ConventionalPrefix<'_>>, Option<TicketReference<'_>>) {
    let first = subject.split_whitespace().next();
    let last = subject.split_whitespace().last();
    let prefix = first.and_then(ticket_key);
    let suffix = last.and_then(ticket_key);
    let content = if prefix.is_some() {
        match subject.split_once(char::is_whitespace) {
            Some((_, rest)) => rest.trim_start(),
            None => "",
        }
    } else if suffix.is_some() {
        match subject.rsplit_once(char::is_whitespace) {
            Some((rest, _)) => rest.trim_end(),
            None => "",
        }
    } else {
        subject
    };
    let ticket = prefix
        .map(|key| (key, TicketPosition::Prefix))
        .or_else(|| suffix.map(|key| (key, TicketPosition::Suffix)));
    (conventional(content), ticket)
}

fn most_common(counts: &BTreeMap<String, usize>) -> Option<String> {
    counts
        .iter()
        .max_by(|(left, left_count), (right, right_count)| {
            left_count.cmp(right_count).then_with(|| right.cmp(left))
        })
        .map(|(key, _)| key.clone())
}

fn is_test_path(path: &str) -> bool {
    path.split('/').any(|part| part == TEST_PATH || part == TESTS_PATH)
        || [TEST_SUFFIX, SPEC_SUFFIX, RUST_TEST_SUFFIX].iter().any(|suffix| path.ends_with(suffix))
}

fn is_docs_path(path: &str) -> bool {
    path.split('/').any(|part| part == DOCS_PATH) || path.ends_with(MARKDOWN_EXTENSION)
}

fn subject_limit(lengths: &[usize]) -> Option<usize> {
    if lengths.is_empty() {
        return None;
    }
    let index = (lengths.len() * SUBJECT_PERCENTILE).div_ceil(PERCENT).saturating_sub(1);
    lengths.get(index).copied().map(|value| value.clamp(MIN_SUBJECT_LIMIT, MAX_SUBJECT_LIMIT))
}

fn uses_conventional(percent: usize, sampled: usize) -> bool {
    sampled > 0 && percent >= CONVENTIONAL_THRESHOLD_PERCENT
}

pub(crate) fn availability(
    reason: &Option<MessageUnavailableReason>,
    sampled: usize,
    history_complete: bool,
) -> MessageAvailability {
    if reason.is_some() {
        MessageAvailability::Unavailable
    } else if sampled > 0 {
        MessageAvailability::Available
    } else if history_complete {
        MessageAvailability::NoHistory
    } else {
        MessageAvailability::Indexing
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MessageInsightsSample {
    pub bound: u32,
    pub history_complete: bool,
    pub subjects: Vec<String>,
    pub staged_paths: Vec<String>,
}

pub fn sample(
    nodes: &[CommitNode],
    staged_paths: Vec<String>,
    history_complete: bool,
) -> MessageInsightsSample {
    MessageInsightsSample {
        bound: SAMPLE_LIMIT,
        history_complete,
        subjects: nodes.iter().map(|node| node.summary.clone()).collect(),
        staged_paths,
    }
}

fn staged_status_paths(status: &RepositoryStatus) -> Vec<String> {
    status
        .entries
        .iter()
        .filter(|entry| {
            !matches!(
                entry.index_status,
                WorkingTreeStatus::Unmodified
                    | WorkingTreeStatus::Ignored
                    | WorkingTreeStatus::Untracked
            )
        })
        .map(|entry| entry.path.clone())
        .collect()
}

pub fn analyze(
    nodes: &[CommitNode],
    status: &RepositoryStatus,
    message: Option<&str>,
) -> MessageInsights {
    analyze_sample(&sample(nodes, staged_status_paths(status), false), message)
}

pub fn analyze_sample(sample: &MessageInsightsSample, message: Option<&str>) -> MessageInsights {
    let mut types = BTreeMap::new();
    let mut scopes = BTreeMap::new();
    let mut tickets = BTreeMap::new();
    let mut prefix_count = 0;
    let mut suffix_count = 0;
    let mut lengths = Vec::new();
    let mut conventional_count = 0;
    for raw_subject in &sample.subjects {
        let subject = raw_subject.trim();
        if subject.is_empty() {
            continue;
        }
        lengths.push(subject.chars().count());
        let (format, ticket) = classified(subject);
        if let Some((kind, scope)) = format {
            conventional_count += 1;
            *types.entry(kind.to_owned()).or_insert(0) += 1;
            if let Some(scope) = scope {
                *scopes.entry(scope.to_owned()).or_insert(0) += 1;
            }
        }
        if let Some((key, position)) = ticket {
            let project = match key.split_once('-') {
                Some((project, _)) => project,
                None => key,
            };
            *tickets.entry(project.to_owned()).or_insert(0) += 1;
            match position {
                TicketPosition::Prefix => prefix_count += 1,
                TicketPosition::Suffix => suffix_count += 1,
            }
        }
    }
    let sampled = lengths.len();
    lengths.sort_unstable();
    let percent = conventional_count * PERCENT / sampled.max(1);
    let uses_conventional = uses_conventional(percent, sampled);
    let limit = subject_limit(&lengths);
    let staged = &sample.staged_paths;
    let suggested_scope = scopes
        .keys()
        .filter_map(|scope| {
            let matches =
                staged.iter().filter(|path| path.split('/').any(|part| part == scope)).count();
            (matches > 0).then_some((scope.clone(), matches, scopes[scope]))
        })
        .max_by(|left, right| left.1.cmp(&right.1).then_with(|| left.2.cmp(&right.2)))
        .map(|entry| entry.0)
        .filter(|_| uses_conventional);
    let suggested_type = if !uses_conventional {
        None
    } else if staged.iter().all(|path| is_test_path(path))
        && !staged.is_empty()
        && types.contains_key(TEST_TYPE)
    {
        Some(TEST_TYPE.to_owned())
    } else if staged.iter().all(|path| is_docs_path(path))
        && !staged.is_empty()
        && types.contains_key(DOCS_TYPE)
    {
        Some(DOCS_TYPE.to_owned())
    } else {
        most_common(&types)
    };
    let ticket_position = if sampled == 0 {
        None
    } else if prefix_count * PERCENT / sampled >= TICKET_THRESHOLD_PERCENT
        && prefix_count > suffix_count
    {
        Some(TicketPosition::Prefix)
    } else if suffix_count * PERCENT / sampled >= TICKET_THRESHOLD_PERCENT
        && suffix_count > prefix_count
    {
        Some(TicketPosition::Suffix)
    } else {
        None
    };
    let report = MessageInsights {
        availability: availability(&None, sampled, sample.history_complete),
        unavailable_reason: None,
        history_complete: sample.history_complete,
        sampled_commits: sampled,
        conventional_percent: percent,
        conventional: uses_conventional,
        scopes: scopes.into_keys().collect(),
        ticket_keys: tickets.into_keys().collect(),
        ticket_position,
        subject_lengths: lengths,
        subject_limit: limit,
        suggested_type,
        suggested_scope,
        warnings: Vec::new(),
    };
    with_message(report, message)
}

pub(crate) fn with_message(mut report: MessageInsights, message: Option<&str>) -> MessageInsights {
    let Some(message) = message else {
        return report;
    };
    let subject = match message.lines().next() {
        Some(value) => value.trim(),
        None => "",
    };
    let (format, ticket) = classified(subject);
    if format.is_some() {
        report.suggested_type = None;
        report.suggested_scope = None;
    }
    if report.subject_limit.is_some_and(|limit| subject.chars().count() > limit) {
        report.warnings.push(MessageWarning::SubjectTooLong);
    }
    if report.conventional && format.is_none() {
        report.warnings.push(MessageWarning::ExpectedConventional);
    }
    match (report.ticket_position.as_ref(), ticket.map(|(_, position)| position)) {
        (Some(TicketPosition::Prefix), Some(TicketPosition::Prefix))
        | (Some(TicketPosition::Suffix), Some(TicketPosition::Suffix)) => {}
        (Some(TicketPosition::Prefix), _) => {
            report.warnings.push(MessageWarning::ExpectedTicketPrefix)
        }
        (Some(TicketPosition::Suffix), _) => {
            report.warnings.push(MessageWarning::ExpectedTicketSuffix)
        }
        (None, _) => {}
    }
    report
}
