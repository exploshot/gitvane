use std::collections::BTreeMap;

use dependency_insights::compare::{compare_dependencies_with, withhold_unread};
use dependency_insights::inventory::inventory_with_direct;
use shared_types::dependency_insights::*;

const PACKAGE: &str = r#"{"name":"app","dependencies":{"left-pad":"1.3.0"}}"#;
const LOCK: &str = r#"{"name":"app","lockfileVersion":3,"packages":{
    "":{"name":"app","dependencies":{"left-pad":"1.3.0"}},
    "node_modules/left-pad":{"version":"1.3.0",
        "resolved":"https://registry.npmjs.org/left-pad/-/left-pad-1.3.0.tgz"}
}}"#;
const CYCLONE: &str = r#"{"bomFormat":"CycloneDX","components":[
    {"purl":"pkg:npm/left-pad@1.3.0","components":[{"purl":"pkg:npm/%40acme/kit@2.0.0"}]},
    {"purl":"pkg:npm/hidden@1.0.0?repository_url=https%3A%2F%2Fnpm.example.invalid"},
    {"name":"no package url"},
    {"purl":"pkg:maven/org.example/broken","version":"1\n"}
]}"#;
const SPDX: &str = r#"{"spdxVersion":"SPDX-2.3","packages":[{"versionInfo":"2.17.0",
    "externalRefs":[{"referenceType":"purl",
        "referenceLocator":"pkg:maven/org.example/logger"}]}]}"#;

#[test]
fn both_sbom_forms_add_only_packages_the_own_files_do_not_name() {
    let documents: BTreeMap<String, Vec<u8>> = [
        ("package.json", PACKAGE),
        ("package-lock.json", LOCK),
        ("release/app.cdx.json", CYCLONE),
        ("release/app.spdx.json", SPDX),
        ("release/bom.json", "{\"parts\": []}"),
    ]
    .into_iter()
    .map(|(path, text)| (path.to_owned(), text.as_bytes().to_vec()))
    .collect();
    let ecosystems = [Ecosystem::Npm, Ecosystem::Maven, Ecosystem::Other];
    let read = inventory_with_direct(documents.clone(), &ecosystems, "rev").expect("inventory");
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
            ("left-pad", "1.3.0", public),
            ("hidden", "1.0.0", PackageSource::PrivateRegistry),
            ("@acme/kit", "2.0.0", public),
            ("org.example:logger", "2.17.0", public),
        ]
    );
    let released: Vec<_> =
        read.direct.iter().filter(|row| row.identity.has_release_source()).collect();
    assert_eq!(released.len(), 1);
    assert_eq!(released[0].identity.manifest_path, "package.json");
    let skipped: Vec<_> = read.notices.iter().filter_map(DependencyNotice::skipped_file).collect();
    assert_eq!(skipped, ["release/app.cdx.json", "release/bom.json"]);
    let mut broken = documents;
    broken.insert("release/app.spdx.json".to_owned(), b"{".to_vec());
    let head = inventory_with_direct(broken, &ecosystems, "rev").expect("inventory");
    let mut base = read.direct;
    withhold_unread(&mut base, |row| &row.identity, &head.direct, &head.notices);
    let comparison = compare_dependencies_with(&base, &head.direct, None).expect("compare");
    assert!(comparison.removed.is_empty() && comparison.fixed.is_empty());
}
