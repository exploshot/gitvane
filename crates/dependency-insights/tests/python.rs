use std::collections::BTreeMap;

use dependency_insights::inventory::inventory_with_direct;
use dependency_insights::matcher::match_insight;
use dependency_insights::revision::included_documents;
use shared_types::dependency_insights::*;
use shared_types::package_versions::{PythonSpecifiers, python_version};

const PROJECT: &str = r#"[project]
dependencies = ["Acme_Core>=1.0", "acme.json[fast]==2.0 ; python_version > '3'"]
"#;
const LOCK: &str = r#"version = 1
[[package]]
name = "demo"
version = "0.1.0"
source = { virtual = "." }

[[package]]
name = "acme-core"
version = "1.4.0"
source = { registry = "https://pypi.org/simple" }
dependencies = [{ name = "acme-deep" }]

[[package]]
name = "acme-json"
version = "2.0"
source = { registry = "https://pypi.org/simple" }

[[package]]
name = "acme-deep"
version = "1.0"
source = { registry = "https://pypi.org/simple" }
"#;
const ROOT_REQUIREMENTS: &str = "-r pins.txt\n-r ../../outside.txt\n./local/package\n";
const PINS: &str = "acme-pin==3.1 \\\n    --hash=sha256:aa # why\nacme-open>=1\n";

fn documents() -> BTreeMap<String, Vec<u8>> {
    [
        ("pyproject.toml", PROJECT),
        ("uv.lock", LOCK),
        ("tools/requirements.txt", ROOT_REQUIREMENTS),
        ("tools/pins.txt", PINS),
    ]
    .into_iter()
    .map(|(path, text)| (path.to_owned(), text.as_bytes().to_vec()))
    .collect()
}

#[test]
fn project_lock_and_requirement_files_are_read_together() {
    let listed = ["tools/requirements.txt".to_owned()];
    let found = included_documents(&listed, |path| Ok(documents().get(path).cloned()));
    assert_eq!(found.expect("includes"), ["tools/pins.txt"]);
    let read = inventory_with_direct(documents(), &[Ecosystem::PyPi], "rev").expect("inventory");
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
            ("acme-core", ">=1.0", Some("1.4.0")),
            ("acme-json", "==2.0", Some("2.0")),
            ("acme-open", ">=1", None),
            ("acme-pin", "==3.1", Some("3.1")),
        ]
    );
    assert!(read.inventory.nodes.iter().any(|node| node.identity.name == "acme-deep"
        && matches!(node.relation, DependencyRelation::Transitive { depth: 1, .. })));
}

#[test]
fn python_versions_names_and_specifiers_follow_the_python_rules() {
    let version = |raw| python_version(raw).expect("version");
    assert_eq!(version("1.0"), version("1.0.0"));
    assert_eq!(version("1.0-ALPHA.1"), version("1.0a1"));
    let ordered =
        ["1.0.dev1", "1.0a1", "1.0rc1", "1.0", "1.0+local", "1.0.post1", "1.1.dev0", "1!0.5"];
    assert!(ordered.windows(2).all(|pair| version(pair[0]) < version(pair[1])));
    let cases = [
        ("~=1.4.2", "1.4.9", true),
        ("~=1.4.2", "1.5", false),
        ("==1.*", "1.9", true),
        ("!=1.5", "1.5.0", false),
        (">=1.0,<2", "2.0a1", false),
        (">1.0", "1.0.post1", false),
        ("==1.0", "1.0+cpu", true),
        ("^1.2", "2.0", false),
        ("", "0.1", true),
    ];
    assert_eq!(cases.len(), 9);
    for (specifiers, candidate, admitted) in cases {
        let parsed = PythonSpecifiers::parse(specifiers).expect("specifiers");
        assert_eq!(parsed.matches(&version(candidate)), admitted, "{specifiers} {candidate}");
    }
    assert!(PythonSpecifiers::parse("=1").is_none() && python_version("2004d").is_none());
    assert_eq!(Ecosystem::PyPi.package_key("Acme__Core.x"), "acme-core-x");
}

#[test]
fn a_python_advisory_matches_by_the_python_version_order() {
    let read = inventory_with_direct(documents(), &[Ecosystem::PyPi], "rev").expect("inventory");
    let row = read.direct.iter().find(|row| row.identity.name == "acme-core").expect("row");
    let provenance = AdvisoryProvenance {
        source: AdvisorySourceKind::OsvBulkExport,
        bundle_revision_sha256: Some("a".repeat(ADVISORY_BUNDLE_DIGEST_HEX_LENGTH)),
        fetched_at_millis: Some(0),
        freshness: AdvisoryFreshness::Fresh,
    };
    let status = |fixed: &str| {
        let finding = AdvisoryFinding {
            identifier: AdvisoryIdentifier::canonical("PYSEC-fixture", []),
            affected_ranges: vec![AdvisoryVersionRange {
                kind: AdvisoryRangeKind::Ecosystem,
                last_affected: None,
                limit: None,
                introduced: "0".to_owned(),
                fixed: Some(fixed.to_owned()),
            }],
            affected_versions: vec!["2004d".to_owned()],
            fixed_versions: vec![fixed.to_owned()],
            severity: AdvisorySeverity::Unavailable,
            summary: String::new(),
            links: Vec::new(),
            source_licence: "CC-BY-4.0".to_owned(),
            withdrawn: false,
        };
        match_insight(row, &[finding], &provenance).expect("match").status
    };
    assert_eq!(status("1.4.0.post1"), DependencyInsightStatus::Vulnerable);
    assert_eq!(status("1.4"), DependencyInsightStatus::Clear);
}
