use std::collections::{BTreeMap, BTreeSet};

use dependency_insights::inventory::{diff_inventories, inventory_with_direct};
use dependency_insights::revision;
use shared_types::{
    DependencyInventory, DependencyNode, DependencyNotice, DependencyRelation, Ecosystem,
    PackageSource,
};

const REGISTRY: &str = "registry+https://github.com/rust-lang/crates.io-index";
const OID: &str = "0000000000000000000000000000000000000000";

fn cargo_documents(manifest_deps: &str, lock: &str) -> BTreeMap<String, Vec<u8>> {
    BTreeMap::from([
        (
            "Cargo.toml".to_owned(),
            format!("[package]\nname='app'\nversion='1.0.0'\n[dependencies]\n{manifest_deps}\n")
                .into_bytes(),
        ),
        ("Cargo.lock".to_owned(), lock.as_bytes().to_vec()),
    ])
}

fn transitive(nodes: &[DependencyNode]) -> Vec<&DependencyNode> {
    nodes
        .iter()
        .filter(|node| matches!(node.relation, DependencyRelation::Transitive { .. }))
        .collect()
}

fn inventory(
    documents: BTreeMap<String, Vec<u8>>,
    ecosystems: &[Ecosystem],
    revision_oid: &str,
) -> shared_errors::Result<DependencyInventory> {
    inventory_with_direct(documents, ecosystems, revision_oid).map(|locked| locked.inventory)
}

fn cargo_inventory(documents: BTreeMap<String, Vec<u8>>) -> DependencyInventory {
    inventory(documents, &[Ecosystem::CratesIo], OID).expect("lockfile edges must resolve")
}

fn registry_package(name: &str, version: &str, dependencies: &[&str]) -> String {
    let dependencies = dependencies
        .iter()
        .map(|dependency| format!("'{dependency}'"))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "[[package]]\nname = '{name}'\nversion = '{version}'\nsource = '{REGISTRY}'\ndependencies = [{dependencies}]\n"
    )
}

#[test]
fn v1_lockfile_matches_git_edge_without_the_precise_revision() {
    let lock = format!(
        "[root]\nname = 'app'\nversion = '1.0.0'\ndependencies = ['serde 1.0.0 ({REGISTRY})']\n\n\
         [[package]]\nname = 'serde'\nversion = '1.0.0'\nsource = '{REGISTRY}'\n\
         dependencies = ['gitdep 0.1.0 (git+https://example.test/o/gitdep?branch=x)']\n\n\
         [[package]]\nname = 'gitdep'\nversion = '0.1.0'\n\
         source = 'git+https://example.test/o/gitdep?branch=x#0123456789abcdef0123456789abcdef01234567'\n\n\
         [metadata]\n'checksum serde 1.0.0 ({REGISTRY})' = 'abc'\n"
    );
    let result = cargo_inventory(cargo_documents("serde='1'", &lock));
    let deep = transitive(&result.nodes);
    let expected_transitive = 1;
    assert_eq!(result.nodes.len(), expected_transitive + 1);
    assert_eq!(deep.len(), expected_transitive);
    assert_eq!(deep[0].identity.name, "gitdep");
    assert_eq!(deep[0].identity.source, PackageSource::Git);
    assert_eq!(deep[0].resolved_version, "0.1.0");
}

#[test]
fn v3_lockfile_keeps_same_name_and_version_from_registry_and_git_apart() {
    let lock = format!(
        "version = 3\n[[package]]\nname = 'app'\nversion = '1.0.0'\ndependencies = ['a']\n\n{}\
         [[package]]\nname = 'dup'\nversion = '1.0.0'\n\
         source = 'git+https://example.test/o/dup#fedcba9876543210fedcba9876543210fedcba98'\n\n{}",
        registry_package(
            "a",
            "1.0.0",
            &[&format!("dup 1.0.0 ({REGISTRY})"), "dup 1.0.0 (git+https://example.test/o/dup)",]
        ),
        registry_package("dup", "1.0.0", &[]),
    );
    let result = cargo_inventory(cargo_documents("a='1'", &lock));
    let deep = transitive(&result.nodes);
    let sources: BTreeSet<PackageSource> = deep.iter().map(|node| node.identity.source).collect();
    assert!(!deep.is_empty());
    assert_eq!(deep.len(), 2);
    assert_eq!(sources, BTreeSet::from([PackageSource::Registry, PackageSource::Git]));
    assert!(deep.iter().all(|node| node.identity.name == "dup"));
}

#[test]
fn versionless_and_name_version_edges_resolve_to_the_only_match() {
    let lock = format!(
        "version = 3\n[[package]]\nname = 'app'\nversion = '1.0.0'\ndependencies = ['a']\n\n{}{}{}{}",
        registry_package("a", "1.0.0", &["b", "c 2.0.0"]),
        registry_package("b", "1.0.0", &[]),
        registry_package("c", "1.0.0", &[]),
        registry_package("c", "2.0.0", &[]),
    );
    let result = cargo_inventory(cargo_documents("a='1'", &lock));
    let deep = transitive(&result.nodes);
    let found: BTreeSet<(&str, &str)> = deep
        .iter()
        .map(|node| (node.identity.name.as_str(), node.resolved_version.as_str()))
        .collect();
    assert!(!deep.is_empty());
    assert_eq!(deep.len(), 2);
    assert_eq!(found, BTreeSet::from([("b", "1.0.0"), ("c", "2.0.0")]));
}

#[test]
fn unresolvable_edge_is_a_typed_notice() {
    let lock = format!(
        "version = 3\n[[package]]\nname = 'app'\nversion = '1.0.0'\ndependencies = ['a']\n\n{}",
        registry_package("a", "1.0.0", &["missing"]),
    );
    let documents = cargo_documents("a='1'", &lock);
    let locked = inventory_with_direct(documents, &[Ecosystem::CratesIo], OID).expect("loads");
    assert!(!locked.direct.is_empty());
    assert!(locked.direct.iter().all(|row| row.resolved.is_none()));
    assert!(matches!(
        locked.notices.as_slice(),
        [DependencyNotice::UnreadableLockfile { lockfile, .. }] if lockfile == "Cargo.lock"
    ));
}

#[test]
fn npm_v3_lockfile_walks_hoisted_edges() {
    let documents = BTreeMap::from([
        ("package.json".to_owned(), br#"{"dependencies":{"left":"1.0.0"}}"#.to_vec()),
        (
            "package-lock.json".to_owned(),
            br#"{"lockfileVersion":3,"packages":{"":{"dependencies":{"left":"1.0.0"}},"node_modules/left":{"version":"1.0.0","resolved":"https://registry.npmjs.org/left/-/left-1.0.0.tgz","dependencies":{"right":"2.0.0"}},"node_modules/right":{"version":"2.0.0","resolved":"https://registry.npmjs.org/right/-/right-2.0.0.tgz"}}}"#
                .to_vec(),
        ),
        (".npmrc".to_owned(), b"save-exact=true\n".to_vec()),
    ]);
    let result = inventory(documents, &[Ecosystem::Npm], OID).expect("npm lockfile resolves");
    let deep = transitive(&result.nodes);
    assert_eq!(result.nodes.len(), 2);
    assert_eq!(deep.len(), 1);
    assert_eq!(deep[0].identity.name, "right");
    assert_eq!(deep[0].resolved_version, "2.0.0");
}

const PNPM_V9_LOCK: &str = "lockfileVersion: '9.0'\nimporters:\n  .:\n    dependencies:\n      left:\n        specifier: 1.0.0\n        version: 1.0.0\npackages:\n  left@1.0.0:\n    resolution: {integrity: sha512-left}\n  right@2.0.0:\n    resolution: {integrity: sha512-right}\nsnapshots:\n  left@1.0.0:\n    dependencies:\n      right: 2.0.0\n  right@2.0.0: {}\n";

#[test]
fn pnpm_v9_snapshot_walks_the_transitive_edge_to_its_direct_parent() {
    let documents = BTreeMap::from([
        ("package.json".to_owned(), br#"{"dependencies":{"left":"1.0.0"}}"#.to_vec()),
        ("pnpm-lock.yaml".to_owned(), PNPM_V9_LOCK.as_bytes().to_vec()),
        (".npmrc".to_owned(), b"save-exact=true\n".to_vec()),
    ]);
    let result = inventory(documents, &[Ecosystem::Npm], OID).expect("pnpm lockfile resolves");
    let deep = transitive(&result.nodes);
    assert_eq!(result.nodes.len(), 2);
    assert_eq!(deep.len(), 1);
    assert_eq!(deep[0].identity.name, "right");
    assert_eq!(deep[0].resolved_version, "2.0.0");
    let DependencyRelation::Transitive { depth, parents } = &deep[0].relation else {
        panic!("relation must be transitive");
    };
    assert_eq!(*depth, 1);
    assert_eq!(parents.len(), 1);
    assert_eq!(parents[0].name, "left");
    assert_eq!(parents[0].version.as_deref(), Some("1.0.0"));
}

fn two_version_documents(low: &str, high: &str) -> BTreeMap<String, Vec<u8>> {
    let lock = format!(
        "version = 3\n[[package]]\nname = 'app'\nversion = '1.0.0'\ndependencies = ['a', 'b']\n\n{}{}{}{}",
        registry_package("a", "1.0.0", &[&format!("x {low}")]),
        registry_package("b", "1.0.0", &[&format!("x {high}")]),
        registry_package("x", low, &[]),
        registry_package("x", high, &[]),
    );
    cargo_documents("a='1'\nb='1'", &lock)
}

fn diffed(
    base: BTreeMap<String, Vec<u8>>,
    head: BTreeMap<String, Vec<u8>>,
) -> shared_errors::Result<(
    DependencyInventory,
    DependencyInventory,
    shared_types::DependencyInventoryDiff,
)> {
    let base_rows = revision::analyze(&base, &[Ecosystem::CratesIo]).map(|(rows, _)| rows)?;
    let head_rows = revision::analyze(&head, &[Ecosystem::CratesIo]).map(|(rows, _)| rows)?;
    let base_inventory = cargo_inventory(base);
    let head_inventory = cargo_inventory(head);
    let diff =
        diff_inventories((&base_inventory, &base_rows), (&head_inventory, &head_rows), None)?;
    Ok((base_inventory, head_inventory, diff))
}

#[test]
fn diff_pairs_each_version_of_a_crate_locked_twice() {
    let (base, head, diff) =
        diffed(two_version_documents("0.8.5", "0.9.9"), two_version_documents("0.8.6", "0.10.0"))
            .expect("diff");
    let base_x = base.nodes.iter().filter(|node| node.identity.name == "x").count();
    let head_x = head.nodes.iter().filter(|node| node.identity.name == "x").count();
    assert_eq!(base_x, 2);
    assert_eq!(head_x, 2);
    let pairs: Vec<(&str, &str)> = diff
        .changed
        .iter()
        .filter_map(|change| Some((change.from.as_deref()?, change.to.as_deref()?)))
        .collect();
    assert!(!pairs.is_empty());
    assert_eq!(pairs, vec![("0.8.5", "0.8.6"), ("0.9.9", "0.10.0")]);
}

#[test]
fn diff_pairs_a_version_that_is_not_semver_instead_of_dropping_it() {
    let (base, mut head, _) =
        diffed(two_version_documents("0.8.5", "0.9.9"), two_version_documents("0.8.6", "0.10.0"))
            .expect("diff");
    let mut renamed = 0;
    for node in head.nodes.iter_mut().filter(|node| node.identity.name == "x") {
        node.resolved_version = "not-semver".to_owned();
        renamed += 1;
    }
    assert_eq!(renamed, 2);
    let diff =
        diff_inventories((&base, &[]), (&head, &[]), None).expect("non-semver versions are paired");
    assert!(!diff.changed.is_empty());
    assert_eq!(diff.changed.len(), renamed);
}

#[test]
fn path_package_wins_the_versioned_edge_over_a_registry_twin() {
    let lock = format!(
        "version = 3\n[[package]]\nname = 'app'\nversion = '1.0.0'\ndependencies = ['a']\n\n{}\
         [[package]]\nname = 'foo'\nversion = '1.0.0'\n\n{}",
        registry_package("a", "1.0.0", &["foo 1.0.0"]),
        registry_package("foo", "1.0.0", &[]),
    );
    let result = cargo_inventory(cargo_documents("a='1'", &lock));
    let deep = transitive(&result.nodes);
    assert!(!deep.is_empty());
    assert_eq!(deep.len(), 1);
    assert_eq!(deep[0].identity.name, "foo");
    assert_eq!(deep[0].identity.source, PackageSource::Path);
}

#[test]
fn v1_edge_drops_the_default_branch_query_of_a_git_source() {
    let lock = format!(
        "[root]\nname = 'app'\nversion = '1.0.0'\ndependencies = ['serde 1.0.0 ({REGISTRY})']\n\n\
         [[package]]\nname = 'serde'\nversion = '1.0.0'\nsource = '{REGISTRY}'\n\
         dependencies = ['gitdep 0.1.0 (git+https://example.test/o/gitdep)']\n\n\
         [[package]]\nname = 'gitdep'\nversion = '0.1.0'\n\
         source = 'git+https://example.test/o/gitdep?branch=master#0123456789abcdef0123456789abcdef01234567'\n"
    );
    let result = cargo_inventory(cargo_documents("serde='1'", &lock));
    let deep = transitive(&result.nodes);
    assert!(!deep.is_empty());
    assert_eq!(deep.len(), 1);
    assert_eq!(deep[0].identity.name, "gitdep");
    assert_eq!(deep[0].identity.source, PackageSource::Git);
}

fn npm_v1_documents(manifest: &str, lock: &str) -> BTreeMap<String, Vec<u8>> {
    BTreeMap::from([
        ("package.json".to_owned(), manifest.as_bytes().to_vec()),
        ("package-lock.json".to_owned(), lock.as_bytes().to_vec()),
        (".npmrc".to_owned(), b"save-exact=true\n".to_vec()),
    ])
}

#[test]
fn npm_v1_alias_keeps_its_subtree() {
    let documents = npm_v1_documents(
        r#"{"dependencies":{"alias":"npm:y@1.0.0"}}"#,
        r#"{"lockfileVersion":1,"dependencies":{"alias":{"version":"npm:y@1.0.0","resolved":"https://registry.npmjs.org/y/-/y-1.0.0.tgz","requires":{"z":"2.0.0"}},"z":{"version":"2.0.0","resolved":"https://registry.npmjs.org/z/-/z-2.0.0.tgz"}}}"#,
    );
    let result = inventory(documents, &[Ecosystem::Npm], OID).expect("alias lockfile resolves");
    let deep = transitive(&result.nodes);
    assert_eq!(result.nodes.len(), 2);
    assert_eq!(deep.len(), 1);
    assert_eq!(deep[0].identity.name, "z");
}

#[test]
fn npm_v1_git_version_node_keeps_its_subtree() {
    let documents = npm_v1_documents(
        r#"{"dependencies":{"left":"1.0.0"}}"#,
        r#"{"lockfileVersion":1,"dependencies":{"left":{"version":"1.0.0","resolved":"https://registry.npmjs.org/left/-/left-1.0.0.tgz","requires":{"gitdep":"git+https://example.test/r.git"}},"gitdep":{"version":"git+https://example.test/r.git#0123456789abcdef0123456789abcdef01234567","requires":{"leaf":"3.0.0"}},"leaf":{"version":"3.0.0","resolved":"https://registry.npmjs.org/leaf/-/leaf-3.0.0.tgz"}}}"#,
    );
    let result = inventory(documents, &[Ecosystem::Npm], OID).expect("git version resolves");
    let names: BTreeSet<&str> =
        transitive(&result.nodes).iter().map(|node| node.identity.name.as_str()).collect();
    assert!(!names.is_empty());
    assert_eq!(names, BTreeSet::from(["gitdep", "leaf"]));
    assert!(
        transitive(&result.nodes)
            .iter()
            .filter(|node| node.identity.name == "gitdep")
            .all(|node| node.identity.source == PackageSource::Git)
    );
}

#[test]
fn npm_v1_overlong_version_skips_the_node_and_marks_truncation() {
    let long = "x".repeat(300);
    let lock = format!(
        r#"{{"lockfileVersion":1,"dependencies":{{"left":{{"version":"1.0.0","resolved":"https://registry.npmjs.org/left/-/left-1.0.0.tgz","requires":{{"far":"{long}"}}}},"far":{{"version":"{long}"}}}}}}"#
    );
    let documents = npm_v1_documents(r#"{"dependencies":{"left":"1.0.0"}}"#, &lock);
    let result = inventory(documents, &[Ecosystem::Npm], OID).expect("overlong node is skipped");
    assert!(result.truncated);
    assert!(transitive(&result.nodes).is_empty());
}

#[test]
fn npm_v1_tarball_url_direct_dependency_is_accepted() {
    let url = "https://example.test/t/-/t-1.0.0.tgz";
    let documents = npm_v1_documents(
        &format!(r#"{{"dependencies":{{"t":"{url}"}}}}"#),
        &format!(r#"{{"lockfileVersion":1,"dependencies":{{"t":{{"version":"{url}"}}}}}}"#),
    );
    let rows = revision::analyze(&documents, &[Ecosystem::Npm])
        .map(|(rows, _)| rows)
        .expect("tarball dependency");
    assert_eq!(rows.len(), 1);
    assert!(rows[0].resolved.is_none());
}
