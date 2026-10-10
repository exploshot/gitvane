use std::collections::BTreeMap;
use std::path::Path;

use git2::{Repository, Signature};
use shared_errors::{AgentRunError, Error};
use tempfile::TempDir;
use workspace_runtime::agent_environment::{
    AgentEnvironmentConfig, AgentNetworkPolicy, AgentSetupCommand, agent_environment_at_revision,
    parse_agent_environment, snapshot_key,
};

const REPOSITORY_ID: &str = "repository-fixture";
const CONFIG: &str = "schema_version: 1\nsetup:\n  - executable: npm\n    args: [ci]\ntoolchain_layers:\n  - sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\nnetwork:\n  setup: [registry.npmjs.org]\n  agent: []\n";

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
        "schema_version: 1\nschema_version: 1\n",
        "schema_version: 1\nextra: true\n",
        "schema_version: 1\nsetup: [{executable: ../sh}]\n",
        "schema_version: 1\nnetwork: {agent: [127.0.0.1]}\n",
        "schema_version: 1\nnetwork: {setup: [registry.npmjs.org, registry.npmjs.org]}\n",
        "schema_version: 1\ntoolchain_layers: [sha256:abcd]\n",
        "schema_version: 1\nsetup: &command [{executable: npm}]\n",
    ];
    let mut rejected = 0;
    for yaml in cases {
        assert!(matches!(
            parse_agent_environment(yaml),
            Err(Error::AgentRun { reason: AgentRunError::EnvironmentConfigurationInvalid })
        ));
        rejected += 1;
    }
    assert_eq!(rejected, 7);
    assert!(matches!(
        parse_agent_environment("schema_version: 2\n"),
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
    assert_eq!(first_plan.lockfiles.len(), 1);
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
fn programmatic_environment_validation_rejects_unsafe_agent_policy() {
    let config = AgentEnvironmentConfig {
        schema_version: 1,
        setup: Vec::new(),
        toolchain_layers: Vec::new(),
        network: AgentNetworkPolicy {
            setup: Vec::new(),
            agent: vec!["https://example.com".to_owned()],
        },
    };
    assert!(matches!(
        config.validate(),
        Err(Error::AgentRun { reason: AgentRunError::EnvironmentConfigurationInvalid })
    ));
}
