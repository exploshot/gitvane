// see NGG-359
use shared_types::{ViewerTeam, ViewerTeams, MAX_TEAM_IDENTIFIER_BYTES, MAX_VIEWER_TEAMS};

const ORGANIZATION: &str = "Exploshot";
const TEAM: &str = "Core-Reviewers";

#[test]
fn a_viewer_team_folds_its_identifiers_to_lowercase() {
    let team = ViewerTeam::new(ORGANIZATION, TEAM).unwrap();
    assert_eq!(team.organization_login(), "exploshot");
    assert_eq!(team.team_slug(), "core-reviewers");
}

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

#[test]
fn a_viewer_team_set_collapses_case_duplicates_and_is_bounded() {
    let teams = ViewerTeams::new([
        ViewerTeam::new(ORGANIZATION, TEAM).unwrap(),
        ViewerTeam::new("exploshot", "core-reviewers").unwrap(),
        ViewerTeam::new("other-org", "core-reviewers").unwrap(),
    ])
    .unwrap();
    assert_eq!(teams.len(), 2);

    let over_limit = (0..=MAX_VIEWER_TEAMS)
        .map(|index| ViewerTeam::new(ORGANIZATION, &format!("team-{index}")).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(over_limit.len(), MAX_VIEWER_TEAMS + 1);
    assert!(ViewerTeams::new(over_limit).is_err());
    assert!(ViewerTeams::none().is_empty());
}
