mod content;
mod renames;
pub mod rerere;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use git2::{ErrorCode, FileFavor, ObjectType, Oid, Repository, Tree, TreeWalkMode};
use shared_errors::Error;

use content::{
    ConflictStyle, ContentMergeRequest, ContentSide, MODE_BLOB, MODE_COMMIT, MODE_EXECUTABLE,
    MODE_TREE, MergeAttribute, blob_bytes, conflict_style_from_config, driver_command, is_binary,
    marker_size_for, merge_attribute_for, merge_blob_content,
};

use crate::GitEnvironmentPolicy;
use crate::discard::index_entry;
use crate::index_lock_retry::{IndexAttempt, SystemIndexLockWait, retry_index_lock};
use crate::programs::merge_driver::{DriverOutcome, DriverRequest, run_driver};
use crate::repository::git_err;
use crate::tree_switch::{self, IgnoredFiles};

const OPERATION: &str = "tree_merge";
const STAGE_SHIFT: u16 = 12;
const INDEX_STAGE_MASK: u16 = 0x3000;
const EMPTY_BASE_LABEL: &str = "merged common ancestors";
const NO_MERGE_BASE_COMMITS: &str = "merge base commit list is empty";
const SHORT_LABEL_LEN: usize = 7;
const MARKER_SIZE_DEPTH_STEP: u16 = 2;
const MAX_VIRTUAL_BASE_DEPTH: u16 = 64;
const VIRTUAL_BASE_DEPTH_EXCEEDED: &str = "merge base recursion exceeded the depth limit";

pub(crate) struct MergeSide {
    pub(crate) tree: Oid,
    pub(crate) label: String,
}

pub(crate) enum MergeBase {
    Tree { tree: Oid, label: String },
    Commits(Vec<Oid>),
}

pub(crate) struct MergeRequest {
    pub(crate) base: MergeBase,
    pub(crate) ours: MergeSide,
    pub(crate) theirs: MergeSide,
    pub(crate) options: crate::merge_options::MergeOptions,
}

pub(crate) struct ConflictStages {
    pub(crate) path: Vec<u8>,
    pub(crate) entries: [Option<(u32, Oid)>; 3],
}

pub(crate) struct TreeMerge {
    pub(crate) tree: Oid,
    pub(crate) conflicts: Vec<ConflictStages>,
    pub(crate) messages: Vec<String>,
}

type FlatEntries = BTreeMap<Vec<u8>, (Oid, i32)>;

struct MergeContext<'a> {
    repo: &'a Repository,
    policy: GitEnvironmentPolicy,
    style: ConflictStyle,
    our_label: &'a str,
    their_label: &'a str,
    base_label: &'a str,
    checkpoint: &'a dyn Fn() -> Result<(), Error>,
    depth: u16,
    options: &'a crate::merge_options::MergeOptions,
}

impl MergeContext<'_> {
    fn recording(&self) -> bool {
        self.depth == 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PathEntries {
    base: Option<(Oid, i32)>,
    ours: Option<(Oid, i32)>,
    theirs: Option<(Oid, i32)>,
}

// Groups the two content sides so content_merge_and_record stays under
// clippy's argument-count lint once it also takes the merged mode.
struct ContentBytes<'a> {
    ours: &'a [u8],
    theirs: &'a [u8],
}

struct MergeAccumulator<'a> {
    result: &'a mut FlatEntries,
    conflicts: &'a mut Vec<ConflictStages>,
    messages: &'a mut Vec<String>,
}

pub(crate) fn merge_trees(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    request: &MergeRequest,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<TreeMerge, Error> {
    crate::promisor::attach(repo, policy)?;
    merge_trees_at_depth(repo, policy, request, 0, checkpoint)
}

fn merge_trees_at_depth(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    request: &MergeRequest,
    depth: u16,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<TreeMerge, Error> {
    let (base_tree, base_label) =
        resolve_base(repo, policy, &request.base, &request.options, depth, checkpoint)?;
    let ours_tree = find_tree(repo, request.ours.tree)?;
    let theirs_tree = find_tree(repo, request.theirs.tree)?;
    let style = conflict_style_from_config(repo)?;
    // Subtree-shift guessing needs every path on both sides to score the
    // best prefix, so only that rare, explicit option pays for a full
    // walk; an ordinary merge costs by the touched paths. NGG-4248.
    let use_overlay = !(depth == 0 && request.options.subtree_shift.is_some());
    let (base_entries, ours_entries, theirs_entries) = if use_overlay {
        let touched = diff_touched_entries(repo, &base_tree, &ours_tree, &theirs_tree)?;
        (touched.base, touched.ours, touched.theirs)
    } else {
        let base_entries_unshifted = flatten_tree(&base_tree)?;
        let ours_entries = flatten_tree(&ours_tree)?;
        let theirs_entries_unshifted = flatten_tree(&theirs_tree)?;
        let shift = request.options.subtree_shift.as_deref().and_then(|requested| {
            resolve_subtree_shift(&ours_entries, &theirs_entries_unshifted, requested)
        });
        match &shift {
            Some(shift) => (
                shift_entries(&base_entries_unshifted, shift),
                ours_entries,
                shift_entries(&theirs_entries_unshifted, shift),
            ),
            None => (base_entries_unshifted, ours_entries, theirs_entries_unshifted),
        }
    };
    let mut renamed =
        renames::detect(repo, &request.options, &base_entries, &ours_entries, &theirs_entries)?;
    let touched_keys: BTreeSet<Vec<u8>> = base_entries
        .keys()
        .chain(ours_entries.keys())
        .chain(theirs_entries.keys())
        .cloned()
        .collect();
    let mut paths = touched_keys.clone();
    let mut result: FlatEntries = BTreeMap::new();
    let mut conflicts = Vec::new();
    let mut messages = Vec::new();
    let ctx = MergeContext {
        repo,
        policy,
        style,
        our_label: &request.ours.label,
        their_label: &request.theirs.label,
        base_label: &base_label,
        checkpoint,
        depth,
        options: &request.options,
    };
    let mut acc = MergeAccumulator {
        result: &mut result,
        conflicts: &mut conflicts,
        messages: &mut messages,
    };
    let rename_inputs = renames::RenameInputs {
        base: &base_entries,
        ours: &ours_entries,
        theirs: &theirs_entries,
        base_tree: &base_tree,
        ours_tree: &ours_tree,
        theirs_tree: &theirs_tree,
    };
    renames::apply(&ctx, &mut renamed, &rename_inputs, &mut paths, &mut acc)?;
    for path in &paths {
        checkpoint()?;
        if renamed.handled.contains(path.as_slice()) {
            continue;
        }
        let entries = PathEntries {
            base: base_entries.get(path).copied(),
            ours: ours_entries.get(path).copied(),
            theirs: theirs_entries.get(path).copied(),
        };
        classify_path(&ctx, path, entries, &mut acc)?;
    }
    resolve_type_clashes(&ctx, &ours_entries, &mut acc);
    let tree = if use_overlay {
        let mut overlay_paths = touched_keys;
        overlay_paths.extend(result.keys().cloned());
        let overlay: BTreeMap<Vec<u8>, Option<(Oid, i32)>> = overlay_paths
            .into_iter()
            .map(|path| {
                let value = result.get(&path).copied();
                (path, value)
            })
            .collect();
        build_overlay_tree(repo, &ours_tree, &overlay)?
    } else {
        build_tree(repo, &result)?
    };
    Ok(TreeMerge { tree, conflicts, messages })
}

pub(crate) fn apply_merge(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    head: Oid,
    merge: &TreeMerge,
    ignored: IgnoredFiles,
) -> Result<(), Error> {
    apply_merge_worktree(repo, policy, head, merge, ignored)?;
    apply_merge_conflicts(repo, policy, merge)
}

// Split out so MERGE_HEAD is written only once the worktree update
// succeeds, matching git's no-state-on-early-refusal. NGG-4248 (B/D H2).
pub(crate) fn apply_merge_worktree(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    head: Oid,
    merge: &TreeMerge,
    ignored: IgnoredFiles,
) -> Result<(), Error> {
    let conflicted: BTreeSet<Vec<u8>> =
        merge.conflicts.iter().map(|conflict| conflict.path.clone()).collect();
    tree_switch::switch_tree_forcing(repo, policy, Some(head), merge.tree, ignored, &conflicted)?;
    if merge.conflicts.is_empty() {
        return Ok(());
    }
    // git writes AUTO_MERGE for a conflicted ort-strategy merge only, never a
    // clean one; see NGG-4248 (review B/D new Low 3), proof in
    // exp-fixB3/repo6 (clean merge leaves no AUTO_MERGE file).
    crate::operation_state::write_worktree_ref(
        repo,
        policy,
        crate::operation_state::WorktreeRef::AutoMerge,
        merge.tree,
    )
}

pub(crate) fn apply_merge_conflicts(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    merge: &TreeMerge,
) -> Result<(), Error> {
    if merge.conflicts.is_empty() {
        return Ok(());
    }
    let repo_path = tree_switch::workdir_path(repo)?;
    retry_index_lock(&repo_path, &mut SystemIndexLockWait, &|| Ok(()), || {
        let mut index = repo.index().map_err(|error| git_err(OPERATION, error))?;
        index.read(true).map_err(|error| git_err(OPERATION, error))?;
        // ignore_case folds two paths that differ only in case onto one
        // entry per stage, dropping a conflict side on a case-sensitive
        // disk; git itself keeps both. See NGG-4248.
        index.set_ignores_case(false).map_err(|error| git_err(OPERATION, error))?;
        for conflict in &merge.conflicts {
            let native = Path::new(OsStr::from_bytes(&conflict.path));
            for stage in 0..=3 {
                match index.remove(native, stage) {
                    Ok(()) => {}
                    Err(error) if error.code() == ErrorCode::NotFound => {}
                    Err(error) => return Err(git_err(OPERATION, error)),
                }
            }
            for (slot, entry) in conflict.entries.iter().enumerate() {
                if let Some((mode, oid)) = entry {
                    let stage_bits = (slot as u16 + 1) << STAGE_SHIFT;
                    let mut owned = index_entry(conflict.path.clone(), *oid, *mode);
                    owned.flags = (owned.flags & !INDEX_STAGE_MASK) | stage_bits;
                    index.add(&owned).map_err(|error| git_err(OPERATION, error))?;
                }
            }
        }
        match index.write() {
            Ok(()) => Ok(IndexAttempt::Complete(())),
            Err(error) if error.code() == ErrorCode::Locked => Ok(IndexAttempt::Locked),
            Err(error) => Err(git_err(OPERATION, error)),
        }
    })?;
    tree_switch::notify_index_changed(repo, policy, true, false)?;
    match rerere::run(repo, policy) {
        Ok(messages) => {
            for message in messages {
                tracing::info!(%message, "rerere");
            }
        }
        Err(error) => tracing::warn!(%error, "rerere cache ignored"),
    }
    Ok(())
}

fn resolve_base<'repo>(
    repo: &'repo Repository,
    policy: GitEnvironmentPolicy,
    base: &MergeBase,
    options: &crate::merge_options::MergeOptions,
    depth: u16,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(Tree<'repo>, String), Error> {
    match base {
        MergeBase::Tree { tree, label } => Ok((find_tree(repo, *tree)?, label.clone())),
        MergeBase::Commits(commits) => {
            let (tree_oid, label) =
                virtual_base(repo, policy, commits, options, depth, checkpoint)?;
            Ok((find_tree(repo, tree_oid)?, label))
        }
    }
}

fn virtual_base(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    commits: &[Oid],
    options: &crate::merge_options::MergeOptions,
    depth: u16,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(Oid, String), Error> {
    if depth > MAX_VIRTUAL_BASE_DEPTH {
        return Err(Error::Validation { reason: VIRTUAL_BASE_DEPTH_EXCEEDED.to_owned() });
    }
    if commits.is_empty() {
        return Ok((write_empty_tree(repo)?, String::new()));
    }
    if commits.len() == 1 {
        return Ok((commit_tree_oid(repo, commits[0])?, short_label(commits[0])));
    }
    checkpoint()?;
    let inner_bases = repo.merge_bases_many(commits).map_err(|error| git_err(OPERATION, error))?;
    let inner: Vec<Oid> = inner_bases.to_vec();
    let (inner_tree_oid, inner_label) = if inner.len() >= commits.len() {
        (write_empty_tree(repo)?, String::new())
    } else {
        virtual_base(repo, policy, &inner, options, depth + 1, checkpoint)?
    };
    let mut remaining = commits.iter();
    let Some(&first) = remaining.next() else {
        return Err(Error::Validation { reason: NO_MERGE_BASE_COMMITS.to_owned() });
    };
    let mut tree_oid = commit_tree_oid(repo, first)?;
    let mut label = short_label(first);
    for &next in remaining {
        checkpoint()?;
        let next_tree_oid = commit_tree_oid(repo, next)?;
        if next_tree_oid == tree_oid {
            continue;
        }
        let request = MergeRequest {
            base: MergeBase::Tree { tree: inner_tree_oid, label: inner_label.clone() },
            ours: MergeSide { tree: tree_oid, label: label.clone() },
            theirs: MergeSide { tree: next_tree_oid, label: short_label(next) },
            options: options.clone(),
        };
        let synthesized = merge_trees_at_depth(repo, policy, &request, depth + 1, checkpoint)?;
        tree_oid = synthesized.tree;
        label = EMPTY_BASE_LABEL.to_owned();
    }
    Ok((tree_oid, label))
}

fn commit_tree_oid(repo: &Repository, commit: Oid) -> Result<Oid, Error> {
    match repo.find_commit(commit) {
        Ok(found) => Ok(found.tree_id()),
        Err(error) => Err(tree_switch::object_lookup_error(repo, commit, OPERATION, error)?),
    }
}

fn write_empty_tree(repo: &Repository) -> Result<Oid, Error> {
    repo.treebuilder(None)
        .and_then(|builder| builder.write())
        .map_err(|error| git_err(OPERATION, error))
}

fn short_label(oid: Oid) -> String {
    oid.to_string().chars().take(SHORT_LABEL_LEN).collect()
}

fn find_tree(repo: &Repository, oid: Oid) -> Result<Tree<'_>, Error> {
    match repo.find_object(oid, None).and_then(|object| object.peel_to_tree()) {
        Ok(tree) => Ok(tree),
        Err(error) => Err(tree_switch::object_lookup_error(repo, oid, OPERATION, error)?),
    }
}

fn flatten_tree(tree: &Tree<'_>) -> Result<FlatEntries, Error> {
    let mut entries = FlatEntries::new();
    tree.walk(TreeWalkMode::PreOrder, |root, entry| {
        if entry.kind() == Some(ObjectType::Tree) {
            return 0;
        }
        let mut full = root.as_bytes().to_vec();
        full.extend_from_slice(entry.name_bytes());
        entries.insert(full, (entry.id(), entry.filemode()));
        0
    })
    .map_err(|error| git_err(OPERATION, error))?;
    Ok(entries)
}

struct TouchedEntries {
    base: FlatEntries,
    ours: FlatEntries,
    theirs: FlatEntries,
}

// Costs by the size of the change: diff_tree_to_tree already skips any
// subtree whose oid matches on both sides, so only touched paths are
// read. NGG-4248.
fn diff_touched_entries(
    repo: &Repository,
    base_tree: &Tree<'_>,
    ours_tree: &Tree<'_>,
    theirs_tree: &Tree<'_>,
) -> Result<TouchedEntries, Error> {
    let ours_delta = collect_delta(repo, base_tree, ours_tree)?;
    let theirs_delta = collect_delta(repo, base_tree, theirs_tree)?;
    let mut touched: BTreeSet<Vec<u8>> = BTreeSet::new();
    touched.extend(ours_delta.keys().cloned());
    touched.extend(theirs_delta.keys().cloned());
    let mut base = FlatEntries::new();
    let mut ours = FlatEntries::new();
    let mut theirs = FlatEntries::new();
    for path in touched {
        let base_value = match ours_delta.get(&path) {
            Some((old, _)) => *old,
            None => theirs_delta.get(&path).and_then(|(old, _)| *old),
        };
        if let Some(value) = base_value {
            base.insert(path.clone(), value);
        }
        let ours_value = match ours_delta.get(&path) {
            Some((_, new)) => *new,
            None => base_value,
        };
        if let Some(value) = ours_value {
            ours.insert(path.clone(), value);
        }
        let theirs_value = match theirs_delta.get(&path) {
            Some((_, new)) => *new,
            None => base_value,
        };
        if let Some(value) = theirs_value {
            theirs.insert(path, value);
        }
    }
    Ok(TouchedEntries { base, ours, theirs })
}

type DeltaMap = BTreeMap<Vec<u8>, (Option<(Oid, i32)>, Option<(Oid, i32)>)>;

fn collect_delta(repo: &Repository, old: &Tree<'_>, new: &Tree<'_>) -> Result<DeltaMap, Error> {
    let diff = repo
        .diff_tree_to_tree(Some(old), Some(new), None)
        .map_err(|error| git_err(OPERATION, error))?;
    let mut deltas = DeltaMap::new();
    for delta in diff.deltas() {
        let old_file = delta.old_file();
        let new_file = delta.new_file();
        let Some(path) = new_file.path_bytes().or_else(|| old_file.path_bytes()) else {
            continue;
        };
        let old_value = if old_file.exists() {
            Some((old_file.id(), i32::from(old_file.mode())))
        } else {
            None
        };
        let new_value = if new_file.exists() {
            Some((new_file.id(), i32::from(new_file.mode())))
        } else {
            None
        };
        deltas.insert(path.to_vec(), (old_value, new_value));
    }
    Ok(deltas)
}

// Builds only the directories a touched path runs through; a sibling
// subtree keeps its baseline oid without being read. NGG-4248.
fn build_overlay_tree(
    repo: &Repository,
    baseline: &Tree<'_>,
    overlay: &BTreeMap<Vec<u8>, Option<(Oid, i32)>>,
) -> Result<Oid, Error> {
    let flat: Vec<(Vec<u8>, Option<(Oid, i32)>)> =
        overlay.iter().map(|(path, value)| (path.clone(), *value)).collect();
    match overlay_level(repo, Some(baseline), &flat)? {
        Some(oid) => Ok(oid),
        None => write_empty_tree(repo),
    }
}

fn overlay_level(
    repo: &Repository,
    baseline: Option<&Tree<'_>>,
    entries: &[(Vec<u8>, Option<(Oid, i32)>)],
) -> Result<Option<Oid>, Error> {
    let mut builder = repo.treebuilder(baseline).map_err(|error| git_err(OPERATION, error))?;
    let mut index = 0;
    while index < entries.len() {
        let (path, value) = &entries[index];
        match split_first_segment(path) {
            None => {
                apply_leaf_update(&mut builder, path, *value)?;
                index += 1;
            }
            Some((segment, _)) => {
                let mut end = index + 1;
                while end < entries.len() {
                    let next_segment =
                        split_first_segment(&entries[end].0).map(|(segment, _)| segment);
                    if next_segment != Some(segment) {
                        break;
                    }
                    end += 1;
                }
                let children: Vec<(Vec<u8>, Option<(Oid, i32)>)> = entries[index..end]
                    .iter()
                    .filter_map(|(path, value)| {
                        split_first_segment(path).map(|(_, rest)| (rest, *value))
                    })
                    .collect();
                let child_baseline = match baseline.and_then(|tree| tree.get_name_bytes(segment)) {
                    Some(entry) if entry.filemode() == MODE_TREE => {
                        Some(find_tree(repo, entry.id())?)
                    }
                    _ => None,
                };
                match overlay_level(repo, child_baseline.as_ref(), &children)? {
                    Some(subtree) => {
                        builder
                            .insert(segment, subtree, MODE_TREE)
                            .map_err(|error| git_err(OPERATION, error))?;
                    }
                    None => remove_if_present(&mut builder, segment)?,
                }
                index = end;
            }
        }
    }
    if builder.is_empty() {
        Ok(None)
    } else {
        Ok(Some(builder.write().map_err(|error| git_err(OPERATION, error))?))
    }
}

fn apply_leaf_update(
    builder: &mut git2::TreeBuilder<'_>,
    path: &[u8],
    value: Option<(Oid, i32)>,
) -> Result<(), Error> {
    match value {
        Some((oid, mode)) => {
            builder.insert(path, oid, mode).map_err(|error| git_err(OPERATION, error))?;
        }
        None => remove_if_present(builder, path)?,
    }
    Ok(())
}

fn remove_if_present(builder: &mut git2::TreeBuilder<'_>, name: &[u8]) -> Result<(), Error> {
    let present = builder.get(name).map_err(|error| git_err(OPERATION, error))?.is_some();
    if present {
        builder.remove(name).map_err(|error| git_err(OPERATION, error))?;
    }
    Ok(())
}

#[derive(Clone)]
enum SubtreeShift {
    Prefix(Vec<u8>),
    Strip(Vec<u8>),
}

fn with_prefix(prefix: &[u8], path: &[u8]) -> Vec<u8> {
    let mut shifted = Vec::with_capacity(prefix.len() + 1 + path.len());
    shifted.extend_from_slice(prefix);
    shifted.push(b'/');
    shifted.extend_from_slice(path);
    shifted
}

fn has_entries_under(entries: &FlatEntries, prefix: &[u8]) -> bool {
    let mut needle = prefix.to_vec();
    needle.push(b'/');
    entries.keys().any(|key| key.starts_with(needle.as_slice()))
}

fn shift_entries(entries: &FlatEntries, shift: &SubtreeShift) -> FlatEntries {
    match shift {
        SubtreeShift::Prefix(prefix) => {
            entries.iter().map(|(path, entry)| (with_prefix(prefix, path), *entry)).collect()
        }
        SubtreeShift::Strip(prefix) => {
            let mut needle = prefix.clone();
            needle.push(b'/');
            entries
                .iter()
                .filter_map(|(path, entry)| {
                    path.strip_prefix(needle.as_slice()).map(|rest| (rest.to_vec(), *entry))
                })
                .collect()
        }
    }
}

fn top_level_components(entries: &FlatEntries) -> BTreeSet<Vec<u8>> {
    let mut names = BTreeSet::new();
    for path in entries.keys() {
        if let Some(index) = path.iter().position(|&byte| byte == b'/') {
            names.insert(path[..index].to_vec());
        }
    }
    names
}

fn shift_overlap_score(ours: &FlatEntries, theirs: &FlatEntries, shift: &SubtreeShift) -> usize {
    shift_entries(theirs, shift).keys().filter(|path| ours.contains_key(path.as_slice())).count()
}

fn explicit_subtree_shift(
    ours: &FlatEntries,
    theirs: &FlatEntries,
    path: &[u8],
) -> Option<SubtreeShift> {
    if has_entries_under(ours, path) {
        return Some(SubtreeShift::Prefix(path.to_vec()));
    }
    if has_entries_under(theirs, path) {
        return Some(SubtreeShift::Strip(path.to_vec()));
    }
    None
}

fn guessed_subtree_shift(ours: &FlatEntries, theirs: &FlatEntries) -> Option<SubtreeShift> {
    let mut best: Option<(usize, SubtreeShift)> = None;
    let consider = |candidate: SubtreeShift, best: &mut Option<(usize, SubtreeShift)>| {
        let score = shift_overlap_score(ours, theirs, &candidate);
        let better = match best {
            Some((best_score, _)) => score > *best_score,
            None => score > 0,
        };
        if better {
            *best = Some((score, candidate));
        }
    };
    for name in top_level_components(ours) {
        consider(SubtreeShift::Prefix(name), &mut best);
    }
    for name in top_level_components(theirs) {
        consider(SubtreeShift::Strip(name), &mut best);
    }
    best.map(|(_, shift)| shift)
}

// NGG-4248: approximates git's undocumented shift-guessing heuristic by
// picking the single top-level rename that maximizes path overlap; git's own
// guess may pick a different depth or direction on ambiguous trees.
fn resolve_subtree_shift(
    ours: &FlatEntries,
    theirs: &FlatEntries,
    requested: &[u8],
) -> Option<SubtreeShift> {
    if requested.is_empty() {
        guessed_subtree_shift(ours, theirs)
    } else {
        explicit_subtree_shift(ours, theirs, requested)
    }
}

fn classify_path(
    ctx: &MergeContext<'_>,
    path: &[u8],
    entries: PathEntries,
    acc: &mut MergeAccumulator<'_>,
) -> Result<(), Error> {
    let PathEntries { base, ours, theirs } = entries;
    if ours == theirs {
        if let Some(entry) = ours {
            acc.result.insert(path.to_vec(), entry);
        }
        return Ok(());
    }
    if ours != base && theirs == base {
        if let Some(entry) = ours {
            acc.result.insert(path.to_vec(), entry);
        }
        return Ok(());
    }
    if theirs != base && ours == base {
        if let Some(entry) = theirs {
            acc.result.insert(path.to_vec(), entry);
        }
        return Ok(());
    }
    handle_conflict(ctx, path, entries, acc)
}

fn record_conflict(
    ctx: &MergeContext<'_>,
    path: &[u8],
    entries: PathEntries,
    kept: Option<(Oid, i32)>,
    message: String,
    acc: &mut MergeAccumulator<'_>,
) {
    if ctx.recording() {
        acc.messages.push(message);
        acc.conflicts.push(ConflictStages {
            path: path.to_vec(),
            entries: [
                stage_entry(entries.base),
                stage_entry(entries.ours),
                stage_entry(entries.theirs),
            ],
        });
    }
    match kept {
        Some(entry) => {
            acc.result.insert(path.to_vec(), entry);
        }
        None => {
            acc.result.remove(path);
        }
    }
}

fn record_clean(
    ctx: &MergeContext<'_>,
    path: &[u8],
    entry: (Oid, i32),
    acc: &mut MergeAccumulator<'_>,
) {
    acc.result.insert(path.to_vec(), entry);
    if ctx.recording() {
        acc.messages.push(format!("Auto-merging {}", path_text(path)));
    }
}

fn handle_conflict(
    ctx: &MergeContext<'_>,
    path: &[u8],
    entries: PathEntries,
    acc: &mut MergeAccumulator<'_>,
) -> Result<(), Error> {
    let PathEntries { ours, theirs, .. } = entries;
    if let Some(theirs_entry) = theirs
        && ours.is_none()
    {
        let message = format!(
            "CONFLICT (modify/delete): {} deleted in {} and modified in {}. Version {} of {} left in tree.",
            path_text(path),
            ctx.our_label,
            ctx.their_label,
            ctx.their_label,
            path_text(path),
        );
        record_conflict(ctx, path, entries, Some(theirs_entry), message, acc);
        return Ok(());
    }
    if let Some(ours_entry) = ours
        && theirs.is_none()
    {
        let message = format!(
            "CONFLICT (modify/delete): {} deleted in {} and modified in {}. Version {} of {} left in tree.",
            path_text(path),
            ctx.their_label,
            ctx.our_label,
            ctx.our_label,
            path_text(path),
        );
        record_conflict(ctx, path, entries, Some(ours_entry), message, acc);
        return Ok(());
    }
    let (Some((ours_oid, ours_mode)), Some((theirs_oid, theirs_mode))) = (ours, theirs) else {
        return Ok(());
    };
    if !is_regular_mode(ours_mode) || !is_regular_mode(theirs_mode) {
        return handle_mode_or_type_conflict(ctx, path, entries, acc);
    }
    // Mode and content changes resolve independently; one never blocks
    // the other. NGG-4248 (review B H6).
    let merged_mode = resolve_regular_mode(entries.base, ours_mode, theirs_mode);
    // Content unmodified on one side never reaches a merge driver, even
    // when the other side only changed mode; git takes the other side's
    // content outright. NGG-4248 (review C merge_mode_and_content).
    let base_oid = entries.base.map(|(oid, _)| oid);
    if ours_oid == theirs_oid || Some(theirs_oid) == base_oid {
        record_clean(ctx, path, (ours_oid, merged_mode), acc);
        return Ok(());
    }
    if Some(ours_oid) == base_oid {
        record_clean(ctx, path, (theirs_oid, merged_mode), acc);
        return Ok(());
    }
    let attribute = merge_attribute_for(ctx.repo, path)?;
    let (driver_name, favor) = match attribute {
        MergeAttribute::Binary => {
            return handle_binary_conflict(ctx, path, entries, ours_oid, merged_mode, acc);
        }
        MergeAttribute::Driver(name) => (Some(name), ctx.options.file_favor),
        MergeAttribute::Text => (None, ctx.options.file_favor),
        MergeAttribute::Union => (None, FileFavor::Union),
        MergeAttribute::Default => (None, ctx.options.file_favor),
    };
    if let Some(name) = driver_name {
        return handle_driver_conflict(ctx, path, entries, &name, merged_mode, acc);
    }
    let ours_bytes = renormalized_blob(ctx, path, ours_oid)?;
    let theirs_bytes = renormalized_blob(ctx, path, theirs_oid)?;
    if favor == FileFavor::Normal && (is_binary(&ours_bytes) || is_binary(&theirs_bytes)) {
        return handle_binary_conflict(ctx, path, entries, ours_oid, merged_mode, acc);
    }
    content_merge_and_record(
        ctx,
        path,
        entries,
        favor,
        merged_mode,
        ContentBytes { ours: &ours_bytes, theirs: &theirs_bytes },
        acc,
    )
}

fn resolve_regular_mode(base: Option<(Oid, i32)>, ours_mode: i32, theirs_mode: i32) -> i32 {
    if ours_mode == theirs_mode {
        return ours_mode;
    }
    match base {
        Some((_, base_mode)) if ours_mode == base_mode && theirs_mode != base_mode => theirs_mode,
        _ => ours_mode,
    }
}

fn handle_binary_conflict(
    ctx: &MergeContext<'_>,
    path: &[u8],
    entries: PathEntries,
    ours_oid: Oid,
    ours_mode: i32,
    acc: &mut MergeAccumulator<'_>,
) -> Result<(), Error> {
    if !ctx.recording() {
        acc.result.insert(path.to_vec(), (ours_oid, ours_mode));
        return Ok(());
    }
    let message = format!("CONFLICT (binary): Merge conflict in {}", path_text(path));
    record_conflict(ctx, path, entries, Some((ours_oid, ours_mode)), message, acc);
    Ok(())
}

fn handle_mode_or_type_conflict(
    ctx: &MergeContext<'_>,
    path: &[u8],
    entries: PathEntries,
    acc: &mut MergeAccumulator<'_>,
) -> Result<(), Error> {
    let (Some((ours_oid, ours_mode)), Some((theirs_oid, theirs_mode))) =
        (entries.ours, entries.theirs)
    else {
        return Ok(());
    };
    if ours_mode == theirs_mode && ours_mode == MODE_COMMIT {
        return handle_submodule_conflict(ctx, path, entries, ours_oid, theirs_oid, acc);
    }
    if ours_oid == theirs_oid && ours_mode != theirs_mode {
        let message = format!("CONFLICT (mode): Merge conflict in {}", path_text(path));
        record_conflict(ctx, path, entries, Some((ours_oid, ours_mode)), message, acc);
        return Ok(());
    }
    let message = format!("CONFLICT (content): Merge conflict in {}", path_text(path));
    record_conflict(ctx, path, entries, Some((ours_oid, ours_mode)), message, acc);
    Ok(())
}

fn handle_submodule_conflict(
    ctx: &MergeContext<'_>,
    path: &[u8],
    entries: PathEntries,
    ours_oid: Oid,
    theirs_oid: Oid,
    acc: &mut MergeAccumulator<'_>,
) -> Result<(), Error> {
    if let Some(resolved) = submodule_descendant(ctx.repo, path, ours_oid, theirs_oid)? {
        record_clean(ctx, path, (resolved, MODE_COMMIT), acc);
        return Ok(());
    }
    let message = format!("CONFLICT (submodule): Merge conflict in {}", path_text(path));
    record_conflict(ctx, path, entries, Some((ours_oid, MODE_COMMIT)), message, acc);
    Ok(())
}

fn submodule_descendant(
    repo: &Repository,
    path: &[u8],
    ours: Oid,
    theirs: Oid,
) -> Result<Option<Oid>, Error> {
    // A non-UTF-8 gitlink path cannot be a submodule.* config key; there is
    // no fast-path descendant check to make. See NGG-4248 (review B L2).
    let Ok(name) = std::str::from_utf8(path) else {
        return Ok(None);
    };
    let submodule = match repo.find_submodule(name) {
        Ok(submodule) => submodule,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    let sub_repo = match submodule.open() {
        Ok(sub_repo) => sub_repo,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    if commit_is_descendant(&sub_repo, theirs, ours)? {
        return Ok(Some(theirs));
    }
    if commit_is_descendant(&sub_repo, ours, theirs)? {
        return Ok(Some(ours));
    }
    Ok(None)
}

fn commit_is_descendant(repo: &Repository, descendant: Oid, ancestor: Oid) -> Result<bool, Error> {
    if repo.find_commit(descendant).is_err() || repo.find_commit(ancestor).is_err() {
        return Ok(false);
    }
    match repo.graph_descendant_of(descendant, ancestor) {
        Ok(value) => Ok(value),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(false),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn handle_driver_conflict(
    ctx: &MergeContext<'_>,
    path: &[u8],
    entries: PathEntries,
    driver_name: &str,
    merged_mode: i32,
    acc: &mut MergeAccumulator<'_>,
) -> Result<(), Error> {
    let (Some((ours_oid, _)), Some((theirs_oid, _))) = (entries.ours, entries.theirs) else {
        return Ok(());
    };
    let Some(command) = driver_command(ctx.repo, driver_name)? else {
        let ours_bytes = renormalized_blob(ctx, path, ours_oid)?;
        let theirs_bytes = renormalized_blob(ctx, path, theirs_oid)?;
        if is_binary(&ours_bytes) || is_binary(&theirs_bytes) {
            return handle_binary_conflict(ctx, path, entries, ours_oid, merged_mode, acc);
        }
        return content_merge_and_record(
            ctx,
            path,
            entries,
            ctx.options.file_favor,
            merged_mode,
            ContentBytes { ours: &ours_bytes, theirs: &theirs_bytes },
            acc,
        );
    };
    let ours_bytes = blob_bytes(ctx.repo, ours_oid)?;
    let theirs_bytes = blob_bytes(ctx.repo, theirs_oid)?;
    let mut base_bytes = Vec::new();
    if let Some((oid, _)) = entries.base {
        base_bytes.extend(blob_bytes(ctx.repo, oid)?);
    }
    let marker_size = effective_marker_size(ctx, path)?;
    let request = DriverRequest {
        name: driver_name,
        command: &command,
        path,
        ancestor: &base_bytes,
        ours: &ours_bytes,
        theirs: &theirs_bytes,
        marker_size,
        labels: [ctx.base_label, ctx.our_label, ctx.their_label],
        recursive: !ctx.recording(),
    };
    let outcome = run_driver(ctx.repo, ctx.policy, request, Some(ctx.checkpoint))?;
    match outcome {
        DriverOutcome::Clean(content) => {
            let blob_oid = ctx.repo.blob(&content).map_err(|error| git_err(OPERATION, error))?;
            record_clean(ctx, path, (blob_oid, merged_mode), acc);
            Ok(())
        }
        DriverOutcome::Conflict(content) => {
            let blob_oid = ctx.repo.blob(&content).map_err(|error| git_err(OPERATION, error))?;
            if !ctx.recording() {
                acc.result.insert(path.to_vec(), (blob_oid, merged_mode));
                return Ok(());
            }
            let message = format!("CONFLICT (content): Merge conflict in {}", path_text(path));
            record_conflict(ctx, path, entries, Some((blob_oid, merged_mode)), message, acc);
            Ok(())
        }
    }
}

fn effective_marker_size(ctx: &MergeContext<'_>, path: &[u8]) -> Result<u16, Error> {
    let base = marker_size_for(ctx.repo, path)?;
    Ok(base + MARKER_SIZE_DEPTH_STEP * ctx.depth)
}

fn renormalized(ctx: &MergeContext<'_>, path: &[u8], bytes: Vec<u8>) -> Result<Vec<u8>, Error> {
    if !ctx.options.renormalize {
        return Ok(bytes);
    }
    let native = Path::new(OsStr::from_bytes(path));
    ctx.repo.filter_to_odb(native, &bytes).map_err(|error| git_err(OPERATION, error))
}

fn renormalized_blob(ctx: &MergeContext<'_>, path: &[u8], oid: Oid) -> Result<Vec<u8>, Error> {
    renormalized(ctx, path, blob_bytes(ctx.repo, oid)?)
}

fn content_merge_and_record(
    ctx: &MergeContext<'_>,
    path: &[u8],
    entries: PathEntries,
    favor: FileFavor,
    merged_mode: i32,
    bytes: ContentBytes<'_>,
    acc: &mut MergeAccumulator<'_>,
) -> Result<(), Error> {
    let (Some(_), Some(_)) = (entries.ours, entries.theirs) else {
        return Ok(());
    };
    let base_bytes = match entries.base {
        Some((oid, _)) => Some(renormalized_blob(ctx, path, oid)?),
        None => None,
    };
    let marker_size = effective_marker_size(ctx, path)?;
    let merged = merge_blob_content(&ContentMergeRequest {
        path,
        base: ContentSide { bytes: base_bytes.as_deref(), label: ctx.base_label },
        ours: ContentSide { bytes: Some(bytes.ours), label: ctx.our_label },
        theirs: ContentSide { bytes: Some(bytes.theirs), label: ctx.their_label },
        style: ctx.style,
        marker_size,
        favor,
        diff_algorithm: ctx.options.diff_algorithm,
        whitespace: ctx.options.whitespace,
    })?;
    let blob_oid = ctx.repo.blob(&merged.content).map_err(|error| git_err(OPERATION, error))?;
    if merged.clean {
        record_clean(ctx, path, (blob_oid, merged_mode), acc);
    } else if !ctx.recording() {
        acc.result.insert(path.to_vec(), (blob_oid, merged_mode));
    } else {
        let base_absent = entries.base.is_none();
        let tag = if base_absent { "add/add" } else { "content" };
        let message = format!("CONFLICT ({tag}): Merge conflict in {}", path_text(path));
        record_conflict(ctx, path, entries, Some((blob_oid, merged_mode)), message, acc);
    }
    Ok(())
}

fn stage_entry(entry: Option<(Oid, i32)>) -> Option<(u32, Oid)> {
    entry.map(|(oid, mode)| (mode as u32, oid))
}

fn is_regular_mode(mode: i32) -> bool {
    mode == MODE_BLOB || mode == MODE_EXECUTABLE
}

fn path_text(path: &[u8]) -> String {
    String::from_utf8_lossy(path).into_owned()
}

fn resolve_type_clashes(
    ctx: &MergeContext<'_>,
    ours_entries: &FlatEntries,
    acc: &mut MergeAccumulator<'_>,
) {
    let mut directory_paths: BTreeSet<Vec<u8>> = BTreeSet::new();
    for path in acc.result.keys() {
        for prefix in directory_prefixes(path) {
            directory_paths.insert(prefix);
        }
    }
    let clashing: Vec<Vec<u8>> =
        acc.result.keys().filter(|path| directory_paths.contains(*path)).cloned().collect();
    for path in clashing {
        let Some(entry) = acc.result.remove(&path) else {
            continue;
        };
        // The file is staged at the aside path, single-sided: `path` is a
        // directory in the result and cannot also carry an index entry.
        // See NGG-4248 (review B M12).
        let (label, entries) = if ours_entries.get(&path).copied() == Some(entry) {
            (ctx.our_label, [None, stage_entry(Some(entry)), None])
        } else {
            (ctx.their_label, [None, None, stage_entry(Some(entry))])
        };
        let aside = aside_path(&path, label, acc.result);
        if ctx.recording() {
            acc.messages.push(format!(
                "CONFLICT (file/directory): directory in the way of {} from {label}; moving it to {} instead.",
                path_text(&path),
                path_text(&aside),
            ));
            acc.conflicts.push(ConflictStages { path: aside.clone(), entries });
        }
        acc.result.insert(aside, entry);
    }
}

fn directory_prefixes(path: &[u8]) -> Vec<Vec<u8>> {
    let mut prefixes = Vec::new();
    for (index, &byte) in path.iter().enumerate() {
        if byte == b'/' {
            prefixes.push(path[..index].to_vec());
        }
    }
    prefixes
}

fn aside_path(path: &[u8], label: &str, result: &FlatEntries) -> Vec<u8> {
    let sanitized = sanitize_label(label);
    let mut candidate = format!("{}~{sanitized}", path_text(path)).into_bytes();
    let mut suffix = 2u32;
    while result.contains_key(&candidate) {
        candidate = format!("{}~{sanitized}_{suffix}", path_text(path)).into_bytes();
        suffix += 1;
    }
    candidate
}

fn sanitize_label(label: &str) -> String {
    label
        .chars()
        .map(
            |character| if character.is_whitespace() || character == '/' { '_' } else { character },
        )
        .collect()
}

fn build_tree(repo: &Repository, entries: &FlatEntries) -> Result<Oid, Error> {
    let flat: Vec<(Vec<u8>, Oid, i32)> =
        entries.iter().map(|(path, (oid, mode))| (path.clone(), *oid, *mode)).collect();
    build_level(repo, &flat)
}

fn build_level(repo: &Repository, entries: &[(Vec<u8>, Oid, i32)]) -> Result<Oid, Error> {
    let mut builder = repo.treebuilder(None).map_err(|error| git_err(OPERATION, error))?;
    let mut index = 0;
    while index < entries.len() {
        let (path, oid, mode) = &entries[index];
        match split_first_segment(path) {
            None => {
                builder
                    .insert(path.as_slice(), *oid, *mode)
                    .map_err(|error| git_err(OPERATION, error))?;
                index += 1;
            }
            Some((segment, _)) => {
                let mut end = index + 1;
                while end < entries.len() {
                    let next_segment =
                        split_first_segment(&entries[end].0).map(|(segment, _)| segment);
                    if next_segment != Some(segment) {
                        break;
                    }
                    end += 1;
                }
                let children: Vec<(Vec<u8>, Oid, i32)> = entries[index..end]
                    .iter()
                    .filter_map(|(path, oid, mode)| {
                        split_first_segment(path).map(|(_, rest)| (rest, *oid, *mode))
                    })
                    .collect();
                let subtree = build_level(repo, &children)?;
                builder
                    .insert(segment, subtree, MODE_TREE)
                    .map_err(|error| git_err(OPERATION, error))?;
                index = end;
            }
        }
    }
    builder.write().map_err(|error| git_err(OPERATION, error))
}

fn split_first_segment(path: &[u8]) -> Option<(&[u8], Vec<u8>)> {
    let separator = path.iter().position(|&byte| byte == b'/')?;
    Some((&path[..separator], path[separator + 1..].to_vec()))
}
