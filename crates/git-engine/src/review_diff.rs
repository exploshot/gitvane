use std::{cell::RefCell, mem::size_of};

use git2::{
    Delta, Diff, DiffBinary, DiffDelta, DiffFile as GitDiffFile, DiffFindOptions, DiffHunk,
    DiffLine, DiffLineType, DiffOptions, FileMode, Repository,
};
use shared_errors::Error;
use shared_types::{
    DiffFile, DiffFileStatus, DiffHunk as CompatibleDiffHunk, DiffLine as CompatibleDiffLine,
    DiffLineOrigin, DiffTarget, MAX_REVIEW_ANALYSIS_JSON_BYTES,
};

use crate::{
    diff::{file_status, resolve_tree},
    repository::{git_err, open_repository},
};

pub const MAX_REVIEW_DIFF_PATCH_BYTES: usize = MAX_REVIEW_ANALYSIS_JSON_BYTES;
pub const REVIEW_RENAME_SIMILARITY_THRESHOLD: u16 = 50;
pub const REVIEW_COPY_SIMILARITY_THRESHOLD: u16 = 50;
pub const REVIEW_SIMILARITY_SOURCE_LIMIT: usize = 2_000;

const DUPLICATE_CURRENT_PATH_REASON: &str = "review diff contains duplicate current paths";
const PREVIOUS_PATH_MISMATCH_REASON: &str =
    "review diff previous path does not match the selected file";
const INVALID_REVIEW_PATH_REASON: &str =
    "review diff path must be nonempty and contain no NUL bytes";
const SELECTED_FILE_ABSENT_DETAIL: &str = "review diff traversal omitted the selected file";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReviewDiffSimilarityPolicy {
    pub renames: bool,
    pub copies: bool,
    pub rename_similarity_threshold: u16,
    pub copy_similarity_threshold: u16,
    pub similarity_sources_per_target: usize,
    pub copies_from_unmodified: bool,
    pub remove_unmodified_sources: bool,
    pub whitespace_is_significant: bool,
}

pub const REVIEW_DIFF_SIMILARITY_POLICY: ReviewDiffSimilarityPolicy = ReviewDiffSimilarityPolicy {
    renames: true,
    copies: true,
    rename_similarity_threshold: REVIEW_RENAME_SIMILARITY_THRESHOLD,
    copy_similarity_threshold: REVIEW_COPY_SIMILARITY_THRESHOLD,
    similarity_sources_per_target: REVIEW_SIMILARITY_SOURCE_LIMIT,
    copies_from_unmodified: false,
    remove_unmodified_sources: false,
    whitespace_is_significant: true,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewDiffFileEvidence {
    pub old_path: Option<Vec<u8>>,
    pub new_path: Option<Vec<u8>>,
    pub status: DiffFileStatus,
    pub binary: bool,
    pub textual_blob_sides: bool,
    pub patch: ReviewDiffPatchEvidence,
    captured_patch_bytes: usize,
}

#[derive(Debug, Clone)]
pub struct ReviewDiffCompatibleFile {
    pub file: DiffFile,
    pub eof_markers: Vec<ReviewDiffEofMarkerEvidence>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewDiffEofMarkerEvidence {
    pub hunk_index: usize,
    pub line_index: usize,
    pub line: ReviewDiffLineEvidence,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewDiffPatchEvidence {
    Available { hunks: Vec<ReviewDiffHunkEvidence> },
    Unavailable { reason: ReviewDiffPatchUnavailableReason },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewDiffPatchUnavailableReason {
    PatchByteBudgetExceeded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewDiffHunkEvidence {
    pub raw_header: Vec<u8>,
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    pub lines: Vec<ReviewDiffLineEvidence>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewDiffLineEvidence {
    pub origin: ReviewDiffLineOrigin,
    pub old_lineno: Option<u32>,
    pub new_lineno: Option<u32>,
    pub raw_content: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewDiffLineOrigin {
    Context,
    Addition,
    Deletion,
    ContextNoNewline,
    AdditionNoNewline,
    DeletionNoNewline,
}

impl ReviewDiffFileEvidence {
    pub fn compatible_review_diff_file(&self) -> Result<ReviewDiffCompatibleFile, Error> {
        let hunks = match &self.patch {
            ReviewDiffPatchEvidence::Available { hunks } => hunks,
            ReviewDiffPatchEvidence::Unavailable { .. } => {
                return Err(Error::Diff {
                    detail: "review diff patch exceeds the byte budget".to_owned(),
                });
            }
        };
        let old_path = checked_path(&self.old_path)?;
        let new_path = checked_path(&self.new_path)?;
        let mut eof_markers = Vec::new();
        let hunks = hunks
            .iter()
            .enumerate()
            .map(|(hunk_index, hunk)| hunk.compatible_diff_hunk(hunk_index, &mut eof_markers))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(ReviewDiffCompatibleFile {
            file: DiffFile {
                old_path,
                new_path,
                status: self.status,
                binary: self.binary,
                old_blob: None,
                new_blob: None,
                encoding: None,
                hunks,
                context: None,
                context_unavailable_reason: None,
                content_unchanged: false,
            },
            eof_markers,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ReviewDiffContent {
    Committed,
    Display,
}

pub fn checked_review_file_diff(
    repo_path: &str,
    base_oid: &str,
    head_oid: &str,
    path: &str,
    expected_previous_path: Option<&str>,
    content: ReviewDiffContent,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Option<DiffFile>, Error> {
    checkpoint()?;
    let repository = open_repository(repo_path)?;
    let diff = review_file_tree_to_tree_diff(
        &repository,
        base_oid,
        head_oid,
        path,
        expected_previous_path,
        checkpoint,
    )?;
    let target = path.as_bytes();
    let Some(delta_index) = selected_delta_index(&diff, target, expected_previous_path)? else {
        return Ok(None);
    };
    let (evidence, _) =
        collect_review_diff_files(&diff, ReviewDiffRetention::CurrentPath(target), checkpoint)?;
    let evidence = evidence
        .into_iter()
        .find(|file| current_path(file) == Some(target))
        .ok_or_else(|| Error::Diff { detail: SELECTED_FILE_ABSENT_DETAIL.to_string() })?;
    if previous_path(&evidence) != expected_previous_path.map(str::as_bytes) {
        return Err(Error::Validation { reason: PREVIOUS_PATH_MISMATCH_REASON.to_string() });
    }
    checkpoint()?;
    let mut projected = project_review_diff_evidence(&repository, base_oid, head_oid, &evidence)?;
    let delta = diff
        .get_delta(delta_index)
        .ok_or_else(|| Error::Diff { detail: SELECTED_FILE_ABSENT_DETAIL.to_string() })?;
    if projected.status != shared_types::DiffFileStatus::Added {
        projected.old_blob = Some(shared_types::DiffBlob {
            working: None,
            oid: Some(delta.old_file().id().to_string()),
            bytes: delta.old_file().size(),
            lfs: None,
        });
    }
    if projected.status != shared_types::DiffFileStatus::Deleted {
        projected.new_blob = Some(shared_types::DiffBlob {
            working: None,
            oid: Some(delta.new_file().id().to_string()),
            bytes: delta.new_file().size(),
            lfs: None,
        });
    }
    let mut projected_files = [projected];
    if content == ReviewDiffContent::Display {
        crate::diff::augment_lfs_metadata(&repository, &mut projected_files, false, checkpoint)?;
    }
    let [projected] = projected_files;
    checkpoint()?;
    Ok(Some(projected))
}

fn selected_delta_index(
    diff: &Diff<'_>,
    target: &[u8],
    expected_previous_path: Option<&str>,
) -> Result<Option<usize>, Error> {
    let mut matched = None;
    for (index, delta) in diff.deltas().enumerate() {
        let current = match file_status(delta.status()) {
            DiffFileStatus::Deleted => delta.old_file().path_bytes(),
            _ => match delta.new_file().path_bytes() {
                Some(path) => Some(path),
                None => delta.old_file().path_bytes(),
            },
        };
        if current != Some(target) {
            continue;
        }
        if matched.is_some() {
            return Err(Error::Validation { reason: DUPLICATE_CURRENT_PATH_REASON.to_string() });
        }
        matched = Some(index);
    }
    let Some(index) = matched else {
        return Ok(None);
    };
    let delta = diff
        .get_delta(index)
        .ok_or_else(|| Error::Diff { detail: SELECTED_FILE_ABSENT_DETAIL.to_string() })?;
    let previous = match (delta.old_file().path_bytes(), delta.new_file().path_bytes()) {
        (Some(old), Some(new))
            if old != new && file_status(delta.status()) != DiffFileStatus::Added =>
        {
            Some(old)
        }
        _ => None,
    };
    if previous != expected_previous_path.map(str::as_bytes) {
        return Err(Error::Validation { reason: PREVIOUS_PATH_MISMATCH_REASON.to_string() });
    }
    Ok(Some(index))
}

fn textual_blob_side(side: &GitDiffFile<'_>) -> bool {
    side.id().is_zero() || matches!(side.mode(), FileMode::Blob | FileMode::BlobExecutable)
}

fn current_path(file: &ReviewDiffFileEvidence) -> Option<&[u8]> {
    match file.status {
        DiffFileStatus::Deleted => file.old_path.as_deref(),
        _ => file.new_path.as_deref().or(file.old_path.as_deref()),
    }
}

fn previous_path(file: &ReviewDiffFileEvidence) -> Option<&[u8]> {
    match (&file.old_path, &file.new_path) {
        (Some(old_path), Some(new_path)) if old_path != new_path => Some(old_path),
        _ => None,
    }
}

fn project_review_diff_evidence(
    repository: &Repository,
    base_oid: &str,
    head_oid: &str,
    evidence: &ReviewDiffFileEvidence,
) -> Result<DiffFile, Error> {
    let mut compatible = evidence.compatible_review_diff_file()?;
    let target =
        DiffTarget::TreeToTree { old_sha: base_oid.to_string(), new_sha: head_oid.to_string() };
    crate::diff_context::attach_context_for_file(
        repository,
        &mut compatible.file,
        &target,
        evidence.old_path.clone(),
        evidence.new_path.clone(),
    )?;
    Ok(compatible.file)
}

impl ReviewDiffHunkEvidence {
    fn compatible_diff_hunk(
        &self,
        hunk_index: usize,
        eof_markers: &mut Vec<ReviewDiffEofMarkerEvidence>,
    ) -> Result<CompatibleDiffHunk, Error> {
        let header = checked_text(&self.raw_header, "review diff hunk header")?;
        let lines = self
            .lines
            .iter()
            .enumerate()
            .filter_map(|(line_index, line)| {
                line.compatible_diff_line(hunk_index, line_index, eof_markers)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(CompatibleDiffHunk {
            selection: None,
            header,
            old_start: self.old_start,
            old_lines: self.old_lines,
            new_start: self.new_start,
            new_lines: self.new_lines,
            lines,
        })
    }
}

impl ReviewDiffLineEvidence {
    fn compatible_diff_line(
        &self,
        hunk_index: usize,
        line_index: usize,
        eof_markers: &mut Vec<ReviewDiffEofMarkerEvidence>,
    ) -> Option<Result<CompatibleDiffLine, Error>> {
        let origin = match self.origin {
            ReviewDiffLineOrigin::Context => DiffLineOrigin::Context,
            ReviewDiffLineOrigin::Addition => DiffLineOrigin::Addition,
            ReviewDiffLineOrigin::Deletion => DiffLineOrigin::Deletion,
            ReviewDiffLineOrigin::ContextNoNewline
            | ReviewDiffLineOrigin::AdditionNoNewline
            | ReviewDiffLineOrigin::DeletionNoNewline => {
                eof_markers.push(ReviewDiffEofMarkerEvidence {
                    hunk_index,
                    line_index,
                    line: self.clone(),
                });
                return None;
            }
        };
        Some(checked_text(&self.raw_content, "review diff line").map(|content| {
            CompatibleDiffLine {
                origin,
                old_lineno: self.old_lineno,
                new_lineno: self.new_lineno,
                content,
                raw_content: self.raw_content.clone(),
            }
        }))
    }
}

pub fn exact_tree_to_tree_review_evidence(
    repo_path: &str,
    old_sha: &str,
    new_sha: &str,
) -> Result<Vec<ReviewDiffFileEvidence>, Error> {
    evidence_in(&open_repository(repo_path)?, old_sha, new_sha)
}

pub(crate) fn evidence_in(
    repository: &Repository,
    old_sha: &str,
    new_sha: &str,
) -> Result<Vec<ReviewDiffFileEvidence>, Error> {
    let diff = review_tree_to_tree_diff(repository, old_sha, new_sha)?;
    collect_review_diff_files(&diff, ReviewDiffRetention::AllFiles, &|| Ok(()))
        .map(|result| result.0)
}

pub fn review_commit_pair_present(
    repo_path: &str,
    base_oid: &str,
    head_oid: &str,
) -> Result<bool, Error> {
    shared_types::validate_oid(base_oid, "review base oid")?;
    shared_types::validate_oid(head_oid, "review head oid")?;
    let repository = open_repository(repo_path)?;
    for oid in [base_oid, head_oid] {
        let oid = crate::validation::parse_repository_oid(&repository, oid)
            .map_err(|error| git_err("review_oid", error))?;
        match repository.find_commit(oid) {
            Ok(_) => {}
            Err(error) if error.code() == git2::ErrorCode::NotFound => return Ok(false),
            Err(error) => return Err(git_err("review_commit", error)),
        }
    }
    Ok(true)
}

impl ReviewDiffFileEvidence {
    pub fn exact_tree_to_tree_review_inventory(
        repo_path: &str,
        old_sha: &str,
        new_sha: &str,
    ) -> Result<Vec<ReviewDiffInventoryFile>, Error> {
        let repository = open_repository(repo_path)?;
        let diff = review_tree_to_tree_diff(&repository, old_sha, new_sha)?;
        collect_review_diff_files(&diff, ReviewDiffRetention::InventoryOnly, &|| Ok(()))
            .map(|result| result.1)
    }

    pub fn tree_to_tree_changed_paths(
        repo_path: &str,
        old_sha: &str,
        new_sha: &str,
    ) -> Result<Vec<ReviewDiffInventoryFile>, Error> {
        let repository = open_repository(repo_path)?;
        let diff = review_unmatched_tree_to_tree_diff(&repository, old_sha, new_sha)?;
        Ok(diff
            .deltas()
            .map(|delta| {
                let status = file_status(delta.status());
                ReviewDiffInventoryFile {
                    old_path: match status {
                        DiffFileStatus::Added => None,
                        _ => delta.old_file().path_bytes().map(ToOwned::to_owned),
                    },
                    new_path: delta.new_file().path_bytes().map(ToOwned::to_owned),
                    status,
                    added_lines: 0,
                    deleted_lines: 0,
                }
            })
            .collect())
    }
}

fn review_file_tree_to_tree_diff<'repository>(
    repository: &'repository Repository,
    old_sha: &str,
    new_sha: &str,
    path: &str,
    previous_path: Option<&str>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Diff<'repository>, Error> {
    let old_tree = resolve_tree(repository, old_sha)?;
    let new_tree = resolve_tree(repository, new_sha)?;
    let mut options = DiffOptions::new();
    options.disable_pathspec_match(true).show_binary(true);
    for candidate in std::iter::once(path).chain(previous_path) {
        if candidate.is_empty() || candidate.as_bytes().contains(&0) {
            return Err(Error::Validation { reason: INVALID_REVIEW_PATH_REASON.to_string() });
        }
        options.pathspec(candidate).map_err(|error| git_err("review_file_diff_pathspec", error))?;
    }
    checkpoint()?;
    let mut diff = repository
        .diff_tree_to_tree(Some(&old_tree), Some(&new_tree), Some(&mut options))
        .map_err(|error| git_err("review_file_diff_tree_to_tree", error))?;
    checkpoint()?;
    if previous_path.is_some() {
        let whole = review_unmatched_tree_to_tree_diff(repository, old_sha, new_sha)?;
        checkpoint()?;
        let mut find = review_similarity_options(review_exceeds_pair_budget(&whole));
        diff.find_similar(Some(&mut find))
            .map_err(|error| git_err("review_file_diff_find_similar", error))?;
        checkpoint()?;
    }
    Ok(diff)
}

fn review_unmatched_tree_to_tree_diff<'repository>(
    repository: &'repository Repository,
    old_sha: &str,
    new_sha: &str,
) -> Result<Diff<'repository>, Error> {
    let old_tree = resolve_tree(repository, old_sha)?;
    let new_tree = resolve_tree(repository, new_sha)?;
    let mut options = DiffOptions::new();
    options.disable_pathspec_match(true).show_binary(true);
    repository
        .diff_tree_to_tree(Some(&old_tree), Some(&new_tree), Some(&mut options))
        .map_err(|error| git_err("review_diff_tree_to_tree", error))
}

fn review_tree_to_tree_diff<'repository>(
    repository: &'repository Repository,
    old_sha: &str,
    new_sha: &str,
) -> Result<Diff<'repository>, Error> {
    let mut diff = review_unmatched_tree_to_tree_diff(repository, old_sha, new_sha)?;
    let mut find = review_similarity_options(review_exceeds_pair_budget(&diff));
    diff.find_similar(Some(&mut find))
        .map_err(|error| git_err("review_diff_find_similar", error))?;
    Ok(diff)
}

fn review_exceeds_pair_budget(diff: &Diff<'_>) -> bool {
    let policy = REVIEW_DIFF_SIMILARITY_POLICY;
    let (targets, sources) =
        diff.deltas().fold((0_usize, 0_usize), |(targets, sources), delta| match delta.status() {
            Delta::Added => (targets.saturating_add(1), sources),
            Delta::Deleted => (targets, sources.saturating_add(1)),
            Delta::Modified if policy.copies => (targets, sources.saturating_add(1)),
            _ => (targets, sources),
        });
    let pair_budget =
        policy.similarity_sources_per_target.saturating_mul(policy.similarity_sources_per_target);
    targets.saturating_mul(sources) > pair_budget
}

fn review_similarity_options(exact_only: bool) -> DiffFindOptions {
    let policy = REVIEW_DIFF_SIMILARITY_POLICY;
    let mut options = DiffFindOptions::new();
    options
        .exact_match_only(exact_only)
        .renames(policy.renames)
        .copies(policy.copies)
        .copies_from_unmodified(policy.copies_from_unmodified)
        .remove_unmodified(policy.remove_unmodified_sources)
        .dont_ignore_whitespace(policy.whitespace_is_significant)
        .rename_threshold(policy.rename_similarity_threshold)
        .copy_threshold(policy.copy_similarity_threshold)
        .rename_limit(policy.similarity_sources_per_target);
    options
}

fn checked_path(path: &Option<Vec<u8>>) -> Result<Option<String>, Error> {
    path.as_deref().map(|value| checked_text(value, "review diff path")).transpose()
}

fn checked_text(bytes: &[u8], field: &str) -> Result<String, Error> {
    String::from_utf8(bytes.to_vec())
        .map_err(|_| Error::Diff { detail: format!("{field} is not valid UTF-8") })
}

#[derive(Clone, Copy)]
enum ReviewDiffRetention<'target> {
    AllFiles,
    InventoryOnly,
    CurrentPath(&'target [u8]),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewDiffInventoryFile {
    pub old_path: Option<Vec<u8>>,
    pub new_path: Option<Vec<u8>>,
    pub status: DiffFileStatus,
    pub added_lines: usize,
    pub deleted_lines: usize,
}

struct ReviewDiffAccumulator<'target> {
    retention: ReviewDiffRetention<'target>,
    files: Vec<ReviewDiffFileEvidence>,
    patch_bytes: usize,
    inventory_bytes: usize,
    inventory: Vec<ReviewDiffInventoryFile>,
    retain_payload: bool,
    retained_target: bool,
    stopped: bool,
    error: Option<Error>,
}

impl<'target> ReviewDiffAccumulator<'target> {
    fn new(retention: ReviewDiffRetention<'target>) -> Self {
        Self {
            retention,
            files: Vec::new(),
            patch_bytes: 0,
            inventory_bytes: 0,
            inventory: Vec::new(),
            retain_payload: false,
            retained_target: false,
            stopped: false,
            error: None,
        }
    }

    fn push_file(&mut self, delta: &DiffDelta<'_>) -> bool {
        let status = file_status(delta.status());
        let old_path = match status {
            DiffFileStatus::Added => None,
            _ => delta.old_file().path_bytes().map(ToOwned::to_owned),
        };
        let file = ReviewDiffFileEvidence {
            old_path,
            new_path: delta.new_file().path_bytes().map(ToOwned::to_owned),
            status,
            binary: delta.old_file().is_binary() || delta.new_file().is_binary(),
            textual_blob_sides: textual_blob_side(&delta.old_file())
                && textual_blob_side(&delta.new_file()),
            patch: ReviewDiffPatchEvidence::Available { hunks: Vec::new() },
            captured_patch_bytes: 0,
        };
        let retain = match self.retention {
            ReviewDiffRetention::AllFiles => true,
            ReviewDiffRetention::InventoryOnly => false,
            ReviewDiffRetention::CurrentPath(target) => current_path(&file) == Some(target),
        };
        if self.retained_target && !retain {
            self.stopped = true;
            return false;
        }
        self.retained_target = self.retained_target || retain;
        self.retain_payload = retain;
        if !matches!(self.retention, ReviewDiffRetention::CurrentPath(_)) {
            let path_bytes = file
                .old_path
                .as_ref()
                .map_or(0, Vec::len)
                .checked_add(file.new_path.as_ref().map_or(0, Vec::len));
            let inventory_only = matches!(self.retention, ReviewDiffRetention::InventoryOnly);
            let structure_bytes = size_of::<ReviewDiffFileEvidence>()
                .checked_add(if inventory_only { size_of::<ReviewDiffInventoryFile>() } else { 0 });
            let path_bytes =
                path_bytes.and_then(|paths| paths.checked_mul(if inventory_only { 2 } else { 1 }));
            let file_bytes = structure_bytes
                .and_then(|structures| path_bytes.and_then(|paths| structures.checked_add(paths)));
            let Some(next_bytes) =
                file_bytes.and_then(|bytes| self.inventory_bytes.checked_add(bytes))
            else {
                self.error = Some(inventory_budget_error());
                return false;
            };
            if next_bytes > MAX_REVIEW_DIFF_PATCH_BYTES {
                self.error = Some(inventory_budget_error());
                return false;
            }
            self.inventory_bytes = next_bytes;
            if matches!(self.retention, ReviewDiffRetention::InventoryOnly) {
                self.inventory.push(ReviewDiffInventoryFile {
                    old_path: file.old_path.clone(),
                    new_path: file.new_path.clone(),
                    status: file.status,
                    added_lines: 0,
                    deleted_lines: 0,
                });
            }
        }
        self.files.push(file);
        true
    }

    fn mark_binary(&mut self) {
        match self.files.last_mut() {
            Some(file) => file.binary = true,
            None => self.error = Some(unexpected_callback_order("binary")),
        }
    }

    fn push_hunk(&mut self, hunk: &DiffHunk<'_>) {
        let bytes =
            match review_evidence_bytes(hunk.header().len(), size_of::<ReviewDiffHunkEvidence>()) {
                Ok(bytes) => bytes,
                Err(error) => {
                    self.error = Some(error);
                    return;
                }
            };
        if self.files.last().is_none() {
            self.error = Some(unexpected_callback_order("hunk"));
            return;
        }
        if matches!(self.retention, ReviewDiffRetention::InventoryOnly) {
            return;
        }
        if !self.last_patch_is_available() || !self.reserve_patch_bytes(bytes) {
            return;
        }
        let retain = self.retain_payload;
        let Some(file) = self.files.last_mut() else {
            self.error = Some(unexpected_callback_order("hunk"));
            return;
        };
        file.captured_patch_bytes += bytes;
        if !retain {
            return;
        }
        if let ReviewDiffPatchEvidence::Available { hunks } = &mut file.patch {
            hunks.push(ReviewDiffHunkEvidence {
                raw_header: hunk.header().to_vec(),
                old_start: hunk.old_start(),
                old_lines: hunk.old_lines(),
                new_start: hunk.new_start(),
                new_lines: hunk.new_lines(),
                lines: Vec::new(),
            });
        }
    }

    fn push_line(&mut self, line: &DiffLine<'_>) {
        let origin = match review_line_origin(line.origin_value()) {
            Ok(origin) => origin,
            Err(error) => {
                self.error = Some(error);
                return;
            }
        };
        let bytes = match review_evidence_bytes(
            line.content().len(),
            size_of::<ReviewDiffLineEvidence>(),
        ) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.error = Some(error);
                return;
            }
        };
        if matches!(self.retention, ReviewDiffRetention::InventoryOnly) {
            let Some(inventory_file) = self.inventory.last_mut() else {
                self.error = Some(unexpected_callback_order("line"));
                return;
            };
            let count = match origin {
                ReviewDiffLineOrigin::Addition => &mut inventory_file.added_lines,
                ReviewDiffLineOrigin::Deletion => &mut inventory_file.deleted_lines,
                _ => return,
            };
            let Some(next_count) = count.checked_add(1) else {
                self.error = Some(inventory_budget_error());
                return;
            };
            *count = next_count;
            return;
        }
        if self.files.last().is_none() {
            self.error = Some(unexpected_callback_order("line"));
            return;
        }
        if !self.last_patch_is_available() || !self.reserve_patch_bytes(bytes) {
            return;
        }
        let retain = self.retain_payload;
        let Some(file) = self.files.last_mut() else {
            self.error = Some(unexpected_callback_order("line"));
            return;
        };
        file.captured_patch_bytes += bytes;
        if !retain {
            return;
        }
        let ReviewDiffPatchEvidence::Available { hunks } = &mut file.patch else {
            return;
        };
        let Some(hunk) = hunks.last_mut() else {
            self.error = Some(unexpected_callback_order("line"));
            return;
        };
        hunk.lines.push(ReviewDiffLineEvidence {
            origin,
            old_lineno: line.old_lineno(),
            new_lineno: line.new_lineno(),
            raw_content: line.content().to_vec(),
        });
    }

    fn last_patch_is_available(&self) -> bool {
        self.files
            .last()
            .is_some_and(|file| matches!(file.patch, ReviewDiffPatchEvidence::Available { .. }))
    }

    fn reserve_patch_bytes(&mut self, bytes: usize) -> bool {
        let Some(next_total) = self.patch_bytes.checked_add(bytes) else {
            self.mark_last_patch_unavailable();
            return false;
        };
        if next_total > MAX_REVIEW_DIFF_PATCH_BYTES {
            self.mark_last_patch_unavailable();
            return false;
        }
        self.patch_bytes = next_total;
        true
    }

    fn mark_last_patch_unavailable(&mut self) {
        let Some(captured) = self.files.last().map(|file| file.captured_patch_bytes) else {
            self.error = Some(unexpected_callback_order("patch budget"));
            return;
        };
        let Some(remaining) = self.patch_bytes.checked_sub(captured) else {
            self.error = Some(unexpected_callback_order("patch budget"));
            return;
        };
        self.patch_bytes = remaining;
        let Some(file) = self.files.last_mut() else {
            self.error = Some(unexpected_callback_order("patch budget"));
            return;
        };
        file.captured_patch_bytes = 0;
        file.patch = ReviewDiffPatchEvidence::Unavailable {
            reason: ReviewDiffPatchUnavailableReason::PatchByteBudgetExceeded,
        };
    }
}

fn review_line_origin(origin: DiffLineType) -> Result<ReviewDiffLineOrigin, Error> {
    match origin {
        DiffLineType::Context => Ok(ReviewDiffLineOrigin::Context),
        DiffLineType::Addition => Ok(ReviewDiffLineOrigin::Addition),
        DiffLineType::Deletion => Ok(ReviewDiffLineOrigin::Deletion),
        DiffLineType::ContextEOFNL => Ok(ReviewDiffLineOrigin::ContextNoNewline),
        DiffLineType::AddEOFNL => Ok(ReviewDiffLineOrigin::AdditionNoNewline),
        DiffLineType::DeleteEOFNL => Ok(ReviewDiffLineOrigin::DeletionNoNewline),
        DiffLineType::FileHeader | DiffLineType::HunkHeader | DiffLineType::Binary => {
            Err(Error::Diff {
                detail: "review diff emitted a non-line callback origin".to_string(),
            })
        }
    }
}

fn unexpected_callback_order(callback: &'static str) -> Error {
    Error::Diff { detail: format!("review diff callback order violated at {callback} callback") }
}

fn inventory_budget_error() -> Error {
    Error::ReviewDiffInventoryBudget { limit: MAX_REVIEW_DIFF_PATCH_BYTES }
}

fn review_evidence_bytes(content_bytes: usize, structure_bytes: usize) -> Result<usize, Error> {
    content_bytes.checked_add(structure_bytes).ok_or_else(|| Error::Diff {
        detail: "review diff evidence byte count overflowed".to_string(),
    })
}

fn collect_review_diff_files(
    diff: &Diff<'_>,
    retention: ReviewDiffRetention<'_>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(Vec<ReviewDiffFileEvidence>, Vec<ReviewDiffInventoryFile>), Error> {
    let accumulator = RefCell::new(ReviewDiffAccumulator::new(retention));
    let check = || {
        if let Err(error) = checkpoint() {
            accumulator.borrow_mut().error = Some(error);
            return false;
        }
        let state = accumulator.borrow();
        state.error.is_none() && !state.stopped
    };
    let mut file_cb = |delta: DiffDelta<'_>, _progress: f32| {
        if !check() {
            return false;
        }
        accumulator.borrow_mut().push_file(&delta)
    };
    let mut binary_cb = |_delta: DiffDelta<'_>, _binary: DiffBinary<'_>| {
        if !check() {
            return false;
        }
        accumulator.borrow_mut().mark_binary();
        true
    };
    let mut hunk_cb = |_delta: DiffDelta<'_>, hunk: DiffHunk<'_>| {
        if !check() {
            return false;
        }
        accumulator.borrow_mut().push_hunk(&hunk);
        true
    };
    let mut line_cb = |_delta: DiffDelta<'_>, _hunk: Option<DiffHunk<'_>>, line: DiffLine<'_>| {
        if !check() {
            return false;
        }
        accumulator.borrow_mut().push_line(&line);
        true
    };
    let traversal =
        diff.foreach(&mut file_cb, Some(&mut binary_cb), Some(&mut hunk_cb), Some(&mut line_cb));
    let ReviewDiffAccumulator { files, inventory, error, stopped, .. } = accumulator.into_inner();
    match error {
        Some(error) => Err(error),
        None => {
            if !stopped {
                traversal.map_err(|error| git_err("review_diff_foreach", error))?;
            }
            Ok((files, inventory))
        }
    }
}
