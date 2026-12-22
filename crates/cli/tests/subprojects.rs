use crate::common::{self, assert_failure, assert_success, gv_in, json_in};
use git2::{Oid, Repository, Signature};
use serde_json::{Value, json};
use shared_types::{SubmoduleInspection, SubmoduleListing, SubtreeEntry, SubtreeListing};
use std::io::{BufRead, BufReader, Write};
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::{Command, Stdio};
#[cfg(unix)]
use std::sync::{Arc, Mutex};

#[cfg(unix)]
use providers_remote::{AuthSecret, Cancellation, ReadHandler, RemoteServer, TransportLimits};
#[cfg(unix)]
use shared_types::remote_catalog::{CatalogMethod, GrantedRepository, RepositoryGrants};
#[cfg(unix)]
use shared_types::remote_protocol::{
    JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId,
    RemoteSessionId, RpcRequest, ServerWelcome,
};
#[cfg(unix)]
use tokio::net::UnixListener;
#[cfg(unix)]
use workspace_runtime::mutations::{MutationOperation, MutationResult};
#[cfg(unix)]
use workspace_runtime::reads::{ReadOperation, ReadResult};
#[cfg(unix)]
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

const SUBMODULE_PATH: &str = "vendor/lib";
const SUBTREE_PREFIX: &str = "vendor/tree";
const MCP_ADD_PREFIX: &str = "vendor/new-tree";
const REMOTE_FILE: &str = "library.txt";
const REMOTE_FIRST: &str = "first\n";
const REMOTE_SECOND: &str = "second\n";
const REMOTE_REF: &str = "HEAD";
const CONFIGURED_REMOTE: &str = "subtree-origin";
const PUSH_BRANCH: &str = "split-target";
const PUSH_BRANCH_REF: &str = "refs/heads/split-target";
const FIRST_COMMIT: &str = "first remote commit";
const SECOND_COMMIT: &str = "second remote commit";
const SUBPROJECT_COMMIT: &str = "record submodule";
#[cfg(unix)]
const ALIAS_PATH: &str = "alias";
#[cfg(unix)]
const ALIAS_SUBMODULE_PATH: &str = "alias/lib";
#[cfg(unix)]
const ALIAS_SUBTREE_PREFIX: &str = "alias/tree";
const TEST_GRANT: &str = "repository";
const TOOL_COUNT: usize = 12;
#[cfg(unix)]
const FAKE_DAEMON_TOKEN: [u8; 32] = [7; 32];
#[cfg(unix)]
const FAKE_GRANT_ID: &str = "subproject-grant";
#[cfg(unix)]
const FAKE_HOST_GRANT_ID: &str = "subproject-host-grant";
#[cfg(unix)]
const FAKE_REMOTE_URL: &str = "https://example.test/library.git";
#[cfg(unix)]
const EXPECTED_REMOTE_CALLS: usize = 4;

#[cfg(unix)]
struct SubprojectHandler(Arc<Mutex<Vec<&'static str>>>);

#[cfg(unix)]
impl ReadHandler for SubprojectHandler {
    type Operation = RepositoryOperation;
    type Output = RepositoryResult;

    fn session_opened(&self, _: &ServerWelcome) -> shared_errors::Result<()> {
        Ok(())
    }

    fn repository_grants(
        &self,
        welcome: &ServerWelcome,
    ) -> shared_errors::Result<Option<RepositoryGrants>> {
        Ok(Some(RepositoryGrants {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            method: CatalogMethod::RepositoryGrants,
            session_id: welcome.session_id.clone(),
            incarnation: welcome.incarnation.clone(),
            host_grant_id: RemoteGrantId::try_from(FAKE_HOST_GRANT_ID.to_owned())?,
            repositories: vec![GrantedRepository {
                grant_id: RemoteGrantId::try_from(FAKE_GRANT_ID.to_owned())?,
                label: ProtocolText::try_from(TEST_GRANT.to_owned())?,
                repository_path: "/fixture/repository".to_owned(),
            }],
        }))
    }

    fn session_closed(&self, _: &RemoteSessionId) {}

    fn resolve_grant(
        &self,
        request: &RpcRequest<RepositoryOperation>,
    ) -> shared_errors::Result<RemoteGrantId> {
        let expected = RemoteGrantId::try_from(FAKE_GRANT_ID.to_owned())?;
        if request.grant_id != expected {
            return Err(shared_errors::Error::Validation { reason: "grant mismatch".to_owned() });
        }
        Ok(expected)
    }

    fn matches_result(&self, operation: &RepositoryOperation, result: &RepositoryResult) -> bool {
        result.matches(operation)
    }

    async fn execute(
        &self,
        request: RpcRequest<RepositoryOperation>,
        _: Cancellation,
    ) -> shared_errors::Result<RepositoryResult> {
        let (name, result) = match request.params {
            RepositoryOperation::Read(ReadOperation::Submodules {}) => (
                "list_submodules",
                RepositoryResult::Read(ReadResult::Submodules(SubmoduleListing {
                    entries: Vec::new(),
                    truncation: None,
                    issues: Vec::new(),
                })),
            ),
            RepositoryOperation::Mutation(MutationOperation::AddSubtree { request }) => {
                if request.git_ref != REMOTE_REF || request.squash {
                    return Err(shared_errors::Error::Validation {
                        reason: "subtree options mismatch".to_owned(),
                    });
                }
                (
                    "add_subtree",
                    RepositoryResult::Mutation(MutationResult::AddSubtree(SubtreeEntry {
                        prefix: request.prefix,
                        split_commit: None,
                        mainline_commit: None,
                        remote_hint: Some(request.remote_url),
                        last_sync_commit: "a".repeat(40),
                    })),
                )
            }
            RepositoryOperation::Mutation(MutationOperation::PullSubtree { request }) => {
                if request.git_ref != REMOTE_REF || request.squash {
                    return Err(shared_errors::Error::Validation {
                        reason: "subtree options mismatch".to_owned(),
                    });
                }
                (
                    "pull_subtree",
                    RepositoryResult::Mutation(MutationResult::PullSubtree(SubtreeEntry {
                        prefix: request.prefix,
                        split_commit: None,
                        mainline_commit: None,
                        remote_hint: Some(request.remote_url),
                        last_sync_commit: "b".repeat(40),
                    })),
                )
            }
            _ => {
                return Err(shared_errors::Error::Validation {
                    reason: "unexpected subproject operation".to_owned(),
                });
            }
        };
        self.0.lock().unwrap().push(name);
        Ok(result)
    }
}

fn commit(repository: &Repository, path: &str, message: &str) -> Oid {
    let mut index = repository.index().unwrap();
    index.add_path(Path::new(path)).unwrap();
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let parent = repository.head().unwrap().peel_to_commit().unwrap();
    repository.commit(Some("HEAD"), &signature, &signature, message, &tree, &[&parent]).unwrap()
}

fn remote_repository() -> common::Fixture {
    let remote = common::repository();
    std::fs::write(remote.path.join(REMOTE_FILE), REMOTE_FIRST).unwrap();
    let mut index = remote.repo.index().unwrap();
    index.add_path(Path::new(REMOTE_FILE)).unwrap();
    index.write().unwrap();
    let tree = remote.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let unrelated_root =
        remote.repo.commit(None, &signature, &signature, FIRST_COMMIT, &tree, &[]).unwrap();
    remote.repo.head().unwrap().set_target(unrelated_root, FIRST_COMMIT).unwrap();
    drop(tree);
    drop(index);
    remote
}

fn submodule_repository(remote: &common::Fixture) -> common::Fixture {
    let parent = common::repository();
    let url = remote.path.to_str().unwrap();
    let mut submodule = parent.repo.submodule(url, Path::new(SUBMODULE_PATH), true).unwrap();
    std::fs::remove_dir_all(parent.path.join(SUBMODULE_PATH)).unwrap();
    Repository::clone(url, parent.path.join(SUBMODULE_PATH)).unwrap();
    submodule.add_to_index(false).unwrap();
    submodule.add_finalize().unwrap();
    drop(submodule);
    commit(&parent.repo, ".gitmodules", SUBPROJECT_COMMIT);
    parent
}

fn assert_typed_result<T: serde::de::DeserializeOwned>(
    reply: &Value,
    command: &str,
    operation: &str,
) -> T {
    assert_success(reply, command, operation);
    serde_json::from_value(reply["result"]["data"].clone()).unwrap()
}

fn assert_submodule_mutation(reply: &Value, command: &str, operation: &str, outcome: &str) {
    assert_success(reply, command, operation);
    assert_eq!(reply["result"]["data"]["path"], SUBMODULE_PATH);
    assert_eq!(reply["result"]["data"]["outcome"], outcome);
}

#[test]
fn submodule_list_inspect_init_sync_update_and_remove_share_runtime_operations() {
    let remote = remote_repository();
    let parent = submodule_repository(&remote);
    let recorded_commit = remote.repo.head().unwrap().target().unwrap();
    std::fs::remove_dir_all(parent.path.join(SUBMODULE_PATH)).unwrap();

    let (exit, listed) = json_in(&parent.path, ["submodule", "list"]);
    assert_eq!(exit, 0, "{listed}");
    let listing: SubmoduleListing = assert_typed_result(&listed, "submodule.list", "submodules");
    assert_eq!(listing.entries.len(), 1, "expected one recorded submodule");
    assert_eq!(listing.entries[0].path, SUBMODULE_PATH);
    let human = gv_in(&parent.path, ["submodule", "list"]);
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    let human = String::from_utf8(human.stdout).unwrap();
    assert!(human.contains(SUBMODULE_PATH), "{human}");
    assert!(human.contains(remote.path.to_str().unwrap()), "{human}");
    assert!(human.contains("missing"), "{human}");

    let (exit, inspected) = json_in(&parent.path, ["submodule", "inspect", SUBMODULE_PATH]);
    assert_eq!(exit, 0, "{inspected}");
    let inspection: SubmoduleInspection =
        assert_typed_result(&inspected, "submodule.inspect", "submoduleInspection");
    assert_eq!(inspection.entry.path, SUBMODULE_PATH);
    let human = gv_in(&parent.path, ["submodule", "inspect", SUBMODULE_PATH]);
    assert!(human.status.success());
    assert!(String::from_utf8(human.stdout).unwrap().contains("Checkout: missing"));

    let (exit, initialized) = json_in(&parent.path, ["submodule", "init", SUBMODULE_PATH]);
    assert_eq!(exit, 0, "{initialized}");
    assert_submodule_mutation(&initialized, "submodule.init", "initSubmodule", "initialized");
    let configured = parent.repo.config().unwrap().get_string("submodule.vendor/lib.url").unwrap();
    assert_eq!(configured, remote.path.to_str().unwrap());
    parent
        .repo
        .config()
        .unwrap()
        .set_str("submodule.vendor/lib.url", "https://example.invalid/old")
        .unwrap();
    let human = gv_in(&parent.path, ["submodule", "sync-url", SUBMODULE_PATH]);
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    assert!(String::from_utf8(human.stdout).unwrap().contains(SUBMODULE_PATH));
    let configured = git2::Config::open(&parent.repo.path().join("config"))
        .unwrap()
        .get_string("submodule.vendor/lib.url")
        .unwrap();
    assert_eq!(configured, remote.path.to_str().unwrap());
    let (exit, synced) = json_in(&parent.path, ["submodule", "sync-url", SUBMODULE_PATH]);
    assert_eq!(exit, 0, "{synced}");
    assert_submodule_mutation(&synced, "submodule.sync-url", "syncSubmoduleUrl", "urlSynchronized");

    std::fs::write(remote.path.join(REMOTE_FILE), REMOTE_SECOND).unwrap();
    let newer_commit = commit(&remote.repo, REMOTE_FILE, SECOND_COMMIT);
    assert_ne!(newer_commit, recorded_commit);
    Repository::clone(remote.path.to_str().unwrap(), parent.path.join(SUBMODULE_PATH)).unwrap();
    let child = Repository::open(parent.path.join(SUBMODULE_PATH)).unwrap();
    assert_eq!(child.head().unwrap().target(), Some(newer_commit));
    let (exit, updated) = json_in(&parent.path, ["submodule", "update", SUBMODULE_PATH]);
    assert_eq!(exit, 0, "{updated}");
    assert_submodule_mutation(
        &updated,
        "submodule.update",
        "updateSubmoduleToRecordedCommit",
        "updatedToRecordedCommit",
    );
    assert_eq!(child.head().unwrap().target(), Some(recorded_commit));
    assert_eq!(
        std::fs::read_to_string(parent.path.join(SUBMODULE_PATH).join(REMOTE_FILE)).unwrap(),
        REMOTE_FIRST
    );
    let human = gv_in(&parent.path, ["submodule", "update", SUBMODULE_PATH]);
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    assert!(String::from_utf8(human.stdout).unwrap().contains(SUBMODULE_PATH));

    let (exit, removed) = json_in(&parent.path, ["submodule", "remove", SUBMODULE_PATH]);
    assert_eq!(exit, 0, "{removed}");
    assert_submodule_mutation(&removed, "submodule.remove", "removeSubmodule", "removed");
    assert!(!parent.path.join(SUBMODULE_PATH).exists());
    let index = git2::Index::open(&parent.repo.path().join("index")).unwrap();
    assert!(index.get_path(Path::new(SUBMODULE_PATH), 0).is_none());
}

#[test]
fn submodule_update_clones_file_remote_at_recorded_pin_without_credentials() {
    let remote = remote_repository();
    let parent = common::repository();
    let url = format!("file://{}", remote.path.display());
    let mut submodule = parent.repo.submodule(&url, Path::new(SUBMODULE_PATH), true).unwrap();
    std::fs::remove_dir_all(parent.path.join(SUBMODULE_PATH)).unwrap();
    Repository::clone(&url, parent.path.join(SUBMODULE_PATH)).unwrap();
    submodule.add_to_index(false).unwrap();
    submodule.add_finalize().unwrap();
    drop(submodule);
    commit(&parent.repo, ".gitmodules", SUBPROJECT_COMMIT);
    let recorded = remote.repo.head().unwrap().target().unwrap();
    std::fs::write(remote.path.join(REMOTE_FILE), REMOTE_SECOND).unwrap();
    let newer = commit(&remote.repo, REMOTE_FILE, SECOND_COMMIT);
    assert_ne!(recorded, newer);
    std::fs::remove_dir_all(parent.path.join(SUBMODULE_PATH)).unwrap();
    let (init_exit, initialized) = json_in(&parent.path, ["submodule", "init", SUBMODULE_PATH]);
    assert_eq!(init_exit, 0, "{initialized}");

    let (exit, reply) = json_in(&parent.path, ["submodule", "update", SUBMODULE_PATH]);
    assert_eq!(exit, 0, "{reply}");
    assert_submodule_mutation(
        &reply,
        "submodule.update",
        "updateSubmoduleToRecordedCommit",
        "updatedToRecordedCommit",
    );
    let child = Repository::open(parent.path.join(SUBMODULE_PATH)).unwrap();
    assert_eq!(child.head().unwrap().target(), Some(recorded));
    assert_eq!(
        std::fs::read_to_string(parent.path.join(SUBMODULE_PATH).join(REMOTE_FILE)).unwrap(),
        REMOTE_FIRST,
    );
}

#[cfg(unix)]
#[test]
fn subproject_mutations_reject_in_repository_symlink_aliases() {
    let remote = remote_repository();
    let parent = submodule_repository(&remote);
    symlink("vendor", parent.path.join(ALIAS_PATH)).unwrap();
    let head_before = parent.repo.head().unwrap().target();
    let (exit, inspected) = json_in(&parent.path, ["submodule", "inspect", ALIAS_SUBMODULE_PATH]);
    assert_eq!(exit, 2, "{inspected}");
    assert_failure(&inspected, "validation", "invalid_input");
    let (exit, removed) = json_in(&parent.path, ["submodule", "remove", ALIAS_SUBMODULE_PATH]);
    assert_eq!(exit, 2, "{removed}");
    assert_failure(&removed, "validation", "invalid_input");
    assert_eq!(parent.repo.head().unwrap().target(), head_before);
    assert!(parent.path.join(SUBMODULE_PATH).exists());
    assert!(parent.repo.index().unwrap().get_path(Path::new(SUBMODULE_PATH), 0).is_some());

    let subtree = common::repository();
    let mut config = subtree.repo.config().unwrap();
    config.set_str("user.name", common::AUTHOR).unwrap();
    config.set_str("user.email", common::EMAIL).unwrap();
    drop(config);
    std::fs::create_dir(subtree.path.join("vendor")).unwrap();
    symlink("vendor", subtree.path.join(ALIAS_PATH)).unwrap();
    let url = remote.path.to_str().unwrap();
    let head_before = subtree.repo.head().unwrap().target();
    let (exit, added) =
        json_in(&subtree.path, ["subtree", "add", ALIAS_SUBTREE_PREFIX, url, REMOTE_REF]);
    assert_eq!(exit, 2, "{added}");
    assert_failure(&added, "validation", "invalid_input");
    assert_eq!(subtree.repo.head().unwrap().target(), head_before);
    assert!(!subtree.path.join(SUBTREE_PREFIX).exists());

    let (exit, added) = json_in(&subtree.path, ["subtree", "add", SUBTREE_PREFIX, url, REMOTE_REF]);
    assert_eq!(exit, 0, "{added}");
    std::fs::write(remote.path.join(REMOTE_FILE), REMOTE_SECOND).unwrap();
    commit(&remote.repo, REMOTE_FILE, SECOND_COMMIT);
    let head_before = subtree.repo.head().unwrap().target();
    let (exit, pulled) =
        json_in(&subtree.path, ["subtree", "pull", ALIAS_SUBTREE_PREFIX, url, REMOTE_REF]);
    assert_eq!(exit, 2, "{pulled}");
    assert_failure(&pulled, "validation", "invalid_input");
    assert_eq!(subtree.repo.head().unwrap().target(), head_before);
    assert_eq!(
        std::fs::read_to_string(subtree.path.join(SUBTREE_PREFIX).join(REMOTE_FILE)).unwrap(),
        REMOTE_FIRST
    );
}

#[test]
fn subtree_add_and_pull_show_local_source_in_human_output_and_return_typed_entries() {
    let remote = remote_repository();
    let parent = common::repository();
    let human_parent = common::repository();
    let squash_parent = common::repository();
    let mut config = parent.repo.config().unwrap();
    config.set_str("user.name", common::AUTHOR).unwrap();
    config.set_str("user.email", common::EMAIL).unwrap();
    drop(config);
    let mut config = human_parent.repo.config().unwrap();
    config.set_str("user.name", common::AUTHOR).unwrap();
    config.set_str("user.email", common::EMAIL).unwrap();
    drop(config);
    let mut config = squash_parent.repo.config().unwrap();
    config.set_str("user.name", common::AUTHOR).unwrap();
    config.set_str("user.email", common::EMAIL).unwrap();
    drop(config);
    let url = remote.path.to_str().unwrap();

    let (exit, squashed) = json_in(
        &squash_parent.path,
        ["subtree", "add", SUBTREE_PREFIX, url, REMOTE_REF, "--squash"],
    );
    assert_eq!(exit, 0, "{squashed}");
    let squashed: SubtreeEntry = assert_typed_result(&squashed, "subtree.add", "addSubtree");
    assert_eq!(squashed.prefix, SUBTREE_PREFIX);
    assert!(squashed.mainline_commit.is_none());

    let human = gv_in(&human_parent.path, ["subtree", "add", SUBTREE_PREFIX, url, REMOTE_REF]);
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    let human = String::from_utf8(human.stdout).unwrap();
    assert!(human.contains(SUBTREE_PREFIX), "{human}");
    assert!(human.contains(&format!("from {url} at")), "{human}");

    let (exit, added) = json_in(&parent.path, ["subtree", "add", SUBTREE_PREFIX, url, REMOTE_REF]);
    assert_eq!(exit, 0, "{added}");
    let added: SubtreeEntry = assert_typed_result(&added, "subtree.add", "addSubtree");
    assert_eq!(added.prefix, SUBTREE_PREFIX);
    assert_eq!(
        std::fs::read_to_string(parent.path.join(SUBTREE_PREFIX).join(REMOTE_FILE)).unwrap(),
        REMOTE_FIRST
    );

    let (exit, listed) = json_in(&parent.path, ["subtree", "list"]);
    assert_eq!(exit, 0, "{listed}");
    let listing: SubtreeListing = assert_typed_result(&listed, "subtree.list", "subtrees");
    assert_eq!(listing.entries.len(), 1, "expected one discovered subtree");
    assert_eq!(listing.entries[0].prefix, SUBTREE_PREFIX);
    let human = gv_in(&parent.path, ["subtree", "list"]);
    assert!(human.status.success());
    assert!(String::from_utf8(human.stdout).unwrap().contains(SUBTREE_PREFIX));

    std::fs::write(remote.path.join(REMOTE_FILE), REMOTE_SECOND).unwrap();
    let remote_tip = commit(&remote.repo, REMOTE_FILE, SECOND_COMMIT);
    let human = gv_in(&human_parent.path, ["subtree", "pull", SUBTREE_PREFIX, url, REMOTE_REF]);
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    let human = String::from_utf8(human.stdout).unwrap();
    assert!(human.contains(SUBTREE_PREFIX), "{human}");
    assert!(human.contains(&format!("from {url} at")), "{human}");
    let (exit, pulled) =
        json_in(&parent.path, ["subtree", "pull", SUBTREE_PREFIX, url, REMOTE_REF]);
    assert_eq!(exit, 0, "{pulled}");
    let pulled: SubtreeEntry = assert_typed_result(&pulled, "subtree.pull", "pullSubtree");
    assert_ne!(pulled.last_sync_commit, added.last_sync_commit);
    assert_eq!(pulled.split_commit.as_deref(), Some(remote_tip.to_string().as_str()));
    assert_eq!(
        std::fs::read_to_string(parent.path.join(SUBTREE_PREFIX).join(REMOTE_FILE)).unwrap(),
        REMOTE_SECOND
    );
}

#[test]
fn subtree_push_publishes_the_prefix_history_to_a_file_remote_branch() {
    let remote = remote_repository();
    let parent = common::repository();
    let mut config = parent.repo.config().unwrap();
    config.set_str("user.name", common::AUTHOR).unwrap();
    config.set_str("user.email", common::EMAIL).unwrap();
    drop(config);
    let url = remote.path.to_str().unwrap();
    let (exit, added) = json_in(&parent.path, ["subtree", "add", SUBTREE_PREFIX, url, REMOTE_REF]);
    assert_eq!(exit, 0, "{added}");

    let destination_directory = tempfile::tempdir().unwrap();
    let destination = Repository::init_bare(destination_directory.path()).unwrap();
    let destination_url = destination_directory.path().to_str().unwrap();
    assert!(destination.find_reference(PUSH_BRANCH_REF).is_err());

    let (exit, pushed) = json_in(
        &parent.path,
        ["subtree", "push", "--prefix", SUBTREE_PREFIX, destination_url, "--branch", PUSH_BRANCH],
    );
    assert_eq!(exit, 0, "{pushed}");
    let outcome: shared_types::SubtreePushOutcome =
        assert_typed_result(&pushed, "subtree.push", "pushSubtree");
    let commit = outcome.split_commit;
    let tip = destination.find_reference(PUSH_BRANCH_REF).unwrap().peel_to_commit().unwrap();
    assert_eq!(tip.id().to_string(), commit);
    assert!(tip.tree().unwrap().get_name(REMOTE_FILE).is_some());
}

#[test]
fn subtree_push_accepts_a_configured_remote_name() {
    let remote = remote_repository();
    let parent = common::repository();
    let mut config = parent.repo.config().unwrap();
    config.set_str("user.name", common::AUTHOR).unwrap();
    config.set_str("user.email", common::EMAIL).unwrap();
    drop(config);
    let url = remote.path.to_str().unwrap();
    let (exit, added) = json_in(&parent.path, ["subtree", "add", SUBTREE_PREFIX, url, REMOTE_REF]);
    assert_eq!(exit, 0, "{added}");

    let destination_directory = tempfile::tempdir().unwrap();
    let destination = Repository::init_bare(destination_directory.path()).unwrap();
    parent.repo.remote(CONFIGURED_REMOTE, destination_directory.path().to_str().unwrap()).unwrap();

    let (exit, pushed) = json_in(
        &parent.path,
        ["subtree", "push", "--prefix", SUBTREE_PREFIX, CONFIGURED_REMOTE, "--branch", PUSH_BRANCH],
    );
    assert_eq!(exit, 0, "{pushed}");
    assert!(destination.find_reference(PUSH_BRANCH_REF).is_ok());
}

#[test]
fn subprojects_reject_unsafe_paths_and_missing_remote_without_mutation() {
    let fixture = common::repository();
    let original_head = fixture.repo.head().unwrap().target();
    for arguments in [
        vec!["submodule", "init", "../outside"],
        vec!["submodule", "remove", "../outside"],
        vec!["subtree", "add", "../outside", "missing", REMOTE_REF],
    ] {
        let (exit, reply) = json_in(&fixture.path, arguments);
        assert_eq!(exit, 2, "{reply}");
        assert_failure(&reply, "validation", "invalid_input");
    }
    for arguments in [
        vec!["subtree", "add", SUBTREE_PREFIX, "", REMOTE_REF],
        vec!["subtree", "pull", SUBTREE_PREFIX, "", REMOTE_REF],
    ] {
        let (exit, reply) = json_in(&fixture.path, arguments);
        assert_eq!(exit, 2, "{reply}");
        assert_failure(&reply, "validation", "invalid_input");
    }
    let (exit, missing) =
        json_in(&fixture.path, ["subtree", "add", SUBTREE_PREFIX, "missing", REMOTE_REF]);
    assert_ne!(exit, 0, "{missing}");
    assert_eq!(missing["status"], "failure", "{missing}");
    assert!(missing["code"].as_str().is_some());
    assert_eq!(fixture.repo.head().unwrap().target(), original_head);
    assert!(!fixture.path.join(SUBTREE_PREFIX).exists());

    std::fs::write(
        fixture.path.join(".gitmodules"),
        "[submodule \"missing\"]\n\tpath = vendor/missing\n",
    )
    .unwrap();
    let (exit, listed) = json_in(&fixture.path, ["submodule", "list"]);
    assert_eq!(exit, 0, "{listed}");
    let listing: SubmoduleListing = assert_typed_result(&listed, "submodule.list", "submodules");
    assert_eq!(listing.entries.len(), 1, "expected one declared submodule");
    let human = gv_in(&fixture.path, ["submodule", "list"]);
    assert!(human.status.success());
    assert!(String::from_utf8(human.stdout).unwrap().contains("unavailable"));
    let (exit, missing) = json_in(&fixture.path, ["submodule", "init", "vendor/missing"]);
    assert_eq!(exit, 4, "{missing}");
    assert_failure(&missing, "submodule_url_unusable", "refused");
}

#[test]
fn subproject_commands_route_remote_targets_without_opening_a_local_repository() {
    let runtime = tempfile::tempdir().unwrap();
    for arguments in [
        vec!["submodule", "list"],
        vec!["submodule", "inspect", SUBMODULE_PATH],
        vec!["submodule", "init", SUBMODULE_PATH],
        vec!["submodule", "sync-url", SUBMODULE_PATH],
        vec!["submodule", "update", SUBMODULE_PATH],
        vec!["submodule", "remove", SUBMODULE_PATH],
        vec!["subtree", "list"],
        vec!["subtree", "add", SUBTREE_PREFIX, "missing", REMOTE_REF],
        vec!["subtree", "pull", SUBTREE_PREFIX, "missing", REMOTE_REF],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(runtime.path())
            .args(["--grant", TEST_GRANT, "--json"])
            .args(arguments)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(4));
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_failure(&reply, "credential_file", "refused");
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn granted_remote_target_shows_network_subtree_source_and_routes_subprojects() {
    let runtime = tempfile::tempdir().unwrap();
    std::fs::write(runtime.path().join("token"), FAKE_DAEMON_TOKEN).unwrap();
    let listener = UnixListener::bind(runtime.path().join("gitvane.sock")).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = RemoteServer::new(
        SubprojectHandler(Arc::clone(&seen)),
        AuthSecret::from_bytes(FAKE_DAEMON_TOKEN),
        RemoteIncarnationId::try_from("subproject-fixture".to_owned()).unwrap(),
        ProtocolText::try_from("subproject-fixture".to_owned()).unwrap(),
        TransportLimits::default(),
    )
    .unwrap();
    let serving = tokio::spawn(async move {
        for _ in 0..EXPECTED_REMOTE_CALLS {
            let (stream, _) = listener.accept().await.unwrap();
            server.serve_private_stream(stream).await.unwrap();
        }
    });

    let read = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--remote")
        .arg(runtime.path())
        .args(["--grant", TEST_GRANT, "--json", "submodule", "list"])
        .output()
        .unwrap();
    assert_eq!(read.status.code(), Some(0), "{}", String::from_utf8_lossy(&read.stderr));
    let read: Value = serde_json::from_slice(&read.stdout).unwrap();
    let listing: SubmoduleListing = assert_typed_result(&read, "submodule.list", "submodules");
    assert!(listing.entries.is_empty());

    let write = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--remote")
        .arg(runtime.path())
        .args([
            "--grant",
            TEST_GRANT,
            "--json",
            "subtree",
            "add",
            SUBTREE_PREFIX,
            FAKE_REMOTE_URL,
            REMOTE_REF,
        ])
        .output()
        .unwrap();
    assert_eq!(write.status.code(), Some(0), "{}", String::from_utf8_lossy(&write.stderr));
    let write: Value = serde_json::from_slice(&write.stdout).unwrap();
    let entry: SubtreeEntry = assert_typed_result(&write, "subtree.add", "addSubtree");
    assert_eq!(entry.prefix, SUBTREE_PREFIX);
    assert_eq!(entry.remote_hint.as_deref(), Some(FAKE_REMOTE_URL));
    for action in ["add", "pull"] {
        let write = Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(runtime.path())
            .args([
                "--grant",
                TEST_GRANT,
                "subtree",
                action,
                SUBTREE_PREFIX,
                FAKE_REMOTE_URL,
                REMOTE_REF,
            ])
            .output()
            .unwrap();
        assert_eq!(write.status.code(), Some(0), "{}", String::from_utf8_lossy(&write.stderr));
        let human = String::from_utf8(write.stdout).unwrap();
        assert!(human.contains(&format!("from {FAKE_REMOTE_URL} at")), "{human}");
    }
    serving.await.unwrap();
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        &["list_submodules", "add_subtree", "add_subtree", "pull_subtree"]
    );
}

#[test]
fn mcp_advertises_and_executes_all_subproject_commands() {
    let fixture = common::repository();
    let mut child = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    input.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n").unwrap();
    input.flush().unwrap();
    let mut line = String::new();
    assert!(output.read_line(&mut line).unwrap() > 0);
    let listed: Value = serde_json::from_str(&line).unwrap();
    let tools = listed["result"]["tools"].as_array().unwrap();
    let subproject_tools: Vec<_> = tools
        .iter()
        .filter(|tool| {
            tool["name"]
                .as_str()
                .is_some_and(|name| name.starts_with("submodule.") || name.starts_with("subtree."))
        })
        .collect();
    assert_eq!(subproject_tools.len(), TOOL_COUNT, "{listed}");
    for name in [
        "submodule.list",
        "submodule.inspect",
        "submodule.init",
        "submodule.sync-url",
        "submodule.update",
        "submodule.log",
        "submodule.checkout",
        "submodule.remove",
        "subtree.list",
        "subtree.add",
        "subtree.pull",
        "subtree.push",
    ] {
        assert!(tools.iter().any(|tool| tool["name"] == name), "missing {name}");
    }
    let request = json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "subtree.list", "arguments": {}}
    });
    input.write_all(serde_json::to_string(&request).unwrap().as_bytes()).unwrap();
    input.write_all(b"\n").unwrap();
    input.flush().unwrap();
    line.clear();
    assert!(output.read_line(&mut line).unwrap() > 0);
    let response: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(response["result"]["isError"], false, "{response}");
    assert_success(&response["result"]["structuredContent"], "subtree.list", "subtrees");
    let request = json!({
        "jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {
            "name": "subtree.add",
            "arguments": {
                "prefix": "../outside",
                "remote_url": "missing",
                "git_ref": REMOTE_REF
            }
        }
    });
    input.write_all(serde_json::to_string(&request).unwrap().as_bytes()).unwrap();
    input.write_all(b"\n").unwrap();
    input.flush().unwrap();
    line.clear();
    assert!(output.read_line(&mut line).unwrap() > 0);
    let response: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(response["result"]["isError"], true, "{response}");
    assert_failure(&response["result"]["structuredContent"], "validation", "invalid_input");
    assert!(!fixture.temp.path().join("outside").exists());
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[test]
fn local_mcp_submodule_update_refuses_ungranted_clone_source() {
    let source = remote_repository();
    let destination = submodule_repository(&source);
    std::fs::remove_dir_all(destination.path.join(SUBMODULE_PATH)).unwrap();
    destination
        .repo
        .config()
        .unwrap()
        .set_str("submodule.vendor/lib.url", source.path.to_str().unwrap())
        .unwrap();
    let original_head = destination.repo.head().unwrap().target();
    let mut child = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&destination.path)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let request = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {
            "name": "submodule.update",
            "arguments": {"path": SUBMODULE_PATH}
        }
    });
    input.write_all(serde_json::to_string(&request).unwrap().as_bytes()).unwrap();
    input.write_all(b"\n").unwrap();
    input.flush().unwrap();
    let mut line = String::new();
    assert!(output.read_line(&mut line).unwrap() > 0);
    let response: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(response["result"]["isError"], true, "{response}");
    assert_failure(
        &response["result"]["structuredContent"],
        "repository_not_in_session",
        "refused",
    );
    drop(input);
    assert!(child.wait().unwrap().success());
    assert_eq!(destination.repo.head().unwrap().target(), original_head);
    assert!(!destination.path.join(SUBMODULE_PATH).exists());
}

#[test]
fn local_mcp_subtree_mutations_refuse_ungranted_local_sources() {
    let destination = common::repository();
    let source = common::repository();
    let mut config = destination.repo.config().unwrap();
    config.set_str("user.name", common::AUTHOR).unwrap();
    config.set_str("user.email", common::EMAIL).unwrap();
    drop(config);
    let local = source.path.to_str().unwrap();
    git_engine::add_subtree_with_remote(
        destination.path.to_str().unwrap(),
        &shared_types::SubtreeAddRequest {
            prefix: SUBTREE_PREFIX.to_owned(),
            remote_url: local.to_owned(),
            git_ref: REMOTE_REF.to_owned(),
            squash: true,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap();
    std::fs::write(source.path.join(common::TRACKED), REMOTE_SECOND).unwrap();
    commit(&source.repo, common::TRACKED, SECOND_COMMIT);
    destination.repo.remote("local-source", source.path.to_str().unwrap()).unwrap();
    let original_head = destination.repo.head().unwrap().target();
    let original_file =
        std::fs::read(destination.path.join(SUBTREE_PREFIX).join(common::TRACKED)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&destination.path)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let file_url = format!("file://{local}");
    for (name, remote_url) in [
        ("subtree.add", local),
        ("subtree.pull", local),
        ("subtree.add", file_url.as_str()),
        ("subtree.pull", "local-source"),
    ] {
        let prefix = if name == "subtree.add" { MCP_ADD_PREFIX } else { SUBTREE_PREFIX };
        let request = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {
                "name": name,
                "arguments": {
                    "prefix": prefix,
                    "remote_url": remote_url,
                    "git_ref": REMOTE_REF
                }
            }
        });
        input.write_all(serde_json::to_string(&request).unwrap().as_bytes()).unwrap();
        input.write_all(b"\n").unwrap();
        input.flush().unwrap();
        let mut line = String::new();
        assert!(output.read_line(&mut line).unwrap() > 0);
        let response: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["result"]["isError"], true, "{response}");
        assert_failure(
            &response["result"]["structuredContent"],
            "subtree_mutation_refused",
            "refused",
        );
    }
    drop(input);
    assert!(child.wait().unwrap().success());
    assert_eq!(destination.repo.head().unwrap().target(), original_head);
    assert!(!destination.path.join(MCP_ADD_PREFIX).exists());
    assert_eq!(
        std::fs::read(destination.path.join(SUBTREE_PREFIX).join(common::TRACKED)).unwrap(),
        original_file
    );
}
