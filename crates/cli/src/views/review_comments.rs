use shared_types::DiffSide;
use shared_types::provider::{
    ProviderAuthorAssociation, ProviderMinimizeClassifier, ProviderMinimizedReason,
    ProviderReaction, ProviderReactionGroup, ProviderReviewComment,
};

use crate::views::sanitize;

const FIELD_SEPARATOR: &str = "\t";
const PATH_LINE_SEPARATOR: &str = ":";
const CONVERSATION_LABEL: &str = "conversation";
const RESOLVED_LABEL: &str = "resolved";
const UNRESOLVED_LABEL: &str = "unresolved";
const OUTDATED_LABEL: &str = "outdated";
const MINIMIZED_LABEL: &str = "minimized";
const SIDE_OLD_LABEL: &str = "old";
const SIDE_NEW_LABEL: &str = "new";
const REACTION_COUNT_SEPARATOR: &str = "x";
const REACTION_LIST_SEPARATOR: &str = ", ";
const BODY_INDENT: &str = "    ";
const COMMENT_INDENT: &str = "  ";
const MINIMIZED_UNSPECIFIED_LABEL: &str = "unspecified";

pub fn render(comments: &[ProviderReviewComment]) -> String {
    let mut out = String::new();
    for thread in group_threads(comments) {
        if let Some(first) = thread.first() {
            out.push_str(&thread_header(first));
            out.push('\n');
        }
        for comment in thread {
            out.push_str(&comment_block(comment));
        }
    }
    out
}

fn group_threads(comments: &[ProviderReviewComment]) -> Vec<Vec<&ProviderReviewComment>> {
    let mut threads: Vec<Vec<&ProviderReviewComment>> = Vec::new();
    for comment in comments {
        let existing = comment.thread_id.as_ref().and_then(|id| {
            threads.iter().position(|thread| {
                thread.first().is_some_and(|first| first.thread_id.as_ref() == Some(id))
            })
        });
        match existing {
            Some(index) => threads[index].push(comment),
            None => threads.push(vec![comment]),
        }
    }
    threads
}

fn thread_header(first: &ProviderReviewComment) -> String {
    let mut fields = vec![location(first)];
    if let Some(side) = first.side {
        fields.push(side_label(side).to_owned());
    }
    if let Some(resolved) = first.resolved {
        let label = if resolved { RESOLVED_LABEL } else { UNRESOLVED_LABEL };
        fields.push(label.to_owned());
    }
    if first.outdated == Some(true) {
        fields.push(OUTDATED_LABEL.to_owned());
    }
    if let Some(reason) = &first.minimized {
        fields.push(format!("{MINIMIZED_LABEL}:{}", minimized_label(reason)));
    }
    fields.join(FIELD_SEPARATOR)
}

fn location(first: &ProviderReviewComment) -> String {
    match (&first.path, first.line) {
        (Some(path), Some(line)) => format!("{}{PATH_LINE_SEPARATOR}{line}", sanitize(path)),
        (Some(path), None) => sanitize(path),
        (None, _) => CONVERSATION_LABEL.to_owned(),
    }
}

fn comment_block(comment: &ProviderReviewComment) -> String {
    let mut fields = vec![sanitize(&comment.author.login)];
    if let Some(association) = comment.author_association {
        fields.push(association_label(association).to_owned());
    }
    fields.push(sanitize(&comment.created_at));
    if !comment.reactions.is_empty() {
        fields.push(reactions_summary(&comment.reactions));
    }
    let mut block = format!("{COMMENT_INDENT}{}\n", fields.join(FIELD_SEPARATOR));
    for line in comment.body.lines() {
        block.push_str(BODY_INDENT);
        block.push_str(&sanitize(line));
        block.push('\n');
    }
    block
}

fn reactions_summary(reactions: &[ProviderReactionGroup]) -> String {
    reactions
        .iter()
        .map(|group| {
            format!("{}{REACTION_COUNT_SEPARATOR}{}", reaction_label(group.content), group.count)
        })
        .collect::<Vec<_>>()
        .join(REACTION_LIST_SEPARATOR)
}

fn side_label(side: DiffSide) -> &'static str {
    match side {
        DiffSide::Old => SIDE_OLD_LABEL,
        DiffSide::New => SIDE_NEW_LABEL,
    }
}

fn association_label(association: ProviderAuthorAssociation) -> &'static str {
    match association {
        ProviderAuthorAssociation::Collaborator => "collaborator",
        ProviderAuthorAssociation::Contributor => "contributor",
        ProviderAuthorAssociation::FirstTimer => "first-timer",
        ProviderAuthorAssociation::FirstTimeContributor => "first-time-contributor",
        ProviderAuthorAssociation::Mannequin => "mannequin",
        ProviderAuthorAssociation::Member => "member",
        ProviderAuthorAssociation::None => "none",
        ProviderAuthorAssociation::Owner => "owner",
    }
}

fn reaction_label(reaction: ProviderReaction) -> &'static str {
    match reaction {
        ProviderReaction::ThumbsUp => "thumbs-up",
        ProviderReaction::ThumbsDown => "thumbs-down",
        ProviderReaction::Laugh => "laugh",
        ProviderReaction::Confused => "confused",
        ProviderReaction::Heart => "heart",
        ProviderReaction::Hooray => "hooray",
        ProviderReaction::Rocket => "rocket",
        ProviderReaction::Eyes => "eyes",
    }
}

fn minimized_label(reason: &ProviderMinimizedReason) -> String {
    match reason {
        ProviderMinimizedReason::Known { classifier } => classifier_label(*classifier).to_owned(),
        ProviderMinimizedReason::Other { reason } => sanitize(reason),
        ProviderMinimizedReason::Unspecified => MINIMIZED_UNSPECIFIED_LABEL.to_owned(),
    }
}

fn classifier_label(classifier: ProviderMinimizeClassifier) -> &'static str {
    match classifier {
        ProviderMinimizeClassifier::Abuse => "abuse",
        ProviderMinimizeClassifier::Duplicate => "duplicate",
        ProviderMinimizeClassifier::LowQuality => "low-quality",
        ProviderMinimizeClassifier::OffTopic => "off-topic",
        ProviderMinimizeClassifier::Outdated => "outdated",
        ProviderMinimizeClassifier::Resolved => "resolved",
        ProviderMinimizeClassifier::Spam => "spam",
    }
}
