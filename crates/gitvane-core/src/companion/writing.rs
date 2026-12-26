use std::path::PathBuf;
use std::sync::Arc;

use providers::contract::time::{Clock, SystemClock};
use shared_errors::{CompanionRejection, Error, Result};
use shared_types::DiffSide;
use shared_types::companion::{
    CompanionAnchor, CompanionCapability, CompanionDraft, CompanionDraftComment,
    CompanionReviewWrite, CompanionVerdict, CompanionWrite, CompanionWriting,
};
use shared_types::provider::{
    ProviderCommentKind, ProviderDeleteCommentRequest, ProviderEditCommentRequest, ProviderKind,
    ProviderNewThreadRequest, ProviderReplyRequest, ProviderRepository,
    ProviderResolveThreadRequest, ProviderReviewAction, ProviderReviewComment,
    ProviderReviewSubmit, ProviderThreadAnchor,
};
use shared_types::pull_request_snapshot::PullRequestSnapshotKey;
use shared_types::review_draft_ipc::{
    AnchorStateDto, DraftCommentDto, ReviewDraftDto, ReviewDraftVerdictDto,
};
use shared_types::text_safety::bounded_passage;
use store::{OutboxState, RecordId, StoredProviderKind};
use workspace_runtime::app_data::app_data_dir;
use workspace_runtime::pull_request_snapshot::{
    complete_file_at_head, complete_files_at_head, refresh_pull_request_threads,
};
use workspace_runtime::pull_request_sync_coordinator::DeltaSourceFactory;

use super::pull_request::unscheduled;
use super::{
    CompanionHost, MAX_COMMENT_CHARACTERS, MAX_REVIEW_COMMENT_BYTES, Right, Work, rejected,
    sendable, within_budget,
};
use crate::provider_adapter::{ProviderCommentWrite, holds_quick_action};
use crate::provider_commands::{
    get_provider_review_overview_impl, load_provider_review_comments_impl,
    submit_provider_review_impl, write_provider_review_comment_impl,
};
use crate::provider_environment::ProviderEnvironment;
use crate::provider_patch::parse_provider_patch;
use crate::provider_service::change_standing_on_provider;
use crate::pull_request_snapshots::ProviderSnapshotSources;
use crate::repository_pull_requests::{RepositorySource, cached_repository};
use crate::review_analysis::admitted_linked_review_repository;
use crate::review_checkout::{
    DraftSubmission, ensure_pull_request_head, submit_review_draft_for_checkout,
};
use crate::review_drafts::{
    AnchorBase, DraftChange, DraftLines, DraftPlace, REVIEW_DRAFT_CHANGED,
    change_review_draft_impl, load_review_draft_impl, remove_review_draft_comment_impl,
};

struct Decision {
    verdict: CompanionVerdict,
    body: String,
    merge_shown: bool,
}

struct HeldReview {
    pub source: RepositorySource,
    pub stored: RecordId,
    pub key: PullRequestSnapshotKey,
    pub number: u64,
    pub head: String,
}

struct LinkedCheckout {
    local_repository_id: String,
    path: PathBuf,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct CommentRights {
    pub reply: bool,
    pub resolve: bool,
    pub edit: bool,
    pub delete: bool,
}

pub(super) fn comment_rights(comment: &ProviderReviewComment) -> CommentRights {
    let addressed = comment.node_id.is_some();
    let threaded = addressed && comment.thread_id.is_some();
    let own =
        comment.permissions.as_ref().filter(|permissions| permissions.did_author).filter(|_| {
            addressed && comment.kind == Some(ProviderCommentKind::ReviewThreadComment)
        });
    CommentRights {
        reply: threaded && comment.viewer_can_reply == Some(true),
        resolve: threaded && comment.viewer_can_resolve == Some(true),
        edit: own.is_some_and(|permissions| permissions.update) && shown_whole(&comment.body),
        delete: own.is_some_and(|permissions| permissions.delete),
    }
}

fn shown_whole(body: &str) -> bool {
    bounded_passage(body, MAX_COMMENT_CHARACTERS) == body
}

fn refuse_quick_action(provider: ProviderKind, body: &str) -> Result<()> {
    if provider == ProviderKind::GitLab && holds_quick_action(body) {
        return Err(rejected(CompanionRejection::QuickAction));
    }
    Ok(())
}

pub(super) fn written(body: &str) -> Result<String> {
    let body = bounded_passage(body, MAX_COMMENT_CHARACTERS + 1);
    if body.chars().count() > MAX_COMMENT_CHARACTERS {
        return Err(rejected(CompanionRejection::MalformedRequest));
    }
    Ok(body)
}

pub(super) fn required(body: &str) -> Result<String> {
    let body = written(body)?;
    if body.trim().is_empty() {
        return Err(rejected(CompanionRejection::MalformedRequest));
    }
    Ok(body)
}

fn provider_kind_of(kind: StoredProviderKind) -> ProviderKind {
    match kind {
        StoredProviderKind::GitHub => ProviderKind::GitHub,
        StoredProviderKind::GitLab => ProviderKind::GitLab,
        StoredProviderKind::Forgejo => ProviderKind::Forgejo,
    }
}

fn editable(draft: &ReviewDraftDto) -> Result<()> {
    if draft.state != OutboxState::Queued {
        return Err(rejected(CompanionRejection::DraftLocked));
    }
    Ok(())
}

fn draft_holds<'draft>(draft: &'draft ReviewDraftDto, id: &str) -> Result<&'draft str> {
    editable(draft)?;
    draft
        .comments
        .iter()
        .find(|comment| comment.id == id)
        .map(|comment| comment.id.as_str())
        .ok_or_else(|| rejected(CompanionRejection::StateChanged))
}

fn outdated(comment: &DraftCommentDto) -> bool {
    comment.anchor_state != AnchorStateDto::Fresh
}

fn draft_changed(error: Error) -> Error {
    match error {
        Error::Validation { reason }
            if reason == REVIEW_DRAFT_CHANGED
                || reason.starts_with(store::REVIEW_DRAFT_REVISION_CONFLICT) =>
        {
            rejected(CompanionRejection::StateChanged)
        }
        other => other,
    }
}

fn require_shown_whole(draft: &ReviewDraftDto) -> Result<()> {
    let shown = shown_draft(draft.clone())?;
    if shown.comments.len() < shown.comment_count || shown.comments.iter().any(|held| held.cut) {
        return Err(rejected(CompanionRejection::DraftUnshown));
    }
    Ok(())
}

fn shown_draft(draft: ReviewDraftDto) -> Result<CompanionDraft> {
    let locked = draft.state != OutboxState::Queued;
    let comment_count = draft.comments.len();
    let mut comments = Vec::with_capacity(comment_count);
    for comment in draft.comments {
        let out_of_range = || rejected(CompanionRejection::HostUnavailable);
        let line = u32::try_from(comment.line_end).map_err(|_| out_of_range())?;
        let first = u32::try_from(comment.line_start).map_err(|_| out_of_range())?;
        let cut = !shown_whole(&comment.body);
        comments.push(CompanionDraftComment {
            editable: !locked && !cut,
            outdated: outdated(&comment),
            cut,
            body: bounded_passage(&comment.body, MAX_COMMENT_CHARACTERS),
            anchor: CompanionAnchor {
                path: comment.path,
                old_side: comment.side == DiffSide::Old,
                line,
                start: (first < line).then_some(first),
            },
            id: comment.id,
        });
    }
    Ok(CompanionDraft {
        revision: draft.revision,
        head: draft.head_oid,
        locked,
        comment_count,
        comments: within_budget(comments.into_iter(), MAX_REVIEW_COMMENT_BYTES)?,
    })
}

async fn refresh_comments(environment: &ProviderEnvironment, key: PullRequestSnapshotKey) {
    let refreshed = async {
        let store = environment.store();
        let sources = ProviderSnapshotSources {
            provider: Arc::clone(environment.provider()),
            store: Arc::clone(store),
            app_data_dir: app_data_dir()?,
        };
        let source = sources.source_for(key.clone()).await?;
        refresh_pull_request_threads(store, source.as_ref(), &key, SystemClock.unix_seconds()?)
            .await
    };
    if let Err(error) = refreshed.await {
        tracing::warn!(code = error.code(), "comments were not reloaded after a phone's write");
    }
}

pub(super) async fn provider_repository(
    environment: &ProviderEnvironment,
    source: &RepositorySource,
) -> Result<ProviderRepository> {
    environment.provider().restore_once().await?;
    Ok(cached_repository(environment, source)
        .await?
        .ok_or_else(|| rejected(CompanionRejection::ReviewUnknown))?
        .repository)
}

async fn require_no_unsent_provider_review(
    environment: &ProviderEnvironment,
    repository: &ProviderRepository,
    number: u64,
) -> Result<()> {
    let comments = load_provider_review_comments_impl(
        environment.provider().as_ref(),
        repository.clone(),
        number,
        &|_| Ok(()),
    )
    .await?;
    if comments.pending_review.is_some() {
        return Err(rejected(CompanionRejection::ReviewStarted));
    }
    Ok(())
}

impl CompanionHost {
    async fn provider_of(&self, repository: &RecordId) -> Result<ProviderKind> {
        let store = self.session.store();
        let unknown = || rejected(CompanionRejection::ReviewUnknown);
        let repository =
            store.find_provider_repository(repository.clone()).await?.ok_or_else(unknown)?;
        let account = store
            .find_provider_account(repository.provider_account_id)
            .await?
            .ok_or_else(unknown)?;
        Ok(provider_kind_of(account.provider_kind))
    }

    async fn linked_checkout(&self, repository: &RecordId) -> Result<LinkedCheckout> {
        let scope = self.session.repository_scope();
        let (link, admission) =
            admitted_linked_review_repository(repository, &self.session.store(), &scope)
                .await?
                .ok_or_else(|| rejected(CompanionRejection::ReviewUnknown))?;
        Ok(LinkedCheckout {
            local_repository_id: link.local_repository_id.as_str().to_owned(),
            path: admission.local().to_path_buf(),
        })
    }

    async fn draft_of(&self, repository: &RecordId, number: u64) -> Result<Option<ReviewDraftDto>> {
        let record = self.pull_request(repository, number).await?;
        match record {
            Some(record) => load_review_draft_impl(&self.session.store(), record.id.as_str()).await,
            None => Ok(None),
        }
    }

    pub(super) async fn writing(
        &self,
        repository: &RecordId,
        number: u64,
        writes: bool,
    ) -> Result<CompanionWriting> {
        let draft = match writes {
            true => self.draft_of(repository, number).await?,
            false => None,
        };
        Ok(CompanionWriting {
            comment_now: self.provider_of(repository).await? != ProviderKind::GitLab,
            draft: draft.map(shown_draft).transpose()?,
        })
    }

    async fn held_comments(&self, held: &HeldReview) -> Result<Vec<ProviderReviewComment>> {
        self.session.store().read_pull_request_snapshot_bodies(held.key.clone()).await
    }

    async fn own_comment(&self, held: &HeldReview, id: &str) -> Result<ProviderReviewComment> {
        self.held_comments(held)
            .await?
            .into_iter()
            .find(|comment| comment.node_id.as_deref() == Some(id))
            .ok_or_else(|| rejected(CompanionRejection::StateChanged))
    }

    async fn thread(&self, held: &HeldReview, id: &str) -> Result<Vec<ProviderReviewComment>> {
        let mut comments = self.held_comments(held).await?;
        comments.retain(|comment| comment.thread_id.as_deref() == Some(id));
        if comments.is_empty() {
            return Err(rejected(CompanionRejection::StateChanged));
        }
        comments.sort_by(|left, right| left.created_at.cmp(&right.created_at));
        Ok(comments)
    }

    async fn commented_lines(
        &self,
        held: &HeldReview,
        anchor: CompanionAnchor,
    ) -> Result<DraftLines> {
        let CompanionAnchor { path, old_side, line, start } = anchor;
        if start.is_some_and(|start| start > line) {
            return Err(rejected(CompanionRejection::MalformedRequest));
        }
        let first = start.into_iter().fold(line, u32::min);
        let store = self.session.store();
        let file = complete_file_at_head(&store, held.key.clone(), held.head.clone(), path.clone())
            .await?
            .ok_or_else(|| rejected(CompanionRejection::FilesNotLoaded))?
            .ok_or_else(|| rejected(CompanionRejection::StateChanged))?;
        let shown = parse_provider_patch(file.patch.as_deref())?.iter().any(|hunk| {
            let holds = |wanted: u32| {
                hunk.lines.iter().any(|row| {
                    let number = if old_side { row.old_lineno } else { row.new_lineno };
                    number == Some(wanted)
                })
            };
            holds(first) && holds(line)
        });
        if !shown {
            return Err(rejected(CompanionRejection::MalformedRequest));
        }
        let side = if old_side { DiffSide::Old } else { DiffSide::New };
        Ok(DraftLines { path, side, first, line })
    }

    fn write_to_provider(
        &self,
        held: HeldReview,
        publishes: bool,
        right: Right,
        write: impl FnOnce(ProviderRepository) -> ProviderCommentWrite + Send + 'static,
    ) -> Work {
        let environment = Arc::clone(&self.providers);
        Box::pin(async move {
            let repository = provider_repository(&environment, &held.source).await?;
            if publishes {
                require_no_unsent_provider_review(&environment, &repository, held.number).await?;
            }
            let write = write(repository.clone());
            if matches!(write, ProviderCommentWrite::Resolve(_)) {
                unscheduled(&environment, &repository, held.number, &held.head).await?;
            }
            right.require()?;
            let provider = environment.provider();
            let receipt = write_provider_review_comment_impl(provider.as_ref(), write).await?;
            if !receipt.confirmed {
                return Err(rejected(CompanionRejection::ReviewUnconfirmed));
            }
            refresh_comments(&environment, held.key).await;
            Ok(())
        })
    }

    pub(super) async fn write_review(
        &self,
        write: CompanionReviewWrite,
        right: Right,
    ) -> Result<Work> {
        let CompanionReviewWrite { repository, number, head, write } = write;
        let (source, stored) = self.stored_repository(&repository).await?;
        let (key, held) = self.held_head(&stored, number).await?;
        if held.head_oid != head {
            return Err(rejected(CompanionRejection::StateChanged));
        }
        let held = HeldReview { source, stored, key, number, head };
        let provider = self.provider_of(&held.stored).await?;
        let provider_comments = matches!(
            write,
            CompanionWrite::Reply { .. }
                | CompanionWrite::Resolve { .. }
                | CompanionWrite::Edit { .. }
                | CompanionWrite::Delete { .. }
                | CompanionWrite::Comment { .. }
        );
        if provider_comments && provider == ProviderKind::GitLab {
            return Err(rejected(CompanionRejection::ReviewActionUnavailable));
        }
        match write {
            CompanionWrite::Reply { thread, body } => {
                let body = required(&body)?;
                let comments = self.thread(&held, &thread).await?;
                let root_comment_id = comments
                    .iter()
                    .find(|comment| comment_rights(comment).reply)
                    .and_then(|_| comments.first()?.node_id.clone())
                    .ok_or_else(|| rejected(CompanionRejection::ReviewActionUnavailable))?;
                let (number, expected_head) = (held.number, held.head.clone());
                Ok(self.write_to_provider(held, true, right, move |repository| {
                    ProviderCommentWrite::Reply(ProviderReplyRequest {
                        repository,
                        number,
                        thread_id: thread,
                        root_comment_id,
                        body,
                        expected_head,
                    })
                }))
            }
            CompanionWrite::Resolve { thread, resolved } => {
                let comments = self.thread(&held, &thread).await?;
                if !comments.iter().any(|comment| comment_rights(comment).resolve) {
                    return Err(rejected(CompanionRejection::ReviewActionUnavailable));
                }
                let number = held.number;
                Ok(self.write_to_provider(held, false, right, move |repository| {
                    ProviderCommentWrite::Resolve(ProviderResolveThreadRequest {
                        repository,
                        number,
                        thread_id: thread,
                        resolved,
                    })
                }))
            }
            CompanionWrite::Edit { comment, body } => {
                let body = required(&body)?;
                if !comment_rights(&self.own_comment(&held, &comment).await?).edit {
                    return Err(rejected(CompanionRejection::CommentNotYours));
                }
                let number = held.number;
                Ok(self.write_to_provider(held, false, right, move |repository| {
                    ProviderCommentWrite::Edit(ProviderEditCommentRequest {
                        repository,
                        number,
                        kind: ProviderCommentKind::ReviewThreadComment,
                        comment_id: comment,
                        body,
                    })
                }))
            }
            CompanionWrite::Delete { comment } => {
                if !comment_rights(&self.own_comment(&held, &comment).await?).delete {
                    return Err(rejected(CompanionRejection::CommentNotYours));
                }
                let number = held.number;
                Ok(self.write_to_provider(held, false, right, move |repository| {
                    ProviderCommentWrite::Delete(ProviderDeleteCommentRequest {
                        repository,
                        number,
                        kind: ProviderCommentKind::ReviewThreadComment,
                        comment_id: comment,
                    })
                }))
            }
            CompanionWrite::Comment { anchor, body } => {
                let body = required(&body)?;
                let lines = self.commented_lines(&held, anchor).await?;
                let (number, expected_head) = (held.number, held.head.clone());
                Ok(self.write_to_provider(held, true, right, move |repository| {
                    let start_line = (lines.first < lines.line).then_some(u64::from(lines.first));
                    ProviderCommentWrite::NewThread(ProviderNewThreadRequest {
                        repository,
                        number,
                        expected_head,
                        path: lines.path,
                        anchor: ProviderThreadAnchor::Line {
                            side: lines.side,
                            line: u64::from(lines.line),
                            start_line,
                            start_side: start_line.map(|_| lines.side),
                        },
                        body,
                    })
                }))
            }
            CompanionWrite::AddDraft { anchor, body } => {
                let body = required(&body)?;
                refuse_quick_action(provider, &body)?;
                let lines = self.commented_lines(&held, anchor).await?;
                if let Some(draft) = self.draft_of(&held.stored, held.number).await? {
                    editable(&draft)?;
                    if draft.head_oid != held.head {
                        return Err(rejected(CompanionRejection::DraftOutdated));
                    }
                }
                self.change_draft(held, DraftChange::Add(lines, body), right).await
            }
            CompanionWrite::EditDraft { comment, body, revision } => {
                let body = required(&body)?;
                refuse_quick_action(provider, &body)?;
                let draft = self
                    .draft_of(&held.stored, held.number)
                    .await?
                    .ok_or_else(|| rejected(CompanionRejection::StateChanged))?;
                draft_holds(&draft, &comment)?;
                if draft.head_oid != held.head {
                    return Err(rejected(CompanionRejection::DraftOutdated));
                }
                let change = DraftChange::Replace { id: comment, body, revision: Some(revision) };
                self.change_draft(held, change, right).await
            }
            CompanionWrite::RemoveDraft { comment, revision } => {
                let draft = self
                    .draft_of(&held.stored, held.number)
                    .await?
                    .ok_or_else(|| rejected(CompanionRejection::StateChanged))?;
                let comment = draft_holds(&draft, &comment)?.to_owned();
                if draft.revision != revision {
                    return Err(rejected(CompanionRejection::StateChanged));
                }
                let store = self.session.store();
                Ok(Box::pin(async move {
                    right.require()?;
                    let pull_request = draft.pull_request_id;
                    remove_review_draft_comment_impl(
                        &store,
                        &SystemClock,
                        &pull_request,
                        &comment,
                        &revision,
                    )
                    .await
                    .map_err(draft_changed)
                }))
            }
            CompanionWrite::Submit { verdict, body, revision, merge_shown } => {
                let phone = store::companion_device(&right.store, &right.device)?
                    .ok_or_else(|| rejected(CompanionRejection::NotPaired))?;
                let writes = phone.capabilities.contains(&CompanionCapability::WriteReviews);
                let draft = self.shown_to_submit(&held, revision, writes).await?;
                let decision = Decision { verdict, body: written(&body)?, merge_shown };
                self.submit_verdict(held, decision, draft, right).await
            }
        }
    }

    async fn change_draft(
        &self,
        held: HeldReview,
        change: DraftChange,
        right: Right,
    ) -> Result<Work> {
        let store = self.session.store();
        let checkout = self.linked_checkout(&held.stored).await?;
        let record = self
            .pull_request(&held.stored, held.number)
            .await?
            .ok_or_else(|| rejected(CompanionRejection::ReviewUnknown))?;
        let manifest = store
            .read_pull_request_snapshot(held.key.clone())
            .await?
            .ok_or_else(|| rejected(CompanionRejection::ReviewUnknown))?;
        let kind = self.provider_of(&held.stored).await?;
        let repo_path = checkout
            .path
            .to_str()
            .ok_or_else(|| rejected(CompanionRejection::HostUnavailable))?
            .to_owned();
        let place = DraftPlace {
            pull_request_id: record.id.as_str().to_owned(),
            local_repository_id: checkout.local_repository_id,
            repo_path,
            base_oid: manifest
                .base_oid
                .or_else(|| record.base_oid.map(|oid| oid.as_str().to_owned())),
            head_oid: held.head,
            anchor_base: AnchorBase::Draft,
        };
        let session = Arc::clone(&self.session);
        let number = held.number;
        Ok(Box::pin(async move {
            if matches!(change, DraftChange::Add(..)) {
                let provider = std::future::ready(Ok(kind));
                let fetched = ensure_pull_request_head(
                    &session,
                    checkout.path,
                    number,
                    place.head_oid.clone(),
                    provider,
                )
                .await;
                if let Err(error) = fetched {
                    tracing::warn!(code = error.code(), "a commented commit was not fetched");
                    return Err(rejected(CompanionRejection::CommitsMissing));
                }
            }
            right.require()?;
            change_review_draft_impl(&store, &SystemClock, place, change).await.map(drop).map_err(
                |error| match error {
                    Error::RevisionNotFound { .. } => rejected(CompanionRejection::CommitsMissing),
                    other => draft_changed(other),
                },
            )
        }))
    }

    async fn shown_to_submit(
        &self,
        held: &HeldReview,
        revision: Option<String>,
        writes: bool,
    ) -> Result<Option<ReviewDraftDto>> {
        let changed = || rejected(CompanionRejection::StateChanged);
        let Some(draft) = self.draft_of(&held.stored, held.number).await? else {
            return match revision {
                None => Ok(None),
                Some(_) => Err(changed()),
            };
        };
        if draft.comments.is_empty() {
            editable(&draft)?;
            return match revision {
                Some(seen) if seen != draft.revision => Err(changed()),
                _ => Ok(None),
            };
        }
        if !writes {
            return Err(rejected(CompanionRejection::CapabilityMissing));
        }
        if revision.as_deref() != Some(draft.revision.as_str()) {
            return Err(changed());
        }
        editable(&draft)?;
        if draft.head_oid != held.head || draft.comments.iter().any(outdated) {
            return Err(rejected(CompanionRejection::DraftOutdated));
        }
        require_shown_whole(&draft)?;
        Ok(Some(draft))
    }

    async fn submit_verdict(
        &self,
        held: HeldReview,
        decision: Decision,
        draft: Option<ReviewDraftDto>,
        right: Right,
    ) -> Result<Work> {
        let Decision { verdict, body, merge_shown } = decision;
        let draft = draft.filter(|draft| !draft.comments.is_empty());
        if verdict == CompanionVerdict::Comment && draft.is_none() && body.trim().is_empty() {
            return Err(rejected(CompanionRejection::MalformedRequest));
        }
        let store = self.session.store();
        if verdict == CompanionVerdict::Approve
            && complete_files_at_head(&store, held.key.clone(), held.head.clone()).await?.is_none()
        {
            return Err(rejected(CompanionRejection::FilesNotLoaded));
        }
        let path = match &draft {
            Some(_) => Some(self.linked_checkout(&held.stored).await?.path),
            None => None,
        };
        let comments = draft.as_ref().map(|_| Right {
            store: Arc::clone(&right.store),
            device: right.device.clone(),
            capability: CompanionCapability::WriteReviews,
        });
        if let Some(comments) = &comments {
            comments.require()?;
        }
        let merge_right = Right {
            store: Arc::clone(&right.store),
            device: right.device.clone(),
            capability: CompanionCapability::MergePullRequests,
        };
        let environment = Arc::clone(&self.providers);
        let session = Arc::clone(&self.session);
        Ok(Box::pin(async move {
            let (number, head) = (held.number, held.head);
            let repository = provider_repository(&environment, &held.source).await?;
            let mut texts = vec![body.as_str()];
            let comment_texts = draft.iter().flat_map(|draft| &draft.comments);
            texts.extend(comment_texts.map(|comment| comment.body.as_str()));
            let unavailable = CompanionRejection::ReviewActionUnavailable;
            sendable(&environment, &repository.connection_id, &texts, unavailable).await?;
            let provider = environment.provider();
            let (action, stored_verdict) = match verdict {
                CompanionVerdict::Comment => {
                    (ProviderReviewAction::Comment, ReviewDraftVerdictDto::Commented)
                }
                CompanionVerdict::Approve => {
                    (ProviderReviewAction::Approve, ReviewDraftVerdictDto::Approved)
                }
                CompanionVerdict::RequestChanges => {
                    (ProviderReviewAction::RequestChanges, ReviewDraftVerdictDto::ChangesRequested)
                }
            };
            let (current, ()) = tokio::try_join!(
                get_provider_review_overview_impl(provider.as_ref(), repository.clone(), number),
                require_no_unsent_provider_review(&environment, &repository, number),
            )?;
            if current.request.head_oid != head {
                return Err(rejected(CompanionRejection::StateChanged));
            }
            if !current.actions.contains(&action) {
                return Err(rejected(CompanionRejection::ReviewActionUnavailable));
            }
            let merges = action == ProviderReviewAction::Approve
                && change_standing_on_provider(provider.as_ref(), repository.clone(), number)
                    .await?
                    .auto_merge;
            if merges {
                if !merge_shown {
                    return Err(rejected(CompanionRejection::AutoMergeOn));
                }
                merge_right.require()?;
            }
            let admit = move || {
                if let Some(comments) = &comments {
                    comments.require()?;
                }
                if merges {
                    merge_right.require()?;
                }
                right.require().map(drop)
            };
            let confirmed = match (draft, path) {
                (Some(draft), Some(path)) => {
                    let submission = DraftSubmission {
                        path,
                        draft,
                        verdict: stored_verdict,
                        body,
                        repository,
                        number,
                        on_file: Vec::new(),
                    };
                    submit_review_draft_for_checkout(
                        &session,
                        Arc::clone(environment.store()),
                        Arc::clone(provider),
                        submission,
                        admit,
                    )
                    .await
                    .map_err(draft_changed)?
                }
                _ => {
                    let submit = ProviderReviewSubmit {
                        repository,
                        number,
                        expected_head: head,
                        action,
                        body,
                    };
                    admit()?;
                    submit_provider_review_impl(provider.as_ref(), submit).await?.confirmed
                }
            };
            if !confirmed {
                return Err(rejected(CompanionRejection::ReviewUnconfirmed));
            }
            refresh_comments(&environment, held.key).await;
            Ok(())
        }))
    }
}
