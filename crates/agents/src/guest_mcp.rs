use std::collections::BTreeSet;
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use sha2::{Digest, Sha256};
use shared_errors::{AgentToolingRejection, Error, Result};
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_tooling::{GitVaneTool, McpServerActivation, RunToolGrant, ToolApproval};
use shared_types::repository_configuration::{
    EffectiveConfiguration, MAX_MCP_EXECUTABLE_FILE_BYTES, McpServerDefinition, McpServerTransport,
    RepositoryResources,
};

use crate::RepositoryLeaseFence;
use crate::microvm::session::MicroVmSession;

const INSTALL_COMMAND: &[u8] = b"mcp-install:";
const INSTALLED_REPLY: &[u8] = b"mcp-installed:";
const REVOKE_COMMAND: &[u8] = b"mcp-revoke:";
const REVOKED_REPLY: &[u8] = b"mcp-revoked:";
const REPOSITORY_EXECUTABLE_PREFIX: &str = "./";
const FIXED_GUEST_EXECUTABLE_IDS: &[&str] = &["gitvane-mcp-server"];
const TOOL_REPOSITORY_STATUS: &str = "repository_status";
const TOOL_COMMIT_DIFF: &str = "commit_diff";
const TOOL_REVIEW_SUGGESTION_DRAFT: &str = "review_suggestion_draft";
const TOOL_COMMIT_PROPOSAL: &str = "commit_proposal";
const TOOL_CONFLICT_PROPOSAL: &str = "conflict_proposal";
const FILE_DIGEST_BUFFER_BYTES: usize = 8192;
const ELF_MAGIC: [u8; 4] = [0x7f, b'E', b'L', b'F'];

fn rejected(reason: AgentToolingRejection) -> Error {
    Error::AgentTooling { reason }
}

fn tool_name(tool: GitVaneTool) -> &'static str {
    match tool {
        GitVaneTool::RepositoryStatus => TOOL_REPOSITORY_STATUS,
        GitVaneTool::CommitDiff => TOOL_COMMIT_DIFF,
        GitVaneTool::ReviewSuggestionDraft => TOOL_REVIEW_SUGGESTION_DRAFT,
        GitVaneTool::CommitProposal => TOOL_COMMIT_PROPOSAL,
        GitVaneTool::ConflictProposal => TOOL_CONFLICT_PROPOSAL,
    }
}

fn repository_executable(definition: &McpServerDefinition) -> bool {
    definition.transport == McpServerTransport::GuestStdio
        && (definition.executable.starts_with(REPOSITORY_EXECUTABLE_PREFIX)
            || definition.executable.contains('/'))
}

pub struct GuestMcpLaunch {
    definition: McpServerDefinition,
    definition_digest: String,
    approved_tools: Vec<GitVaneTool>,
    resources: Option<RepositoryResources>,
    repository_file_sha256: Option<String>,
}

impl GuestMcpLaunch {
    pub fn definition(&self) -> &McpServerDefinition {
        &self.definition
    }

    pub fn definition_digest(&self) -> &str {
        &self.definition_digest
    }

    pub fn approved_tools(&self) -> &[GitVaneTool] {
        &self.approved_tools
    }

    pub fn resources(&self) -> Option<&RepositoryResources> {
        self.resources.as_ref()
    }

    pub fn repository_file_sha256(&self) -> Option<&str> {
        self.repository_file_sha256.as_deref()
    }
}

fn repository_file_sha256(resources: &mut RepositoryResources) -> Result<String> {
    let file = resources
        .executable
        .as_mut()
        .ok_or_else(|| rejected(AgentToolingRejection::ServerActivationRejected))?;
    let mut magic = [0_u8; ELF_MAGIC.len()];
    file.read_exact(&mut magic)
        .map_err(|_| rejected(AgentToolingRejection::ServerActivationRejected))?;
    if magic != ELF_MAGIC {
        return Err(rejected(AgentToolingRejection::ServerActivationRejected));
    }
    file.rewind().map_err(|_| rejected(AgentToolingRejection::ServerActivationRejected))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; FILE_DIGEST_BUFFER_BYTES];
    let mut count = 0usize;
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|_| rejected(AgentToolingRejection::ServerActivationRejected))?;
        if read == 0 {
            break;
        }
        count = count
            .checked_add(read)
            .ok_or_else(|| rejected(AgentToolingRejection::ServerActivationRejected))?;
        if count > MAX_MCP_EXECUTABLE_FILE_BYTES {
            return Err(rejected(AgentToolingRejection::ServerActivationRejected));
        }
        hasher.update(&buffer[..read]);
    }
    file.rewind().map_err(|_| rejected(AgentToolingRejection::ServerActivationRejected))?;
    Ok(format!("{:x}", hasher.finalize()))
}

pub trait GuestMcpVm: Send + Sync {
    fn launch(
        &self,
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
        repository_root: &Path,
        launch: &GuestMcpLaunch,
    ) -> Result<()>;
    fn revoke(
        &self,
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
        repository_root: &Path,
        server_id: &str,
    ) -> Result<()>;
}

pub struct GuestMcpRun {
    run_id: AgentRunId,
    fence: RepositoryLeaseFence,
    repository_identity: String,
    configuration_digest: String,
    repository_root: PathBuf,
    vm: Arc<dyn GuestMcpVm>,
    active: Mutex<BTreeSet<String>>,
}

impl GuestMcpRun {
    pub fn new(
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
        repository_identity: String,
        configuration_digest: String,
        repository_root: PathBuf,
        vm: Arc<dyn GuestMcpVm>,
    ) -> Result<Self> {
        ToolApproval::validate_lookup(&repository_identity, &configuration_digest)?;
        let metadata = std::fs::symlink_metadata(&repository_root)
            .map_err(|_| rejected(AgentToolingRejection::PathRejected))?;
        if !repository_root.is_absolute() || !metadata.is_dir() || metadata.is_symlink() {
            return Err(rejected(AgentToolingRejection::PathRejected));
        }
        Ok(Self {
            run_id,
            fence,
            repository_identity,
            configuration_digest,
            repository_root,
            vm,
            active: Mutex::new(BTreeSet::new()),
        })
    }

    pub fn run_id(&self) -> AgentRunId {
        self.run_id
    }

    pub fn repository_root(&self) -> &Path {
        &self.repository_root
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestMcpServer {
    id: String,
    transport: McpServerTransport,
    destination: Option<String>,
    approved_tools: Vec<GitVaneTool>,
}

impl GuestMcpServer {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn transport(&self) -> McpServerTransport {
        self.transport
    }

    pub fn approved_tools(&self) -> &[GitVaneTool] {
        &self.approved_tools
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestMcpConfig {
    servers: Vec<GuestMcpServer>,
}

impl GuestMcpConfig {
    pub fn servers(&self) -> &[GuestMcpServer] {
        &self.servers
    }

    pub fn permits_tool(&self, server_id: &str, tool: GitVaneTool) -> bool {
        self.servers
            .iter()
            .any(|server| server.id == server_id && server.approved_tools.contains(&tool))
    }

    pub fn permits_http_destination(&self, server_id: &str, destination: &str) -> bool {
        self.servers.iter().any(|server| {
            server.id == server_id && server.destination.as_deref() == Some(destination)
        })
    }
}

pub fn prepare_guest_servers(
    run: &GuestMcpRun,
    effective: &EffectiveConfiguration,
    activations: &[McpServerActivation],
    grant: &RunToolGrant,
) -> Result<GuestMcpConfig> {
    let effective: EffectiveConfiguration = serde_json::from_value(
        serde_json::to_value(effective)
            .map_err(|_| rejected(AgentToolingRejection::ServerActivationRejected))?,
    )
    .map_err(|_| rejected(AgentToolingRejection::ServerActivationRejected))?;
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| rejected(AgentToolingRejection::StaleGrant))?
        .as_millis();
    if grant.run_id() != run.run_id
        || grant.fence() != run.fence.get()
        || grant.configuration_digest() != run.configuration_digest
        || now_ms >= grant.expires_at_ms() as u128
    {
        return Err(rejected(AgentToolingRejection::StaleGrant));
    }
    let mut active =
        run.active.lock().map_err(|_| rejected(AgentToolingRejection::ServerLaunchRejected))?;
    if !active.is_empty() {
        return Err(rejected(AgentToolingRejection::ServerActivationRejected));
    }
    let mut prepared = Vec::new();
    let mut seen = BTreeSet::new();
    for activation in activations.iter().filter(|activation| activation.active()) {
        if activation.repository_identity() != run.repository_identity
            || !seen.insert(activation.server_id())
        {
            return Err(rejected(AgentToolingRejection::ServerActivationRejected));
        }
        let definition = effective
            .mcp_servers
            .iter()
            .find(|definition| definition.id == activation.server_id())
            .ok_or_else(|| rejected(AgentToolingRejection::ServerActivationRejected))?;
        definition
            .validate()
            .map_err(|_| rejected(AgentToolingRejection::ServerActivationRejected))?;
        if definition.transport == McpServerTransport::GuestStdio
            && !repository_executable(definition)
            && !FIXED_GUEST_EXECUTABLE_IDS.contains(&definition.executable.as_str())
        {
            return Err(rejected(AgentToolingRejection::ServerActivationRejected));
        }
        let digest = definition
            .definition_digest(&run.repository_root)
            .map_err(|_| rejected(AgentToolingRejection::ServerActivationRejected))?;
        if digest != activation.definition_digest() {
            return Err(rejected(AgentToolingRejection::ServerActivationRejected));
        }
        let mut resources = if repository_executable(definition) {
            Some(
                definition
                    .activated_resources(activation, &run.repository_identity, &run.repository_root)
                    .map_err(|_| rejected(AgentToolingRejection::ServerActivationRejected))?
                    .ok_or_else(|| rejected(AgentToolingRejection::ServerActivationRejected))?,
            )
        } else {
            None
        };
        let repository_file_sha256 = resources.as_mut().map(repository_file_sha256).transpose()?;
        let approved_tools: Vec<_> = grant
            .approved_tools()
            .iter()
            .copied()
            .filter(|tool| effective.mcp_policy.permits(&definition.id, tool_name(*tool)))
            .collect();
        if approved_tools.is_empty() {
            return Err(rejected(AgentToolingRejection::Denied));
        }
        let destination = match definition.transport {
            McpServerTransport::GuestStdio => None,
            McpServerTransport::GuestStreamableHttp => Some(definition.executable.clone()),
        };
        prepared.push((
            GuestMcpServer {
                id: definition.id.clone(),
                transport: definition.transport,
                destination,
                approved_tools: approved_tools.clone(),
            },
            GuestMcpLaunch {
                definition: definition.clone(),
                definition_digest: digest,
                approved_tools,
                resources,
                repository_file_sha256,
            },
        ));
    }
    let mut servers = Vec::with_capacity(prepared.len());
    for (server, launch) in &prepared {
        active.insert(server.id.clone());
        if let Err(error) = run.vm.launch(run.run_id, run.fence, &run.repository_root, launch) {
            revoke_active(run, &mut active)?;
            return Err(error);
        }
        servers.push(server.clone());
    }
    Ok(GuestMcpConfig { servers })
}

fn revoke_active(run: &GuestMcpRun, active: &mut BTreeSet<String>) -> Result<()> {
    let mut first_error = None;
    for server_id in active.iter().cloned().collect::<Vec<_>>() {
        match run.vm.revoke(run.run_id, run.fence, &run.repository_root, &server_id) {
            Ok(()) => {
                active.remove(&server_id);
            }
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
    }
    match first_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

pub fn stop_guest_servers(run: &GuestMcpRun) -> Result<()> {
    let mut active =
        run.active.lock().map_err(|_| rejected(AgentToolingRejection::ServerLaunchRejected))?;
    revoke_active(run, &mut active)
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum GuestLaunchTarget {
    FixedGuestId,
    RepositoryFile,
    ProxyUrl,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GuestInstall<'a> {
    server_id: &'a str,
    definition_digest: &'a str,
    repository_file_sha256: Option<&'a str>,
    transport: McpServerTransport,
    target: GuestLaunchTarget,
    executable: &'a str,
    args: &'a [String],
    env_refs: &'a [shared_types::repository_configuration::McpSecretReference],
    workdir: Option<&'a str>,
    approved_tools: Vec<&'static str>,
}

impl GuestMcpVm for MicroVmSession {
    fn launch(
        &self,
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
        repository_root: &Path,
        launch: &GuestMcpLaunch,
    ) -> Result<()> {
        let definition = &launch.definition;
        let target = match definition.transport {
            McpServerTransport::GuestStreamableHttp => GuestLaunchTarget::ProxyUrl,
            McpServerTransport::GuestStdio if launch.repository_file_sha256.is_some() => {
                GuestLaunchTarget::RepositoryFile
            }
            McpServerTransport::GuestStdio => GuestLaunchTarget::FixedGuestId,
        };
        let command = GuestInstall {
            server_id: &definition.id,
            definition_digest: &launch.definition_digest,
            repository_file_sha256: launch.repository_file_sha256(),
            transport: definition.transport,
            target,
            executable: &definition.executable,
            args: &definition.args,
            env_refs: &definition.env_refs,
            workdir: definition.workdir.as_deref(),
            approved_tools: launch.approved_tools.iter().copied().map(tool_name).collect(),
        };
        let encoded = serde_json::to_vec(&command)
            .map_err(|_| rejected(AgentToolingRejection::ServerLaunchRejected))?;
        let mut payload = INSTALL_COMMAND.to_vec();
        payload.extend_from_slice(&encoded);
        let mut reply = INSTALLED_REPLY.to_vec();
        reply.extend_from_slice(definition.id.as_bytes());
        reply.push(b':');
        reply.extend_from_slice(launch.definition_digest.as_bytes());
        self.exchange_guest_mcp_command(run_id, fence, repository_root, &payload, &reply)
    }

    fn revoke(
        &self,
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
        repository_root: &Path,
        server_id: &str,
    ) -> Result<()> {
        let mut payload = REVOKE_COMMAND.to_vec();
        payload.extend_from_slice(server_id.as_bytes());
        let mut reply = REVOKED_REPLY.to_vec();
        reply.extend_from_slice(server_id.as_bytes());
        self.exchange_guest_mcp_command(run_id, fence, repository_root, &payload, &reply)
    }
}
