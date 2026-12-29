use std::collections::BTreeMap;

use dependency_insights::inventory::inventory_with_direct;
use dependency_insights::matcher::clears_advisory;
use shared_types::AdvisorySeverity;
use shared_types::dependency_insights::*;
use shared_types::package_versions::{MavenRange, maven_version};

const PARENT: &str = "<project><groupId>org.example</groupId><artifactId>parent</artifactId>
<version>1.0</version><properties><log.version>2.14.1</log.version></properties>
<dependencyManagement><dependencies><dependency><groupId>org.example</groupId>
<artifactId>managed</artifactId><version>3.0</version></dependency></dependencies>
</dependencyManagement></project>";
const CHILD: &str = "<project><parent><groupId>org.example</groupId>
<artifactId>parent</artifactId><version>1.0</version></parent><artifactId>app</artifactId>
<dependencies>
<dependency><groupId>org.example</groupId><artifactId>logger</artifactId>
<version>${log.version}</version></dependency>
<dependency><groupId>org.example</groupId><artifactId>managed</artifactId></dependency>
<dependency><groupId>org.example</groupId><artifactId>unknown</artifactId>
<version>${elsewhere}</version></dependency>
</dependencies></project>";
const CATALOG: &str = "[versions]
http = \"4.9.0\"
[libraries]
http = { module = \"org.example:http\", version.ref = \"http\" }
";
const LOCKED: &str = "# lock\norg.example:http:4.9.3=runtimeClasspath\nempty=\n";

#[test]
fn pom_catalog_and_lock_files_name_versions_only_where_they_are_known() {
    let documents: BTreeMap<String, Vec<u8>> = [
        ("pom.xml", PARENT),
        ("app/pom.xml", CHILD),
        ("android/gradle/libs.versions.toml", CATALOG),
        ("android/app/gradle.lockfile", LOCKED),
        ("android/app/build.gradle.kts", "repositories { mavenCentral() }"),
        ("tool/build.gradle", "apply plugin: 'java'"),
    ]
    .into_iter()
    .map(|(path, text)| (path.to_owned(), text.as_bytes().to_vec()))
    .collect();
    let read =
        inventory_with_direct(documents.clone(), &[Ecosystem::Maven], "rev").expect("inventory");
    let nodes: Vec<_> = read
        .inventory
        .nodes
        .iter()
        .map(|node| (node.identity.name.as_str(), node.resolved_version.as_str()))
        .collect();
    assert_eq!(
        nodes,
        [
            ("org.example:http", "4.9.3"),
            ("org.example:logger", "2.14.1"),
            ("org.example:managed", "3.0"),
            ("org.example:unknown", UNKNOWN_DEPENDENCY_VERSION),
        ]
    );
    assert!(!read.inventory.truncated);
    let skipped: Vec<_> = read.notices.iter().filter_map(DependencyNotice::skipped_file).collect();
    assert_eq!(skipped, ["tool/build.gradle"]);
    let mut private = documents;
    private.insert(
        "settings.gradle".to_owned(),
        b"maven { url = uri(\"https://repo.example.invalid\") }".to_vec(),
    );
    let read = inventory_with_direct(private, &[Ecosystem::Maven], "rev").expect("inventory");
    assert!(read.direct.len() >= nodes.len());
    assert!(read.direct.iter().all(|row| row.identity.source == PackageSource::PrivateRegistry));
}

#[test]
fn versions_and_ranges_follow_maven_order() {
    let order = [
        "1-alpha",
        "1-beta",
        "1-milestone",
        "1-rc",
        "1-snapshot",
        "1",
        "1-sp",
        "1-abc",
        "1-1",
        "1.1",
        "1.10",
    ];
    let parsed: Vec<_> = order.iter().filter_map(|raw| maven_version(raw)).collect();
    assert_eq!(parsed.len(), order.len());
    assert!(parsed.windows(2).all(|pair| pair[0] < pair[1]));
    for (left, right) in [("1.0", "1.0.0"), ("1.0.Final", "1"), ("1-a1", "1-alpha-1")] {
        assert_eq!(maven_version(left), maven_version(right), "{left} {right}");
    }
    let range = MavenRange::parse("[1.0,2.0),[3.0]").expect("range");
    let within = |raw: &str| range.matches(&maven_version(raw).expect("version"));
    assert!(within("1.0") && within("1.9.9") && within("3.0.0"));
    assert!(!within("2.0") && !within("3.1"));
}

#[test]
fn an_advisory_range_is_compared_in_maven_order() {
    let record = AdvisoryFinding {
        identifier: AdvisoryIdentifier::canonical("GHSA-fixture", []),
        affected_ranges: vec![AdvisoryVersionRange {
            kind: AdvisoryRangeKind::Ecosystem,
            introduced: "2.0-beta9".to_owned(),
            fixed: Some("2.15.0".to_owned()),
            last_affected: None,
            limit: None,
        }],
        affected_versions: Vec::new(),
        fixed_versions: vec!["2.15.0".to_owned()],
        severity: AdvisorySeverity::Unavailable,
        summary: "fixture".to_owned(),
        links: Vec::new(),
        source_licence: "CC0-1.0".to_owned(),
        withdrawn: false,
    };
    let clears = |version: &str| {
        clears_advisory(Ecosystem::Maven, &record, version).expect("comparable version")
    };
    assert!(!clears("2.0-rc1") && !clears("2.14.1") && !clears("2.15.0-rc1"));
    assert!(clears("2.0-beta8") && clears("2.15") && clears("2.17.0"));
}
