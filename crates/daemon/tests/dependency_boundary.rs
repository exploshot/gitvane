use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;

#[test]
fn resolved_daemon_feature_closure_excludes_desktop_and_keyring_packages() {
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
    assert!(packages.len() > 20);
    let root = packages.iter().find(|(_, package)| package["name"] == "gitvane-daemon").unwrap().0;
    let mut pending = vec![*root];
    let mut visited = BTreeSet::new();
    let mut names = BTreeSet::new();
    let mut offenders = Vec::new();
    while let Some(id) = pending.pop() {
        if !visited.insert(id) {
            continue;
        }
        let package = packages.get(id).unwrap();
        let node = nodes.get(id).unwrap();
        let name = package["name"].as_str().unwrap();
        names.insert(name);
        if matches!(
            name,
            "ngg"
                | "providers"
                | "keyring"
                | "wry"
                | "tao"
                | "gtk"
                | "gtk-sys"
                | "webkit2gtk"
                | "webkit2gtk-sys"
        ) || name.starts_with("tauri")
        {
            offenders.push(format!("{name}: {}", node["features"]));
        }
        for dependency in node["deps"].as_array().unwrap() {
            if dependency["dep_kinds"].as_array().unwrap().iter().any(|kind| kind["kind"] != "dev")
            {
                pending.push(dependency["pkg"].as_str().unwrap());
            }
        }
    }
    for expected in [
        "gitvane-daemon",
        "daemon-binding",
        "workspace-runtime",
        "providers-remote",
        "git-engine",
        "agents",
        "store",
        "tokio",
    ] {
        assert!(names.contains(expected), "missing resolved package {expected}");
    }
    assert!(visited.len() > 20);
    assert!(offenders.is_empty(), "resolved headless closure violation: {offenders:?}");
}
