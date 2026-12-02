use shared_types::DiffSide;
use shared_types::provider::{
    ProviderAuthorAssociation, ProviderMinimizedReason, ProviderReviewComment,
};

use crate::views::sanitize;

const FIELD_SEPARATOR: &str = "\t";
const PATH_LINE_SEPARATOR: &str = ":";
const CONVERSATION_LABEL: &str = "conversation";
const RESOLVED_LABEL: &str = "resolved";
const UNRESOLVED_LABEL: &str = "unresolved";
const OUTDATED_LABEL: &str = "outdated";
const MINIMIZED_PREFIX: &str = "minimized:";
const MINIMIZED_UNSPECIFIED_LABEL: &str = "unspecified";
const REACTION_COUNT_SEPARATOR: &str = "x";
const REACTION_LIST_SEPARATOR: &str = ", ";
const SIDE_OLD_LABEL: &str = "old";
const SIDE_NEW_LABEL: &str = "new";
const ASSOCIATION_COLLABORATOR: &str = "collaborator";
const ASSOCIATION_CONTRIBUTOR: &str = "contributor";
const ASSOCIATION_FIRST_TIMER: &str = "first-timer";
const ASSOCIATION_FIRST_TIME_CONTRIBUTOR: &str = "first-time-contributor";
const ASSOCIATION_MANNEQUIN: &str = "mannequin";
const ASSOCIATION_MEMBER: &str = "member";
const ASSOCIATION_NONE: &str = "none";
const ASSOCIATION_OWNER: &str = "owner";
const KEBAB_SEPARATOR: char = '-';
const BODY_INDENT: &str = "    ";
const COMMENT_INDENT: &str = "  ";

pub fn lines(comments: &[ProviderReviewComment]) -> Vec<String> {
    let mut out = Vec::new();
    for thread in comments.chunk_by(|a, b| a.thread_id.is_some() && a.thread_id == b.thread_id) {
        out.push(thread_header(&thread[0]));
        for comment in thread {
            comment_lines(comment, &mut out);
        }
    }
    out
}

fn thread_header(first: &ProviderReviewComment) -> String {
    let mut fields = vec![match (&first.path, first.line) {
        (Some(path), Some(line)) => format!("{}{PATH_LINE_SEPARATOR}{line}", sanitize(path)),
        (Some(path), None) => sanitize(path),
        (None, _) => CONVERSATION_LABEL.to_owned(),
    }];
    if let Some(side) = first.side {
        fields.push(
            match side {
                DiffSide::Old => SIDE_OLD_LABEL,
                DiffSide::New => SIDE_NEW_LABEL,
            }
            .to_owned(),
        );
    }
    if let Some(resolved) = first.resolved {
        fields.push((if resolved { RESOLVED_LABEL } else { UNRESOLVED_LABEL }).to_owned());
    }
    if first.outdated == Some(true) {
        fields.push(OUTDATED_LABEL.to_owned());
    }
    fields.join(FIELD_SEPARATOR)
}

fn comment_lines(comment: &ProviderReviewComment, out: &mut Vec<String>) {
    let mut fields = vec![sanitize(&comment.author.login)];
    if let Some(association) = comment.author_association {
        fields.push(association_label(association).to_owned());
    }
    fields.push(sanitize(&comment.created_at));
    if !comment.reactions.is_empty() {
        let reactions: Vec<String> = comment
            .reactions
            .iter()
            .map(|group| {
                format!("{}{REACTION_COUNT_SEPARATOR}{}", kebab_case(group.content), group.count)
            })
            .collect();
        fields.push(reactions.join(REACTION_LIST_SEPARATOR));
    }
    if let Some(reason) = &comment.minimized {
        let reason = match reason {
            ProviderMinimizedReason::Known { classifier } => kebab_case(*classifier),
            ProviderMinimizedReason::Other { reason } => sanitize(reason),
            ProviderMinimizedReason::Unspecified => MINIMIZED_UNSPECIFIED_LABEL.to_owned(),
        };
        fields.push(format!("{MINIMIZED_PREFIX}{reason}"));
    }
    out.push(format!("{COMMENT_INDENT}{}", fields.join(FIELD_SEPARATOR)));
    for line in comment.body.lines() {
        let safe: Vec<String> = line.split('\t').map(sanitize).collect();
        out.push(format!("{BODY_INDENT}{}", safe.join(FIELD_SEPARATOR)));
    }
}

fn association_label(association: ProviderAuthorAssociation) -> &'static str {
    match association {
        ProviderAuthorAssociation::Collaborator => ASSOCIATION_COLLABORATOR,
        ProviderAuthorAssociation::Contributor => ASSOCIATION_CONTRIBUTOR,
        ProviderAuthorAssociation::FirstTimer => ASSOCIATION_FIRST_TIMER,
        ProviderAuthorAssociation::FirstTimeContributor => ASSOCIATION_FIRST_TIME_CONTRIBUTOR,
        ProviderAuthorAssociation::Mannequin => ASSOCIATION_MANNEQUIN,
        ProviderAuthorAssociation::Member => ASSOCIATION_MEMBER,
        ProviderAuthorAssociation::None => ASSOCIATION_NONE,
        ProviderAuthorAssociation::Owner => ASSOCIATION_OWNER,
    }
}

fn kebab_case(variant: impl std::fmt::Debug) -> String {
    let mut out = String::new();
    for (index, character) in format!("{variant:?}").chars().enumerate() {
        if character.is_ascii_uppercase() && index > 0 {
            out.push(KEBAB_SEPARATOR);
        }
        out.push(character.to_ascii_lowercase());
    }
    out
}
