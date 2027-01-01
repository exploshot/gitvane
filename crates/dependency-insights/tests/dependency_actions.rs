use std::collections::BTreeMap;

use dependency_insights::bump::{plan_bump, transitive_refusal};
use dependency_insights::inventory::inventory_with_direct;
use dependency_insights::revision::analyze;
use dependency_insights::tree::{Documents, dependency_paths, dependency_tree};
use dependency_insights::usage::{Declarations, UsageIndex, UsageMatcher};
use shared_errors::{DependencyInsightsRejection, Error};
use shared_types::dependency_actions::UsageKind;
use shared_types::{
    DependencyIdentity, DependencyInsight, DependencyRelation, Ecosystem, LockRewriteBlocker,
};

const REGISTRY: &str = "registry+https://github.com/rust-lang/crates.io-index";
const OID: &str = "0000000000000000000000000000000000000000";
const MANIFEST: &str =
    "[package]\nname = \"app\"\nversion = \"1.0.0\"\n\n[dependencies]\nserde = \"1\"\n";
const MANIFEST_PATH: &str = "Cargo.toml";
const LOCK_PATH: &str = "Cargo.lock";

fn lock() -> String {
    format!(
        "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"1.0.0\"\ndependencies = [\"serde\"]\n\n\
         [[package]]\nname = \"serde\"\nversion = \"1.0.100\"\nsource = \"{REGISTRY}\"\ndependencies = [\"serde_derive\"]\n\n\
         [[package]]\nname = \"serde_derive\"\nversion = \"1.0.100\"\nsource = \"{REGISTRY}\"\n"
    )
}

fn documents(manifest: &str) -> Documents {
    BTreeMap::from([
        (MANIFEST_PATH.to_owned(), manifest.as_bytes().to_vec()),
        (LOCK_PATH.to_owned(), lock().into_bytes()),
    ])
}

fn serde_row(manifest: &str) -> DependencyInsight {
    let (rows, _) = analyze(&documents(manifest), &[Ecosystem::CratesIo]).expect("analyze");
    assert!(!rows.is_empty());
    rows.into_iter().find(|row| row.identity.name == "serde").expect("serde row")
}

fn refusal(error: Error) -> DependencyInsightsRejection {
    match error {
        Error::DependencyInsights { reason } => reason,
        other => panic!("unexpected error {other:?}"),
    }
}

#[test]
fn tree_lists_direct_and_transitive_nodes_with_edges() {
    let inventory = inventory_with_direct(documents(MANIFEST), &[Ecosystem::CratesIo], OID)
        .expect("inventory")
        .inventory;
    let view = dependency_tree(&inventory, MANIFEST_PATH, &Documents::new()).expect("tree");
    assert!(view.nodes.len() >= 2);
    assert!(!view.roots.is_empty());
    assert!(view.nodes.iter().any(|node| node.depth > 0));
    assert!(view.nodes.iter().any(|node| !node.children.is_empty()));
    assert!(
        view.nodes
            .iter()
            .all(|node| node.children.iter().all(|child| (*child as usize) < view.nodes.len()))
    );
}

#[test]
fn where_used_paths_run_root_first_to_the_transitive_package() {
    let inventory = inventory_with_direct(documents(MANIFEST), &[Ecosystem::CratesIo], OID)
        .expect("inventory")
        .inventory;
    let node = inventory
        .nodes
        .iter()
        .find(|node| {
            node.identity.name == "serde_derive"
                && matches!(node.relation, DependencyRelation::Transitive { .. })
        })
        .expect("serde_derive node");
    let paths = dependency_paths(&inventory, &node.identity).expect("paths");
    assert!(!paths.is_empty());
    assert!(paths.iter().all(|path| path.hops.len() >= 2));
    assert!(
        paths.iter().all(|path| path.hops.last().is_some_and(|hop| hop.name == "serde_derive"))
    );
}

#[test]
fn rust_usage_classifies_imports_paths_and_reexports() {
    let identity = serde_row(MANIFEST).identity;
    let matcher = UsageMatcher::new(&identity).expect("matcher");
    let samples = [
        ("src/lib.rs", "use serde::Serialize;", UsageKind::Import),
        ("src/lib.rs", "pub use serde::Deserialize;", UsageKind::Reexport),
        ("src/lib.rs", "let value = serde::to_string();", UsageKind::Path),
    ];
    for (_, line, kind) in samples {
        let (_, found, text) = matcher.classify(line).expect(line);
        assert_eq!(found, kind);
        assert_eq!(text, line);
    }
    let mut index = UsageIndex::new([&identity], samples.len());
    for path in ["target/debug/x.rs", "README.md", "src/lib.rs"] {
        index.visit(path, b"use serde::Serialize;");
    }
    let (hits, _) = index.usages(&identity, None).expect("slot");
    assert_eq!(hits.iter().map(|hit| hit.path.as_str()).collect::<Vec<_>>(), ["src/lib.rs"]);
    assert!(matcher.classify("let value = preserde::run();").is_none());
    let (_, kind, _) = matcher.classify("pub(crate) use serde::Serialize;").expect("path");
    assert_eq!(kind, UsageKind::Path);
    let users = DependencyIdentity { name: "users".to_owned(), ..identity.clone() };
    let (_, kind, _) = UsageMatcher::new(&users)
        .expect("users")
        .classify("let a = users::id();")
        .expect("users path");
    assert_eq!(kind, UsageKind::Path);
}

#[test]
fn npm_usage_classifies_require_and_import() {
    let identity = DependencyIdentity {
        ecosystem: Ecosystem::Npm,
        name: "left-pad".to_owned(),
        ..serde_row(MANIFEST).identity
    };
    let matcher = UsageMatcher::new(&identity).expect("matcher");
    let (_, kind, _) = matcher.classify("import x from 'left-pad';").expect("import");
    assert_eq!(kind, UsageKind::Import);
    let (_, kind, _) = matcher.classify("const x = require('left-pad/lib');").expect("require");
    assert_eq!(kind, UsageKind::Require);
    let mut index = UsageIndex::new([&identity], 1);
    index.visit("node_modules/a.js", b"require('left-pad')");
    assert!(index.usages(&identity, None).expect("slot").0.is_empty());
}

#[test]
fn npm_usage_belongs_to_the_version_of_the_nearest_declaring_package() {
    let declared = |manifest: &str| DependencyIdentity {
        ecosystem: Ecosystem::Npm,
        name: "left-pad".to_owned(),
        manifest_path: manifest.to_owned(),
        ..serde_row(MANIFEST).identity
    };
    let (root, member) = (declared("package.json"), declared("web/package.json"));
    let mut declarations = Declarations::default();
    declarations.add(&root, Some("1.0.0"));
    declarations.add(&member, Some("2.0.0"));
    let mut index = UsageIndex::new([&root], 2).declared_by(declarations);
    for path in ["web/a.js", "tools/b.js"] {
        index.visit(path, b"require('left-pad')");
    }
    let found = |version| {
        let (hits, _) = index.usages(&root, Some(version)).expect("slot");
        hits.iter().map(|hit| hit.path.as_str()).collect::<Vec<_>>()
    };
    assert_eq!(found("1.0.0"), ["tools/b.js"]);
    assert_eq!(found("2.0.0"), ["web/a.js"]);
}

#[test]
fn python_uses_belong_to_the_manifest_once_versions_differ() {
    let declared = |manifest: &str| DependencyIdentity {
        ecosystem: Ecosystem::PyPi,
        name: "requests".to_owned(),
        manifest_path: manifest.to_owned(),
        ..serde_row(MANIFEST).identity
    };
    let (root, member) = (declared("requirements.txt"), declared("web/requirements.txt"));
    let mut declarations = Declarations::default();
    declarations.add(&root, Some("1.0.0"));
    declarations.add(&member, Some("2.0.0"));
    assert!(!declarations.version_unclear(&root));
    let mut index = UsageIndex::new([&root], 2).declared_by(declarations);
    for path in ["web/a.py", "tools/b.py"] {
        index.visit(path, b"import requests");
    }
    let (hits, _) = index.usages(&root, Some("2.0.0")).expect("slot");
    assert_eq!(hits.iter().map(|hit| hit.path.as_str()).collect::<Vec<_>>(), ["web/a.py"]);
    let mut mixed = Declarations::default();
    mixed.add(&root, Some("1.0.0"));
    mixed.add(&root, Some("2.0.0"));
    assert!(mixed.version_unclear(&root));
}

#[test]
fn vendored_copies_and_other_files_are_not_read() {
    let select = UsageIndex::new([&serde_row(MANIFEST).identity], 1).selector();
    assert!(select("crates/app/src/lib.rs"));
    for path in ["vendor/serde/src/lib.rs", "a/vendor/b.rs", "Cargo.lock", "icon.png", "a.py"] {
        assert!(!select(path), "{path}");
    }
}

#[test]
fn bump_rewrites_only_the_declared_requirement() {
    let row = serde_row(MANIFEST);
    let plan = plan_bump(&row, MANIFEST, "1.5.0").expect("plan");
    assert_eq!(plan.files.len(), 1);
    let file = &plan.files[0];
    assert_eq!(file.path, MANIFEST_PATH);
    assert_eq!(file.preimage.as_deref(), Some(MANIFEST));
    assert_eq!(file.content, MANIFEST.replace("serde = \"1\"", "serde = \"1.5.0\""));
    assert_eq!(plan.lockfile, LockRewriteBlocker::ResolutionChanges);
    assert!(plan.validated().is_ok());
}

#[test]
fn bump_refuses_a_target_that_is_not_newer() {
    let row = serde_row(MANIFEST);
    for target in ["1.0.100", "1.0.50", "0.9.0"] {
        let error = plan_bump(&row, MANIFEST, target).expect_err(target);
        assert!(matches!(refusal(error), DependencyInsightsRejection::BumpTargetNotNewer { .. }));
    }
}

#[test]
fn bump_refuses_a_manifest_that_moved_since_the_inventory() {
    let row = serde_row(MANIFEST);
    let moved = format!("# header\n{MANIFEST}");
    let error = plan_bump(&row, &moved, "1.5.0").expect_err("stale span");
    assert!(matches!(refusal(error), DependencyInsightsRejection::BumpPlanInvalid { .. }));
}

#[test]
fn bump_refuses_a_complex_requirement() {
    let complex = MANIFEST.replace("serde = \"1\"", "serde = \">=1, <2\"");
    let row = serde_row(&complex);
    let error = plan_bump(&row, &complex, "1.5.0").expect_err("complex");
    assert!(matches!(refusal(error), DependencyInsightsRejection::BumpPlanInvalid { .. }));
}

#[test]
fn bump_of_a_transitive_package_needs_a_resolver() {
    let error = transitive_refusal(LOCK_PATH, "serde_derive");
    assert!(matches!(refusal(error), DependencyInsightsRejection::LockfileNeedsResolver { .. }));
}

#[test]
fn cargo_tree_uses_local_workspace_licenses_without_assigning_them_to_registry_packages() {
    let root = format!(
        "{MANIFEST}\n[workspace]\nmembers = ['local']\n[workspace.package]\nlicense = 'MIT'\n"
    );
    let lock = format!(
        "version = 4\n[[package]]\nname = 'app'\nversion = '1.0.0'\ndependencies = ['serde']\n\
         [[package]]\nname = 'serde'\nversion = '1.0.100'\nsource = '{REGISTRY}'\ndependencies = ['local']\n\
         [[package]]\nname = 'local'\nversion = '1.0.0'\n"
    );
    let documents = BTreeMap::from([
        (MANIFEST_PATH.to_owned(), root.into_bytes()),
        (LOCK_PATH.to_owned(), lock.into_bytes()),
        (
            "local/Cargo.toml".to_owned(),
            b"[package]\nname = 'local'\nversion = '1.0.0'\nlicense.workspace = true\n".to_vec(),
        ),
    ]);
    let inventory =
        inventory_with_direct(documents, &[Ecosystem::CratesIo], OID).expect("inventory").inventory;
    let tree = dependency_tree(&inventory, MANIFEST_PATH, &Documents::new()).expect("tree");
    assert_eq!(tree.nodes.len(), 2);
    let local =
        tree.nodes.iter().find(|node| node.identity.name == "local").expect("local package");
    assert_eq!(local.license.as_deref(), Some("MIT"));
    let registry =
        tree.nodes.iter().find(|node| node.identity.name == "serde").expect("registry package");
    assert_eq!(registry.license, None);
}

#[test]
fn tree_keeps_every_edge_of_a_diamond_with_a_cycle() {
    let manifest = "[package]\nname = \"app\"\nversion = \"1.0.0\"\n\n\
                    [dependencies]\na = \"1\"\nb = \"1\"\n";
    let package = |name: &str, dependencies: &str| {
        format!(
            "[[package]]\nname = \"{name}\"\nversion = \"1.0.0\"\nsource = \"{REGISTRY}\"\n\
             dependencies = [{dependencies}]\n\n"
        )
    };
    let lock = format!(
        "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"1.0.0\"\n\
         dependencies = [\"a\", \"b\"]\n\n{}{}{}{}",
        package("a", "\"c\""),
        package("b", "\"d\""),
        package("c", "\"d\""),
        package("d", "\"a\", \"c\""),
    );
    let documents = BTreeMap::from([
        (MANIFEST_PATH.to_owned(), manifest.as_bytes().to_vec()),
        (LOCK_PATH.to_owned(), lock.into_bytes()),
    ]);
    let inventory =
        inventory_with_direct(documents, &[Ecosystem::CratesIo], OID).expect("inventory").inventory;
    let view = dependency_tree(&inventory, MANIFEST_PATH, &Documents::new()).expect("tree");
    let name = |position: u32| view.nodes[position as usize].identity.name.as_str();
    let edges: Vec<_> = view
        .nodes
        .iter()
        .flat_map(|node| {
            node.children.iter().map(|&child| (node.identity.name.as_str(), name(child)))
        })
        .collect();
    assert_eq!(view.nodes.len(), 4);
    assert_eq!(edges, [("a", "c"), ("b", "d"), ("c", "d"), ("d", "a"), ("d", "c")]);
    let used: Vec<_> =
        inventory.nodes.iter().map(|node| (&*node.identity.name, node.used_by)).collect();
    assert_eq!(used, [("a", 2), ("b", 1), ("c", 2), ("d", 2)]);
    let target = inventory.nodes.iter().find(|node| node.identity.name == "a").expect("a");
    let ways: Vec<Vec<String>> = dependency_paths(&inventory, &target.identity)
        .expect("paths")
        .into_iter()
        .map(|path| path.hops.into_iter().map(|hop| hop.name).collect())
        .collect();
    assert_eq!(ways, [vec!["a"], vec!["b", "d", "a"]]);
}

#[test]
fn every_manifest_that_brings_a_package_in_is_recorded_once_resolved() {
    let root = "[package]\nname = \"app\"\nversion = \"1.0.0\"\n\n\
                [workspace]\nmembers = [\"m\"]\n\n[dependencies]\na = \"1\"\n";
    let member = "[package]\nname = \"m\"\nversion = \"1.0.0\"\n\n[dependencies]\nd = \"1\"\n";
    let package = |name: &str, dependencies: &str| {
        format!(
            "[[package]]\nname = \"{name}\"\nversion = \"1.0.0\"\nsource = \"{REGISTRY}\"\n\
             dependencies = [{dependencies}]\n\n"
        )
    };
    let lock = format!(
        "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"1.0.0\"\ndependencies = [\"a\"]\n\n\
         [[package]]\nname = \"m\"\nversion = \"1.0.0\"\ndependencies = [\"d\"]\n\n{}{}{}{}",
        package("a", "\"b\""),
        package("b", "\"t\""),
        package("d", "\"t\""),
        package("t", ""),
    );
    let documents = BTreeMap::from([
        (MANIFEST_PATH.to_owned(), root.as_bytes().to_vec()),
        ("m/Cargo.toml".to_owned(), member.as_bytes().to_vec()),
        (LOCK_PATH.to_owned(), lock.into_bytes()),
    ]);
    let inventory =
        inventory_with_direct(documents, &[Ecosystem::CratesIo], OID).expect("inventory").inventory;
    assert_eq!(inventory.manifests, [MANIFEST_PATH, "m/Cargo.toml"]);
    let used: Vec<_> = inventory
        .nodes
        .iter()
        .map(|node| (&*node.identity.name, node.used_in.as_slice()))
        .collect();
    assert_eq!(used.len(), 4);
    for expected in [("a", &[0][..]), ("b", &[0][..]), ("d", &[1][..]), ("t", &[0, 1][..])] {
        assert!(used.contains(&expected), "{expected:?} in {used:?}");
    }
    let target = inventory.nodes.iter().find(|node| node.identity.name == "t").expect("t");
    let ways: Vec<Vec<String>> = dependency_paths(&inventory, &target.identity)
        .expect("paths")
        .into_iter()
        .map(|path| {
            let manifest = path.hops.first().map(|hop| hop.manifest_path.clone());
            manifest.into_iter().chain(path.hops.into_iter().map(|hop| hop.name)).collect()
        })
        .collect();
    assert_eq!(ways, [vec!["m/Cargo.toml", "d", "t"], vec![MANIFEST_PATH, "a", "b", "t"]]);
}
