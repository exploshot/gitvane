mod read;
mod repository;
mod revision;
mod store;

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use shared_errors::Error;

use crate::read::{Budget, too_large, unreadable};
use crate::repository::Repository;
use crate::revision::{FileNode, Files, State};
use crate::store::{Hash, Id};

pub const MAX_HISTORY_REVISIONS: usize = 1_000;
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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoreHistory {
    pub revisions: Vec<LoreRevision>,
    pub more: bool,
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

struct Change {
    file: LoreChangedFile,
    before: Option<FileNode>,
    after: Option<FileNode>,
}

impl Change {
    fn new(
        path: String,
        action: LoreFileAction,
        before: Option<FileNode>,
        after: Option<FileNode>,
    ) -> Self {
        Self { file: LoreChangedFile { path, moved_from: None, action }, before, after }
    }
}

pub fn history(
    root: &Path,
    limit: usize,
    checkpoint: Checkpoint<'_>,
) -> Result<LoreHistory, Error> {
    let repository = Repository::open(root, checkpoint)?;
    let limit = limit.min(MAX_HISTORY_REVISIONS);
    let mut texts = Budget::new(MAX_HISTORY_TEXT_BYTES, "the history holds too much text");
    let mut next = repository.current()?;
    let mut revisions = Vec::new();
    while let Some(revision) = next.filter(|_| revisions.len() < limit) {
        let state = State::load(&repository.store, &revision)?;
        let described = describe(&repository, &revision, &state)?;
        for text in described.author.iter().chain(&described.message) {
            texts.take(text.len())?;
        }
        revisions.push(described);
        next = Some(state.parents[0]).filter(|parent| *parent != Hash::default());
    }
    Ok(LoreHistory { revisions, more: next.is_some() })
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

pub fn changed_files(
    root: &Path,
    revision: &str,
    checkpoint: Checkpoint<'_>,
) -> Result<LoreChangedFiles, Error> {
    let changes = changes_of(&Repository::open(root, checkpoint)?, revision)?;
    let more = changes.len() > MAX_CHANGED_FILES;
    let files = changes.into_values().take(MAX_CHANGED_FILES).map(|change| change.file).collect();
    Ok(LoreChangedFiles { files, more })
}

pub fn file_contents(
    root: &Path,
    revision: &str,
    path: &str,
    checkpoint: Checkpoint<'_>,
) -> Result<LoreFileContents, Error> {
    let repository = Repository::open(root, checkpoint)?;
    let change = changes_of(&repository, revision)?
        .remove(path)
        .ok_or_else(|| unreadable(format!("the revision does not change '{path}'")))?;
    let side = |node: Option<FileNode>| {
        node.map(|node| repository.store.content(&node.content, MAX_FILE_BYTES)).transpose()
    };
    Ok(LoreFileContents { before: side(change.before)?, after: side(change.after)? })
}

pub fn file_changes(
    root: &Path,
    revision: &str,
    checkpoint: Checkpoint<'_>,
) -> Result<LoreFileChanges, Error> {
    let repository = Repository::open(root, checkpoint)?;
    let changes = changes_of(&repository, revision)?;
    let more = changes.len() > MAX_CHANGED_FILES;
    let mut held = 0_u64;
    let mut side = |node: Option<FileNode>| {
        let Some(node) = node else { return Ok(None) };
        if held >= MAX_REVISION_BYTES {
            return Err(too_large("the revision holds more content than is shown at once"));
        }
        let content = repository.store.content(&node.content, MAX_FILE_BYTES)?;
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

pub fn file_at(
    root: &Path,
    revision: &str,
    path: &str,
    checkpoint: Checkpoint<'_>,
) -> Result<Vec<u8>, Error> {
    let repository = Repository::open(root, checkpoint)?;
    let state = State::load(&repository.store, &revision_hash(revision)?)?;
    let node = state
        .files(&repository.store)?
        .remove(path)
        .ok_or_else(|| unreadable(format!("the revision has no file '{path}'")))?;
    repository.store.content(&node.content, MAX_FILE_BYTES)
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
        parents: state
            .parents
            .iter()
            .filter(|parent| **parent != Hash::default())
            .map(hex)
            .collect(),
        author: text(CREATED_BY),
        message: text(MESSAGE),
        created_millis,
    })
}

fn changes_of(
    repository: &Repository<'_>,
    revision: &str,
) -> Result<BTreeMap<String, Change>, Error> {
    let after = State::load(&repository.store, &revision_hash(revision)?)?;
    let parent = after.parents[0];
    let before = if parent == Hash::default() {
        Files::new()
    } else {
        State::load(&repository.store, &parent)?.files(&repository.store)?
    };
    Ok(compare(before, after.files(&repository.store)?))
}

fn compare(mut before: Files, after: Files) -> BTreeMap<String, Change> {
    let mut changes = BTreeMap::new();
    let mut added = Vec::new();
    for (path, node) in after {
        match before.remove(&path) {
            Some(old) if old.content == node.content && old.mode == node.mode => {}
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
