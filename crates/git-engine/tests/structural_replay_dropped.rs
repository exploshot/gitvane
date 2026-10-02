use git_engine::structural_replay::inspect_dropped_entities;
use sha2::{Digest, Sha256};

const PATH: &str = "src/lib.rs";
const BASE: &str = "fn value() { old(); }\n";
const UPSTREAM: &str = "fn value() { upstream(); }\n";
const BRANCH: &str = "fn value() { branch(); }\n";
const THIRD: &str = "fn value() { third(); }\n";

#[test]
fn winner_selection_reports_the_upstream_entity_text_and_hash() {
    let dropped = inspect_dropped_entities(
        PATH,
        BASE.as_bytes(),
        UPSTREAM.as_bytes(),
        BRANCH.as_bytes(),
        BRANCH.as_bytes(),
    )
    .expect("inspect winner");
    assert_eq!(dropped.len(), 1);
    let entity = &dropped[0];
    assert_eq!(entity.entity_kind, "function_item");
    assert_eq!(entity.qualified_name, "value");
    assert_eq!(entity.file_path, PATH);
    assert_eq!(entity.dropped_text, UPSTREAM.trim_end());
    assert_eq!(
        entity.content_sha256,
        format!("{:x}", Sha256::digest(UPSTREAM.trim_end().as_bytes()))
    );
}

#[test]
fn preserving_the_upstream_entity_reports_no_drop() {
    let dropped = inspect_dropped_entities(
        PATH,
        BASE.as_bytes(),
        UPSTREAM.as_bytes(),
        BRANCH.as_bytes(),
        UPSTREAM.as_bytes(),
    )
    .expect("inspect retained entity");
    assert_eq!(UPSTREAM.matches("fn ").count(), 1);
    assert_ne!(UPSTREAM, BASE);
    assert!(dropped.is_empty());
}

#[test]
fn resolving_to_base_records_the_upstream_edit() {
    let dropped = inspect_dropped_entities(
        PATH,
        BASE.as_bytes(),
        UPSTREAM.as_bytes(),
        BRANCH.as_bytes(),
        BASE.as_bytes(),
    )
    .expect("inspect base resolution");
    assert_eq!(dropped.len(), 1);
    assert_eq!(dropped[0].dropped_text, UPSTREAM.trim_end());
    assert_eq!(
        dropped[0].content_sha256,
        format!("{:x}", Sha256::digest(UPSTREAM.trim_end().as_bytes()))
    );
}

#[test]
fn deleting_the_entity_records_the_upstream_edit() {
    let dropped = inspect_dropped_entities(
        PATH,
        BASE.as_bytes(),
        UPSTREAM.as_bytes(),
        BRANCH.as_bytes(),
        b"",
    )
    .expect("inspect deletion");
    assert_eq!(dropped.len(), 1);
    assert_eq!(dropped[0].dropped_text, UPSTREAM.trim_end());
    assert_eq!(
        dropped[0].content_sha256,
        format!("{:x}", Sha256::digest(UPSTREAM.trim_end().as_bytes()))
    );
}

#[test]
fn a_third_version_records_the_upstream_edit() {
    let dropped = inspect_dropped_entities(
        PATH,
        BASE.as_bytes(),
        UPSTREAM.as_bytes(),
        BRANCH.as_bytes(),
        THIRD.as_bytes(),
    )
    .expect("inspect third version");
    assert_eq!(dropped.len(), 1);
    assert_eq!(dropped[0].dropped_text, UPSTREAM.trim_end());
    assert_eq!(
        dropped[0].content_sha256,
        format!("{:x}", Sha256::digest(UPSTREAM.trim_end().as_bytes()))
    );
}

#[test]
fn unchanged_upstream_entity_is_not_reported_as_dropped() {
    let dropped = inspect_dropped_entities(
        PATH,
        BASE.as_bytes(),
        BASE.as_bytes(),
        BRANCH.as_bytes(),
        BRANCH.as_bytes(),
    )
    .expect("inspect unchanged upstream");
    assert_eq!(BASE.matches("fn ").count(), 1);
    assert_eq!(dropped.len(), 0);
}
