use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use git_engine::{GitEnvironmentPolicy, GraphPageLimits, GraphPageStore};
use shared_errors::{CompanionRejection, Error, Result};
use shared_types::companion::{
    CompanionBranch, CompanionChanges, CompanionCommit, CompanionDiffContent, CompanionFileDiff,
    CompanionHistory, CompanionHistoryCursor, CompanionRefs, CompanionReply, CompanionReviewFile,
    CompanionStashes,
};
use shared_types::{
    CommitNode, DiffFile, DiffFileStats, DiffFileSummary, DiffTarget, GraphCursor, GraphPage,
    GraphPageRef, GraphPageRequest, GraphSeedFilter, RefKind, StashEntry,
};
use tokio::sync::{Mutex as AsyncMutex, MutexGuard, OnceCell};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::commit_diff::{commit_diff_target, stash_diff_targets};
use workspace_runtime::reads::{ReadOperation, ReadResult, execute_read};

use super::refresh::Refreshes;
use super::{
    COMPANION_OPERATION, CompanionHost, MAX_REVIEW_FILE_BYTES, MAX_REVIEW_FILES, OpenRepository,
    description_passage, file_name, paged_diff, rejected, shown_path, text, within_budget,
};

const HISTORY_PAGE: u32 = 50;
const READS_PER_MINUTE: usize = 120;
const MAX_SCANNED_REFERENCES: usize = 10_000;
const MAX_REFERENCE_BYTES: usize = 1024;
const MAX_NAMES_PER_COMMIT: usize = 6;
const MAX_LISTED_BRANCHES: usize = 200;
const MAX_LISTED_TAGS: usize = 200;
const MAX_LISTED_STASHES: usize = 100;
const MAX_LIST_BYTES: usize = 128 * 1024;
const COMMIT_ID_LENGTHS: [usize; 2] = [40, 64];
const REFERENCE_PREFIXES: [&str; 3] = ["refs/heads/", "refs/remotes/", "refs/tags/"];

#[derive(Default)]
pub(super) struct HistoryReads {
    turn: AsyncMutex<()>,
    recent: Refreshes,
    pages: OnceCell<Arc<Mutex<GraphPageStore>>>,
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
}

fn counts(stats: &[DiffFileStats], summary: &DiffFileSummary) -> Counts {
    let held = |path: &str| {
        summary.new_path.as_deref() == Some(path) || summary.old_path.as_deref() == Some(path)
    };
    for stats in stats {
        match stats {
            DiffFileStats::Ready { path, additions, deletions, binary, .. } if held(path) => {
                let counted = |lines: &u32| (!*binary).then(|| u64::from(*lines));
                return Counts {
                    additions: counted(additions),
                    deletions: counted(deletions),
                    binary: *binary,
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

fn content(file: &DiffFile) -> CompanionDiffContent {
    if file.binary {
        CompanionDiffContent::Binary
    } else if !file.hunks.is_empty() {
        CompanionDiffContent::Text
    } else if file.content_unchanged {
        CompanionDiffContent::Unchanged
    } else {
        CompanionDiffContent::Omitted
    }
}

impl CompanionHost {
    fn present_repository(&self, id: &str) -> Result<OpenRepository> {
        let repository = self.repository(id)?;
        if repository.path.is_dir() {
            return Ok(repository);
        }
        Err(rejected(CompanionRejection::RepositoryUnknown))
    }

    async fn read_turn(&self) -> Result<MutexGuard<'_, ()>> {
        if !self.history.recent.admit_within(READS_PER_MINUTE).await {
            return Err(rejected(CompanionRejection::ActionLimit));
        }
        Ok(self.history.turn.lock().await)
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
        repository: &str,
        reference: Option<String>,
        after: Option<CompanionHistoryCursor>,
    ) -> Result<CompanionReply> {
        let repository = self.present_repository(repository)?;
        let _turn = self.read_turn().await?;
        let path = repository.path.to_string_lossy().into_owned();
        let snapshot = run_blocking(COMPANION_OPERATION, move || {
            git_engine::capture_commit_graph_refs_bounded(&path, MAX_SCANNED_REFERENCES)
        })
        .await?;
        let references = snapshot.graph_refs();
        let shown = reference.as_deref().or_else(|| snapshot.head_ref_name());
        let branch = shown.and_then(short_name).map(text);
        let tip = match (&after, &reference) {
            (Some(after), _) => Some(commit_id(&after.tip)?.to_owned()),
            (None, Some(reference)) => Some(
                references
                    .iter()
                    .find(|held| held.full_name == *reference)
                    .map(|held| held.target_sha.clone())
                    .ok_or_else(gone)?,
            ),
            (None, None) => self
                .read_repository(&repository, ReadOperation::ResolveHeadCommit {})
                .await?
                .into_resolve_head_commit()?,
        };
        let Some(tip) = tip else {
            let history = CompanionHistory { branch, commits: Vec::new(), next: None };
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
        Ok(CompanionReply::History { history: CompanionHistory { branch, commits, next } })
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

    pub(super) async fn changes(
        &self,
        repository: &str,
        id: &str,
        stash: bool,
    ) -> Result<CompanionReply> {
        let repository = self.present_repository(repository)?;
        let _turn = self.read_turn().await?;
        let (commit, message, changed) = self.changed(&repository, id, stash).await?;
        let mut files = Vec::new();
        let mut counted: Option<(DiffTarget, Vec<DiffFileStats>)> = None;
        for file in changed.iter().take(MAX_REVIEW_FILES) {
            let stats = match counted.take() {
                Some((target, stats)) if target == file.target => stats,
                _ => self.stats(&repository, &file.target, Vec::new()).await?,
            };
            if let Some(key) = file.key() {
                let Counts { additions, deletions, .. } = counts(&stats, &file.summary);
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
        repository: &str,
        id: &str,
        stash: bool,
        key: &str,
        from: u64,
    ) -> Result<CompanionReply> {
        let repository = self.present_repository(repository)?;
        let _turn = self.read_turn().await?;
        let (_, _, changed) = self.changed(&repository, id, stash).await?;
        let held = changed.iter().find(|file| file.key() == Some(key)).ok_or_else(gone)?;
        let operation =
            ReadOperation::DiffFile { target: held.target.clone(), path: key.to_owned() };
        let file = self.read_repository(&repository, operation).await?.into_diff_file()?;
        let stats = self.stats(&repository, &held.target, vec![key.to_owned()]).await?;
        let Counts { additions, deletions, binary } = counts(&stats, &held.summary);
        let content = if binary { CompanionDiffContent::Binary } else { content(&file) };
        let diff = CompanionFileDiff {
            path: shown_path(key),
            previous_path: file
                .old_path
                .as_deref()
                .filter(|previous| *previous != key)
                .map(shown_path),
            kind: file.status,
            additions,
            deletions,
            content,
            lines: Vec::new(),
            next: Some(u64::MAX),
            comments: Vec::new(),
        };
        Ok(CompanionReply::ReviewFile { file: paged_diff(diff, file.hunks, from)? })
    }

    pub(super) async fn refs(&self, repository: &str) -> Result<CompanionReply> {
        let repository = self.present_repository(repository)?;
        let _turn = self.read_turn().await?;
        let branches =
            self.read_repository(&repository, ReadOperation::Branches {}).await?.into_branches()?;
        let tags = self.read_repository(&repository, ReadOperation::Tags {}).await?.into_tags()?;
        let worktrees = self
            .read_repository(&repository, ReadOperation::Worktrees {})
            .await?
            .into_list_worktrees()?;
        let worktrees = worktrees
            .iter()
            .filter_map(|worktree| {
                let folder = file_name(&PathBuf::from(&worktree.path));
                Some((worktree.branch_name.as_deref()?, folder))
            })
            .collect::<BTreeMap<_, _>>();
        let listed = branches
            .iter()
            .filter(|branch| branch.full_name.len() <= MAX_REFERENCE_BYTES)
            .filter(|branch| matches!(branch.kind, RefKind::LocalBranch | RefKind::RemoteBranch))
            .take(MAX_LISTED_BRANCHES)
            .map(|branch| {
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
            branches: within_budget(listed, MAX_LIST_BYTES)?,
            branch_count: branches.len(),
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

    pub(super) async fn stashes(&self, repository: &str) -> Result<CompanionReply> {
        let repository = self.present_repository(repository)?;
        let _turn = self.read_turn().await?;
        let held = self.listed_stashes(&repository).await?;
        let listed = held.iter().take(MAX_LISTED_STASHES).map(stash_commit);
        let stashes =
            CompanionStashes { stashes: within_budget(listed, MAX_LIST_BYTES)?, count: held.len() };
        Ok(CompanionReply::Stashes { stashes })
    }
}
