use std::cell::Cell;

use diesel::connection::{Instrumentation, InstrumentationEvent, set_default_instrumentation};
use shared_types::{
    ADVISORY_BUNDLE_DIGEST_HEX_LENGTH, AdvisoryFinding, AdvisoryIdentifier, AdvisoryRangeKind,
    AdvisorySeverity, AdvisoryVersionRange, Ecosystem, MAX_ADVISORY_FINDINGS,
};
use store::advisory::{AdvisoryPackage, AdvisoryStore, StateConnection};
use tempfile::TempDir;

const FETCHED_AT: i64 = 1_000_000;
const PACKAGE_NAME: &str = "shared-package";
// see NGG-1972
const RANGE_QUERY: &str = "affected_ranges";
const ALIAS_QUERY: &str = "aliases";
const EXPECTED_QUERIES_PER_RELATION: usize = 1;

thread_local! {
    static RANGE_QUERIES: Cell<usize> = const { Cell::new(0) };
    static ALIAS_QUERIES: Cell<usize> = const { Cell::new(0) };
}

fn increment(counter: &'static std::thread::LocalKey<Cell<usize>>) {
    counter.with(|count| count.set(count.get() + 1));
}

fn count_queries() -> Option<Box<dyn Instrumentation>> {
    Some(Box::new(|event: InstrumentationEvent<'_>| {
        if let InstrumentationEvent::StartQuery { query, .. } = event {
            let sql = query.to_string();
            if sql.contains(RANGE_QUERY) {
                increment(&RANGE_QUERIES);
            }
            if sql.contains(ALIAS_QUERY) {
                increment(&ALIAS_QUERIES);
            }
        }
    }))
}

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
fn lookup_batches_range_and_alias_reads_at_finding_limit() {
    set_default_instrumentation(count_queries).expect("install query counter");
    let dir = TempDir::new().expect("directory");
    let state_dir = TempDir::new().expect("state directory");
    let mut store = AdvisoryStore::open(dir.path()).expect("open corpus");
    let mut state =
        StateConnection::open(&state_dir.path().join("state.sqlite3")).expect("open state");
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
    store.update_pointer(&mut state, FETCHED_AT).expect("publish corpus");
    RANGE_QUERIES.set(0);
    ALIAS_QUERIES.set(0);
    let actual = store
        .lookup(&mut state, Ecosystem::Npm, PACKAGE_NAME, FETCHED_AT)
        .expect("lookup findings");
    for item in &mut expected {
        item.finding.identifier.aliases.sort();
    }
    assert_eq!(actual.len(), MAX_ADVISORY_FINDINGS);
    assert_eq!(actual, expected.into_iter().map(|item| item.finding).collect::<Vec<_>>());
    assert_eq!(RANGE_QUERIES.get(), EXPECTED_QUERIES_PER_RELATION);
    assert_eq!(ALIAS_QUERIES.get(), EXPECTED_QUERIES_PER_RELATION);
}
