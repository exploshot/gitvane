use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;

#[test]
fn resolved_core_dependency_closure_excludes_tauri() {
    let target = if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            "aarch64-apple-darwin"
        } else {
            "x86_64-apple-darwin"
        }
    } else if cfg!(target_env = "musl") {
        if cfg!(target_arch = "aarch64") {
            "aarch64-unknown-linux-musl"
        } else {
            "x86_64-unknown-linux-musl"
        }
    } else if cfg!(target_arch = "aarch64") {
        "aarch64-unknown-linux-gnu"
    } else {
        "x86_64-unknown-linux-gnu"
    };
    let output = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--format-version=1",
            "--locked",
            "--offline",
            "--filter-platform",
            target,
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let metadata: Value = serde_json::from_slice(&output.stdout).unwrap();
    let packages: BTreeMap<&str, &Value> = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|package| (package["id"].as_str().unwrap(), package))
        .collect();
    let nodes: BTreeMap<&str, &Value> = metadata["resolve"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| (node["id"].as_str().unwrap(), node))
        .collect();
    let root = packages.iter().find(|(_, package)| package["name"] == "gitvane-core").unwrap().0;
    let mut pending = vec![*root];
    let mut visited = BTreeSet::new();
    let mut offenders = Vec::new();
    while let Some(id) = pending.pop() {
        if !visited.insert(id) {
            continue;
        }
        let package = packages.get(id).unwrap();
        let node = nodes.get(id).unwrap();
        let name = package["name"].as_str().unwrap();
        if name.starts_with("tauri") {
            offenders.push(format!("{name}: {}", node["features"]));
        }
        for dependency in node["deps"].as_array().unwrap() {
            pending.push(dependency["pkg"].as_str().unwrap());
        }
    }
    assert!(visited.len() > 1, "resolved core dependency closure is empty");
    assert!(offenders.is_empty(), "resolved core closure contains Tauri: {offenders:?}");
}

#[test]
fn cli_pr_sync_finishes_without_starting_a_background_review_precompute() {
    let cli_sync = include_str!("../../cli/src/commands/pr.rs");
    let shared_sync = include_str!("../src/cli_provider.rs");
    assert!(cli_sync.contains("block_on(linked.sync(&sql, &connection))"));
    assert!(shared_sync.contains("provider_adapter::sync_pull_requests_for_adapter("));
    assert!(!cli_sync.contains("review_precompute"));
    assert!(!shared_sync.contains("review_precompute"));
}
