use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::sync::{Arc, Mutex};

use agents::RepositoryLeaseFence;
use agents::guest_mcp::{
    GuestMcpLaunch, GuestMcpRun, GuestMcpVm, effective_configuration_digest, prepare_guest_servers,
    stop_guest_servers,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use shared_errors::{AgentToolingRejection, Error, Result};
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_tooling::{GitVaneTool, McpServerActivation, RunToolGrant};
use shared_types::repository_configuration::{
    EffectiveConfiguration, McpDecision, McpPolicy, McpPolicyEntry, McpServerDefinition,
    McpServerTransport, REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
};
use tempfile::TempDir;

const RUN_SEED: u8 = 31;
const RUN_ID_BYTES: usize = 16;
const FENCE: u64 = 17;
const STALE_FENCE: u64 = FENCE + 1;
const REPOSITORY_ID: &str = "repository-1";
const SERVER_ID: &str = "repository-mcp";
const SERVER_PATH: &str = "tools/server";
const FIXED_GUEST_EXECUTABLE: &str = "gitvane-mcp-server";
const UNAPPROVED_EXECUTABLE: &str = "sh";
const HTTP_URL: &str = "http://127.0.0.1:4317/approved";
const OTHER_HTTP_URL: &str = "http://127.0.0.1:4317/other";
const TOOL_NAME: &str = "repository_status";
const OTHER_TOOL_NAME: &str = "commit_diff";
const EXECUTABLE_MODE: u32 = 0o700;
const EXPIRATION: i64 = i64::MAX;
const ACTIVATION_TIME: i64 = 1;
const EXPECTED_LAUNCHES: usize = 1;
const EXPECTED_REVOKES: usize = 1;
const EXECUTABLE_BYTES: &[u8] = b"\x7fELFguest executable bytes";
const REPLACEMENT_BYTES: &[u8] = b"\x7fELFreplacement executable bytes";

#[derive(Default)]
struct FakeVm {
    launches: Mutex<Vec<String>>,
    active: Mutex<BTreeSet<String>>,
    revokes: Mutex<Vec<String>>,
    destinations: Mutex<Vec<(String, String)>>,
    received_files: Mutex<Vec<(String, Vec<u8>)>>,
    replace_file_on_launch: Mutex<bool>,
}

impl FakeVm {
    fn launch_count(&self) -> usize {
        self.launches.lock().expect("launch log").len()
    }

    fn revoke_count(&self) -> usize {
        self.revokes.lock().expect("revoke log").len()
    }

    fn request_http(&self, server_id: &str, destination: &str) -> Result<()> {
        let permitted = self
            .destinations
            .lock()
            .expect("destinations")
            .iter()
            .any(|(id, url)| id == server_id && url == destination);
        if !permitted || !self.active.lock().expect("active").contains(server_id) {
            return Err(Error::AgentTooling { reason: AgentToolingRejection::Denied });
        }
        Ok(())
    }

    fn is_active(&self, server_id: &str) -> bool {
        self.active.lock().expect("active").contains(server_id)
    }
}

impl GuestMcpVm for FakeVm {
    fn launch(
        &self,
        _run_id: AgentRunId,
        _fence: RepositoryLeaseFence,
        repository_root: &Path,
        launch: &GuestMcpLaunch,
    ) -> Result<()> {
        if launch.approved_tools().is_empty() {
            return Err(Error::AgentTooling { reason: AgentToolingRejection::Denied });
        }
        if launch.definition().transport == McpServerTransport::GuestStdio
            && launch.definition().executable.contains('/')
            && (launch.resources().and_then(|resources| resources.executable.as_ref()).is_none()
                || launch.repository_file_sha256().is_none())
        {
            return Err(Error::AgentTooling {
                reason: AgentToolingRejection::ServerActivationRejected,
            });
        }
        if *self.replace_file_on_launch.lock().expect("replacement flag") {
            fs::write(repository_root.join(SERVER_PATH), REPLACEMENT_BYTES)
                .expect("replace executable after validation");
        }
        if let Some(expected_digest) = launch.repository_file_sha256() {
            let bytes = launch.repository_file_bytes().ok_or(Error::AgentTooling {
                reason: AgentToolingRejection::ServerLaunchRejected,
            })?;
            if format!("{:x}", Sha256::digest(bytes)) != expected_digest {
                return Err(Error::AgentTooling {
                    reason: AgentToolingRejection::ServerLaunchRejected,
                });
            }
            self.received_files
                .lock()
                .expect("received files")
                .push((expected_digest.to_owned(), bytes.to_vec()));
        }
        if launch.definition().transport == McpServerTransport::GuestStreamableHttp
            && launch.http_destination() != Some(launch.definition().executable.as_str())
        {
            return Err(Error::AgentTooling { reason: AgentToolingRejection::Denied });
        }
        self.launches.lock().expect("launch log").push(launch.definition().id.clone());
        self.active.lock().expect("active").insert(launch.definition().id.clone());
        if launch.definition().transport == McpServerTransport::GuestStreamableHttp {
            self.destinations
                .lock()
                .expect("destinations")
                .push((launch.definition().id.clone(), launch.definition().executable.clone()));
        }
        Ok(())
    }

    fn revoke(
        &self,
        _run_id: AgentRunId,
        _fence: RepositoryLeaseFence,
        _repository_root: &Path,
        server_id: &str,
    ) -> Result<()> {
        self.active.lock().expect("active").remove(server_id);
        self.revokes.lock().expect("revoke log").push(server_id.to_owned());
        Ok(())
    }
}

struct Fixture {
    repository: TempDir,
    vm: Arc<FakeVm>,
    run: GuestMcpRun,
    grant: RunToolGrant,
}

impl Fixture {
    fn new() -> Self {
        Self::with_effective(&effective(repository_server(), TOOL_NAME))
    }

    fn with_effective(configuration: &EffectiveConfiguration) -> Self {
        let repository = tempfile::tempdir().expect("repository fixture");
        fs::create_dir(repository.path().join("tools")).expect("tools directory");
        write_executable(&repository.path().join(SERVER_PATH));
        let vm = Arc::new(FakeVm::default());
        let run_id = AgentRunId::from_bytes([RUN_SEED; RUN_ID_BYTES]);
        let digest = effective_configuration_digest(configuration).expect("effective digest");
        let vm_boundary: Arc<dyn GuestMcpVm> = vm.clone();
        let run = GuestMcpRun::new(
            run_id,
            RepositoryLeaseFence::new(FENCE).expect("fence"),
            REPOSITORY_ID.to_owned(),
            digest.clone(),
            repository.path().to_path_buf(),
            vm_boundary,
        )
        .expect("guest run");
        let grant = RunToolGrant::new(
            run_id,
            FENCE,
            digest,
            vec![GitVaneTool::RepositoryStatus],
            EXPIRATION,
        )
        .expect("grant");
        Self { repository, vm, run, grant }
    }

    fn activation(&self, definition: &McpServerDefinition) -> McpServerActivation {
        let digest = definition.definition_digest(self.repository.path()).expect("digest");
        serde_json::from_value(json!({
            "repositoryIdentity": REPOSITORY_ID,
            "serverId": definition.id.as_str(),
            "definitionDigest": digest,
            "active": true,
            "updatedAtMs": ACTIVATION_TIME
        }))
        .expect("activation")
    }
}

fn write_executable(path: &Path) {
    fs::write(path, EXECUTABLE_BYTES).expect("write executable");
    fs::set_permissions(path, fs::Permissions::from_mode(EXECUTABLE_MODE))
        .expect("mark executable");
}

fn repository_server() -> McpServerDefinition {
    McpServerDefinition {
        id: SERVER_ID.to_owned(),
        transport: McpServerTransport::GuestStdio,
        executable: SERVER_PATH.to_owned(),
        args: Vec::new(),
        env_refs: Vec::new(),
        workdir: None,
    }
}

fn effective(definition: McpServerDefinition, tool: &str) -> EffectiveConfiguration {
    EffectiveConfiguration {
        schema_version: REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
        applied_scopes: Vec::new(),
        rules: Vec::new(),
        skills: Vec::new(),
        mcp_policy: McpPolicy {
            default_decision: McpDecision::Deny,
            entries: vec![McpPolicyEntry {
                server: definition.id.clone(),
                tool: tool.to_owned(),
                decision: McpDecision::Allow,
            }],
        },
        mcp_servers: vec![definition],
    }
}

#[test]
fn opening_repository_has_zero_guest_server_launches() {
    let fixture = Fixture::new();
    let definition = repository_server();
    let _activation = fixture.activation(&definition);
    git2::Repository::init(fixture.repository.path()).expect("initialize repository fixture");
    let opened = git_engine::discover_repository_root(fixture.repository.path(), false)
        .expect("open repository through git engine");
    assert!(opened.is_dir());
    assert_eq!(fixture.vm.launch_count(), 0);
    assert!(!fixture.vm.is_active(SERVER_ID));
}

#[test]
fn unopened_and_changed_definitions_never_launch() {
    let fixture = Fixture::new();
    let definition = repository_server();
    let activation = fixture.activation(&definition);
    let unopened = effective(
        McpServerDefinition { id: "other-server".to_owned(), ..definition.clone() },
        TOOL_NAME,
    );
    assert!(
        prepare_guest_servers(
            &fixture.run,
            &unopened,
            std::slice::from_ref(&activation),
            &fixture.grant,
        )
        .is_err()
    );
    let mut changed = definition;
    changed.args.push("--changed".to_owned());
    assert!(
        prepare_guest_servers(
            &fixture.run,
            &effective(changed, TOOL_NAME),
            &[activation],
            &fixture.grant
        )
        .is_err()
    );
    assert_eq!(fixture.vm.launch_count(), 0);
}

#[test]
fn grant_for_other_effective_configuration_cannot_launch() {
    let fixture = Fixture::new();
    let definition = repository_server();
    let activation = fixture.activation(&definition);
    let mut changed = effective(definition, TOOL_NAME);
    changed.mcp_policy.entries[0].decision = McpDecision::Deny;
    assert!(matches!(
        prepare_guest_servers(&fixture.run, &changed, &[activation], &fixture.grant),
        Err(Error::AgentTooling { reason: AgentToolingRejection::StaleGrant })
    ));
    assert_eq!(fixture.vm.launch_count(), 0);
}

#[test]
fn symlink_executable_and_directory_are_refused_before_launch() {
    let cases = ["file", "directory"];
    assert_eq!(cases.into_iter().collect::<BTreeSet<_>>(), BTreeSet::from(["directory", "file"]));
    for case in cases {
        let fixture = Fixture::new();
        let definition = repository_server();
        let activation = fixture.activation(&definition);
        let outside = tempfile::tempdir().expect("outside fixture");
        write_executable(&outside.path().join("server"));
        match case {
            "file" => {
                fs::remove_file(fixture.repository.path().join(SERVER_PATH)).expect("remove file");
                symlink(outside.path().join("server"), fixture.repository.path().join(SERVER_PATH))
                    .expect("symlink executable");
            }
            "directory" => {
                fs::remove_dir_all(fixture.repository.path().join("tools"))
                    .expect("remove directory");
                symlink(outside.path(), fixture.repository.path().join("tools"))
                    .expect("symlink directory");
            }
            _ => unreachable!(),
        }
        assert!(
            prepare_guest_servers(
                &fixture.run,
                &effective(definition, TOOL_NAME),
                &[activation],
                &fixture.grant,
            )
            .is_err()
        );
        assert_eq!(fixture.vm.launch_count(), 0);
    }
}

#[test]
fn disallowed_tools_cannot_admit_server() {
    let definition = repository_server();
    let fixture = Fixture::with_effective(&effective(definition.clone(), OTHER_TOOL_NAME));
    let activation = fixture.activation(&definition);
    assert!(
        prepare_guest_servers(
            &fixture.run,
            &effective(definition, OTHER_TOOL_NAME),
            &[activation],
            &fixture.grant,
        )
        .is_err()
    );
    assert_eq!(fixture.vm.launch_count(), 0);
}

#[test]
fn changed_repository_file_cannot_launch() {
    let fixture = Fixture::new();
    let definition = repository_server();
    let activation = fixture.activation(&definition);
    write_executable(&fixture.repository.path().join(SERVER_PATH));
    fs::write(fixture.repository.path().join(SERVER_PATH), b"changed bytes")
        .expect("change executable");
    assert!(
        prepare_guest_servers(
            &fixture.run,
            &effective(definition, TOOL_NAME),
            &[activation],
            &fixture.grant,
        )
        .is_err()
    );
    assert_eq!(fixture.vm.launch_count(), 0);
}

#[test]
fn shell_script_repository_executable_cannot_launch() {
    let fixture = Fixture::new();
    let definition = repository_server();
    fs::write(fixture.repository.path().join(SERVER_PATH), b"#!/bin/sh\nexit 0\n")
        .expect("script fixture");
    let activation = fixture.activation(&definition);
    assert!(
        prepare_guest_servers(
            &fixture.run,
            &effective(definition, TOOL_NAME),
            &[activation],
            &fixture.grant,
        )
        .is_err()
    );
    assert_eq!(fixture.vm.launch_count(), 0);
}

#[test]
fn activated_repository_file_launches_with_retained_descriptor_and_digest() {
    let fixture = Fixture::new();
    let definition = repository_server();
    let activation = fixture.activation(&definition);
    let config = prepare_guest_servers(
        &fixture.run,
        &effective(definition, TOOL_NAME),
        &[activation],
        &fixture.grant,
    )
    .expect("repository file launch");
    assert_eq!(config.servers().len(), EXPECTED_LAUNCHES);
    assert_eq!(fixture.vm.launch_count(), EXPECTED_LAUNCHES);
    assert!(fixture.vm.is_active(SERVER_ID));
    let received = fixture.vm.received_files.lock().expect("received files");
    assert_eq!(received.len(), EXPECTED_LAUNCHES);
    assert_eq!(received[0].0, format!("{:x}", Sha256::digest(EXECUTABLE_BYTES)));
    assert_eq!(received[0].1.as_slice(), EXECUTABLE_BYTES);
}

#[test]
fn repository_file_replacement_after_validation_does_not_change_guest_bytes() {
    let fixture = Fixture::new();
    *fixture.vm.replace_file_on_launch.lock().expect("replacement flag") = true;
    let definition = repository_server();
    let activation = fixture.activation(&definition);
    prepare_guest_servers(
        &fixture.run,
        &effective(definition, TOOL_NAME),
        &[activation],
        &fixture.grant,
    )
    .expect("immutable file launch");
    assert_eq!(
        fs::read(fixture.repository.path().join(SERVER_PATH)).expect("replaced file"),
        REPLACEMENT_BYTES
    );
    let received = fixture.vm.received_files.lock().expect("received files");
    assert_eq!(received.len(), EXPECTED_LAUNCHES);
    assert_eq!(received[0].1.as_slice(), EXECUTABLE_BYTES);
}

#[test]
fn fixed_guest_id_is_allowed_and_other_commands_are_refused() {
    let fixture = Fixture::new();
    let mut definition = repository_server();
    definition.executable = UNAPPROVED_EXECUTABLE.to_owned();
    let activation = fixture.activation(&definition);
    assert!(
        prepare_guest_servers(
            &fixture.run,
            &effective(definition, TOOL_NAME),
            &[activation],
            &fixture.grant,
        )
        .is_err()
    );
    assert_eq!(fixture.vm.launch_count(), 0);
    let mut approved = repository_server();
    approved.executable = FIXED_GUEST_EXECUTABLE.to_owned();
    let fixture = Fixture::with_effective(&effective(approved.clone(), TOOL_NAME));
    let activation = fixture.activation(&approved);
    let config = prepare_guest_servers(
        &fixture.run,
        &effective(approved, TOOL_NAME),
        &[activation],
        &fixture.grant,
    )
    .expect("fixed guest launch");
    assert_eq!(config.servers().len(), EXPECTED_LAUNCHES);
    assert_eq!(fixture.vm.launch_count(), EXPECTED_LAUNCHES);
    assert!(config.permits_tool(SERVER_ID, GitVaneTool::RepositoryStatus));
    assert!(!config.permits_tool(SERVER_ID, GitVaneTool::CommitDiff));
}

#[test]
fn unauthorized_http_destination_is_refused_by_fake_vm() {
    let mut definition = repository_server();
    definition.transport = McpServerTransport::GuestStreamableHttp;
    definition.executable = HTTP_URL.to_owned();
    let fixture = Fixture::with_effective(&effective(definition.clone(), TOOL_NAME));
    let activation = fixture.activation(&definition);
    let config = prepare_guest_servers(
        &fixture.run,
        &effective(definition, TOOL_NAME),
        &[activation],
        &fixture.grant,
    )
    .expect("admitted HTTP server");
    assert!(config.permits_http_destination(SERVER_ID, HTTP_URL));
    assert!(!config.permits_http_destination(SERVER_ID, OTHER_HTTP_URL));
    assert!(fixture.vm.request_http(SERVER_ID, HTTP_URL).is_ok());
    assert!(fixture.vm.request_http(SERVER_ID, OTHER_HTTP_URL).is_err());
}

#[test]
fn teardown_revokes_server_and_http_destination() {
    let mut definition = repository_server();
    definition.transport = McpServerTransport::GuestStreamableHttp;
    definition.executable = HTTP_URL.to_owned();
    let fixture = Fixture::with_effective(&effective(definition.clone(), TOOL_NAME));
    let activation = fixture.activation(&definition);
    let config = prepare_guest_servers(
        &fixture.run,
        &effective(definition, TOOL_NAME),
        &[activation],
        &fixture.grant,
    )
    .expect("admitted HTTP server");
    assert_eq!(config.servers().len(), EXPECTED_LAUNCHES);
    stop_guest_servers(&fixture.run).expect("revoke server");
    assert_eq!(fixture.vm.revoke_count(), EXPECTED_REVOKES);
    assert!(!fixture.vm.is_active(SERVER_ID));
    assert!(fixture.vm.request_http(SERVER_ID, HTTP_URL).is_err());
}

#[test]
fn stale_grant_and_inactive_activation_launch_nothing() {
    let fixture = Fixture::new();
    let definition = repository_server();
    let activation = fixture.activation(&definition);
    let stale_grant = RunToolGrant::new(
        fixture.run.run_id(),
        STALE_FENCE,
        effective_configuration_digest(&effective(definition.clone(), TOOL_NAME))
            .expect("effective digest"),
        vec![GitVaneTool::RepositoryStatus],
        EXPIRATION,
    )
    .expect("stale grant");
    assert!(
        prepare_guest_servers(
            &fixture.run,
            &effective(definition.clone(), TOOL_NAME),
            &[activation],
            &stale_grant,
        )
        .is_err()
    );
    let mut inactive = fixture.activation(&definition);
    let value = serde_json::to_value(&inactive).expect("activation value");
    inactive = serde_json::from_value(json!({ "repositoryIdentity": value["repositoryIdentity"], "serverId": value["serverId"], "definitionDigest": value["definitionDigest"], "active": false, "updatedAtMs": ACTIVATION_TIME })).expect("inactive activation");
    let config = prepare_guest_servers(
        &fixture.run,
        &effective(definition, TOOL_NAME),
        &[inactive],
        &fixture.grant,
    )
    .expect("inactive server skipped");
    assert!(config.servers().is_empty());
    assert_eq!(fixture.vm.launch_count(), 0);
}
