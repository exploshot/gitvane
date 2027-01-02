use std::collections::{BTreeMap, BTreeSet};

use dependency_insights::inventory::{diff_inventories, inventory_with_direct};
use dependency_insights::revision;
use shared_types::{
    DependencyInventory, DependencyNode, DependencyNotice, DependencyRelation, Ecosystem,
    PackageSource,
};

const REGISTRY: &str = "registry+https://github.com/rust-lang/crates.io-index";
const OID: &str = "0000000000000000000000000000000000000000";

#[test]
fn registry_licenses_come_from_local_cargo_sources() {
    let home = tempfile::tempdir().expect("cargo home");
    for (name, license) in [("license_fixture_a", "MIT"), ("license_fixture_b", "Apache-2.0")] {
        let package =
            home.path().join(format!("registry/src/index.crates.io-fixture/{name}-1.0.0"));
        std::fs::create_dir_all(&package).expect("package directory");
        std::fs::write(package.join("Cargo.toml"), format!("[package]\nlicense='{license}'"))
            .expect("manifest");
    }
    let linked = home.path().join("linked-home");
    std::os::unix::fs::symlink(home.path(), &linked).expect("cargo home symlink");
    for (registry, license) in [
        ("aaa-private-registry", "GPL-3.0"),
        ("github.com-fixture", "BSD-2-Clause"),
        ("index.crates.io-z", "BSD-3-Clause"),
    ] {
        let package = home.path().join(format!("registry/src/{registry}/license_fixture_a-1.0.0"));
        std::fs::create_dir_all(&package).expect("other registry package");
        std::fs::write(package.join("Cargo.toml"), format!("[package]\nlicense='{license}'"))
            .expect("other manifest");
    }
    std::fs::write(home.path().join("registry/src/github.com-000-file"), "not a directory")
        .expect("registry file");
    let lock = format!(
        "version=3\n[[package]]\nname='app'\nversion='1.0.0'\ndependencies=['license_fixture_a']\n{}{}",
        registry_package("license_fixture_a", "1.0.0", &["license_fixture_b"]),
        registry_package("license_fixture_b", "1.0.0", &[]),
    );
    let mut locked = inventory_with_direct(
        cargo_documents("renamed={package='license_fixture_a',version='1'}", &lock),
        &[Ecosystem::CratesIo],
        OID,
    )
    .expect("inventory");
    locked.notices.extend(
        dependency_insights::locate::local_cargo_licenses(&mut locked.inventory, &linked, &|| {
            Ok(())
        })
        .expect("local licenses"),
    );
    assert_eq!(locked.inventory.nodes.len(), 2);
    let direct = locked
        .inventory
        .nodes
        .iter()
        .find(|node| node.identity.name == "license_fixture_a")
        .expect("renamed direct dependency");
    assert_eq!(direct.license.as_deref(), Some("BSD-2-Clause"));
    let child = locked
        .inventory
        .nodes
        .iter()
        .find(|node| node.identity.name == "license_fixture_b")
        .expect("transitive dependency");
    assert_eq!(child.license.as_deref(), Some("Apache-2.0"));
    assert!(locked.notices.is_empty());
}

#[test]
fn unsafe_or_unavailable_cargo_sources_leave_licenses_unknown() {
    let home = tempfile::tempdir().expect("cargo home");
    let outside = tempfile::tempdir().expect("outside registry");
    std::fs::write(outside.path().join("Cargo.toml"), "[package]\nlicense='MIT'")
        .expect("outside manifest");
    let lock = format!(
        "version=3\n[[package]]\nname='app'\nversion='1.0.0'\ndependencies=['unsafe_license_a']\n{}{}{}{}{}",
        registry_package(
            "unsafe_license_a",
            "1.0.0",
            &["unsafe_license_b", "unsafe_license_c", "unsafe_license_d", "unsafe_license_e"]
        ),
        registry_package("unsafe_license_b", "1.0.0", &[]),
        registry_package("unsafe_license_c", "1.0.0", &[]),
        registry_package("unsafe_license_d", "1.0.0", &[]),
        registry_package("unsafe_license_e", "1.0.0", &[]),
    );
    let mut locked = inventory_with_direct(
        cargo_documents("unsafe_license_a='1'", &lock),
        &[Ecosystem::CratesIo],
        OID,
    )
    .expect("inventory");
    locked.notices.extend(
        dependency_insights::locate::local_cargo_licenses(
            &mut locked.inventory,
            home.path(),
            &|| Ok(()),
        )
        .expect("local licenses"),
    );
    assert_eq!(locked.inventory.nodes.len(), 5);
    assert!(locked.inventory.nodes.iter().all(|node| node.license.is_none()));
    let registry = home.path().join("registry/src/index.crates.io-fixture");
    for name in ["unsafe_license_b", "unsafe_license_c", "unsafe_license_d", "unsafe_license_e"] {
        std::fs::create_dir_all(registry.join(format!("{name}-1.0.0"))).expect("package directory");
    }
    std::os::unix::fs::symlink(outside.path(), registry.join("unsafe_license_a-1.0.0"))
        .expect("package symlink");
    std::os::unix::fs::symlink(
        outside.path().join("Cargo.toml"),
        registry.join("unsafe_license_b-1.0.0/Cargo.toml"),
    )
    .expect("manifest symlink");
    std::fs::write(registry.join("unsafe_license_c-1.0.0/Cargo.toml"), "[")
        .expect("broken manifest");
    std::fs::write(
        registry.join("unsafe_license_d-1.0.0/Cargo.toml"),
        "[package]\nlicense-file='LICENSE'",
    )
    .expect("license file manifest");
    std::fs::write(
        registry.join("unsafe_license_e-1.0.0/Cargo.toml"),
        format!(
            "[package]\nlicense='{}'",
            "x".repeat(shared_types::MAX_DEPENDENCY_LICENSE_BYTES + 1)
        ),
    )
    .expect("oversized license");
    let mut hostile = locked.inventory.nodes[0].clone();
    hostile.identity.name = "../escape".to_owned();
    locked.inventory.nodes.push(hostile.clone());
    hostile.identity.name = "unsafe_license_a".to_owned();
    hostile.resolved_version = "../../escape".to_owned();
    locked.inventory.nodes.push(hostile);
    locked.notices.extend(
        dependency_insights::locate::local_cargo_licenses(
            &mut locked.inventory,
            home.path(),
            &|| Ok(()),
        )
        .expect("local licenses"),
    );
    assert_eq!(locked.inventory.nodes.len(), 7);
    assert!(locked.inventory.nodes.iter().all(|node| node.license.is_none()));
    assert_eq!(locked.notices.len(), 1);
    assert!(matches!(&locked.notices[0], DependencyNotice::UnreadableLicenses { packages: 6, .. }));
}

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
    assert_eq!(deep[0].relation, DependencyRelation::Transitive { depth: 1 });
    assert_eq!(deep[0].used_by, 1);
    let left = result.nodes.iter().find(|node| node.identity.name == "left").expect("left");
    let required: Vec<_> = left.requires.iter().map(|it| (&*it.name, &*it.version)).collect();
    assert_eq!(required, [("right", "2.0.0")]);
}

const PNPM_V9_MIXED_LOCK: &str = "lockfileVersion: '9.0'\nimporters:\n  .:\n    dependencies:\n      left:\n        specifier: 1.0.0\n        version: 1.0.0\npackages:\n  left@1.0.0:\n    resolution: {integrity: sha512-left}\n  packed@1.0.0:\n    resolution: {tarball: https://npm.corp.test/packed-1.0.0.tgz}\nsnapshots:\n  left@1.0.0:\n    dependencies:\n      width-cjs: string-width@4.2.3\n      '@corp/inner': 1.0.0\n      packed: 1.0.0\n  string-width@4.2.3: {}\n  '@corp/inner@1.0.0': {}\n  packed@1.0.0: {}\n";

#[test]
fn pnpm_edges_keep_aliases_and_private_registries_and_report_a_miss() {
    let read = |lock: &str| {
        let documents = BTreeMap::from([
            ("package.json".to_owned(), br#"{"dependencies":{"left":"1.0.0"}}"#.to_vec()),
            ("pnpm-lock.yaml".to_owned(), lock.as_bytes().to_vec()),
            (".npmrc".to_owned(), b"@corp:registry=https://npm.corp.test/\n".to_vec()),
        ]);
        inventory(documents, &[Ecosystem::Npm], OID).expect("pnpm lockfile resolves")
    };
    let result = read(PNPM_V9_MIXED_LOCK);
    let found: BTreeMap<&str, (&str, PackageSource)> = transitive(&result.nodes)
        .into_iter()
        .map(|node| {
            (node.identity.name.as_str(), (node.resolved_version.as_str(), node.identity.source))
        })
        .collect();
    assert_eq!(
        found,
        BTreeMap::from([
            ("@corp/inner", ("1.0.0", PackageSource::PrivateRegistry)),
            ("packed", ("1.0.0", PackageSource::PrivateRegistry)),
            ("string-width", ("4.2.3", PackageSource::Unsupported)),
        ])
    );
    assert!(!result.truncated);
    assert!(read(&PNPM_V9_MIXED_LOCK.replace("  string-width@4.2.3: {}\n", "")).truncated);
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
fn diff_compares_declared_requirements_without_a_lock_file() {
    let unlocked = |dependencies: &str| {
        let mut documents = cargo_documents(dependencies, "");
        documents.remove("Cargo.lock");
        documents
    };
    let (_, _, diff) = diffed(unlocked("a='1'\nb='1'"), unlocked("a='2'\nc='1'")).expect("diff");
    let changes: Vec<(&str, Option<&str>, Option<&str>)> = diff
        .changed
        .iter()
        .map(|change| (change.identity.name.as_str(), change.from.as_deref(), change.to.as_deref()))
        .collect();
    assert_eq!(
        changes,
        vec![("a", Some("1"), Some("2")), ("b", Some("1"), None), ("c", None, Some("1"))]
    );
    let lock = format!(
        "version = 3\n[[package]]\nname = 'app'\nversion = '1.0.0'\ndependencies = ['a']\n\n{}",
        registry_package("a", "1.0.0", &[]),
    );
    let (base, _, diff) = diffed(cargo_documents("a='1'", &lock), unlocked("a='1'")).expect("diff");
    assert_eq!(base.nodes.len(), 1);
    assert_eq!(diff.changed, Vec::new());
}

type SectionChange = (Option<String>, Option<String>, Option<String>);

fn section_changes(
    base: BTreeMap<String, Vec<u8>>,
    head: BTreeMap<String, Vec<u8>>,
    ecosystem: Ecosystem,
) -> shared_errors::Result<Vec<SectionChange>> {
    let base_rows = revision::analyze(&base, &[ecosystem]).map(|(rows, _)| rows)?;
    let head_rows = revision::analyze(&head, &[ecosystem]).map(|(rows, _)| rows)?;
    let base_inventory = inventory(base, &[ecosystem], OID)?;
    let head_inventory = inventory(head, &[ecosystem], OID)?;
    let diff =
        diff_inventories((&base_inventory, &base_rows), (&head_inventory, &head_rows), None)?;
    Ok(diff.changed.into_iter().map(|change| (change.section, change.from, change.to)).collect())
}

fn change(section: &str, from: &str, to: &str) -> SectionChange {
    (Some(section.to_owned()), Some(from.to_owned()), Some(to.to_owned()))
}

#[test]
fn unlocked_cargo_sections_give_one_row_for_each_real_change() {
    let documents = |runtime: &str, development: &str| {
        let manifest = format!("a='{runtime}'\n[dev-dependencies]\na='{development}'");
        let mut documents = cargo_documents(&manifest, "");
        documents.remove("Cargo.lock");
        documents
    };
    let diffed = |head| section_changes(documents("1", "1"), head, Ecosystem::CratesIo);
    assert_eq!(
        diffed(documents("2", "2")).expect("both"),
        vec![change("dependencies", "1", "2"), change("dev-dependencies", "1", "2")]
    );
    assert_eq!(
        diffed(documents("1", "2")).expect("one"),
        vec![change("dev-dependencies", "1", "2")]
    );
}

#[test]
fn unlocked_npm_sections_give_one_row_for_each_real_change() {
    let documents = |runtime: &str, development: &str| {
        let manifest = format!(
            r#"{{"dependencies":{{"a":"{runtime}"}},"devDependencies":{{"a":"{development}"}}}}"#
        );
        BTreeMap::from([("package.json".to_owned(), manifest.into_bytes())])
    };
    let diffed = |head| section_changes(documents("1.0.0", "1.0.0"), head, Ecosystem::Npm);
    assert_eq!(
        diffed(documents("2.0.0", "2.0.0")).expect("both"),
        vec![change("dependencies", "1.0.0", "2.0.0"), change("devDependencies", "1.0.0", "2.0.0"),]
    );
    assert_eq!(
        diffed(documents("1.0.0", "2.0.0")).expect("one"),
        vec![change("devDependencies", "1.0.0", "2.0.0")]
    );
}

#[test]
fn a_version_locked_for_two_sections_changes_as_one_row() {
    let documents = |version: &str| {
        let lock = format!(
            "version = 3\n[[package]]\nname = 'app'\nversion = '1.0.0'\ndependencies = ['a']\n\n{}",
            registry_package("a", version, &[]),
        );
        cargo_documents("a='1'\n[dev-dependencies]\na='1'", &lock)
    };
    let changes =
        section_changes(documents("1.0.0"), documents("1.0.1"), Ecosystem::CratesIo).expect("diff");
    assert_eq!(changes, vec![(None, Some("1.0.0".to_owned()), Some("1.0.1".to_owned()))]);
}

#[test]
fn an_inherited_version_changes_as_one_row_where_it_is_written() {
    let documents = |version: &str| {
        let manifest = format!("a.workspace=true\n[workspace.dependencies]\na='{version}'");
        let mut documents = cargo_documents(&manifest, "");
        documents.remove("Cargo.lock");
        documents
    };
    let changes =
        section_changes(documents("1"), documents("2"), Ecosystem::CratesIo).expect("diff");
    assert_eq!(changes, vec![(None, Some("1".to_owned()), Some("2".to_owned()))]);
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

const SHRINKWRAP: &str = r#"{"lockfileVersion":3,"packages":{"":{"dependencies":{"left":"1.0.0"}},"node_modules/left":{"version":"1.0.0","license":"MIT","resolved":"https://registry.npmjs.org/left/-/left-1.0.0.tgz"}}}"#;

#[test]
fn npm_shrinkwrap_licences_are_read_like_package_lock() {
    let documents = BTreeMap::from([
        ("package.json".to_owned(), br#"{"dependencies":{"left":"1.0.0"}}"#.to_vec()),
        ("npm-shrinkwrap.json".to_owned(), SHRINKWRAP.as_bytes().to_vec()),
    ]);
    let mut result = inventory(documents.clone(), &[Ecosystem::Npm], OID).expect("shrinkwrap");
    assert_eq!(dependency_insights::locate::apply_lockfile_licenses(&mut result, &documents), None);
    assert_eq!(result.nodes.len(), 1);
    assert_eq!(result.nodes[0].license.as_deref(), Some("MIT"));
}

const PNPM_INSTALLED_LOCK: &str = "lockfileVersion: '9.0'\nimporters:\n  .:\n    dependencies:\n      left:\n        specifier: 1.0.0\n        version: 1.0.0\n      '@scope/peered':\n        specifier: 2.0.0\n        version: 2.0.0\n      linked:\n        specifier: 1.0.0\n        version: 1.0.0\n      stale:\n        specifier: 1.0.0\n        version: 1.0.0\npackages:\n  left@1.0.0:\n    resolution: {integrity: sha512-left}\n  '@scope/peered@2.0.0':\n    resolution: {integrity: sha512-peered}\n  linked@1.0.0:\n    resolution: {integrity: sha512-linked}\n  stale@1.0.0:\n    resolution: {integrity: sha512-stale}\nsnapshots:\n  left@1.0.0: {}\n  '@scope/peered@2.0.0': {}\n  linked@1.0.0: {}\n  stale@1.0.0: {}\n";

#[test]
fn pnpm_licences_come_from_installed_packages_inside_the_repository() {
    let repository = tempfile::tempdir().expect("repository");
    let outside = tempfile::tempdir().expect("outside");
    let install = |folder: &std::path::Path, name: &str, version: &str, license: &str| {
        std::fs::create_dir_all(folder).expect("package folder");
        let manifest =
            format!(r#"{{"name":"{name}","version":"{version}","license":"{license}"}}"#);
        std::fs::write(folder.join("package.json"), manifest).expect("package manifest");
    };
    let store = repository.path().join("web/node_modules/.pnpm");
    install(&store.join("left@1.0.0/node_modules/left"), "left", "1.0.0", "MIT");
    let peered = store.join("@scope+peered@2.0.0_react@18.0.0/node_modules/@scope/peered");
    install(&peered, "@scope/peered", "2.0.0", "Apache-2.0");
    install(&store.join("stale@1.0.0/node_modules/stale"), "stale", "0.9.0", "ISC");
    install(outside.path(), "linked", "1.0.0", "GPL-3.0-only");
    std::os::unix::fs::symlink(outside.path(), repository.path().join("web/node_modules/linked"))
        .expect("link");
    let documents = BTreeMap::from([
        (
            "web/package.json".to_owned(),
            br#"{"dependencies":{"left":"1.0.0","@scope/peered":"2.0.0","linked":"1.0.0","stale":"1.0.0"}}"#
                .to_vec(),
        ),
        ("web/pnpm-lock.yaml".to_owned(), PNPM_INSTALLED_LOCK.as_bytes().to_vec()),
    ]);
    let mut result = inventory(documents, &[Ecosystem::Npm], OID).expect("pnpm lockfile");
    let notice = dependency_insights::locate::local_node_licenses(
        &mut result,
        repository.path(),
        &|| Ok(()),
    )
    .expect("installed licences");
    assert_eq!(notice, None);
    let licences: BTreeMap<&str, Option<&str>> = result
        .nodes
        .iter()
        .map(|node| (node.identity.name.as_str(), node.license.as_deref()))
        .collect();
    assert_eq!(
        licences,
        BTreeMap::from([
            ("@scope/peered", Some("Apache-2.0")),
            ("left", Some("MIT")),
            ("linked", None),
            ("stale", None),
        ])
    );
}

fn moved_documents(directories: &[&str]) -> BTreeMap<String, Vec<u8>> {
    let lock = format!(
        "version = 3\n[[package]]\nname = 'app'\nversion = '1.0.0'\ndependencies = ['a']\n\n{}",
        registry_package("a", "1.0.0", &[]),
    );
    directories
        .iter()
        .flat_map(|directory| {
            cargo_documents("a='1'", &lock)
                .into_iter()
                .map(move |(path, content)| (format!("{directory}/{path}"), content))
        })
        .collect()
}

#[test]
fn diff_follows_a_moved_manifest_by_its_package_name() {
    let (base, head, diff) =
        diffed(moved_documents(&["old"]), moved_documents(&["new"])).expect("diff");
    assert_eq!(base.nodes.len(), 1);
    assert_eq!(head.nodes.len(), 1);
    assert!(diff.changed.is_empty(), "{:?}", diff.changed);
}

#[test]
fn diff_matches_nothing_when_two_manifests_fit() {
    let (base, head, diff) =
        diffed(moved_documents(&["old"]), moved_documents(&["one", "two"])).expect("diff");
    assert_eq!(base.nodes.len(), 1);
    assert_eq!(head.nodes.len(), 2);
    assert_eq!(diff.changed.len(), 3);
}
