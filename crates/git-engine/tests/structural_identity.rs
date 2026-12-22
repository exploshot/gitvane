use std::collections::BTreeSet;
use std::fmt::Debug;

use git_engine::structural_identity::{
    BaseEntityId, EntityKey, LineRangeReason, REGION_IDENTITY_VERSION, RegionAnchor,
    RegionIdentity, RegionIndex, ScopeSegment, TripletRegions, index_triplet,
};
use git_engine::structural_parse::{
    BlobSide, ParsedTriplet, StructuralParseOutcome, parse_structural_triplet,
};
use shared_errors::{Error, Result, StructuralIdentityRejection};

const RUST_PATH: &str = "src/widget.rs";

const MOVED_BASE: &str = "fn alpha() -> u8 {
    1
}

fn beta() -> u8 {
    2
}

struct Widget;

impl Widget {
    fn new() -> Self {
        Widget
    }
}
";

const MOVED_OURS: &str = "fn beta() -> u8 {
    2
}

struct Widget;

impl Widget {
    fn new() -> Self {
        Widget
    }
}

fn alpha() -> u8 {
    1
}

fn gamma() {}
";

const AMBIGUOUS_BASE: &str = "#[cfg(unix)]
fn probe() -> u8 {
    1
}

#[cfg(windows)]
fn probe() -> u8 {
    2
}

fn solo() {}
";

const AMBIGUOUS_OURS: &str = "fn probe() -> u8 {
    1
}

fn solo() {}
";

fn triplet(path: &str, base: &str, ours: &str, theirs: &str) -> ParsedTriplet {
    let outcome =
        parse_structural_triplet(path, base.as_bytes(), ours.as_bytes(), theirs.as_bytes())
            .expect("parser operation");
    match outcome {
        StructuralParseOutcome::Parsed(parsed) => *parsed,
        StructuralParseOutcome::Declined(decline) => panic!("fixture declined: {decline:?}"),
    }
}

fn regions(path: &str, base: &str, ours: &str, theirs: &str) -> TripletRegions {
    index_triplet(path, &triplet(path, base, ours, theirs)).expect("indexed triplet")
}

fn single(path: &str, source: &str) -> RegionIndex {
    regions(path, source, source, source).base().clone()
}

fn rejection<T: Debug>(result: Result<T>) -> StructuralIdentityRejection {
    match result {
        Err(Error::StructuralIdentity { reason }) => reason,
        other => panic!("expected a structural identity rejection, got {other:?}"),
    }
}

fn key(scope: &[(&str, &str)], kind: &str, name: &str) -> EntityKey {
    let scope = scope
        .iter()
        .map(|(kind, name)| ScopeSegment::new(kind, name).expect("scope segment"))
        .collect();
    EntityKey::new(scope, kind, name).expect("entity key")
}

fn line_of(source: &str, needle: &str) -> u32 {
    let offset = source.find(needle).expect("needle in fixture");
    let line = source[..offset].matches('\n').count() + 1;
    u32::try_from(line).expect("line fits u32")
}

fn base_entity(identity: &RegionIdentity) -> Option<BaseEntityId> {
    match identity.anchor() {
        RegionAnchor::Entity { base_entity, .. } => *base_entity,
        RegionAnchor::LineRange(reason) => panic!("expected an entity anchor, got {reason:?}"),
    }
}

#[test]
fn unchanged_and_moved_entities_keep_one_base_identity() {
    let regions = regions(RUST_PATH, MOVED_BASE, MOVED_OURS, MOVED_BASE);
    let base = regions.base();
    let ours = regions.side(BlobSide::Ours);
    let base_regions = base.entity_regions(base).expect("base regions");
    let expected_keys = [
        key(&[], "function_item", "alpha"),
        key(&[], "function_item", "beta"),
        key(&[], "struct_item", "Widget"),
        key(&[], "impl_item", "Widget"),
        key(&[("impl_item", "Widget")], "function_item", "new"),
    ];
    assert!(!base_regions.is_empty());
    assert_eq!(base_regions.len(), expected_keys.len());
    let base_ids: BTreeSet<BaseEntityId> = base_regions
        .iter()
        .map(|region| base_entity(region).expect("every base entity anchors to itself"))
        .collect();
    assert_eq!(base_ids.len(), base_regions.len());

    let mut matched = 0;
    for expected in &expected_keys {
        let in_base = base.entity(expected, base).expect("base lookup").expect("base entity");
        let in_ours = ours.entity(expected, base).expect("ours lookup").expect("ours entity");
        let in_theirs =
            regions.theirs().entity(expected, base).expect("theirs lookup").expect("entity");
        assert_eq!(in_ours.entity_key(), Some(expected));
        assert_eq!(base_entity(&in_ours), base_entity(&in_base));
        assert_eq!(in_theirs, in_base);
        assert_eq!(in_ours.base_blob_oid(), base.blob_oid());
        assert_eq!(in_ours.blob_oid(), ours.blob_oid());
        assert_eq!(in_ours.version(), REGION_IDENTITY_VERSION);
        matched += 1;
    }
    assert_eq!(matched, expected_keys.len());

    let alpha = key(&[], "function_item", "alpha");
    let moved = ours.entity(&alpha, base).expect("lookup").expect("moved alpha");
    let original = base.entity(&alpha, base).expect("lookup").expect("base alpha");
    assert_ne!(moved.line_span(), original.line_span());
    assert_ne!(moved.byte_span(), original.byte_span());
    assert_eq!(moved.line_span().first(), line_of(MOVED_OURS, "fn alpha"));

    let gamma = ours
        .entity(&key(&[], "function_item", "gamma"), base)
        .expect("lookup")
        .expect("added gamma");
    assert_eq!(base_entity(&gamma), None);
    assert_eq!(base.entity(&key(&[], "function_item", "gamma"), base).expect("lookup"), None);

    let oid = git2::Oid::hash_object(git2::ObjectType::Blob, MOVED_OURS.as_bytes()).expect("oid");
    assert_eq!(ours.blob_oid().as_str(), oid.to_string());
}

#[test]
fn ambiguous_names_are_rejected_with_a_typed_error() {
    let regions = regions(RUST_PATH, AMBIGUOUS_BASE, AMBIGUOUS_OURS, AMBIGUOUS_BASE);
    let base = regions.base();
    let probe = key(&[], "function_item", "probe");
    assert_eq!(rejection(base.entity(&probe, base)), StructuralIdentityRejection::EntityAmbiguous);

    let base_regions = base.entity_regions(base).expect("base regions");
    assert!(!base_regions.is_empty());
    let ambiguous = base_regions
        .iter()
        .filter(|region| {
            region.anchor() == &RegionAnchor::LineRange(LineRangeReason::AmbiguousEntity)
        })
        .count();
    assert_eq!((base_regions.len(), ambiguous), (3, 2));

    let ours = regions.ours();
    assert_eq!(rejection(ours.entity(&probe, base)), StructuralIdentityRejection::EntityAmbiguous);
    let solo = ours.entity(&key(&[], "function_item", "solo"), base).expect("lookup");
    assert!(solo.is_some_and(|region| base_entity(&region).is_some()));

    let json = "[{\"id\": 1}, {\"id\": 2}]\n";
    let json_index = single("fixtures/ids.json", json);
    assert_eq!(
        rejection(json_index.entity(&key(&[], "pair", "id"), &json_index)),
        StructuralIdentityRejection::EntityAmbiguous
    );
}
