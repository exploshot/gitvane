use serde::{Deserialize, Serialize};
use serde_json::Value;
use shared_errors::Result;
use shared_types::provider::{
    ProviderActorKind, ProviderAuthorAssociation, ProviderCommentPermissions,
    ProviderMinimizeClassifier, ProviderMinimizedReason, ProviderReaction, ProviderReactionGroup,
    ProviderReviewState, ProviderThreadSubject,
};

use crate::contract::{
    dto::{CommentAnchor, DiffSide, ReviewComment, ReviewVerdict},
    sync::FullDatabaseId,
    time::Timestamp,
};
use crate::github::GHOST_LOGIN;
use crate::github_mutations::{PullRequestReviewState, ReactionContent};
use crate::wire;

const ACTOR_USER: &str = "User";
const ACTOR_BOT: &str = "Bot";
const ACTOR_MANNEQUIN: &str = "Mannequin";
const REST_SUBJECT_LINE: &str = "line";
const REST_SUBJECT_FILE: &str = "file";
const REST_REACTIONS: &[(&str, ProviderReaction)] = &[
    ("+1", ProviderReaction::ThumbsUp),
    ("-1", ProviderReaction::ThumbsDown),
    ("laugh", ProviderReaction::Laugh),
    ("confused", ProviderReaction::Confused),
    ("heart", ProviderReaction::Heart),
    ("hooray", ProviderReaction::Hooray),
    ("rocket", ProviderReaction::Rocket),
    ("eyes", ProviderReaction::Eyes),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum ThreadDiffSide {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum ThreadSubjectType {
    Line,
    File,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum CommentAuthorAssociation {
    Collaborator,
    Contributor,
    FirstTimer,
    FirstTimeContributor,
    Mannequin,
    Member,
    #[serde(rename = "NONE")]
    Unassociated,
    Owner,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GithubCommentDetail {
    pub node_id: Option<String>,
    pub author_kind: Option<ProviderActorKind>,
    pub author_association: Option<ProviderAuthorAssociation>,
    pub review_id: Option<String>,
    pub review_state: Option<ProviderReviewState>,
    pub last_edited_at: Option<String>,
    pub diff_hunk: Option<String>,
    pub start_line: Option<u64>,
    pub original_line: Option<u64>,
    pub subject: Option<ProviderThreadSubject>,
    pub minimized: Option<ProviderMinimizedReason>,
    pub reactions: Vec<ProviderReactionGroup>,
    pub permissions: Option<ProviderCommentPermissions>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubThreadDetail {
    pub outdated: Option<bool>,
    pub collapsed: Option<bool>,
    pub resolved_by: Option<String>,
    pub viewer_can_resolve: Option<bool>,
    pub viewer_can_reply: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubReviewComment {
    pub comment: ReviewComment,
    pub detail: GithubCommentDetail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubReviewThread {
    pub id: String,
    pub resolved: bool,
    pub detail: GithubThreadDetail,
    pub comments: Vec<GithubReviewComment>,
}

pub(crate) struct RawReaction {
    pub content: ReactionContent,
    pub viewer_reacted: bool,
    pub count: i64,
}

pub(crate) struct RawComment {
    pub full_database_id: Option<String>,
    pub node_id: String,
    pub author: Option<(Option<ProviderActorKind>, String)>,
    pub author_association: CommentAuthorAssociation,
    pub body: String,
    pub created_at: String,
    pub last_edited_at: Option<String>,
    pub diff_hunk: String,
    pub original_commit_oid: Option<String>,
    pub review: Option<(String, PullRequestReviewState)>,
    pub minimized: bool,
    pub minimized_reason: Option<String>,
    pub reactions: Vec<RawReaction>,
    pub can_update: bool,
    pub can_delete: bool,
    pub can_react: bool,
    pub can_minimize: bool,
    pub can_unminimize: bool,
    pub did_author: bool,
}

macro_rules! raw_comment {
    ($node:expr, $module:ident, $actor:ident) => {{
        let node = $node;
        $crate::github_review_comment::RawComment {
            full_database_id: node.full_database_id,
            node_id: node.id,
            author: node.author.map(|author| {
                let kind = match author.on {
                    $module::$actor::User => Some(shared_types::provider::ProviderActorKind::User),
                    $module::$actor::Bot => Some(shared_types::provider::ProviderActorKind::Bot),
                    $module::$actor::Mannequin => {
                        Some(shared_types::provider::ProviderActorKind::Mannequin)
                    }
                    $module::$actor::Organization | $module::$actor::EnterpriseUserAccount => None,
                };
                (kind, author.login)
            }),
            author_association: node.author_association,
            body: node.body,
            created_at: node.created_at,
            last_edited_at: node.last_edited_at,
            diff_hunk: node.diff_hunk,
            original_commit_oid: node.original_commit.map(|commit| commit.oid),
            review: node.pull_request_review.map(|review| (review.id, review.state)),
            minimized: node.is_minimized,
            minimized_reason: node.minimized_reason,
            reactions: node
                .reaction_groups
                .into_iter()
                .flatten()
                .map(|group| $crate::github_review_comment::RawReaction {
                    content: group.content,
                    viewer_reacted: group.viewer_has_reacted,
                    count: group.reactors.total_count,
                })
                .collect(),
            can_update: node.viewer_can_update,
            can_delete: node.viewer_can_delete,
            can_react: node.viewer_can_react,
            can_minimize: node.viewer_can_minimize,
            can_unminimize: node.viewer_can_unminimize,
            did_author: node.viewer_did_author,
        }
    }};
}

pub(crate) use raw_comment;

pub(crate) struct RawThread {
    pub id: String,
    pub resolved: bool,
    pub outdated: bool,
    pub collapsed: bool,
    pub subject: ThreadSubjectType,
    pub path: String,
    pub line: Option<i64>,
    pub start_line: Option<i64>,
    pub original_line: Option<i64>,
    pub side: ThreadDiffSide,
    pub resolved_by: Option<String>,
    pub can_reply: bool,
    pub can_resolve: bool,
    pub can_unresolve: bool,
    pub comments_cursor: Option<String>,
    pub comments: Vec<RawComment>,
}

impl RawThread {
    pub(crate) fn into_thread(self) -> Result<GithubReviewThread> {
        let side = match self.side {
            ThreadDiffSide::Left => DiffSide::Original,
            ThreadDiffSide::Right => DiffSide::Modified,
        };
        let line = match self.line {
            Some(line) => Some(line),
            None => self.original_line,
        };
        let commit_oid = if self.outdated { outdated_commit_oid(&self.comments)? } else { None };
        let anchor = CommentAnchor {
            path: wire::repository_relative_path(&self.path, "path")?,
            side,
            line: optional_line(line, "line")?,
            commit_oid,
        };
        let start_line = optional_line(self.start_line, "startLine")?;
        let original_line = optional_line(self.original_line, "originalLine")?;
        let subject = match self.subject {
            ThreadSubjectType::Line => ProviderThreadSubject::Line,
            ThreadSubjectType::File => ProviderThreadSubject::File,
        };
        let viewer_can_resolve = if self.resolved { self.can_unresolve } else { self.can_resolve };
        let mut comments = Vec::with_capacity(self.comments.len());
        for raw in self.comments {
            let mut comment = raw.into_comment(Some(anchor.clone()))?;
            comment.detail.start_line = start_line;
            comment.detail.original_line = original_line;
            comment.detail.subject = Some(subject);
            comments.push(comment);
        }
        Ok(GithubReviewThread {
            id: wire::bounded_text(&self.id, "id")?,
            resolved: self.resolved,
            detail: GithubThreadDetail {
                outdated: Some(self.outdated),
                collapsed: Some(self.collapsed),
                resolved_by: self
                    .resolved_by
                    .map(|login| wire::bounded_text(&login, "resolvedBy.login"))
                    .transpose()?,
                viewer_can_resolve: Some(viewer_can_resolve),
                viewer_can_reply: Some(self.can_reply),
            },
            comments,
        })
    }
}

fn outdated_commit_oid(comments: &[RawComment]) -> Result<Option<String>> {
    for comment in comments {
        if let Some(oid) = &comment.original_commit_oid {
            return wire::commit_oid(oid, "originalCommit.oid").map(Some);
        }
    }
    Err(wire::rejected("originalCommit"))
}

fn optional_line(raw: Option<i64>, field: &str) -> Result<Option<u64>> {
    raw.map(|line| u64::try_from(line).map_err(|_| wire::rejected(field))).transpose()
}

impl RawComment {
    pub(crate) fn into_comment(self, anchor: Option<CommentAnchor>) -> Result<GithubReviewComment> {
        let database_id = self.full_database_id.ok_or_else(|| wire::rejected("fullDatabaseId"))?;
        let id = FullDatabaseId::parse_decimal(&database_id)?.as_i64().to_string();
        let (author, author_kind) = match &self.author {
            Some((kind, login)) => (wire::bounded_text(login, "author.login")?, *kind),
            None => (GHOST_LOGIN.to_owned(), Some(ProviderActorKind::Deleted)),
        };
        let review = match self.review {
            Some((review_id, state)) => {
                Some((wire::bounded_text(&review_id, "pullRequestReview.id")?, review_state(state)))
            }
            None => None,
        };
        let diff_hunk = if self.diff_hunk.is_empty() {
            None
        } else {
            Some(wire::patch_text(&self.diff_hunk, "diffHunk")?)
        };
        Ok(GithubReviewComment {
            comment: ReviewComment {
                id,
                author,
                body: wire::prose_str(&self.body, "body")?,
                created_at: Timestamp::parse(&self.created_at, "createdAt")?,
                anchor,
                issue_note: false,
            },
            detail: GithubCommentDetail {
                node_id: Some(wire::bounded_text(&self.node_id, "id")?),
                author_kind,
                author_association: Some(association(self.author_association)),
                review_id: review.as_ref().map(|(review_id, _)| review_id.clone()),
                review_state: review.map(|(_, state)| state),
                last_edited_at: self
                    .last_edited_at
                    .map(|raw| Timestamp::parse(&raw, "lastEditedAt").map(|at| at.as_str().into()))
                    .transpose()?,
                diff_hunk,
                start_line: None,
                original_line: None,
                subject: None,
                minimized: minimized_reason(self.minimized, self.minimized_reason)?,
                reactions: reaction_groups(self.reactions)?,
                permissions: Some(ProviderCommentPermissions {
                    update: self.can_update,
                    delete: self.can_delete,
                    react: self.can_react,
                    minimize: self.can_minimize,
                    unminimize: self.can_unminimize,
                    did_author: self.did_author,
                }),
            },
        })
    }
}

fn rest_last_edited_at(value: &Value) -> Result<Option<String>> {
    let created_at = Timestamp::from_field(value, "created_at")?;
    let updated_at = Timestamp::optional_from_field(value, "updated_at")?;
    Ok(updated_at.filter(|updated| *updated != created_at).map(|updated| updated.as_str().into()))
}

impl GithubCommentDetail {
    pub(crate) fn from_rest(value: &Value) -> Result<Self> {
        let author_kind = match wire::optional_object(value, "user")? {
            Some(user) => wire::optional_text(user, "type")?.as_deref().and_then(actor_kind),
            None => Some(ProviderActorKind::Deleted),
        };
        let author_association = wire::optional_text(value, "author_association")?
            .map(|raw| rest_association(&raw))
            .transpose()?;
        let subject = wire::optional_text(value, "subject_type")?
            .map(|raw| match raw.as_str() {
                REST_SUBJECT_LINE => Ok(ProviderThreadSubject::Line),
                REST_SUBJECT_FILE => Ok(ProviderThreadSubject::File),
                _ => Err(wire::rejected("subject_type")),
            })
            .transpose()?;
        Ok(Self {
            node_id: wire::optional_text(value, "node_id")?
                .map(|raw| wire::bounded_text(&raw, "node_id"))
                .transpose()?,
            author_kind,
            author_association,
            review_id: wire::optional_count(value, "pull_request_review_id")?
                .map(|id| id.to_string()),
            review_state: None,
            last_edited_at: rest_last_edited_at(value)?,
            diff_hunk: wire::optional_patch(value, "diff_hunk")?.filter(|hunk| !hunk.is_empty()),
            start_line: wire::optional_count(value, "start_line")?,
            original_line: wire::optional_count(value, "original_line")?,
            subject,
            minimized: None,
            reactions: rest_reactions(value)?,
            permissions: None,
        })
    }
}

fn rest_reactions(value: &Value) -> Result<Vec<ProviderReactionGroup>> {
    let Some(rollup) = wire::optional_object(value, "reactions")? else {
        return Ok(Vec::new());
    };
    let mut groups = Vec::new();
    for (key, content) in REST_REACTIONS {
        let Some(count) = wire::optional_count(rollup, key)? else {
            continue;
        };
        if count > 0 {
            groups.push(ProviderReactionGroup {
                content: *content,
                count: u32::try_from(count).map_err(|_| wire::rejected("reactions"))?,
                viewer_reacted: false,
            });
        }
    }
    Ok(groups)
}

fn actor_kind(typename: &str) -> Option<ProviderActorKind> {
    match typename {
        ACTOR_USER => Some(ProviderActorKind::User),
        ACTOR_BOT => Some(ProviderActorKind::Bot),
        ACTOR_MANNEQUIN => Some(ProviderActorKind::Mannequin),
        _ => None,
    }
}

fn association(raw: CommentAuthorAssociation) -> ProviderAuthorAssociation {
    match raw {
        CommentAuthorAssociation::Collaborator => ProviderAuthorAssociation::Collaborator,
        CommentAuthorAssociation::Contributor => ProviderAuthorAssociation::Contributor,
        CommentAuthorAssociation::FirstTimer => ProviderAuthorAssociation::FirstTimer,
        CommentAuthorAssociation::FirstTimeContributor => {
            ProviderAuthorAssociation::FirstTimeContributor
        }
        CommentAuthorAssociation::Mannequin => ProviderAuthorAssociation::Mannequin,
        CommentAuthorAssociation::Member => ProviderAuthorAssociation::Member,
        CommentAuthorAssociation::Unassociated => ProviderAuthorAssociation::None,
        CommentAuthorAssociation::Owner => ProviderAuthorAssociation::Owner,
    }
}

fn rest_association(raw: &str) -> Result<ProviderAuthorAssociation> {
    serde_json::from_value::<CommentAuthorAssociation>(Value::String(raw.to_owned()))
        .map(association)
        .map_err(|_| wire::rejected("author_association"))
}

fn review_state(state: PullRequestReviewState) -> ProviderReviewState {
    match state {
        PullRequestReviewState::Pending => ReviewVerdict::Pending,
        PullRequestReviewState::Commented => ReviewVerdict::Commented,
        PullRequestReviewState::Approved => ReviewVerdict::Approved,
        PullRequestReviewState::ChangesRequested => ReviewVerdict::ChangesRequested,
        PullRequestReviewState::Dismissed => ReviewVerdict::Dismissed,
    }
    .into()
}

fn reaction(content: ReactionContent) -> ProviderReaction {
    match content {
        ReactionContent::ThumbsUp => ProviderReaction::ThumbsUp,
        ReactionContent::ThumbsDown => ProviderReaction::ThumbsDown,
        ReactionContent::Laugh => ProviderReaction::Laugh,
        ReactionContent::Hooray => ProviderReaction::Hooray,
        ReactionContent::Confused => ProviderReaction::Confused,
        ReactionContent::Heart => ProviderReaction::Heart,
        ReactionContent::Rocket => ProviderReaction::Rocket,
        ReactionContent::Eyes => ProviderReaction::Eyes,
    }
}

fn reaction_groups(raw: Vec<RawReaction>) -> Result<Vec<ProviderReactionGroup>> {
    let mut groups = Vec::new();
    for group in raw {
        let count = u32::try_from(group.count).map_err(|_| wire::rejected("reactionGroups"))?;
        if count > 0 {
            groups.push(ProviderReactionGroup {
                content: reaction(group.content),
                count,
                viewer_reacted: group.viewer_reacted,
            });
        }
    }
    Ok(groups)
}

fn minimized_reason(
    minimized: bool,
    reason: Option<String>,
) -> Result<Option<ProviderMinimizedReason>> {
    if !minimized {
        return Ok(None);
    }
    let Some(raw) = reason else {
        return Ok(Some(ProviderMinimizedReason::Unspecified));
    };
    let classifier = match raw.to_ascii_uppercase().replace('-', "_").as_str() {
        "ABUSE" => Some(ProviderMinimizeClassifier::Abuse),
        "DUPLICATE" => Some(ProviderMinimizeClassifier::Duplicate),
        "LOW_QUALITY" => Some(ProviderMinimizeClassifier::LowQuality),
        "OFF_TOPIC" => Some(ProviderMinimizeClassifier::OffTopic),
        "OUTDATED" => Some(ProviderMinimizeClassifier::Outdated),
        "RESOLVED" => Some(ProviderMinimizeClassifier::Resolved),
        "SPAM" => Some(ProviderMinimizeClassifier::Spam),
        _ => None,
    };
    Ok(Some(match classifier {
        Some(classifier) => ProviderMinimizedReason::Known { classifier },
        None => {
            ProviderMinimizedReason::Other { reason: wire::bounded_text(&raw, "minimizedReason")? }
        }
    }))
}
