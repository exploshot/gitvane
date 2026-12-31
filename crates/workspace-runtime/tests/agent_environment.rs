use git_fixtures::repository as fixture;
use std::collections::BTreeMap;
use std::path::Path;

use agents::{AgentEnvironmentCommand, AgentEnvironmentRun};
use git_fixtures::{commit_files, signature};
use git2::Repository;
use shared_errors::{AgentRunError, Error};
use shared_types::agent_runtime::IsolationClass;
use std::sync::Arc;
use workspace_runtime::agent_environment::{
    AGENT_CONFIG_PATH, AgentEnvironmentConfig, AgentNetworkPolicy, AgentSetupCommand,
    AgentSetupConfig, agent_environment_at_revision, environment_approval_digest,
    environment_host_approval, environment_target, parse_agent_environment, require_setup_approval,
    snapshot_key, stage_agent_environment,
};

const REPOSITORY_ID: &str = "repository-fixture";
const CONFIG: &str = "schema_version: 2\nsetup:\n  commands:\n    - executable: npm\n      args: [ci, --offline]\ntoolchain_layers:\n  - sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\nnetwork:\n  agent: []\n";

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
    let digest = proposal.approval_digest.expect("setup digest");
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
    assert_eq!(persisted.approval_digest.as_deref(), Some(digest.as_str()));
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
    assert_ne!(changed_status.approval_digest.as_deref(), Some(digest.as_str()));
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

fn commit(repository: &Repository, files: &[(&str, &str)]) -> String {
    commit_files(repository, files, &signature("Agent Fixture", "agent@example.test"))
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
        approval_digest: String::new(),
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
        approval_digest: String::new(),
        toolchain_layers: Vec::new(),
        cli_layers: Vec::new(),
        prepared_key: None,
        cache,
        staged_inputs: None,
    };
    assert!(changed.setup_required(Some(&selected)).unwrap());
}

#[test]
fn setup_commands_need_approval_of_exactly_this_file_under_the_identity_runs_use() {
    let (directory, repository) = fixture();
    let revision = commit(&repository, &[(AGENT_CONFIG_PATH, CONFIG)]);
    let data = tempfile::tempdir().expect("app data");
    let store = store::open_app_sql_store(data.path()).expect("approval store");
    let target = environment_target(directory.path(), Some(revision)).expect("target");
    let common = repository.path().canonicalize().expect("common directory");
    assert_eq!(Path::new(&target.repository_id), common.as_path());
    let plan = agent_environment_at_revision(&target.path, &target.revision, &target.repository_id)
        .expect("plan")
        .expect("configured");
    let id = &target.repository_id;
    let required =
        |plan| require_setup_approval(&store, id, IsolationClass::MicroVm, &target.revision, plan);
    require_setup_approval(&store, id, IsolationClass::Host, &target.revision, &plan)
        .expect("runs on this computer never run setup");
    assert!(matches!(
        required(&plan),
        Err(Error::AgentRun { reason: AgentRunError::EnvironmentApprovalRequired { .. } })
    ));
    let proposal = environment_host_approval(&target, data.path(), &store, None).expect("status");
    assert_eq!(proposal.setup_commands, vec!["npm ci --offline".to_owned()]);
    assert!(!proposal.approved);
    let digest = proposal.approval_digest.expect("digest");
    environment_host_approval(&target, data.path(), &store, Some(&digest)).expect("approve");
    required(&plan).expect("approved commands");
    assert_eq!(environment_approval_digest(&plan).expect("file digest"), digest);
    let changed = commit(&repository, &[(AGENT_CONFIG_PATH, &CONFIG.replace("ci,", "install,"))]);
    let changed = agent_environment_at_revision(&target.path, &changed, &target.repository_id)
        .expect("changed plan")
        .expect("configured");
    assert!(matches!(
        required(&changed),
        Err(Error::AgentRun { reason: AgentRunError::EnvironmentApprovalRequired { .. } })
    ));
}
