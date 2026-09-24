mod common;

use common::{assert_failure, assert_success, json_in};
use gitvane_cli::reply::{Failure, Reply, EXIT_CREDENTIAL};
use shared_types::remote_protocol::{
    JsonRpcVersion, ProtocolText, RemoteGrantId, RemoteIncarnationId, RemoteSessionId, RequestId,
    RpcErrorResponse, RpcFailure, RpcFailureCode, REMOTE_PROTOCOL_VERSION,
};
use std::path::{Path, PathBuf};

fn init_bare_remote(root: &Path, name: &str) -> PathBuf {
    let bare_path = root.join(name);
    git2::Repository::init_bare(&bare_path).unwrap();
    bare_path
}

fn add_remote(repo: &git2::Repository, name: &str, bare_path: &Path) {
    repo.remote(name, bare_path.to_str().unwrap()).unwrap();
}

fn commit_in_bare(bare: &git2::Repository, branch: &str, parent: git2::Oid) -> git2::Oid {
    let mut builder = bare.treebuilder(None).unwrap();
    let blob = bare.blob(b"advanced\n").unwrap();
    builder.insert("advance.txt", blob, 0o100644).unwrap();
    let tree = bare.find_tree(builder.write().unwrap()).unwrap();
    let parent_commit = bare.find_commit(parent).unwrap();
    let signature = git2::Signature::now("Remote fixture", "remote@example.invalid").unwrap();
    bare.commit(
        Some(&format!("refs/heads/{branch}")),
        &signature,
        &signature,
        "advance",
        &tree,
        &[&parent_commit],
    )
    .unwrap()
}

#[test]
fn push_publishes_a_new_branch() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "push-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);

    let (exit, reply) = json_in(&fixture.path, ["push", "origin", &branch]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "push", "push");
    let outcome = &reply["result"]["data"];
    assert_eq!(outcome["remoteName"], "origin");
    assert_eq!(outcome["branchName"], branch);
    assert_eq!(outcome["localOid"], fixture.head.to_string());

    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    let published = bare.find_reference(&format!("refs/heads/{branch}")).unwrap();
    assert_eq!(published.target(), Some(fixture.head));
}

#[test]
fn push_with_set_upstream_populates_tracking_ref_and_upstream_config() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "upstream-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);

    let (exit, reply) = json_in(&fixture.path, ["push", "origin", &branch, "--set-upstream"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "push", "push");

    let repo = git2::Repository::open(&fixture.path).unwrap();
    let tracking = repo
        .find_reference(&format!("refs/remotes/origin/{branch}"))
        .unwrap_or_else(|error| panic!("expected populated tracking ref: {error}"));
    assert_eq!(tracking.target(), Some(fixture.head));
    let local = repo.find_branch(&branch, git2::BranchType::Local).unwrap();
    let upstream = local.upstream().unwrap_or_else(|error| panic!("expected upstream: {error}"));
    assert_eq!(upstream.get().name(), Some(format!("refs/remotes/origin/{branch}").as_str()));
}

#[test]
fn fetch_updates_remote_tracking_refs() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "fetch-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    let seed = json_in(&fixture.path, ["push", "origin", &branch]);
    assert_eq!(seed.0, 0, "{}", seed.1);

    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    let advanced = commit_in_bare(&bare, &branch, fixture.head);

    let (exit, reply) = json_in(&fixture.path, ["fetch", "origin", "--prune"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "fetch", "fetch");
    let updates = reply["result"]["data"]["updates"].as_array().unwrap();
    assert!(!updates.is_empty(), "expected at least 1 ref update, got {}", updates.len());
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0]["newOid"], advanced.to_string());

    let repo = git2::Repository::open(&fixture.path).unwrap();
    let tracking = repo.find_reference(&format!("refs/remotes/origin/{branch}")).unwrap();
    assert_eq!(tracking.target(), Some(advanced));
}

#[test]
fn pull_fast_forwards_the_current_branch() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "pull-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    let seed = json_in(&fixture.path, ["push", "origin", &branch, "--set-upstream"]);
    assert_eq!(seed.0, 0, "{}", seed.1);

    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    let advanced = commit_in_bare(&bare, &branch, fixture.head);
    let refreshed = json_in(&fixture.path, ["fetch", "origin"]);
    assert_eq!(refreshed.0, 0, "{}", refreshed.1);

    let (exit, reply) = json_in(&fixture.path, ["pull", "--policy", "fast-forward-only"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "pull", "pull");
    let outcome = &reply["result"]["data"];
    assert_eq!(outcome["status"], "fastForwarded");
    assert_eq!(outcome["headOid"], advanced.to_string());

    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert_eq!(repo.head().unwrap().target(), Some(advanced));
}

#[test]
fn push_delete_removes_the_remote_branch() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "delete-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    let seed = json_in(&fixture.path, ["push", "origin", &branch]);
    assert_eq!(seed.0, 0, "{}", seed.1);

    let (exit, reply) = json_in(
        &fixture.path,
        ["push", "origin", &branch, "--delete", "--expected-remote-oid", &fixture.head.to_string()],
    );
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "push.delete", "deleteRemoteBranch");
    assert_eq!(reply["result"]["data"]["deletedRemoteOid"], fixture.head.to_string());

    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    assert!(bare.find_reference(&format!("refs/heads/{branch}")).is_err());
}

#[test]
fn fetch_from_a_missing_filesystem_remote_is_refused_as_invalid_input() {
    let fixture = common::repository();
    let missing = fixture.temp.path().join("does-not-exist.git");
    add_remote(&fixture.repo, "origin", &missing);

    let (exit, reply) = json_in(&fixture.path, ["fetch", "origin"]);
    assert_eq!(exit, 2, "{reply}");
    assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn daemon_host_credential_refusal_maps_to_typed_cli_json_and_exit() {
    let response = RpcErrorResponse {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: RemoteSessionId::try_from("credential-session".to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from("credential-incarnation".to_owned()).unwrap(),
        id: RequestId::new(1).unwrap(),
        grant_id: RemoteGrantId::try_from("credential-grant".to_owned()).unwrap(),
        error: RpcFailure {
            code: RpcFailureCode::HostCredentialUnavailable,
            message: ProtocolText::try_from("Remote host credentials are unavailable".to_owned())
                .unwrap(),
            data: None,
        },
    };
    let failure = Failure::from_rpc(response);
    assert_eq!(failure.exit_code(), EXIT_CREDENTIAL);
    let reply: serde_json::Value =
        serde_json::from_str(&Reply::failure(&failure).to_json().unwrap()).unwrap();
    assert_failure(&reply, "remote_host_credential_unavailable", "credential");
    assert_eq!(reply["message"], "Remote host credentials are unavailable");
}
