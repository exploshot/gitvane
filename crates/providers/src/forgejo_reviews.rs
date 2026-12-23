use std::collections::BTreeMap;

use futures_util::stream::{self, StreamExt, TryStreamExt};
use serde_json::{Value, json};
use shared_errors::{Error, Result};
use shared_types::provider::{ProviderCommentPermissions, ProviderThreadAnchor};

use crate::contract::{
    capability::ServerVersion, dto::*, identity::RepositoryIdentity,
    sync::PullRequestReviewDecision, time::Timestamp,
};
use crate::forgejo::{ForgejoAdapter, PULLS_SEGMENT, extended};
use crate::github::{
    borrow_path, carries_no_review, login_or_ghost, map_write, parse_review, positive_number,
    pre_send, present_commit_oid,
};
use crate::github_conversation::{GithubConversation, parse_issue_comment, truncated};
use crate::github_mutations::{MutatedNode, ReviewThreadDraft, comment_body};
use crate::github_review_comment::{
    GithubCommentDetail, GithubReviewComment, GithubReviewThread, GithubThreadDetail,
};
use crate::provider_issues::comment_rows;
use crate::wire;

const MINIMUM_RANGE_MAJOR: u64 = 16;
const RANGE_COMMENT_UNSUPPORTED: &str = "Before version 16, Forgejo review comments cover one line. Shorten the selected range to one line.";
const FILE_COMMENT_UNSUPPORTED: &str =
    "Forgejo review comments need a line. Select a line in the file.";
const PENDING_REVIEW_ELSEWHERE: &str = "You have an unsent review on the Forgejo page, and Forgejo would publish it with this one. Submit or delete it there, then try again.";
const COMMENT_ID_UNREAD: &str = "the comment id could not be read";
const REVIEW_REQUESTS: usize = 4;
const MAX_COMMENTED_REVIEWS: usize = 500;
const COMMENTED_REVIEWS_SUBJECT: &str = "commented reviews";
const REVIEWS_SEGMENT: &str = "reviews";
const COMMENTS_SEGMENT: &str = "comments";
const ISSUES_SEGMENT: &str = "issues";
const EXTRA_LINES_FIELD: &str = "extra_lines_count";
const RANGE_FIELD: &str = "comment range";
const COMMENT_ID_FIELD: &str = "comment id";
const REVIEW_ID_FIELD: &str = "review id";
const REVIEW_STATE_FIELD: &str = "review state";
const THREAD_ID_FIELD: &str = "review thread id";
const THREAD_ID_SEPARATOR: char = ':';
const THREAD_RANGE_SEPARATOR: char = '+';
const THREAD_ID_PARTS: usize = 4;
const OLD_SIDE: &str = "old";
const NEW_SIDE: &str = "new";

impl ForgejoAdapter {
    pub(crate) fn is_viewer(&self, row: &Value) -> Result<bool> {
        let author =
            wire::optional_object(row, "user")?.map(|user| wire::count(user, "id")).transpose()?;
        Ok(author.is_some_and(|id| id.to_string() == self.rest().scope().account().as_str()))
    }

    async fn review_rows(&self, pull: &[String]) -> Result<Vec<Value>> {
        let path = extended(pull, &[REVIEWS_SEGMENT]);
        let mut rows = self.rest().collect_pages(&path, |value| Ok(value.clone())).await?;
        rows.retain(|row| !carries_no_review(row));
        Ok(rows)
    }

    // A new review publishes the pending one of the same author.
    async fn require_no_pending_review(&self, pull: &[String]) -> Result<()> {
        for row in self.review_rows(pull).await? {
            if parse_review(&row)?.verdict == ReviewVerdict::Pending && self.is_viewer(&row)? {
                return Err(wire::invalid(PENDING_REVIEW_ELSEWHERE));
            }
        }
        Ok(())
    }

    pub async fn conversation(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<GithubConversation> {
        let base = self.rest().repository_path(repository).await?;
        let number = positive_number(number)?;
        let pull = extended(&base, &[PULLS_SEGMENT, &number]);
        let comments_path = extended(&base, &[ISSUES_SEGMENT, &number, COMMENTS_SEGMENT]);
        let comment_segments = borrow_path(&comments_path);
        let (review_rows, issue_comments) = tokio::try_join!(
            self.review_rows(&pull),
            comment_rows(self.client(), &comment_segments, &|_| Ok(()))
        )?;
        let mut reviews = Vec::new();
        let mut commented = Vec::new();
        for row in &review_rows {
            let mut review = parse_review(row)?;
            if review.verdict == ReviewVerdict::Pending {
                continue;
            }
            if wire::count(row, "comments_count")? > 0 {
                let segments = [REVIEWS_SEGMENT, &review.id, COMMENTS_SEGMENT];
                commented.push((review.verdict, extended(&pull, &segments)));
            }
            review.node_id = Some(review.id.clone());
            reviews.push(review);
        }
        if commented.len() > MAX_COMMENTED_REVIEWS {
            return Err(truncated(COMMENTED_REVIEWS_SUBJECT, MAX_COMMENTED_REVIEWS));
        }
        let comments: Vec<(ReviewVerdict, Value)> = stream::iter(commented)
            .map(|(verdict, path)| async move {
                Ok::<_, Error>((verdict, self.client().get(&borrow_path(&path)).await?))
            })
            .buffered(REVIEW_REQUESTS)
            .try_collect()
            .await?;
        Ok(GithubConversation {
            threads: self.review_threads(&comments)?,
            reviews,
            pending_review: None,
            issue_comments: issue_comments
                .items
                .iter()
                .map(parse_issue_comment)
                .collect::<Result<_>>()?,
        })
    }

    pub async fn review_decision(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<Option<PullRequestReviewDecision>> {
        let base = self.rest().repository_path(repository).await?;
        self.decision_at(&base, number).await
    }

    pub async fn review_decisions(
        &self,
        repository: &RepositoryIdentity,
        numbers: Vec<u64>,
    ) -> Result<Vec<(u64, Result<Option<PullRequestReviewDecision>>)>> {
        if numbers.is_empty() {
            return Ok(Vec::new());
        }
        let base = self.rest().repository_path(repository).await?;
        let base = &base;
        Ok(stream::iter(numbers)
            .map(|number| async move { (number, self.decision_at(base, number).await) })
            .buffered(REVIEW_REQUESTS)
            .collect()
            .await)
    }

    pub(crate) async fn decision_at(
        &self,
        base: &[String],
        number: u64,
    ) -> Result<Option<PullRequestReviewDecision>> {
        let pull = extended(base, &[PULLS_SEGMENT, &positive_number(number)?]);
        let mut verdicts = BTreeMap::new();
        for row in self.review_rows(&pull).await? {
            let review = parse_review(&row)?;
            if matches!(review.verdict, ReviewVerdict::Approved | ReviewVerdict::ChangesRequested)
                && wire::optional_flag(&row, "official")? != Some(false)
            {
                verdicts.insert(review.author, review.verdict);
            }
        }
        let given = |wanted: ReviewVerdict| verdicts.values().any(|verdict| *verdict == wanted);
        Ok(if given(ReviewVerdict::ChangesRequested) {
            Some(PullRequestReviewDecision::ChangesRequested)
        } else if given(ReviewVerdict::Approved) {
            Some(PullRequestReviewDecision::Approved)
        } else {
            None
        })
    }

    async fn require_ranges(&self, places: &[CommentPlace]) -> Result<()> {
        if places.iter().all(|place| place.extra_lines.is_none()) {
            return Ok(());
        }
        let release = self.release().await?;
        let version = ServerVersion::SelfHosted { release }.numeric()?;
        if version.is_some_and(|version| version.major >= MINIMUM_RANGE_MAJOR) {
            Ok(())
        } else {
            Err(wire::invalid(RANGE_COMMENT_UNSUPPORTED))
        }
    }

    pub async fn submit_review(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
        draft: ReviewDraft,
    ) -> Result<WriteOutcome<ReviewSummary>> {
        let (path, payload) = self.checked_review(repository, number, expected_head, draft).await?;
        map_write(self.client().post(&borrow_path(&path), payload).await?, parse_review)
    }

    async fn checked_review(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
        draft: ReviewDraft,
    ) -> Result<(Vec<String>, Value)> {
        let draft = draft.validated()?;
        let event = review_event(draft.verdict)?;
        let places = draft
            .comments
            .iter()
            .map(|comment| {
                CommentPlace::new(comment.side, comment.start_line, comment.line, &comment.path)
            })
            .collect::<Result<Vec<_>>>()?;
        self.require_ranges(&places).await?;
        let comments = places
            .iter()
            .zip(&draft.comments)
            .map(|(place, comment)| place.payload(&comment.body))
            .collect::<Result<Vec<_>>>()?;
        let (pull, current) = self.pull_at(repository, number, expected_head).await?;
        if draft.commit_oid.as_ref().is_some_and(|oid| oid != &current.head_oid) {
            return Err(wire::review_head_changed());
        }
        let payload = json!({
            "body": draft.body, "event": event, "commit_id": current.head_oid, "comments": comments,
        });
        self.require_no_pending_review(&pull).await?;
        Ok((extended(&pull, &[REVIEWS_SEGMENT]), payload))
    }

    pub async fn dismiss_review(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        review_id: &str,
        message: &str,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let id = pre_send(checked_review_id(review_id))?;
        let number = pre_send(positive_number(number))?;
        let message = pre_send(comment_body(message, "message"))?;
        let base = pre_send(self.rest().repository_path(repository).await)?;
        let segments = [PULLS_SEGMENT, &number, REVIEWS_SEGMENT, &id, "dismissals"];
        let payload = json!({ "message": message, "priors": false });
        let outcome =
            self.client().post(&borrow_path(&extended(&base, &segments)), payload).await?;
        map_write(outcome, |value| reviewed_node(value, ReviewVerdict::Dismissed))
    }

    pub async fn create_review_thread(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
        draft: ReviewThreadDraft<'_>,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let review = ReviewDraft {
            body: String::new(),
            verdict: ReviewVerdict::Commented,
            commit_oid: None,
            comments: vec![pre_send(thread_comment(&draft))?],
        };
        let (reviews, payload) =
            pre_send(self.checked_review(repository, number, expected_head, review).await)?;
        let outcome =
            map_write(self.client().post(&borrow_path(&reviews), payload).await?, created_node)?;
        let WriteOutcome::Confirmed(created) = outcome else {
            return Ok(outcome);
        };
        Ok(match self.created_review_comment_id(&reviews, &created.id).await {
            Ok(id) => WriteOutcome::Confirmed(MutatedNode { id }),
            Err(error) => WriteOutcome::ConfirmedWithFault {
                value: created,
                fault: format!("{COMMENT_ID_UNREAD}: {error}"),
            },
        })
    }

    async fn created_review_comment_id(
        &self,
        reviews: &[String],
        review_id: &str,
    ) -> Result<String> {
        let path = extended(reviews, &[review_id, COMMENTS_SEGMENT]);
        let response = self.client().get(&borrow_path(&path)).await?;
        let comment = wire::root_list(&response, "review comments")?
            .last()
            .ok_or_else(|| wire::rejected("review comments"))?;
        wire::count(comment, "id").map(|id| id.to_string())
    }

    pub async fn reply_to_thread(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        thread_id: &str,
        body: &str,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let (review, place) = pre_send(parse_thread_id(thread_id))?;
        let payload = pre_send(comment_body(body, "body").and_then(|body| place.payload(&body)))?;
        let number = pre_send(positive_number(number))?;
        let base = pre_send(self.rest().repository_path(repository).await)?;
        let segments = [PULLS_SEGMENT, &number, REVIEWS_SEGMENT, &review, COMMENTS_SEGMENT];
        let path = extended(&base, &segments);
        map_write(self.client().post(&borrow_path(&path), payload).await?, created_node)
    }

    pub async fn edit_comment(
        &self,
        repository: &RepositoryIdentity,
        comment_id: &str,
        body: &str,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let id = pre_send(wire::positive_number_field(comment_id, COMMENT_ID_FIELD))?;
        let payload = json!({ "body": pre_send(comment_body(body, "body"))? });
        let base = pre_send(self.rest().repository_path(repository).await)?;
        let path = extended(&base, &[ISSUES_SEGMENT, COMMENTS_SEGMENT, &id]);
        map_write(self.client().patch(&borrow_path(&path), payload).await?, created_node)
    }

    pub async fn delete_review_comment(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        review_id: &str,
        comment_id: &str,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let id = pre_send(wire::positive_number_field(comment_id, COMMENT_ID_FIELD))?;
        let review = pre_send(checked_review_id(review_id))?;
        let number = pre_send(positive_number(number))?;
        let base = pre_send(self.rest().repository_path(repository).await)?;
        let segments = [PULLS_SEGMENT, &number, REVIEWS_SEGMENT, &review, COMMENTS_SEGMENT, &id];
        let path = extended(&base, &segments);
        map_write(self.client().delete(&borrow_path(&path)).await?, |_| Ok(MutatedNode { id }))
    }

    pub async fn create_issue_comment(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        body: &str,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let body = pre_send(comment_body(body, "body"))?;
        let number = pre_send(positive_number(number))?;
        let base = pre_send(self.rest().repository_path(repository).await)?;
        let path = extended(&base, &[ISSUES_SEGMENT, &number, COMMENTS_SEGMENT]);
        map_write(
            self.client().post(&borrow_path(&path), json!({ "body": body })).await?,
            created_node,
        )
    }

    pub async fn comment_on_issue(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        body: &str,
    ) -> Result<WriteOutcome<shared_types::IssueComment>> {
        let body = pre_send(comment_body(body, "body"))?;
        let number = pre_send(positive_number(number))?;
        let base = pre_send(self.rest().repository_path(repository).await)?;
        let path = extended(&base, &[ISSUES_SEGMENT, &number, COMMENTS_SEGMENT]);
        map_write(
            self.client().post(&borrow_path(&path), json!({ "body": body })).await?,
            |value| {
                crate::provider_issues::github_comment(value)?
                    .ok_or_else(|| wire::rejected("comment"))
            },
        )
    }

    fn review_threads(
        &self,
        responses: &[(ReviewVerdict, Value)],
    ) -> Result<Vec<GithubReviewThread>> {
        let mut threads: Vec<GithubReviewThread> = Vec::new();
        for (verdict, response) in responses {
            for value in wire::root_list(response, "review comments")? {
                let (id, mut comment) = parse_review_comment(value)?;
                let own = self.is_viewer(value)?;
                comment.detail.review_state = Some((*verdict).into());
                comment.detail.permissions = Some(ProviderCommentPermissions {
                    update: own,
                    delete: own,
                    react: false,
                    minimize: false,
                    unminimize: false,
                    did_author: own,
                });
                let resolver = wire::optional_object(value, "resolver")?
                    .map(|user| wire::text(user, "login"))
                    .transpose()?;
                let index = match threads.iter().position(|thread| thread.id == id) {
                    Some(index) => index,
                    None => {
                        threads.push(GithubReviewThread {
                            id,
                            resolved: false,
                            detail: GithubThreadDetail {
                                outdated: None,
                                collapsed: None,
                                resolved_by: None,
                                viewer_can_resolve: Some(false),
                                viewer_can_reply: Some(true),
                            },
                            comments: Vec::new(),
                        });
                        threads.len() - 1
                    }
                };
                let thread =
                    threads.get_mut(index).ok_or_else(|| wire::rejected("review comments"))?;
                if resolver.is_some() {
                    thread.resolved = true;
                    thread.detail.resolved_by = resolver;
                }
                thread.comments.push(comment);
            }
        }
        Ok(threads)
    }
}

fn review_event(verdict: ReviewVerdict) -> Result<&'static str> {
    match verdict {
        ReviewVerdict::Approved => Ok("APPROVED"),
        ReviewVerdict::ChangesRequested => Ok("REQUEST_CHANGES"),
        ReviewVerdict::Commented => Ok("COMMENT"),
        ReviewVerdict::Pending | ReviewVerdict::Dismissed => Err(wire::rejected("review verdict")),
    }
}

fn checked_review_id(raw: &str) -> Result<String> {
    wire::positive_number_field(raw, REVIEW_ID_FIELD)
}

fn reviewed_node(value: &Value, wanted: ReviewVerdict) -> Result<MutatedNode> {
    let review = parse_review(value)?;
    if review.verdict == wanted {
        Ok(MutatedNode { id: review.id })
    } else {
        Err(wire::rejected(REVIEW_STATE_FIELD))
    }
}

fn created_node(value: &Value) -> Result<MutatedNode> {
    Ok(MutatedNode { id: wire::count(value, "id")?.to_string() })
}

fn thread_comment(draft: &ReviewThreadDraft<'_>) -> Result<DraftComment> {
    let ProviderThreadAnchor::Line { side, line, start_line, start_side } = draft.anchor else {
        return Err(wire::invalid(FILE_COMMENT_UNSUPPORTED));
    };
    if start_side.is_some_and(|start| start != *side) {
        return Err(wire::rejected(RANGE_FIELD));
    }
    Ok(DraftComment {
        path: draft.path.to_owned(),
        side: match side {
            shared_types::DiffSide::Old => DiffSide::Original,
            shared_types::DiffSide::New => DiffSide::Modified,
        },
        start_line: *start_line,
        line: *line,
        body: comment_body(draft.body, "body")?,
    })
}

struct CommentPlace {
    side: DiffSide,
    first_line: u64,
    extra_lines: Option<u64>,
    path: String,
}

impl CommentPlace {
    fn new(side: DiffSide, start: Option<u64>, line: u64, path: &str) -> Result<Self> {
        let extra_lines = match start {
            Some(start) if start != line => {
                Some(line.checked_sub(start).ok_or_else(|| wire::rejected(RANGE_FIELD))?)
            }
            Some(_) | None => None,
        };
        Self::at(side, extra_lines.map_or(line, |extra| line - extra), extra_lines, path)
    }

    fn at(side: DiffSide, first_line: u64, extra_lines: Option<u64>, path: &str) -> Result<Self> {
        if first_line == 0 {
            return Err(wire::rejected("comment line"));
        }
        let path = wire::repository_relative_path(path, "comment path")?;
        Ok(Self { side, first_line, extra_lines, path })
    }

    fn payload(&self, body: &str) -> Result<Value> {
        let body = wire::prose_str(body, "comment body")?;
        let (old, new) = match self.side {
            DiffSide::Original => (self.first_line, 0),
            DiffSide::Modified => (0, self.first_line),
        };
        let mut payload =
            json!({ "path": self.path, "body": body, "old_position": old, "new_position": new });
        if let Some(extra) = self.extra_lines {
            payload[EXTRA_LINES_FIELD] = extra.into();
        }
        Ok(payload)
    }
}

fn parse_thread_id(raw: &str) -> Result<(String, CommentPlace)> {
    let rejected = || wire::rejected(THREAD_ID_FIELD);
    let number = |raw: &str| raw.parse::<u64>().map_err(|_| rejected());
    let parts: Vec<&str> = raw.splitn(THREAD_ID_PARTS, THREAD_ID_SEPARATOR).collect();
    let [review, side, lines, path] = parts.as_slice() else {
        return Err(rejected());
    };
    let side = match *side {
        OLD_SIDE => DiffSide::Original,
        NEW_SIDE => DiffSide::Modified,
        _ => return Err(rejected()),
    };
    let (first, extra) = match lines.split_once(THREAD_RANGE_SEPARATOR) {
        Some((first, extra)) => (number(first)?, Some(number(extra)?)),
        None => (number(lines)?, None),
    };
    Ok((
        wire::positive_number_field(review, THREAD_ID_FIELD)?,
        CommentPlace::at(side, first, extra, path)?,
    ))
}

fn parse_review_comment(value: &Value) -> Result<(String, GithubReviewComment)> {
    let comment_id = wire::count(value, "id")?.to_string();
    let mut detail = GithubCommentDetail::from_rest(value)?;
    detail.node_id = Some(comment_id.clone());
    let path = wire::repository_relative_path_field(value, "path")?;
    let review = wire::count(value, "pull_request_review_id")?;
    let (side, side_label, first) = match wire::count(value, "position")? {
        0 => (DiffSide::Original, OLD_SIDE, wire::count(value, "original_position")?),
        line => (DiffSide::Modified, NEW_SIDE, line),
    };
    let extra = wire::optional_count(value, EXTRA_LINES_FIELD)?.filter(|extra| *extra > 0);
    let (lines, last) = match extra {
        Some(extra) => {
            detail.start_line = Some(first);
            (format!("{first}{THREAD_RANGE_SEPARATOR}{extra}"), first.saturating_add(extra))
        }
        None => (first.to_string(), first),
    };
    let id = format!("{review}:{side_label}:{lines}:{path}");
    Ok((
        id,
        GithubReviewComment {
            comment: ReviewComment {
                id: comment_id,
                author: login_or_ghost(value, "user")?,
                body: wire::prose(value, "body")?,
                created_at: Timestamp::from_field(value, "created_at")?,
                anchor: Some(CommentAnchor {
                    path,
                    side,
                    line: (last > 0).then_some(last),
                    commit_oid: present_commit_oid(value, "commit_id")?,
                }),
                issue_note: false,
            },
            detail,
        },
    ))
}
