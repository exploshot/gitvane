mod position;
mod read;
mod repository;
mod revision;
mod store;
mod working;

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use shared_errors::{Error, LoreRefusal};

pub use crate::position::{LorePosition, LoreWork};
use crate::read::{Budget, absent, too_large, unreadable};
use crate::repository::Repository;
pub use crate::repository::{configured_author, configured_server};
pub use crate::revision::LoreLink;
use crate::revision::{FileNode, Files, State, index};
use crate::store::{Hash, Id};
pub use crate::working::{LoreStagedFile, compare_staged};

pub const MAX_HISTORY_REVISIONS: usize = 1_000;
pub const MAX_AWAITED_REVISIONS: usize = 1_000;
pub const MAX_CHANGED_FILES: usize = 5_000;
pub const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
pub const MAX_REVISION_BYTES: u64 = 64 * 1024 * 1024;
const MAX_HISTORY_TEXT_BYTES: u64 = 16 * 1024 * 1024;

const MESSAGE: &[u8] = b"message";
const CREATED_BY: &[u8] = b"created-by";
const TIMESTAMP: &[u8] = b"timestamp";

pub type Checkpoint<'a> = &'a dyn Fn() -> Result<(), Error>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoreRevision {
    pub id: String,
    pub number: u64,
    pub parents: Vec<String>,
    pub author: Option<String>,
    pub message: Option<String>,
    pub created_millis: Option<u64>,
    pub damage: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoreHistory {
    pub head: Option<String>,
    pub revisions: Vec<LoreRevision>,
    pub awaited: Vec<String>,
}

#[derive(Clone, Copy, Debug)]
pub enum LoreComparison<'a> {
    Revision(&'a str),
    Staged,
    Working(&'a [String]),
}

impl<'a> From<&'a str> for LoreComparison<'a> {
    fn from(revision: &'a str) -> Self {
        Self::Revision(revision)
    }
}

impl<'a> From<&'a String> for LoreComparison<'a> {
    fn from(revision: &'a String) -> Self {
        Self::Revision(revision)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoreFileAction {
    Added,
    Modified,
    Deleted,
    Moved,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoreChangedFile {
    pub path: String,
    pub moved_from: Option<String>,
    pub action: LoreFileAction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoreChangedFiles {
    pub files: Vec<LoreChangedFile>,
    pub more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoreFileContents {
    pub before: Option<Vec<u8>>,
    pub after: Option<Vec<u8>>,
}

#[derive(Debug)]
pub struct LoreFileChange {
    pub file: LoreChangedFile,
    pub contents: Result<LoreFileContents, Error>,
}

#[derive(Debug)]
pub struct LoreFileChanges {
    pub files: Vec<LoreFileChange>,
    pub more: bool,
}

enum Source {
    Stored(FileNode),
    Disk(PathBuf),
}

impl Source {
    fn content(&self, repository: &Repository<'_>) -> Result<Vec<u8>, Error> {
        match self {
            Self::Stored(node) => node.bytes(&repository.store),
            Self::Disk(path) => read::file(path, MAX_FILE_BYTES)?
                .ok_or_else(|| absent(format!("{} is missing", path.display()))),
        }
    }

    fn shown_bytes(&self) -> u64 {
        match self {
            Self::Stored(node) if node.size <= MAX_FILE_BYTES => node.size,
            _ => 0,
        }
    }
}

struct Change {
    file: LoreChangedFile,
    before: Option<Source>,
    after: Option<Source>,
}

impl Change {
    fn new(
        path: String,
        action: LoreFileAction,
        before: Option<FileNode>,
        after: Option<FileNode>,
    ) -> Self {
        let file = LoreChangedFile { path, moved_from: None, action };
        Self { file, before: before.map(Source::Stored), after: after.map(Source::Stored) }
    }
}

type Held = Result<State, String>;

pub fn history(
    root: &Path,
    awaited: Option<&[String]>,
    limit: usize,
    checkpoint: Checkpoint<'_>,
) -> Result<LoreHistory, Error> {
    let repository = Repository::open(root, checkpoint)?;
    let limit = limit.min(MAX_HISTORY_REVISIONS);
    let mut texts = Budget::new(MAX_HISTORY_TEXT_BYTES, "the history holds too much text");
    let head = repository.current()?;
    let mut open = BTreeMap::new();
    match awaited {
        None => {
            if let Some(head) = head {
                open.insert(head, Ok(State::load(&repository.store, &head)?));
            }
        }
        Some(awaited) => {
            for revision in awaited {
                let revision = revision_hash(revision)?;
                open.insert(revision, held(&repository, &revision)?);
            }
        }
    }
    let mut revisions = Vec::new();
    while revisions.len() < limit {
        if open.len() > MAX_AWAITED_REVISIONS {
            return Err(too_large("the history has too many open lines"));
        }
        let newest = open
            .iter()
            .max_by_key(|(_, held)| held.as_ref().ok().map(|state| state.number))
            .map(|(revision, _)| *revision);
        let Some((revision, held_state)) = newest.and_then(|newest| open.remove_entry(&newest))
        else {
            break;
        };
        let described = match held_state {
            Err(damage) => damaged(&revision, 0, Vec::new(), damage),
            Ok(state) => {
                for parent in state.parent_hashes() {
                    let older = match open.entry(parent) {
                        Entry::Occupied(known) => known.into_mut(),
                        Entry::Vacant(unknown) => unknown.insert(held(&repository, &parent)?),
                    };
                    if older.as_ref().is_ok_and(|older| older.number >= state.number) {
                        return Err(unreadable("revision numbers do not fall towards the past"));
                    }
                }
                match describe(&repository, &revision, &state) {
                    Ok(described) => described,
                    Err(error) if Some(revision) != head && marks(&error) => {
                        let parents = state.parent_hashes().iter().map(hex).collect();
                        damaged(&revision, state.number, parents, error.to_string())
                    }
                    Err(error) => return Err(error),
                }
            }
        };
        for text in described.author.iter().chain(&described.message) {
            texts.take(text.len())?;
        }
        revisions.push(described);
    }
    Ok(LoreHistory {
        head: head.as_ref().map(hex),
        revisions,
        awaited: open.keys().map(hex).collect(),
    })
}

fn marks(error: &Error) -> bool {
    matches!(
        error,
        Error::Lore { refusal: LoreRefusal::Unreadable | LoreRefusal::NotOnThisComputer, .. }
    )
}

fn held(repository: &Repository<'_>, revision: &Hash) -> Result<Held, Error> {
    match State::load(&repository.store, revision) {
        Ok(state) => Ok(Ok(state)),
        Err(error) if marks(&error) => Ok(Err(error.to_string())),
        Err(error) => Err(error),
    }
}

fn damaged(revision: &Hash, number: u64, parents: Vec<String>, damage: String) -> LoreRevision {
    LoreRevision {
        id: hex(revision),
        number,
        parents,
        author: None,
        message: None,
        created_millis: None,
        damage: Some(damage),
    }
}

pub fn revision(
    root: &Path,
    revision: &str,
    checkpoint: Checkpoint<'_>,
) -> Result<LoreRevision, Error> {
    let repository = Repository::open(root, checkpoint)?;
    let hash = revision_hash(revision)?;
    describe(&repository, &hash, &State::load(&repository.store, &hash)?)
}

pub fn absent_revisions(
    root: &Path,
    named: impl IntoIterator<Item = String>,
    checkpoint: Checkpoint<'_>,
) -> Result<Vec<String>, Error> {
    let repository = Repository::open(root, checkpoint)?;
    let mut absent = Vec::new();
    for revision in named {
        match State::load(&repository.store, &revision_hash(&revision)?) {
            Err(Error::Lore { refusal: LoreRefusal::NotOnThisComputer, .. }) => {
                absent.push(revision);
            }
            Err(error) if !marks(&error) => return Err(error),
            _ => {}
        }
    }
    Ok(absent)
}

pub fn changed_files<'a>(
    root: &Path,
    comparison: impl Into<LoreComparison<'a>>,
    checkpoint: Checkpoint<'_>,
) -> Result<LoreChangedFiles, Error> {
    let changes = changes_of(root, &Repository::open(root, checkpoint)?, comparison.into())?;
    let more = changes.len() > MAX_CHANGED_FILES;
    let files = changes.into_values().take(MAX_CHANGED_FILES).map(|change| change.file).collect();
    Ok(LoreChangedFiles { files, more })
}

pub fn file_contents<'a>(
    root: &Path,
    comparison: impl Into<LoreComparison<'a>>,
    path: &str,
    checkpoint: Checkpoint<'_>,
) -> Result<LoreFileContents, Error> {
    let repository = Repository::open(root, checkpoint)?;
    let change = changes_of(root, &repository, comparison.into())?
        .remove(path)
        .ok_or_else(|| unreadable(format!("the revision does not change '{path}'")))?;
    let side = |source: Option<Source>| source.map(|from| from.content(&repository)).transpose();
    Ok(LoreFileContents { before: side(change.before)?, after: side(change.after)? })
}

pub fn file_changes<'a>(
    root: &Path,
    comparison: impl Into<LoreComparison<'a>>,
    checkpoint: Checkpoint<'_>,
) -> Result<LoreFileChanges, Error> {
    let repository = Repository::open(root, checkpoint)?;
    let changes = changes_of(root, &repository, comparison.into())?;
    let more = changes.len() > MAX_CHANGED_FILES;
    let mut held = 0_u64;
    let mut side = |source: Option<Source>| {
        let Some(source) = source else { return Ok(None) };
        if held >= MAX_REVISION_BYTES {
            return Err(too_large("the revision holds more content than is shown at once"));
        }
        let content = source.content(&repository)?;
        held = held.saturating_add(content.len() as u64);
        Ok(Some(content))
    };
    let files = changes
        .into_values()
        .take(MAX_CHANGED_FILES)
        .map(|Change { file, before, after }| {
            checkpoint()?;
            let contents = side(before)
                .and_then(|before| Ok(LoreFileContents { before, after: side(after)? }));
            Ok(LoreFileChange { file, contents })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    Ok(LoreFileChanges { files, more })
}

pub fn absent_files(
    root: &Path,
    revision: &str,
    paths: Option<&[String]>,
    checkpoint: Checkpoint<'_>,
) -> Result<Vec<LoreChangedFile>, Error> {
    let repository = Repository::open(root, checkpoint)?;
    let mut shown = 0_u64;
    let mut files = Vec::new();
    for change in changes_of(root, &repository, revision.into())?.into_values() {
        let Change { file, before, after } = change;
        if paths.is_some_and(|paths| !paths.contains(&file.path)) {
            continue;
        }
        if shown >= MAX_REVISION_BYTES || files.len() == MAX_CHANGED_FILES {
            break;
        }
        let mut is_absent = false;
        for side in [before, after].into_iter().flatten() {
            shown = shown.saturating_add(side.shown_bytes());
            is_absent |= is_not_here(&side.content(&repository));
        }
        checkpoint()?;
        if is_absent {
            files.push(file);
        }
    }
    Ok(files)
}

fn is_not_here<Content>(read: &Result<Content, Error>) -> bool {
    matches!(read, Err(Error::Lore { refusal: LoreRefusal::NotOnThisComputer, .. }))
}

pub fn file_at(
    root: &Path,
    revision: &str,
    path: &str,
    checkpoint: Checkpoint<'_>,
) -> Result<Vec<u8>, Error> {
    let repository = Repository::open(root, checkpoint)?;
    let node = State::load(&repository.store, &revision_hash(revision)?)?
        .files(&repository.store)?
        .remove(path)
        .ok_or_else(|| unreadable(format!("the revision has no file '{path}'")))?;
    node.bytes(&repository.store)
}

pub fn links(
    root: &Path,
    revision: Option<&str>,
    checkpoint: Checkpoint<'_>,
) -> Result<BTreeSet<LoreLink>, Error> {
    let repository = Repository::open(root, checkpoint)?;
    let revision = match revision {
        Some(revision) => Some(revision_hash(revision)?),
        None => repository.current()?,
    };
    match revision {
        Some(revision) => State::load(&repository.store, &revision)?.links(&repository.store),
        None => Ok(BTreeSet::new()),
    }
}

fn revision_hash(revision: &str) -> Result<Hash, Error> {
    let hash = blake3::Hash::from_hex(revision)
        .map_err(|_| unreadable(format!("'{revision}' is not a revision")))?;
    Ok(*hash.as_bytes())
}

fn hex(hash: &Hash) -> String {
    blake3::Hash::from_bytes(*hash).to_hex().to_string()
}

fn describe(
    repository: &Repository<'_>,
    revision: &Hash,
    state: &State,
) -> Result<LoreRevision, Error> {
    let metadata = state.metadata(&repository.store)?;
    let text =
        |key: &[u8]| metadata.get(key).map(|value| String::from_utf8_lossy(value).into_owned());
    let created_millis = metadata.get(TIMESTAMP).map(|value| read::u64_at(value, 0)).transpose()?;
    Ok(LoreRevision {
        id: hex(revision),
        number: state.number,
        parents: state.parent_hashes().iter().map(hex).collect(),
        author: text(CREATED_BY),
        message: text(MESSAGE),
        created_millis,
        damage: None,
    })
}

fn changes_of(
    root: &Path,
    repository: &Repository<'_>,
    comparison: LoreComparison<'_>,
) -> Result<BTreeMap<String, Change>, Error> {
    let revision = match comparison {
        LoreComparison::Revision(revision) => revision,
        LoreComparison::Staged => {
            let (head, index) = staged_files(repository)?;
            return working::staged(root, head, index);
        }
        LoreComparison::Working(paths) => {
            return working::changes(root, staged_files(repository)?.1, paths);
        }
    };
    let after = State::load(&repository.store, &revision_hash(revision)?)?;
    let parent = after.parents[0];
    let before = if parent == Hash::default() {
        Files::new()
    } else {
        State::load(&repository.store, &parent)?.files(&repository.store)?
    };
    Ok(compare(before, after.files(&repository.store)?))
}

fn staged_files(repository: &Repository<'_>) -> Result<(Files, Files), Error> {
    let files = |revision: Option<Hash>| match revision {
        Some(revision) => State::load(&repository.store, &revision)?.files(&repository.store),
        None => Ok(Files::new()),
    };
    let head = files(repository.current()?)?;
    let staged = match repository.staged()? {
        Some(staged) => index(&head, files(Some(staged))?),
        None => head.clone(),
    };
    Ok((head, staged))
}

fn compare(mut before: Files, after: Files) -> BTreeMap<String, Change> {
    let mut changes = BTreeMap::new();
    let mut added = Vec::new();
    for (path, node) in after {
        match before.remove(&path) {
            Some(old)
                if !node.is_staged() && old.content == node.content && old.mode == node.mode => {}
            Some(old) => {
                let action = LoreFileAction::Modified;
                changes.insert(path.clone(), Change::new(path, action, Some(old), Some(node)));
            }
            None => added.push((path, node)),
        }
    }
    let mut gone: HashMap<Id, String> = before
        .iter()
        .filter(|(_, node)| node.id != Id::default())
        .map(|(path, node)| (node.id, path.clone()))
        .collect();
    for (path, node) in added {
        let source = gone.remove(&node.id).and_then(|from| before.remove_entry(&from));
        let change = match source {
            Some((from, old)) => {
                let action = LoreFileAction::Moved;
                let mut change = Change::new(path.clone(), action, Some(old), Some(node));
                change.file.moved_from = Some(from);
                change
            }
            None => Change::new(path.clone(), LoreFileAction::Added, None, Some(node)),
        };
        changes.insert(path, change);
    }
    for (path, node) in before {
        let action = LoreFileAction::Deleted;
        changes.insert(path.clone(), Change::new(path, action, Some(node), None));
    }
    changes
}
