use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use git2::{ErrorCode, FileFavor, ObjectType, Oid, Repository, Tree, TreeWalkMode};
use shared_errors::Error;

use super::{
    ConflictStages, ContentMergeRequest, ContentSide, FlatEntries, MODE_COMMIT, MODE_TREE,
    MergeAccumulator, MergeContext, OPERATION, blob_bytes, effective_marker_size, is_binary,
    merge_blob_content, path_text, renormalized, stage_entry,
};
use crate::merge_options::RenameMode;
use crate::repository::git_err;

// git defaults merge.renameLimit to 7000 (not diff.renameLimit's 1000)
// when neither it nor diff.renameLimit is configured; see git-config(1).
const DEFAULT_RENAME_LIMIT: usize = 7000;
const SIMILARITY_THRESHOLD: f32 = 0.5;

#[derive(Clone, Copy)]
enum Side {
    Ours,
    Theirs,
}

pub(super) struct DetectedRenames {
    pub(super) handled: BTreeSet<Vec<u8>>,
    ours: BTreeMap<Vec<u8>, Vec<u8>>,
    theirs: BTreeMap<Vec<u8>, Vec<u8>>,
}

pub(super) struct RenameInputs<'a> {
    pub(super) base: &'a FlatEntries,
    pub(super) ours: &'a FlatEntries,
    pub(super) theirs: &'a FlatEntries,
    pub(super) base_tree: &'a Tree<'a>,
    pub(super) ours_tree: &'a Tree<'a>,
    pub(super) theirs_tree: &'a Tree<'a>,
}

struct RenameCase<'a> {
    old: &'a [u8],
    new: &'a [u8],
    other_renames: &'a BTreeMap<Vec<u8>, Vec<u8>>,
}

pub(super) fn detect(
    repo: &Repository,
    options: &crate::merge_options::MergeOptions,
    base: &FlatEntries,
    ours: &FlatEntries,
    theirs: &FlatEntries,
) -> Result<DetectedRenames, Error> {
    if !renames_enabled(repo, options)? {
        return Ok(DetectedRenames {
            handled: BTreeSet::new(),
            ours: BTreeMap::new(),
            theirs: BTreeMap::new(),
        });
    }
    let limit = rename_limit(repo)?;
    let threshold = similarity_threshold(options);
    let ours_renames = detect_side(repo, base, ours, limit, threshold)?;
    let theirs_renames = detect_side(repo, base, theirs, limit, threshold)?;
    Ok(DetectedRenames { handled: BTreeSet::new(), ours: ours_renames, theirs: theirs_renames })
}

fn renames_enabled(
    repo: &Repository,
    options: &crate::merge_options::MergeOptions,
) -> Result<bool, Error> {
    match options.renames {
        RenameMode::Disabled => return Ok(false),
        RenameMode::Enabled(_) => return Ok(true),
        RenameMode::Unspecified => {}
    }
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    match config.get_bool("merge.renames") {
        Ok(value) => Ok(value),
        Err(error) if error.code() == ErrorCode::NotFound => {
            match config.get_bool("diff.renames") {
                Ok(value) => Ok(value),
                Err(error) if error.code() == ErrorCode::NotFound => Ok(true),
                Err(error) => Err(git_err(OPERATION, error)),
            }
        }
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn similarity_threshold(options: &crate::merge_options::MergeOptions) -> f32 {
    match options.renames {
        RenameMode::Enabled(Some(value)) => rename_percent_fraction(value),
        _ => SIMILARITY_THRESHOLD,
    }
}

// A bare find-renames=<n> (no `%`) reads as a decimal fraction before n's
// own digits: =5 is .5 (50%), =100 is .100 (10%). NGG-4248 (review B Low1).
fn rename_percent_fraction(value: u16) -> f32 {
    if value == 0 {
        return 0.0;
    }
    let digits = value.to_string().len() as i32;
    f32::from(value) / 10f32.powi(digits)
}

fn rename_limit(repo: &Repository) -> Result<usize, Error> {
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    match config.get_i64("merge.renameLimit") {
        Ok(value) if value > 0 => Ok(value as usize),
        Ok(_) => fallback_rename_limit(&config),
        Err(error) if error.code() == ErrorCode::NotFound => fallback_rename_limit(&config),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn fallback_rename_limit(config: &git2::Config) -> Result<usize, Error> {
    match config.get_i64("diff.renameLimit") {
        Ok(value) if value > 0 => Ok(value as usize),
        Ok(_) => Ok(DEFAULT_RENAME_LIMIT),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(DEFAULT_RENAME_LIMIT),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DirectoryRenamePolicy {
    Conflict,
    Apply,
    Disabled,
}

fn directory_rename_policy(repo: &Repository) -> Result<DirectoryRenamePolicy, Error> {
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    match config.get_string("merge.directoryRenames") {
        Ok(value) => Ok(match value.as_str() {
            "true" => DirectoryRenamePolicy::Apply,
            "false" => DirectoryRenamePolicy::Disabled,
            _ => DirectoryRenamePolicy::Conflict,
        }),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(DirectoryRenamePolicy::Conflict),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn detect_side(
    repo: &Repository,
    base: &FlatEntries,
    target: &FlatEntries,
    limit: usize,
    threshold: f32,
) -> Result<BTreeMap<Vec<u8>, Vec<u8>>, Error> {
    // A gitlink's oid names a submodule commit, never a blob; neither match
    // pass below may look it up as one. NGG-4248 (review B H4).
    let mut deleted: Vec<Vec<u8>> = base
        .keys()
        .filter(|path| !target.contains_key(*path))
        .filter(|path| !is_gitlink(base, path))
        .cloned()
        .collect();
    let added: Vec<Vec<u8>> = target
        .keys()
        .filter(|path| !base.contains_key(*path))
        .filter(|path| !is_gitlink(target, path))
        .cloned()
        .collect();
    let mut renamed = BTreeMap::new();
    let mut remaining_added: BTreeSet<Vec<u8>> = added.iter().cloned().collect();
    let mut by_oid: BTreeMap<Oid, Vec<Vec<u8>>> = BTreeMap::new();
    for path in &remaining_added {
        if let Some((oid, _)) = target.get(path) {
            by_oid.entry(*oid).or_default().push(path.clone());
        }
    }
    deleted.retain(|old| {
        let Some((oid, _)) = base.get(old) else { return true };
        match by_oid.get(oid) {
            Some(candidates) if candidates.len() == 1 => {
                let new = candidates[0].clone();
                if remaining_added.remove(&new) {
                    renamed.insert(old.clone(), new);
                    return false;
                }
                true
            }
            _ => true,
        }
    });
    if deleted.len().saturating_mul(remaining_added.len()) > limit.saturating_mul(limit) {
        return Ok(renamed);
    }
    let remaining_added: Vec<Vec<u8>> = remaining_added.into_iter().collect();
    // Each added candidate is chunked once and kept as a table; a deleted
    // path scores against every table without re-reading. NGG-4248 (M8/M10).
    let mut new_tables: Vec<(&Vec<u8>, ChunkTable)> = Vec::new();
    for new in &remaining_added {
        let Some((new_oid, _)) = target.get(new) else { continue };
        let new_bytes = blob_bytes(repo, *new_oid)?;
        if is_binary(&new_bytes) {
            continue;
        }
        new_tables.push((new, chunk_table(&new_bytes)));
    }
    let mut scored: Vec<(f32, Vec<u8>, Vec<u8>)> = Vec::new();
    for old in &deleted {
        let Some((old_oid, _)) = base.get(old) else { continue };
        let old_bytes = blob_bytes(repo, *old_oid)?;
        if is_binary(&old_bytes) {
            continue;
        }
        for (new, table) in &new_tables {
            let score = similarity_against_table(&old_bytes, table);
            if score >= threshold {
                scored.push((score, old.clone(), (*new).clone()));
            }
        }
    }
    scored.sort_by(|left, right| right.0.total_cmp(&left.0));
    let mut used_old: BTreeSet<Vec<u8>> = BTreeSet::new();
    let mut used_new: BTreeSet<Vec<u8>> = BTreeSet::new();
    for (_, old, new) in scored {
        if used_old.contains(&old) || used_new.contains(&new) {
            continue;
        }
        used_old.insert(old.clone());
        used_new.insert(new.clone());
        renamed.insert(old, new);
    }
    Ok(renamed)
}

fn is_gitlink(entries: &FlatEntries, path: &[u8]) -> bool {
    entries.get(path).is_some_and(|(_, mode)| *mode == MODE_COMMIT)
}

// A line-count ratio treats one very long line as a single unit; git
// instead tracks matching bytes, so a small edit in a long line still
// scores similar. NGG-4248 (review B M3), proof in exp-fixB2/rn5-6.
const SIMILARITY_CHUNK_BYTES: usize = 32;

struct ChunkTable {
    counts: BTreeMap<Vec<u8>, i32>,
    len: usize,
}

fn chunk_table(bytes: &[u8]) -> ChunkTable {
    let mut counts: BTreeMap<Vec<u8>, i32> = BTreeMap::new();
    for chunk in bytes.chunks(SIMILARITY_CHUNK_BYTES) {
        *counts.entry(chunk.to_vec()).or_insert(0) += 1;
    }
    ChunkTable { counts, len: bytes.len() }
}

// Scores against a cached, read-only table (shared across every candidate
// on the other side) instead of rebuilding it per pair; the per-candidate
// `used` budget stays bounded by `old_bytes`, never by the cached side.
fn similarity_against_table(old_bytes: &[u8], table: &ChunkTable) -> f32 {
    let denom = old_bytes.len().max(table.len);
    if denom == 0 {
        return 1.0;
    }
    let mut used: BTreeMap<&[u8], i32> = BTreeMap::new();
    let mut common_bytes = 0usize;
    for chunk in old_bytes.chunks(SIMILARITY_CHUNK_BYTES) {
        let already_used = used.get(chunk).copied().map_or(0, |value| value);
        let available = table.counts.get(chunk).copied().map_or(0, |value| value) - already_used;
        if available > 0 {
            *used.entry(chunk).or_insert(0) += 1;
            common_bytes += chunk.len();
        }
    }
    common_bytes as f32 / denom as f32
}

pub(super) fn apply(
    ctx: &MergeContext<'_>,
    renamed: &mut DetectedRenames,
    inputs: &RenameInputs<'_>,
    paths: &mut BTreeSet<Vec<u8>>,
    acc: &mut MergeAccumulator<'_>,
) -> Result<(), Error> {
    let ours_renames = renamed.ours.clone();
    let theirs_renames = renamed.theirs.clone();
    for (old, new) in &ours_renames {
        let case = RenameCase { old, new, other_renames: &theirs_renames };
        process_one_rename(ctx, Side::Ours, case, inputs, renamed, acc)?;
    }
    for (old, new) in &theirs_renames {
        if ours_renames.contains_key(old) {
            continue;
        }
        let case = RenameCase { old, new, other_renames: &ours_renames };
        process_one_rename(ctx, Side::Theirs, case, inputs, renamed, acc)?;
    }
    apply_directory_rename_inference(ctx, &ours_renames, &theirs_renames, inputs, renamed, acc)?;
    paths.retain(|path| !renamed.handled.contains(path));
    Ok(())
}

fn process_one_rename(
    ctx: &MergeContext<'_>,
    side: Side,
    case: RenameCase<'_>,
    inputs: &RenameInputs<'_>,
    renamed: &mut DetectedRenames,
    acc: &mut MergeAccumulator<'_>,
) -> Result<(), Error> {
    let RenameCase { old, new, other_renames } = case;
    let (mover_flat, other_flat) = match side {
        Side::Ours => (inputs.ours, inputs.theirs),
        Side::Theirs => (inputs.theirs, inputs.ours),
    };
    let Some(base_entry) = inputs.base.get(old).copied() else {
        return Ok(());
    };
    let Some(moved_entry) = mover_flat.get(new).copied() else {
        return Ok(());
    };
    if let Some(other_new) = other_renames.get(old) {
        renamed.handled.insert(old.to_vec());
        if other_new.as_slice() == new {
            let Some(other_entry) = other_flat.get(new).copied() else {
                return Ok(());
            };
            renamed.handled.insert(new.to_vec());
            return merge_renamed(ctx, new, Some(base_entry), side, moved_entry, other_entry, acc);
        }
        renamed.handled.insert(new.to_vec());
        renamed.handled.insert(other_new.clone());
        let Some(other_entry) = other_flat.get(other_new.as_slice()).copied() else {
            return Ok(());
        };
        acc.result.insert(new.to_vec(), moved_entry);
        acc.result.insert(other_new.clone(), other_entry);
        if ctx.recording() {
            let (mover_label, other_label) = labels(ctx, side);
            acc.messages.push(format!(
                "CONFLICT (rename/rename): {} renamed to {} in {mover_label} and to {} in {other_label}.",
                path_text(old),
                path_text(new),
                path_text(other_new),
            ));
            acc.conflicts.push(ConflictStages {
                path: old.to_vec(),
                entries: [stage_entry(Some(base_entry)), None, None],
            });
            // The two new names stay in the result tree for checkout, each
            // a single-sided conflict stage, not a clean entry; NGG-4248.
            let (mover_entries, other_entries) = match side {
                Side::Ours => (
                    [None, stage_entry(Some(moved_entry)), None],
                    [None, None, stage_entry(Some(other_entry))],
                ),
                Side::Theirs => (
                    [None, None, stage_entry(Some(moved_entry))],
                    [None, stage_entry(Some(other_entry)), None],
                ),
            };
            acc.conflicts.push(ConflictStages { path: new.to_vec(), entries: mover_entries });
            acc.conflicts.push(ConflictStages { path: other_new.clone(), entries: other_entries });
        }
        return Ok(());
    }
    let other_has_new = other_flat.contains_key(new) && !inputs.base.contains_key(new);
    if other_has_new {
        let Some(other_entry) = other_flat.get(new).copied() else {
            return Ok(());
        };
        renamed.handled.insert(old.to_vec());
        renamed.handled.insert(new.to_vec());
        if ctx.recording() {
            let (mover_label, other_label) = labels(ctx, side);
            acc.messages.push(format!(
                "CONFLICT (rename/add): {} renamed to {} in {mover_label}. {} added in {other_label}.",
                path_text(old),
                path_text(new),
                path_text(new),
            ));
        }
        return merge_renamed(ctx, new, None, side, moved_entry, other_entry, acc);
    }
    let other_old = other_flat.get(old).copied();
    renamed.handled.insert(old.to_vec());
    renamed.handled.insert(new.to_vec());
    match other_old {
        None => {
            if ctx.recording() {
                let (mover_label, other_label) = labels(ctx, side);
                acc.messages.push(format!(
                    "CONFLICT (rename/delete): {} renamed to {} in {mover_label}, but deleted in {other_label}.",
                    path_text(old),
                    path_text(new),
                ));
                let moved = stage_entry(Some(moved_entry));
                let entries = match side {
                    Side::Ours => [stage_entry(Some(base_entry)), moved, None],
                    Side::Theirs => [stage_entry(Some(base_entry)), None, moved],
                };
                acc.conflicts.push(ConflictStages { path: new.to_vec(), entries });
            }
            acc.result.insert(new.to_vec(), moved_entry);
            Ok(())
        }
        Some(other_entry) if other_entry == base_entry => {
            acc.result.insert(new.to_vec(), moved_entry);
            if ctx.recording() {
                acc.messages.push(format!("Auto-merging {}", path_text(new)));
            }
            Ok(())
        }
        Some(other_entry) => {
            merge_renamed(ctx, new, Some(base_entry), side, moved_entry, other_entry, acc)
        }
    }
}

fn labels<'a>(ctx: &MergeContext<'a>, side: Side) -> (&'a str, &'a str) {
    match side {
        Side::Ours => (ctx.our_label, ctx.their_label),
        Side::Theirs => (ctx.their_label, ctx.our_label),
    }
}

fn merge_renamed(
    ctx: &MergeContext<'_>,
    result_path: &[u8],
    base_entry: Option<(Oid, i32)>,
    side: Side,
    moved_entry: (Oid, i32),
    other_entry: (Oid, i32),
    acc: &mut MergeAccumulator<'_>,
) -> Result<(), Error> {
    let (ours_entry, theirs_entry) = match side {
        Side::Ours => (moved_entry, other_entry),
        Side::Theirs => (other_entry, moved_entry),
    };
    let (ours_oid, ours_mode) = ours_entry;
    let (theirs_oid, theirs_mode) = theirs_entry;
    let favor = ctx.options.file_favor;
    let ours_bytes = renormalized(ctx, result_path, blob_bytes(ctx.repo, ours_oid)?)?;
    let theirs_bytes = renormalized(ctx, result_path, blob_bytes(ctx.repo, theirs_oid)?)?;
    if favor == FileFavor::Normal && (is_binary(&ours_bytes) || is_binary(&theirs_bytes)) {
        if !ctx.recording() {
            acc.result.insert(result_path.to_vec(), ours_entry);
            return Ok(());
        }
        acc.messages
            .push(format!("CONFLICT (binary): Merge conflict in {}", path_text(result_path)));
        acc.conflicts.push(ConflictStages {
            path: result_path.to_vec(),
            entries: [
                stage_entry(base_entry),
                stage_entry(Some(ours_entry)),
                stage_entry(Some(theirs_entry)),
            ],
        });
        acc.result.insert(result_path.to_vec(), ours_entry);
        return Ok(());
    }
    let base_bytes = match base_entry {
        Some((oid, _)) => Some(renormalized(ctx, result_path, blob_bytes(ctx.repo, oid)?)?),
        None => None,
    };
    let marker_size = effective_marker_size(ctx, result_path)?;
    let merged = merge_blob_content(&ContentMergeRequest {
        path: result_path,
        base: ContentSide { bytes: base_bytes.as_deref(), label: ctx.base_label },
        ours: ContentSide { bytes: Some(&ours_bytes), label: ctx.our_label },
        theirs: ContentSide { bytes: Some(&theirs_bytes), label: ctx.their_label },
        style: ctx.style,
        marker_size,
        favor,
        diff_algorithm: ctx.options.diff_algorithm,
        whitespace: ctx.options.whitespace,
    })?;
    let blob_oid = ctx.repo.blob(&merged.content).map_err(|error| git_err(OPERATION, error))?;
    // A mode change on the side that kept the content unchanged by the
    // rename must not be silently dropped; see NGG-4248 (review B M9).
    let merged_mode = match base_entry {
        Some((_, base_mode)) if ours_mode == base_mode && theirs_mode != base_mode => theirs_mode,
        _ => ours_mode,
    };
    acc.result.insert(result_path.to_vec(), (blob_oid, merged_mode));
    if !ctx.recording() {
        return Ok(());
    }
    if merged.clean {
        acc.messages.push(format!("Auto-merging {}", path_text(result_path)));
    } else {
        let tag = if base_entry.is_none() { "add/add" } else { "content" };
        acc.messages
            .push(format!("CONFLICT ({tag}): Merge conflict in {}", path_text(result_path)));
        acc.conflicts.push(ConflictStages {
            path: result_path.to_vec(),
            entries: [
                stage_entry(base_entry),
                stage_entry(Some((ours_oid, ours_mode))),
                stage_entry(Some((theirs_oid, theirs_mode))),
            ],
        });
    }
    Ok(())
}

fn apply_directory_rename_inference(
    ctx: &MergeContext<'_>,
    ours_renames: &BTreeMap<Vec<u8>, Vec<u8>>,
    theirs_renames: &BTreeMap<Vec<u8>, Vec<u8>>,
    inputs: &RenameInputs<'_>,
    renamed: &mut DetectedRenames,
    acc: &mut MergeAccumulator<'_>,
) -> Result<(), Error> {
    let policy = directory_rename_policy(ctx.repo)?;
    if policy == DirectoryRenamePolicy::Disabled {
        return Ok(());
    }
    apply_directory_rename_side(ctx, Side::Ours, ours_renames, inputs, policy, renamed, acc)?;
    apply_directory_rename_side(ctx, Side::Theirs, theirs_renames, inputs, policy, renamed, acc)
}

fn apply_directory_rename_side(
    ctx: &MergeContext<'_>,
    side: Side,
    mover_renames: &BTreeMap<Vec<u8>, Vec<u8>>,
    inputs: &RenameInputs<'_>,
    policy: DirectoryRenamePolicy,
    renamed: &mut DetectedRenames,
    acc: &mut MergeAccumulator<'_>,
) -> Result<(), Error> {
    let mover_tree = match side {
        Side::Ours => inputs.ours_tree,
        Side::Theirs => inputs.theirs_tree,
    };
    let majority =
        inferred_directory_renames(ctx.repo, mover_renames, inputs.base_tree, mover_tree)?;
    if majority.is_empty() {
        return Ok(());
    }
    let other_flat = match side {
        Side::Ours => inputs.theirs,
        Side::Theirs => inputs.ours,
    };
    let mover_label = match side {
        Side::Ours => ctx.our_label,
        Side::Theirs => ctx.their_label,
    };
    let other_label = match side {
        Side::Ours => ctx.their_label,
        Side::Theirs => ctx.our_label,
    };
    for path in other_flat.keys() {
        if inputs.base.contains_key(path) || renamed.handled.contains(path) {
            continue;
        }
        let Some(dir_separator) = path.iter().rposition(|&byte| byte == b'/') else {
            continue;
        };
        let old_dir = &path[..dir_separator];
        let Some(new_dir) = majority.get(old_dir) else {
            continue;
        };
        let Some(entry) = other_flat.get(path).copied() else {
            continue;
        };
        let mut new_path = new_dir.clone();
        new_path.push(b'/');
        new_path.extend_from_slice(&path[dir_separator + 1..]);
        match policy {
            DirectoryRenamePolicy::Apply => {
                renamed.handled.insert(path.clone());
                renamed.handled.insert(new_path.clone());
                acc.result.insert(new_path.clone(), entry);
                if ctx.recording() {
                    acc.messages.push(format!(
                        "Path updated: {} added in a directory renamed in {mover_label}; moving to {}.",
                        path_text(path),
                        path_text(&new_path),
                    ));
                }
            }
            DirectoryRenamePolicy::Conflict => {
                renamed.handled.insert(path.clone());
                if ctx.recording() {
                    acc.messages.push(format!(
                        "CONFLICT (file location): {} added in {other_label} inside a directory that was renamed in {mover_label}, suggesting it should perhaps be moved to {}.",
                        path_text(path),
                        path_text(&new_path),
                    ));
                    let entries = match side {
                        Side::Ours => [None, None, stage_entry(Some(entry))],
                        Side::Theirs => [None, stage_entry(Some(entry)), None],
                    };
                    acc.conflicts.push(ConflictStages { path: new_path.clone(), entries });
                }
                renamed.handled.insert(new_path.clone());
                acc.result.insert(new_path.clone(), entry);
            }
            DirectoryRenamePolicy::Disabled => {}
        }
    }
    Ok(())
}

// A directory rename is inferred only when none of its original files
// remain at the old path, never from a partial move. NGG-4248 (B H3).
fn inferred_directory_renames(
    repo: &Repository,
    renames: &BTreeMap<Vec<u8>, Vec<u8>>,
    base_tree: &Tree<'_>,
    mover_tree: &Tree<'_>,
) -> Result<BTreeMap<Vec<u8>, Vec<u8>>, Error> {
    let mut per_old_dir: BTreeMap<Vec<u8>, BTreeMap<Vec<u8>, usize>> = BTreeMap::new();
    for (old, new) in renames {
        let Some(old_separator) = old.iter().rposition(|&byte| byte == b'/') else {
            continue;
        };
        let Some(new_separator) = new.iter().rposition(|&byte| byte == b'/') else {
            continue;
        };
        let old_dir = old[..old_separator].to_vec();
        let new_dir = new[..new_separator].to_vec();
        if old_dir == new_dir {
            continue;
        }
        *per_old_dir.entry(old_dir).or_default().entry(new_dir).or_insert(0) += 1;
    }
    let mut result = BTreeMap::new();
    for (old_dir, candidates) in per_old_dir {
        if directory_still_populated(repo, base_tree, mover_tree, &old_dir)? {
            continue;
        }
        let total: usize = candidates.values().sum();
        if let Some((best_dir, best_count)) = candidates.into_iter().max_by_key(|(_, count)| *count)
            && best_count * 2 > total
        {
            result.insert(old_dir, best_dir);
        }
    }
    Ok(result)
}

// Scoped to the renamed directory's own base subtree, not a full-repo
// flatten; any original file still at its base path there blocks the
// inference (a partial move). NGG-4248 (B H3).
fn directory_still_populated(
    repo: &Repository,
    base_tree: &Tree<'_>,
    mover_tree: &Tree<'_>,
    dir: &[u8],
) -> Result<bool, Error> {
    let entry = base_tree
        .get_path(Path::new(OsStr::from_bytes(dir)))
        .map_err(|error| git_err(OPERATION, error))?;
    if entry.filemode() != MODE_TREE {
        return Ok(false);
    }
    let subtree = repo.find_tree(entry.id()).map_err(|error| git_err(OPERATION, error))?;
    let mut populated = false;
    subtree
        .walk(TreeWalkMode::PreOrder, |root, child| {
            if child.kind() == Some(ObjectType::Tree) {
                return 0;
            }
            let mut full = dir.to_vec();
            full.push(b'/');
            full.extend_from_slice(root.as_bytes());
            full.extend_from_slice(child.name_bytes());
            if let Ok(mover_entry) = mover_tree.get_path(Path::new(OsStr::from_bytes(&full)))
                && mover_entry.id() == child.id()
                && mover_entry.filemode() == child.filemode()
            {
                populated = true;
            }
            0
        })
        .map_err(|error| git_err(OPERATION, error))?;
    Ok(populated)
}
