use std::cell::Cell;
use std::path::{Path, PathBuf};

use lore_engine::{Checkpoint, LoreChangedFile, LoreFileAction, LoreFileContents, LoreRevision};
use shared_errors::{Error, ForeignRepositoryKind};
use shared_types::{
    CommitNode, DiffFile, DiffFileStats, DiffFileStatus, DiffFileSummary, DiffLine, DiffLineOrigin,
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
const LINE_BREAK: u8 = b'\n';
const DIFF_OPERATION: &str = "read_lore_diff";
const MAX_DIFF_LINE_BYTES: usize = 128 * 1024 * 1024;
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

    pub fn read(
        &self,
        operation: &ReadOperation,
        checkpoint: Checkpoint<'_>,
    ) -> Result<ReadResult, Error> {
        match operation {
            ReadOperation::GraphPage { request } => {
                self.graph_page(request, checkpoint).map(ReadResult::GraphPage)
            }
            ReadOperation::ResolveRevision { revision } => {
                Ok(ReadResult::ResolveRevision(self.commit(revision, checkpoint)?.sha))
            }
            ReadOperation::Status {} | ReadOperation::RefreshedStatus {} => {
                self.status(checkpoint).map(ReadResult::Status)
            }
            ReadOperation::Branches {} | ReadOperation::BranchRefs {} => {
                Ok(ReadResult::Branches(Vec::new()))
            }
            ReadOperation::Remotes {} => Ok(ReadResult::Remotes(Vec::new())),
            ReadOperation::Worktrees {} => Ok(ReadResult::Worktrees(Vec::new())),
            ReadOperation::InProgressOperations {} => {
                Ok(ReadResult::InProgressOperations(Default::default()))
            }
            ReadOperation::Diff { target } => self.diff(target, checkpoint).map(ReadResult::Diff),
            ReadOperation::DiffFiles { target, .. } => {
                self.summaries(target, checkpoint).map(ReadResult::DiffFiles)
            }
            ReadOperation::DiffFile { target, path } => {
                self.diff_file(target, path, checkpoint).map(ReadResult::DiffFile)
            }
            ReadOperation::DiffPath { target, path, .. } => self
                .diff_file(target, path, checkpoint)
                .map(|file| ReadResult::DiffPath(vec![file])),
            ReadOperation::DiffStats { target, paths, .. } => {
                self.stats(target, paths, checkpoint).map(ReadResult::DiffStats)
            }
            ReadOperation::FileAtRevision { path, revision } => {
                let revision = self.commit(revision, checkpoint)?.sha;
                lore_engine::file_at(&self.root, &revision, path, checkpoint)
                    .map(ReadResult::FileAtRevision)
            }
            _ => Err(self.refusal()),
        }
    }

    fn history(&self, checkpoint: Checkpoint<'_>) -> Result<(Vec<CommitNode>, bool), Error> {
        let history =
            lore_engine::history(&self.root, lore_engine::MAX_HISTORY_REVISIONS, checkpoint)?;
        Ok((history.revisions.into_iter().map(commit_node).collect(), history.more))
    }

    pub fn commit(&self, revision: &str, checkpoint: Checkpoint<'_>) -> Result<CommitNode, Error> {
        let (nodes, _) = self.history(checkpoint)?;
        let wanted = revision.to_ascii_lowercase();
        let mut found = nodes.into_iter().enumerate().filter(|(position, node)| {
            (*position == 0 && revision == HEAD_REVISION) || node.sha.starts_with(&wanted)
        });
        match (found.next(), found.next()) {
            (Some((_, node)), None) if !wanted.is_empty() => Ok(node),
            _ => Err(Error::RevisionNotFound { revision: revision.to_owned() }),
        }
    }

    fn graph_page(
        &self,
        request: &GraphPageRequest,
        checkpoint: Checkpoint<'_>,
    ) -> Result<GraphPage, Error> {
        let (nodes, more) = self.history(checkpoint)?;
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

    fn status(&self, checkpoint: Checkpoint<'_>) -> Result<RepositoryStatus, Error> {
        let history = lore_engine::history(&self.root, 1, checkpoint)?;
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

    fn compared_revision<'a>(
        &self,
        target: &'a DiffTarget,
        checkpoint: Checkpoint<'_>,
    ) -> Result<&'a str, Error> {
        let (parent, revision) = match target {
            DiffTarget::EmptyTreeToTree { new_sha } => (None, new_sha),
            DiffTarget::TreeToTree { old_sha, new_sha } => (Some(old_sha), new_sha),
            _ => return Err(self.refusal()),
        };
        if lore_engine::revision(&self.root, revision, checkpoint)?.parents.first() != parent {
            return Err(Error::Validation { reason: NOT_A_PARENT.to_owned() });
        }
        Ok(revision)
    }

    fn summaries(
        &self,
        target: &DiffTarget,
        checkpoint: Checkpoint<'_>,
    ) -> Result<Vec<DiffFileSummary>, Error> {
        let changed = lore_engine::changed_files(
            &self.root,
            self.compared_revision(target, checkpoint)?,
            checkpoint,
        )?;
        Ok(changed.files.into_iter().map(summary).collect())
    }

    fn diff(
        &self,
        target: &DiffTarget,
        checkpoint: Checkpoint<'_>,
    ) -> Result<Vec<DiffFile>, Error> {
        let changes = lore_engine::file_changes(
            &self.root,
            self.compared_revision(target, checkpoint)?,
            checkpoint,
        )?;
        let budget = DiffBudget::new(checkpoint);
        changes
            .files
            .into_iter()
            .map(|change| match change.contents {
                Ok(contents) => diff_file(change.file, &contents, &budget),
                Err(error) => {
                    let mut file = empty_diff_file(change.file);
                    file.context_unavailable_reason = Some(error.to_string());
                    Ok(file)
                }
            })
            .collect()
    }

    fn stats(
        &self,
        target: &DiffTarget,
        paths: &[String],
        checkpoint: Checkpoint<'_>,
    ) -> Result<Vec<DiffFileStats>, Error> {
        if matches!(target, DiffTarget::WorkdirToIndex | DiffTarget::IndexToHead) {
            return Ok(Vec::new());
        }
        let changes = lore_engine::file_changes(
            &self.root,
            self.compared_revision(target, checkpoint)?,
            checkpoint,
        )?;
        changes
            .files
            .into_iter()
            .filter(|change| paths.is_empty() || paths.contains(&change.file.path))
            .map(|change| stats_of(change.file, change.contents, checkpoint))
            .collect()
    }

    fn diff_file(
        &self,
        target: &DiffTarget,
        path: &str,
        checkpoint: Checkpoint<'_>,
    ) -> Result<DiffFile, Error> {
        let revision = self.compared_revision(target, checkpoint)?;
        let file = lore_engine::changed_files(&self.root, revision, checkpoint)?
            .files
            .into_iter()
            .find(|file| file.path == path)
            .ok_or_else(|| Error::RevisionNotFound { revision: revision.to_owned() })?;
        let contents = lore_engine::file_contents(&self.root, revision, path, checkpoint)?;
        diff_file(file, &contents, &DiffBudget::new(checkpoint))
    }
}

struct DiffBudget<'a> {
    checkpoint: Checkpoint<'a>,
    held: Cell<usize>,
}

impl<'a> DiffBudget<'a> {
    fn new(checkpoint: Checkpoint<'a>) -> Self {
        Self { checkpoint, held: Cell::new(0) }
    }

    fn room_for(&self, lines: usize) -> Result<usize, Error> {
        let bytes = lines.saturating_mul(size_of::<DiffLine>()).saturating_add(self.held.get());
        if bytes > MAX_DIFF_LINE_BYTES {
            return Err(Error::OutputLimitExceeded {
                operation: DIFF_OPERATION,
                limit: MAX_DIFF_LINE_BYTES,
            });
        }
        Ok(bytes)
    }

    fn line(&self) -> Result<(), Error> {
        self.held.set(self.room_for(1)?);
        (self.checkpoint)()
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

fn diff_file(
    change: LoreChangedFile,
    contents: &LoreFileContents,
    budget: &DiffBudget<'_>,
) -> Result<DiffFile, Error> {
    let mut file = empty_diff_file(change);
    file.content_unchanged = contents.before == contents.after;
    if file.content_unchanged {
        return Ok(file);
    }
    let sides = [side(&contents.before), side(&contents.after)];
    budget.room_for(sides.into_iter().flatten().filter(|byte| **byte == LINE_BREAK).count())?;
    let old_path = file.old_path.as_deref().map(Path::new);
    let new_path = file.new_path.as_deref().map(Path::new);
    let hunks = git_engine::buffer_hunks(
        (old_path, side(&contents.before)),
        (new_path, side(&contents.after)),
        &|| budget.line(),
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
    checkpoint: Checkpoint<'_>,
) -> Result<DiffFileStats, Error> {
    let path = change.path.clone();
    let unavailable =
        |path, error: Error| Ok(DiffFileStats::Unavailable { path, reason: error.to_string() });
    let contents = match contents {
        Ok(contents) => contents,
        Err(error) => return unavailable(path, error),
    };
    let file = match diff_file(change, &contents, &DiffBudget::new(checkpoint)) {
        Err(error @ Error::OutputLimitExceeded { .. }) => return unavailable(path, error),
        file => file?,
    };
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
