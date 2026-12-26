mod content;
mod renames;
pub mod rerere;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::ops::Bound;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use git2::{
    ErrorCode, FileFavor, FileMode, Index, ObjectType, Oid, Repository, Tree, TreeWalkMode,
};
use shared_errors::Error;

use content::{
    ConflictStyle, ContentMergeRequest, ContentSide, MODE_BLOB, MODE_COMMIT, MODE_TREE,
    MergeAttribute, blob_bytes, conflict_style_from_config, driver_command, is_binary,
    marker_size_for, merge_attribute_for, merge_blob_content,
};

use crate::GitEnvironmentPolicy;
use crate::discard::index_entry;
use crate::programs::merge_driver::{DriverOutcome, DriverRequest, run_driver};
use crate::repository::git_err;
use crate::tree_switch::{self, IgnoredFiles};

const OPERATION: &str = "tree_merge";
const STAGE_BITS: [u16; 3] = [0x1000, 0x2000, 0x3000];
const INDEX_STAGE_MASK: u16 = 0x3000;
const EMPTY_BASE_LABEL: &str = "merged common ancestors";
const NO_MERGE_BASE_COMMITS: &str = "merge base commit list is empty";
const SHORT_LABEL_LEN: usize = 7;
const MARKER_SIZE_DEPTH_STEP: u16 = 2;
const FILE_TYPE_MASK: i32 = 0o170000;
const MAX_VIRTUAL_BASE_DEPTH: u16 = 64;
const VIRTUAL_BASE_DEPTH_EXCEEDED: &str = "merge base recursion exceeded the depth limit";
const MAX_OVERLAY_DEPTH: u16 = 1000;
const OVERLAY_DEPTH_EXCEEDED: &str = "a tree path is nested deeper than the directory limit";

pub(crate) struct MergeSide {
    pub(crate) tree: Oid,
    pub(crate) label: Vec<u8>,
}

pub(crate) enum MergeBase {
    Tree { tree: Oid, label: Vec<u8> },
    Commits(Vec<Oid>),
}

pub(crate) struct MergeRequest {
    pub(crate) base: MergeBase,
    pub(crate) ours: MergeSide,
    pub(crate) theirs: MergeSide,
    pub(crate) options: crate::merge_options::MergeOptions,
}

// A conflict without any stage stops the merge like every other one, but
// git keeps its path clean in the index. See NGG-4248.
pub(crate) struct ConflictStages {
    pub(crate) path: Vec<u8>,
    pub(crate) entries: [Option<(u32, Oid)>; 3],
}

impl ConflictStages {
    pub(crate) fn is_staged(&self) -> bool {
        self.entries.iter().any(Option::is_some)
    }
}

pub(crate) struct TreeMerge {
    pub(crate) tree: Oid,
    pub(crate) conflicts: Vec<ConflictStages>,
    pub(crate) messages: Vec<String>,
}

impl TreeMerge {
    // git lists conflicts in pathname order, whatever order the merge found
    // them in; see NGG-4248.
    pub(crate) fn staged_conflict_paths(&self) -> Vec<Vec<u8>> {
        let staged = self.conflicts.iter().filter(|conflict| conflict.is_staged());
        let mut paths: Vec<Vec<u8>> = staged.map(|conflict| conflict.path.clone()).collect();
        paths.sort();
        paths
    }
}

type Entry = (Oid, i32);
type FlatEntries = BTreeMap<Vec<u8>, Entry>;
type OverlayEntry = (Vec<u8>, Option<Entry>);

struct MergeContext<'a> {
    repo: &'a Repository,
    policy: GitEnvironmentPolicy,
    style: ConflictStyle,
    our_label: &'a [u8],
    their_label: &'a [u8],
    base_label: &'a [u8],
    checkpoint: &'a dyn Fn() -> Result<(), Error>,
    depth: u16,
    options: &'a crate::merge_options::MergeOptions,
}

impl MergeContext<'_> {
    fn recording(&self) -> bool {
        self.depth == 0
    }

    // git builds a virtual base from the original wherever the two sides
    // could not be merged, never from one side. See NGG-4248.
    fn kept(&self, entries: &PathEntries, kept: Entry) -> Option<Entry> {
        if self.recording() { Some(kept) } else { entries.base }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PathEntries {
    base: Option<Entry>,
    ours: Option<Entry>,
    theirs: Option<Entry>,
}

// The names a file had on each side; markers carry them when they differ.
struct Sources<'a> {
    base: &'a [u8],
    ours: &'a [u8],
    theirs: &'a [u8],
    nested: bool,
}

impl<'a> Sources<'a> {
    fn unmoved(path: &'a [u8]) -> Self {
        Self { base: path, ours: path, theirs: path, nested: false }
    }

    fn label(&self, label: &[u8], name: &[u8]) -> Vec<u8> {
        if self.base == self.ours && self.ours == self.theirs {
            label.to_vec()
        } else {
            [label, name].join(&b':')
        }
    }
}

enum FileMerge {
    Clean(Entry),
    Conflicted(Entry),
    Unmergeable(Entry),
}

impl FileMerge {
    fn entry(&self) -> Entry {
        match self {
            Self::Clean(entry) | Self::Conflicted(entry) | Self::Unmergeable(entry) => *entry,
        }
    }
}

#[derive(Default)]
struct MergeAccumulator {
    result: FlatEntries,
    conflicts: Vec<ConflictStages>,
    messages: Vec<String>,
    distinct_types: Vec<(Vec<u8>, PathEntries)>,
}

struct SideView<'a> {
    entries: &'a FlatEntries,
    tree: Option<&'a Tree<'a>>,
}

impl SideView<'_> {
    fn contains(&self, path: &[u8]) -> Result<bool, Error> {
        if self.entries.contains_key(path) || has_entries_under(self.entries, path) {
            return Ok(true);
        }
        match self.tree {
            Some(tree) => {
                let native = Path::new(OsStr::from_bytes(path));
                Ok(tree_switch::optional_tree_entry(tree, native)?.is_some())
            }
            None => Ok(false),
        }
    }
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
    let (base_entries, mut ours_entries, mut theirs_entries) = if use_overlay {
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
    let contents = contents_to_read(&base_entries, &ours_entries, &theirs_entries);
    crate::promisor::fetch_listed(repo, policy, contents)?;
    let touched_keys: BTreeSet<Vec<u8>> = base_entries
        .keys()
        .chain(ours_entries.keys())
        .chain(theirs_entries.keys())
        .cloned()
        .collect();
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
    let mut acc = MergeAccumulator::default();
    let trees = if use_overlay { [Some(&ours_tree), Some(&theirs_tree)] } else { [None, None] };
    let mut renamed = renames::detect(&ctx, &base_entries, &ours_entries, &theirs_entries)?;
    // git only infers a directory rename for the merge itself, never while
    // recursively synthesizing a virtual base out of criss-cross merge
    // bases. NGG-4248 (review M L1).
    if ctx.recording() {
        renames::relocate(
            &ctx,
            &mut renamed,
            &base_entries,
            [&mut ours_entries, &mut theirs_entries],
            trees,
            &mut acc,
        )?;
    }
    let handled =
        renames::apply(&ctx, &renamed, &base_entries, [&ours_entries, &theirs_entries], &mut acc)?;
    let paths: BTreeSet<&Vec<u8>> =
        base_entries.keys().chain(ours_entries.keys()).chain(theirs_entries.keys()).collect();
    for path in paths {
        checkpoint()?;
        if handled.contains(path) {
            continue;
        }
        let entries = PathEntries {
            base: base_entries.get(path).copied(),
            ours: ours_entries.get(path).copied(),
            theirs: theirs_entries.get(path).copied(),
        };
        classify_path(&ctx, path, entries, &Sources::unmoved(path), &mut acc)?;
    }
    let sides = [
        SideView { entries: &ours_entries, tree: trees[0] },
        SideView { entries: &theirs_entries, tree: trees[1] },
    ];
    settle_distinct_types(&ctx, &sides, &mut acc)?;
    settle_directory_clashes(&ctx, &sides, &mut acc)?;
    let MergeAccumulator { result, conflicts, messages, .. } = acc;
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
    reuse_recorded_resolutions(repo, policy, merge)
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
    let conflicts = &merge.conflicts;
    tree_switch::switch_tree_forcing(repo, policy, Some(head), merge.tree, ignored, conflicts)?;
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

pub(crate) fn reuse_recorded_resolutions(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    merge: &TreeMerge,
) -> Result<(), Error> {
    if merge.conflicts.is_empty() {
        return Ok(());
    }
    match tree_switch::with_exact_names(repo, || rerere::run_resolving(repo, policy)) {
        Ok((messages, resolved)) => {
            crate::sequence_state::record_automatic_resolutions(repo, policy, &resolved);
            for message in messages {
                tracing::info!(%message, "rerere");
            }
        }
        Err(error) => tracing::warn!(%error, "rerere cache ignored"),
    }
    Ok(())
}

// ignore_case folds two paths that differ only in case onto one entry per
// stage, dropping a conflict side on a case-sensitive disk; git itself
// keeps both. See NGG-4248.
pub(crate) fn stage_conflicts(
    index: &mut Index,
    conflicts: &[ConflictStages],
) -> Result<(), Error> {
    let folds = index.ignores_case();
    index.set_ignores_case(false).map_err(|error| git_err(OPERATION, error))?;
    for conflict in conflicts.iter().filter(|conflict| conflict.is_staged()) {
        tree_switch::remove_every_stage(index, &conflict.path)?;
        for (entry, stage) in conflict.entries.iter().zip(STAGE_BITS) {
            if let Some((mode, oid)) = entry {
                let mut staged = index_entry(conflict.path.clone(), *oid, *mode);
                staged.flags = (staged.flags & !INDEX_STAGE_MASK) | stage;
                index.add(&staged).map_err(|error| git_err(OPERATION, error))?;
            }
        }
    }
    index.set_ignores_case(folds).map_err(|error| git_err(OPERATION, error))
}

fn resolve_base<'repo>(
    repo: &'repo Repository,
    policy: GitEnvironmentPolicy,
    base: &MergeBase,
    options: &crate::merge_options::MergeOptions,
    depth: u16,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(Tree<'repo>, Vec<u8>), Error> {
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
) -> Result<(Oid, Vec<u8>), Error> {
    if depth > MAX_VIRTUAL_BASE_DEPTH {
        return Err(Error::Validation { reason: VIRTUAL_BASE_DEPTH_EXCEEDED.to_owned() });
    }
    if commits.is_empty() {
        return Ok((write_empty_tree(repo)?, Vec::new()));
    }
    if commits.len() == 1 {
        return Ok((commit_tree_oid(repo, commits[0])?, short_label(commits[0])));
    }
    checkpoint()?;
    let inner = match repo.merge_bases_many(commits) {
        Ok(bases) => bases.to_vec(),
        Err(error) if error.code() == ErrorCode::NotFound => Vec::new(),
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    let (inner_tree_oid, inner_label) =
        virtual_base(repo, policy, &inner, options, depth + 1, checkpoint)?;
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
        label = EMPTY_BASE_LABEL.into();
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

fn short_label(oid: Oid) -> Vec<u8> {
    oid.to_string().bytes().take(SHORT_LABEL_LEN).collect()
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

fn contents_to_read(base: &FlatEntries, ours: &FlatEntries, theirs: &FlatEntries) -> BTreeSet<Oid> {
    let renames = [ours, theirs].into_iter().flat_map(|side| {
        let added: Vec<Entry> = only_in(side, base);
        let deleted: Vec<Entry> = only_in(base, side);
        let possible = !added.is_empty() && !deleted.is_empty();
        possible.then(|| added.into_iter().chain(deleted)).into_iter().flatten()
    });
    let paths: BTreeSet<&Vec<u8>> = base.keys().chain(ours.keys()).chain(theirs.keys()).collect();
    let merged = paths.into_iter().flat_map(|path| {
        let [base, ours, theirs] = [base, ours, theirs].map(|side| side.get(path).copied());
        let changed_twice = ours != base && theirs != base && ours != theirs;
        changed_twice.then_some([base, ours, theirs]).into_iter().flatten().flatten()
    });
    renames
        .chain(merged)
        .filter(|(_, mode)| *mode != i32::from(FileMode::Commit))
        .map(|(oid, _)| oid)
        .collect()
}

fn only_in(side: &FlatEntries, other: &FlatEntries) -> Vec<Entry> {
    side.iter().filter(|(path, _)| !other.contains_key(*path)).map(|(_, entry)| *entry).collect()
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
        let old_value = match old_file.exists() {
            true => tree_entry_mode(old, path)?.map(|mode| (old_file.id(), mode)),
            false => None,
        };
        let new_value = match new_file.exists() {
            true => tree_entry_mode(new, path)?.map(|mode| (new_file.id(), mode)),
            false => None,
        };
        // A type change arrives as a delete and an add of one path.
        let (old_side, new_side) = deltas.entry(path.to_vec()).or_insert((None, None));
        if old_value.is_some() {
            *old_side = old_value;
        }
        if new_value.is_some() {
            *new_side = new_value;
        }
    }
    Ok(deltas)
}

// A delta's own mode is git2's DiffFile::mode, which panics on any raw
// mode outside its known set; git normalises a regular file's mode (a
// repository can still hold literal 100664/100600/100775) and never
// rejects it. Reading the tree entry instead matches git. NGG-4248 (M M3).
fn tree_entry_mode(tree: &Tree<'_>, path: &[u8]) -> Result<Option<i32>, Error> {
    match tree.get_path(Path::new(OsStr::from_bytes(path))) {
        Ok(entry) => Ok(Some(entry.filemode())),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

// Builds only the directories a touched path runs through; a sibling
// subtree keeps its baseline oid without being read. NGG-4248.
fn build_overlay_tree(
    repo: &Repository,
    baseline: &Tree<'_>,
    overlay: &BTreeMap<Vec<u8>, Option<(Oid, i32)>>,
) -> Result<Oid, Error> {
    let flat: Vec<OverlayEntry> =
        overlay.iter().map(|(path, value)| (path.clone(), *value)).collect();
    match overlay_level(repo, Some(baseline), &flat, 0)? {
        Some(oid) => Ok(oid),
        None => write_empty_tree(repo),
    }
}

// A hostile tree can nest a path thousands of directories deep; recursing
// once per level without a cap can exhaust the stack. NGG-4248 (M L3).
fn overlay_level(
    repo: &Repository,
    baseline: Option<&Tree<'_>>,
    entries: &[OverlayEntry],
    depth: u16,
) -> Result<Option<Oid>, Error> {
    if depth > MAX_OVERLAY_DEPTH {
        return Err(Error::Validation { reason: OVERLAY_DEPTH_EXCEEDED.to_owned() });
    }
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
                let children: Vec<OverlayEntry> = entries[index..end]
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
                match overlay_level(repo, child_baseline.as_ref(), &children, depth + 1)? {
                    Some(subtree) => {
                        builder
                            .insert(segment, subtree, MODE_TREE)
                            .map_err(|error| git_err(OPERATION, error))?;
                    }
                    // A file or link that replaced the directory stays.
                    None => {
                        let is_directory = builder
                            .get(segment)
                            .map_err(|error| git_err(OPERATION, error))?
                            .is_some_and(|entry| entry.filemode() == MODE_TREE);
                        if is_directory {
                            remove_if_present(&mut builder, segment)?;
                        }
                    }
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
    entries
        .range::<[u8], _>((Bound::Included(needle.as_slice()), Bound::Unbounded))
        .next()
        .is_some_and(|(key, _)| key.starts_with(&needle))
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
    sources: &Sources<'_>,
    acc: &mut MergeAccumulator,
) -> Result<(), Error> {
    let PathEntries { base, ours, theirs } = entries;
    let settled = if ours == theirs || theirs == base {
        ours
    } else if ours == base {
        theirs
    } else {
        return handle_conflict(ctx, path, entries, sources, acc);
    };
    if let Some(entry) = settled {
        acc.result.insert(path.to_vec(), entry);
    }
    Ok(())
}

fn record_conflict(
    ctx: &MergeContext<'_>,
    path: &[u8],
    entries: PathEntries,
    kept: Option<Entry>,
    message: String,
    acc: &mut MergeAccumulator,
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

fn record_clean(ctx: &MergeContext<'_>, path: &[u8], entry: Entry, acc: &mut MergeAccumulator) {
    acc.result.insert(path.to_vec(), entry);
    if ctx.recording() {
        acc.messages.push(format!("Auto-merging {}", path_text(path)));
    }
}

fn handle_conflict(
    ctx: &MergeContext<'_>,
    path: &[u8],
    entries: PathEntries,
    sources: &Sources<'_>,
    acc: &mut MergeAccumulator,
) -> Result<(), Error> {
    let (ours, theirs) = match (entries.ours, entries.theirs) {
        (Some(ours), Some(theirs)) => (ours, theirs),
        (None, None) => return Ok(()),
        (Some(kept), None) | (None, Some(kept)) => {
            let (deleted_in, modified_in) = if entries.ours.is_none() {
                (path_text(ctx.our_label), path_text(ctx.their_label))
            } else {
                (path_text(ctx.their_label), path_text(ctx.our_label))
            };
            let name = path_text(path);
            let message = format!(
                "CONFLICT (modify/delete): {name} deleted in {deleted_in} and modified in {modified_in}. Version {modified_in} of {name} left in tree.",
            );
            record_conflict(ctx, path, entries, ctx.kept(&entries, kept), message, acc);
            return Ok(());
        }
    };
    if !same_type(ours.1, theirs.1) {
        if ctx.recording() {
            acc.distinct_types.push((path.to_vec(), entries));
        } else if let Some(base) = entries.base {
            acc.result.insert(path.to_vec(), base);
        }
        return Ok(());
    }
    if ours.1 == MODE_COMMIT {
        return handle_submodule_conflict(ctx, path, entries, ours.0, theirs.0, acc);
    }
    let merged = if is_regular_mode(ours.1) {
        merge_file(ctx, path, entries.base, ours, theirs, sources)?
    } else {
        FileMerge::Unmergeable(ours)
    };
    let (tag, kept) = match merged {
        FileMerge::Clean(entry) => {
            record_clean(ctx, path, entry, acc);
            return Ok(());
        }
        FileMerge::Conflicted(entry) => (conflict_tag(&entries), Some(entry)),
        FileMerge::Unmergeable(entry) if !is_regular_mode(ours.1) => {
            (conflict_tag(&entries), ctx.kept(&entries, entry))
        }
        FileMerge::Unmergeable(entry) => {
            let kept = match ctx.kept(&entries, entry) {
                Some(kept) => kept,
                None => (ctx.repo.blob(&[]).map_err(|error| git_err(OPERATION, error))?, entry.1),
            };
            ("binary", Some(kept))
        }
    };
    let message = format!("CONFLICT ({tag}): Merge conflict in {}", path_text(path));
    record_conflict(ctx, path, entries, kept, message, acc);
    Ok(())
}

fn conflict_tag(entries: &PathEntries) -> &'static str {
    if entries.base.is_none() { "add/add" } else { "content" }
}

fn same_type(left: i32, right: i32) -> bool {
    left & FILE_TYPE_MASK == right & FILE_TYPE_MASK
}

fn merge_file(
    ctx: &MergeContext<'_>,
    path: &[u8],
    base: Option<Entry>,
    ours: Entry,
    theirs: Entry,
    sources: &Sources<'_>,
) -> Result<FileMerge, Error> {
    let base = base.filter(|(_, mode)| is_regular_mode(*mode));
    // Mode and content changes resolve independently; one never blocks
    // the other. NGG-4248 (review B H6).
    let merged_mode = resolve_regular_mode(base, ours.1, theirs.1);
    // Content unmodified on one side never reaches a merge driver, even
    // when the other side only changed mode; git takes the other side's
    // content outright. NGG-4248 (review C merge_mode_and_content).
    let base_oid = base.map(|(oid, _)| oid);
    if ours.0 == theirs.0 {
        let merged = (ours.0, merged_mode);
        return Ok(if base.is_none() && ours.1 != theirs.1 {
            FileMerge::Conflicted(merged)
        } else {
            FileMerge::Clean(merged)
        });
    }
    if Some(theirs.0) == base_oid {
        return Ok(FileMerge::Clean((ours.0, merged_mode)));
    }
    if Some(ours.0) == base_oid {
        return Ok(FileMerge::Clean((theirs.0, merged_mode)));
    }
    let mut favor = ctx.options.file_favor;
    match merge_attribute_for(ctx.repo, path)? {
        MergeAttribute::Binary => return Ok(FileMerge::Unmergeable((ours.0, merged_mode))),
        MergeAttribute::Union => favor = FileFavor::Union,
        MergeAttribute::Driver(name) => {
            if let Some(command) = driver_command(ctx.repo, &name)? {
                let sides = [base_oid, Some(ours.0), Some(theirs.0)];
                let (content, clean) = drive(ctx, path, &name, &command, sides, sources)?;
                return merged_file(ctx, &content, clean, merged_mode);
            }
        }
        MergeAttribute::Text | MergeAttribute::Default => {}
    }
    let ours_bytes = renormalized_blob(ctx, path, ours.0)?;
    let theirs_bytes = renormalized_blob(ctx, path, theirs.0)?;
    if favor == FileFavor::Normal && (is_binary(&ours_bytes) || is_binary(&theirs_bytes)) {
        return Ok(FileMerge::Unmergeable((ours.0, merged_mode)));
    }
    let base_bytes = base_oid.map(|oid| renormalized_blob(ctx, path, oid)).transpose()?;
    let labels = side_labels(ctx, sources);
    let merged = merge_blob_content(&ContentMergeRequest {
        path,
        base: ContentSide { bytes: base_bytes.as_deref(), label: &labels[0] },
        ours: ContentSide { bytes: Some(&ours_bytes), label: &labels[1] },
        theirs: ContentSide { bytes: Some(&theirs_bytes), label: &labels[2] },
        style: ctx.style,
        marker_size: effective_marker_size(ctx, path, sources)?,
        favor,
        diff_algorithm: ctx.options.diff_algorithm,
        whitespace: ctx.options.whitespace,
    })?;
    merged_file(ctx, &merged.content, merged.clean, merged_mode)
}

fn merged_file(
    ctx: &MergeContext<'_>,
    content: &[u8],
    clean: bool,
    mode: i32,
) -> Result<FileMerge, Error> {
    let entry = (ctx.repo.blob(content).map_err(|error| git_err(OPERATION, error))?, mode);
    Ok(if clean { FileMerge::Clean(entry) } else { FileMerge::Conflicted(entry) })
}

fn side_labels(ctx: &MergeContext<'_>, sources: &Sources<'_>) -> [Vec<u8>; 3] {
    [
        sources.label(ctx.base_label, sources.base),
        sources.label(ctx.our_label, sources.ours),
        sources.label(ctx.their_label, sources.theirs),
    ]
}

fn drive(
    ctx: &MergeContext<'_>,
    path: &[u8],
    name: &str,
    command: &str,
    sides: [Option<Oid>; 3],
    sources: &Sources<'_>,
) -> Result<(Vec<u8>, bool), Error> {
    let mut contents = [Vec::new(), Vec::new(), Vec::new()];
    for (content, side) in contents.iter_mut().zip(sides) {
        if let Some(oid) = side {
            *content = blob_bytes(ctx.repo, oid)?;
        }
    }
    let [ancestor, ours, theirs] = &contents;
    let labels = side_labels(ctx, sources);
    let request = DriverRequest {
        name,
        command,
        path,
        ancestor,
        ours,
        theirs,
        marker_size: effective_marker_size(ctx, path, sources)?,
        labels: [&labels[0], &labels[1], &labels[2]],
        recursive: !ctx.recording(),
    };
    Ok(match run_driver(ctx.repo, ctx.policy, request, Some(ctx.checkpoint))? {
        DriverOutcome::Clean(content) => (content, true),
        DriverOutcome::Conflict(content) => (content, false),
    })
}

fn resolve_regular_mode(base: Option<Entry>, ours_mode: i32, theirs_mode: i32) -> i32 {
    match base {
        Some((_, base_mode)) if ours_mode == base_mode => theirs_mode,
        _ => ours_mode,
    }
}

fn handle_submodule_conflict(
    ctx: &MergeContext<'_>,
    path: &[u8],
    entries: PathEntries,
    ours_oid: Oid,
    theirs_oid: Oid,
    acc: &mut MergeAccumulator,
) -> Result<(), Error> {
    if let Some((base, MODE_COMMIT)) = entries.base
        && let Some(resolved) = submodule_descendant(ctx.repo, path, base, ours_oid, theirs_oid)?
    {
        record_clean(ctx, path, (resolved, MODE_COMMIT), acc);
        return Ok(());
    }
    let message = format!("CONFLICT (submodule): Merge conflict in {}", path_text(path));
    let kept = ctx.kept(&entries, (ours_oid, MODE_COMMIT));
    record_conflict(ctx, path, entries, kept, message, acc);
    Ok(())
}

fn submodule_descendant(
    repo: &Repository,
    path: &[u8],
    base: Oid,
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
    if !commit_is_descendant(&sub_repo, ours, base)?
        || !commit_is_descendant(&sub_repo, theirs, base)?
    {
        return Ok(None);
    }
    if commit_is_descendant(&sub_repo, theirs, ours)? {
        return Ok(Some(theirs));
    }
    if commit_is_descendant(&sub_repo, ours, theirs)? {
        return Ok(Some(ours));
    }
    Ok(None)
}

fn commit_is_descendant(repo: &Repository, descendant: Oid, ancestor: Oid) -> Result<bool, Error> {
    for commit in [descendant, ancestor] {
        match repo.find_commit(commit) {
            Ok(_) => {}
            Err(error) if error.code() == ErrorCode::NotFound => return Ok(false),
            Err(error) => return Err(git_err(OPERATION, error)),
        }
    }
    match repo.graph_descendant_of(descendant, ancestor) {
        Ok(value) => Ok(value),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(false),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn effective_marker_size(
    ctx: &MergeContext<'_>,
    path: &[u8],
    sources: &Sources<'_>,
) -> Result<u16, Error> {
    let base = marker_size_for(ctx.repo, path)?;
    Ok(base
        .saturating_add(MARKER_SIZE_DEPTH_STEP.saturating_mul(ctx.depth))
        .saturating_add(u16::from(sources.nested)))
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

fn stage_entry(entry: Option<(Oid, i32)>) -> Option<(u32, Oid)> {
    entry.map(|(oid, mode)| (mode as u32, oid))
}

// A regular file's raw mode can carry any permission bits a filesystem or
// an old repository wrote (100664, 100600, ...); git treats every one of
// them as a blob, never only the two canonical values. NGG-4248 (M M3).
fn is_regular_mode(mode: i32) -> bool {
    mode & FILE_TYPE_MASK == MODE_BLOB & FILE_TYPE_MASK
}

fn path_text(path: &[u8]) -> String {
    String::from_utf8_lossy(path).into_owned()
}

// git leaves the link or submodule at the path and moves the file aside.
fn settle_distinct_types(
    ctx: &MergeContext<'_>,
    sides: &[SideView<'_>; 2],
    acc: &mut MergeAccumulator,
) -> Result<(), Error> {
    for (path, entries) in std::mem::take(&mut acc.distinct_types) {
        let (Some(ours), Some(theirs)) = (entries.ours, entries.theirs) else {
            continue;
        };
        let both = !is_regular_mode(ours.1) && !is_regular_mode(theirs.1);
        let moved = if both { "both" } else { "one" };
        acc.messages.push(format!(
            "CONFLICT (distinct types): {} had different types on each side; renamed {moved} of them so each can be recorded somewhere.",
            path_text(&path),
        ));
        for (slot, label, entry) in [(1, ctx.our_label, ours), (2, ctx.their_label, theirs)] {
            let name = if both || is_regular_mode(entry.1) {
                aside_path(&path, label, sides, &acc.result)?
            } else {
                path.clone()
            };
            let base = entries.base.filter(|(_, mode)| same_type(*mode, entry.1));
            let mut stages = [stage_entry(base), None, None];
            stages[slot] = stage_entry(Some(entry));
            acc.conflicts.push(ConflictStages { path: name.clone(), entries: stages });
            acc.result.insert(name, entry);
        }
    }
    Ok(())
}

fn settle_directory_clashes(
    ctx: &MergeContext<'_>,
    sides: &[SideView<'_>; 2],
    acc: &mut MergeAccumulator,
) -> Result<(), Error> {
    let directories: BTreeSet<Vec<u8>> =
        acc.result.keys().flat_map(|path| directory_prefixes(path)).collect();
    let clashing: Vec<(Vec<u8>, Entry)> = acc
        .result
        .iter()
        .filter(|(path, _)| directories.contains(*path))
        .map(|(path, entry)| (path.clone(), *entry))
        .collect();
    for (path, entry) in clashing {
        acc.result.remove(&path);
        // The file is staged at the aside path, single-sided: `path` is a
        // directory in the result and cannot also carry an index entry.
        // See NGG-4248 (review B M12).
        let is_ours = sides[0].entries.contains_key(&path);
        let label = if is_ours { ctx.our_label } else { ctx.their_label };
        let aside = aside_path(&path, label, sides, &acc.result)?;
        if ctx.recording() {
            acc.messages.push(format!(
                "CONFLICT (file/directory): directory in the way of {} from {}; moving it to {} instead.",
                path_text(&path),
                path_text(label),
                path_text(&aside),
            ));
            let mut recorded = false;
            for conflict in acc.conflicts.iter_mut().filter(|conflict| conflict.path == path) {
                conflict.path.clone_from(&aside);
                recorded = true;
            }
            if !recorded {
                let staged = stage_entry(Some(entry));
                let entries = if is_ours { [None, staged, None] } else { [None, None, staged] };
                acc.conflicts.push(ConflictStages { path: aside.clone(), entries });
            }
        }
        acc.result.insert(aside, entry);
    }
    Ok(())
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

fn aside_path(
    path: &[u8],
    label: &[u8],
    sides: &[SideView<'_>; 2],
    result: &FlatEntries,
) -> Result<Vec<u8>, Error> {
    let mut name = path.to_vec();
    name.push(b'~');
    name.extend(label.iter().map(|byte| if *byte == b'/' { b'_' } else { *byte }));
    let mut candidate = name.clone();
    let mut suffix = 0u32;
    while result.contains_key(&candidate)
        || sides[0].contains(&candidate)?
        || sides[1].contains(&candidate)?
    {
        candidate = name.clone();
        candidate.extend_from_slice(format!("_{suffix}").as_bytes());
        suffix += 1;
    }
    Ok(candidate)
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
