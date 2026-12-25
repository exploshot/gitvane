use crate::agent_author::{ReviewRange, run_review_range};
use crate::agent_runs::validate_active_server_definitions;
use crate::automatic_review::automatic_review_tools;
use crate::blocking::run_blocking;
use crate::repository_lease_admin::{RepositoryLeaseState, inspect_live_run_repository_lease};
use crate::repository_scope::{
    RepositoryAdmission, RepositoryScope, repository_identity_from_directory,
};
use crate::tool_permissions::{
    ToolPermission, effective_configuration, host_grant, tool_permission,
};
use agents::RepositoryLeaseFence;
use git_engine::list_worktrees;
use sha2::{Digest, Sha256};
use shared_errors::{AgentToolingRejection, Error, Result};
use shared_types::agent_runtime::{AgentRunId, RunKind, RunState};
use shared_types::agent_tooling::{
    AgentRole, GitVaneTool, MAX_ROLE_TOOLS, McpServerActivation, McpServerDisplayDefinition,
    McpServerStatus, RoleToolTemplate, RunToolGrant, RunToolGrantPreview, SavedToolApproval,
    ToolApproval, ToolApprovalScope, ToolCallRecord, ToolDecision, ToolDecisionSource,
    ToolGrantPreviewDecision, ToolingConfigurationStatus,
};
use shared_types::repository_configuration::{EffectiveConfiguration, ResolutionContext};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::path::Path;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use store::{
    DurableGrantee, SqlStore, clear_tool_approvals, get_tool_approval_scope,
    list_server_activations, list_tool_approvals, list_tool_calls, load_authorized_repositories,
    matching_tool_approvals, put_tool_approval, revoke_tool_approvals, set_server_activation,
    set_tool_approval_policy_digest, set_tool_approval_scope,
};
use tokio::sync::Mutex;

pub const HOST_TOOL_SERVER: &str = "gitvane-mcp-server";
pub const RUN_TOOL_GRANT_LIFETIME_MS: i64 = 3_600_000;
const QUEUED_APPROVAL_FENCE: u64 = 1;
const REPOSITORY_PATHS_OPERATION: &str = "saved_tool_approval_repositories";
const REPOSITORY_UNREADABLE: &str = "a known repository cannot be read, its name is not shown";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TakeBack {
    One(String),
    Repository(String),
    All,
}

fn saved_approval_id(origin: &str, approval: &ToolApproval) -> Result<String> {
    let bytes = serde_json::to_vec(&(origin, approval))
        .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn rejected(reason: AgentToolingRejection) -> Error {
    Error::AgentTooling { reason }
}

fn role(kind: RunKind) -> Result<AgentRole> {
    match kind {
        RunKind::Author => Ok(AgentRole::Author),
        RunKind::Reviewer => Ok(AgentRole::Reviewer),
        RunKind::Conflict => Ok(AgentRole::Conflict),
        RunKind::LocalTask | RunKind::UserLayerBuild | RunKind::AccountSignIn => {
            Err(rejected(AgentToolingRejection::Denied))
        }
    }
}

fn digest(effective: &EffectiveConfiguration) -> Result<String> {
    let bytes = serde_json::to_vec(effective)
        .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
    let _: EffectiveConfiguration = serde_json::from_slice(&bytes)
        .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn now_ms() -> Result<i64> {
    crate::unix_millis::now().map_err(|_| rejected(AgentToolingRejection::StaleGrant))
}

pub struct ToolingContext {
    pub run_id: AgentRunId,
    pub fence: RepositoryLeaseFence,
    pub role: AgentRole,
    pub repository_identity: String,
    pub worktree_path: PathBuf,
    pub effective: EffectiveConfiguration,
    pub review_range: Option<ReviewRange>,
}

pub trait ToolingSource: Send + Sync {
    fn context(&self, run_id: AgentRunId) -> impl Future<Output = Result<ToolingContext>> + Send;
    fn approval_context(
        &self,
        run_id: AgentRunId,
        repository_path: &Path,
    ) -> impl Future<Output = Result<ToolingContext>> + Send;
    fn approval_scope(&self) -> impl Future<Output = Result<ToolApprovalScope>> + Send;
    fn put_approval(
        &self,
        repository_identity: &str,
        approval: &ToolApproval,
    ) -> impl Future<Output = Result<()>> + Send;
    fn matching_approvals(
        &self,
        run_id: AgentRunId,
        repository_identity: &str,
        configuration_digest: &str,
    ) -> impl Future<Output = Result<Vec<GitVaneTool>>> + Send;
    fn automatic_review_tools(
        &self,
        run_id: AgentRunId,
        effective: &EffectiveConfiguration,
    ) -> impl Future<Output = Result<Option<Vec<GitVaneTool>>>> + Send {
        let _ = (run_id, effective);
        async { Ok(None) }
    }
}

pub trait ToolConfigurationSource: Send + Sync {
    fn resolve<'a>(
        &'a self,
        admission: &'a RepositoryAdmission,
    ) -> Pin<Box<dyn Future<Output = Result<EffectiveConfiguration>> + Send + 'a>>;
}

pub struct StoreToolConfiguration {
    store: Arc<SqlStore>,
}

impl StoreToolConfiguration {
    pub fn new(store: Arc<SqlStore>) -> Self {
        Self { store }
    }
}

impl ToolConfigurationSource for StoreToolConfiguration {
    fn resolve<'a>(
        &'a self,
        admission: &'a RepositoryAdmission,
    ) -> Pin<Box<dyn Future<Output = Result<EffectiveConfiguration>> + Send + 'a>> {
        Box::pin(async move {
            let worktree_path = admission
                .canonical()
                .to_str()
                .ok_or_else(|| rejected(AgentToolingRejection::StaleGrant))?;
            let worktree = list_worktrees(worktree_path)
                .map_err(|_| rejected(AgentToolingRejection::StaleGrant))?
                .into_iter()
                .find(|worktree| worktree.path == worktree_path)
                .ok_or_else(|| rejected(AgentToolingRejection::StaleGrant))?;
            let worktree_identity = repository_identity_from_directory(admission.canonical())?;
            effective_configuration(
                &self.store,
                admission.common(),
                &ResolutionContext {
                    branch_name: worktree.branch_name,
                    worktree_identity: Some(worktree_identity.as_str().to_owned()),
                },
            )
            .await
        })
    }
}

pub struct WorkspaceToolingSource {
    scope: Arc<RepositoryScope>,
    store: Arc<SqlStore>,
    configuration: Arc<dyn ToolConfigurationSource>,
}

impl WorkspaceToolingSource {
    pub fn new(
        scope: Arc<RepositoryScope>,
        store: Arc<SqlStore>,
        configuration: Arc<dyn ToolConfigurationSource>,
    ) -> Self {
        Self { scope, store, configuration }
    }
}

impl ToolingSource for WorkspaceToolingSource {
    async fn approval_context(
        &self,
        run_id: AgentRunId,
        repository_path: &Path,
    ) -> Result<ToolingContext> {
        let record = self.store.get_agent_run(run_id).await?;
        if record.run.state != RunState::Queued {
            let context = self.context(run_id).await?;
            let source = record
                .source_worktree_path
                .as_deref()
                .ok_or_else(|| rejected(AgentToolingRejection::Denied))?;
            let canonical = repository_path
                .canonicalize()
                .map_err(|_| rejected(AgentToolingRejection::Denied))?;
            let recorded = Path::new(source)
                .canonicalize()
                .map_err(|_| rejected(AgentToolingRejection::Denied))?;
            if canonical != recorded {
                return Err(rejected(AgentToolingRejection::Denied));
            }
            return Ok(context);
        }
        let admission = self
            .scope
            .admit(repository_path)
            .map_err(|_| rejected(AgentToolingRejection::Denied))?;
        self.scope
            .validate_repository_admission(&admission)
            .map_err(|_| rejected(AgentToolingRejection::Denied))?;
        let source = record
            .source_worktree_path
            .as_deref()
            .ok_or_else(|| rejected(AgentToolingRejection::Denied))?;
        let recorded = Path::new(source)
            .canonicalize()
            .map_err(|_| rejected(AgentToolingRejection::Denied))?;
        if admission.canonical() != repository_path
            || admission.common() != Path::new(&record.run.repository_id)
            || recorded != admission.canonical()
        {
            return Err(rejected(AgentToolingRejection::Denied));
        }
        let repository_identity =
            repository_identity_from_directory(admission.common())?.as_str().to_owned();
        let effective = self.configuration.resolve(&admission).await?;
        Ok(ToolingContext {
            run_id,
            fence: RepositoryLeaseFence::new(QUEUED_APPROVAL_FENCE)
                .map_err(|_| rejected(AgentToolingRejection::StaleGrant))?,
            role: role(record.run.kind)?,
            repository_identity,
            worktree_path: admission.canonical().to_path_buf(),
            effective,
            review_range: run_review_range(record.run.kind, &record.task_ref)?,
        })
    }

    async fn context(&self, run_id: AgentRunId) -> Result<ToolingContext> {
        let record = self.store.get_agent_run(run_id).await?;
        if record.run.state != RunState::Running {
            return Err(rejected(AgentToolingRejection::StaleGrant));
        }
        let fence =
            record.lease_fence.ok_or_else(|| rejected(AgentToolingRejection::StaleGrant))?;
        let fence = RepositoryLeaseFence::new(fence)
            .map_err(|_| rejected(AgentToolingRejection::StaleGrant))?;
        let path = record
            .run
            .worktree_path
            .as_deref()
            .ok_or_else(|| rejected(AgentToolingRejection::StaleGrant))?;
        let admission = Arc::new(
            self.scope
                .admit(Path::new(path))
                .map_err(|_| rejected(AgentToolingRejection::StaleGrant))?,
        );
        self.scope
            .validate_repository_admission(&admission)
            .map_err(|_| rejected(AgentToolingRejection::StaleGrant))?;
        if admission.canonical() != Path::new(path)
            || admission.common() != Path::new(&record.run.repository_id)
        {
            return Err(rejected(AgentToolingRejection::StaleGrant));
        }
        let lease = inspect_live_run_repository_lease(
            Arc::clone(&self.scope),
            Arc::clone(&admission),
            run_id,
        )
        .map_err(|_| rejected(AgentToolingRejection::StaleGrant))?
        .ok_or_else(|| rejected(AgentToolingRejection::StaleGrant))?;
        let run_lease_path =
            admission.common().join(git_engine::AGENT_WORKTREE_DIRECTORY).join(run_id.to_hex());
        if lease.state != RepositoryLeaseState::Active
            || record.lease_id.as_deref() != Some(lease.lease_id.as_str())
            || record.owner_instance_id.as_deref() != Some(lease.owner.as_str())
            || lease.fence != fence.get()
            || lease.worktree_path != run_lease_path
        {
            return Err(rejected(AgentToolingRejection::StaleGrant));
        }
        let repository_identity =
            repository_identity_from_directory(admission.common())?.as_str().to_owned();
        let source_path = record
            .source_worktree_path
            .as_deref()
            .ok_or_else(|| rejected(AgentToolingRejection::StaleGrant))?;
        let source_admission = self
            .scope
            .admit(Path::new(source_path))
            .map_err(|_| rejected(AgentToolingRejection::StaleGrant))?;
        self.scope
            .validate_repository_admission(&source_admission)
            .map_err(|_| rejected(AgentToolingRejection::StaleGrant))?;
        if source_admission.canonical() != Path::new(source_path)
            || source_admission.common() != admission.common()
        {
            return Err(rejected(AgentToolingRejection::StaleGrant));
        }
        let effective = self.configuration.resolve(&source_admission).await?;
        Ok(ToolingContext {
            run_id,
            fence,
            role: role(record.run.kind)?,
            repository_identity,
            worktree_path: admission.canonical().to_path_buf(),
            effective,
            review_range: run_review_range(record.run.kind, &record.task_ref)?,
        })
    }

    async fn approval_scope(&self) -> Result<ToolApprovalScope> {
        get_tool_approval_scope(&self.store).await
    }

    async fn put_approval(&self, repository_identity: &str, approval: &ToolApproval) -> Result<()> {
        set_tool_approval_policy_digest(
            &self.store,
            repository_identity,
            approval.configuration_digest(),
        )
        .await?;
        put_tool_approval(&self.store, repository_identity, approval).await
    }

    async fn matching_approvals(
        &self,
        run_id: AgentRunId,
        repository_identity: &str,
        configuration_digest: &str,
    ) -> Result<Vec<GitVaneTool>> {
        matching_tool_approvals(&self.store, run_id, repository_identity, configuration_digest)
            .await
    }

    async fn automatic_review_tools(
        &self,
        run_id: AgentRunId,
        effective: &EffectiveConfiguration,
    ) -> Result<Option<Vec<GitVaneTool>>> {
        automatic_review_tools(&self.store, &self.store.get_agent_run(run_id).await?, effective)
    }
}

pub struct RunTooling<S> {
    source: S,
    grants: Mutex<HashMap<AgentRunId, IssuedGrant>>,
}

struct IssuedGrant {
    grant: RunToolGrant,
    role: AgentRole,
    repository_identity: String,
    effective: EffectiveConfiguration,
    configuration_digest: String,
}

impl<S: ToolingSource> RunTooling<S> {
    pub fn new(source: S) -> Self {
        Self { source, grants: Mutex::new(HashMap::new()) }
    }

    pub async fn register_launch_grant(
        &self,
        grant: RunToolGrant,
        role: AgentRole,
        repository_identity: String,
        effective: EffectiveConfiguration,
    ) -> Result<()> {
        let now = now_ms()?;
        let automatic = self.source.automatic_review_tools(grant.run_id(), &effective).await?;
        let permits = |tool: &GitVaneTool| match &automatic {
            Some(tools) => tools.contains(tool),
            None => effective.permits(HOST_TOOL_SERVER, tool.wire_name()),
        };
        if grant.expires_at_ms() <= now
            || grant
                .approved_tools()
                .iter()
                .any(|tool| !RoleToolTemplate::new(role).tools().contains(tool) || !permits(tool))
        {
            return Err(rejected(AgentToolingRejection::StaleGrant));
        }
        ToolApproval::validate_lookup(&repository_identity, grant.configuration_digest())?;
        let configuration_digest = digest(&effective)?;
        if configuration_digest != grant.configuration_digest() {
            return Err(rejected(AgentToolingRejection::StaleGrant));
        }
        let mut grants = self.grants.lock().await;
        grants.retain(|_, issued| issued.grant.expires_at_ms() > now);
        grants.insert(
            grant.run_id(),
            IssuedGrant { grant, role, repository_identity, effective, configuration_digest },
        );
        Ok(())
    }

    pub async fn context(&self, run_id: AgentRunId) -> Result<ToolingContext> {
        self.source.context(run_id).await
    }

    pub async fn approval_context(
        &self,
        run_id: AgentRunId,
        repository_path: &Path,
    ) -> Result<ToolingContext> {
        self.source.approval_context(run_id, repository_path).await
    }

    pub async fn preview_run_tool_grant(&self, run_id: AgentRunId) -> Result<RunToolGrantPreview> {
        let context = self.source.context(run_id).await?;
        self.preview_with_context(context, run_id).await
    }

    pub async fn preview_with_context(
        &self,
        context: ToolingContext,
        run_id: AgentRunId,
    ) -> Result<RunToolGrantPreview> {
        if context.run_id != run_id {
            return Err(rejected(AgentToolingRejection::StaleGrant));
        }
        let template = RoleToolTemplate::new(context.role);
        let decisions = template
            .tools()
            .iter()
            .copied()
            .map(|tool| ToolGrantPreviewDecision {
                tool,
                decision: if context.effective.permits(HOST_TOOL_SERVER, tool.wire_name()) {
                    ToolDecision::Allowed
                } else {
                    ToolDecision::Denied { source: ToolDecisionSource::RepositoryPolicy }
                },
            })
            .collect();
        RunToolGrantPreview::new(
            run_id,
            context.fence.get(),
            template,
            decisions,
            HOST_TOOL_SERVER.to_owned(),
            digest(&context.effective)?,
        )
    }

    pub async fn approve_run_tool_grant(
        &self,
        run_id: AgentRunId,
        tools: &[GitVaneTool],
    ) -> Result<RunToolGrant> {
        let context = self.source.context(run_id).await?;
        self.approve_with_context(context, run_id, tools).await
    }

    pub async fn approve_with_context(
        &self,
        context: ToolingContext,
        run_id: AgentRunId,
        tools: &[GitVaneTool],
    ) -> Result<RunToolGrant> {
        if tools.len() > MAX_ROLE_TOOLS
            || tools.iter().enumerate().any(|(index, tool)| tools[..index].contains(tool))
        {
            return Err(rejected(AgentToolingRejection::Denied));
        }
        if context.run_id != run_id {
            return Err(rejected(AgentToolingRejection::StaleGrant));
        }
        if self.source.automatic_review_tools(run_id, &context.effective).await?.is_some() {
            return Err(rejected(AgentToolingRejection::Denied));
        }
        let template = RoleToolTemplate::new(context.role);
        if tools.iter().any(|tool| {
            !template.tools().contains(tool)
                || !context.effective.permits(HOST_TOOL_SERVER, tool.wire_name())
        }) {
            return Err(rejected(AgentToolingRejection::Denied));
        }
        let approved: Vec<_> =
            template.tools().iter().copied().filter(|tool| tools.contains(tool)).collect();
        let configuration_digest = digest(&context.effective)?;
        ToolApproval::validate_lookup(&context.repository_identity, &configuration_digest)?;
        let scope = self.source.approval_scope().await?;
        for tool in &approved {
            let (approval_run, approval_repository) = match scope {
                ToolApprovalScope::PerRun => {
                    (Some(run_id), Some(context.repository_identity.clone()))
                }
                ToolApprovalScope::PerRepository => {
                    (None, Some(context.repository_identity.clone()))
                }
                ToolApprovalScope::Global => (None, None),
            };
            let approval = ToolApproval::new(
                scope,
                approval_run,
                approval_repository,
                configuration_digest.clone(),
                *tool,
            )?;
            self.source.put_approval(&context.repository_identity, &approval).await?;
        }
        let issued_at_ms = now_ms()?;
        let expires_at_ms = issued_at_ms
            .checked_add(RUN_TOOL_GRANT_LIFETIME_MS)
            .ok_or_else(|| rejected(AgentToolingRejection::StaleGrant))?;
        let grant = RunToolGrant::new(
            run_id,
            context.fence.get(),
            configuration_digest,
            approved,
            expires_at_ms,
        )?;
        let grant = host_grant(&grant, context.role, &context.effective)?;
        let mut grants = self.grants.lock().await;
        grants.retain(|_, issued| issued.grant.expires_at_ms() > issued_at_ms);
        grants.insert(
            run_id,
            IssuedGrant {
                grant: grant.clone(),
                role: context.role,
                repository_identity: context.repository_identity,
                effective: context.effective,
                configuration_digest: grant.configuration_digest().to_owned(),
            },
        );
        Ok(grant)
    }

    pub async fn authorize_tool_name(
        &self,
        grant: &RunToolGrant,
        fence: RepositoryLeaseFence,
        effective: &EffectiveConfiguration,
        tool: GitVaneTool,
        now_ms: i64,
    ) -> Result<ToolDecision> {
        let context = self.source.context(grant.run_id()).await?;
        let (issued_valid, policy_permits) = {
            let issued = self.grants.lock().await;
            match issued.get(&grant.run_id()) {
                Some(stored) => (
                    &stored.grant == grant
                        && stored.role == context.role
                        && stored.repository_identity == context.repository_identity
                        && stored.configuration_digest == grant.configuration_digest(),
                    stored.effective.permits(HOST_TOOL_SERVER, tool.wire_name()),
                ),
                None => (false, false),
            }
        };
        if context.run_id != grant.run_id()
            || !issued_valid
            || context.fence != fence
            || grant.fence() != fence.get()
            || now_ms <= 0
            || now_ms >= grant.expires_at_ms()
            || grant.configuration_digest() != digest(&context.effective)?
            || grant.configuration_digest() != digest(effective)?
        {
            return Ok(ToolDecision::Denied { source: ToolDecisionSource::RunFence });
        }
        if !RoleToolTemplate::new(context.role).tools().contains(&tool) {
            return Ok(ToolDecision::Denied { source: ToolDecisionSource::Role });
        }
        if let Some(tools) =
            self.source.automatic_review_tools(grant.run_id(), &context.effective).await?
        {
            return Ok(if tools.contains(&tool) && grant.approved_tools().contains(&tool) {
                ToolDecision::Allowed
            } else {
                ToolDecision::Denied { source: ToolDecisionSource::RepositoryPolicy }
            });
        }
        if !policy_permits {
            return Ok(ToolDecision::Denied { source: ToolDecisionSource::RepositoryPolicy });
        }
        let approved = tool_permission(&context.effective, tool) == ToolPermission::Allowed
            || self
                .source
                .matching_approvals(
                    grant.run_id(),
                    &context.repository_identity,
                    grant.configuration_digest(),
                )
                .await?
                .contains(&tool);
        if !grant.approved_tools().contains(&tool) || !approved {
            return Ok(ToolDecision::Denied { source: ToolDecisionSource::UserApproval });
        }
        let live_context = self.source.context(grant.run_id()).await?;
        if live_context.run_id != context.run_id
            || live_context.fence != context.fence
            || live_context.role != context.role
            || live_context.repository_identity != context.repository_identity
            || digest(&live_context.effective)? != grant.configuration_digest()
        {
            return Err(rejected(AgentToolingRejection::StaleGrant));
        }
        Ok(ToolDecision::Allowed)
    }

    pub async fn authorize_run_grant(&self, grant: &RunToolGrant, now_ms: i64) -> Result<bool> {
        if now_ms <= 0 || now_ms >= grant.expires_at_ms() {
            return Ok(false);
        }
        let context = self.source.context(grant.run_id()).await?;
        let issued = self.grants.lock().await;
        let matches = issued.get(&grant.run_id()).is_some_and(|stored| {
            stored.grant == *grant
                && stored.role == context.role
                && stored.repository_identity == context.repository_identity
                && stored.configuration_digest == grant.configuration_digest()
        });
        Ok(matches
            && context.fence.get() == grant.fence()
            && digest(&context.effective)? == grant.configuration_digest())
    }
}

pub struct AgentToolingService<S> {
    scope: Arc<RepositoryScope>,
    store: Arc<SqlStore>,
    tooling: Arc<RunTooling<S>>,
}

impl<S: ToolingSource> AgentToolingService<S> {
    pub fn new(scope: Arc<RepositoryScope>, store: Arc<SqlStore>, source: S) -> Self {
        Self { scope, store, tooling: Arc::new(RunTooling::new(source)) }
    }

    pub fn tooling(&self) -> Arc<RunTooling<S>> {
        Arc::clone(&self.tooling)
    }

    fn admit_path(&self, repository_path: &str) -> Result<RepositoryAdmission> {
        self.scope.require_granted_repository_path(Path::new(repository_path))?;
        self.scope.admit(Path::new(repository_path))
    }

    pub async fn get_tooling_configuration_status(
        &self,
        repository_path: &str,
        run_id: Option<AgentRunId>,
    ) -> Result<ToolingConfigurationStatus> {
        let admission = self.admit_path(repository_path)?;
        let identity = repository_identity_from_directory(admission.common())
            .map_err(|_| rejected(AgentToolingRejection::Denied))?;
        let configuration = match run_id {
            Some(run_id) => self.admit_run_path(repository_path, run_id).await?.effective,
            None => {
                StoreToolConfiguration::new(Arc::clone(&self.store)).resolve(&admission).await?
            }
        };
        let activations = list_server_activations(&self.store, identity.as_str()).await?;
        let mut servers = Vec::with_capacity(configuration.mcp_servers.len() + activations.len());
        for definition in &configuration.mcp_servers {
            let effective_digest = definition
                .definition_digest(admission.canonical())
                .map_err(|_| rejected(AgentToolingRejection::ServerActivationRejected))?;
            let activation =
                activations.iter().find(|row| row.server_id() == definition.id).cloned();
            servers.push(McpServerStatus {
                server_id: definition.id.clone(),
                effective_digest,
                definition: Some(McpServerDisplayDefinition::from(definition)),
                activation,
            });
        }
        for activation in &activations {
            if configuration
                .mcp_servers
                .iter()
                .all(|definition| definition.id != activation.server_id())
            {
                servers.push(McpServerStatus {
                    server_id: activation.server_id().to_owned(),
                    effective_digest: activation.definition_digest().to_owned(),
                    definition: None,
                    activation: Some(activation.clone()),
                });
            }
        }
        let approval_scope = get_tool_approval_scope(&self.store).await?;
        let approved_tools = match run_id {
            Some(run_id) => Some(
                matching_tool_approvals(
                    &self.store,
                    run_id,
                    identity.as_str(),
                    &digest(&configuration)?,
                )
                .await?,
            ),
            None => None,
        };
        Ok(ToolingConfigurationStatus { servers, approval_scope, approved_tools })
    }

    async fn admit_run_path(
        &self,
        repository_path: &str,
        run_id: AgentRunId,
    ) -> Result<ToolingContext> {
        let admission = self.admit_path(repository_path)?;
        let context = self.tooling.approval_context(run_id, admission.canonical()).await?;
        let identity = repository_identity_from_directory(admission.common())
            .map_err(|_| rejected(AgentToolingRejection::Denied))?;
        if identity.as_str() != context.repository_identity {
            return Err(rejected(AgentToolingRejection::Denied));
        }
        Ok(context)
    }

    async fn admit_recorded_run_path(
        &self,
        repository_path: &str,
        run_id: AgentRunId,
    ) -> Result<()> {
        let admission = self.admit_path(repository_path)?;
        let record = self
            .store
            .get_agent_run(run_id)
            .await
            .map_err(|_| rejected(AgentToolingRejection::Denied))?;
        if admission.common() != Path::new(&record.run.repository_id) {
            return Err(rejected(AgentToolingRejection::Denied));
        }
        let source = record
            .source_worktree_path
            .as_deref()
            .ok_or_else(|| rejected(AgentToolingRejection::Denied))?;
        let recorded = Path::new(source)
            .canonicalize()
            .map_err(|_| rejected(AgentToolingRejection::Denied))?;
        if admission.canonical() != recorded {
            return Err(rejected(AgentToolingRejection::Denied));
        }
        Ok(())
    }

    pub async fn preview_run_tool_grant(
        &self,
        repository_path: &str,
        run_id: AgentRunId,
    ) -> Result<RunToolGrantPreview> {
        let context = self.admit_run_path(repository_path, run_id).await?;
        self.tooling.preview_with_context(context, run_id).await
    }

    pub async fn approve_run_tool_grant(
        &self,
        repository_path: &str,
        run_id: AgentRunId,
        tools: &[GitVaneTool],
    ) -> Result<RunToolGrant> {
        let context = self.admit_run_path(repository_path, run_id).await?;
        if !tools.is_empty() {
            let activations =
                list_server_activations(&self.store, &context.repository_identity).await?;
            if !activations.iter().any(McpServerActivation::active) {
                return Err(rejected(AgentToolingRejection::ServerActivationRejected));
            }
            validate_active_server_definitions(
                &context.effective,
                &activations,
                &context.worktree_path,
            )?;
        }
        self.tooling.approve_with_context(context, run_id, tools).await
    }

    pub async fn list_run_tool_calls(
        &self,
        repository_path: &str,
        run_id: AgentRunId,
    ) -> Result<Vec<ToolCallRecord>> {
        self.admit_recorded_run_path(repository_path, run_id).await?;
        list_tool_calls(&self.store, &run_id).await
    }

    pub async fn set_mcp_server_activation(
        &self,
        repository_path: &str,
        server_id: String,
        definition_digest: String,
        active: bool,
    ) -> Result<McpServerActivation> {
        let admission = self.admit_path(repository_path)?;
        let identity = repository_identity_from_directory(admission.common())
            .map_err(|_| rejected(AgentToolingRejection::Denied))?;
        let activation = McpServerActivation::new(
            identity.as_str().to_owned(),
            server_id,
            definition_digest,
            active,
            now_ms()?,
        )
        .map_err(|_| rejected(AgentToolingRejection::ServerActivationRejected))?;
        let configuration_source = StoreToolConfiguration::new(Arc::clone(&self.store));
        let configuration = configuration_source.resolve(&admission).await?;
        if active {
            let definition = configuration
                .mcp_servers
                .iter()
                .find(|definition| definition.id == activation.server_id())
                .ok_or_else(|| rejected(AgentToolingRejection::ServerActivationRejected))?;
            let expected_digest = definition
                .definition_digest(admission.canonical())
                .map_err(|_| rejected(AgentToolingRejection::ServerActivationRejected))?;
            if activation.definition_digest() != expected_digest {
                return Err(rejected(AgentToolingRejection::ServerActivationRejected));
            }
        } else {
            let activations = list_server_activations(&self.store, identity.as_str()).await?;
            if !activations.iter().any(|stored| {
                stored.server_id() == activation.server_id()
                    && stored.definition_digest() == activation.definition_digest()
            }) {
                return Err(rejected(AgentToolingRejection::ServerActivationRejected));
            }
        }
        set_server_activation(&self.store, &activation).await?;
        Ok(activation)
    }

    pub async fn get_tool_approval_scope(&self) -> Result<ToolApprovalScope> {
        get_tool_approval_scope(&self.store).await
    }

    pub async fn set_tool_approval_scope(
        &self,
        scope: ToolApprovalScope,
    ) -> Result<ToolApprovalScope> {
        set_tool_approval_scope(&self.store, scope).await?;
        get_tool_approval_scope(&self.store).await
    }

    async fn repository_paths(&self, wanted: HashSet<String>) -> Result<HashMap<String, String>> {
        let (scope, store) = (Arc::clone(&self.scope), Arc::clone(&self.store));
        run_blocking(REPOSITORY_PATHS_OPERATION, move || {
            let mut paths = scope
                .list()?
                .into_iter()
                .map(|(_, entry)| entry.canonical.display().to_string())
                .collect::<BTreeSet<_>>();
            for grantee in [DurableGrantee::Gui, DurableGrantee::Cli] {
                let load = load_authorized_repositories(&store, grantee)?;
                paths.extend(load.grants.into_iter().map(|grant| grant.canonical_path));
            }
            let mut known = HashMap::new();
            for path in paths {
                if known.len() == wanted.len() {
                    break;
                }
                let identity = git_engine::repository_metadata(&path)
                    .and_then(|metadata| repository_identity_from_directory(metadata.common()));
                match identity {
                    Ok(identity) if wanted.contains(identity.as_str()) => {
                        known.entry(identity.as_str().to_owned()).or_insert(path);
                    }
                    Ok(_) => {}
                    Err(error) => tracing::debug!(%error, path, "{REPOSITORY_UNREADABLE}"),
                }
            }
            Ok(known)
        })
        .await
    }

    pub async fn list_saved_tool_approvals(&self) -> Result<Vec<SavedToolApproval>> {
        let stored = list_tool_approvals(&self.store).await?;
        let known = self
            .repository_paths(stored.iter().map(|(origin, _, _)| origin.clone()).collect())
            .await?;
        stored
            .into_iter()
            .map(|(origin_repository_identity, approval, saved_at_seconds)| {
                Ok(SavedToolApproval {
                    saved_at_seconds,
                    id: saved_approval_id(&origin_repository_identity, &approval)?,
                    repository_path: known.get(&origin_repository_identity).cloned(),
                    origin_repository_identity,
                    approval,
                })
            })
            .collect()
    }

    pub async fn take_back_tool_approvals(&self, selection: TakeBack) -> Result<usize> {
        let chosen = match selection {
            TakeBack::One(id) => {
                let mut chosen = None;
                for (origin, approval, _) in list_tool_approvals(&self.store).await? {
                    if saved_approval_id(&origin, &approval)? == id {
                        chosen = Some(approval);
                        break;
                    }
                }
                vec![chosen.ok_or_else(|| rejected(AgentToolingRejection::StaleGrant))?]
            }
            TakeBack::Repository(path) => {
                let identity =
                    repository_identity_from_directory(self.admit_path(&path)?.common())?;
                list_tool_approvals(&self.store)
                    .await?
                    .into_iter()
                    .filter(|(origin, _, _)| origin == identity.as_str())
                    .map(|(_, approval, _)| approval)
                    .collect()
            }
            TakeBack::All => return clear_tool_approvals(&self.store).await,
        };
        revoke_tool_approvals(&self.store, chosen).await
    }
}
