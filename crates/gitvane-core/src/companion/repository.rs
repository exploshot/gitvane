use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use git_engine::{GitEnvironmentPolicy, GraphPageLimits, GraphPageStore};
use shared_errors::{CompanionRejection, Error, Result};
use shared_types::companion::{
    CompanionBranch, CompanionChanges, CompanionCommit, CompanionDiffContent, CompanionFileDiff,
    CompanionHistory, CompanionHistoryCursor, CompanionRefs, CompanionReply, CompanionReviewFile,
    CompanionStashes,
};
use shared_types::{
    BranchRef, CommitNode, DiffFile, DiffFileStats, DiffFileStatus, DiffFileSummary, DiffTarget,
    GraphCursor, GraphPage, GraphPageRef, GraphPageRequest, GraphSeedFilter, RefKind, StashEntry,
};
use team_docs::DeviceId;
use tokio::sync::{Mutex as AsyncMutex, OnceCell, OwnedMutexGuard};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::commit_diff::{commit_diff_target, stash_diff_targets};
use workspace_runtime::reads::{ReadOperation, ReadResult, execute_read};

use super::refresh::Refreshes;
use super::{
    COMPANION_OPERATION, CompanionHost, MAX_REVIEW_FILE_BYTES, MAX_REVIEW_FILES, OpenRepository,
    description_passage, file_name, paged_diff, rejected, shown_path, text, within_budget,
};

const HISTORY_PAGE: u32 = 50;
const READ_LIMIT: Duration = Duration::from_secs(25);
const MAX_DIFF_SOURCE_BYTES: u64 = 2 * 1024 * 1024;
const READS_PER_MINUTE: usize = 120;
const MAX_SCANNED_REFERENCES: usize = 10_000;
const MAX_REFERENCE_BYTES: usize = 1024;
const MAX_NAMES_PER_COMMIT: usize = 6;
const MAX_LISTED_BRANCHES: usize = 200;
const MAX_LISTED_TAGS: usize = 200;
const MAX_LISTED_STASHES: usize = 100;
const MAX_LIST_BYTES: usize = 128 * 1024;
const MAX_BRANCH_BYTES: usize = 2 * MAX_LIST_BYTES;
const COMMIT_ID_LENGTHS: [usize; 2] = [40, 64];
const REFERENCE_PREFIXES: [&str; 3] = ["refs/heads/", "refs/remotes/", "refs/tags/"];

type Turn = OwnedMutexGuard<()>;

#[derive(Default)]
pub(super) struct HistoryReads {
    turns: AsyncMutex<BTreeMap<String, Arc<AsyncMutex<()>>>>,
    recent: AsyncMutex<BTreeMap<String, Refreshes>>,
    listed: AsyncMutex<Option<Listed>>,
    pages: OnceCell<Arc<Mutex<GraphPageStore>>>,
}

impl HistoryReads {
    async fn admit(&self, device: &DeviceId) -> bool {
        let mut recent = self.recent.lock().await;
        recent.entry(device.to_hex()).or_default().admit_within(READS_PER_MINUTE).await
    }

    async fn turn(&self, repository: &str) -> Turn {
        let turn = Arc::clone(self.turns.lock().await.entry(repository.to_owned()).or_default());
        turn.lock_owned().await
    }
}

struct Listed {
    repository: String,
    commit: String,
    stash: bool,
    files: Arc<Vec<Changed>>,
}

pub(super) struct FileRead<'asked> {
    pub(super) commit: &'asked str,
    pub(super) stash: bool,
    pub(super) key: &'asked str,
    pub(super) from: u64,
}

struct Changed {
    target: DiffTarget,
    summary: DiffFileSummary,
}

impl Changed {
    fn key(&self) -> Option<&str> {
        self.summary.new_path.as_deref().or(self.summary.old_path.as_deref())
    }
}

pub(super) async fn within_read_limit(
    work: impl Future<Output = Result<CompanionReply>>,
) -> Result<CompanionReply> {
    tokio::time::timeout(READ_LIMIT, work).await.map_err(|_| rejected(CompanionRejection::ReadTimedOut))?
}

async fn probe<T: Send + 'static>(
    repository: &OpenRepository,
    turn: Turn,
    read: impl FnOnce(&str) -> Result<T> + Send + 'static,
) -> Result<(T, Turn)> {
    let path = repository.path.clone();
    run_blocking(COMPANION_OPERATION, move || {
        if !path.is_dir() {
            return Err(rejected(CompanionRejection::RepositoryUnknown));
        }
        Ok((read(&path.to_string_lossy())?, turn))
    })
    .await
}

fn graph_pages() -> Result<Arc<Mutex<GraphPageStore>>> {
    Ok(Arc::new(Mutex::new(GraphPageStore::new(GraphPageLimits::default())?)))
}

fn gone() -> Error {
    rejected(CompanionRejection::StateChanged)
}

fn commit_id(id: &str) -> Result<&str> {
    let hexadecimal = id.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    if hexadecimal && COMMIT_ID_LENGTHS.contains(&id.len()) {
        return Ok(id);
    }
    Err(rejected(CompanionRejection::MalformedRequest))
}

fn short_name(reference: &str) -> Option<&str> {
    REFERENCE_PREFIXES.iter().find_map(|prefix| reference.strip_prefix(prefix))
}

fn names(references: &[GraphPageRef]) -> BTreeMap<&str, Vec<String>> {
    let mut names = BTreeMap::<&str, Vec<String>>::new();
    for reference in references {
        let Some(name) = short_name(&reference.full_name) else { continue };
        let held = names.entry(&reference.target_sha).or_default();
        if held.len() < MAX_NAMES_PER_COMMIT {
            held.push(text(name));
        }
    }
    names
}

fn commit(node: &CommitNode, names: Vec<String>) -> CompanionCommit {
    CompanionCommit {
        id: node.sha.clone(),
        subject: text(&node.summary),
        author: text(&node.author.name),
        at_seconds: Some(node.author.timestamp),
        names,
    }
}

fn stash_commit(stash: &StashEntry) -> CompanionCommit {
    CompanionCommit {
        id: stash.oid.clone(),
        subject: text(&stash.message),
        author: String::new(),
        at_seconds: stash.created_at,
        names: stash.branch_name.as_deref().map(text).into_iter().collect(),
    }
}

#[derive(Default)]
struct Counts {
    additions: Option<u64>,
    deletions: Option<u64>,
    binary: bool,
    bytes: u64,
}

fn counts(stats: &[DiffFileStats], key: &str) -> Counts {
    for stats in stats {
        match stats {
            DiffFileStats::Ready { path, additions, deletions, binary, old_bytes, new_bytes }
                if path == key =>
            {
                let counted = |lines: &u32| (!*binary).then(|| u64::from(*lines));
                return Counts {
                    additions: counted(additions),
                    deletions: counted(deletions),
                    binary: *binary,
                    bytes: old_bytes.saturating_add(*new_bytes),
                };
            }
            DiffFileStats::Ready { .. }
            | DiffFileStats::Unavailable { .. }
            | DiffFileStats::Lfs { .. }
            | DiffFileStats::Truncated { .. } => {}
        }
    }
    Counts::default()
}

fn unread(counts: &Counts) -> Option<CompanionDiffContent> {
    if counts.binary {
        Some(CompanionDiffContent::Binary)
    } else if counts.bytes > MAX_DIFF_SOURCE_BYTES {
        Some(CompanionDiffContent::Omitted)
    } else {
        None
    }
}

fn content(file: &DiffFile, counts: &Counts) -> CompanionDiffContent {
    if file.binary {
        CompanionDiffContent::Binary
    } else if !file.hunks.is_empty() {
        CompanionDiffContent::Text
    } else if file.content_unchanged
        || (matches!(file.status, DiffFileStatus::Renamed | DiffFileStatus::Copied)
            && counts.additions == Some(0)
            && counts.deletions == Some(0))
    {
        CompanionDiffContent::Unchanged
    } else {
        CompanionDiffContent::Omitted
    }
}

impl CompanionHost {
    async fn opened(&self, device: &DeviceId, id: &str) -> Result<(OpenRepository, Turn)> {
        let repository = self.repository(id)?;
        if !self.history.admit(device).await {
            return Err(rejected(CompanionRejection::ActionLimit));
        }
        let turn = self.history.turn(&repository.id).await;
        let ((), turn) = probe(&repository, turn, |_| Ok(())).await?;
        Ok((repository, turn))
    }

    async fn read_repository(
        &self,
        repository: &OpenRepository,
        operation: ReadOperation,
    ) -> Result<ReadResult> {
        self.read_with(repository, None, operation).await
    }

    async fn read_with(
        &self,
        repository: &OpenRepository,
        graph_pages: Option<Arc<Mutex<GraphPageStore>>>,
        operation: ReadOperation,
    ) -> Result<ReadResult> {
        let mut services = self.session.read_services();
        services.graph_pages = graph_pages;
        execute_read(
            self.session.repository_scope(),
            &self.session.scheduler(),
            services,
            repository.path.clone(),
            operation,
            None,
            GitEnvironmentPolicy::ScrubInherited,
        )
        .await
    }

    async fn graph_page(
        &self,
        repository: &OpenRepository,
        pages: Arc<Mutex<GraphPageStore>>,
        tip: &str,
        cursor: Option<GraphCursor>,
        limit: u32,
    ) -> Result<GraphPage> {
        let seed_filter =
            GraphSeedFilter { hidden_refs: Vec::new(), solo_ref: Some(tip.to_owned()) };
        let request =
            GraphPageRequest { seed_filter: Some(seed_filter), pinned_sha: None, cursor, limit };
        self.read_with(repository, Some(pages), ReadOperation::GraphPage { request })
            .await?
            .into_graph_page()
    }

    pub(super) async fn history(
        &self,
        device: &DeviceId,
        repository: &str,
        reference: Option<String>,
        after: Option<CompanionHistoryCursor>,
    ) -> Result<CompanionReply> {
        let (repository, turn) = self.opened(device, repository).await?;
        let asked =
            reference.clone().filter(|name| after.is_none() && name.len() <= MAX_REFERENCE_BYTES);
        let ((named, snapshot), _turn) = probe(&repository, turn, move |path| {
            let named = match asked.filter(|name| short_name(name).is_some()) {
                Some(name) => git_engine::reference_commit(path, &name)?,
                None => None,
            };
            let snapshot =
                git_engine::capture_commit_graph_refs_bounded(path, MAX_SCANNED_REFERENCES)?;
            Ok((named, snapshot))
        })
        .await?;
        let references = snapshot.graph_refs();
        let shown = reference.as_deref().or_else(|| snapshot.head_ref_name());
        let branch = shown.and_then(short_name).map(text);
        let tip = match (&after, &reference) {
            (Some(after), _) => Some(commit_id(&after.tip)?.to_owned()),
            (None, Some(_)) => Some(named.ok_or_else(gone)?),
            (None, None) => self
                .read_repository(&repository, ReadOperation::ResolveHeadCommit {})
                .await?
                .into_resolve_head_commit()?,
        };
        let Some(tip) = tip else {
            let history = CompanionHistory { branch, commits: Vec::new(), next: None, cut: false };
            return Ok(CompanionReply::History { history });
        };
        let pages = self.history.pages.get_or_try_init(|| async { graph_pages() }).await?.clone();
        let cursor = after
            .map(|after| GraphCursor { snapshot_id: after.snapshot, position: after.position });
        let page = self.graph_page(&repository, pages, &tip, cursor, HISTORY_PAGE).await.map_err(
            |error| match error {
                Error::GraphCursorRejected { .. }
                | Error::GraphCursorExpired { .. }
                | Error::RevisionNotFound { .. } => gone(),
                other => other,
            },
        )?;
        let mut names = names(&references);
        let commits = page
            .nodes
            .iter()
            .map(|node| {
                commit(node, names.remove(node.sha.as_str()).into_iter().flatten().collect())
            })
            .collect();
        let next = page.next_cursor.map(|cursor| CompanionHistoryCursor {
            tip,
            snapshot: cursor.snapshot_id,
            position: cursor.position,
        });
        let cut = next.is_none() && page.truncation.is_some();
        let history = CompanionHistory { branch, commits, next, cut };
        Ok(CompanionReply::History { history })
    }

    async fn listed_stashes(&self, repository: &OpenRepository) -> Result<Vec<StashEntry>> {
        Ok(self
            .read_repository(repository, ReadOperation::Stashes {})
            .await?
            .into_list_stashes()?
            .entries)
    }

    async fn changed(
        &self,
        repository: &OpenRepository,
        id: &str,
        stash: bool,
    ) -> Result<(CompanionCommit, String, Vec<Changed>)> {
        let id = commit_id(id)?;
        let (commit, message, targets) = if stash {
            let held = self
                .listed_stashes(repository)
                .await?
                .into_iter()
                .find(|held| held.oid == id)
                .ok_or_else(gone)?;
            let targets = stash_diff_targets(
                &held.parent_oid,
                &held.oid,
                held.untracked_parent_oid.as_deref(),
            );
            (stash_commit(&held), held.message, targets)
        } else {
            let page = self.graph_page(repository, graph_pages()?, id, None, 1).await.map_err(
                |error| match error {
                    Error::RevisionNotFound { .. } => gone(),
                    other => other,
                },
            )?;
            let node = page.nodes.into_iter().find(|node| node.sha == id).ok_or_else(gone)?;
            let message = match &node.body {
                Some(body) => format!("{}\n\n{body}", node.summary),
                None => node.summary.clone(),
            };
            let target = commit_diff_target(&node.sha, &node.parents);
            (commit(&node, Vec::new()), message, vec![target])
        };
        let mut changed = Vec::new();
        for target in targets {
            let operation =
                ReadOperation::DiffFiles { target: target.clone(), tracked_only: false };
            let files = self.read_repository(repository, operation).await?.into_diff_files()?;
            changed.extend(
                files.into_iter().map(|summary| Changed { target: target.clone(), summary }),
            );
        }
        Ok((commit, message, changed))
    }

    async fn stats(
        &self,
        repository: &OpenRepository,
        target: &DiffTarget,
        paths: Vec<String>,
    ) -> Result<Vec<DiffFileStats>> {
        let operation =
            ReadOperation::DiffStats { target: target.clone(), paths, tracked_only: false };
        self.read_repository(repository, operation).await?.into_diff_stats()
    }

    async fn list_changes(
        &self,
        repository: &OpenRepository,
        id: &str,
        stash: bool,
    ) -> Result<(CompanionCommit, String, Arc<Vec<Changed>>)> {
        let (commit, message, files) = self.changed(repository, id, stash).await?;
        let files = Arc::new(files);
        *self.history.listed.lock().await = Some(Listed {
            repository: repository.id.clone(),
            commit: id.to_owned(),
            stash,
            files: Arc::clone(&files),
        });
        Ok((commit, message, files))
    }

    async fn listed_changes(
        &self,
        repository: &OpenRepository,
        id: &str,
        stash: bool,
    ) -> Result<Arc<Vec<Changed>>> {
        let held = self
            .history
            .listed
            .lock()
            .await
            .as_ref()
            .filter(|held| {
                held.repository == repository.id && held.commit == id && held.stash == stash
            })
            .map(|held| Arc::clone(&held.files));
        match held {
            Some(files) => Ok(files),
            None => Ok(self.list_changes(repository, id, stash).await?.2),
        }
    }

    pub(super) async fn changes(
        &self,
        device: &DeviceId,
        repository: &str,
        id: &str,
        stash: bool,
    ) -> Result<CompanionReply> {
        let (repository, _turn) = self.opened(device, repository).await?;
        let (commit, message, changed) = self.list_changes(&repository, id, stash).await?;
        let mut files = Vec::new();
        let mut counted: Option<(DiffTarget, Vec<DiffFileStats>)> = None;
        for file in changed.iter().take(MAX_REVIEW_FILES) {
            let stats = match counted.take() {
                Some((target, stats)) if target == file.target => stats,
                _ => self.stats(&repository, &file.target, Vec::new()).await?,
            };
            if let Some(key) = file.key() {
                let Counts { additions, deletions, .. } = counts(&stats, key);
                files.push(CompanionReviewFile {
                    key: key.to_owned(),
                    path: shown_path(key),
                    kind: file.summary.status,
                    additions,
                    deletions,
                });
            }
            counted = Some((file.target.clone(), stats));
        }
        let changes = CompanionChanges {
            commit,
            message: description_passage(&message),
            files: within_budget(files.into_iter(), MAX_REVIEW_FILE_BYTES)?,
            file_count: changed.len(),
        };
        Ok(CompanionReply::Changes { changes })
    }

    pub(super) async fn change_file(
        &self,
        device: &DeviceId,
        repository: &str,
        asked: FileRead<'_>,
    ) -> Result<CompanionReply> {
        let FileRead { commit, stash, key, from } = asked;
        let (repository, _turn) = self.opened(device, repository).await?;
        let changed = self.listed_changes(&repository, commit, stash).await?;
        let held = changed.iter().find(|file| file.key() == Some(key)).ok_or_else(gone)?;
        let stats = self.stats(&repository, &held.target, vec![key.to_owned()]).await?;
        let counts = counts(&stats, key);
        let (content, hunks) = match unread(&counts) {
            Some(content) => (content, Vec::new()),
            None => {
                let operation =
                    ReadOperation::DiffFile { target: held.target.clone(), path: key.to_owned() };
                let file = self.read_repository(&repository, operation).await?.into_diff_file()?;
                (content(&file, &counts), file.hunks)
            }
        };
        let diff = CompanionFileDiff {
            path: shown_path(key),
            previous_path: held
                .summary
                .old_path
                .as_deref()
                .filter(|previous| *previous != key)
                .map(shown_path),
            kind: held.summary.status,
            additions: counts.additions,
            deletions: counts.deletions,
            content,
            lines: Vec::new(),
            next: Some(u64::MAX),
            comments: Vec::new(),
        };
        Ok(CompanionReply::ReviewFile { file: paged_diff(diff, hunks, from)? })
    }

    pub(super) async fn refs(&self, device: &DeviceId, repository: &str) -> Result<CompanionReply> {
        let (repository, turn) = self.opened(device, repository).await?;
        let mut branches = self
            .read_repository(&repository, ReadOperation::BranchRefs {})
            .await?
            .into_branches()?;
        branches
            .retain(|branch| matches!(branch.kind, RefKind::LocalBranch | RefKind::RemoteBranch));
        let branch_count = branches.len();
        branches.sort_by_key(|branch| !branch.is_head);
        let (mut shown, remotes): (Vec<BranchRef>, Vec<BranchRef>) = branches
            .into_iter()
            .filter(|branch| branch.full_name.len() <= MAX_REFERENCE_BYTES)
            .partition(|branch| matches!(branch.kind, RefKind::LocalBranch));
        shown.truncate(MAX_LISTED_BRANCHES);
        let (mut shown, _turn) = probe(&repository, turn, move |path| {
            git_engine::count_branch_divergence(path, &mut shown)?;
            Ok(shown)
        })
        .await?;
        shown.extend(remotes.into_iter().take(MAX_LISTED_BRANCHES));
        let tags = self.read_repository(&repository, ReadOperation::Tags {}).await?.into_tags()?;
        let worktrees = self
            .read_repository(&repository, ReadOperation::Worktrees {})
            .await?
            .into_list_worktrees()?;
        let worktrees = worktrees
            .iter()
            .filter_map(|worktree| {
                let folder = file_name(Path::new(&worktree.path));
                Some((worktree.branch_name.as_deref()?, folder))
            })
            .collect::<BTreeMap<_, _>>();
        let listed = shown.iter().map(|branch| {
            let remote = matches!(branch.kind, RefKind::RemoteBranch);
            CompanionBranch {
                reference: branch.full_name.clone(),
                name: text(&branch.name),
                remote,
                current: branch.is_head,
                ahead: branch.ahead,
                behind: branch.behind,
                upstream: branch.upstream.as_deref().map(text),
                worktree: worktrees.get(branch.name.as_str()).filter(|_| !remote).cloned(),
            }
        });
        let refs = CompanionRefs {
            branches: within_budget(listed, MAX_BRANCH_BYTES)?,
            branch_count,
            tag_count: tags.len(),
            tags: within_budget(
                tags.into_iter()
                    .filter(|tag| tag.len() <= MAX_REFERENCE_BYTES)
                    .take(MAX_LISTED_TAGS),
                MAX_LIST_BYTES,
            )?,
        };
        Ok(CompanionReply::Refs { refs })
    }

    pub(super) async fn stashes(
        &self,
        device: &DeviceId,
        repository: &str,
    ) -> Result<CompanionReply> {
        let (repository, _turn) = self.opened(device, repository).await?;
        let held = self.listed_stashes(&repository).await?;
        let listed = held.iter().take(MAX_LISTED_STASHES).map(stash_commit);
        let stashes =
            CompanionStashes { stashes: within_budget(listed, MAX_LIST_BYTES)?, count: held.len() };
        Ok(CompanionReply::Stashes { stashes })
    }
}
