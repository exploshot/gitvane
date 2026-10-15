use std::collections::{BTreeSet, VecDeque};

use futures_util::stream::{self, StreamExt};
use reqwest::StatusCode;
use serde_json::Value;
use shared_errors::{Error, Result};

use crate::contract::{
    dto::ChangedFile,
    identity::{AccountScope, ProviderKind, RemoteRepositoryId, RepositoryIdentity},
};
use crate::github::{GithubAdapter, borrow_path, page_query, positive_number};
use crate::gitlab::GitlabAdapter;
use crate::transport::pagination::{DEFAULT_PAGE_SIZE, PageCursor};
use crate::{github, gitlab, wire};

pub const MAX_REVIEW_CAPTURE_INVENTORY_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_GITLAB_REVIEW_VERSION_PAGES: usize = 4;
pub const GITHUB_REVIEW_FILES_PAGE_CEILING: usize = 3_000;
pub const GITHUB_REVIEW_CAPTURE_PAGE_CONCURRENCY: usize = 4;
pub const GITHUB_REVIEW_CAPTURE_CONCURRENT_PAGE_THRESHOLD: usize = 20;
pub const GITHUB_CHANGE_REQUEST_HEAD_REF_PREFIX: &str = "refs/pull/";
pub const GITLAB_CHANGE_REQUEST_HEAD_REF_PREFIX: &str = "refs/merge-requests/";
pub const CHANGE_REQUEST_HEAD_REF_SUFFIX: &str = "/head";

pub fn change_request_head_ref(kind: ProviderKind, number: u64) -> String {
    let prefix = match kind {
        ProviderKind::GitHub => GITHUB_CHANGE_REQUEST_HEAD_REF_PREFIX,
        ProviderKind::GitLab => GITLAB_CHANGE_REQUEST_HEAD_REF_PREFIX,
    };
    format!("{prefix}{number}{CHANGE_REQUEST_HEAD_REF_SUFFIX}")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewCaptureIdentity {
    pub provider_kind: ProviderKind,
    pub account_scope: AccountScope,
    pub target_repository_id: RemoteRepositoryId,
    pub change_request_id: String,
    pub number: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewCaptureTuple {
    pub target_repository_id: RemoteRepositoryId,
    pub target_ref: String,
    pub target_tip: String,
    pub head_oid: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewComparisonBaseSource {
    GithubPinnedCompare,
    GitlabDiffRefs,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewComparisonCandidate {
    pub oid: String,
    pub source: ReviewComparisonBaseSource,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewSelectedVersion {
    pub id: u64,
    pub change_request_id: String,
    pub base_oid: String,
    pub head_oid: String,
    pub target_tip: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewInventoryCompleteness {
    Complete,
    Truncated(ReviewInventoryTruncation),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewInventoryTruncation {
    ProviderTruncated,
    LocalInventorySelected,
    ProtocolBytesExceeded,
    RepeatedCursor,
    ExpectedCountMismatch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewPatchCoverage {
    Complete,
    Empty,
    ProviderOmitted,
    ProviderCollapsed,
    ProviderTooLarge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewPatchProvenance {
    GithubFiles,
    GitlabDiffs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewInventoryCountProvenance {
    GithubPullChangedFiles,
    GitlabMergeRequestAndVersion,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedReviewFile {
    pub collector_id: String,
    pub file: ChangedFile,
    pub coverage: ReviewPatchCoverage,
    pub patch_provenance: ReviewPatchProvenance,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewInventoryProvenance {
    pub expected_file_count: usize,
    pub expected_file_count_provenance: ReviewInventoryCountProvenance,
    pub observed_file_count: usize,
    pub page_count: usize,
    pub terminal_page_observed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderReviewCapture {
    pub identity: ReviewCaptureIdentity,
    pub before: ReviewCaptureTuple,
    pub after: ReviewCaptureTuple,
    pub comparison_candidate: ReviewComparisonCandidate,
    pub selected_version: Option<ReviewSelectedVersion>,
    pub inventory_completeness: ReviewInventoryCompleteness,
    pub inventory_provenance: ReviewInventoryProvenance,
    pub files: Vec<CapturedReviewFile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewCaptureRefusal {
    CandidateBaseUnavailable,
    GitlabDiffBaseUnavailable,
    ChangedDuringCapture { before: ReviewCaptureTuple, after: ReviewCaptureTuple },
    DuplicatePath { path: String },
    InventoryTruncated(ReviewInventoryTruncation),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewCaptureOutcome {
    Captured(Box<ProviderReviewCapture>),
    Refused(ReviewCaptureRefusal),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ExpectedInventory {
    Exact(usize),
    Truncated,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CaptureStart {
    identity: ReviewCaptureIdentity,
    tuple: ReviewCaptureTuple,
    expected_inventory: ExpectedInventory,
    comparison_candidate: Option<ReviewComparisonCandidate>,
    selected_version: Option<ReviewSelectedVersion>,
}

impl GithubAdapter {
    pub async fn capture_review_inventory(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<ReviewCaptureOutcome> {
        self.capture_review_inventory_with_local(repository, number, false).await
    }

    pub async fn capture_review_inventory_with_local(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        local_inventory: bool,
    ) -> Result<ReviewCaptureOutcome> {
        let repository_path = self.repository_path(repository).await?;
        let opening =
            github_start_without_compare(self, &repository_path, repository, number).await?;
        let before = github_comparison_candidate(self, repository, opening).await?;
        let Some(comparison_candidate) = before.comparison_candidate.clone() else {
            return Ok(ReviewCaptureOutcome::Refused(
                ReviewCaptureRefusal::CandidateBaseUnavailable,
            ));
        };
        if local_inventory {
            return github_truncated_capture(
                self,
                &repository_path,
                repository,
                number,
                before,
                comparison_candidate,
                ReviewInventoryTruncation::LocalInventorySelected,
            )
            .await;
        }
        let ExpectedInventory::Exact(expected_file_count) = before.expected_inventory else {
            return github_truncated_capture(
                self,
                &repository_path,
                repository,
                number,
                before,
                comparison_candidate,
                ReviewInventoryTruncation::ProviderTruncated,
            )
            .await;
        };
        if expected_file_count > GITHUB_REVIEW_FILES_PAGE_CEILING {
            return github_truncated_capture(
                self,
                &repository_path,
                repository,
                number,
                before,
                comparison_candidate,
                ReviewInventoryTruncation::ProviderTruncated,
            )
            .await;
        }
        let collected =
            collect_github_files(self, &repository_path, number, expected_file_count).await?;
        let after =
            github_start_without_compare(self, &repository_path, repository, number).await?;
        if !same_acquisition(&before, &after) {
            return Ok(ReviewCaptureOutcome::Refused(ReviewCaptureRefusal::ChangedDuringCapture {
                before: before.tuple,
                after: after.tuple,
            }));
        }
        Ok(capture_outcome(before, after.tuple, comparison_candidate, collected))
    }
}

impl GitlabAdapter {
    pub async fn capture_review_inventory(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<ReviewCaptureOutcome> {
        self.capture_review_inventory_with_local(repository, number, false).await
    }

    pub async fn capture_review_inventory_with_local(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        local_inventory: bool,
    ) -> Result<ReviewCaptureOutcome> {
        let before = gitlab_start(self, repository, number).await?;
        let Some(comparison_candidate) = before.comparison_candidate.clone() else {
            return Ok(ReviewCaptureOutcome::Refused(
                ReviewCaptureRefusal::GitlabDiffBaseUnavailable,
            ));
        };
        if local_inventory {
            let after = gitlab_start(self, repository, number).await?;
            if !same_acquisition(&before, &after) {
                return Ok(ReviewCaptureOutcome::Refused(
                    ReviewCaptureRefusal::ChangedDuringCapture {
                        before: before.tuple,
                        after: after.tuple,
                    },
                ));
            }
            return Ok(truncated_capture(
                before,
                after.tuple,
                comparison_candidate,
                ReviewInventoryCountProvenance::GitlabMergeRequestAndVersion,
                ReviewInventoryTruncation::LocalInventorySelected,
            ));
        }
        let ExpectedInventory::Exact(expected_file_count) = before.expected_inventory else {
            let after = gitlab_start(self, repository, number).await?;
            if !same_acquisition(&before, &after) {
                return Ok(ReviewCaptureOutcome::Refused(
                    ReviewCaptureRefusal::ChangedDuringCapture {
                        before: before.tuple,
                        after: after.tuple,
                    },
                ));
            }
            return Ok(truncated_capture(
                before,
                after.tuple,
                comparison_candidate,
                ReviewInventoryCountProvenance::GitlabMergeRequestAndVersion,
                ReviewInventoryTruncation::ProviderTruncated,
            ));
        };
        let selected_version = before.selected_version.as_ref().ok_or_else(|| {
            Error::Validation { reason: "gitlab review version is unavailable".to_owned() }
        })?;
        let collected =
            collect_gitlab_files(self, repository, number, expected_file_count, selected_version)
                .await?;
        let after = gitlab_start(self, repository, number).await?;
        if !same_acquisition(&before, &after) {
            return Ok(ReviewCaptureOutcome::Refused(ReviewCaptureRefusal::ChangedDuringCapture {
                before: before.tuple,
                after: after.tuple,
            }));
        }
        Ok(capture_outcome(before, after.tuple, comparison_candidate, collected))
    }
}

fn same_acquisition(before: &CaptureStart, after: &CaptureStart) -> bool {
    before.identity == after.identity
        && before.tuple == after.tuple
        && before.expected_inventory == after.expected_inventory
        && before.selected_version == after.selected_version
}

fn capture_outcome(
    before: CaptureStart,
    after: ReviewCaptureTuple,
    comparison_candidate: ReviewComparisonCandidate,
    collected: CollectedFiles,
) -> ReviewCaptureOutcome {
    match collected.refusal {
        Some(ReviewCaptureRefusal::InventoryTruncated(truncation)) => {
            ReviewCaptureOutcome::Captured(Box::new(ProviderReviewCapture {
                identity: before.identity,
                before: before.tuple,
                after,
                comparison_candidate,
                selected_version: before.selected_version,
                inventory_completeness: ReviewInventoryCompleteness::Truncated(truncation),
                inventory_provenance: collected.provenance,
                files: collected.files,
            }))
        }
        Some(refusal) => ReviewCaptureOutcome::Refused(refusal),
        None => ReviewCaptureOutcome::Captured(Box::new(ProviderReviewCapture {
            identity: before.identity,
            before: before.tuple,
            after,
            comparison_candidate,
            selected_version: before.selected_version,
            inventory_completeness: ReviewInventoryCompleteness::Complete,
            inventory_provenance: collected.provenance,
            files: collected.files,
        })),
    }
}

async fn github_truncated_capture(
    adapter: &GithubAdapter,
    repository_path: &[String],
    repository: &RepositoryIdentity,
    number: u64,
    before: CaptureStart,
    comparison_candidate: ReviewComparisonCandidate,
    truncation: ReviewInventoryTruncation,
) -> Result<ReviewCaptureOutcome> {
    let after = github_start_without_compare(adapter, repository_path, repository, number).await?;
    if !same_acquisition(&before, &after) {
        return Ok(ReviewCaptureOutcome::Refused(ReviewCaptureRefusal::ChangedDuringCapture {
            before: before.tuple,
            after: after.tuple,
        }));
    }
    Ok(truncated_capture(
        before,
        after.tuple,
        comparison_candidate,
        ReviewInventoryCountProvenance::GithubPullChangedFiles,
        truncation,
    ))
}

fn truncated_capture(
    before: CaptureStart,
    after: ReviewCaptureTuple,
    comparison_candidate: ReviewComparisonCandidate,
    expected_file_count_provenance: ReviewInventoryCountProvenance,
    truncation: ReviewInventoryTruncation,
) -> ReviewCaptureOutcome {
    let expected_file_count = match before.expected_inventory {
        ExpectedInventory::Exact(count) => count,
        ExpectedInventory::Truncated => 0,
    };
    ReviewCaptureOutcome::Captured(Box::new(ProviderReviewCapture {
        identity: before.identity,
        before: before.tuple,
        after,
        comparison_candidate,
        selected_version: before.selected_version,
        inventory_completeness: ReviewInventoryCompleteness::Truncated(truncation),
        inventory_provenance: ReviewInventoryProvenance {
            expected_file_count,
            expected_file_count_provenance,
            observed_file_count: 0,
            page_count: 0,
            terminal_page_observed: false,
        },
        files: Vec::new(),
    }))
}

struct CollectedFiles {
    files: Vec<CapturedReviewFile>,
    provenance: ReviewInventoryProvenance,
    refusal: Option<ReviewCaptureRefusal>,
}

async fn github_comparison_candidate(
    adapter: &GithubAdapter,
    repository: &RepositoryIdentity,
    start: CaptureStart,
) -> Result<CaptureStart> {
    let (owner, name) = repository.locator().require_flat()?;
    let comparison = format!("{}...{}", start.tuple.target_tip, start.tuple.head_oid);
    let path = ["repos", owner, name, "compare", comparison.as_str()];
    let comparison_candidate = match adapter.client().get(&path).await {
        Ok(value) => Some(ReviewComparisonCandidate {
            oid: wire::commit_oid_field(wire::object(&value, "merge_base_commit")?, "sha")?,
            source: ReviewComparisonBaseSource::GithubPinnedCompare,
        }),
        Err(Error::ProviderResponse { status_code, .. })
            if status_code == StatusCode::NOT_FOUND.as_u16()
                || status_code == StatusCode::UNPROCESSABLE_ENTITY.as_u16() =>
        {
            None
        }
        Err(error) => return Err(error),
    };
    Ok(CaptureStart { comparison_candidate, ..start })
}

async fn github_start_without_compare(
    adapter: &GithubAdapter,
    repository_path: &[String],
    repository: &RepositoryIdentity,
    number: u64,
) -> Result<CaptureStart> {
    let mut path = repository_path.to_vec();
    path.extend(["pulls".into(), positive_number(number)?]);
    let value = adapter.client().get(&borrow_path(&path)).await?;
    let change =
        github::parse_change_request(&value, adapter.scope().instance(), repository.remote_id())?;
    if change.number != number {
        return Err(Error::Validation { reason: "github pull request number changed".to_owned() });
    }
    let expected_file_count = checked_expected_count(wire::count(&value, "changed_files")?)?;
    let tuple = ReviewCaptureTuple {
        target_repository_id: repository.remote_id().clone(),
        target_ref: change.target.ref_name,
        target_tip: change.target.commit_oid.ok_or_else(|| Error::Validation {
            reason: "github review target tip is unavailable".to_owned(),
        })?,
        head_oid: change.head_oid,
    };
    Ok(CaptureStart {
        identity: ReviewCaptureIdentity {
            provider_kind: ProviderKind::GitHub,
            account_scope: adapter.scope().clone(),
            target_repository_id: repository.remote_id().clone(),
            change_request_id: change.id,
            number,
        },
        tuple,
        expected_inventory: ExpectedInventory::Exact(expected_file_count),
        comparison_candidate: None,
        selected_version: None,
    })
}

async fn gitlab_start(
    adapter: &GitlabAdapter,
    repository: &RepositoryIdentity,
    number: u64,
) -> Result<CaptureStart> {
    let mut path = adapter.repository_path(repository)?;
    path.extend(["merge_requests".into(), positive_number(number)?]);
    let value = adapter.client().get(&borrow_path(&path)).await?;
    let change = gitlab::parse_change_request(&value, adapter.scope().instance(), repository)?;
    if change.number != number {
        return Err(Error::Validation { reason: "gitlab merge request number changed".to_owned() });
    }
    let declared_count = gitlab_expected_inventory(&value)?;
    let diff_refs = wire::optional_object(&value, "diff_refs")?.ok_or_else(|| {
        Error::Validation { reason: "gitlab diff_refs are unavailable".to_owned() }
    })?;
    let version_head = wire::optional_commit_oid(diff_refs, "head_sha")?.ok_or_else(|| {
        Error::Validation { reason: "gitlab diff_refs.head_sha is unavailable".to_owned() }
    })?;
    let base = wire::optional_commit_oid(diff_refs, "base_sha")?.ok_or_else(|| {
        Error::Validation { reason: "gitlab diff_refs.base_sha is unavailable".to_owned() }
    })?;
    let version_target_tip =
        wire::optional_commit_oid(diff_refs, "start_sha")?.ok_or_else(|| Error::Validation {
            reason: "gitlab diff_refs.start_sha is unavailable".to_owned(),
        })?;
    if version_head != change.head_oid {
        return Err(Error::Validation { reason: "gitlab diff_refs.head_sha changed".to_owned() });
    }
    let target_branch_tip =
        gitlab_target_branch_tip(adapter, repository, &change.target.ref_name).await?;
    let selected_version = gitlab_selected_version(
        adapter,
        repository,
        number,
        &base,
        &version_head,
        &version_target_tip,
        &change.id,
    )
    .await?;
    let expected_inventory = match (&declared_count, selected_version.1) {
        (ExpectedInventory::Exact(declared), Some(selected)) if *declared == selected => {
            ExpectedInventory::Exact(*declared)
        }
        (ExpectedInventory::Truncated, _) | (_, None) => ExpectedInventory::Truncated,
        (ExpectedInventory::Exact(_), Some(_)) => {
            return Err(Error::Validation {
                reason: "gitlab version file count differs from merge request".to_owned(),
            });
        }
    };
    let comparison_candidate = Some(ReviewComparisonCandidate {
        oid: base.clone(),
        source: ReviewComparisonBaseSource::GitlabDiffRefs,
    });
    Ok(CaptureStart {
        identity: ReviewCaptureIdentity {
            provider_kind: ProviderKind::GitLab,
            account_scope: adapter.scope().clone(),
            target_repository_id: repository.remote_id().clone(),
            change_request_id: change.id,
            number,
        },
        tuple: ReviewCaptureTuple {
            target_repository_id: repository.remote_id().clone(),
            target_ref: change.target.ref_name,
            target_tip: target_branch_tip.clone(),
            head_oid: change.head_oid,
        },
        expected_inventory,
        comparison_candidate,
        selected_version: selected_version.0,
    })
}

fn checked_expected_count(raw: u64) -> Result<usize> {
    usize::try_from(raw).map_err(|_| Error::Validation {
        reason: "provider review file count is outside supported bounds".to_owned(),
    })
}

fn gitlab_expected_inventory(value: &Value) -> Result<ExpectedInventory> {
    if wire::optional_flag(value, "overflow")? == Some(true) {
        return Ok(ExpectedInventory::Truncated);
    }
    match gitlab::parse_changes_count(value)? {
        Some(count) => checked_expected_count(count).map(ExpectedInventory::Exact),
        None => Ok(ExpectedInventory::Truncated),
    }
}

async fn gitlab_target_branch_tip(
    adapter: &GitlabAdapter,
    repository: &RepositoryIdentity,
    target_ref: &str,
) -> Result<String> {
    let mut path = adapter.repository_path(repository)?;
    path.extend(["repository".into(), "branches".into(), target_ref.to_owned()]);
    let value = adapter.client().get(&borrow_path(&path)).await?;
    wire::commit_oid_field(wire::object(&value, "commit")?, "id")
}

async fn gitlab_selected_version(
    adapter: &GitlabAdapter,
    repository: &RepositoryIdentity,
    number: u64,
    base_oid: &str,
    head_oid: &str,
    target_tip: &str,
    change_request_id: &str,
) -> Result<(Option<ReviewSelectedVersion>, Option<usize>)> {
    let mut path = adapter.repository_path(repository)?;
    path.extend(["merge_requests".into(), positive_number(number)?, "versions".into()]);
    let mut cursor = PageCursor::First;
    let mut cursors = BTreeSet::new();
    let mut pages = 0usize;
    let mut selected = None;
    loop {
        let page = adapter.client().page(&borrow_path(&path), &page_query(), cursor).await?;
        pages = pages.checked_add(1).ok_or_else(|| Error::Validation {
            reason: "gitlab version page count overflowed".to_owned(),
        })?;
        for value in &page.items {
            let version = gitlab_version_from_value(value)?;
            if version.base_oid.as_str() == base_oid
                && version.head_oid.as_str() == head_oid
                && version.target_tip.as_str() == target_tip
            {
                if version.change_request_id != change_request_id {
                    return Err(Error::Validation {
                        reason: "gitlab diff version belongs to another merge request".to_owned(),
                    });
                }
                if selected.is_some() {
                    return Err(Error::Validation {
                        reason: "gitlab diff version selection is ambiguous".to_owned(),
                    });
                }
                let state = wire::text(value, "state")?;
                let real_size = wire::text(value, "real_size")?;
                if state != "collected" {
                    return Ok((None, None));
                }
                let count = real_size.parse::<u64>().map_err(|_| Error::Validation {
                    reason: "gitlab diff version real_size is invalid".to_owned(),
                })?;
                selected = Some((version, checked_expected_count(count)?));
            }
        }
        match page.cursor() {
            Some(next) => {
                let key = match &next {
                    PageCursor::First => "first".to_owned(),
                    PageCursor::Next(url) => url.as_str().to_owned(),
                    PageCursor::Walk { url, .. } => url.as_str().to_owned(),
                };
                if !cursors.insert(key) {
                    return Ok((None, None));
                }
                if pages >= MAX_GITLAB_REVIEW_VERSION_PAGES {
                    return Ok((None, None));
                }
                cursor = next;
            }
            None => {
                return Ok(match selected {
                    Some((version, count)) => (Some(version), Some(count)),
                    None => (None, None),
                });
            }
        }
    }
}

fn gitlab_version_from_value(value: &Value) -> Result<ReviewSelectedVersion> {
    Ok(ReviewSelectedVersion {
        id: wire::count(value, "id")?,
        change_request_id: wire::count(value, "merge_request_id")?.to_string(),
        base_oid: wire::commit_oid_field(value, "base_commit_sha")?,
        head_oid: wire::commit_oid_field(value, "head_commit_sha")?,
        target_tip: wire::commit_oid_field(value, "start_commit_sha")?,
    })
}

async fn collect_github_files(
    adapter: &GithubAdapter,
    repository_path: &[String],
    number: u64,
    expected_file_count: usize,
) -> Result<CollectedFiles> {
    let mut path = repository_path.to_vec();
    path.extend(["pulls".into(), positive_number(number)?, "files".into()]);
    let page_count = expected_file_count.div_ceil(DEFAULT_PAGE_SIZE as usize);
    if page_count > GITHUB_REVIEW_CAPTURE_CONCURRENT_PAGE_THRESHOLD {
        let first =
            adapter.client().page(&borrow_path(&path), &page_query(), PageCursor::First).await?;
        let mut pages = VecDeque::from([first]);
        if pages.front().and_then(|page| page.next.as_ref()).is_some() {
            let remaining = stream::iter(2..=page_count)
                .map(|number| {
                    let path = &path;
                    async move {
                        let mut query = page_query();
                        query.push(("page", number.to_string()));
                        let url = adapter
                            .scope()
                            .instance()
                            .origin()
                            .resolve(&borrow_path(path), &query)?;
                        adapter
                            .client()
                            .page(&borrow_path(path), &page_query(), PageCursor::Next(url))
                            .await
                    }
                })
                .buffered(GITHUB_REVIEW_CAPTURE_PAGE_CONCURRENCY)
                .collect::<Vec<_>>()
                .await;
            for page in remaining {
                pages.push_back(page?);
            }
        }
        return collect_pages(
            move |_| {
                std::future::ready(pages.pop_front().ok_or_else(|| Error::Validation {
                    reason:
                        "provider review inventory ended before its declared file count".to_owned(),
                }))
            },
            expected_file_count,
            ReviewInventoryCountProvenance::GithubPullChangedFiles,
            ReviewPatchProvenance::GithubFiles,
            parse_github_file,
        )
        .await;
    }
    collect_pages(
        |cursor| async { adapter.client().page(&borrow_path(&path), &page_query(), cursor).await },
        expected_file_count,
        ReviewInventoryCountProvenance::GithubPullChangedFiles,
        ReviewPatchProvenance::GithubFiles,
        parse_github_file,
    )
    .await
}

async fn collect_gitlab_files(
    adapter: &GitlabAdapter,
    repository: &RepositoryIdentity,
    number: u64,
    expected_file_count: usize,
    selected_version: &ReviewSelectedVersion,
) -> Result<CollectedFiles> {
    let mut path = adapter.repository_path(repository)?;
    let number = positive_number(number)?;
    path.extend([
        "merge_requests".into(),
        number,
        "versions".into(),
        selected_version.id.to_string(),
    ]);
    let value = adapter
        .client()
        .get_with_query(&borrow_path(&path), &[("unidiff", "false".to_owned())])
        .await?;
    let returned = gitlab_version_from_value(&value)?;
    if &returned != selected_version {
        return Err(Error::Validation { reason: "gitlab selected version changed".to_owned() });
    }
    if wire::optional_flag(&value, "overflow")? == Some(true) {
        return Ok(refused_collection(
            Vec::new(),
            expected_file_count,
            ReviewInventoryCountProvenance::GitlabMergeRequestAndVersion,
            1,
            ReviewCaptureRefusal::InventoryTruncated(ReviewInventoryTruncation::ProviderTruncated),
        ));
    }
    let items = gitlab_version_diffs(&value)?;
    collect_version_files(
        items,
        expected_file_count,
        ReviewInventoryCountProvenance::GitlabMergeRequestAndVersion,
    )
}

fn gitlab_version_diffs(value: &Value) -> Result<&Vec<Value>> {
    let diffs = value.get("diffs").and_then(Value::as_array).ok_or_else(|| Error::Validation {
        reason: "gitlab selected version diffs are unavailable".to_owned(),
    })?;
    Ok(diffs)
}

fn collect_version_files(
    items: &Vec<Value>,
    expected_file_count: usize,
    expected_file_count_provenance: ReviewInventoryCountProvenance,
) -> Result<CollectedFiles> {
    let mut paths = BTreeSet::new();
    let mut inventory_bytes = 0usize;
    let mut files = Vec::new();
    for value in items {
        let (file, coverage) = parse_gitlab_file(value)?;
        if !paths.insert(file.path.clone()) {
            return Ok(refused_collection(
                files,
                expected_file_count,
                expected_file_count_provenance,
                1,
                ReviewCaptureRefusal::DuplicatePath { path: file.path },
            ));
        }
        let collector_id = format!("{}:{}", files.len(), file.path);
        let Some(next_bytes) =
            capture_inventory_bytes(inventory_bytes, value, &file, &collector_id)
        else {
            return Ok(refused_collection(
                files,
                expected_file_count,
                expected_file_count_provenance,
                1,
                ReviewCaptureRefusal::InventoryTruncated(
                    ReviewInventoryTruncation::ProtocolBytesExceeded,
                ),
            ));
        };
        if next_bytes > MAX_REVIEW_CAPTURE_INVENTORY_BYTES {
            return Ok(refused_collection(
                files,
                expected_file_count,
                expected_file_count_provenance,
                1,
                ReviewCaptureRefusal::InventoryTruncated(
                    ReviewInventoryTruncation::ProtocolBytesExceeded,
                ),
            ));
        }
        inventory_bytes = next_bytes;
        files.push(CapturedReviewFile {
            collector_id,
            file,
            coverage,
            patch_provenance: ReviewPatchProvenance::GitlabDiffs,
        });
    }
    let provenance = ReviewInventoryProvenance {
        expected_file_count,
        expected_file_count_provenance,
        observed_file_count: files.len(),
        page_count: 1,
        terminal_page_observed: true,
    };
    let refusal = (files.len() != expected_file_count).then_some(
        ReviewCaptureRefusal::InventoryTruncated(ReviewInventoryTruncation::ExpectedCountMismatch),
    );
    Ok(CollectedFiles { files, provenance, refusal })
}

async fn collect_pages<F, Fut>(
    mut fetch: F,
    expected_file_count: usize,
    expected_file_count_provenance: ReviewInventoryCountProvenance,
    patch_provenance: ReviewPatchProvenance,
    parse: fn(&Value) -> Result<(ChangedFile, ReviewPatchCoverage)>,
) -> Result<CollectedFiles>
where
    F: FnMut(PageCursor) -> Fut,
    Fut: core::future::Future<Output = Result<crate::transport::pagination::Page<Value>>>,
{
    let mut cursor = PageCursor::First;
    let mut cursors = BTreeSet::new();
    let mut paths = BTreeSet::new();
    let mut inventory_bytes = 0usize;
    let mut pages = 0usize;
    let mut files = Vec::new();
    loop {
        let page = fetch(cursor).await?;
        pages = pages.checked_add(1).ok_or_else(|| Error::Validation {
            reason: "provider review page count overflowed".to_owned(),
        })?;
        for value in &page.items {
            let (file, coverage) = parse(value)?;
            if !paths.insert(file.path.clone()) {
                return Ok(refused_collection(
                    files,
                    expected_file_count,
                    expected_file_count_provenance,
                    pages,
                    ReviewCaptureRefusal::DuplicatePath { path: file.path },
                ));
            }
            let collector_id = format!("{}:{}", files.len(), file.path);
            let Some(next_bytes) =
                capture_inventory_bytes(inventory_bytes, value, &file, &collector_id)
            else {
                return Ok(refused_collection(
                    files,
                    expected_file_count,
                    expected_file_count_provenance,
                    pages,
                    ReviewCaptureRefusal::InventoryTruncated(
                        ReviewInventoryTruncation::ProtocolBytesExceeded,
                    ),
                ));
            };
            if next_bytes > MAX_REVIEW_CAPTURE_INVENTORY_BYTES {
                return Ok(refused_collection(
                    files,
                    expected_file_count,
                    expected_file_count_provenance,
                    pages,
                    ReviewCaptureRefusal::InventoryTruncated(
                        ReviewInventoryTruncation::ProtocolBytesExceeded,
                    ),
                ));
            }
            inventory_bytes = next_bytes;
            files.push(CapturedReviewFile { collector_id, file, coverage, patch_provenance });
        }
        match page.cursor() {
            Some(next) => {
                let cursor_key = match &next {
                    PageCursor::First => "first".to_owned(),
                    PageCursor::Next(url) => url.as_str().to_owned(),
                    PageCursor::Walk { url, .. } => url.as_str().to_owned(),
                };
                if !cursors.insert(cursor_key) {
                    return Ok(refused_collection(
                        files,
                        expected_file_count,
                        expected_file_count_provenance,
                        pages,
                        ReviewCaptureRefusal::InventoryTruncated(
                            ReviewInventoryTruncation::RepeatedCursor,
                        ),
                    ));
                }
                cursor = next;
            }
            None => {
                if patch_provenance == ReviewPatchProvenance::GithubFiles
                    && files.len() >= GITHUB_REVIEW_FILES_PAGE_CEILING
                {
                    return Ok(refused_collection(
                        files,
                        expected_file_count,
                        expected_file_count_provenance,
                        pages,
                        ReviewCaptureRefusal::InventoryTruncated(
                            ReviewInventoryTruncation::ProviderTruncated,
                        ),
                    ));
                }
                let provenance = ReviewInventoryProvenance {
                    expected_file_count,
                    expected_file_count_provenance,
                    observed_file_count: files.len(),
                    page_count: pages,
                    terminal_page_observed: true,
                };
                if files.len() != expected_file_count {
                    return Ok(CollectedFiles {
                        files,
                        provenance,
                        refusal: Some(ReviewCaptureRefusal::InventoryTruncated(
                            ReviewInventoryTruncation::ExpectedCountMismatch,
                        )),
                    });
                }
                return Ok(CollectedFiles { files, provenance, refusal: None });
            }
        }
    }
}

fn capture_inventory_bytes(
    current: usize,
    value: &Value,
    file: &ChangedFile,
    collector_id: &str,
) -> Option<usize> {
    let previous_path_bytes = match &file.previous_path {
        Some(path) => path.len(),
        None => 0,
    };
    let patch_bytes = match &file.patch {
        Some(patch) => patch.len(),
        None => 0,
    };
    let retained_bytes = std::mem::size_of::<CapturedReviewFile>()
        .checked_add(file.path.len())?
        .checked_add(previous_path_bytes)?
        .checked_add(patch_bytes)?
        .checked_add(collector_id.len())?;
    current.checked_add(value.to_string().len())?.checked_add(retained_bytes)
}

fn refused_collection(
    files: Vec<CapturedReviewFile>,
    expected_file_count: usize,
    expected_file_count_provenance: ReviewInventoryCountProvenance,
    pages: usize,
    refusal: ReviewCaptureRefusal,
) -> CollectedFiles {
    CollectedFiles {
        provenance: ReviewInventoryProvenance {
            expected_file_count,
            expected_file_count_provenance,
            observed_file_count: files.len(),
            page_count: pages,
            terminal_page_observed: false,
        },
        files,
        refusal: Some(refusal),
    }
}

fn parse_github_file(value: &Value) -> Result<(ChangedFile, ReviewPatchCoverage)> {
    let file = github::parse_changed_file(value)?;
    let coverage = coverage_for_file(&file, false, false);
    Ok((file, coverage))
}

fn parse_gitlab_file(value: &Value) -> Result<(ChangedFile, ReviewPatchCoverage)> {
    let file = gitlab::parse_changed_file(value)?;
    let coverage = coverage_for_file(
        &file,
        wire::optional_flag(value, "collapsed")? == Some(true),
        wire::optional_flag(value, "too_large")? == Some(true),
    );
    Ok((file, coverage))
}

fn coverage_for_file(file: &ChangedFile, collapsed: bool, too_large: bool) -> ReviewPatchCoverage {
    if collapsed {
        return ReviewPatchCoverage::ProviderCollapsed;
    }
    if too_large {
        return ReviewPatchCoverage::ProviderTooLarge;
    }
    match file.patch.as_deref() {
        Some("") => ReviewPatchCoverage::Empty,
        Some(_) => ReviewPatchCoverage::Complete,
        None => ReviewPatchCoverage::ProviderOmitted,
    }
}
