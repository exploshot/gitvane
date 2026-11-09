use shared_types::{
    ADVISORY_BUNDLE_DIGEST_HEX_LENGTH, AdvisoryFinding, AdvisoryIdentifier, AdvisoryRangeKind,
    AdvisorySeverity, AdvisoryVersionRange, Ecosystem, MAX_ADVISORY_FINDINGS,
};
use store::advisory::{AdvisoryPackage, AdvisoryStore};
use tempfile::TempDir;

const FETCHED_AT: i64 = 1_000_000;
const PACKAGE_NAME: &str = "shared-package";
fn package(index: usize) -> AdvisoryPackage {
    AdvisoryPackage {
        name: PACKAGE_NAME.into(),
        finding: AdvisoryFinding {
            identifier: AdvisoryIdentifier {
                primary: format!("GHSA-{index:04}"),
                aliases: vec![format!("CVE-{index:04}-b"), format!("CVE-{index:04}-a")],
            },
            affected_ranges: vec![
                AdvisoryVersionRange {
                    kind: AdvisoryRangeKind::Semver,
                    introduced: format!("{index}.0.0"),
                    fixed: Some(format!("{index}.1.0")),
                    last_affected: None,
                    limit: None,
                },
                AdvisoryVersionRange {
                    kind: AdvisoryRangeKind::Ecosystem,
                    introduced: format!("{index}.2.0"),
                    fixed: None,
                    last_affected: Some(format!("{index}.3.0")),
                    limit: Some(format!("{index}.4.0")),
                },
            ],
            affected_versions: Vec::new(),
            fixed_versions: Vec::new(),
            severity: AdvisorySeverity::Unavailable,
            summary: format!("advisory {index}"),
            links: Vec::new(),
            source_licence: "CC0-1.0".into(),
            withdrawn: false,
        },
    }
}

#[test]
fn lookup_returns_every_finding_at_finding_limit() {
    let dir = TempDir::new().expect("directory");
    let mut store = AdvisoryStore::open(dir.path()).expect("open corpus");
    let mut expected = (0..MAX_ADVISORY_FINDINGS).map(package).collect::<Vec<_>>();
    assert_eq!(expected.len(), MAX_ADVISORY_FINDINGS);
    store
        .replace_ecosystem(
            Ecosystem::Npm,
            &"a".repeat(ADVISORY_BUNDLE_DIGEST_HEX_LENGTH),
            FETCHED_AT,
            expected.iter().cloned().map(Ok),
            &[],
        )
        .expect("install corpus");
    store.update_pointer(FETCHED_AT).expect("publish corpus");
    let actual = store.lookup(Ecosystem::Npm, PACKAGE_NAME, FETCHED_AT).expect("lookup findings");
    for item in &mut expected {
        item.finding.identifier.aliases.sort();
    }
    assert_eq!(actual.len(), MAX_ADVISORY_FINDINGS);
    assert_eq!(actual, expected.into_iter().map(|item| item.finding).collect::<Vec<_>>());
}
