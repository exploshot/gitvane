use super::{
    REVIEW_THREADS_CONVERSATION, REVIEW_THREADS_OUTDATED, REVIEW_THREADS_RESOLVED,
    REVIEW_THREADS_UNRESOLVED, THREAD_MINIMIZED_PREFIX,
};

use crate::symbols::REVIEW_FACT_SEPARATOR;
use shared_types::provider::{
    ProviderAuthorAssociation, ProviderMinimizeClassifier, ProviderMinimizedReason,
    ProviderReaction,
};

use gpui::SharedString;

use crate::model::{ReviewThreadState, ThreadFilter};

pub fn thread_filter_title(filter: ThreadFilter) -> &'static str {
    match filter {
        ThreadFilter::Open => super::THREAD_FILTER_OPEN.as_str(),
        ThreadFilter::Outdated => super::THREAD_FILTER_OUTDATED.as_str(),
        ThreadFilter::Resolved => super::THREAD_FILTER_RESOLVED.as_str(),
        ThreadFilter::Mine => super::THREAD_FILTER_MINE.as_str(),
        ThreadFilter::Bots => "Bots",
    }
}
pub fn review_count_loading_more(count: usize) -> String {
    format!("{count}+")
}

pub fn review_tab_hint(label: &str, count: &str) -> String {
    format!("{label} ({count})")
}

pub fn review_threads_step_hint(next: &[SharedString], previous: &[SharedString]) -> String {
    let join = |tokens: &[SharedString]| {
        tokens.iter().map(SharedString::as_str).collect::<Vec<_>>().join(" ")
    };
    super::review_threads_step_keys(join(next), join(previous))
}
pub fn thread_state_title(state: ReviewThreadState) -> ::texts::Text {
    match state {
        ReviewThreadState::Unresolved => REVIEW_THREADS_UNRESOLVED,
        ReviewThreadState::Resolved => REVIEW_THREADS_RESOLVED,
        ReviewThreadState::Outdated => REVIEW_THREADS_OUTDATED,
        ReviewThreadState::Conversation => REVIEW_THREADS_CONVERSATION,
    }
}
pub fn diff_thread_replies(count: usize) -> String {
    super::diff_thread_reply_count(count)
}
pub fn attempt_label(attempt: u32) -> String {
    super::review_attempt(attempt)
}

pub fn review_check_run_header(
    number: &str,
    ago: Option<&str>,
    attempt: Option<u32>,
    total: Option<&str>,
) -> String {
    [
        Some(format!("Run #{number}")),
        ago.map(str::to_owned),
        attempt.map(attempt_label),
        total.map(str::to_owned),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(REVIEW_FACT_SEPARATOR)
}

pub fn review_section_title(title: &str, line: Option<u32>) -> String {
    match line {
        Some(line) => format!("L{line} \u{b7} {title}"),
        None => title.to_owned(),
    }
}

pub fn review_run_label(title: &str, state: &str) -> String {
    format!("{title} \u{b7} {state}")
}

pub fn review_thread_location(path: &str, line: Option<u64>) -> String {
    match line {
        Some(line) => format!("{path}:{line}"),
        None => path.to_owned(),
    }
}

pub fn review_check_log_errors(rank: Option<usize>, total: usize) -> String {
    match (rank, total) {
        (_, 0) => super::review_check_errors(total),
        (Some(at), _) => super::review_check_error_at(at + 1, total),
        (None, _) => super::review_check_error_unplaced(total),
    }
}
pub fn review_check_log_lines(count: usize, shown: &str) -> String {
    super::review_check_line_count(shown, count)
}
pub fn review_check_log_lines_shown_all(count: usize, shown: &str) -> String {
    super::review_check_lines_all(review_check_log_lines(count, shown))
}
pub fn review_check_log_fetched(label: &str) -> String {
    super::review_log_fetched(label)
}
pub fn review_check_log_facts(
    attempt: Option<u32>,
    duration: Option<&str>,
    runner: Option<&str>,
) -> String {
    [duration.map(str::to_owned), attempt.map(attempt_label), runner.map(str::to_owned)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(REVIEW_FACT_SEPARATOR)
}
pub fn diagram_frame_label(keyword: &str, label: &str) -> String {
    match label.is_empty() {
        true => keyword.to_owned(),
        false => format!("{keyword} [{label}]"),
    }
}
pub fn diagram_pie_slice(label: &str, value: f32, percent: f32, show_data: bool) -> String {
    match show_data {
        true => format!("{label}: {value} ({}%)", super::decimal(percent, 1)),
        false => format!("{label}: {}%", super::decimal(percent, 1)),
    }
}
pub fn diagram_annotation(name: &str) -> String {
    format!("\u{ab}{name}\u{bb}")
}
pub fn diagram_branch_label(label: &str) -> String {
    format!("[{label}]")
}
pub fn diagram_numbered_label(number: usize, label: &str) -> String {
    match label.is_empty() {
        true => format!("{number}."),
        false => format!("{number}. {label}"),
    }
}

pub fn reaction_emoji(reaction: ProviderReaction) -> &'static str {
    match reaction {
        ProviderReaction::ThumbsUp => "\u{1F44D}",
        ProviderReaction::ThumbsDown => "\u{1F44E}",
        ProviderReaction::Laugh => "\u{1F604}",
        ProviderReaction::Confused => "\u{1F615}",
        ProviderReaction::Heart => "\u{2764}\u{FE0F}",
        ProviderReaction::Hooray => "\u{1F389}",
        ProviderReaction::Rocket => "\u{1F680}",
        ProviderReaction::Eyes => "\u{1F440}",
    }
}

pub fn reaction_chip(reaction: ProviderReaction, count: u32) -> String {
    match count {
        0 => reaction_emoji(reaction).to_owned(),
        count => format!("{} {count}", reaction_emoji(reaction)),
    }
}

pub fn minimize_classifier_title(classifier: ProviderMinimizeClassifier) -> &'static str {
    match classifier {
        ProviderMinimizeClassifier::Abuse => super::MINIMIZE_ABUSE.as_str(),
        ProviderMinimizeClassifier::Duplicate => super::MINIMIZE_DUPLICATE.as_str(),
        ProviderMinimizeClassifier::LowQuality => super::MINIMIZE_LOW_QUALITY.as_str(),
        ProviderMinimizeClassifier::OffTopic => super::MINIMIZE_OFF_TOPIC.as_str(),
        ProviderMinimizeClassifier::Outdated => super::MINIMIZE_OUTDATED.as_str(),
        ProviderMinimizeClassifier::Resolved => super::MINIMIZE_RESOLVED.as_str(),
        ProviderMinimizeClassifier::Spam => "Spam",
    }
}

pub fn minimized_reason_label(reason: &ProviderMinimizedReason) -> String {
    match reason {
        ProviderMinimizedReason::Known { classifier } => {
            format!("{THREAD_MINIMIZED_PREFIX}: {}", minimize_classifier_title(*classifier))
        }
        ProviderMinimizedReason::Other { .. } | ProviderMinimizedReason::Unspecified => {
            THREAD_MINIMIZED_PREFIX.to_owned()
        }
    }
}

pub fn author_association_label(association: ProviderAuthorAssociation) -> Option<&'static str> {
    match association {
        ProviderAuthorAssociation::Owner => Some(super::AUTHOR_OWNER.as_str()),
        ProviderAuthorAssociation::Member => Some(super::AUTHOR_MEMBER.as_str()),
        ProviderAuthorAssociation::Collaborator => Some(super::AUTHOR_COLLABORATOR.as_str()),
        ProviderAuthorAssociation::Contributor => Some(super::AUTHOR_CONTRIBUTOR.as_str()),
        ProviderAuthorAssociation::FirstTimer => Some(super::AUTHOR_FIRST_TIMER.as_str()),
        ProviderAuthorAssociation::FirstTimeContributor => {
            Some(super::AUTHOR_FIRST_CONTRIBUTION.as_str())
        }
        ProviderAuthorAssociation::Mannequin => Some(super::AUTHOR_MANNEQUIN.as_str()),
        ProviderAuthorAssociation::None => None,
    }
}

pub fn truncated_preview(head: &str) -> String {
    format!("{head}\u{2026}")
}

pub fn review_check_log_find_counter(
    position: Option<usize>,
    total: usize,
    truncated: bool,
) -> String {
    if !truncated {
        return super::find_counter(position, total);
    }
    match position {
        Some(at) => super::review_find_of_more(at + 1, total),
        None => super::review_find_results_more(total),
    }
}

pub fn full_size_zoom(percent: f32) -> String {
    format!("{percent:.0} %")
}

pub fn review_agent_bridge_lookup_failed(error: &shared_errors::Error) -> String {
    super::review_agent_lookup_failed(error)
}
