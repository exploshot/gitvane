use std::collections::BTreeMap;

use git2::{ErrorCode, Index, MergeOptions, Oid, Repository, Revwalk};
use shared_errors::{Error, ReleaseRejection};
use shared_types::agent_runtime::IsolationClass;
use shared_types::release_flow::{
    FlowReleaseSettings, MAX_RELEASE_CONFLICT_PATHS, MAX_RELEASE_LEAVING_COMMITS,
    MAX_RELEASE_PREVIEW_COMMITS, PromotionChange, PromotionMode, ReleaseAction, ReleaseAddress,
    ReleaseBlock, ReleaseCommit, ReleaseCommitList, ReleaseObject, ReleasePlan, ReleasePlanRequest,
    ReleasePlanStep, ReleasePreview, ReleasePushRef, ReleaseRecorded, ReleaseSourceMove,
    ReleaseTagState,
};
use shared_types::text_safety::is_invisible_format;

use crate::GitEnvironmentPolicy;
use crate::push_target::{fetch_address_digest, push_address_digest};
use crate::ref_prefixes::{LOCAL_BRANCH_REF_PREFIX, REMOTE_BRANCH_REF_PREFIX};
use crate::release_promote::release_push_hook;
use crate::remotes::{list_remote_push_urls, list_remotes};
use crate::repository::{git_err, open_repository};
use crate::worktrees::list_worktrees;

const OPERATION: &str = "release_preview";
const TAG_REF_PREFIX: &str = "refs/tags/";
const FIRST_VERSION_TAG: &str = "v0.1.0";
const VERSION_PREFIX: char = 'v';
const VERSION_SEPARATOR: char = '.';
const MEMORY_BACKEND_PRIORITY: i32 = 1_000;
const UNKNOWN_FIRST_STEP: &str = "the first release step is not in the list";
const NO_REMOTE: &str = "the release names no remote";

#[derive(Clone)]
enum Tip {
    Known(Oid),
    Produced { node: String, heads: Vec<Oid> },
}

impl Tip {
    fn object(&self) -> ReleaseObject {
        match self {
            Self::Known(oid) => ReleaseObject::Known(oid.to_string()),
            Self::Produced { node, .. } => ReleaseObject::ProducedBy(node.clone()),
        }
    }

    fn heads(&self) -> Vec<Oid> {
        match self {
            Self::Known(oid) => vec![*oid],
            Self::Produced { heads, .. } => heads.clone(),
        }
    }

    fn produced(node: &str, parts: &[&Self]) -> Self {
        let heads = parts.iter().flat_map(|part| part.heads()).collect();
        Self::Produced { node: node.to_owned(), heads }
    }
}

struct Preview<'repo> {
    repo: &'repo Repository,
    recorded: &'repo ReleaseRecorded,
    path: &'repo str,
    environment: GitEnvironmentPolicy,
    isolation: IsolationClass,
    remote: String,
    tag_name: String,
    tips: BTreeMap<String, Tip>,
    targets: Vec<String>,
    tag: Option<Tip>,
    planned: BTreeMap<String, Oid>,
    steps: Vec<ReleasePlanStep>,
    blocks: Vec<ReleaseBlock>,
    notices: Vec<ReleaseBlock>,
    commits: Vec<ReleaseCommitList>,
}

fn fail(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

fn reference(repo: &Repository, name: &str) -> Result<Option<Oid>, Error> {
    match repo.refname_to_id(name) {
        Ok(oid) => Ok(Some(oid)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(fail(error)),
    }
}

fn contains(repo: &Repository, tip: Oid, commit: Oid) -> Result<bool, Error> {
    Ok(tip == commit || repo.graph_descendant_of(tip, commit).map_err(fail)?)
}

fn shown(text: &str) -> String {
    text.chars().filter(|c| !c.is_control() && !is_invisible_format(*c)).collect()
}

fn version(tag: &str) -> Option<(bool, [u64; 3])> {
    let number = tag.strip_prefix(VERSION_PREFIX);
    let mut parts = match number {
        Some(number) => number,
        None => tag,
    }
    .split(VERSION_SEPARATOR)
    .map(|part| part.parse::<u64>().ok());
    let found = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some((number.is_some(), found))
}

fn next_tag(repo: &Repository) -> Result<String, Error> {
    let names = repo.tag_names(None).map_err(fail)?;
    let mut highest = None;
    for name in names.iter() {
        let name = name.map_err(fail)?;
        if let Some((prefixed, parts)) = version(name) {
            highest = highest.max(Some((parts, prefixed)));
        }
    }
    let Some(([major, minor, patch], prefixed)) = highest else {
        return Ok(FIRST_VERSION_TAG.to_owned());
    };
    let prefix = if prefixed { "v" } else { "" };
    Ok(format!("{prefix}{major}.{minor}.{}", patch.saturating_add(1)))
}

impl Preview<'_> {
    fn block(&mut self, node: &str, reason: ReleaseRejection) {
        self.blocks.push(ReleaseBlock { node_id: node.to_owned(), reason });
    }

    fn target(&mut self, branch: &str) {
        if !self.targets.iter().any(|known| known == branch) {
            self.targets.push(branch.to_owned());
        }
    }

    fn step(&mut self, node: &str, action: ReleaseAction) {
        self.steps.push(ReleasePlanStep { node_id: node.to_owned(), action });
    }

    fn tracked(&self, branch: &str) -> Result<Option<Oid>, Error> {
        reference(self.repo, &format!("{REMOTE_BRANCH_REF_PREFIX}{}/{branch}", self.remote))
    }

    fn tip(&mut self, node: &str, branch: &str) -> Result<Option<Tip>, Error> {
        if let Some(tip) = self.tips.get(branch) {
            return Ok(Some(tip.clone()));
        }
        let local = reference(self.repo, &format!("{LOCAL_BRANCH_REF_PREFIX}{branch}"))?;
        let found = match (local, self.tracked(branch)?) {
            (None, None) => {
                self.block(node, ReleaseRejection::BranchMissing { branch: branch.to_owned() });
                return Ok(None);
            }
            (Some(only), None) | (None, Some(only)) => only,
            (Some(local), Some(remote)) => {
                if contains(self.repo, remote, local)? {
                    remote
                } else if contains(self.repo, local, remote)? {
                    local
                } else {
                    let reason = ReleaseRejection::Diverged {
                        branch: branch.to_owned(),
                        local: local.to_string(),
                        remote: remote.to_string(),
                    };
                    self.block(node, reason);
                    return Ok(None);
                }
            }
        };
        let tip = Tip::Known(found);
        self.tips.insert(branch.to_owned(), tip.clone());
        Ok(Some(tip))
    }

    fn listed(&self, walk: Revwalk<'_>, limit: usize) -> Result<(Vec<ReleaseCommit>, u32), Error> {
        let mut listed = Vec::new();
        let mut total = 0_u32;
        for oid in walk {
            let oid = oid.map_err(fail)?;
            total = total.saturating_add(1);
            if listed.len() < limit {
                let commit = self.repo.find_commit(oid).map_err(fail)?;
                let summary = match commit.summary_bytes() {
                    Some(bytes) => shown(&String::from_utf8_lossy(bytes)),
                    None => String::new(),
                };
                listed.push(ReleaseCommit { oid: oid.to_string(), summary });
            }
        }
        Ok((listed, total))
    }

    fn range(&self, base: Oid, head: Oid) -> Result<(Vec<ReleaseCommit>, u32), Error> {
        let mut walk = self.repo.revwalk().map_err(fail)?;
        walk.push(head).map_err(fail)?;
        walk.hide(base).map_err(fail)?;
        self.listed(walk, MAX_RELEASE_PREVIEW_COMMITS)
    }

    fn leaving(&self, heads: &[Oid]) -> Result<(Vec<ReleaseCommit>, u32), Error> {
        let mut walk = self.repo.revwalk().map_err(fail)?;
        for head in heads {
            walk.push(*head).map_err(fail)?;
        }
        let server = format!("{REMOTE_BRANCH_REF_PREFIX}{}/*", self.remote);
        walk.hide_glob(&server).map_err(fail)?;
        self.listed(walk, MAX_RELEASE_LEAVING_COMMITS)
    }

    fn address(&self, push: bool) -> Result<ReleaseAddress, Error> {
        release_address(self.path, &self.remote, push, self.environment)
    }

    fn conflicts(index: &Index) -> Result<(Vec<String>, u32), Error> {
        let mut paths = Vec::new();
        let mut omitted = 0_u32;
        for conflict in index.conflicts().map_err(fail)? {
            let conflict = conflict.map_err(fail)?;
            let Some(entry) = conflict.our.or(conflict.their).or(conflict.ancestor) else {
                continue;
            };
            if paths.len() < MAX_RELEASE_CONFLICT_PATHS {
                paths.push(shown(&String::from_utf8_lossy(&entry.path)));
            } else {
                omitted = omitted.saturating_add(1);
            }
        }
        Ok((paths, omitted))
    }

    fn merge(&self, base: Oid, source: Oid, commits: u32) -> Result<PromotionChange, Error> {
        let ours = self.repo.find_commit(base).map_err(fail)?;
        let theirs = self.repo.find_commit(source).map_err(fail)?;
        let options = MergeOptions::new();
        let mut index = self.repo.merge_commits(&ours, &theirs, Some(&options)).map_err(fail)?;
        if index.has_conflicts() {
            let (paths, omitted) = Self::conflicts(&index)?;
            return Ok(PromotionChange::Conflict { paths, omitted, commits });
        }
        let tree = index.write_tree_to(self.repo).map_err(fail)?.to_string();
        Ok(PromotionChange::Merge { tree, commits })
    }

    fn checked_out(&mut self, node: &str, branch: &str) -> Result<(), Error> {
        let holder = list_worktrees(self.path)?
            .into_iter()
            .find(|tree| !tree.prunable && tree.branch_name.as_deref() == Some(branch));
        if let Some(tree) = holder {
            let reason =
                ReleaseRejection::TargetCheckedOut { branch: branch.to_owned(), path: tree.path };
            self.block(node, reason);
        }
        Ok(())
    }

    fn source_move(
        &mut self,
        node: &str,
        branch: &str,
        to: Oid,
    ) -> Result<Option<ReleaseSourceMove>, Error> {
        let local = reference(self.repo, &format!("{LOCAL_BRANCH_REF_PREFIX}{branch}"))?;
        let full = format!("{LOCAL_BRANCH_REF_PREFIX}{branch}");
        let moved_earlier = self.steps.iter().any(|step| {
            matches!(&step.action, ReleaseAction::Promote { target_ref, change, .. }
                if *target_ref == full && !matches!(change, PromotionChange::Nothing {}))
        });
        if moved_earlier || local == Some(to) {
            return Ok(None);
        }
        self.checked_out(node, branch)?;
        Ok(Some(ReleaseSourceMove { before: local.map(|oid| oid.to_string()) }))
    }

    fn promote(
        &mut self,
        node: &str,
        from: &str,
        to: &str,
        mode: PromotionMode,
    ) -> Result<(), Error> {
        let (Some(source), Some(base)) = (self.tip(node, from)?, self.tip(node, to)?) else {
            self.step(node, ReleaseAction::Undecided {});
            return Ok(());
        };
        let (Tip::Known(source_oid), Tip::Known(base_oid)) = (&source, &base) else {
            self.tips.insert(to.to_owned(), Tip::produced(node, &[&source, &base]));
            self.target(to);
            self.step(node, ReleaseAction::Undecided {});
            return Ok(());
        };
        let (source_oid, base_oid) = (*source_oid, *base_oid);
        let change = if contains(self.repo, base_oid, source_oid)? {
            PromotionChange::Nothing {}
        } else {
            self.checked_out(node, to)?;
            let (listed, commits) = self.range(base_oid, source_oid)?;
            self.commits.push(ReleaseCommitList {
                node_id: node.to_owned(),
                ref_name: format!("{LOCAL_BRANCH_REF_PREFIX}{to}"),
                commits: listed,
                total: commits,
            });
            match mode {
                PromotionMode::MergeCommit => self.merge(base_oid, source_oid, commits)?,
                PromotionMode::FastForwardOnly if contains(self.repo, source_oid, base_oid)? => {
                    PromotionChange::FastForward { commits }
                }
                PromotionMode::FastForwardOnly => {
                    let reason = ReleaseRejection::NotFastForward {
                        from: from.to_owned(),
                        to: to.to_owned(),
                    };
                    self.block(node, reason);
                    self.step(node, ReleaseAction::Undecided {});
                    return Ok(());
                }
            }
        };
        match change {
            PromotionChange::Nothing {} => {}
            PromotionChange::FastForward { .. } => {
                self.tips.insert(to.to_owned(), source.clone());
                self.target(to);
            }
            PromotionChange::Merge { .. } | PromotionChange::Conflict { .. } => {
                self.tips.insert(to.to_owned(), Tip::produced(node, &[&source, &base]));
                self.target(to);
            }
        }
        let local_before = reference(self.repo, &format!("{LOCAL_BRANCH_REF_PREFIX}{to}"))?
            .map(|oid| oid.to_string());
        let source_move = if matches!(change, PromotionChange::Conflict { .. }) {
            self.source_move(node, from, source_oid)?
        } else {
            None
        };
        let action = ReleaseAction::Promote {
            source_ref: format!("{LOCAL_BRANCH_REF_PREFIX}{from}"),
            source: source.object(),
            target_ref: format!("{LOCAL_BRANCH_REF_PREFIX}{to}"),
            local_before,
            base: base.object(),
            change,
            source_move,
        };
        self.step(node, action);
        Ok(())
    }

    fn tag(&mut self, node: &str, branch: &str, message: Option<String>) -> Result<(), Error> {
        let Some(target) = self.tip(node, branch)? else {
            self.step(node, ReleaseAction::Undecided {});
            return Ok(());
        };
        let name = self.tag_name.clone();
        let full = format!("{TAG_REF_PREFIX}{name}");
        if !git2::Reference::is_valid_name(&full) || name.chars().any(is_invisible_format) {
            return Err(Error::Validation { reason: format!("tag name '{name}' is invalid") });
        }
        let mut state = ReleaseTagState::Create {};
        if let Some(object) = reference(self.repo, &full)? {
            let commit = self
                .repo
                .find_object(object, None)
                .and_then(|found| found.peel_to_commit())
                .map_err(fail)?;
            if matches!(&target, Tip::Known(oid) if *oid == commit.id()) {
                state = ReleaseTagState::KeepLocal { object: object.to_string() };
            } else {
                let reason =
                    ReleaseRejection::TagExists { tag: name.clone(), object: object.to_string() };
                self.block(node, reason);
            }
        }
        self.tag = Some(target.clone());
        let action = ReleaseAction::Tag { name, target: target.object(), message, state };
        self.step(node, action);
        Ok(())
    }

    fn leaves(&mut self, node: &str, ref_name: &str, tip: &Tip) -> Result<u32, Error> {
        let (commits, total) = self.leaving(&tip.heads())?;
        if !usize::try_from(total).is_ok_and(|total| total <= commits.len()) {
            let ref_name = ref_name.to_owned();
            self.block(node, ReleaseRejection::TooManyCommits { ref_name, total });
        }
        if total > 0 {
            self.commits.push(ReleaseCommitList {
                node_id: node.to_owned(),
                ref_name: ref_name.to_owned(),
                commits,
                total,
            });
        }
        Ok(total)
    }

    fn holds(&self, server: Oid, released: Oid) -> Result<bool, Error> {
        let ours = self.repo.find_commit(server).map_err(fail)?;
        let theirs = self.repo.find_commit(released).map_err(fail)?;
        let mut index = self.repo.merge_commits(&ours, &theirs, None).map_err(fail)?;
        if index.has_conflicts() {
            return Ok(false);
        }
        Ok(index.write_tree_to(self.repo).map_err(fail)? == ours.tree_id())
    }

    fn push_branch(
        &mut self,
        node: &str,
        branch: &str,
        refs: &mut Vec<ReleasePushRef>,
    ) -> Result<Option<(Oid, Oid)>, Error> {
        let all: &ReleaseRecorded = self.recorded;
        let recorded = all.branches.iter().find(|known| known.branch == branch);
        let before = match self.planned.get(branch) {
            Some(planned) => Some(*planned),
            None => self.tracked(branch)?,
        };
        let Some(tip) = self.tips.get(branch).cloned() else {
            return Ok(None);
        };
        let ref_name = format!("{LOCAL_BRANCH_REF_PREFIX}{branch}");
        let mut found = None;
        if let (Tip::Known(oid), Some(server)) = (&tip, before) {
            let oid = *oid;
            let released = recorded
                .is_some_and(|known| known.commit.as_deref() == Some(oid.to_string().as_str()));
            if contains(self.repo, server, oid)? {
                if !released || recorded.is_some_and(|known| known.pushed) {
                    return Ok(None);
                }
                found = Some(server.to_string());
            } else if released && !contains(self.repo, oid, server)? {
                let branch = branch.to_owned();
                let (released, on_server) = (oid.to_string(), server.to_string());
                if recorded.is_some_and(|known| known.refused) && self.holds(server, oid)? {
                    let reason =
                        ReleaseRejection::TargetReplaced { branch, released, found: on_server };
                    self.notices.push(ReleaseBlock { node_id: node.to_owned(), reason });
                    return Ok(Some((oid, server)));
                }
                let reason =
                    ReleaseRejection::TargetNotMerged { branch, released, found: on_server };
                self.block(node, reason);
                return Ok(None);
            }
        }
        let commits = match found {
            Some(_) => 0,
            None => self.leaves(node, &ref_name, &tip)?,
        };
        match &tip {
            Tip::Known(oid) => self.planned.insert(branch.to_owned(), *oid),
            Tip::Produced { .. } => self.planned.remove(branch),
        };
        let before = before.map(|oid| oid.to_string());
        let after = tip.object();
        refs.push(ReleasePushRef { ref_name, before, after, commits, found, replaces: None });
        Ok(None)
    }

    fn push(&mut self, node: &str) -> Result<(), Error> {
        let mut refs = Vec::new();
        let mut replaced = Vec::new();
        for branch in self.targets.clone() {
            replaced.extend(self.push_branch(node, &branch, &mut refs)?);
        }
        let all: &ReleaseRecorded = self.recorded;
        let recorded = all.tag.as_ref();
        if let Some(mut target) = self.tag.clone()
            && !recorded.is_some_and(|tag| tag.pushed)
        {
            let mut replaces = None;
            if let (Tip::Known(released), Some(tag)) = (&target, recorded)
                && tag.created
                && let Some((_, server)) = replaced.iter().find(|(known, _)| known == released)
            {
                replaces = Some(tag.object.clone());
                target = Tip::Known(*server);
            }
            let ref_name = format!("{TAG_REF_PREFIX}{}", self.tag_name);
            let commits = self.leaves(node, &ref_name, &target)?;
            let after = target.object();
            let found = None;
            let before = None;
            refs.push(ReleasePushRef { ref_name, before, after, commits, found, replaces });
        }
        let hook = release_push_hook(self.path, self.environment)?;
        let address = self.address(true)?;
        self.step(node, ReleaseAction::Push { address, refs, hook });
        Ok(())
    }
}

fn recorded_oid(value: &str) -> Result<Oid, Error> {
    Oid::from_str(value).map_err(fail)
}

pub fn release_address(
    path: &str,
    remote: &str,
    push: bool,
    environment: GitEnvironmentPolicy,
) -> Result<ReleaseAddress, Error> {
    let shown_url = if push {
        list_remote_push_urls(path)?
            .into_iter()
            .find(|entry| entry.name == remote)
            .map(|entry| entry.sanitized_url)
    } else {
        list_remotes(path)?
            .into_iter()
            .find(|entry| entry.name == remote)
            .map(|entry| entry.sanitized_url)
    }
    .ok_or_else(|| Error::Validation { reason: NO_REMOTE.to_owned() })?;
    let digest = if push {
        push_address_digest(path, remote, environment)?
    } else {
        fetch_address_digest(path, remote, environment)?
    };
    Ok(ReleaseAddress { remote: remote.to_owned(), shown_url: shown(&shown_url), digest })
}

fn release_remote(request: &ReleasePlanRequest) -> Result<String, Error> {
    request
        .steps
        .iter()
        .find_map(|step| match &step.settings {
            FlowReleaseSettings::Fetch { remote }
            | FlowReleaseSettings::Promote { remote, .. }
            | FlowReleaseSettings::Push { remote } => Some(remote.clone()),
            FlowReleaseSettings::Tag { .. } | FlowReleaseSettings::Command { .. } => None,
        })
        .ok_or_else(|| Error::Validation { reason: NO_REMOTE.to_owned() })
}

pub fn release_preview(
    path: &str,
    request: &ReleasePlanRequest,
    environment: GitEnvironmentPolicy,
) -> Result<ReleasePreview, Error> {
    let first = request
        .steps
        .iter()
        .position(|step| step.node_id == request.first_node_id)
        .ok_or_else(|| Error::Validation { reason: UNKNOWN_FIRST_STEP.to_owned() })?;
    let repo = open_repository(path)?;
    let odb = repo.odb().map_err(fail)?;
    let _kept_in_memory = odb.add_new_mempack_backend(MEMORY_BACKEND_PRIORITY).map_err(fail)?;
    let suggested = next_tag(&repo)?;
    let tag_name = match &request.tag_name {
        Some(name) => name.clone(),
        None => suggested.clone(),
    };
    let mut preview = Preview {
        repo: &repo,
        recorded: &request.recorded,
        path,
        environment,
        isolation: match request.isolation {
            Some(isolation) => isolation,
            None => IsolationClass::MicroVm,
        },
        remote: release_remote(request)?,
        tag_name,
        tips: BTreeMap::new(),
        targets: Vec::new(),
        tag: None,
        planned: BTreeMap::new(),
        steps: Vec::new(),
        blocks: Vec::new(),
        notices: Vec::new(),
        commits: Vec::new(),
    };
    for known in &request.recorded.branches {
        match &known.commit {
            Some(commit) => {
                let tip = Tip::Known(recorded_oid(commit)?);
                preview.tips.insert(known.branch.clone(), tip);
            }
            None => {
                preview.tip(&request.first_node_id, &known.branch)?;
            }
        }
        if known.publish && preview.tips.contains_key(&known.branch) {
            preview.target(&known.branch);
        }
    }
    if let Some(tag) = &request.recorded.tag {
        preview.tag = Some(Tip::Known(recorded_oid(&tag.commit)?));
    }
    for step in request.steps.iter().take(first) {
        match &step.settings {
            FlowReleaseSettings::Promote { to, .. } => {
                preview.tip(&step.node_id, to)?;
            }
            FlowReleaseSettings::Tag { branch, .. } if request.recorded.tag.is_none() => {
                preview.tag = preview.tip(&step.node_id, branch)?;
            }
            FlowReleaseSettings::Tag { .. }
            | FlowReleaseSettings::Fetch { .. }
            | FlowReleaseSettings::Push { .. }
            | FlowReleaseSettings::Command { .. } => {}
        }
    }
    for step in request.steps.iter().skip(first) {
        let node = step.node_id.as_str();
        match &step.settings {
            FlowReleaseSettings::Fetch { .. } => {
                let address = preview.address(false)?;
                preview.step(node, ReleaseAction::Fetch { address });
            }
            FlowReleaseSettings::Promote { from, to, mode, .. } => {
                preview.promote(node, from, to, *mode)?;
            }
            FlowReleaseSettings::Tag { branch, message } => {
                preview.tag(node, branch, message.clone())?;
            }
            FlowReleaseSettings::Push { .. } => preview.push(node)?,
            FlowReleaseSettings::Command { branch, command, timeout_secs } => {
                let action = match preview.tip(node, branch)? {
                    Some(tip) => ReleaseAction::Command {
                        command: command.clone(),
                        commit: tip.object(),
                        isolation: preview.isolation,
                        timeout_secs: *timeout_secs,
                    },
                    None => ReleaseAction::Undecided {},
                };
                preview.step(node, action);
            }
        }
    }
    Ok(ReleasePreview {
        plan: ReleasePlan { steps: preview.steps },
        blocks: preview.blocks,
        notices: preview.notices,
        commits: preview.commits,
        suggested_tag: Some(suggested),
    })
}
