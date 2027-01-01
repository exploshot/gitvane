use std::collections::HashMap;
use std::mem::replace;
use std::slice::from_ref;

use futures_util::StreamExt as _;
use jj_lib::backend::{CommitId, TreeId};
use jj_lib::commit::Commit;
use jj_lib::merge::Merge;
use jj_lib::merged_tree::MergedTree;
use jj_lib::object_id::ObjectId as _;
use jj_lib::op_store::RefTarget;
use jj_lib::ref_name::{RefName, WorkspaceNameBuf};
use jj_lib::repo::{MutableRepo, Repo};
use jj_lib::revset::ResolvedRevsetExpression;
use jj_lib::rewrite::{
    CommitWithSelection, RebaseOptions, RebasedCommit, RewriteRefsOptions, squash_commits,
};
use jj_lib::view::View;
use shared_errors::Error;
use shared_types::{
    CommitIdentity, CommitMoveDirection, HistoryEdit, RebaseAction, RebasePlan, RebaseStep,
};

use crate::JujutsuRepository;
use crate::change::{Applied, described};
use crate::history::HEAD_REVISION;
use crate::read::{contained, unreadable};

const MAX_MOVABLE_COMMITS: usize = 200;
const BLANK_LINE: &str = "\n\n";
const SQUASH_MARK: &str = "squash! ";
const EMPTY_MESSAGE: &str = "a reword requires a non-empty replacement message";
const FOLDS_FIRST: &str = "squash and fixup steps require a preceding applied commit";
const HEAD_MOVED: &str = "the branch moved since the plan was made; make it again";
const NEWEST: &str = "the commit is already the newest on the branch";
const NOT_LINEAR: &str = "the range has a merge commit or a commit without one clear neighbour";
const OLDEST: &str = "the commit is already the oldest on the branch";
const ONTO_ITSELF: &str = "the new base is part of the range that moves";
const REPLACED: &str = "the commit was replaced or removed since it was shown";
const STALE_SPLIT: &str = "the files changed since the blocks were listed; list them again";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JujutsuRewrite {
    Edit(HistoryEdit),
    Rebase { plan: RebasePlan, onto: Option<String>, bookmark: Option<String> },
    Split(JujutsuSplit),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JujutsuSplit {
    pub base: String,
    pub full: String,
    pub parts: Vec<JujutsuPart>,
    pub author: CommitIdentity,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JujutsuPart {
    pub message: String,
    pub tree: String,
}

struct Step {
    commit: Commit,
    action: RebaseAction,
    message: Option<String>,
}

#[derive(Default)]
pub(crate) struct Arranged {
    onto: Vec<CommitId>,
    range: Vec<Commit>,
    steps: Vec<Step>,
}

impl JujutsuRewrite {
    pub(crate) async fn apply(
        &self,
        changed: &mut MutableRepo,
        arranged: &Arranged,
        name: &WorkspaceNameBuf,
        target: &Commit,
    ) -> Result<Applied, Error> {
        match self {
            Self::Split(split) => split.apply(changed, name, target).await,
            Self::Edit(_) | Self::Rebase { .. } => {
                let commit = arranged.apply(changed, target).await?;
                if let Self::Rebase { bookmark: Some(bookmark), .. } = self {
                    arranged.settle(changed, RefName::new(bookmark));
                }
                let description = self.description(arranged);
                Ok(Applied { commit, description, parts: Vec::new() })
            }
        }
    }

    fn description(&self, arranged: &Arranged) -> String {
        match self {
            Self::Edit(HistoryEdit::Reword { commit_oid, .. }) => {
                format!("describe commit {commit_oid}")
            }
            Self::Edit(HistoryEdit::Drop { commit_oid }) => format!("abandon commit {commit_oid}"),
            Self::Edit(HistoryEdit::Move { commit_oid, .. }) => {
                format!("move commit {commit_oid}")
            }
            _ => format!("rebase {} commits", arranged.steps.len()),
        }
    }
}

impl JujutsuRepository {
    pub fn movable_commits(&self) -> Result<Vec<String>, Error> {
        contained(async {
            let mut commit = self.resolve(HEAD_REVISION).await?;
            let mut line = vec![commit.id().hex()];
            while let [parent] = commit.parent_ids()
                && line.len() <= MAX_MOVABLE_COMMITS
                && !self.is_root(parent)
                && !self.is_published(&commit).await?
            {
                commit = self.commit(parent).await?;
                line.push(commit.id().hex());
            }
            Ok(line)
        })
    }

    pub(crate) async fn arranged(&self, rewrite: &JujutsuRewrite) -> Result<Arranged, Error> {
        let arranged = match rewrite {
            JujutsuRewrite::Edit(edit) => self.edited(edit).await?,
            JujutsuRewrite::Rebase { plan, onto, .. } => {
                self.planned(plan, onto.as_deref()).await?
            }
            JujutsuRewrite::Split(split) => {
                self.require_listed(split).await?;
                Arranged::default()
            }
        }
        .without_untouched_start();
        for commit in &arranged.range {
            self.require_visible(commit).await?;
        }
        if let Some(first) = arranged.range.first() {
            self.require_unpublished(first).await?;
        }
        Ok(arranged)
    }

    async fn require_visible(&self, commit: &Commit) -> Result<(), Error> {
        let index = self.repo.index();
        for head in self.repo.view().heads() {
            if index.is_ancestor(commit.id(), head).await.map_err(unreadable)? {
                return Ok(());
            }
        }
        Err(refused(commit, REPLACED))
    }

    async fn require_head(&self, head: &Commit) -> Result<(), Error> {
        let current = self.working_copy_commit().await?;
        let named = |id: &CommitId| id == head.id();
        if current.parent_ids().iter().any(named)
            || self
                .repo
                .view()
                .local_bookmarks()
                .any(|(_, target)| target.present_adds().any(named))
        {
            return Ok(());
        }
        Err(refused(head, HEAD_MOVED))
    }

    async fn edited(&self, edit: &HistoryEdit) -> Result<Arranged, Error> {
        match edit {
            HistoryEdit::Reword { commit_oid, message } => {
                let commit = self.resolve(commit_oid).await?;
                if message.trim().is_empty() {
                    return Err(refused(&commit, EMPTY_MESSAGE));
                }
                Ok(Arranged::alone(commit, RebaseAction::Reword, Some(message.clone())))
            }
            HistoryEdit::Drop { commit_oid } => {
                let commit = self.resolve(commit_oid).await?;
                Ok(Arranged::alone(commit, RebaseAction::Drop, None))
            }
            HistoryEdit::Move { commit_oid, direction } => {
                let commit = self.resolve(commit_oid).await?;
                let (older, newer) = match direction {
                    CommitMoveDirection::Older => (self.only_parent(&commit).await?, commit),
                    CommitMoveDirection::Newer => {
                        let newer = self.only_child(&commit).await?;
                        (commit, newer)
                    }
                };
                for commit in [&older, &newer] {
                    if commit.parent_ids().len() != 1 {
                        return Err(refused(commit, NOT_LINEAR));
                    }
                }
                Ok(Arranged {
                    onto: older.parent_ids().to_vec(),
                    range: vec![older.clone(), newer.clone()],
                    steps: [newer, older]
                        .map(|commit| Step { commit, action: RebaseAction::Pick, message: None })
                        .into(),
                })
            }
        }
    }

    async fn only_parent(&self, commit: &Commit) -> Result<Commit, Error> {
        match commit.parent_ids() {
            [parent] if self.is_root(parent) => Err(refused(commit, OLDEST)),
            [parent] => self.commit(parent).await,
            _ => Err(refused(commit, NOT_LINEAR)),
        }
    }

    async fn only_child(&self, commit: &Commit) -> Result<Commit, Error> {
        let children = children(self.repo.as_ref(), commit.id()).await?;
        let folder = self.working_copy_commit().await?;
        match children.as_slice() {
            [] => Err(refused(commit, NEWEST)),
            [child] if child.id() == folder.id() => Err(refused(commit, NEWEST)),
            [child] => Ok(child.clone()),
            _ => Err(refused(commit, NOT_LINEAR)),
        }
    }

    async fn planned(&self, plan: &RebasePlan, onto: Option<&str>) -> Result<Arranged, Error> {
        if plan.steps.is_empty() {
            return Err(Error::RebasePlanEmpty);
        }
        let upstream = self.resolve(&plan.upstream_oid).await?;
        let onto = match onto {
            Some(onto) => self.resolve(onto).await?,
            None => upstream.clone(),
        };
        let head = self.resolve(&plan.head_oid).await?;
        self.require_head(&head).await?;
        self.require_visible(&onto).await?;
        let range = self.range(&upstream, head).await?;
        if let Some(first) = range.first()
            && self.repo.index().is_ancestor(first.id(), onto.id()).await.map_err(unreadable)?
        {
            return Err(refused(first, ONTO_ITSELF));
        }
        let steps = steps(&range, &plan.steps)?;
        Ok(Arranged { onto: vec![onto.id().clone()], range, steps })
    }

    async fn range(&self, upstream: &Commit, head: Commit) -> Result<Vec<Commit>, Error> {
        let index = self.repo.index();
        let mut range = Vec::new();
        let mut commit = head;
        while !self.is_root(commit.id())
            && !index.is_ancestor(commit.id(), upstream.id()).await.map_err(unreadable)?
        {
            let [parent] = commit.parent_ids() else {
                return Err(refused(&commit, NOT_LINEAR));
            };
            let parent = self.commit(parent).await?;
            range.push(replace(&mut commit, parent));
        }
        range.reverse();
        Ok(range)
    }

    async fn require_listed(&self, split: &JujutsuSplit) -> Result<(), Error> {
        let current = self.working_copy_commit().await?;
        self.require_unpublished(&current).await?;
        let below = current.parent_tree(self.repo.index()).await.map_err(unreadable)?;
        let is = |tree: &Merge<TreeId>, listed: &str| {
            tree.as_resolved().is_some_and(|tree| tree.hex() == listed)
        };
        if is(current.tree_ids(), &split.full) && is(below.tree_ids(), &split.base) {
            return Ok(());
        }
        Err(stale())
    }
}

impl Arranged {
    fn alone(commit: Commit, action: RebaseAction, message: Option<String>) -> Self {
        Self {
            onto: commit.parent_ids().to_vec(),
            range: vec![commit.clone()],
            steps: vec![Step { commit, action, message }],
        }
    }

    fn without_untouched_start(mut self) -> Self {
        let mut untouched = 0;
        for (commit, step) in self.range.iter().zip(&self.steps) {
            let folded_into = self.steps.get(untouched + 1).is_some_and(Step::folds);
            if step.action != RebaseAction::Pick
                || step.commit.id() != commit.id()
                || commit.parent_ids() != self.onto.as_slice()
                || folded_into
            {
                break;
            }
            self.onto = vec![commit.id().clone()];
            untouched += 1;
        }
        self.range.drain(..untouched);
        self.steps.drain(..untouched);
        self
    }

    async fn apply(&self, changed: &mut MutableRepo, current: &Commit) -> Result<Commit, Error> {
        let (Some(first), Some(head)) = (self.range.first(), self.range.last()) else {
            return Ok(current.clone());
        };
        let groups = self.groups()?;
        let parents = self.places(changed, head).await?;
        let steps: HashMap<_, _> = self.steps.iter().map(|step| (step.commit.id(), step)).collect();
        let mut written = HashMap::new();
        changed
            .transform_descendants_with_options(
                vec![first.id().clone()],
                &ResolvedRevsetExpression::none(),
                &parents,
                &RewriteRefsOptions::default(),
                async |rewriter| {
                    let id = rewriter.old_commit().id().clone();
                    let step = steps.get(&id);
                    if step.is_some_and(|step| step.action == RebaseAction::Drop) {
                        rewriter.abandon();
                        return Ok(());
                    }
                    let message = step.and_then(|step| step.new_message());
                    if !rewriter.parents_changed() && message.is_none() {
                        return Ok(());
                    }
                    let mut builder = rewriter.rebase().await?;
                    if let Some(message) = message {
                        builder = builder.set_description(message);
                    }
                    written.insert(id, builder.write().await?);
                    Ok(())
                },
            )
            .await
            .map_err(unreadable)?;
        changed.rebase_descendants().await.map_err(unreadable)?;
        match (groups.last(), self.onto.first()) {
            (Some(_), _) => folded(changed, &groups, &written).await,
            (None, Some(below)) => {
                changed.store().get_commit_async(below).await.map_err(unreadable)
            }
            (None, None) => Ok(current.clone()),
        }
    }

    fn settle(&self, changed: &mut MutableRepo, bookmark: &RefName) {
        let held = changed.get_local_bookmark(bookmark);
        let own: Vec<_> = held.present_adds().filter(|id| !self.onto.contains(id)).collect();
        if let [own] = own.as_slice() {
            let own = RefTarget::normal((*own).clone());
            changed.set_local_bookmark_target(bookmark, own);
        }
    }

    async fn places(
        &self,
        changed: &MutableRepo,
        head: &Commit,
    ) -> Result<HashMap<CommitId, Vec<CommitId>>, Error> {
        let mut places = HashMap::new();
        let mut below = self.onto.clone();
        for step in &self.steps {
            let id = step.commit.id();
            places.insert(id.clone(), below.clone());
            if step.action != RebaseAction::Drop {
                below = vec![id.clone()];
            }
        }
        for child in children(changed, head.id()).await? {
            let mut parents = Vec::new();
            for parent in child.parent_ids() {
                let moved = if parent == head.id() { below.as_slice() } else { from_ref(parent) };
                for id in moved {
                    if !parents.contains(id) {
                        parents.push(id.clone());
                    }
                }
            }
            places.insert(child.id().clone(), parents);
        }
        Ok(places)
    }

    fn groups(&self) -> Result<Vec<Vec<&Step>>, Error> {
        let mut groups: Vec<Vec<&Step>> = Vec::new();
        for step in self.steps.iter().filter(|step| step.action != RebaseAction::Drop) {
            if step.folds() {
                let group = groups.last_mut();
                group.ok_or_else(|| refused(&step.commit, FOLDS_FIRST))?.push(step);
            } else {
                groups.push(vec![step]);
            }
        }
        Ok(groups)
    }
}

impl Step {
    fn folds(&self) -> bool {
        matches!(self.action, RebaseAction::Squash | RebaseAction::Fixup)
    }

    fn new_message(&self) -> Option<String> {
        match (self.action, &self.message) {
            (RebaseAction::Reword, Some(message)) => Some(described(message, &self.commit)),
            _ => None,
        }
    }

    fn now(&self, written: &HashMap<CommitId, Commit>) -> Commit {
        match written.get(self.commit.id()) {
            Some(commit) => commit.clone(),
            None => self.commit.clone(),
        }
    }
}

impl JujutsuSplit {
    async fn apply(
        &self,
        changed: &mut MutableRepo,
        name: &WorkspaceNameBuf,
        target: &Commit,
    ) -> Result<Applied, Error> {
        let mut author = target.author().clone();
        author.name.clone_from(&self.author.name);
        author.email.clone_from(&self.author.email);
        let mut parts: Vec<Commit> = Vec::new();
        for part in &self.parts {
            let tree = TreeId::try_from_hex(&part.tree).ok_or_else(stale)?;
            let tree = MergedTree::resolved(changed.store().clone(), tree);
            let builder = match parts.last() {
                None => changed.rewrite_commit(target).await.set_tree(tree),
                Some(below) => changed.new_commit(vec![below.id().clone()], tree),
            };
            let builder = builder
                .set_description(described(&part.message, target))
                .set_author(author.clone());
            parts.push(builder.write().await.map_err(unreadable)?);
        }
        let last = parts.last().ok_or(Error::RebasePlanEmpty)?;
        let finished = last.tree_ids() == target.tree_ids();
        let mut rest = changed.new_commit(vec![last.id().clone()], target.tree());
        if !finished {
            rest = rest.set_description(target.description());
        }
        let rest = rest.write().await.map_err(unreadable)?;
        let successor = if finished { last } else { &rest };
        changed.set_rewritten_commit(target.id().clone(), successor.id().clone());
        changed.set_wc_commit(name.clone(), rest.id().clone()).map_err(unreadable)?;
        changed
            .transform_descendants(vec![target.id().clone()], async |mut rewriter| {
                rewriter.replace_parent(successor.id(), [rest.id()]);
                if rewriter.parents_changed() {
                    rewriter.rebase().await?.write().await?;
                }
                Ok(())
            })
            .await
            .map_err(unreadable)?;
        Ok(Applied {
            description: format!("split commit {}", target.id().hex()),
            parts: parts.iter().map(|part| part.id().hex()).collect(),
            commit: last.clone(),
        })
    }
}

pub(crate) async fn conflicts_written(
    changed: &MutableRepo,
    before: &View,
) -> Result<usize, Error> {
    let below = |view: &View| {
        ResolvedRevsetExpression::commits(view.heads().iter().cloned().collect::<Vec<_>>())
    };
    let written =
        below(before).range(&below(changed.view())).evaluate(changed).map_err(unreadable)?;
    let mut ids = written.stream();
    let mut conflicted = 0;
    while let Some(id) = ids.next().await {
        let id = id.map_err(unreadable)?;
        let commit = changed.store().get_commit_async(&id).await.map_err(unreadable)?;
        conflicted += usize::from(commit.has_conflict());
    }
    Ok(conflicted)
}

async fn children(repo: &dyn Repo, id: &CommitId) -> Result<Vec<Commit>, Error> {
    let found = ResolvedRevsetExpression::commit(id.clone())
        .children()
        .evaluate(repo)
        .map_err(unreadable)?;
    let mut ids = found.stream();
    let mut children = Vec::new();
    while let Some(id) = ids.next().await {
        let id = id.map_err(unreadable)?;
        children.push(repo.store().get_commit_async(&id).await.map_err(unreadable)?);
    }
    Ok(children)
}

async fn folded(
    changed: &mut MutableRepo,
    groups: &[Vec<&Step>],
    written: &HashMap<CommitId, Commit>,
) -> Result<Commit, Error> {
    let mut tip: Option<Commit> = None;
    for group in groups.iter().rev() {
        let [kept, sources @ ..] = group.as_slice() else {
            continue;
        };
        let destination = kept.now(written);
        let newest = match &tip {
            Some(tip) => tip.clone(),
            None => destination.clone(),
        };
        if sources.is_empty() {
            tip = Some(newest);
            continue;
        }
        let mut texts = vec![destination.description().trim().to_owned()];
        let mut selected = Vec::new();
        for step in sources {
            let commit = step.now(written);
            if step.action == RebaseAction::Squash {
                texts.push(folded_text(commit.description()).to_owned());
            }
            let parent_tree = commit.parent_tree(changed.index()).await.map_err(unreadable)?;
            let selected_tree = commit.tree();
            selected.push(CommitWithSelection { commit, selected_tree, parent_tree });
        }
        texts.retain(|text| !text.is_empty());
        let squashed = squash_commits(changed, &selected, &destination, false)
            .await
            .map_err(unreadable)?
            .ok_or_else(|| refused(&destination, FOLDS_FIRST))?;
        let message = described(&texts.join(BLANK_LINE), &destination);
        let commit =
            squashed.commit_builder.set_description(message).write().await.map_err(unreadable)?;
        let mut moved = if newest.id() == destination.id() { commit } else { newest };
        changed
            .rebase_descendants_with_options(
                &ResolvedRevsetExpression::none(),
                &RebaseOptions::default(),
                |before, after| {
                    if let RebasedCommit::Rewritten(after) = after
                        && before.id() == moved.id()
                    {
                        moved = after;
                    }
                },
            )
            .await
            .map_err(unreadable)?;
        tip = Some(moved);
    }
    tip.ok_or(Error::RebasePlanEmpty)
}

fn steps(range: &[Commit], planned: &[RebaseStep]) -> Result<Vec<Step>, Error> {
    let mut left: HashMap<String, &Commit> =
        range.iter().map(|commit| (commit.id().hex(), commit)).collect();
    let mut steps = Vec::new();
    for step in planned {
        if step.action == RebaseAction::Edit {
            return Err(Error::JujutsuRepository);
        }
        let Some(commit) = left.remove(&step.commit_oid) else {
            let oid = step.commit_oid.clone();
            return Err(if range.iter().any(|commit| commit.id().hex() == oid) {
                Error::RebasePlanDuplicateCommit { oid }
            } else {
                Error::RebasePlanCommitOutsideRange { oid }
            });
        };
        let message = step.message.clone();
        if step.action == RebaseAction::Reword
            && message.as_ref().is_none_or(|message| message.trim().is_empty())
        {
            return Err(refused(commit, EMPTY_MESSAGE));
        }
        steps.push(Step { commit: commit.clone(), action: step.action, message });
    }
    match left.into_keys().next() {
        Some(oid) => Err(Error::RebasePlanMissingCommit { oid }),
        None => Ok(steps),
    }
}

fn folded_text(message: &str) -> &str {
    let text = match message.strip_prefix(SQUASH_MARK) {
        Some(marked) => match marked.split_once('\n') {
            Some((_, body)) => body,
            None => "",
        },
        None => message,
    };
    text.trim()
}

fn refused(commit: &Commit, detail: &str) -> Error {
    Error::HistoryEditRefused { commit_oid: commit.id().hex(), detail: detail.to_owned() }
}

fn stale() -> Error {
    Error::Validation { reason: STALE_SPLIT.to_owned() }
}
