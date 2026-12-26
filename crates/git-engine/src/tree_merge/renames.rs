use std::collections::hash_map::{DefaultHasher, Entry as Slot};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::Hasher;

use git2::{ErrorCode, Oid, Repository, Tree};
use shared_errors::Error;

use super::{
    ConflictStages, Entry, FileMerge, FlatEntries, MODE_COMMIT, MergeAccumulator, MergeContext,
    OPERATION, PathEntries, SideView, Sources, blob_bytes, classify_path, is_binary,
    is_regular_mode, merge_file, path_text, same_type, stage_entry, with_prefix,
};
use crate::merge_options::RenameMode;
use crate::repository::git_err;

// git defaults merge.renameLimit to 7000 (not diff.renameLimit's 1000)
// when neither it nor diff.renameLimit is configured; see git-config(1).
const DEFAULT_RENAME_LIMIT: usize = 7000;
const SIMILARITY_THRESHOLD: f32 = 0.5;
const FULL_SIMILARITY: f32 = 1.0;
const OURS: usize = 0;
const THEIRS: usize = 1;

type RenameMap = BTreeMap<Vec<u8>, Vec<u8>>;

#[derive(Default)]
pub(super) struct DetectedRenames {
    sides: [RenameMap; 2],
    relocated: BTreeMap<Vec<u8>, Relocation>,
}

struct Relocation {
    old: Vec<u8>,
    side: usize,
    is_conflict: bool,
}

pub(super) fn detect(
    ctx: &MergeContext<'_>,
    base: &FlatEntries,
    ours: &FlatEntries,
    theirs: &FlatEntries,
) -> Result<DetectedRenames, Error> {
    if !renames_enabled(ctx.repo, ctx.options)? {
        return Ok(DetectedRenames::default());
    }
    let limit = rename_limit(ctx.repo)?;
    let threshold = similarity_threshold(ctx.options);
    let sides = [
        detect_side(ctx, base, ours, limit, threshold)?,
        detect_side(ctx, base, theirs, limit, threshold)?,
    ];
    Ok(DetectedRenames { sides, relocated: BTreeMap::new() })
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
    for key in ["merge.renames", "diff.renames"] {
        if let Some(setting) = crate::diff::rename_setting(&config, key)? {
            return Ok(setting.enabled());
        }
    }
    Ok(true)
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

// merge.directoryRenames is a tri-state, not a plain bool: "conflict" plus
// any git boolean spelling (yes/no/on/off/1/0), not only "true"/"false".
// NGG-4248 (review M L2).
fn directory_rename_policy(repo: &Repository) -> Result<DirectoryRenamePolicy, Error> {
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    match config.get_string("merge.directoryRenames") {
        Ok(value) if value.eq_ignore_ascii_case("conflict") => Ok(DirectoryRenamePolicy::Conflict),
        Ok(value) => git2::Config::parse_bool(&value)
            .map(|enabled| {
                if enabled { DirectoryRenamePolicy::Apply } else { DirectoryRenamePolicy::Disabled }
            })
            .map_err(|error| git_err(OPERATION, error)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(DirectoryRenamePolicy::Conflict),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

struct Candidate {
    path: Vec<u8>,
    oid: Oid,
    size: usize,
    regular: bool,
}

impl Candidate {
    fn name(&self) -> &[u8] {
        split_directory(&self.path).1
    }
}

fn split_directory(path: &[u8]) -> (Option<&[u8]>, &[u8]) {
    match path.iter().rposition(|&byte| byte == b'/') {
        Some(separator) => (Some(&path[..separator]), &path[separator + 1..]),
        None => (None, path),
    }
}

// A gitlink's oid names a submodule commit, never a blob. git pairs no
// empty files in a merge. NGG-4248 (review B H4).
fn candidates(
    repo: &Repository,
    present: &FlatEntries,
    absent: &FlatEntries,
) -> Result<Vec<Candidate>, Error> {
    let odb = repo.odb().map_err(|error| git_err(OPERATION, error))?;
    let mut found = Vec::new();
    for (path, (oid, mode)) in present {
        if *mode == MODE_COMMIT || absent.contains_key(path) {
            continue;
        }
        let size = match odb.read_header(*oid) {
            Ok((size, _)) => size,
            Err(error) => {
                return Err(crate::tree_switch::object_lookup_error(repo, *oid, OPERATION, error)?);
            }
        };
        if size > 0 {
            let regular = is_regular_mode(*mode);
            found.push(Candidate { path: path.clone(), oid: *oid, size, regular });
        }
    }
    Ok(found)
}

struct Pairing {
    deleted: Vec<Candidate>,
    added: Vec<Candidate>,
    deleted_used: Vec<bool>,
    added_used: Vec<bool>,
    renamed: RenameMap,
}

impl Pairing {
    fn pair(&mut self, old: usize, new: usize) {
        self.deleted_used[old] = true;
        self.added_used[new] = true;
        self.renamed.insert(self.deleted[old].path.clone(), self.added[new].path.clone());
    }
}

fn open_files(files: &[Candidate], used: &[bool]) -> Vec<usize> {
    (0..files.len()).filter(|&index| !used[index] && files[index].regular).collect()
}

fn detect_side(
    ctx: &MergeContext<'_>,
    base: &FlatEntries,
    target: &FlatEntries,
    limit: usize,
    threshold: f32,
) -> Result<RenameMap, Error> {
    if base.keys().all(|path| target.contains_key(path))
        || target.keys().all(|path| base.contains_key(path))
    {
        return Ok(RenameMap::new());
    }
    let deleted = candidates(ctx.repo, base, target)?;
    let added = candidates(ctx.repo, target, base)?;
    let mut pairing = Pairing {
        deleted_used: vec![false; deleted.len()],
        added_used: vec![false; added.len()],
        deleted,
        added,
        renamed: RenameMap::new(),
    };
    pair_identical(&mut pairing);
    let mut scorer = Scorer { ctx, threshold, chunks: HashMap::new() };
    pair_same_names(&mut pairing, &mut scorer)?;
    let deleted = open_files(&pairing.deleted, &pairing.deleted_used);
    let added = open_files(&pairing.added, &pairing.added_used);
    if deleted.len().saturating_mul(added.len()) > limit.saturating_mul(limit) {
        return Ok(pairing.renamed);
    }
    let mut scored = Vec::new();
    for &old in &deleted {
        (ctx.checkpoint)()?;
        for &new in &added {
            let (from, to) = (&pairing.deleted[old], &pairing.added[new]);
            if let Some(score) = scorer.score(from, to)? {
                scored.push((score, from.name() == to.name(), old, new));
            }
        }
    }
    scored.sort_by(|left, right| right.0.total_cmp(&left.0).then(right.1.cmp(&left.1)));
    for (_, _, old, new) in scored {
        if !pairing.deleted_used[old] && !pairing.added_used[new] {
            pairing.pair(old, new);
        }
    }
    Ok(pairing.renamed)
}

fn pair_identical(pairing: &mut Pairing) {
    let mut sources: HashMap<Oid, Vec<usize>> = HashMap::new();
    for (index, old) in pairing.deleted.iter().enumerate() {
        sources.entry(old.oid).or_default().push(index);
    }
    for new in 0..pairing.added.len() {
        let target = &pairing.added[new];
        let Some(same) = sources.get_mut(&target.oid) else {
            continue;
        };
        let fits = |old: &usize| pairing.deleted[*old].regular == target.regular;
        let position = same
            .iter()
            .position(|old| fits(old) && pairing.deleted[*old].name() == target.name())
            .or_else(|| same.iter().position(fits));
        if let Some(position) = position {
            let old = same.remove(position);
            pairing.pair(old, new);
        }
    }
}

// git pairs a file name that is unique on both sides first, at a score
// halfway between the threshold and a full match.
fn pair_same_names(pairing: &mut Pairing, scorer: &mut Scorer<'_>) -> Result<(), Error> {
    let sources = unique_names(&pairing.deleted, &pairing.deleted_used);
    let targets = unique_names(&pairing.added, &pairing.added_used);
    let required = f32::midpoint(scorer.threshold, FULL_SIMILARITY);
    let mut pairs = Vec::new();
    for (name, old) in &sources {
        if let (Some(old), Some(Some(new))) = (old, targets.get(name))
            && scorer
                .score(&pairing.deleted[*old], &pairing.added[*new])?
                .is_some_and(|score| score >= required)
        {
            pairs.push((*old, *new));
        }
    }
    for (old, new) in pairs {
        pairing.pair(old, new);
    }
    Ok(())
}

fn unique_names<'a>(files: &'a [Candidate], used: &[bool]) -> HashMap<&'a [u8], Option<usize>> {
    let mut names = HashMap::new();
    for index in open_files(files, used) {
        match names.entry(files[index].name()) {
            Slot::Occupied(mut taken) => {
                taken.insert(None);
            }
            Slot::Vacant(free) => {
                free.insert(Some(index));
            }
        }
    }
    names
}

// Similarity is the share of bytes in lines (long ones cut into pieces)
// that both files hold, so an inserted line moves nothing else. NGG-4248
// (review B M3), proof in exp-fixB2/rn5-6 and exp-mergefix/run3.sh.
const SIMILARITY_CHUNK_BYTES: usize = 64;

type Chunks = BTreeMap<u64, usize>;

struct Scorer<'a> {
    ctx: &'a MergeContext<'a>,
    threshold: f32,
    chunks: HashMap<Oid, Chunks>,
}

impl Scorer<'_> {
    fn score(&mut self, old: &Candidate, new: &Candidate) -> Result<Option<f32>, Error> {
        let largest = old.size.max(new.size) as f32;
        if (old.size.min(new.size) as f32) < largest * self.threshold {
            return Ok(None);
        }
        for file in [old, new] {
            if let Slot::Vacant(slot) = self.chunks.entry(file.oid) {
                (self.ctx.checkpoint)()?;
                slot.insert(chunks_of(&blob_bytes(self.ctx.repo, file.oid)?));
            }
        }
        let (Some(from), Some(to)) = (self.chunks.get(&old.oid), self.chunks.get(&new.oid)) else {
            return Ok(None);
        };
        let score = shared_bytes(from, to) as f32 / largest;
        Ok((score >= self.threshold).then_some(score))
    }
}

fn shared_bytes(left: &Chunks, right: &Chunks) -> usize {
    let (few, many) = if left.len() <= right.len() { (left, right) } else { (right, left) };
    few.iter().filter_map(|(chunk, bytes)| many.get(chunk).map(|other| bytes.min(other))).sum()
}

fn chunks_of(bytes: &[u8]) -> Chunks {
    let is_text = !is_binary(bytes);
    let mut chunks = Chunks::new();
    let mut chunk = Vec::with_capacity(SIMILARITY_CHUNK_BYTES);
    for (index, &byte) in bytes.iter().enumerate() {
        if is_text && byte == b'\r' && bytes.get(index + 1) == Some(&b'\n') {
            continue;
        }
        chunk.push(byte);
        if byte == b'\n' || chunk.len() == SIMILARITY_CHUNK_BYTES {
            count_chunk(&mut chunks, &mut chunk);
        }
    }
    if !chunk.is_empty() {
        count_chunk(&mut chunks, &mut chunk);
    }
    chunks
}

fn count_chunk(chunks: &mut Chunks, chunk: &mut Vec<u8>) {
    let mut hasher = DefaultHasher::new();
    hasher.write(chunk);
    *chunks.entry(hasher.finish()).or_insert(0) += chunk.len();
    chunk.clear();
}

fn other(side: usize) -> usize {
    THEIRS - side
}

// The root directory has no name of its own.
enum DirectoryTarget {
    Renamed(Option<Vec<u8>>),
    Split,
}

// A directory counts as renamed only once nothing is left at the old path;
// its files name the new one by majority. NGG-4248 (review B H3).
fn renamed_directories(
    renames: &RenameMap,
    mover: &SideView<'_>,
) -> Result<BTreeMap<Vec<u8>, DirectoryTarget>, Error> {
    let mut votes: BTreeMap<&[u8], BTreeMap<Option<&[u8]>, usize>> = BTreeMap::new();
    for (old, new) in renames {
        let mut from = split_directory(old).0;
        let mut to = split_directory(new).0;
        while let Some(directory) = from
            && from != to
        {
            *votes.entry(directory).or_default().entry(to).or_insert(0) += 1;
            let Some(target) = to else {
                break;
            };
            let (from_parent, from_name) = split_directory(directory);
            let (to_parent, to_name) = split_directory(target);
            if from_name != to_name {
                break;
            }
            from = from_parent;
            to = to_parent;
        }
    }
    let mut directories = BTreeMap::new();
    for (directory, targets) in votes {
        if mover.contains(directory)? {
            continue;
        }
        let most = targets.values().max();
        let mut leading = targets.iter().filter(|(_, count)| Some(*count) == most);
        let target = match (leading.next(), leading.next()) {
            (Some((target, _)), None) => DirectoryTarget::Renamed(target.map(<[u8]>::to_vec)),
            _ => DirectoryTarget::Split,
        };
        directories.insert(directory.to_vec(), target);
    }
    Ok(directories)
}

pub(super) fn relocate(
    ctx: &MergeContext<'_>,
    renamed: &mut DetectedRenames,
    base: &FlatEntries,
    sides: [&mut FlatEntries; 2],
    trees: [Option<&Tree<'_>>; 2],
    acc: &mut MergeAccumulator,
) -> Result<(), Error> {
    let policy = directory_rename_policy(ctx.repo)?;
    if policy == DirectoryRenamePolicy::Disabled {
        return Ok(());
    }
    let mut directories = [
        renamed_directories(&renamed.sides[OURS], &view(&sides, trees, OURS))?,
        renamed_directories(&renamed.sides[THEIRS], &view(&sides, trees, THEIRS))?,
    ];
    let [ours, theirs] = &mut directories;
    ours.retain(|directory, _| theirs.remove(directory).is_none());
    let labels = [ctx.our_label, ctx.their_label].map(path_text);
    for mover in [OURS, THEIRS] {
        let side = other(mover);
        let mut moves: BTreeMap<Vec<u8>, Vec<Vec<u8>>> = BTreeMap::new();
        for path in sides[side].keys().filter(|path| !base.contains_key(*path)) {
            let (Some(directory), name) = split_directory(path) else {
                continue;
            };
            match directories[mover].get(directory) {
                None => {}
                Some(DirectoryTarget::Split) => {
                    let message = format!(
                        "CONFLICT (directory rename split): Unclear where to rename {} to; it was renamed to multiple other directories, with no destination getting a majority of the files.",
                        path_text(directory),
                    );
                    leave_in_place(ctx, path, message, acc);
                }
                Some(DirectoryTarget::Renamed(target)) => {
                    let new = match target {
                        Some(target) if directories[side].contains_key(target) => continue,
                        Some(target) => with_prefix(target, name),
                        None => name.to_vec(),
                    };
                    moves.entry(new).or_default().push(path.clone());
                }
            }
        }
        let mut moved = RenameMap::new();
        for (new, olds) in moves {
            let [old] = olds.as_slice() else {
                let names: Vec<String> = olds.iter().map(|old| path_text(old)).collect();
                let message = format!(
                    "CONFLICT (implicit dir rename): Cannot map more than one path to {}; implicit directory renames tried to put these paths there: {}",
                    path_text(&new),
                    names.join(", "),
                );
                leave_in_place(ctx, &olds[0], message, acc);
                continue;
            };
            if view(&sides, trees, side).contains(&new)? {
                let message = format!(
                    "CONFLICT (implicit dir rename): Existing file/dir at {} in the way of implicit directory rename(s) putting the following path(s) there: {}.",
                    path_text(&new),
                    path_text(old),
                );
                leave_in_place(ctx, old, message, acc);
                continue;
            }
            let Some(entry) = sides[side].remove(old) else {
                continue;
            };
            sides[side].insert(new.clone(), entry);
            moved.insert(old.clone(), new.clone());
            let is_conflict = policy == DirectoryRenamePolicy::Conflict;
            if ctx.recording() {
                let (from, to) = (path_text(old), path_text(&new));
                let (adder, renamer) = (&labels[side], &labels[mover]);
                acc.messages.push(if is_conflict {
                    format!(
                        "CONFLICT (file location): {from} added in {adder} inside a directory that was renamed in {renamer}, suggesting it should perhaps be moved to {to}.",
                    )
                } else {
                    format!(
                        "Path updated: {from} added in {adder} inside a directory that was renamed in {renamer}; moving it to {to}.",
                    )
                });
            }
            renamed.relocated.insert(new, Relocation { old: old.clone(), side, is_conflict });
        }
        for target in renamed.sides[side].values_mut() {
            if let Some(new) = moved.get(target) {
                target.clone_from(new);
            }
        }
    }
    Ok(())
}

fn view<'a>(
    sides: &'a [&mut FlatEntries; 2],
    trees: [Option<&'a Tree<'a>>; 2],
    side: usize,
) -> SideView<'a> {
    SideView { entries: &*sides[side], tree: trees[side] }
}

// The path keeps its place and its clean index entry, and the merge still
// stops, as git does.
fn leave_in_place(
    ctx: &MergeContext<'_>,
    path: &[u8],
    message: String,
    acc: &mut MergeAccumulator,
) {
    if ctx.recording() {
        acc.messages.push(message);
        acc.conflicts.push(ConflictStages { path: path.to_vec(), entries: [None; 3] });
    }
}

struct Destination<'a> {
    entries: PathEntries,
    names: [&'a [u8]; 3],
    needs_stages: bool,
}

type Destinations<'a> = BTreeMap<&'a [u8], Destination<'a>>;

fn side_entry(entries: &mut PathEntries, side: usize) -> &mut Option<Entry> {
    if side == OURS { &mut entries.ours } else { &mut entries.theirs }
}

fn place<'map, 'a>(
    destinations: &'map mut Destinations<'a>,
    path: &'a [u8],
    side: usize,
    entry: Entry,
) -> &'map mut Destination<'a> {
    let destination = destinations.entry(path).or_insert(Destination {
        entries: PathEntries { base: None, ours: None, theirs: None },
        names: [path; 3],
        needs_stages: false,
    });
    *side_entry(&mut destination.entries, side) = Some(entry);
    destination
}

struct Sides<'a> {
    flats: [&'a FlatEntries; 2],
    renames: &'a [RenameMap; 2],
    targets: [BTreeSet<&'a [u8]>; 2],
    added_in: [BTreeSet<Option<&'a [u8]>>; 2],
}

impl<'a> Sides<'a> {
    fn new(base: &FlatEntries, flats: [&'a FlatEntries; 2], renames: &'a [RenameMap; 2]) -> Self {
        let targets =
            [OURS, THEIRS].map(|side| renames[side].values().map(Vec::as_slice).collect());
        let added_in = flats.map(|flat| {
            flat.keys()
                .filter(|path| !base.contains_key(*path))
                .map(|path| split_directory(path).0)
                .collect()
        });
        Self { flats, renames, targets, added_in }
    }

    // A path the side added itself, not one a rename put there.
    fn added(&self, side: usize, path: &[u8]) -> Option<Entry> {
        let is_renamed = self.targets[side].contains(path);
        self.flats[side].get(path).copied().filter(|_| !is_renamed)
    }
}

struct Rename<'a> {
    side: usize,
    old: &'a [u8],
    new: &'a [u8],
    base: Entry,
    moved: Entry,
}

pub(super) fn apply(
    ctx: &MergeContext<'_>,
    renamed: &DetectedRenames,
    base: &FlatEntries,
    flats: [&FlatEntries; 2],
    acc: &mut MergeAccumulator,
) -> Result<BTreeSet<Vec<u8>>, Error> {
    let sides = Sides::new(base, flats, &renamed.sides);
    let mut destinations = Destinations::new();
    let mut handled = BTreeSet::new();
    for side in [OURS, THEIRS] {
        for (old, new) in &renamed.sides[side] {
            (ctx.checkpoint)()?;
            if side == THEIRS && renamed.sides[OURS].contains_key(old) {
                continue;
            }
            let (Some(base), Some(moved)) = (base.get(old), flats[side].get(new)) else {
                continue;
            };
            let rename = Rename { side, old, new, base: *base, moved: *moved };
            handled.insert(old.clone());
            handled.insert(new.clone());
            if let Some(both) = follow(ctx, &sides, &rename, &mut destinations, acc)? {
                handled.insert(both.to_vec());
            }
        }
    }
    for (new, relocation) in &renamed.relocated {
        if destinations.contains_key(new.as_slice()) {
            continue;
        }
        let mut names = [new.as_slice(); 3];
        names[relocation.side + 1] = &relocation.old;
        let entries = PathEntries {
            base: base.get(new).copied(),
            ours: flats[OURS].get(new).copied(),
            theirs: flats[THEIRS].get(new).copied(),
        };
        destinations.insert(new, Destination { entries, names, needs_stages: false });
        handled.insert(new.clone());
    }
    for (path, destination) in destinations {
        let relocation = renamed.relocated.get(path);
        settle(ctx, path, &destination, relocation, &sides, acc)?;
    }
    Ok(handled)
}

fn follow<'a>(
    ctx: &MergeContext<'_>,
    sides: &Sides<'a>,
    rename: &Rename<'a>,
    destinations: &mut Destinations<'a>,
    acc: &mut MergeAccumulator,
) -> Result<Option<&'a [u8]>, Error> {
    let Rename { side, old, new, base, moved } = *rename;
    let far = other(side);
    let labels = [ctx.our_label, ctx.their_label].map(path_text);
    let far_flat = sides.flats[far];
    if let Some(far_new) = sides.renames[far].get(old).map(Vec::as_slice) {
        let Some(&far_moved) = far_flat.get(far_new) else {
            return Ok(None);
        };
        if far_new == new {
            let destination = place(destinations, new, side, moved);
            *side_entry(&mut destination.entries, far) = Some(far_moved);
            destination.entries.base = Some(base);
            destination.names = [old, new, new];
            return Ok(Some(far_new));
        }
        let contents = match nested_merge(ctx, rename, far_moved, far_new)? {
            Some(merged) => [merged.entry(); 2],
            None => [moved, far_moved],
        };
        for (path, side, entry) in [(new, side, contents[0]), (far_new, far, contents[1])] {
            place(destinations, path, side, entry).needs_stages = true;
            if let Some(added) = sides.added(other(side), path) {
                place(destinations, path, other(side), added);
            }
        }
        if ctx.recording() {
            acc.messages.push(format!(
                "CONFLICT (rename/rename): {} renamed to {} in {} and to {} in {}.",
                path_text(old),
                path_text(new),
                labels[side],
                path_text(far_new),
                labels[far],
            ));
            let entries = [stage_entry(Some(base)), None, None];
            acc.conflicts.push(ConflictStages { path: old.to_vec(), entries });
        }
        return Ok(Some(far_new));
    }
    let far_old = far_flat.get(old).copied().filter(|entry| same_type(entry.1, base.1));
    if far_old.is_none() {
        match far_flat.get(old) {
            Some(&replaced) => {
                acc.result.insert(old.to_vec(), replaced);
            }
            None if ctx.recording() => acc.messages.push(format!(
                "CONFLICT (rename/delete): {} renamed to {} in {}, but deleted in {}.",
                path_text(old),
                path_text(new),
                labels[side],
                labels[far],
            )),
            None => {}
        }
    }
    if !far_flat.contains_key(new) {
        let destination = place(destinations, new, side, moved);
        destination.entries.base = Some(base);
        destination.needs_stages = far_old.is_none();
        destination.names[0] = old;
        destination.names[far + 1] = old;
        *side_entry(&mut destination.entries, far) = far_old;
        return Ok(None);
    }
    let far_added = sides.added(far, new);
    let mut entry = moved;
    if let Some(far_old) = far_old
        && let Some(merged) = nested_merge(ctx, rename, far_old, old)?
    {
        entry = merged.entry();
    }
    if far_added == Some(moved) {
        acc.result.insert(new.to_vec(), entry);
        return Ok(None);
    }
    place(destinations, new, side, entry);
    if let Some(far_added) = far_added {
        place(destinations, new, far, far_added);
    }
    Ok(None)
}

// The renamed file first takes the other side's edits of the old one, with
// markers one longer, as it may meet a second file at the new name.
fn nested_merge(
    ctx: &MergeContext<'_>,
    rename: &Rename<'_>,
    far: Entry,
    far_name: &[u8],
) -> Result<Option<FileMerge>, Error> {
    if !is_regular_mode(rename.moved.1) || !is_regular_mode(far.1) {
        return Ok(None);
    }
    let (ours, theirs, names) = if rename.side == OURS {
        (rename.moved, far, [rename.new, far_name])
    } else {
        (far, rename.moved, [far_name, rename.new])
    };
    let sources = Sources { base: rename.old, ours: names[0], theirs: names[1], nested: true };
    merge_file(ctx, rename.new, Some(rename.base), ours, theirs, &sources).map(Some)
}

fn settle(
    ctx: &MergeContext<'_>,
    path: &[u8],
    destination: &Destination<'_>,
    relocation: Option<&Relocation>,
    sides: &Sides<'_>,
    acc: &mut MergeAccumulator,
) -> Result<(), Error> {
    let entries = destination.entries;
    let one_sided = entries.ours.is_none() || entries.theirs.is_none();
    if destination.needs_stages && one_sided {
        let kept = if ctx.recording() { entries.ours.or(entries.theirs) } else { entries.base };
        if let Some(entry) = kept.or(entries.ours).or(entries.theirs) {
            acc.result.insert(path.to_vec(), entry);
        }
        push_stages(ctx, path, entries, acc);
        return Ok(());
    }
    let known = acc.conflicts.len() + acc.distinct_types.len();
    let [base, ours, theirs] = destination.names;
    classify_path(ctx, path, entries, &Sources { base, ours, theirs, nested: false }, acc)?;
    let Some(relocation) = relocation.filter(|relocation| relocation.is_conflict) else {
        return Ok(());
    };
    if known != acc.conflicts.len() + acc.distinct_types.len() {
        return Ok(());
    }
    let mut staged = entries;
    // git tracks a rename nobody else edited only when the other side added
    // a file beside the old name; else it sees a plain added file.
    let is_tracked = sides.renames[relocation.side].contains_key(base)
        && sides.added_in[other(relocation.side)].contains(&split_directory(base).0);
    if !is_tracked {
        staged = PathEntries { base: None, ours: None, theirs: None };
        *side_entry(&mut staged, relocation.side) = acc.result.get(path).copied();
    }
    push_stages(ctx, path, staged, acc);
    Ok(())
}

fn push_stages(
    ctx: &MergeContext<'_>,
    path: &[u8],
    entries: PathEntries,
    acc: &mut MergeAccumulator,
) {
    if ctx.recording() {
        acc.conflicts.push(ConflictStages {
            path: path.to_vec(),
            entries: [
                stage_entry(entries.base),
                stage_entry(entries.ours),
                stage_entry(entries.theirs),
            ],
        });
    }
}
