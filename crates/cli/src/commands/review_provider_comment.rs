use std::path::PathBuf;
use std::sync::Arc;

use clap::{Args, Subcommand};
use gitvane_core::provider_adapter::ProviderCommentWrite;
use gitvane_core::provider_commands::write_provider_review_comment_impl;
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::provider::{
    ProviderCommentKind, ProviderDeleteCommentRequest, ProviderEditCommentRequest,
    ProviderMinimizeChange, ProviderMinimizeClassifier, ProviderMinimizeRequest,
    ProviderReactRequest, ProviderReaction, ProviderReplyRequest, ProviderRepository,
    ProviderResolveThreadRequest,
};

use super::git::read_bounded;
use super::review::parse_payload;
use super::review_provider::{
    ProviderWritePreview, confirmation_token, confirmed_provider_write, linked_write_link,
    require_confirmation, submission_output,
};
use crate::reply::{Failure, Output};
use crate::target::Local;
use crate::views;

const INVALID_REPOSITORY: &str = "provider review repository is invalid";
const COMMENT_BODY_UNREADABLE: &str = "the review comment body file could not be read";
const COMMENT_BODY_EMPTY: &str = "the review comment body is empty";
const COMMENT_BODY_MAX_BYTES: usize = 262_144;
const PREVIEW_COMMAND: &str = "review.provider.comment-preview";
const WRITE_COMMAND: &str = "review.provider.comment";
const VERB_REPLY: &str = "reply";
const VERB_RESOLVE: &str = "resolve";
const VERB_UNRESOLVE: &str = "unresolve";
const VERB_EDIT: &str = "edit";
const VERB_DELETE: &str = "delete";
const VERB_REACT: &str = "react";
const VERB_UNREACT: &str = "unreact";
const VERB_MINIMIZE: &str = "minimize";

#[derive(Debug, Args, PartialEq, Eq)]
pub struct ReviewTargetArgs {
    #[arg(long, value_parser = crate::parse_text, help = "Provider repository JSON")]
    repository: String,
    #[arg(long, help = "Pull request number")]
    number: u64,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct CommentIdArgs {
    #[arg(long, value_enum, help = "Kind of comment to act on")]
    kind: CommentKindArg,
    #[arg(long, value_parser = crate::parse_text, help = "Provider comment node id")]
    comment_id: String,
}

#[derive(Debug, Args, PartialEq, Eq)]
#[group(required = true, multiple = false)]
pub struct CommentBodyArgs {
    #[arg(long, value_parser = crate::parse_text, help = "Comment text")]
    body: Option<String>,
    #[arg(long, value_parser = crate::parse_path, help = "Read the comment text from this file")]
    body_file: Option<PathBuf>,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct ConfirmArgs {
    #[arg(long, value_parser = crate::parse_text, help = "Confirmation token from the preview")]
    confirm: Option<String>,
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum CommentWriteCommand {
    #[command(about = "Reply to a review thread")]
    Reply {
        #[command(flatten)]
        target: ReviewTargetArgs,
        #[arg(long, value_parser = crate::parse_text, help = "Provider thread node id")]
        thread_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Provider root comment node id")]
        root_comment_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Commit expected at the review head")]
        expected_head: String,
        #[command(flatten)]
        body: CommentBodyArgs,
        #[command(flatten)]
        confirm: ConfirmArgs,
    },
    #[command(about = "Resolve a review thread")]
    Resolve {
        #[command(flatten)]
        target: ReviewTargetArgs,
        #[arg(long, value_parser = crate::parse_text, help = "Provider thread node id")]
        thread_id: String,
        #[command(flatten)]
        confirm: ConfirmArgs,
    },
    #[command(about = "Reopen a resolved review thread")]
    Unresolve {
        #[command(flatten)]
        target: ReviewTargetArgs,
        #[arg(long, value_parser = crate::parse_text, help = "Provider thread node id")]
        thread_id: String,
        #[command(flatten)]
        confirm: ConfirmArgs,
    },
    #[command(about = "Edit a review comment")]
    Edit {
        #[command(flatten)]
        target: ReviewTargetArgs,
        #[command(flatten)]
        comment: CommentIdArgs,
        #[command(flatten)]
        body: CommentBodyArgs,
        #[command(flatten)]
        confirm: ConfirmArgs,
    },
    #[command(about = "Delete a review comment")]
    Delete {
        #[command(flatten)]
        target: ReviewTargetArgs,
        #[command(flatten)]
        comment: CommentIdArgs,
        #[command(flatten)]
        confirm: ConfirmArgs,
    },
    #[command(about = "Add or remove a reaction on a review comment")]
    React {
        #[command(flatten)]
        target: ReviewTargetArgs,
        #[command(flatten)]
        comment: CommentIdArgs,
        #[arg(long, value_enum, help = "Reaction to change")]
        content: ReactionArg,
        #[arg(long, help = "Remove the reaction instead of adding it")]
        remove: bool,
        #[command(flatten)]
        confirm: ConfirmArgs,
    },
    #[command(about = "Minimize a review comment")]
    Minimize {
        #[command(flatten)]
        target: ReviewTargetArgs,
        #[command(flatten)]
        comment: CommentIdArgs,
        #[arg(long, value_enum, help = "Reason for minimizing")]
        classifier: ClassifierArg,
        #[command(flatten)]
        confirm: ConfirmArgs,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum CommentKindArg {
    ReviewThreadComment,
    ReviewSummary,
    IssueComment,
}

impl From<CommentKindArg> for ProviderCommentKind {
    fn from(value: CommentKindArg) -> Self {
        match value {
            CommentKindArg::ReviewThreadComment => Self::ReviewThreadComment,
            CommentKindArg::ReviewSummary => Self::ReviewSummary,
            CommentKindArg::IssueComment => Self::IssueComment,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum ReactionArg {
    ThumbsUp,
    ThumbsDown,
    Laugh,
    Confused,
    Heart,
    Hooray,
    Rocket,
    Eyes,
}

impl From<ReactionArg> for ProviderReaction {
    fn from(value: ReactionArg) -> Self {
        match value {
            ReactionArg::ThumbsUp => Self::ThumbsUp,
            ReactionArg::ThumbsDown => Self::ThumbsDown,
            ReactionArg::Laugh => Self::Laugh,
            ReactionArg::Confused => Self::Confused,
            ReactionArg::Heart => Self::Heart,
            ReactionArg::Hooray => Self::Hooray,
            ReactionArg::Rocket => Self::Rocket,
            ReactionArg::Eyes => Self::Eyes,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum ClassifierArg {
    Abuse,
    Duplicate,
    LowQuality,
    OffTopic,
    Outdated,
    Resolved,
    Spam,
}

impl From<ClassifierArg> for ProviderMinimizeClassifier {
    fn from(value: ClassifierArg) -> Self {
        match value {
            ClassifierArg::Abuse => Self::Abuse,
            ClassifierArg::Duplicate => Self::Duplicate,
            ClassifierArg::LowQuality => Self::LowQuality,
            ClassifierArg::OffTopic => Self::OffTopic,
            ClassifierArg::Outdated => Self::Outdated,
            ClassifierArg::Resolved => Self::Resolved,
            ClassifierArg::Spam => Self::Spam,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "verb", content = "request")]
enum CommentWriteRequest {
    Reply(ProviderReplyRequest),
    Resolve(ProviderResolveThreadRequest),
    Edit(ProviderEditCommentRequest),
    Delete(ProviderDeleteCommentRequest),
    React(ProviderReactRequest),
    Minimize(ProviderMinimizeRequest),
}

impl CommentWriteRequest {
    fn repository(&self) -> &ProviderRepository {
        match self {
            Self::Reply(request) => &request.repository,
            Self::Resolve(request) => &request.repository,
            Self::Edit(request) => &request.repository,
            Self::Delete(request) => &request.repository,
            Self::React(request) => &request.repository,
            Self::Minimize(request) => &request.repository,
        }
    }

    fn number(&self) -> u64 {
        match self {
            Self::Reply(request) => request.number,
            Self::Resolve(request) => request.number,
            Self::Edit(request) => request.number,
            Self::Delete(request) => request.number,
            Self::React(request) => request.number,
            Self::Minimize(request) => request.number,
        }
    }

    fn verb(&self) -> &'static str {
        match self {
            Self::Reply(_) => VERB_REPLY,
            Self::Resolve(request) if request.resolved => VERB_RESOLVE,
            Self::Resolve(_) => VERB_UNRESOLVE,
            Self::Edit(_) => VERB_EDIT,
            Self::Delete(_) => VERB_DELETE,
            Self::React(request) if request.add => VERB_REACT,
            Self::React(_) => VERB_UNREACT,
            Self::Minimize(_) => VERB_MINIMIZE,
        }
    }

    fn target(&self) -> &str {
        match self {
            Self::Reply(request) => &request.thread_id,
            Self::Resolve(request) => &request.thread_id,
            Self::Edit(request) => &request.comment_id,
            Self::Delete(request) => &request.comment_id,
            Self::React(request) => &request.comment_id,
            Self::Minimize(request) => &request.comment_id,
        }
    }

    fn body(&self) -> Option<&str> {
        match self {
            Self::Reply(request) => Some(&request.body),
            Self::Edit(request) => Some(&request.body),
            Self::Resolve(_) | Self::Delete(_) | Self::React(_) | Self::Minimize(_) => None,
        }
    }

    fn into_write(self) -> ProviderCommentWrite {
        match self {
            Self::Reply(request) => ProviderCommentWrite::Reply(request),
            Self::Resolve(request) => ProviderCommentWrite::Resolve(request),
            Self::Edit(request) => ProviderCommentWrite::Edit(request),
            Self::Delete(request) => ProviderCommentWrite::Delete(request),
            Self::React(request) => ProviderCommentWrite::React(request),
            Self::Minimize(request) => ProviderCommentWrite::Minimize(request),
        }
    }

    fn preview_text(&self, token: &str) -> String {
        let mut text =
            format!("{}\t#{}\t{}\n", self.verb(), self.number(), views::sanitize(self.target()));
        if let Some(body) = self.body() {
            text.push_str(&views::sanitize(body));
            text.push('\n');
        }
        text.push_str(&format!("confirm\t{token}\n"));
        text
    }
}

fn comment_body(args: CommentBodyArgs) -> Result<String, Failure> {
    let body = match (args.body, args.body_file) {
        (Some(body), _) => body,
        (None, Some(path)) => {
            let file = std::fs::File::open(path)
                .map_err(|_| Error::Validation { reason: COMMENT_BODY_UNREADABLE.to_owned() })?;
            read_bounded(file, COMMENT_BODY_MAX_BYTES)?
        }
        (None, None) => {
            return Err(Error::Validation { reason: COMMENT_BODY_EMPTY.to_owned() }.into());
        }
    };
    if body.trim().is_empty() {
        return Err(Error::Validation { reason: COMMENT_BODY_EMPTY.to_owned() }.into());
    }
    Ok(body)
}

fn repository(target: &ReviewTargetArgs) -> Result<ProviderRepository, Error> {
    parse_payload(&target.repository, INVALID_REPOSITORY)
}

impl CommentWriteCommand {
    fn into_request(self) -> Result<(CommentWriteRequest, Option<String>), Failure> {
        match self {
            Self::Reply { target, thread_id, root_comment_id, expected_head, body, confirm } => {
                let request = ProviderReplyRequest {
                    repository: repository(&target)?,
                    number: target.number,
                    thread_id,
                    root_comment_id,
                    body: comment_body(body)?,
                    expected_head,
                };
                Ok((CommentWriteRequest::Reply(request), confirm.confirm))
            }
            Self::Resolve { target, thread_id, confirm } => {
                Ok((resolve_request(&target, thread_id, true)?, confirm.confirm))
            }
            Self::Unresolve { target, thread_id, confirm } => {
                Ok((resolve_request(&target, thread_id, false)?, confirm.confirm))
            }
            Self::Edit { target, comment, body, confirm } => {
                let request = ProviderEditCommentRequest {
                    repository: repository(&target)?,
                    number: target.number,
                    kind: comment.kind.into(),
                    comment_id: comment.comment_id,
                    body: comment_body(body)?,
                };
                Ok((CommentWriteRequest::Edit(request), confirm.confirm))
            }
            Self::Delete { target, comment, confirm } => {
                let request = ProviderDeleteCommentRequest {
                    repository: repository(&target)?,
                    number: target.number,
                    kind: comment.kind.into(),
                    comment_id: comment.comment_id,
                };
                Ok((CommentWriteRequest::Delete(request), confirm.confirm))
            }
            Self::React { target, comment, content, remove, confirm } => {
                let request = ProviderReactRequest {
                    repository: repository(&target)?,
                    number: target.number,
                    kind: comment.kind.into(),
                    comment_id: comment.comment_id,
                    content: content.into(),
                    add: !remove,
                };
                Ok((CommentWriteRequest::React(request), confirm.confirm))
            }
            Self::Minimize { target, comment, classifier, confirm } => {
                let request = ProviderMinimizeRequest {
                    repository: repository(&target)?,
                    number: target.number,
                    kind: comment.kind.into(),
                    comment_id: comment.comment_id,
                    change: ProviderMinimizeChange::Minimize { classifier: classifier.into() },
                };
                Ok((CommentWriteRequest::Minimize(request), confirm.confirm))
            }
        }
    }
}

fn resolve_request(
    target: &ReviewTargetArgs,
    thread_id: String,
    resolved: bool,
) -> Result<CommentWriteRequest, Error> {
    Ok(CommentWriteRequest::Resolve(ProviderResolveThreadRequest {
        repository: repository(target)?,
        number: target.number,
        thread_id,
        resolved,
    }))
}

pub async fn run(
    command: CommentWriteCommand,
    service: Arc<gitvane_core::provider_service::ProviderService>,
    sql: &Arc<store::SqlStore>,
    local: &Local,
    linked: &gitvane_core::cli_provider::LinkedAccount,
    cached: store::ProviderRepositoryRecord,
) -> Result<Output, Failure> {
    let (request, confirm) = command.into_request()?;
    let expected_link =
        linked_write_link(sql, local, linked, &cached, request.repository()).await?;
    let Some(token) = confirm else {
        let confirmation_token = confirmation_token(&request)?;
        let text = request.preview_text(&confirmation_token);
        let preview = ProviderWritePreview { request, confirmation_token };
        return Output::new(PREVIEW_COMMAND, &preview, text);
    };
    require_confirmation(&token, &request)?;
    let receipt = confirmed_provider_write(
        Arc::clone(sql),
        local,
        expected_link,
        cached,
        move || async move {
            write_provider_review_comment_impl(service.as_ref(), request.into_write()).await
        },
    )
    .await?;
    submission_output(WRITE_COMMAND, receipt)
}
