// see NGG-359
use shared_types::{MAX_TEAM_IDENTIFIER_BYTES, ViewerTeam};

const ORGANIZATION: &str = "Exploshot";
const TEAM: &str = "Core-Reviewers";

#[test]
fn a_viewer_team_rejects_path_like_or_unbounded_identifiers() {
    let oversized = "a".repeat(MAX_TEAM_IDENTIFIER_BYTES + 1);
    let rejected = [
        ("", TEAM),
        (ORGANIZATION, ""),
        ("exploshot/ngg", TEAM),
        (ORGANIZATION, "core\\reviewers"),
        (ORGANIZATION, "core:reviewers"),
        (ORGANIZATION, ".."),
        (ORGANIZATION, "core reviewers"),
        (ORGANIZATION, "core\nreviewers"),
        (oversized.as_str(), TEAM),
    ];
    assert_eq!(rejected.len(), 9);
    let accepted: Vec<_> = rejected
        .iter()
        .filter(|(organization, slug)| ViewerTeam::new(organization, slug).is_ok())
        .collect();
    assert!(accepted.is_empty(), "accepted {accepted:?}");
}
