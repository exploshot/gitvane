use std::path::{Path, PathBuf};

use lore_engine::{LoreChangedFile, LoreFileAction, LoreFileContents, LoreRevision};
use shared_errors::{Error, ForeignRepositoryKind};
use shared_types::{
    CommitNode, DiffFile, DiffFileStats, DiffFileStatus, DiffFileSummary, DiffLineOrigin,
    DiffTarget, GraphCursor, GraphPage, GraphPageRequest, GraphTruncation, RepositoryStatus,
    Signature,
};

use crate::reads::{ReadOperation, ReadResult};

const GIT_DIRECTORY: &str = ".git";
const HEAD_REVISION: &str = "HEAD";
const UNKNOWN_AUTHOR: &str = "Unknown author";
const NO_MESSAGE: &str = "No message";
const UNRECORDED_TIME: i64 = 0;
const MILLIS_PER_SECOND: u64 = 1_000;
const NOT_A_PARENT: &str = "a Lore revision is only compared with its parent";
const MALFORMED_CURSOR: &str = "the history position is not a number";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoreRepository {
    root: PathBuf,
}

impl LoreRepository {
    pub fn at(path: &Path) -> Option<Self> {
        Self::containing(path).filter(|found| found.root == path)
    }

    pub fn containing(path: &Path) -> Option<Self> {
        let missing = Error::RepositoryNotFound { path: path.to_path_buf() };
        let found = Self::named_by(&git_engine::explain_missing_repository(missing))?;
        let inside_git = path.ancestors().any(|folder| folder.join(GIT_DIRECTORY).exists());
        (!inside_git).then_some(found)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn named_by(error: &Error) -> Option<Self> {
        match error {
            Error::UnsupportedRepository { path, kind: ForeignRepositoryKind::Lore } => {
                Some(Self { root: path.clone() })
            }
            _ => None,
        }
    }

    pub fn refusal(&self) -> Error {
        Error::UnsupportedRepository { path: self.root.clone(), kind: ForeignRepositoryKind::Lore }
    }

    pub fn read(&self, operation: &ReadOperation) -> Result<ReadResult, Error> {
        match operation {
            ReadOperation::GraphPage { request } => {
                self.graph_page(request).map(ReadResult::GraphPage)
            }
            ReadOperation::ResolveRevision { revision } => {
                Ok(ReadResult::ResolveRevision(self.commit(revision)?.sha))
            }
            ReadOperation::Status {} | ReadOperation::RefreshedStatus {} => {
                self.status().map(ReadResult::Status)
            }
            ReadOperation::Branches {} | ReadOperation::BranchRefs {} => {
                Ok(ReadResult::Branches(Vec::new()))
            }
            ReadOperation::Remotes {} => Ok(ReadResult::Remotes(Vec::new())),
            ReadOperation::Worktrees {} => Ok(ReadResult::Worktrees(Vec::new())),
            ReadOperation::InProgressOperations {} => {
                Ok(ReadResult::InProgressOperations(Default::default()))
            }
            ReadOperation::Diff { target } => self.diff(target).map(ReadResult::Diff),
            ReadOperation::DiffFiles { target, .. } => {
                self.summaries(target).map(ReadResult::DiffFiles)
            }
            ReadOperation::DiffFile { target, path } => {
                self.diff_file(target, path).map(ReadResult::DiffFile)
            }
            ReadOperation::DiffPath { target, path, .. } => {
                self.diff_file(target, path).map(|file| ReadResult::DiffPath(vec![file]))
            }
            ReadOperation::DiffStats { target, paths, .. } => {
                self.stats(target, paths).map(ReadResult::DiffStats)
            }
            ReadOperation::FileAtRevision { path, revision } => {
                let revision = self.commit(revision)?.sha;
                lore_engine::file_at(&self.root, &revision, path).map(ReadResult::FileAtRevision)
            }
            _ => Err(self.refusal()),
        }
    }

    fn history(&self) -> Result<(Vec<CommitNode>, bool), Error> {
        let history = lore_engine::history(&self.root, lore_engine::MAX_HISTORY_REVISIONS)?;
        Ok((history.revisions.into_iter().map(commit_node).collect(), history.more))
    }

    pub fn commit(&self, revision: &str) -> Result<CommitNode, Error> {
        let (nodes, _) = self.history()?;
        let wanted = revision.to_ascii_lowercase();
        let mut found = nodes.into_iter().enumerate().filter(|(position, node)| {
            (*position == 0 && revision == HEAD_REVISION) || node.sha.starts_with(&wanted)
        });
        match (found.next(), found.next()) {
            (Some((_, node)), None) if !wanted.is_empty() => Ok(node),
            _ => Err(Error::RevisionNotFound { revision: revision.to_owned() }),
        }
    }

    fn graph_page(&self, request: &GraphPageRequest) -> Result<GraphPage, Error> {
        let (nodes, more) = self.history()?;
        let snapshot_id = match nodes.first() {
            Some(node) => node.sha.clone(),
            None => String::new(),
        };
        let start = match &request.cursor {
            None => 0,
            Some(cursor) if cursor.snapshot_id == snapshot_id => {
                cursor.position.parse::<usize>().map_err(|_| Error::GraphCursorRejected {
                    snapshot_id: snapshot_id.clone(),
                    detail: MALFORMED_CURSOR.to_owned(),
                })?
            }
            Some(cursor) => {
                return Err(Error::GraphCursorExpired { snapshot_id: cursor.snapshot_id.clone() });
            }
        };
        let layout = git_engine::layout_commits(&nodes, None);
        let end = start.saturating_add(request.limit as usize).min(nodes.len());
        let has_more = end < nodes.len();
        Ok(GraphPage {
            next_cursor: has_more.then(|| GraphCursor {
                snapshot_id: snapshot_id.clone(),
                position: end.to_string(),
            }),
            snapshot_id,
            refs: Vec::new(),
            nodes: nodes.into_iter().take(end).skip(start).collect(),
            layout: layout.into_iter().take(end).skip(start).collect(),
            opening_rails: Vec::new(),
            open_lanes: Default::default(),
            has_more,
            truncation: (more && !has_more).then_some(GraphTruncation::NodeBudgetExhausted),
        })
    }

    fn status(&self) -> Result<RepositoryStatus, Error> {
        let history = lore_engine::history(&self.root, 1)?;
        Ok(RepositoryStatus {
            head: None,
            head_sha: history.revisions.into_iter().next().map(|revision| revision.id),
            detached: false,
            merge_state: None,
            jujutsu: false,
            lore: true,
            entries: Vec::new(),
        })
    }

    fn compared_revision<'a>(&self, target: &'a DiffTarget) -> Result<&'a str, Error> {
        let (parent, revision) = match target {
            DiffTarget::EmptyTreeToTree { new_sha } => (None, new_sha),
            DiffTarget::TreeToTree { old_sha, new_sha } => (Some(old_sha), new_sha),
            _ => return Err(self.refusal()),
        };
        if lore_engine::revision(&self.root, revision)?.parents.first() != parent {
            return Err(Error::Validation { reason: NOT_A_PARENT.to_owned() });
        }
        Ok(revision)
    }

    fn summaries(&self, target: &DiffTarget) -> Result<Vec<DiffFileSummary>, Error> {
        let changed = lore_engine::changed_files(&self.root, self.compared_revision(target)?)?;
        Ok(changed.files.into_iter().map(summary).collect())
    }

    fn diff(&self, target: &DiffTarget) -> Result<Vec<DiffFile>, Error> {
        let changes = lore_engine::file_changes(&self.root, self.compared_revision(target)?)?;
        changes
            .files
            .into_iter()
            .map(|change| match change.contents {
                Ok(contents) => diff_file(change.file, &contents),
                Err(error) => {
                    let mut file = empty_diff_file(change.file);
                    file.context_unavailable_reason = Some(error.to_string());
                    Ok(file)
                }
            })
            .collect()
    }

    fn stats(&self, target: &DiffTarget, paths: &[String]) -> Result<Vec<DiffFileStats>, Error> {
        if matches!(target, DiffTarget::WorkdirToIndex | DiffTarget::IndexToHead) {
            return Ok(Vec::new());
        }
        let changes = lore_engine::file_changes(&self.root, self.compared_revision(target)?)?;
        changes
            .files
            .into_iter()
            .filter(|change| paths.is_empty() || paths.contains(&change.file.path))
            .map(|change| stats_of(change.file, change.contents))
            .collect()
    }

    fn diff_file(&self, target: &DiffTarget, path: &str) -> Result<DiffFile, Error> {
        let revision = self.compared_revision(target)?;
        let file = lore_engine::changed_files(&self.root, revision)?
            .files
            .into_iter()
            .find(|file| file.path == path)
            .ok_or_else(|| Error::RevisionNotFound { revision: revision.to_owned() })?;
        diff_file(file, &lore_engine::file_contents(&self.root, revision, path)?)
    }
}

fn commit_node(revision: LoreRevision) -> CommitNode {
    let author = Signature {
        name: match revision.author {
            Some(name) => name,
            None => UNKNOWN_AUTHOR.to_owned(),
        },
        email: String::new(),
        timestamp: match revision.created_millis {
            Some(millis) => (millis / MILLIS_PER_SECOND) as i64,
            None => UNRECORDED_TIME,
        },
        offset_minutes: 0,
    };
    let message = match revision.message {
        Some(message) => message,
        None => NO_MESSAGE.to_owned(),
    };
    let (summary, body) = match message.split_once('\n') {
        Some((summary, body)) => (summary.to_owned(), Some(body.trim().to_owned())),
        None => (message, None),
    };
    CommitNode {
        sha: revision.id,
        parents: revision.parents,
        committer: author.clone(),
        author,
        summary,
        body: body.filter(|body| !body.is_empty()),
    }
}

fn status_of(action: LoreFileAction) -> DiffFileStatus {
    match action {
        LoreFileAction::Added => DiffFileStatus::Added,
        LoreFileAction::Modified => DiffFileStatus::Modified,
        LoreFileAction::Deleted => DiffFileStatus::Deleted,
        LoreFileAction::Moved => DiffFileStatus::Renamed,
    }
}

fn paths_of(file: LoreChangedFile) -> (Option<String>, Option<String>) {
    let LoreChangedFile { path, moved_from, action } = file;
    match action {
        LoreFileAction::Added => (None, Some(path)),
        LoreFileAction::Deleted => (Some(path), None),
        LoreFileAction::Modified => (Some(path.clone()), Some(path)),
        LoreFileAction::Moved => (moved_from, Some(path)),
    }
}

fn summary(file: LoreChangedFile) -> DiffFileSummary {
    let status = status_of(file.action);
    let (old_path, new_path) = paths_of(file);
    DiffFileSummary { old_path, new_path, status, similarity: None, identity: None }
}

fn empty_diff_file(file: LoreChangedFile) -> DiffFile {
    let status = status_of(file.action);
    let (old_path, new_path) = paths_of(file);
    DiffFile {
        context: None,
        context_unavailable_reason: None,
        old_path,
        new_path,
        status,
        binary: false,
        old_blob: None,
        new_blob: None,
        encoding: None,
        hunks: Vec::new(),
        content_unchanged: false,
    }
}

fn diff_file(change: LoreChangedFile, contents: &LoreFileContents) -> Result<DiffFile, Error> {
    let mut file = empty_diff_file(change);
    file.content_unchanged = contents.before == contents.after;
    if file.content_unchanged {
        return Ok(file);
    }
    let old_path = file.old_path.as_deref().map(Path::new);
    let new_path = file.new_path.as_deref().map(Path::new);
    let hunks = git_engine::buffer_hunks(
        (old_path, side(&contents.before)),
        (new_path, side(&contents.after)),
        &|| Ok(()),
    )?;
    match hunks {
        Some(hunks) => file.hunks = hunks,
        None => file.binary = true,
    }
    Ok(file)
}

fn stats_of(
    change: LoreChangedFile,
    contents: Result<LoreFileContents, Error>,
) -> Result<DiffFileStats, Error> {
    let path = change.path.clone();
    let contents = match contents {
        Ok(contents) => contents,
        Err(error) => {
            return Ok(DiffFileStats::Unavailable { path, reason: error.to_string() });
        }
    };
    let file = diff_file(change, &contents)?;
    let count = |origin: DiffLineOrigin| {
        file.hunks.iter().flat_map(|hunk| &hunk.lines).filter(|line| line.origin == origin).count()
            as u32
    };
    Ok(DiffFileStats::Ready {
        path,
        additions: count(DiffLineOrigin::Addition),
        deletions: count(DiffLineOrigin::Deletion),
        binary: file.binary,
        old_bytes: side(&contents.before).len() as u64,
        new_bytes: side(&contents.after).len() as u64,
    })
}

fn side(content: &Option<Vec<u8>>) -> &[u8] {
    match content {
        Some(content) => content,
        None => &[],
    }
}
