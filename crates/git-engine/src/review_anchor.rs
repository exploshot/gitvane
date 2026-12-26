use std::collections::BTreeSet;

use sha2::{Digest, Sha256};
use shared_errors::{Error, ReviewAnchorRejection};
use shared_types::{
    ANCHOR_CONTEXT_LINES, AnchorConfidence, AnchorOrphanReason, AnchorResolution, AnchorSnippet,
    DiffSide, HeadTransition, ReviewAnchor,
};

use crate::validation::validated_path;

pub const MAX_ANCHOR_SPAN_LINES: u32 = 512;
pub const MAX_REVISION_LINES: usize = 1_000_000;

const TARGET_HASH_DOMAIN: &str = "gitvane.anchor.target.v1";
const CONTEXT_HASH_DOMAIN: &str = "gitvane.anchor.context.v1";
const HASH_FIELD_TERMINATOR: u8 = b'\n';
const LINE_TERMINATOR: char = '\n';
const DIGEST_HEX_LEN: usize = 64;
const HEX_CHARS_PER_BYTE: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevisionText {
    lines: Vec<String>,
}

impl RevisionText {
    pub fn from_text(text: &str) -> Result<Self, Error> {
        if text.is_empty() {
            return Ok(Self { lines: Vec::new() });
        }
        let body = match text.strip_suffix(LINE_TERMINATOR) {
            Some(body) => body,
            None => text,
        };
        let lines: Vec<String> = body.split(LINE_TERMINATOR).map(str::to_string).collect();
        if lines.len() > MAX_REVISION_LINES {
            return Err(rejected(ReviewAnchorRejection::RevisionTooLarge));
        }
        Ok(Self { lines })
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }
}

pub struct AnchorRequest<'a> {
    pub file_path: &'a str,
    pub side: DiffSide,
    pub line_start: u32,
    pub line_end: u32,
    pub base_oid: &'a str,
    pub head_oid: &'a str,
}

pub struct AnchorReconciliationRequest<'a> {
    pub anchor: &'a ReviewAnchor,
    pub transition: &'a HeadTransition,
    pub previous: &'a RevisionText,
    pub next: Option<&'a RevisionText>,
}

struct AnchorWindow<'a> {
    leading: &'a [String],
    target: &'a [String],
    trailing: &'a [String],
}

enum Candidate {
    Chosen { start_index: usize, confidence: AnchorConfidence },
    Ambiguous,
    Absent,
}

pub fn build_anchor(
    request: &AnchorRequest<'_>,
    revision: &RevisionText,
) -> Result<ReviewAnchor, Error> {
    validated_anchor_path(request.file_path)?;
    validated_oid(request.base_oid)?;
    validated_oid(request.head_oid)?;
    let span = span_of(request.line_start, request.line_end)?;
    let start_index = start_index_of(request.line_start)?;
    let window = window_at(revision, start_index, span)?;
    Ok(ReviewAnchor {
        file_path: request.file_path.to_string(),
        side: request.side,
        line_start: request.line_start,
        line_end: request.line_end,
        base_oid: request.base_oid.to_string(),
        head_oid: request.head_oid.to_string(),
        context_hash: context_hash(&window),
        target_hash: target_hash(&window),
    })
}

pub fn reconcile_anchor(
    request: &AnchorReconciliationRequest<'_>,
) -> Result<AnchorResolution, Error> {
    reconcile_with(request, select_candidate)
}

pub fn carry_anchor(request: &AnchorReconciliationRequest<'_>) -> Result<AnchorResolution, Error> {
    reconcile_with(request, |next, window, span, start_index| {
        select_unchanged(request.previous, next, window, span, start_index)
    })
}

fn reconcile_with(
    request: &AnchorReconciliationRequest<'_>,
    select: impl FnOnce(&RevisionText, &AnchorWindow<'_>, usize, usize) -> Result<Candidate, Error>,
) -> Result<AnchorResolution, Error> {
    let anchor = request.anchor;
    let transition = request.transition;
    validate_anchor(anchor)?;
    validate_transition(transition)?;
    require_transition_origin(anchor, transition)?;

    let span = span_of(anchor.line_start, anchor.line_end)?;
    let start_index = start_index_of(anchor.line_start)?;
    let previous_window = window_at(request.previous, start_index, span)?;
    require_previous_revision(anchor, &previous_window)?;

    let next_path = next_path_for(anchor, transition);
    let snippet = snippet_of(&previous_window);
    let Some(next) = request.next else {
        return Ok(orphaned(anchor, AnchorOrphanReason::FileRemoved, snippet));
    };

    match select(next, &previous_window, span, start_index)? {
        Candidate::Chosen { start_index: next_index, confidence } => {
            let next_window = window_at(next, next_index, span)?;
            let relocated =
                relocated_anchor(anchor, transition, next_path, &next_window, next_index)?;
            let line_shift = line_shift_between(start_index, next_index)?;
            if line_shift == 0
                && confidence == AnchorConfidence::ContextExact
                && next_path == anchor.file_path
            {
                return Ok(AnchorResolution::Exact { anchor: relocated });
            }
            Ok(AnchorResolution::Relocated { anchor: relocated, confidence, line_shift })
        }
        Candidate::Ambiguous => Ok(orphaned(anchor, AnchorOrphanReason::AmbiguousMatch, snippet)),
        Candidate::Absent => {
            Ok(orphaned(anchor, AnchorOrphanReason::TargetContentChanged, snippet))
        }
    }
}

fn select_candidate(
    next: &RevisionText,
    previous_window: &AnchorWindow<'_>,
    span: usize,
    previous_index: usize,
) -> Result<Candidate, Error> {
    let mut context_exact: Vec<usize> = Vec::new();
    let mut target_only: Vec<usize> = Vec::new();
    for start in matching_starts(next, previous_window.target) {
        let window = window_at(next, start, span)?;
        if window.leading == previous_window.leading && window.trailing == previous_window.trailing
        {
            context_exact.push(start);
        } else {
            target_only.push(start);
        }
    }
    if context_exact.contains(&previous_index) {
        return Ok(Candidate::Chosen {
            start_index: previous_index,
            confidence: AnchorConfidence::ContextExact,
        });
    }
    if let [only] = context_exact.as_slice() {
        return Ok(Candidate::Chosen {
            start_index: *only,
            confidence: AnchorConfidence::ContextExact,
        });
    }
    if !context_exact.is_empty() {
        return Ok(Candidate::Ambiguous);
    }
    if let [only] = target_only.as_slice() {
        return Ok(Candidate::Chosen {
            start_index: *only,
            confidence: AnchorConfidence::ContextDrifted,
        });
    }
    if target_only.is_empty() {
        return Ok(Candidate::Absent);
    }
    Ok(Candidate::Ambiguous)
}

fn select_unchanged(
    previous: &RevisionText,
    next: &RevisionText,
    previous_window: &AnchorWindow<'_>,
    span: usize,
    previous_index: usize,
) -> Result<Candidate, Error> {
    let text = |revision: &RevisionText| {
        revision.lines().iter().flat_map(|line| [line.as_str(), "\n"]).collect::<String>()
    };
    let (old, new) = (text(previous), text(next));
    let failed = |error| crate::repository::git_err("anchor_line_mapping", error);
    let mut options = git2::DiffOptions::new();
    options.context_lines(0).force_text(true);
    let (old, new) = (old.as_bytes(), new.as_bytes());
    let patch =
        git2::Patch::from_buffers(old, None, new, None, Some(&mut options)).map_err(failed)?;
    let (first, last) = (previous_index + 1, previous_index + span);
    let mut start = previous_index;
    for index in 0..patch.num_hunks() {
        let (hunk, _) = patch.hunk(index).map_err(failed)?;
        let at = hunk.old_start() as usize;
        let (removed, added) = (hunk.old_lines() as usize, hunk.new_lines() as usize);
        let (before, after) = match removed {
            0 => (at < first, at >= last),
            _ => (at + removed <= first, at > last),
        };
        if before {
            start = start + added - removed;
        } else if !after {
            return Ok(Candidate::Absent);
        }
    }
    let carried = window_at(next, start, span)?;
    let same_context =
        carried.leading == previous_window.leading && carried.trailing == previous_window.trailing;
    let confidence = match same_context {
        true => AnchorConfidence::ContextExact,
        false => AnchorConfidence::ContextDrifted,
    };
    Ok(Candidate::Chosen { start_index: start, confidence })
}

fn matching_starts(revision: &RevisionText, target: &[String]) -> Vec<usize> {
    let lines = revision.lines();
    let Some(first) = target.first() else {
        return Vec::new();
    };
    let Some(last_start) = lines.len().checked_sub(target.len()) else {
        return Vec::new();
    };
    let mut starts = Vec::new();
    for (start, line) in lines.iter().enumerate().take(last_start + 1) {
        if line != first {
            continue;
        }
        if lines.get(start..start + target.len()).is_some_and(|window| window == target) {
            starts.push(start);
        }
    }
    starts
}

fn relocated_anchor(
    anchor: &ReviewAnchor,
    transition: &HeadTransition,
    next_path: &str,
    next_window: &AnchorWindow<'_>,
    next_index: usize,
) -> Result<ReviewAnchor, Error> {
    let line_start = line_number_of(next_index)?;
    let line_end = line_number_of(next_index + next_window.target.len() - 1)?;
    Ok(ReviewAnchor {
        file_path: next_path.to_string(),
        side: anchor.side,
        line_start,
        line_end,
        base_oid: transition.next_base_oid.clone(),
        head_oid: transition.next_head_oid.clone(),
        context_hash: context_hash(next_window),
        target_hash: target_hash(next_window),
    })
}

fn orphaned(
    anchor: &ReviewAnchor,
    reason: AnchorOrphanReason,
    snippet: AnchorSnippet,
) -> AnchorResolution {
    AnchorResolution::Orphaned { previous: anchor.clone(), reason, snippet }
}

fn snippet_of(window: &AnchorWindow<'_>) -> AnchorSnippet {
    AnchorSnippet {
        leading_context: window.leading.to_vec(),
        target: window.target.to_vec(),
        trailing_context: window.trailing.to_vec(),
    }
}

fn window_at(
    revision: &RevisionText,
    start_index: usize,
    span: usize,
) -> Result<AnchorWindow<'_>, Error> {
    let lines = revision.lines();
    let end_index = start_index
        .checked_add(span)
        .ok_or_else(|| rejected(ReviewAnchorRejection::LineRangeOutsideRevision))?;
    let target = lines
        .get(start_index..end_index)
        .ok_or_else(|| rejected(ReviewAnchorRejection::LineRangeOutsideRevision))?;
    let context = usize::try_from(ANCHOR_CONTEXT_LINES)
        .map_err(|_| rejected(ReviewAnchorRejection::LineRangeOutsideRevision))?;
    let leading_start = start_index.saturating_sub(context);
    let leading = lines
        .get(leading_start..start_index)
        .ok_or_else(|| rejected(ReviewAnchorRejection::LineRangeOutsideRevision))?;
    let trailing_end = end_index.saturating_add(context).min(lines.len());
    let trailing = lines
        .get(end_index..trailing_end)
        .ok_or_else(|| rejected(ReviewAnchorRejection::LineRangeOutsideRevision))?;
    Ok(AnchorWindow { leading, target, trailing })
}

fn require_previous_revision(
    anchor: &ReviewAnchor,
    window: &AnchorWindow<'_>,
) -> Result<(), Error> {
    let target_matches = anchor.target_hash.eq_ignore_ascii_case(&target_hash(window));
    let context_matches = anchor.context_hash.eq_ignore_ascii_case(&context_hash(window));
    if target_matches && context_matches {
        return Ok(());
    }
    Err(rejected(ReviewAnchorRejection::PreviousRevisionMismatch))
}

fn require_transition_origin(
    anchor: &ReviewAnchor,
    transition: &HeadTransition,
) -> Result<(), Error> {
    let (anchor_origin, transition_origin) = match anchor.side {
        DiffSide::Old => (&anchor.base_oid, &transition.previous_base_oid),
        DiffSide::New => (&anchor.head_oid, &transition.previous_head_oid),
    };
    if anchor_origin.eq_ignore_ascii_case(transition_origin) {
        return Ok(());
    }
    Err(rejected(ReviewAnchorRejection::TransitionOriginMismatch))
}

fn next_path_for<'a>(anchor: &'a ReviewAnchor, transition: &'a HeadTransition) -> &'a str {
    let mapping =
        transition.renames.iter().find(|mapping| mapping.previous_path == anchor.file_path);
    match mapping {
        Some(mapping) => mapping.next_path.as_str(),
        None => anchor.file_path.as_str(),
    }
}

pub(crate) fn validate_anchor(anchor: &ReviewAnchor) -> Result<(), Error> {
    validated_anchor_path(&anchor.file_path)?;
    validated_oid(&anchor.base_oid)?;
    validated_oid(&anchor.head_oid)?;
    validated_digest(&anchor.context_hash)?;
    validated_digest(&anchor.target_hash)?;
    span_of(anchor.line_start, anchor.line_end)?;
    Ok(())
}

fn validate_transition(transition: &HeadTransition) -> Result<(), Error> {
    validated_oid(&transition.previous_base_oid)?;
    validated_oid(&transition.previous_head_oid)?;
    validated_oid(&transition.next_base_oid)?;
    validated_oid(&transition.next_head_oid)?;
    let mut sources: BTreeSet<&str> = BTreeSet::new();
    for mapping in &transition.renames {
        validated_anchor_path(&mapping.previous_path)?;
        validated_anchor_path(&mapping.next_path)?;
        if !sources.insert(mapping.previous_path.as_str()) {
            return Err(rejected(ReviewAnchorRejection::PathMappingAmbiguous));
        }
    }
    Ok(())
}

fn validated_anchor_path(path: &str) -> Result<(), Error> {
    validated_path(path).map_err(|_| rejected(ReviewAnchorRejection::FilePathInvalid))?;
    Ok(())
}

fn validated_oid(value: &str) -> Result<(), Error> {
    if crate::validation::is_full_oid_hex(value) {
        return Ok(());
    }
    Err(rejected(ReviewAnchorRejection::CommitIdentifierInvalid))
}

fn validated_digest(value: &str) -> Result<(), Error> {
    if value.len() == DIGEST_HEX_LEN && value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Ok(());
    }
    Err(rejected(ReviewAnchorRejection::ContentHashInvalid))
}

fn span_of(line_start: u32, line_end: u32) -> Result<usize, Error> {
    if line_start == 0 {
        return Err(rejected(ReviewAnchorRejection::LineRangeUnnumbered));
    }
    if line_end < line_start {
        return Err(rejected(ReviewAnchorRejection::LineRangeInverted));
    }
    let distance = line_end - line_start;
    if distance >= MAX_ANCHOR_SPAN_LINES {
        return Err(rejected(ReviewAnchorRejection::LineRangeTooLarge));
    }
    usize::try_from(distance + 1).map_err(|_| rejected(ReviewAnchorRejection::LineRangeTooLarge))
}

fn start_index_of(line_start: u32) -> Result<usize, Error> {
    if line_start == 0 {
        return Err(rejected(ReviewAnchorRejection::LineRangeUnnumbered));
    }
    usize::try_from(line_start - 1)
        .map_err(|_| rejected(ReviewAnchorRejection::LineRangeOutsideRevision))
}

fn line_number_of(index: usize) -> Result<u32, Error> {
    let line =
        index.checked_add(1).ok_or_else(|| rejected(ReviewAnchorRejection::RevisionTooLarge))?;
    u32::try_from(line).map_err(|_| rejected(ReviewAnchorRejection::RevisionTooLarge))
}

fn line_shift_between(previous_index: usize, next_index: usize) -> Result<i64, Error> {
    let previous = i64::try_from(previous_index)
        .map_err(|_| rejected(ReviewAnchorRejection::RevisionTooLarge))?;
    let next =
        i64::try_from(next_index).map_err(|_| rejected(ReviewAnchorRejection::RevisionTooLarge))?;
    next.checked_sub(previous).ok_or_else(|| rejected(ReviewAnchorRejection::RevisionTooLarge))
}

fn target_hash(window: &AnchorWindow<'_>) -> String {
    digest_groups(TARGET_HASH_DOMAIN, &[window.target])
}

fn context_hash(window: &AnchorWindow<'_>) -> String {
    digest_groups(CONTEXT_HASH_DOMAIN, &[window.leading, window.trailing])
}

fn digest_groups(domain: &str, groups: &[&[String]]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(domain.as_bytes());
    hasher.update([HASH_FIELD_TERMINATOR]);
    for group in groups {
        hasher.update(group.len().to_string().as_bytes());
        hasher.update([HASH_FIELD_TERMINATOR]);
        for line in group.iter() {
            hasher.update(line.as_bytes());
            hasher.update([HASH_FIELD_TERMINATOR]);
        }
    }
    hex_digest(&hasher.finalize())
}

fn hex_digest(bytes: &[u8]) -> String {
    let mut rendered = String::with_capacity(bytes.len() * HEX_CHARS_PER_BYTE);
    for byte in bytes {
        rendered.push_str(&format!("{byte:02x}"));
    }
    rendered
}

fn rejected(reason: ReviewAnchorRejection) -> Error {
    Error::ReviewAnchor { reason }
}
