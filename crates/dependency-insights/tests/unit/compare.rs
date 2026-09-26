use std::collections::BTreeSet;

use shared_types::dependency_insights::{
    AdvisoryFinding, AdvisoryIdentifier, AdvisoryRangeKind, AdvisorySeverity, AdvisoryVersionRange,
};

use super::extend_findings;

fn finding(id: &str, summary: &str) -> AdvisoryFinding {
    AdvisoryFinding {
        identifier: AdvisoryIdentifier::canonical(id, []),
        affected_ranges: vec![AdvisoryVersionRange {
            kind: AdvisoryRangeKind::Semver,
            introduced: "0".to_owned(),
            fixed: None,
            last_affected: None,
            limit: None,
        }],
        affected_versions: Vec::new(),
        fixed_versions: Vec::new(),
        severity: AdvisorySeverity::Unavailable,
        summary: summary.to_owned(),
        links: Vec::new(),
        source_licence: "CC0-1.0".to_owned(),
        withdrawn: false,
    }
}

#[test]
fn finding_keys_preserve_first_occurrence_order_and_full_content() {
    let first = finding("GHSA-a", "first");
    let second = finding("GHSA-b", "second");
    let variant = finding("GHSA-a", "different content");
    let mut withdrawn = finding("GHSA-c", "withdrawn");
    withdrawn.withdrawn = true;
    let source = vec![second.clone(), first.clone(), second.clone(), variant.clone(), withdrawn];
    assert_eq!(source.len(), 5);
    let mut rows = Vec::new();
    let mut keys = BTreeSet::new();
    extend_findings(&mut rows, &mut keys, &source).expect("collect first occurrences");
    extend_findings(&mut rows, &mut keys, &source).expect("duplicates stay removed");
    assert_eq!(rows, vec![second, first, variant]);
    assert_eq!(keys.len(), rows.len());
}
