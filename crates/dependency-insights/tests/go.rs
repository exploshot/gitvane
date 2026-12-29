use std::collections::BTreeMap;

use dependency_insights::inventory::inventory_with_direct;
use dependency_insights::matcher::match_insight;
use shared_types::dependency_insights::*;
use shared_types::package_versions::go_version;

const MODULE: &str = r#"module github.com/acme/app

go 1.22
toolchain go1.22.1

require github.com/acme/lib v0.1.0
require (
    github.com/google/uuid v1.6.0
    golang.org/x/net v0.17.0 // indirect
    github.com/forked/old v1.0.0
    github.com/vendored/code v1.0.0
    github.com/secret/tool v1.0.0
    git.example.internal/team/core v1.0.0
)
replace github.com/forked/old v1.0.0 => github.com/forked/new v1.0.1
replace github.com/vendored/code => ../code
exclude golang.org/x/net v0.1.0
"#;

fn documents() -> BTreeMap<String, Vec<u8>> {
    [
        ("go.work", "go 1.22\nuse (\n    ./app\n    ./lib\n)\n"),
        ("go.env", "GOPRIVATE=github.com/secret/*\n"),
        ("app/go.mod", MODULE),
        ("lib/go.mod", "module github.com/acme/lib\n"),
    ]
    .into_iter()
    .map(|(path, text)| (path.to_owned(), text.as_bytes().to_vec()))
    .collect()
}

#[test]
fn module_workspace_and_settings_files_are_read_together() {
    let read = inventory_with_direct(documents(), &[Ecosystem::Go], "rev").expect("inventory");
    assert!(read.notices.is_empty(), "{:?}", read.notices);
    let rows: Vec<_> = read
        .direct
        .iter()
        .map(|row| {
            let resolved = row.resolved.as_ref().map(|resolved| resolved.version.as_str());
            (row.identity.name.as_str(), row.identity.source, resolved)
        })
        .collect();
    let public = PackageSource::Registry;
    let private = PackageSource::PrivateRegistry;
    assert_eq!(
        rows,
        [
            ("github.com/acme/lib", PackageSource::Path, None),
            ("github.com/google/uuid", public, Some("v1.6.0")),
            ("golang.org/x/net", public, Some("v0.17.0")),
            ("github.com/forked/new", public, Some("v1.0.1")),
            ("github.com/vendored/code", PackageSource::Path, None),
            ("github.com/secret/tool", private, None),
            ("git.example.internal/team/core", private, None),
        ]
    );
    assert_eq!(read.direct[2].declared.section.as_deref(), Some("indirect"));
}

#[test]
fn go_versions_order_pseudo_and_incompatible_versions() {
    let version = |raw| go_version(raw).expect("version");
    let ordered = [
        "v0.0.0-20210101000000-abcdefabcdef",
        "v0.0.0-20220101000000-000000000000",
        "v0.1.0",
        "v1.2.3-pre",
        "v1.2.3-pre.0.20220101000000-abcdefabcdef",
        "v1.2.3",
        "v2.0.0+incompatible",
    ];
    assert!(ordered.windows(2).all(|pair| version(pair[0]) < version(pair[1])));
    assert!(version("v2.0.0+incompatible").cmp_precedence(&version("2.0.0")).is_eq());
}

#[test]
fn a_go_advisory_matches_the_required_version() {
    let read = inventory_with_direct(documents(), &[Ecosystem::Go], "rev").expect("inventory");
    let row = read.direct.iter().find(|row| row.identity.name == "golang.org/x/net").expect("row");
    let provenance = AdvisoryProvenance {
        source: AdvisorySourceKind::OsvBulkExport,
        bundle_revision_sha256: Some("a".repeat(ADVISORY_BUNDLE_DIGEST_HEX_LENGTH)),
        fetched_at_millis: Some(0),
        freshness: AdvisoryFreshness::Fresh,
    };
    let status = |fixed: &str| {
        let finding = AdvisoryFinding {
            identifier: AdvisoryIdentifier::canonical("GO-fixture", []),
            affected_ranges: vec![AdvisoryVersionRange {
                kind: AdvisoryRangeKind::Semver,
                last_affected: None,
                limit: None,
                introduced: "0".to_owned(),
                fixed: Some(fixed.to_owned()),
            }],
            affected_versions: Vec::new(),
            fixed_versions: vec![fixed.to_owned()],
            severity: AdvisorySeverity::Unavailable,
            summary: String::new(),
            links: Vec::new(),
            source_licence: "CC-BY-4.0".to_owned(),
            withdrawn: false,
        };
        match_insight(row, &[finding], &provenance).expect("match").status
    };
    assert_eq!(status("0.23.0"), DependencyInsightStatus::Vulnerable);
    assert_eq!(status("0.17.0"), DependencyInsightStatus::Clear);
}
