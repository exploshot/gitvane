use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;

use serde_json::Value;

#[test]
fn workspace_dependency_closure_has_no_desktop_or_provider_dependency() {
    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version=1", "--no-deps", "--locked", "--offline"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let metadata: Value = serde_json::from_slice(&output.stdout).unwrap();
    let packages: BTreeMap<&str, &Value> = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|package| (package["name"].as_str().unwrap(), package))
        .collect();
    assert!(packages.len() > 4);
    let mut visited = BTreeSet::new();
    let mut dependencies = BTreeSet::new();
    let mut pending = vec!["workspace-runtime"];
    while let Some(name) = pending.pop() {
        if !visited.insert(name) {
            continue;
        }
        let package = packages.get(name).expect("workspace dependency must resolve");
        for dependency in package["dependencies"].as_array().unwrap() {
            if dependency["kind"].as_str() == Some("dev") {
                continue;
            }
            let dependency_name = dependency["name"].as_str().unwrap();
            dependencies.insert(dependency_name);
            if packages.contains_key(dependency_name) {
                pending.push(dependency_name);
            }
        }
    }
    assert!(visited.len() >= 5, "runtime, engine, store and shared crates must be visited");
    assert!(dependencies.len() > visited.len());
    let forbidden: Vec<_> = dependencies
        .iter()
        .filter(|name| {
            matches!(**name, "ngg" | "providers" | "keyring" | "wry" | "tao" | "gtk")
                || name.starts_with("tauri")
        })
        .collect();
    assert!(forbidden.is_empty(), "headless boundary breached: {forbidden:?}");
}
