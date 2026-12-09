use std::path::PathBuf;
use std::sync::Arc;

use clap::{Args, Subcommand};
use gitvane_core::provider_adapter::ProviderCommentWrite;
use gitvane_core::provider_commands::write_provider_review_comment_impl;
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::provider::{
    ProviderCommentKind, ProviderDeleteCommentRequest, ProviderEditCommentRequest,
    ProviderIssueCommentRequest, ProviderMinimizeChange, ProviderMinimizeClassifier,
    ProviderMinimizeRequest, ProviderNewThreadRequest, ProviderReactRequest, ProviderReaction,
    ProviderReplyRequest, ProviderRepository, ProviderResolveThreadRequest, ProviderThreadAnchor,
};

use super::git::read_text_file;
use super::pr_action::{ActionNames, CONFIRM_HELP};
use super::review::parse_payload;
use super::review_provider::{
    ProviderWritePreview, confirmation_token, confirmed_provider_write, linked_write_link,
    require_confirmation, submission_output,
};
use crate::reply::{Failure, Output};
use crate::target::Local;
use crate::views;

const THREAD_ANCHOR_INVALID: &str =
    "a thread needs either --file or --line with --side, and --start-line only with --line";
const INVALID_REPOSITORY: &str = "provider review repository is invalid";
const COMMENT_BODY_UNREADABLE: &str = "the review comment body file could not be read";
const COMMENT_BODY_EMPTY: &str = "the review comment body is empty";
const COMMENT_BODY_TOO_LARGE: &str = "the review comment body is too large";
const COMMENT_BODY_MAX_BYTES: usize = 65_536;
const REPOSITORY_HELP: &str = "Provider repository as JSON";
const NUMBER_HELP: &str = "Pull request number";
const THREAD_ID_HELP: &str = "Provider thread node id";
const COMMENT_ID_HELP: &str = "Provider comment node id";
const ROOT_COMMENT_ID_HELP: &str = "Provider root comment node id";
const EXPECTED_HEAD_HELP: &str = "Commit expected at the pull request head";
const KIND_HELP: &str = "Kind of comment to act on";
const BODY_HELP: &str = "Comment text";
const BODY_FILE_HELP: &str = "Read the comment text from this file";
const PATH_HELP: &str = "Repository-relative path of the file";
const FILE_HELP: &str = "Comment on the whole file instead of a line";
const LINE_HELP: &str = "Last line of the commented range";
const START_LINE_HELP: &str = "First line of a multi-line range";
const SIDE_HELP: &str = "Diff side the lines belong to";
const REACTION_HELP: &str = "Reaction to change";
const REMOVE_HELP: &str = "Remove the reaction instead of adding it";
const CLASSIFIER_HELP: &str = "Reason for minimizing";
const REPLY_NAMES: ActionNames =
    ActionNames { command: "review.provider.reply", preview: "review.provider.reply-preview" };
const RESOLVE_NAMES: ActionNames =
    ActionNames { command: "review.provider.resolve", preview: "review.provider.resolve-preview" };
const UNRESOLVE_NAMES: ActionNames = ActionNames {
    command: "review.provider.unresolve",
    preview: "review.provider.unresolve-preview",
};
const EDIT_NAMES: ActionNames =
    ActionNames { command: "review.provider.edit", preview: "review.provider.edit-preview" };
const DELETE_NAMES: ActionNames =
    ActionNames { command: "review.provider.delete", preview: "review.provider.delete-preview" };
const REACT_NAMES: ActionNames =
    ActionNames { command: "review.provider.react", preview: "review.provider.react-preview" };
const THREAD_NAMES: ActionNames =
    ActionNames { command: "review.provider.thread", preview: "review.provider.thread-preview" };
const CONVERSATION_NAMES: ActionNames = ActionNames {
    command: "review.provider.conversation",
    preview: "review.provider.conversation-preview",
};
const MINIMIZE_NAMES: ActionNames = ActionNames {
    command: "review.provider.minimize",
    preview: "review.provider.minimize-preview",
};

#[derive(Debug, Args, PartialEq, Eq)]
pub struct ReviewTargetArgs {
    #[arg(long, value_parser = crate::parse_text, help = REPOSITORY_HELP)]
    repository: String,
    #[arg(long, help = NUMBER_HELP)]
    number: u64,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct CommentIdArgs {
    #[arg(long, value_enum, help = KIND_HELP)]
    kind: CommentKindArg,
    #[arg(long, value_parser = crate::parse_text, help = COMMENT_ID_HELP)]
    comment_id: String,
}

#[derive(Debug, Args, PartialEq, Eq)]
#[group(required = true, multiple = false)]
pub struct CommentBodyArgs {
    #[arg(long, value_parser = crate::parse_text, help = BODY_HELP)]
    body: Option<String>,
    #[arg(long, value_parser = crate::parse_path, help = BODY_FILE_HELP)]
    body_file: Option<PathBuf>,
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum CommentWriteCommand {
    #[command(about = "Reply to a review thread")]
    Reply {
        #[command(flatten)]
        target: ReviewTargetArgs,
        #[arg(long, value_parser = crate::parse_text, help = THREAD_ID_HELP)]
        thread_id: String,
        #[arg(long, value_parser = crate::parse_text, help = ROOT_COMMENT_ID_HELP)]
        root_comment_id: String,
        #[arg(long, value_parser = crate::parse_text, help = EXPECTED_HEAD_HELP)]
        expected_head: String,
        #[command(flatten)]
        body: CommentBodyArgs,
        #[arg(long, value_parser = crate::parse_text, help = CONFIRM_HELP)]
        confirm: Option<String>,
    },
    #[command(about = "Resolve a review thread")]
    Resolve {
        #[command(flatten)]
        target: ReviewTargetArgs,
        #[arg(long, value_parser = crate::parse_text, help = THREAD_ID_HELP)]
        thread_id: String,
        #[arg(long, value_parser = crate::parse_text, help = CONFIRM_HELP)]
        confirm: Option<String>,
    },
    #[command(about = "Reopen a resolved review thread")]
    Unresolve {
        #[command(flatten)]
        target: ReviewTargetArgs,
        #[arg(long, value_parser = crate::parse_text, help = THREAD_ID_HELP)]
        thread_id: String,
        #[arg(long, value_parser = crate::parse_text, help = CONFIRM_HELP)]
        confirm: Option<String>,
    },
    #[command(about = "Edit a review comment")]
    Edit {
        #[command(flatten)]
        target: ReviewTargetArgs,
        #[arg(long, value_parser = crate::parse_text, help = COMMENT_ID_HELP)]
        comment_id: String,
        #[command(flatten)]
        body: CommentBodyArgs,
        #[arg(long, value_parser = crate::parse_text, help = CONFIRM_HELP)]
        confirm: Option<String>,
    },
    #[command(about = "Delete a review comment")]
    Delete {
        #[command(flatten)]
        target: ReviewTargetArgs,
        #[arg(long, value_parser = crate::parse_text, help = COMMENT_ID_HELP)]
        comment_id: String,
        #[arg(long, value_parser = crate::parse_text, help = CONFIRM_HELP)]
        confirm: Option<String>,
    },
    #[command(about = "Add or remove a reaction on a review comment")]
    React {
        #[command(flatten)]
        target: ReviewTargetArgs,
        #[command(flatten)]
        comment: CommentIdArgs,
        #[arg(long, value_enum, help = REACTION_HELP)]
        content: ReactionArg,
        #[arg(long, help = REMOVE_HELP)]
        remove: bool,
        #[arg(long, value_parser = crate::parse_text, help = CONFIRM_HELP)]
        confirm: Option<String>,
    },
    #[command(about = "Start a review thread on a line, a line range or a file")]
    Thread {
        #[command(flatten)]
        target: ReviewTargetArgs,
        #[arg(long, value_parser = crate::parse_text, help = EXPECTED_HEAD_HELP)]
        expected_head: String,
        #[arg(long, value_parser = crate::parse_text, help = PATH_HELP)]
        path: String,
        #[arg(long, help = FILE_HELP)]
        file: bool,
        #[arg(long, help = LINE_HELP)]
        line: Option<u64>,
        #[arg(long, help = START_LINE_HELP)]
        start_line: Option<u64>,
        #[arg(long, value_enum, help = SIDE_HELP)]
        side: Option<SideArg>,
        #[command(flatten)]
        body: CommentBodyArgs,
        #[arg(long, value_parser = crate::parse_text, help = CONFIRM_HELP)]
        confirm: Option<String>,
    },
    #[command(about = "Add a comment to the pull request conversation")]
    Conversation {
        #[command(flatten)]
        target: ReviewTargetArgs,
        #[command(flatten)]
        body: CommentBodyArgs,
        #[arg(long, value_parser = crate::parse_text, help = CONFIRM_HELP)]
        confirm: Option<String>,
    },
    #[command(about = "Minimize a review comment")]
    Minimize {
        #[command(flatten)]
        target: ReviewTargetArgs,
        #[command(flatten)]
        comment: CommentIdArgs,
        #[arg(long, value_enum, help = CLASSIFIER_HELP)]
        classifier: ClassifierArg,
        #[arg(long, value_parser = crate::parse_text, help = CONFIRM_HELP)]
        confirm: Option<String>,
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
pub enum SideArg {
    Old,
    New,
}

impl From<SideArg> for shared_types::DiffSide {
    fn from(value: SideArg) -> Self {
        match value {
            SideArg::Old => Self::Old,
            SideArg::New => Self::New,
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
    NewThread(ProviderNewThreadRequest),
    IssueComment(ProviderIssueCommentRequest),
}

fn anchor_text(anchor: &ProviderThreadAnchor) -> String {
    match anchor {
        ProviderThreadAnchor::File => "file".to_owned(),
        ProviderThreadAnchor::Line { side, line, start_line, .. } => match start_line {
            Some(start) => format!("lines\t{start}-{line}\t{side:?}"),
            None => format!("line\t{line}\t{side:?}"),
        },
    }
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
            Self::NewThread(request) => &request.repository,
            Self::IssueComment(request) => &request.repository,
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
            Self::NewThread(request) => request.number,
            Self::IssueComment(request) => request.number,
        }
    }

    fn names(&self) -> ActionNames {
        match self {
            Self::Reply(_) => REPLY_NAMES,
            Self::Resolve(request) if request.resolved => RESOLVE_NAMES,
            Self::Resolve(_) => UNRESOLVE_NAMES,
            Self::Edit(_) => EDIT_NAMES,
            Self::Delete(_) => DELETE_NAMES,
            Self::React(_) => REACT_NAMES,
            Self::Minimize(_) => MINIMIZE_NAMES,
            Self::NewThread(_) => THREAD_NAMES,
            Self::IssueComment(_) => CONVERSATION_NAMES,
        }
    }

    fn target(&self) -> Option<&str> {
        match self {
            Self::Reply(request) => Some(&request.thread_id),
            Self::Resolve(request) => Some(&request.thread_id),
            Self::Edit(request) => Some(&request.comment_id),
            Self::Delete(request) => Some(&request.comment_id),
            Self::React(request) => Some(&request.comment_id),
            Self::Minimize(request) => Some(&request.comment_id),
            Self::NewThread(request) => Some(&request.path),
            Self::IssueComment(_) => None,
        }
    }

    fn body(&self) -> Option<&str> {
        match self {
            Self::Reply(request) => Some(&request.body),
            Self::Edit(request) => Some(&request.body),
            Self::NewThread(request) => Some(&request.body),
            Self::IssueComment(request) => Some(&request.body),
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
            Self::NewThread(request) => ProviderCommentWrite::NewThread(request),
            Self::IssueComment(request) => ProviderCommentWrite::IssueComment(request),
        }
    }

    fn preview_text(&self, token: &str) -> String {
        let mut text = format!("{}\t#{}", self.names().command, self.number());
        if let Some(target) = self.target() {
            text.push('\t');
            text.push_str(&views::sanitize(target));
        }
        text.push('\n');
        if let Self::NewThread(request) = self {
            text.push_str(&format!(
                "head\t{}\n{}\n",
                views::sanitize(&request.expected_head),
                anchor_text(&request.anchor)
            ));
        }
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
            read_text_file(&path, COMMENT_BODY_MAX_BYTES, COMMENT_BODY_UNREADABLE)?
        }
        (None, None) => String::new(),
    };
    if body.trim().is_empty() {
        return Err(Error::Validation { reason: COMMENT_BODY_EMPTY.to_owned() }.into());
    }
    if body.len() > COMMENT_BODY_MAX_BYTES {
        return Err(Error::Validation { reason: COMMENT_BODY_TOO_LARGE.to_owned() }.into());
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
                Ok((CommentWriteRequest::Reply(request), confirm))
            }
            Self::Resolve { target, thread_id, confirm } => {
                Ok((resolve_request(&target, thread_id, true)?, confirm))
            }
            Self::Unresolve { target, thread_id, confirm } => {
                Ok((resolve_request(&target, thread_id, false)?, confirm))
            }
            Self::Edit { target, comment_id, body, confirm } => {
                let request = ProviderEditCommentRequest {
                    repository: repository(&target)?,
                    number: target.number,
                    kind: ProviderCommentKind::ReviewThreadComment,
                    comment_id,
                    body: comment_body(body)?,
                };
                Ok((CommentWriteRequest::Edit(request), confirm))
            }
            Self::Delete { target, comment_id, confirm } => {
                let request = ProviderDeleteCommentRequest {
                    repository: repository(&target)?,
                    number: target.number,
                    kind: ProviderCommentKind::ReviewThreadComment,
                    comment_id,
                };
                Ok((CommentWriteRequest::Delete(request), confirm))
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
                Ok((CommentWriteRequest::React(request), confirm))
            }
            Self::Thread {
                target,
                expected_head,
                path,
                file,
                line,
                start_line,
                side,
                body,
                confirm,
            } => {
                let anchor = match (file, line, side, start_line) {
                    (true, None, None, None) => ProviderThreadAnchor::File,
                    (false, Some(line), Some(side), start_line) => {
                        let side: shared_types::DiffSide = side.into();
                        ProviderThreadAnchor::Line {
                            side,
                            line,
                            start_line,
                            start_side: start_line.map(|_| side),
                        }
                    }
                    _ => {
                        return Err(
                            Error::Validation { reason: THREAD_ANCHOR_INVALID.to_owned() }.into()
                        );
                    }
                };
                let request = ProviderNewThreadRequest {
                    repository: repository(&target)?,
                    number: target.number,
                    expected_head,
                    path,
                    anchor,
                    body: comment_body(body)?,
                };
                Ok((CommentWriteRequest::NewThread(request), confirm))
            }
            Self::Conversation { target, body, confirm } => {
                let request = ProviderIssueCommentRequest {
                    repository: repository(&target)?,
                    number: target.number,
                    body: comment_body(body)?,
                };
                Ok((CommentWriteRequest::IssueComment(request), confirm))
            }
            Self::Minimize { target, comment, classifier, confirm } => {
                let request = ProviderMinimizeRequest {
                    repository: repository(&target)?,
                    number: target.number,
                    kind: comment.kind.into(),
                    comment_id: comment.comment_id,
                    change: ProviderMinimizeChange::Minimize { classifier: classifier.into() },
                };
                Ok((CommentWriteRequest::Minimize(request), confirm))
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
    let names = request.names();
    let expected_link =
        linked_write_link(sql, local, linked, &cached, request.repository()).await?;
    let Some(token) = confirm else {
        let confirmation_token = confirmation_token(&request)?;
        let text = request.preview_text(&confirmation_token);
        let preview = ProviderWritePreview { request, confirmation_token };
        return Output::new(names.preview, &preview, text);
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
    submission_output(names.command, receipt)
}
