use std::collections::BTreeSet;
use std::fs::File;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(unix)]
use rustix::fs::{Mode, OFlags, open};

use shared_errors::{ConflictAgentRefusal, Error, Result};
use shared_types::{
    ConflictAgentBundle, ConflictAgentNodeIdentity, ConflictAgentProposal, ConflictResolution,
    MergeConflict, StackOperation, StackOperationKind, StackOperationState, StackPauseReason,
};

use crate::repository_scope::{RepositoryAdmission, RepositoryScope};

#[cfg(unix)]
const PINNED_DIRECTORY_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);

pub struct ConflictAgentAdmission {
    scope: Arc<RepositoryScope>,
    admission: RepositoryAdmission,
}

impl ConflictAgentAdmission {
    pub fn new(scope: Arc<RepositoryScope>, admission: RepositoryAdmission) -> Result<Self> {
        let admitted = Self { scope, admission };
        admitted.validate()?;
        Ok(admitted)
    }

    pub fn validate(&self) -> Result<()> {
        self.scope
            .validate_repository_admission(&self.admission)
            .map_err(|_| refused(ConflictAgentRefusal::Unavailable))
    }

    pub fn canonical(&self) -> Result<&str> {
        self.validate()?;
        self.admission
            .canonical()
            .to_str()
            .ok_or_else(|| refused(ConflictAgentRefusal::Unavailable))
    }

    pub fn common(&self) -> Result<&Path> {
        self.validate()?;
        Ok(self.admission.common())
    }

    pub fn identity_path(&self) -> Result<PathBuf> {
        Ok(self.common()?.to_path_buf())
    }
}

pub fn bundle_for_paused_node(
    repo_path: &str,
    operation: &StackOperation,
    branch_name: &str,
) -> Result<ConflictAgentBundle> {
    verified_paused_node(repo_path, operation, branch_name)?.bundle()
}

pub struct VerifiedPausedConflict<'a> {
    operation: &'a StackOperation,
    branch_name: &'a str,
    worktree_alias: &'a str,
    worktree_path: PathBuf,
    worktree_pin: File,
    metadata: git_engine::RepositoryMetadata,
}

impl VerifiedPausedConflict<'_> {
    fn validate_alias(&self) -> Result<()> {
        let current = std::fs::canonicalize(self.worktree_alias)
            .map_err(|_| refused(ConflictAgentRefusal::Unavailable))?;
        if current != self.worktree_path {
            return Err(refused(ConflictAgentRefusal::Unavailable));
        }
        #[cfg(unix)]
        {
            let current = File::from(
                open(&self.worktree_path, PINNED_DIRECTORY_FLAGS, Mode::empty())
                    .map_err(|_| refused(ConflictAgentRefusal::Unavailable))?,
            );
            let current =
                current.metadata().map_err(|_| refused(ConflictAgentRefusal::Unavailable))?;
            let pinned = self
                .worktree_pin
                .metadata()
                .map_err(|_| refused(ConflictAgentRefusal::Unavailable))?;
            if current.dev() != pinned.dev() || current.ino() != pinned.ino() {
                return Err(refused(ConflictAgentRefusal::Unavailable));
            }
        }
        #[cfg(not(unix))]
        if !self
            .worktree_pin
            .metadata()
            .map_err(|_| refused(ConflictAgentRefusal::Unavailable))?
            .is_dir()
        {
            return Err(refused(ConflictAgentRefusal::Unavailable));
        }
        Ok(())
    }

    pub fn bundle(&self) -> Result<ConflictAgentBundle> {
        self.bundle_with(git_engine::get_merge_conflicts)
    }

    pub fn bundle_with(
        &self,
        read: impl FnOnce(&str) -> Result<Vec<MergeConflict>>,
    ) -> Result<ConflictAgentBundle> {
        self.validate_alias()?;
        let path = self
            .worktree_path
            .to_str()
            .ok_or_else(|| refused(ConflictAgentRefusal::Unavailable))?;
        let conflicts =
            git_engine::with_repository_binding(&self.worktree_path, &self.metadata, || {
                read(path).map_err(|_| refused(ConflictAgentRefusal::Unavailable))
            })
            .map_err(|_| refused(ConflictAgentRefusal::Unavailable))?;
        let bundle = seal_paused_conflicts(self.operation, self.branch_name, conflicts)?;
        self.validate_alias()?;
        Ok(bundle)
    }

    pub fn pin_proposal(
        &self,
        bundle: &ConflictAgentBundle,
        proposal: &mut ConflictAgentProposal,
    ) -> Result<()> {
        let current = self.bundle_with(|path| {
            let conflicts = git_engine::get_merge_conflicts(path)?;
            for resolution in &mut proposal.resolutions {
                resolution.workdir_oid = conflicts
                    .iter()
                    .find(|conflict| conflict.path == resolution.path)
                    .and_then(|conflict| conflict.workdir_oid.clone());
            }
            Ok(conflicts)
        })?;
        if current == *bundle { Ok(()) } else { Err(refused(ConflictAgentRefusal::NodeMismatch)) }
    }

    pub fn accept(
        &self,
        bundle: &ConflictAgentBundle,
        proposal: ConflictAgentProposal,
        accepted: bool,
    ) -> Result<()> {
        self.accept_with(bundle, proposal, accepted, git_engine::resolve_merge_conflicts_pinned)
    }

    pub fn accept_with(
        &self,
        bundle: &ConflictAgentBundle,
        proposal: ConflictAgentProposal,
        accepted: bool,
        resolve: impl FnOnce(&str, &File, &[ConflictResolution]) -> Result<()>,
    ) -> Result<()> {
        if self.bundle()? != *bundle {
            return Err(refused(ConflictAgentRefusal::NodeMismatch));
        }
        let resolutions = accept_conflict_agent_proposal(bundle, proposal, accepted)?;
        self.validate_alias()?;
        let path = self
            .worktree_path
            .to_str()
            .ok_or_else(|| refused(ConflictAgentRefusal::Unavailable))?;
        git_engine::with_repository_binding(&self.worktree_path, &self.metadata, || {
            resolve(path, &self.worktree_pin, &resolutions)
        })
        .map_err(|_| refused(ConflictAgentRefusal::Unavailable))
    }
}

pub fn verified_paused_node<'a>(
    repo_path: &str,
    operation: &'a StackOperation,
    branch_name: &'a str,
) -> Result<VerifiedPausedConflict<'a>> {
    if operation.kind != StackOperationKind::Restack {
        return Err(refused(ConflictAgentRefusal::Unavailable));
    }
    let StackOperationState::Paused { pauses } = &operation.state else {
        return Err(refused(ConflictAgentRefusal::Unavailable));
    };
    let mut matching = pauses.iter().filter(|pause| pause.branch_name == branch_name);
    let pause = matching.next().ok_or_else(|| refused(ConflictAgentRefusal::Unavailable))?;
    if matching.next().is_some()
        || pause.reason != StackPauseReason::Conflict
        || pause.conflicted_paths.is_empty()
    {
        return Err(refused(ConflictAgentRefusal::Unavailable));
    }
    let repository_identity = git_engine::repository_identity(repo_path)
        .map_err(|_| refused(ConflictAgentRefusal::Unavailable))?;
    let worktree_identity = git_engine::repository_identity(&pause.worktree_path)
        .map_err(|_| refused(ConflictAgentRefusal::Unavailable))?;
    if repository_identity != worktree_identity {
        return Err(refused(ConflictAgentRefusal::Unavailable));
    }
    let source_checkout =
        std::fs::canonicalize(repo_path).map_err(|_| refused(ConflictAgentRefusal::Unavailable))?;
    let paused_checkout = std::fs::canonicalize(&pause.worktree_path)
        .map_err(|_| refused(ConflictAgentRefusal::Unavailable))?;
    #[cfg(unix)]
    let worktree_pin = File::from(
        open(&paused_checkout, PINNED_DIRECTORY_FLAGS, Mode::empty())
            .map_err(|_| refused(ConflictAgentRefusal::Unavailable))?,
    );
    #[cfg(not(unix))]
    let worktree_pin =
        File::open(&paused_checkout).map_err(|_| refused(ConflictAgentRefusal::Unavailable))?;
    if !worktree_pin.metadata().map_err(|_| refused(ConflictAgentRefusal::Unavailable))?.is_dir() {
        return Err(refused(ConflictAgentRefusal::Unavailable));
    }
    if source_checkout == paused_checkout {
        return Err(refused(ConflictAgentRefusal::Unavailable));
    }
    let worktrees = git_engine::list_worktrees(repo_path)
        .map_err(|_| refused(ConflictAgentRefusal::Unavailable))?;
    if !worktrees
        .iter()
        .any(|worktree| std::path::Path::new(&worktree.path) == paused_checkout.as_path())
    {
        return Err(refused(ConflictAgentRefusal::Unavailable));
    }
    let metadata = git_engine::repository_metadata(
        paused_checkout.to_str().ok_or_else(|| refused(ConflictAgentRefusal::Unavailable))?,
    )
    .map_err(|_| refused(ConflictAgentRefusal::Unavailable))?;
    let verified = VerifiedPausedConflict {
        operation,
        branch_name,
        worktree_alias: &pause.worktree_path,
        worktree_path: paused_checkout,
        worktree_pin,
        metadata,
    };
    verified.validate_alias()?;
    Ok(verified)
}

pub fn seal_paused_conflicts(
    operation: &StackOperation,
    branch_name: &str,
    conflicts: Vec<MergeConflict>,
) -> Result<ConflictAgentBundle> {
    let StackOperationState::Paused { pauses } = &operation.state else {
        return Err(refused(ConflictAgentRefusal::Unavailable));
    };
    let pause = pauses
        .iter()
        .find(|pause| {
            pause.branch_name == branch_name && pause.reason == StackPauseReason::Conflict
        })
        .ok_or_else(|| refused(ConflictAgentRefusal::Unavailable))?;
    git_engine::seal_conflict_agent_bundle(
        ConflictAgentNodeIdentity {
            stack_id: operation.stack_id.clone(),
            operation_id: operation.id.clone(),
            branch_name: branch_name.to_owned(),
        },
        &pause.conflicted_paths,
        conflicts,
    )
}

pub fn validate_conflict_agent_proposal(
    bundle: &ConflictAgentBundle,
    proposal: &ConflictAgentProposal,
) -> Result<()> {
    if bundle.node() != &proposal.node {
        return Err(refused(ConflictAgentRefusal::NodeMismatch));
    }
    if proposal.resolutions.is_empty() {
        return Err(refused(ConflictAgentRefusal::EmptyResolutions));
    }
    let allowed: BTreeSet<&str> = bundle.paths().iter().map(|entry| entry.path.as_str()).collect();
    let mut proposed = BTreeSet::new();
    if proposal.resolutions.iter().any(|resolution| {
        !allowed.contains(resolution.path.as_str()) || !proposed.insert(resolution.path.as_str())
    }) {
        return Err(refused(ConflictAgentRefusal::OutsideConflictSet));
    }
    git_engine::validate_conflict_resolutions(&proposal.resolutions)?;
    Ok(())
}

pub fn proposal_from_output(
    bundle: &ConflictAgentBundle,
    output: &str,
) -> Result<ConflictAgentProposal> {
    let mut candidate = None;
    let mut streamed = false;
    let mut completed = false;
    for line in output.lines().filter(|line| !line.trim().is_empty()) {
        let event: serde_json::Value =
            serde_json::from_str(line).map_err(|_| refused(ConflictAgentRefusal::InvalidBundle))?;
        if event.get("node").is_some() && event.get("resolutions").is_some() {
            candidate = Some(line.to_owned());
            continue;
        }
        streamed = true;
        if let Some((success, reply)) = agents::antigravity_reply(&event)
            .map_err(|_| refused(ConflictAgentRefusal::InvalidBundle))?
        {
            completed = success;
            candidate = Some(reply);
            continue;
        }
        match event.get("type").and_then(serde_json::Value::as_str) {
            Some("result") => {
                completed =
                    event.get("is_error").and_then(serde_json::Value::as_bool) == Some(false);
            }
            Some("turn.completed") => completed = true,
            Some("turn.failed" | "error") => completed = false,
            Some("assistant") => {
                let blocks = event
                    .get("message")
                    .and_then(|message| message.get("content"))
                    .and_then(serde_json::Value::as_array)
                    .ok_or_else(|| refused(ConflictAgentRefusal::InvalidBundle))?;
                for block in blocks {
                    if block.get("type").and_then(serde_json::Value::as_str) == Some("text") {
                        candidate = block
                            .get("text")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_owned);
                    }
                }
            }
            Some("item.completed") => {
                let item = event.get("item");
                if item.and_then(|item| item.get("type")).and_then(serde_json::Value::as_str)
                    == Some("agent_message")
                {
                    candidate = item
                        .and_then(|item| item.get("text"))
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned);
                }
            }
            _ => {}
        }
    }
    if streamed && !completed {
        return Err(refused(ConflictAgentRefusal::InvalidBundle));
    }
    let text = candidate.ok_or_else(|| refused(ConflictAgentRefusal::InvalidBundle))?;
    let proposal: ConflictAgentProposal =
        serde_json::from_str(&text).map_err(|_| refused(ConflictAgentRefusal::InvalidBundle))?;
    validate_conflict_agent_proposal(bundle, &proposal)?;
    Ok(proposal)
}

pub fn accept_conflict_agent_proposal(
    bundle: &ConflictAgentBundle,
    proposal: ConflictAgentProposal,
    accepted: bool,
) -> Result<Vec<ConflictResolution>> {
    validate_conflict_agent_proposal(bundle, &proposal)?;
    if !accepted {
        return Err(refused(ConflictAgentRefusal::AcceptanceRequired));
    }
    Ok(proposal.resolutions)
}

fn refused(reason: ConflictAgentRefusal) -> Error {
    Error::ConflictAgentRefused { reason }
}
