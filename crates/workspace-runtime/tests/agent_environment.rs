use std::collections::BTreeMap;
use std::path::Path;

use agents::{AgentEnvironmentCommand, AgentEnvironmentRun};
use git2::{Repository, Signature};
use sha2::{Digest, Sha256};
use shared_errors::{AgentRunError, Error};
use shared_types::guest_artifact::GuestArtifactPin;
use shared_types::microvm::GuestArchitecture;
use std::sync::Arc;
use tempfile::TempDir;
use workspace_runtime::agent_environment::{
    AGENT_CONFIG_PATH, AgentEnvironmentConfig, AgentNetworkPolicy, AgentSetupCommand,
    AgentSetupConfig, MAX_SETUP_HOSTS, agent_environment_at_revision, parse_agent_environment,
    runtime_environment_plan_against_pin, snapshot_key, stage_agent_environment,
};

const REPOSITORY_ID: &str = "repository-fixture";
const CONFIG: &str = "schema_version: 2\nsetup:\n  commands:\n    - executable: npm\n      args: [ci, --offline]\ntoolchain_layers:\n  - sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\nnetwork:\n  agent: []\n";

#[test]
fn agent_host_approval_digest_tracks_the_set_and_rejects_invalid_hosts() {
    let first = vec!["api.example.com".to_owned(), "cache.example.com".to_owned()];
    let reversed = vec!["cache.example.com".to_owned(), "api.example.com".to_owned()];
    let changed = vec!["api.example.com".to_owned(), "attacker.example.com".to_owned()];
    let first_digest = workspace_runtime::agent_environment::agent_host_set_digest(&[], &first)
        .expect("first set");
    assert_eq!(first_digest.len(), 64);
    assert_eq!(
        first_digest,
        workspace_runtime::agent_environment::agent_host_set_digest(&[], &reversed)
            .expect("same set")
    );
    assert_ne!(
        first_digest,
        workspace_runtime::agent_environment::agent_host_set_digest(&[], &changed)
            .expect("changed set")
    );
    assert_ne!(
        first_digest,
        workspace_runtime::agent_environment::agent_host_set_digest(&first, &[])
            .expect("changed phase")
    );
    assert_ne!(
        first_digest,
        workspace_runtime::agent_environment::agent_host_set_digest(
            &["setup.example.com".to_owned()],
            &first,
        )
        .expect("changed setup")
    );
    assert!(
        workspace_runtime::agent_environment::agent_host_set_digest(
            &["127.0.0.1".to_owned()],
            &[],
        )
        .is_err()
    );
}

#[test]
fn host_approval_does_not_require_a_guest_base_view() {
    const HOST: &str = "api.example.test";
    let (directory, repository) = fixture();
    let revision = commit(
        &repository,
        &[(AGENT_CONFIG_PATH, "schema_version: 2\nnetwork:\n  agent:\n    - api.example.test\n")],
    );
    let data = tempfile::tempdir().expect("app data");
    let approval_store = store::open_app_sql_store(data.path()).expect("approval store");
    let path = directory.path().to_str().expect("repository path");
    let proposal = workspace_runtime::agent_environment::agent_host_approval_status(
        path,
        &revision,
        REPOSITORY_ID,
        data.path(),
        &approval_store,
    )
    .expect("host proposal");
    assert!(proposal.configured);
    assert!(proposal.setup_hosts.is_empty());
    assert_eq!(proposal.hosts, vec![HOST.to_owned()]);
    assert!(!proposal.approved);
    let digest = proposal.host_set_digest.expect("host digest");
    let approved = workspace_runtime::agent_environment::approve_agent_host_set(
        path,
        &revision,
        REPOSITORY_ID,
        data.path(),
        &approval_store,
        &digest,
    )
    .expect("approval");
    assert!(approved.approved);
    assert_eq!(approved.host_set_digest.as_deref(), Some(digest.as_str()));
    assert!(
        store::agent_egress_hosts_approved(&approval_store, REPOSITORY_ID, &digest)
            .expect("persisted approval")
    );
}

#[test]
fn setup_only_hosts_can_be_approved_and_changed_setup_requires_new_approval() {
    const HOST: &str = "registry.example.test";
    let (directory, repository) = fixture();
    let revision = commit(
        &repository,
        &[(
            AGENT_CONFIG_PATH,
            "schema_version: 2\nsetup:\n  network:\n    allow:\n      - registry.example.test\n",
        )],
    );
    let data = tempfile::tempdir().expect("app data");
    let approval_store = store::open_app_sql_store(data.path()).expect("approval store");
    let path = directory.path().to_str().expect("repository path");
    let proposal = workspace_runtime::agent_environment::agent_host_approval_status(
        path,
        &revision,
        REPOSITORY_ID,
        data.path(),
        &approval_store,
    )
    .expect("setup proposal");
    assert!(proposal.configured);
    assert_eq!(proposal.setup_hosts, vec![HOST.to_owned()]);
    assert!(proposal.hosts.is_empty());
    assert!(!proposal.approved);
    let digest = proposal.host_set_digest.expect("setup digest");
    let approved = workspace_runtime::agent_environment::approve_agent_host_set(
        path,
        &revision,
        REPOSITORY_ID,
        data.path(),
        &approval_store,
        &digest,
    )
    .expect("setup approval");
    assert!(approved.approved);
    assert_eq!(approved.setup_hosts, vec![HOST.to_owned()]);
    let persisted = workspace_runtime::agent_environment::agent_host_approval_status(
        path,
        &revision,
        REPOSITORY_ID,
        data.path(),
        &approval_store,
    )
    .expect("persisted setup approval");
    assert!(persisted.approved);
    assert_eq!(persisted.host_set_digest.as_deref(), Some(digest.as_str()));
    let changed = commit(
        &repository,
        &[(
            AGENT_CONFIG_PATH,
            "schema_version: 2\nsetup:\n  network:\n    allow:\n      - other.example.test\n",
        )],
    );
    let changed_status = workspace_runtime::agent_environment::agent_host_approval_status(
        path,
        &changed,
        REPOSITORY_ID,
        data.path(),
        &approval_store,
    )
    .expect("changed setup proposal");
    assert!(!changed_status.approved);
    assert_ne!(changed_status.host_set_digest.as_deref(), Some(digest.as_str()));
    assert!(matches!(
        workspace_runtime::agent_environment::approve_agent_host_set(
            path,
            &changed,
            REPOSITORY_ID,
            data.path(),
            &approval_store,
            &digest,
        ),
        Err(Error::AgentRun { reason: AgentRunError::EnvironmentNetworkApprovalMismatch })
    ));
}
const TEST_KERNEL: &[u8] = b"kernel";
const TEST_DISK: &[u8] = b"disk";
const TEST_LAYER: &[u8] = b"rust-toolchain";

#[test]
fn gui_and_cli_environment_status_and_rebuild_share_final_runtime_key() {
    use store::guest_layer_cache::{BaseViewInstall, GuestLayerCache};

    let (repository_directory, repository) = fixture();
    let app_data = tempfile::tempdir().unwrap();
    let architecture = workspace_runtime::guest_layers::host_architecture().unwrap();
    let architecture_name = match architecture {
        GuestArchitecture::Aarch64 => "aarch64-linux",
        GuestArchitecture::X86_64 => "x86_64-linux",
    };
    let digest = |bytes: &[u8]| format!("{:x}", Sha256::digest(bytes));
    let layers =
        [("codex", "/dev/vdc"), ("claude-code", "/dev/vdd"), ("rust-toolchain", "/dev/vde")];
    let manifest_layers = layers
        .iter()
        .map(|(name, device)| {
            serde_json::json!({
                "name": name, "version": "1", "sha256": digest(name.as_bytes()),
                "uncompressedBytes": 1, "shippedBytes": 1,
                "mountPoint": format!("/run/gitvane/layers/{name}"),
                "device": device, "format": "squashfs"
            })
        })
        .collect::<Vec<_>>();
    let manifest = serde_json::to_vec(&serde_json::json!({
        "arch": architecture_name, "format": "squashfs",
        "kernelSha256": digest(TEST_KERNEL), "kernelBytes": TEST_KERNEL.len(),
        "rootfsSha256": digest(TEST_DISK), "rootfsUncompressedBytes": TEST_DISK.len(),
        "rootfsShippedBytes": TEST_DISK.len(), "layers": manifest_layers
    }))
    .unwrap();
    let pin = GuestArtifactPin::new(
        &format!("ghcr.io/exploshot/gitvane-agent-guest@sha256:{}", digest(b"oci")),
        &digest(&manifest),
        manifest.len() as u64,
    )
    .unwrap();
    let layer_cache = GuestLayerCache::new(app_data.path()).unwrap();
    let staged = layer_cache.staging(pin.oci_digest()).unwrap();
    for (name, bytes) in [
        ("manifest.json", manifest.as_slice()),
        ("kernel", TEST_KERNEL),
        ("rootfs.squashfs", TEST_DISK),
    ] {
        std::fs::write(staged.path().join(name), bytes).unwrap();
    }
    layer_cache
        .install_base_view(BaseViewInstall {
            data_dir: app_data.path(),
            staged: staged.path(),
            manifest_digest: &digest(&manifest),
            manifest_bytes: manifest.len() as u64,
            kernel_digest: &digest(TEST_KERNEL),
            kernel_bytes: TEST_KERNEL.len() as u64,
            disk_digest: &digest(TEST_DISK),
            disk_bytes: TEST_DISK.len() as u64,
        })
        .unwrap();
    let config = format!("schema_version: 2\ntoolchain_layers: [sha256:{}]\n", digest(TEST_LAYER));
    let revision = commit(&repository, &[(AGENT_CONFIG_PATH, &config)]);
    let repository_path = repository_directory.path().to_str().unwrap();
    let gui = runtime_environment_plan_against_pin(
        repository_path,
        &revision,
        REPOSITORY_ID,
        app_data.path(),
        architecture,
        &pin,
    )
    .unwrap()
    .unwrap();
    let cli = runtime_environment_plan_against_pin(
        repository_path,
        &revision,
        REPOSITORY_ID,
        app_data.path(),
        architecture,
        &pin,
    )
    .unwrap()
    .unwrap();
    let repository_key = agent_environment_at_revision(repository_path, &revision, REPOSITORY_ID)
        .unwrap()
        .unwrap()
        .snapshot_key;
    let expected = AgentEnvironmentRun {
        snapshot_key: repository_key.clone(),
        setup: Vec::new(),
        setup_network: Vec::new(),
        agent_network: Vec::new(),
        toolchain_layers: vec![format!("sha256:{}", digest(TEST_LAYER))],
        cli_layers: ["codex", "claude-code"]
            .map(|name| (name.to_owned(), format!("sha256:{}", digest(name.as_bytes()))))
            .to_vec(),
        prepared_key: None,
        cache: Arc::new(store::AgentEnvironmentCache::open(app_data.path()).unwrap()),
        staged_inputs: None,
    }
    .with_guest_artifacts(
        architecture,
        Sha256::digest(TEST_DISK).into(),
        &[
            ("rust-toolchain".to_owned(), Sha256::digest(TEST_LAYER).into()),
            ("codex".to_owned(), Sha256::digest(b"codex").into()),
            ("claude-code".to_owned(), Sha256::digest(b"claude-code").into()),
        ],
    )
    .unwrap()
    .snapshot_key;
    assert_eq!(gui.snapshot_key, expected);
    assert_eq!(cli.snapshot_key, expected);
    assert_eq!(gui.cli_layers.len(), 2);
    let without_cli = AgentEnvironmentRun {
        snapshot_key: repository_key,
        setup: Vec::new(),
        setup_network: Vec::new(),
        agent_network: Vec::new(),
        toolchain_layers: vec![format!("sha256:{}", digest(TEST_LAYER))],
        cli_layers: Vec::new(),
        prepared_key: None,
        cache: Arc::new(store::AgentEnvironmentCache::open(app_data.path()).unwrap()),
        staged_inputs: None,
    }
    .with_guest_artifacts(
        architecture,
        Sha256::digest(TEST_DISK).into(),
        &[("rust-toolchain".to_owned(), Sha256::digest(TEST_LAYER).into())],
    )
    .unwrap();
    assert_ne!(gui.snapshot_key, without_cli.snapshot_key);
    let prepared = gui.prepared_key.as_ref().unwrap();
    assert_eq!(prepared.mounted_layers.len(), 3);
    assert!(
        prepared
            .verify(architecture, Sha256::digest(TEST_DISK).into(), &prepared.mounted_layers)
            .is_ok()
    );
    assert!(matches!(
        prepared.verify(architecture, Sha256::digest(TEST_DISK).into(), &[]),
        Err(Error::AgentRun { reason: AgentRunError::EnvironmentLayerUnavailable })
    ));
    let cache = store::AgentEnvironmentCache::open(app_data.path()).unwrap();
    let image = app_data.path().join("snapshot.img");
    std::fs::write(&image, b"snapshot").unwrap();
    cache.publish(&gui.snapshot_key, &image).unwrap();
    assert!(cache.contains(&cli.snapshot_key).unwrap());
    cache.rebuild(&cli.snapshot_key).unwrap();
    assert!(!cache.contains(&gui.snapshot_key).unwrap());
    let other_revision = commit(&repository, &[(AGENT_CONFIG_PATH, "schema_version: 2\n")]);
    let without_toolchain = runtime_environment_plan_against_pin(
        repository_path,
        &other_revision,
        REPOSITORY_ID,
        app_data.path(),
        architecture,
        &pin,
    )
    .unwrap()
    .unwrap();
    assert_eq!(without_toolchain.prepared_key.unwrap().mounted_layers.len(), 2);
}

#[test]
fn guest_artifact_key_changes_for_base_image_architecture_and_mounted_layer() {
    let directory = tempfile::tempdir().unwrap();
    let cache = Arc::new(store::AgentEnvironmentCache::open(directory.path()).unwrap());
    let environment = || AgentEnvironmentRun {
        snapshot_key: "b".repeat(64),
        setup: Vec::new(),
        setup_network: Vec::new(),
        agent_network: Vec::new(),
        toolchain_layers: vec![format!("sha256:{}", "a".repeat(64))],
        cli_layers: Vec::new(),
        prepared_key: None,
        cache: Arc::clone(&cache),
        staged_inputs: None,
    };
    let first = environment()
        .with_guest_artifacts(
            GuestArchitecture::Aarch64,
            [1; 32],
            &[("rust".to_owned(), [0xaa; 32])],
        )
        .unwrap();
    let unchanged = environment()
        .with_guest_artifacts(
            GuestArchitecture::Aarch64,
            [1; 32],
            &[("rust".to_owned(), [0xaa; 32])],
        )
        .unwrap();
    let image_changed = environment()
        .with_guest_artifacts(
            GuestArchitecture::Aarch64,
            [2; 32],
            &[("rust".to_owned(), [0xaa; 32])],
        )
        .unwrap();
    let arch_changed = environment()
        .with_guest_artifacts(
            GuestArchitecture::X86_64,
            [1; 32],
            &[("rust".to_owned(), [0xaa; 32])],
        )
        .unwrap();
    let extra_layer = environment()
        .with_guest_artifacts(
            GuestArchitecture::Aarch64,
            [1; 32],
            &[("rust".to_owned(), [0xaa; 32]), ("cli".to_owned(), [0xbb; 32])],
        )
        .unwrap();
    assert_eq!(first.snapshot_key, unchanged.snapshot_key);
    assert_ne!(first.snapshot_key, image_changed.snapshot_key);
    assert_ne!(first.snapshot_key, arch_changed.snapshot_key);
    assert_ne!(first.snapshot_key, extra_layer.snapshot_key);
    assert!(matches!(
        environment().with_guest_artifacts(
            GuestArchitecture::Aarch64,
            [1; 32],
            &[("rust".to_owned(), [0xbb; 32])]
        ),
        Err(Error::AgentRun { reason: AgentRunError::EnvironmentLayerUnavailable })
    ));
}

fn fixture() -> (TempDir, Repository) {
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init(directory.path()).unwrap();
    (directory, repository)
}

fn commit(repository: &Repository, files: &[(&str, &str)]) -> String {
    let root = repository.workdir().unwrap();
    for (path, contents) in files {
        let file = root.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, contents).unwrap();
    }
    let mut index = repository.index().unwrap();
    for (path, _) in files {
        index.add_path(Path::new(path)).unwrap();
    }
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = Signature::now("Agent Fixture", "agent@example.test").unwrap();
    let parent = repository.head().ok().and_then(|head| head.peel_to_commit().ok());
    let parents = parent.iter().collect::<Vec<_>>();
    repository
        .commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &parents)
        .unwrap()
        .to_string()
}

#[test]
fn agent_yaml_rejects_duplicate_keys_unknown_fields_and_unsafe_values() {
    let cases = [
        "schema_version: 2\nschema_version: 2\n",
        "schema_version: 2\nextra: true\n",
        "schema_version: 2\nsetup: {commands: [{executable: ../sh}]}\n",
        "schema_version: 2\nnetwork: {agent: [127.0.0.1]}\n",
        "schema_version: 2\nnetwork: {setup: [registry.npmjs.org]}\n",
        "schema_version: 2\nnetwork: {setup: []}\n",
        "schema_version: 2\ntoolchain_layers: [sha256:abcd]\n",
        "schema_version: 2\nsetup: &command [{executable: npm}]\n",
        "schema_version: 2\ninputs: [../outside]\n",
        "schema_version: 2\ninputs: [/outside]\n",
        "schema_version: 2\ninputs: ['C:/outside']\n",
        "schema_version: 2\nsetup: {commands: [{executable: npm, args: ['--config=../outside']}]}\n",
        "schema_version: 2\nsetup: {commands: [{executable: npm, args: ['--config=/outside']}]}\n",
        "schema_version: 2\nsetup: {commands: [{executable: npm, args: ['-I../outside']}]}\n",
        "schema_version: 2\nsetup: {commands: [{executable: sh, args: ['-c', 'cd ../outside']}]}\n",
        "schema_version: 2\nsetup: {commands: [{executable: /bin/sh, args: ['-c', 'cat /etc/passwd']}]}\n",
        "schema_version: 2\nsetup: {commands: [{executable: env, args: [sh, '-c', 'cd ../outside']}]}\n",
        "schema_version: 2\nsetup: {commands: [{executable: /usr/bin/env, args: [sh, '-c', 'cat /etc/passwd']}]}\n",
        "schema_version: 2\nsetup: {commands: [{executable: bash, args: ['-c', 'true']}]}\n",
        "schema_version: 2\nsetup: {commands: [{executable: zsh, args: ['-c', 'true']}]}\n",
        "schema_version: 2\nsetup: {commands: [{executable: dash, args: ['-c', 'true']}]}\n",
        "schema_version: 2\nsetup: {commands: [{executable: ash, args: ['-c', 'true']}]}\n",
        "schema_version: 2\nsetup: {commands: [{executable: npm, args: ['cd ../outside']}]}\n",
        "schema_version: 2\nsetup: {commands: [{executable: npm, args: ['cat /etc/passwd']}]}\n",
        "schema_version: 2\nsetup: {commands: [{executable: node, args: ['--import=file:///tmp/setup.mjs']}]}\n",
        "schema_version: 2\nsetup: {commands: [{executable: node, args: ['-r../outside.js']}]}\n",
        "schema_version: 2\nsetup: {network: {allow: [127.0.0.1]}}\n",
        "schema_version: 2\nsetup: {network: {allow: ['*.127.0.0.1']}}\n",
        "schema_version: 2\nsetup: {network: {allow: ['*.*.example.com']}}\n",
        "schema_version: 2\nsetup: {network: {allow: [example.com, example.com]}}\n",
        "schema_version: 2\nsetup: {network: {allow: [https://example.com]}}\n",
        "schema_version: 2\nsetup: {network: {allow: [localhost]}}\n",
    ];
    let mut rejected = 0;
    for yaml in cases {
        assert!(matches!(
            parse_agent_environment(yaml),
            Err(Error::AgentRun { reason: AgentRunError::EnvironmentConfigurationInvalid })
        ));
        rejected += 1;
    }
    assert_eq!(rejected, 32);
    assert!(matches!(
        parse_agent_environment("schema_version: 1\n"),
        Err(Error::AgentRun { reason: AgentRunError::EnvironmentConfigurationVersion })
    ));
}

#[test]
fn setup_network_allowlist_is_bounded_and_changes_the_key() {
    let offline =
        parse_agent_environment("schema_version: 2\nsetup: {network: {allow: []}}\n").unwrap();
    let online = parse_agent_environment(
        "schema_version: 2\nsetup: {network: {allow: ['*.registry.example.com']}}\n",
    )
    .unwrap();
    assert_eq!(online.setup.network.allow, vec!["*.registry.example.com"]);
    assert_ne!(
        snapshot_key(REPOSITORY_ID, &offline, &BTreeMap::new()).unwrap(),
        snapshot_key(REPOSITORY_ID, &online, &BTreeMap::new()).unwrap()
    );
    let mut overflowing = online;
    overflowing.setup.network.allow =
        (0..=MAX_SETUP_HOSTS).map(|index| format!("registry-{index}.example.com")).collect();
    assert!(matches!(
        overflowing.validate(),
        Err(Error::AgentRun { reason: AgentRunError::EnvironmentConfigurationInvalid })
    ));
}

#[test]
fn snapshot_key_changes_for_lockfile_setup_layer_and_repository() {
    let config = parse_agent_environment(CONFIG).unwrap();
    let mut lockfiles = BTreeMap::from([("package-lock.json".to_owned(), "a".repeat(64))]);
    let base = snapshot_key(REPOSITORY_ID, &config, &lockfiles).unwrap();
    assert_eq!(base.len(), 64);
    lockfiles.insert("package-lock.json".to_owned(), "b".repeat(64));
    assert_ne!(base, snapshot_key(REPOSITORY_ID, &config, &lockfiles).unwrap());
    let mut changed = config.clone();
    changed
        .setup
        .commands
        .push(AgentSetupCommand { executable: "npm".to_owned(), args: vec!["audit".to_owned()] });
    assert_ne!(
        base,
        snapshot_key(
            REPOSITORY_ID,
            &changed,
            &BTreeMap::from([("package-lock.json".to_owned(), "a".repeat(64))])
        )
        .unwrap()
    );
    changed = config.clone();
    changed.toolchain_layers = vec![format!("sha256:{}", "b".repeat(64))];
    assert_ne!(
        base,
        snapshot_key(
            REPOSITORY_ID,
            &changed,
            &BTreeMap::from([("package-lock.json".to_owned(), "a".repeat(64))])
        )
        .unwrap()
    );
    assert_ne!(
        base,
        snapshot_key(
            "another-repository",
            &config,
            &BTreeMap::from([("package-lock.json".to_owned(), "a".repeat(64))])
        )
        .unwrap()
    );
}

#[test]
fn exact_revision_lockfile_change_rekeys_environment_and_missing_repository_is_typed() {
    let (directory, repository) = fixture();
    let first =
        commit(&repository, &[(".gitvane/agent.yaml", CONFIG), ("package-lock.json", "first")]);
    let second = commit(&repository, &[("package-lock.json", "second")]);
    let first_plan =
        agent_environment_at_revision(directory.path().to_str().unwrap(), &first, REPOSITORY_ID)
            .unwrap()
            .unwrap();
    let first_again =
        agent_environment_at_revision(directory.path().to_str().unwrap(), &first, REPOSITORY_ID)
            .unwrap()
            .unwrap();
    let second_plan =
        agent_environment_at_revision(directory.path().to_str().unwrap(), &second, REPOSITORY_ID)
            .unwrap()
            .unwrap();
    assert_eq!(first_plan.snapshot_key, first_again.snapshot_key);
    assert_ne!(first_plan.snapshot_key, second_plan.snapshot_key);
    assert_eq!(first_plan.setup_inputs.len(), 2);
    assert!(matches!(
        agent_environment_at_revision(
            directory.path().join("missing").to_str().unwrap(),
            &first,
            REPOSITORY_ID
        ),
        Err(Error::AgentRun { reason: AgentRunError::EnvironmentRepositoryUnavailable })
    ));
}

#[test]
fn exact_revision_setup_inputs_rekey_for_manifest_shrinkwrap_and_named_file() {
    const CONFIG_WITH_FILE: &str = "schema_version: 2\nsetup:\n  commands:\n    - executable: npm\n      args: [ci, --config=tools/setup.conf]\ninputs: [tools/*.conf]\n";
    const INPUTS: &[&str] = &[
        "package.json",
        "npm-shrinkwrap.json",
        "deno.lock",
        "bun.lock",
        ".npmrc",
        ".yarnrc.yml",
        ".tool-versions",
        "rust-toolchain",
        "rust-toolchain.toml",
        ".python-version",
        ".nvmrc",
        "requirements.txt",
        "pyproject.toml",
        "Cargo.toml",
        "go.mod",
        "Gemfile",
        "tools/setup.conf",
    ];
    let (directory, repository) = fixture();
    let mut files = vec![(AGENT_CONFIG_PATH, CONFIG_WITH_FILE)];
    files.extend(INPUTS.iter().map(|path| (*path, "original")));
    let base_revision = commit(&repository, &files);
    let base = agent_environment_at_revision(
        directory.path().to_str().unwrap(),
        &base_revision,
        REPOSITORY_ID,
    )
    .unwrap()
    .unwrap();
    assert!(base.setup_inputs.len() > 1);
    assert_eq!(base.setup_inputs.len(), INPUTS.len() + 1);
    for path in INPUTS {
        let revision = commit(&repository, &[(*path, "changed")]);
        let changed = agent_environment_at_revision(
            directory.path().to_str().unwrap(),
            &revision,
            REPOSITORY_ID,
        )
        .unwrap()
        .unwrap();
        assert_ne!(base.snapshot_key, changed.snapshot_key, "{path}");
    }
    let reformatted = format!("{CONFIG_WITH_FILE}\n");
    let revision = commit(&repository, &[(AGENT_CONFIG_PATH, &reformatted)]);
    let changed =
        agent_environment_at_revision(directory.path().to_str().unwrap(), &revision, REPOSITORY_ID)
            .unwrap()
            .unwrap();
    assert_ne!(base.snapshot_key, changed.snapshot_key);
}

#[test]
fn declared_input_change_and_missing_pattern_are_typed() {
    const DECLARED_CONFIG: &str = "schema_version: 2\ninputs: [settings/*.cfg]\n";
    let (directory, repository) = fixture();
    let base_revision = commit(
        &repository,
        &[(AGENT_CONFIG_PATH, DECLARED_CONFIG), ("settings/agent.cfg", "first")],
    );
    let base = agent_environment_at_revision(
        directory.path().to_str().unwrap(),
        &base_revision,
        REPOSITORY_ID,
    )
    .unwrap()
    .unwrap();
    assert_eq!(base.setup_inputs.len(), 2);
    let changed_revision = commit(&repository, &[("settings/agent.cfg", "second")]);
    let changed = agent_environment_at_revision(
        directory.path().to_str().unwrap(),
        &changed_revision,
        REPOSITORY_ID,
    )
    .unwrap()
    .unwrap();
    assert_ne!(base.snapshot_key, changed.snapshot_key);
    let missing_revision =
        commit(&repository, &[(AGENT_CONFIG_PATH, "schema_version: 2\ninputs: [missing/*.cfg]\n")]);
    assert!(matches!(
        agent_environment_at_revision(
            directory.path().to_str().unwrap(),
            &missing_revision,
            REPOSITORY_ID,
        ),
        Err(Error::AgentRun { reason: AgentRunError::EnvironmentConfigurationInvalid })
    ));
}

#[test]
fn setup_argument_file_is_excluded_without_declaration() {
    const CONFIG_WITH_ARGUMENT: &str = "schema_version: 2\nsetup: {commands: [{executable: npm, args: ['--config=tools/implicit.conf']}]}\n";
    let (directory, repository) = fixture();
    let first_revision = commit(
        &repository,
        &[(AGENT_CONFIG_PATH, CONFIG_WITH_ARGUMENT), ("tools/implicit.conf", "first")],
    );
    let first = agent_environment_at_revision(
        directory.path().to_str().unwrap(),
        &first_revision,
        REPOSITORY_ID,
    )
    .unwrap()
    .unwrap();
    let second_revision = commit(&repository, &[("tools/implicit.conf", "second")]);
    let second = agent_environment_at_revision(
        directory.path().to_str().unwrap(),
        &second_revision,
        REPOSITORY_ID,
    )
    .unwrap()
    .unwrap();
    assert_eq!(first.setup_inputs.len(), 1);
    assert_eq!(second.setup_inputs.len(), 1);
    assert_eq!(first.snapshot_key, second.snapshot_key);
}

#[cfg(unix)]
#[test]
fn symlink_retarget_changes_snapshot_key() {
    use std::os::unix::fs::symlink;

    let (directory, repository) = fixture();
    let link = directory.path().join("setup.link");
    let file_revision = commit(
        &repository,
        &[
            (AGENT_CONFIG_PATH, "schema_version: 2\ninputs: [setup.link]\n"),
            ("setup.link", "first-target"),
            ("first-target", "first contents"),
            ("second-target", "second contents"),
        ],
    );
    let file = agent_environment_at_revision(
        directory.path().to_str().unwrap(),
        &file_revision,
        REPOSITORY_ID,
    )
    .unwrap()
    .unwrap();
    std::fs::remove_file(&link).unwrap();
    symlink("first-target", &link).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new("setup.link")).unwrap();
    index.write().unwrap();
    let first_revision = commit(&repository, &[]);
    let first = agent_environment_at_revision(
        directory.path().to_str().unwrap(),
        &first_revision,
        REPOSITORY_ID,
    )
    .unwrap()
    .unwrap();
    assert_ne!(file.snapshot_key, first.snapshot_key);
    std::fs::remove_file(&link).unwrap();
    symlink("second-target", &link).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new("setup.link")).unwrap();
    index.write().unwrap();
    let second_revision = commit(&repository, &[]);
    let second = agent_environment_at_revision(
        directory.path().to_str().unwrap(),
        &second_revision,
        REPOSITORY_ID,
    )
    .unwrap()
    .unwrap();
    assert_eq!(first.setup_inputs.len(), 2);
    assert_eq!(second.setup_inputs.len(), 2);
    assert_ne!(first.snapshot_key, second.snapshot_key);
}

#[cfg(unix)]
#[test]
fn declared_symlink_target_contents_change_key() {
    use std::os::unix::fs::symlink;

    let (directory, repository) = fixture();
    let revision = commit(
        &repository,
        &[
            (AGENT_CONFIG_PATH, "schema_version: 2\ninputs: [setup.link]\n"),
            ("scripts/bootstrap.js", "first"),
        ],
    );
    let link = directory.path().join("setup.link");
    symlink("scripts/bootstrap.js", &link).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new("setup.link")).unwrap();
    index.write().unwrap();
    let linked_revision = commit(&repository, &[]);
    let first = agent_environment_at_revision(
        directory.path().to_str().unwrap(),
        &linked_revision,
        REPOSITORY_ID,
    )
    .unwrap()
    .unwrap();
    let changed_revision = commit(&repository, &[("scripts/bootstrap.js", "second")]);
    let second = agent_environment_at_revision(
        directory.path().to_str().unwrap(),
        &changed_revision,
        REPOSITORY_ID,
    )
    .unwrap()
    .unwrap();
    assert_ne!(revision, linked_revision);
    assert_ne!(first.snapshot_key, second.snapshot_key);
}

#[cfg(unix)]
#[test]
fn declared_symlink_leaving_worktree_is_typed_validation_error() {
    use std::os::unix::fs::symlink;

    let (directory, repository) = fixture();
    commit(&repository, &[(AGENT_CONFIG_PATH, "schema_version: 2\ninputs: [setup.link]\n")]);
    symlink("../outside", directory.path().join("setup.link")).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new("setup.link")).unwrap();
    index.write().unwrap();
    let revision = commit(&repository, &[]);
    assert!(matches!(
        agent_environment_at_revision(directory.path().to_str().unwrap(), &revision, REPOSITORY_ID),
        Err(Error::AgentRun { reason: AgentRunError::EnvironmentConfigurationInvalid })
    ));
}

#[cfg(unix)]
#[test]
fn staged_setup_tree_contains_only_config_and_resolved_inputs() {
    use std::os::unix::fs::symlink;

    let (directory, repository) = fixture();
    commit(
        &repository,
        &[
            (AGENT_CONFIG_PATH, "schema_version: 2\ninputs: [config/input.link]\n"),
            ("config/target.txt", "declared target contents"),
            ("private/tracked.txt", "undeclared contents"),
        ],
    );
    symlink("target.txt", directory.path().join("config/input.link")).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new("config/input.link")).unwrap();
    index.write().unwrap();
    let revision = commit(&repository, &[]);
    let path = directory.path().to_str().unwrap();
    let plan = agent_environment_at_revision(path, &revision, REPOSITORY_ID).unwrap().unwrap();
    let staged = stage_agent_environment(path, &revision, &plan).unwrap();
    assert_eq!(plan.setup_inputs.len(), 2);
    assert_eq!(
        std::fs::read(staged.path().join("config/input.link")).unwrap(),
        b"declared target contents"
    );
    assert!(staged.path().join(AGENT_CONFIG_PATH).is_file());
    assert!(!staged.path().join("config/target.txt").exists());
    assert!(!staged.path().join("private/tracked.txt").exists());
}

#[test]
fn programmatic_environment_validation_rejects_unsafe_agent_policy() {
    let config = AgentEnvironmentConfig {
        schema_version: 2,
        setup: AgentSetupConfig::default(),
        inputs: Vec::new(),
        toolchain_layers: Vec::new(),
        network: AgentNetworkPolicy { agent: vec!["https://example.com".to_owned()] },
    };
    assert!(matches!(
        config.validate(),
        Err(Error::AgentRun { reason: AgentRunError::EnvironmentConfigurationInvalid })
    ));
}

#[test]
fn setup_skip_requires_matching_verified_restored_snapshot() {
    let directory = tempfile::tempdir().unwrap();
    let cache = Arc::new(store::AgentEnvironmentCache::open(directory.path()).unwrap());
    let plan = AgentEnvironmentRun {
        snapshot_key: "a".repeat(64),
        setup: vec![AgentEnvironmentCommand { executable: "true".to_owned(), args: Vec::new() }],
        setup_network: Vec::new(),
        agent_network: Vec::new(),
        toolchain_layers: Vec::new(),
        cli_layers: Vec::new(),
        prepared_key: None,
        cache: Arc::clone(&cache),
        staged_inputs: Some(
            tempfile::Builder::new().prefix(".gitvane-setup-").tempdir().expect("stage"),
        ),
    };
    assert!(plan.setup_required(None).unwrap());
    cache.record_setup(&plan.snapshot_key).unwrap();
    assert!(plan.setup_required(None).unwrap());
    assert!(cache.select_setup_snapshot(&plan.snapshot_key).unwrap().is_none());
    let image = directory.path().join("setup.img");
    std::fs::write(&image, b"snapshot").unwrap();
    cache.publish(&plan.snapshot_key, &image).unwrap();
    let selected = cache.select_setup_snapshot(&plan.snapshot_key).unwrap().unwrap();
    assert!(!plan.setup_required(Some(&selected)).unwrap());
    let changed = AgentEnvironmentRun {
        snapshot_key: "b".repeat(64),
        setup: Vec::new(),
        setup_network: Vec::new(),
        agent_network: Vec::new(),
        toolchain_layers: Vec::new(),
        cli_layers: Vec::new(),
        prepared_key: None,
        cache,
        staged_inputs: None,
    };
    assert!(changed.setup_required(Some(&selected)).unwrap());
}

#[test]
fn changed_scratch_capacity_misses_recorded_setup_snapshot() {
    const INITIAL_SCRATCH_BYTES: u64 = 4096;
    const CHANGED_SCRATCH_BYTES: u64 = INITIAL_SCRATCH_BYTES * 2;
    let directory = tempfile::tempdir().unwrap();
    let cache = Arc::new(store::AgentEnvironmentCache::open(directory.path()).unwrap());
    let key = |scratch_bytes| {
        AgentEnvironmentRun {
            snapshot_key: "a".repeat(64),
            setup: Vec::new(),
            setup_network: Vec::new(),
            agent_network: Vec::new(),
            toolchain_layers: Vec::new(),
            cli_layers: Vec::new(),
            prepared_key: None,
            cache: Arc::clone(&cache),
            staged_inputs: None,
        }
        .with_scratch_capacity(scratch_bytes)
    };
    let original = key(INITIAL_SCRATCH_BYTES);
    let changed = key(CHANGED_SCRATCH_BYTES);
    assert_ne!(original.snapshot_key, changed.snapshot_key);
    let image = directory.path().join("setup.img");
    std::fs::write(&image, b"snapshot").unwrap();
    cache.publish(&original.snapshot_key, &image).unwrap();
    cache.record_setup(&original.snapshot_key).unwrap();
    let selected = cache.select_setup_snapshot(&original.snapshot_key).unwrap().unwrap();
    assert!(!original.setup_required(Some(&selected)).unwrap());
    assert!(changed.setup_required(Some(&selected)).unwrap());
    assert!(!cache.contains(&changed.snapshot_key).unwrap());
}

#[test]
fn setup_without_a_staged_tree_is_a_typed_refusal() {
    let directory = tempfile::tempdir().unwrap();
    let environment = AgentEnvironmentRun {
        snapshot_key: "a".repeat(64),
        setup: vec![AgentEnvironmentCommand { executable: "true".to_owned(), args: Vec::new() }],
        setup_network: Vec::new(),
        agent_network: Vec::new(),
        toolchain_layers: Vec::new(),
        cli_layers: Vec::new(),
        prepared_key: None,
        cache: Arc::new(store::AgentEnvironmentCache::open(directory.path()).unwrap()),
        staged_inputs: None,
    };
    assert!(matches!(
        environment.staged_directory_name(),
        Err(Error::AgentRun { reason: AgentRunError::EnvironmentConfigurationInvalid })
    ));
}
