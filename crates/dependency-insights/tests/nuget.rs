use std::collections::BTreeMap;

use dependency_insights::inventory::inventory_with_direct;
use dependency_insights::matcher::match_insight;
use shared_types::dependency_insights::*;
use shared_types::package_versions::{NugetRange, nuget_version};

const PROJECT: &str = r#"<Project Sdk="Microsoft.NET.Sdk">
  <ItemGroup>
    <PackageReference Include="acme.core" />
    <PackageReference Include="Acme.Json"><Version>[2.0,3.0)</Version></PackageReference>
    <PackageReference Include="Acme.Unknown" Version="$(AcmeVersion)" />
  </ItemGroup>
</Project>"#;
const CENTRAL: &str = r#"<Project><ItemGroup>
  <PackageVersion Include="Acme.Core" Version="1.2.0" />
</ItemGroup></Project>"#;
const LOCK: &str = r#"{"version": 2, "dependencies": {"net8.0": {
  "Acme.Core": {"type": "Direct", "resolved": "1.2.0", "dependencies": {"Acme.Deep": "1.0"}},
  "Acme.Json": {"type": "Direct", "resolved": "2.5.0.1"},
  "Acme.Deep": {"type": "Transitive", "resolved": "1.0.0"}
}}}"#;

fn documents() -> BTreeMap<String, Vec<u8>> {
    [
        ("Directory.Packages.props", CENTRAL),
        ("app/App.csproj", PROJECT),
        ("app/packages.lock.json", LOCK),
    ]
    .into_iter()
    .map(|(path, text)| (path.to_owned(), text.as_bytes().to_vec()))
    .collect()
}

#[test]
fn project_central_and_lock_files_are_read_together() {
    let read = inventory_with_direct(documents(), &[Ecosystem::NuGet], "rev").expect("inventory");
    assert!(read.notices.is_empty(), "{:?}", read.notices);
    let direct: Vec<_> = read
        .direct
        .iter()
        .map(|row| {
            let resolved = row.resolved.as_ref().map(|resolved| resolved.version.as_str());
            (row.identity.name.as_str(), row.declared.raw.as_str(), resolved)
        })
        .collect();
    assert_eq!(
        direct,
        [
            ("Acme.Core", "1.2.0", Some("1.2.0")),
            ("Acme.Json", "[2.0,3.0)", Some("2.5.0.1")),
            ("Acme.Unknown", "$(AcmeVersion)", None),
        ]
    );
    assert!(read.inventory.nodes.iter().any(|node| node.identity.name == "Acme.Deep"
        && matches!(node.relation, DependencyRelation::Transitive { depth: 1, .. })));
}

#[test]
fn nuget_versions_order_and_ranges_follow_nuget_rules() {
    let version = |raw| nuget_version(raw).expect("version");
    assert_eq!(version("1.0"), version("1.0.0.0"));
    assert_eq!(version("1.0.0-Alpha"), version("1.0.0-alpha"));
    let ordered = ["1.0.0-rc.2", "1.0.0-rc.10", "1.0.0", "1.0.0.1", "1.0.1"];
    assert!(ordered.windows(2).all(|pair| version(pair[0]) < version(pair[1])));
    let cases = [
        ("1.0", "9.0.0", true),
        ("[1.0,2.0)", "1.9.9.9", true),
        ("[1.0,2.0)", "2.0.0", false),
        ("(1.0,)", "1.0.0", false),
        ("[1.0]", "1.0.0.0", true),
        ("1.1.*", "1.2.0", false),
    ];
    assert_eq!(cases.len(), 6);
    for (range, candidate, admitted) in cases {
        let parsed = NugetRange::parse(range).expect("range");
        assert_eq!(parsed.matches(&version(candidate)), admitted, "{range} {candidate}");
    }
    assert!(NugetRange::parse("(1.0)").is_none() && NugetRange::parse("$(X)").is_none());
}

#[test]
fn a_fourth_version_part_decides_an_advisory_match() {
    let read = inventory_with_direct(documents(), &[Ecosystem::NuGet], "rev").expect("inventory");
    let row = read.direct.iter().find(|row| row.identity.name == "Acme.Json").expect("row");
    let provenance = AdvisoryProvenance {
        source: AdvisorySourceKind::OsvBulkExport,
        bundle_revision_sha256: Some("a".repeat(ADVISORY_BUNDLE_DIGEST_HEX_LENGTH)),
        fetched_at_millis: Some(0),
        freshness: AdvisoryFreshness::Fresh,
    };
    let status = |fixed: &str| {
        let finding = AdvisoryFinding {
            identifier: AdvisoryIdentifier::canonical("GHSA-fixture", []),
            affected_ranges: vec![AdvisoryVersionRange {
                kind: AdvisoryRangeKind::Ecosystem,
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
            notice: None,
        };
        match_insight(row, &[finding], &provenance).expect("match").status
    };
    assert_eq!(status("2.5.0.2"), DependencyInsightStatus::Vulnerable);
    assert_eq!(status("2.5.0.1"), DependencyInsightStatus::Clear);
}
