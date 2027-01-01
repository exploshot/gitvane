use std::collections::BTreeMap;

use dependency_insights::inventory::inventory_with_direct;
use dependency_insights::matcher::match_insight;
use dependency_insights::revision::{analyze, reject_notices};
use shared_types::dependency_insights::*;

const CONANFILE: &str = "[requires]
zlib/1.2.13
fmt/[>=10 <11]@team/stable

[generators]
CMakeDeps
";
const CONAN_LOCKED: &str = r#"{"version":"0.5","requires":[
    "zlib/1.2.13#4e2d%1700000000.0",
    "fmt/10.2.1@team/stable#aa11%1700000001.0",
    "bzip2/1.0.8#bb22%1700000002.0"
]}"#;
const VCPKG: &str = r#"{
    "dependencies": ["zlib", {"name": "curl", "version>=": "8.0.0"}, "acme-core"],
    "overrides": [{"name": "zlib", "version": "1.3", "port-version": 2}],
    "builtin-baseline": "0000000000000000000000000000000000000000"
}"#;
const REGISTRIES: &str = r#"{"registries": [
    {"kind": "git", "repository": "https://example.invalid/ports", "packages": ["acme-*"]}
]}"#;

fn documents() -> BTreeMap<String, Vec<u8>> {
    [
        ("app/conanfile.txt", CONANFILE),
        ("app/conan.lock", CONAN_LOCKED),
        ("tool/conanfile.py", "from conan import ConanFile\n"),
        ("port/vcpkg.json", VCPKG),
        ("port/vcpkg-configuration.json", REGISTRIES),
    ]
    .into_iter()
    .map(|(path, text)| (path.to_owned(), text.as_bytes().to_vec()))
    .collect()
}

#[test]
fn conan_and_vcpkg_files_give_versions_only_where_they_name_one() {
    let ecosystems = [Ecosystem::Conan, Ecosystem::Vcpkg];
    let read = inventory_with_direct(documents(), &ecosystems, "rev").expect("inventory");
    let nodes: Vec<_> = read
        .inventory
        .nodes
        .iter()
        .map(|node| {
            let identity = &node.identity;
            (identity.name.as_str(), node.resolved_version.as_str(), identity.source)
        })
        .collect();
    let public = PackageSource::Registry;
    assert_eq!(
        nodes,
        [
            ("zlib", "1.2.13", public),
            ("fmt", "10.2.1", public),
            ("bzip2", "1.0.8", public),
            ("zlib", "1.3#2", public),
            ("curl", UNKNOWN_DEPENDENCY_VERSION, public),
            ("acme-core", UNKNOWN_DEPENDENCY_VERSION, PackageSource::PrivateRegistry),
        ]
    );
    for node in &read.inventory.nodes {
        assert!(read.direct.iter().any(|row| {
            let resolved = row.resolved.as_ref().map(|resolved| resolved.version.as_str());
            row.identity == node.identity
                && resolved.or(row.identity.version.as_deref())
                    == known_version(&node.resolved_version)
        }));
    }
    let provenance = AdvisoryProvenance::default();
    let statuses: Vec<_> = read
        .direct
        .iter()
        .filter(|row| row.identity.source == public)
        .map(|row| match_insight(row, &[], &provenance).expect("match").status)
        .collect();
    assert_eq!(statuses, [DependencyInsightStatus::Unknown; 5]);
    let skipped: Vec<_> = read.notices.iter().filter_map(DependencyNotice::skipped_file).collect();
    assert_eq!(skipped, ["tool/conanfile.py"]);
    let analysed = analyze(&documents(), &ecosystems).expect("analyze");
    assert_eq!(reject_notices(analysed).expect("a recipe does not block").len(), 6);
}

#[test]
fn vcpkg_overlay_ports_in_the_repository_name_the_licence() {
    let documents: BTreeMap<String, Vec<u8>> = [
        ("app/vcpkg.json", r#"{"dependencies": ["zlib", "curl", "fmt"]}"#),
        (
            "app/vcpkg-configuration.json",
            r#"{"overlay-ports": ["./ports", "../extra/curl", "/other"]}"#,
        ),
        ("app/ports/zlib/vcpkg.json", r#"{"name": "zlib", "version": "1.3", "license": "Zlib"}"#),
        ("extra/curl/vcpkg.json", r#"{"name": "curl", "version": "8.0.0", "license": "curl"}"#),
        ("app/other/fmt/vcpkg.json", r#"{"name": "fmt", "version": "10.0.0", "license": "MIT"}"#),
    ]
    .into_iter()
    .map(|(path, text)| (path.to_owned(), text.as_bytes().to_vec()))
    .collect();
    let read = inventory_with_direct(documents, &[Ecosystem::Vcpkg], "rev").expect("inventory");
    let licences: BTreeMap<&str, Option<&str>> = read
        .inventory
        .nodes
        .iter()
        .filter(|node| node.manifest == "app/vcpkg.json")
        .map(|node| (node.identity.name.as_str(), node.license.as_deref()))
        .collect();
    assert_eq!(
        licences,
        BTreeMap::from([("curl", Some("curl")), ("fmt", None), ("zlib", Some("Zlib"))])
    );
}
