use std::{cell::RefCell, mem::size_of};

use git2::{
    Diff, DiffBinary, DiffDelta, DiffFindOptions, DiffHunk, DiffLine, DiffLineType, DiffOptions,
};
use shared_errors::Error;
use shared_types::{
    DiffFile, DiffFileStatus, DiffHunk as CompatibleDiffHunk, DiffLine as CompatibleDiffLine,
    DiffLineOrigin, DiffTarget, MAX_REVIEW_ANALYSIS_FILES, MAX_REVIEW_ANALYSIS_JSON_BYTES,
};

use crate::{
    diff::{file_status, resolve_tree},
    repository::{git_err, open_repository},
};

pub const MAX_REVIEW_DIFF_FILES: usize = MAX_REVIEW_ANALYSIS_FILES;
pub const MAX_REVIEW_DIFF_PATCH_BYTES: usize = MAX_REVIEW_ANALYSIS_JSON_BYTES;
pub const REVIEW_RENAME_SIMILARITY_THRESHOLD: u16 = 50;
pub const REVIEW_COPY_SIMILARITY_THRESHOLD: u16 = 50;
pub const REVIEW_SIMILARITY_SOURCE_LIMIT: usize = MAX_REVIEW_DIFF_FILES;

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
    copies_from_unmodified: true,
    remove_unmodified_sources: true,
    whitespace_is_significant: true,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewDiffFileEvidence {
    pub old_path: Option<Vec<u8>>,
    pub new_path: Option<Vec<u8>>,
    pub status: DiffFileStatus,
    pub binary: bool,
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
            ReviewDiffPatchEvidence::Unavailable { reason } => {
                return Err(Error::Diff {
                    detail: format!("review diff patch is unavailable: {reason:?}"),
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
                hunks,
                context: None,
                context_unavailable_reason: None,
            },
            eof_markers,
        })
    }
}

pub fn checked_review_file_diff(
    repo_path: &str,
    base_oid: &str,
    head_oid: &str,
    path: &str,
    expected_previous_path: Option<&str>,
) -> Result<Option<DiffFile>, Error> {
    let evidence = exact_tree_to_tree_review_evidence(repo_path, base_oid, head_oid)?;
    let mut matching =
        evidence.into_iter().filter(|file| current_path(file) == Some(path.as_bytes()));
    let Some(evidence) = matching.next() else {
        return Ok(None);
    };
    if matching.next().is_some() {
        return Err(Error::Validation {
            reason: "review diff contains duplicate current paths".to_string(),
        });
    }
    if previous_path(&evidence) != expected_previous_path.map(str::as_bytes) {
        return Err(Error::Validation {
            reason: "review diff previous path does not match the selected file".to_string(),
        });
    }
    Ok(Some(project_review_diff_evidence(repo_path, base_oid, head_oid, &evidence)?))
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
    repo_path: &str,
    base_oid: &str,
    head_oid: &str,
    evidence: &ReviewDiffFileEvidence,
) -> Result<DiffFile, Error> {
    let mut compatible = evidence.compatible_review_diff_file()?;
    let repository = open_repository(repo_path)?;
    let target =
        DiffTarget::TreeToTree { old_sha: base_oid.to_string(), new_sha: head_oid.to_string() };
    crate::diff_context::attach_context_for_file(
        &repository,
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
    let repository = open_repository(repo_path)?;
    let old_tree = resolve_tree(&repository, old_sha)?;
    let new_tree = resolve_tree(&repository, new_sha)?;
    let mut options = DiffOptions::new();
    options.disable_pathspec_match(true).include_unmodified(true).show_binary(true);
    let mut diff = repository
        .diff_tree_to_tree(Some(&old_tree), Some(&new_tree), Some(&mut options))
        .map_err(|error| git_err("review_diff_tree_to_tree", error))?;
    let mut find = review_similarity_options();
    diff.find_similar(Some(&mut find))
        .map_err(|error| git_err("review_diff_find_similar", error))?;
    ensure_review_file_bound(diff.deltas().len())?;
    collect_review_diff_files(&diff)
}

fn ensure_review_file_bound(file_count: usize) -> Result<(), Error> {
    if file_count <= MAX_REVIEW_DIFF_FILES {
        return Ok(());
    }
    Err(Error::Diff {
        detail: format!(
            "review diff contains {file_count} files; maximum is {MAX_REVIEW_DIFF_FILES}"
        ),
    })
}

fn review_similarity_options() -> DiffFindOptions {
    let mut options = DiffFindOptions::new();
    options
        .renames(true)
        .copies(true)
        .copies_from_unmodified(true)
        .dont_ignore_whitespace(true)
        .rename_threshold(REVIEW_RENAME_SIMILARITY_THRESHOLD)
        .copy_threshold(REVIEW_COPY_SIMILARITY_THRESHOLD)
        .rename_limit(REVIEW_SIMILARITY_SOURCE_LIMIT)
        .remove_unmodified(true);
    options
}

fn checked_path(path: &Option<Vec<u8>>) -> Result<Option<String>, Error> {
    path.as_deref().map(|value| checked_text(value, "review diff path")).transpose()
}

fn checked_text(bytes: &[u8], field: &str) -> Result<String, Error> {
    String::from_utf8(bytes.to_vec())
        .map_err(|_| Error::Diff { detail: format!("{field} is not valid UTF-8") })
}

#[derive(Default)]
struct ReviewDiffAccumulator {
    files: Vec<ReviewDiffFileEvidence>,
    patch_bytes: usize,
    error: Option<Error>,
}

impl ReviewDiffAccumulator {
    fn push_file(&mut self, delta: &DiffDelta<'_>) {
        self.files.push(ReviewDiffFileEvidence {
            old_path: delta.old_file().path_bytes().map(ToOwned::to_owned),
            new_path: delta.new_file().path_bytes().map(ToOwned::to_owned),
            status: file_status(delta.status()),
            binary: delta.old_file().is_binary() || delta.new_file().is_binary(),
            patch: ReviewDiffPatchEvidence::Available { hunks: Vec::new() },
            captured_patch_bytes: 0,
        });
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
        if !self.last_patch_is_available() || !self.reserve_patch_bytes(bytes) {
            return;
        }
        let Some(file) = self.files.last_mut() else {
            self.error = Some(unexpected_callback_order("hunk"));
            return;
        };
        file.captured_patch_bytes += bytes;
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
        if self.files.last().is_none() {
            self.error = Some(unexpected_callback_order("line"));
            return;
        }
        if !self.last_patch_is_available() || !self.reserve_patch_bytes(bytes) {
            return;
        }
        let Some(file) = self.files.last_mut() else {
            self.error = Some(unexpected_callback_order("line"));
            return;
        };
        file.captured_patch_bytes += bytes;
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

fn review_evidence_bytes(content_bytes: usize, structure_bytes: usize) -> Result<usize, Error> {
    content_bytes.checked_add(structure_bytes).ok_or_else(|| Error::Diff {
        detail: "review diff evidence byte count overflowed".to_string(),
    })
}

fn collect_review_diff_files(diff: &Diff<'_>) -> Result<Vec<ReviewDiffFileEvidence>, Error> {
    let accumulator = RefCell::new(ReviewDiffAccumulator::default());
    let check = || accumulator.borrow().error.is_none();
    let mut file_cb = |delta: DiffDelta<'_>, _progress: f32| {
        if !check() {
            return false;
        }
        accumulator.borrow_mut().push_file(&delta);
        true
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
    let ReviewDiffAccumulator { files, error, .. } = accumulator.into_inner();
    match error {
        Some(error) => Err(error),
        None => {
            traversal.map_err(|error| git_err("review_diff_foreach", error))?;
            Ok(files)
        }
    }
}
