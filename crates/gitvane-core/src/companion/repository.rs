use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use engine_git::{GitEnvironmentPolicy, GraphPageLimits, GraphPageStore, TagList};
use shared_errors::{CompanionRejection, Error, Result};
use shared_types::companion::{
    CompanionBranch, CompanionChanges, CompanionCommit, CompanionDiffContent, CompanionFileDiff,
    CompanionHistory, CompanionHistoryCursor, CompanionRefs, CompanionReply, CompanionReviewFile,
    CompanionRewrite, CompanionStashes,
};
use shared_types::{
    BranchRef, CommitNode, DiffFile, DiffFileStats, DiffFileStatus, DiffFileSummary, DiffTarget,
    GraphCursor, GraphPage, GraphPageRef, GraphPageRequest, GraphSeedFilter, RefKind, StashEntry,
};
use team_docs::DeviceId;
use tokio::sync::{Mutex as AsyncMutex, OnceCell, OwnedMutexGuard};
use workspace_runtime::agent_runs::RunServices;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::commit_diff::{commit_diff_target, stash_diff_targets};
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::reads::{ReadOperation, ReadResult, execute_read};

use super::refresh::Refreshes;
use super::work::listed_entry;
use super::{
    COMPANION_OPERATION, CompanionHost, MAX_REVIEW_FILE_BYTES, MAX_REVIEW_FILES, OpenRepository,
    description_passage, file_name, paged_diff, rejected, shown_path, text, within_budget,
};
use crate::provider_environment::ProviderEnvironment;

const HISTORY_FILE_ENTRIES: usize = 100;
const HISTORY_PAGE: u32 = 50;
const READ_LIMIT: Duration = Duration::from_secs(25);
const DIVERGENCE_BUDGET: Duration = Duration::from_secs(5);
const READ_TASK_FAILED: &str = "the repository read did not complete";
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

pub(super) enum RepositoryRead {
    History { reference: Option<String>, after: Option<CompanionHistoryCursor> },
    Changes { commit: String, stash: bool },
    ChangeFile { commit: String, stash: bool, key: String, from: u64 },
    FileHistory { revision: Option<String>, file: String },
    Refs,
    Stashes,
    Workspace { may_change: bool, may_sync: bool, may_rewrite: bool, may_overwrite: bool },
    Rewrite(CompanionRewrite),
    Agents { services: Arc<RunServices>, executions_only: bool },
}

pub(super) struct RepositoryReader {
    pub(super) session: Arc<DashboardSession>,
    pub(super) providers: Arc<ProviderEnvironment>,
    history: Arc<HistoryReads>,
    pub(super) repository: OpenRepository,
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

async fn present(repository: &OpenRepository) -> Result<()> {
    probe(repository, |_| Ok(())).await
}

async fn probe<T: Send + 'static>(
    repository: &OpenRepository,
    read: impl FnOnce(&str) -> Result<T> + Send + 'static,
) -> Result<T> {
    let path = repository.path.clone();
    run_blocking(COMPANION_OPERATION, move || {
        if !path.is_dir() {
            return Err(rejected(CompanionRejection::RepositoryUnknown));
        }
        read(&path.to_string_lossy())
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

fn names(references: &[GraphPageRef]) -> BTreeMap<&str, Vec<&str>> {
    let mut names = BTreeMap::<&str, Vec<&str>>::new();
    for reference in references {
        let Some(name) = short_name(&reference.full_name) else { continue };
        names.entry(&reference.target_sha).or_default().push(name);
    }
    names
}

fn commit(node: &CommitNode, named: Vec<&str>) -> CompanionCommit {
    CompanionCommit {
        id: node.sha.clone(),
        subject: text(&node.summary),
        author: text(&node.author.name),
        at_seconds: Some(node.author.timestamp),
        name_count: named.len(),
        names: named.into_iter().take(MAX_NAMES_PER_COMMIT).map(text).collect(),
    }
}

fn stash_commit(stash: &StashEntry) -> CompanionCommit {
    CompanionCommit {
        id: stash.oid.clone(),
        subject: text(&stash.message),
        author: String::new(),
        at_seconds: stash.created_at,
        names: stash.branch_name.as_deref().map(text).into_iter().collect(),
        name_count: usize::from(stash.branch_name.is_some()),
    }
}

#[derive(Default)]
struct Counts {
    additions: Option<u64>,
    deletions: Option<u64>,
    binary: bool,
    bytes: u64,
    lfs: bool,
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
                    lfs: false,
                };
            }
            DiffFileStats::Lfs { path, .. } if path == key => {
                return Counts { lfs: true, ..Counts::default() };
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
    } else if counts.lfs || counts.bytes > MAX_DIFF_SOURCE_BYTES {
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
    pub(super) async fn repository_read(
        &self,
        device: &DeviceId,
        repository: &str,
        read: RepositoryRead,
    ) -> Result<CompanionReply> {
        let repository = self.repository(repository)?;
        if !self.history.admit(device).await {
            return Err(rejected(CompanionRejection::ActionLimit));
        }
        let waiting = async {
            let turn = self.history.turn(&repository.id).await;
            let reader = RepositoryReader {
                session: Arc::clone(&self.session),
                providers: Arc::clone(&self.providers),
                history: Arc::clone(&self.history),
                repository,
            };
            tokio::spawn(async move {
                let _turn = turn;
                reader.read(read).await
            })
            .await
            .map_err(|error| Error::Repo {
                operation: COMPANION_OPERATION,
                path: None,
                detail: format!("{READ_TASK_FAILED}: {error}"),
            })?
        };
        tokio::time::timeout(READ_LIMIT, waiting)
            .await
            .map_err(|_| rejected(CompanionRejection::ReadTimedOut))?
    }
}

impl RepositoryReader {
    async fn read(self, read: RepositoryRead) -> Result<CompanionReply> {
        present(&self.repository).await?;
        match read {
            RepositoryRead::History { reference, after } => self.history(reference, after).await,
            RepositoryRead::Changes { commit, stash } => self.changes(&commit, stash).await,
            RepositoryRead::ChangeFile { commit, stash, key, from } => {
                self.change_file(&commit, stash, &key, from).await
            }
            RepositoryRead::FileHistory { revision, file } => {
                self.file_history(revision, file).await
            }
            RepositoryRead::Refs => self.refs().await,
            RepositoryRead::Stashes => self.stashes().await,
            RepositoryRead::Workspace { may_change, may_sync, may_rewrite, may_overwrite } => {
                self.workspace(may_change, may_sync, may_rewrite, may_overwrite).await
            }
            RepositoryRead::Rewrite(rewrite) => self.rewrite_preview(rewrite).await,
            RepositoryRead::Agents { services, executions_only } => {
                self.agent_options(services, executions_only).await
            }
        }
    }

    async fn read_repository(&self, operation: ReadOperation) -> Result<ReadResult> {
        self.read_with(None, operation).await
    }

    async fn read_with(
        &self,
        graph_pages: Option<Arc<Mutex<GraphPageStore>>>,
        operation: ReadOperation,
    ) -> Result<ReadResult> {
        let mut services = self.session.read_services();
        services.graph_pages = graph_pages;
        execute_read(
            self.session.repository_scope(),
            &self.session.scheduler(),
            services,
            self.repository.path.clone(),
            operation,
            None,
            GitEnvironmentPolicy::ScrubInherited,
        )
        .await
    }

    async fn graph_page(
        &self,
        pages: Arc<Mutex<GraphPageStore>>,
        tip: &str,
        cursor: Option<GraphCursor>,
        limit: u32,
    ) -> Result<GraphPage> {
        let seed_filter =
            GraphSeedFilter { hidden_refs: Vec::new(), solo_ref: Some(tip.to_owned()) };
        let request =
            GraphPageRequest { seed_filter: Some(seed_filter), pinned_sha: None, cursor, limit };
        self.read_with(Some(pages), ReadOperation::GraphPage { request }).await?.into_graph_page()
    }

    async fn history(
        &self,
        reference: Option<String>,
        after: Option<CompanionHistoryCursor>,
    ) -> Result<CompanionReply> {
        let asked =
            reference.clone().filter(|name| after.is_none() && name.len() <= MAX_REFERENCE_BYTES);
        let (named, snapshot) = probe(&self.repository, move |path| {
            let named = match asked.filter(|name| short_name(name).is_some()) {
                Some(name) => engine_git::reference_commit(path, &name)?,
                None => None,
            };
            let snapshot = workspace_runtime::jujutsu::with_own_tips(Path::new(path), || {
                engine_git::capture_commit_graph_refs_bounded(path, MAX_SCANNED_REFERENCES)
            })?;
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
                .read_repository(ReadOperation::ResolveHeadCommit {})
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
        let page =
            self.graph_page(pages, &tip, cursor, HISTORY_PAGE).await.map_err(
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

    async fn listed_stashes(&self) -> Result<Vec<StashEntry>> {
        Ok(self.read_repository(ReadOperation::Stashes {}).await?.into_list_stashes()?.entries)
    }

    async fn changed(
        &self,
        id: &str,
        stash: bool,
    ) -> Result<(CompanionCommit, String, Vec<Changed>)> {
        let id = commit_id(id)?;
        let (commit, message, targets) = if stash {
            let held = self
                .listed_stashes()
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
            let page =
                self.graph_page(graph_pages()?, id, None, 1).await.map_err(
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
            let files = self.read_repository(operation).await?.into_diff_files()?;
            changed.extend(
                files.into_iter().map(|summary| Changed { target: target.clone(), summary }),
            );
        }
        Ok((commit, message, changed))
    }

    async fn stats(&self, target: &DiffTarget, paths: Vec<String>) -> Result<Vec<DiffFileStats>> {
        let operation =
            ReadOperation::DiffStats { target: target.clone(), paths, tracked_only: false };
        self.read_repository(operation).await?.into_diff_stats()
    }

    async fn list_changes(
        &self,
        id: &str,
        stash: bool,
    ) -> Result<(CompanionCommit, String, Arc<Vec<Changed>>)> {
        let (commit, message, files) = self.changed(id, stash).await?;
        let files = Arc::new(files);
        *self.history.listed.lock().await = Some(Listed {
            repository: self.repository.id.clone(),
            commit: id.to_owned(),
            stash,
            files: Arc::clone(&files),
        });
        Ok((commit, message, files))
    }

    async fn listed_changes(&self, id: &str, stash: bool) -> Result<Arc<Vec<Changed>>> {
        let held = self
            .history
            .listed
            .lock()
            .await
            .as_ref()
            .filter(|held| {
                held.repository == self.repository.id && held.commit == id && held.stash == stash
            })
            .map(|held| Arc::clone(&held.files));
        match held {
            Some(files) => Ok(files),
            None => Ok(self.list_changes(id, stash).await?.2),
        }
    }

    async fn changes(&self, id: &str, stash: bool) -> Result<CompanionReply> {
        let (commit, message, changed) = self.list_changes(id, stash).await?;
        let mut files = Vec::new();
        let mut counted: Option<(DiffTarget, Vec<DiffFileStats>)> = None;
        for file in changed.iter().take(MAX_REVIEW_FILES) {
            let stats = match counted.take() {
                Some((target, stats)) if target == file.target => stats,
                _ => self.stats(&file.target, Vec::new()).await?,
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

    async fn change_file(
        &self,
        commit: &str,
        stash: bool,
        key: &str,
        from: u64,
    ) -> Result<CompanionReply> {
        let changed = self.listed_changes(commit, stash).await?;
        let held = changed.iter().find(|file| file.key() == Some(key)).ok_or_else(gone)?;
        let stats = self.stats(&held.target, vec![key.to_owned()]).await?;
        let counts = counts(&stats, key);
        let (content, hunks) = match unread(&counts) {
            Some(content) => (content, Vec::new()),
            None => {
                let operation =
                    ReadOperation::DiffFile { target: held.target.clone(), path: key.to_owned() };
                match self.read_repository(operation).await {
                    Ok(result) => {
                        let file = result.into_diff_file()?;
                        (content(&file, &counts), file.hunks)
                    }
                    Err(Error::OutputLimitExceeded { .. }) => {
                        (CompanionDiffContent::Omitted, Vec::new())
                    }
                    Err(error) => return Err(error),
                }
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

    async fn listed_path(&self, key: String) -> Result<String> {
        let path = self.repository.path.clone();
        run_blocking(COMPANION_OPERATION, move || {
            let root =
                path.to_str().ok_or_else(|| rejected(CompanionRejection::RepositoryUnknown))?;
            let status = workspace_runtime::status_cache::current_status(root)?;
            listed_entry(root, &status, &key).map(|entry| entry.path.clone())
        })
        .await
    }

    async fn file_history(&self, revision: Option<String>, file: String) -> Result<CompanionReply> {
        let revision = revision.as_deref().map(commit_id).transpose()?.map(str::to_owned);
        let path = match revision {
            Some(_) => file,
            None => self.listed_path(file).await?,
        };
        let operation = ReadOperation::FileHistory { path, revision };
        let entries = match self.read_repository(operation).await {
            Ok(read) => read.into_file_history()?,
            Err(Error::RevisionFileNotFound { .. }) => Vec::new(),
            Err(Error::RevisionNotFound { .. }) => {
                return Err(rejected(CompanionRejection::CommitsMissing));
            }
            Err(Error::FileInspectionRefused { .. }) => {
                return Err(rejected(CompanionRejection::FileHistoryUnavailable));
            }
            Err(error) => return Err(error),
        };
        let cut = entries.len() > HISTORY_FILE_ENTRIES;
        let commits = entries
            .into_iter()
            .take(HISTORY_FILE_ENTRIES)
            .map(|entry| CompanionCommit {
                id: entry.sha,
                subject: text(&entry.summary),
                author: text(&entry.author),
                at_seconds: Some(entry.timestamp),
                names: Vec::new(),
                name_count: 0,
            })
            .collect();
        let history = CompanionHistory { branch: None, commits, next: None, cut };
        Ok(CompanionReply::History { history })
    }

    async fn refs(&self) -> Result<CompanionReply> {
        let mut branches =
            self.read_repository(ReadOperation::BranchRefs {}).await?.into_branches()?;
        branches
            .retain(|branch| matches!(branch.kind, RefKind::LocalBranch | RefKind::RemoteBranch));
        let branch_count = branches.len();
        branches.sort_by_key(|branch| !branch.is_head);
        let (mut shown, remotes): (Vec<BranchRef>, Vec<BranchRef>) = branches
            .into_iter()
            .filter(|branch| branch.full_name.len() <= MAX_REFERENCE_BYTES)
            .partition(|branch| matches!(branch.kind, RefKind::LocalBranch));
        shown.truncate(MAX_LISTED_BRANCHES);
        let (mut shown, uncounted) = probe(&self.repository, move |path| {
            let deadline = Instant::now() + DIVERGENCE_BUDGET;
            let uncounted: BTreeSet<String> =
                engine_git::count_branch_divergence(path, &mut shown, &|| {
                    Instant::now() < deadline
                })?;
            Ok((shown, uncounted))
        })
        .await?;
        shown.extend(remotes.into_iter().take(MAX_LISTED_BRANCHES));
        let TagList { names: tags, more: tags_more } =
            self.read_repository(ReadOperation::Tags {}).await?.into_tags()?;
        let worktrees =
            self.read_repository(ReadOperation::Worktrees {}).await?.into_list_worktrees()?;
        let worktrees = worktrees
            .iter()
            .filter_map(|worktree| {
                let folder = file_name(Path::new(&worktree.path));
                Some((worktree.branch_name.as_deref()?, folder))
            })
            .collect::<BTreeMap<_, _>>();
        let listed = shown.iter().map(|branch| {
            let remote = matches!(branch.kind, RefKind::RemoteBranch);
            let counted = !uncounted.contains(&branch.full_name);
            CompanionBranch {
                reference: branch.full_name.clone(),
                name: text(&branch.name),
                remote,
                current: branch.is_head,
                ahead: counted.then_some(branch.ahead),
                behind: counted.then_some(branch.behind),
                upstream: branch.upstream.as_deref().map(text),
                worktree: worktrees.get(branch.name.as_str()).filter(|_| !remote).cloned(),
            }
        });
        let refs = CompanionRefs {
            branches: within_budget(listed, MAX_BRANCH_BYTES)?,
            branch_count,
            tag_count: tags.len(),
            tags_more,
            tags: within_budget(
                tags.into_iter()
                    .filter(|tag| tag.len() <= MAX_REFERENCE_BYTES)
                    .take(MAX_LISTED_TAGS),
                MAX_LIST_BYTES,
            )?,
        };
        Ok(CompanionReply::Refs { refs })
    }

    async fn stashes(&self) -> Result<CompanionReply> {
        let held = self.listed_stashes().await?;
        let listed = held.iter().take(MAX_LISTED_STASHES).map(stash_commit);
        let stashes =
            CompanionStashes { stashes: within_budget(listed, MAX_LIST_BYTES)?, count: held.len() };
        Ok(CompanionReply::Stashes { stashes })
    }
}
