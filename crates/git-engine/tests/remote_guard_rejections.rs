#[path = "../src/credentials.rs"]
pub mod credentials;
#[path = "../src/ref_prefixes.rs"]
mod ref_prefixes;
#[path = "../src/remote_guard.rs"]
pub mod remote_guard;

use remote_guard::{bounded_push_rejections, sanitized_rejected_ref_name};
use shared_errors::PushRejection;

const MAX_REJECTED_REF_NAME_LENGTH: usize = 256;
const MAX_PUSH_REJECTIONS: usize = 64;
const OVERSIZED_MULTIPLIER: usize = 4;
const REQUESTED_REF: &str = "refs/heads/feature";
const CONTROL_REPLACEMENT: char = ' ';
const REASON: &str = "rejected";

#[test]
fn a_rejected_ref_name_is_capped_even_when_it_matches_the_requested_ref() {
    let requested = REQUESTED_REF.repeat(MAX_REJECTED_REF_NAME_LENGTH);
    assert!(requested.chars().count() > MAX_REJECTED_REF_NAME_LENGTH);

    let sanitized = sanitized_rejected_ref_name(&requested);

    assert_eq!(sanitized.chars().count(), MAX_REJECTED_REF_NAME_LENGTH);
    assert!(requested.starts_with(&sanitized));
}

#[test]
fn a_rejected_ref_name_replaces_control_characters_and_caps_the_remainder() {
    let reported = format!("refs/heads/\u{1b}[2J{}", "a".repeat(MAX_REJECTED_REF_NAME_LENGTH));
    assert!(reported.chars().count() > MAX_REJECTED_REF_NAME_LENGTH);

    let sanitized = sanitized_rejected_ref_name(&reported);

    assert_eq!(sanitized.chars().count(), MAX_REJECTED_REF_NAME_LENGTH);
    assert!(sanitized.contains(CONTROL_REPLACEMENT));
    assert!(!sanitized.chars().any(char::is_control));
}

#[test]
fn a_short_rejected_ref_name_survives_unchanged() {
    assert_eq!(sanitized_rejected_ref_name(REQUESTED_REF), REQUESTED_REF);
    let remote_ref = format!("{}origin/main", ref_prefixes::REMOTE_BRANCH_REF_PREFIX);
    assert_eq!(sanitized_rejected_ref_name(&remote_ref), remote_ref);
}

#[test]
fn the_rejection_array_is_capped_to_a_bounded_total() {
    let population = MAX_PUSH_REJECTIONS * OVERSIZED_MULTIPLIER;
    let reported: Vec<PushRejection> = (0..population)
        .map(|index| PushRejection {
            ref_name: format!("{REQUESTED_REF}-{index}"),
            reason: REASON.to_string(),
        })
        .collect();
    assert!(reported.len() > MAX_PUSH_REJECTIONS);

    let bounded = bounded_push_rejections(reported);

    assert_eq!(bounded.len(), MAX_PUSH_REJECTIONS);
    assert_eq!(bounded[0].ref_name, format!("{REQUESTED_REF}-0"));
}
