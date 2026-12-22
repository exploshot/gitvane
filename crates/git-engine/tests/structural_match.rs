use std::collections::BTreeSet;

use git_engine::structural_match::{
    AddedEntity, EntityMatch, EntityMatchState, EntityOutcome, MIN_SIMILARITY_PERMILLE,
    MatchDeclineReason, MatchEvidence, Placement, STRUCTURAL_MATCH_VERSION, SideMatching,
    StructuralMatchOutcome, TripletMatching, match_structural_triplet,
};
use git_engine::structural_parse::{
    ParsedTriplet, StructuralParseOutcome, parse_structural_triplet,
};

const RUST_PATH: &str = "src/widget.rs";
const JSON_PATH: &str = "config/settings.json";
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

const RENAME_BASE: &str = "fn compute(input: u32) -> u32 {
    let doubled = input * 2;
    doubled + 1
}

fn keep() {}
";

const RENAME_OURS: &str = "fn calculate(input: u32) -> u32 {
    let doubled = input * 2;
    doubled + 3
}

fn keep() {}
";

const TIE_BASE: &str = "fn first() -> u8 {
    1
}

fn keep() {}
";

const TIE_OURS: &str = "fn one() -> u8 {
    1
}

fn uno() -> u8 {
    1
}

fn keep() {}
";

const CONTESTED_BASE: &str = "fn x() -> u32 {
    10 + 20 + 30
}

fn y() -> u32 {
    10 + 20 + 99
}
";

const CONTESTED_OURS: &str = "fn z() -> u32 {
    10 + 20 + 30
}
";

const COLLISION_BASE: &str = "fn old_name(input: u32) -> u32 {
    let doubled = input * 2;
    doubled + 1
}
";

const COLLISION_OURS: &str = "fn new_name(input: u32) -> u32 {
    let doubled = input * 2;
    doubled + 1
}
";

const COLLISION_THEIRS: &str = "fn old_name(input: u32) -> u32 {
    let doubled = input * 2;
    doubled + 1
}

fn new_name() {}
";

const JSON_DUPLICATE_BASE: &str = "[{\"id\": 1, \"name\": \"a\"}, {\"id\": 2, \"name\": \"b\"}]\n";
const JSON_DUPLICATE_OURS: &str = "[{\"id\": 1, \"name\": \"a\"}, {\"id\": 3, \"name\": \"b\"}]\n";

fn triplet(path: &str, base: &str, ours: &str, theirs: &str) -> ParsedTriplet {
    let outcome =
        parse_structural_triplet(path, base.as_bytes(), ours.as_bytes(), theirs.as_bytes())
            .expect("parser operation");
    match outcome {
        StructuralParseOutcome::Parsed(parsed) => *parsed,
        StructuralParseOutcome::Declined(decline) => panic!("fixture declined: {decline:?}"),
    }
}

fn matched(path: &str, base: &str, ours: &str, theirs: &str) -> TripletMatching {
    let parsed = triplet(path, base, ours, theirs);
    match match_structural_triplet(path, &parsed).expect("matcher operation") {
        StructuralMatchOutcome::Matched(matching) => *matching,
        StructuralMatchOutcome::Declined(decline) => panic!("matcher declined: {decline:?}"),
    }
}

fn outcome<'m>(side: &'m SideMatching, name: &str) -> &'m EntityOutcome {
    let found: Vec<&EntityOutcome> =
        side.entities().iter().filter(|outcome| outcome.key.name() == name).collect();
    assert_eq!(found.len(), 1, "exactly one base entity named {name}");
    found[0]
}

fn outcomes<'m>(side: &'m SideMatching, name: &str) -> Vec<&'m EntityOutcome> {
    side.entities().iter().filter(|outcome| outcome.key.name() == name).collect()
}

fn entity_match<'m>(side: &'m SideMatching, name: &str) -> &'m EntityMatch {
    match &outcome(side, name).state {
        EntityMatchState::Matched(found) => found,
        other => panic!("{name} was not matched: {other:?}"),
    }
}

fn declined(side: &SideMatching, name: &str) -> MatchDeclineReason {
    match &outcome(side, name).state {
        EntityMatchState::Declined(reason) => *reason,
        other => panic!("{name} did not decline: {other:?}"),
    }
}

fn added_names(side: &SideMatching) -> BTreeSet<String> {
    side.added().iter().map(|added: &AddedEntity| added.key.name().to_owned()).collect()
}

fn occurrences(source: &str, needle: &str) -> usize {
    source.matches(needle).count()
}

#[test]
fn unique_moves_are_identical_subtrees_with_explicit_placement() {
    let matching = matched(RUST_PATH, MOVED_BASE, MOVED_OURS, MOVED_BASE);
    assert_eq!(matching.version(), STRUCTURAL_MATCH_VERSION);
    let ours = matching.ours();
    assert!(ours.entities().len() >= occurrences(MOVED_BASE, "fn "));

    let alpha = entity_match(ours, "alpha");
    assert_eq!(alpha.evidence, MatchEvidence::IdenticalSubtree);
    assert_eq!(alpha.placement, Placement::Reordered);
    assert!(!alpha.edited && !alpha.renamed);

    let widgets = outcomes(ours, "Widget");
    assert_eq!(
        widgets.len(),
        occurrences(MOVED_BASE, "Widget;") + occurrences(MOVED_BASE, "impl ")
    );
    let mut stable: Vec<&EntityMatch> = vec![entity_match(ours, "beta"), entity_match(ours, "new")];
    for widget in widgets {
        match &widget.state {
            EntityMatchState::Matched(found) => stable.push(found),
            other => panic!("Widget was not matched: {other:?}"),
        }
    }
    assert!(stable.len() >= occurrences(MOVED_BASE, "Widget"));
    for found in stable {
        assert_eq!(found.placement, Placement::InPlace, "{found:?}");
        assert!(!found.edited && !found.renamed, "{found:?}");
    }
    assert_eq!(added_names(ours), BTreeSet::from(["gamma".to_owned()]));

    let theirs = matching.theirs();
    let unchanged: Vec<&EntityOutcome> = theirs.entities().iter().collect();
    assert_eq!(unchanged.len(), ours.entities().len());
    for entry in unchanged {
        match &entry.state {
            EntityMatchState::Matched(found) => {
                assert_eq!(found.placement, Placement::InPlace);
                assert_eq!(found.side_node, entry.base_node);
            }
            other => panic!("unchanged side must match everything: {other:?}"),
        }
    }
    assert!(theirs.added().is_empty());
}

#[test]
fn rust_rename_with_edit_matches_by_similarity() {
    let matching = matched(RUST_PATH, RENAME_BASE, RENAME_OURS, RENAME_BASE);
    let renamed = entity_match(matching.ours(), "compute");
    assert_eq!(renamed.side_key.name(), "calculate");
    assert!(renamed.renamed && renamed.edited);
    assert_eq!(renamed.placement, Placement::InPlace);
    match renamed.evidence {
        MatchEvidence::Similarity { permille } => assert!(permille >= MIN_SIMILARITY_PERMILLE),
        other => panic!("expected similarity evidence, got {other:?}"),
    }
    assert!(matching.ours().added().is_empty());
    let base_node = outcome(matching.ours(), "compute").base_node;
    assert_eq!(matching.ours().side_node(base_node), Some(renamed.side_node));
}

#[test]
fn duplicated_names_decline_unless_the_subtree_is_unique() {
    let matching = matched(RUST_PATH, AMBIGUOUS_BASE, AMBIGUOUS_OURS, AMBIGUOUS_BASE);
    let probes = outcomes(matching.ours(), "probe");
    assert_eq!(probes.len(), occurrences(AMBIGUOUS_BASE, "fn probe"));
    let states: Vec<&EntityMatchState> = probes.iter().map(|probe| &probe.state).collect();
    assert!(matches!(
        states[0],
        EntityMatchState::Matched(EntityMatch { evidence: MatchEvidence::IdenticalSubtree, .. })
    ));
    assert_eq!(states[1], &EntityMatchState::Declined(MatchDeclineReason::DuplicateKey));

    let json = matched(JSON_PATH, JSON_DUPLICATE_BASE, JSON_DUPLICATE_OURS, JSON_DUPLICATE_BASE);
    let ids = outcomes(json.ours(), "id");
    assert_eq!(ids.len(), occurrences(JSON_DUPLICATE_BASE, "\"id\""));
    assert!(matches!(ids[0].state, EntityMatchState::Matched(_)));
    assert_eq!(ids[1].state, EntityMatchState::Declined(MatchDeclineReason::DuplicateKey));
    let names = outcomes(json.ours(), "name");
    assert_eq!(names.len(), occurrences(JSON_DUPLICATE_BASE, "\"name\""));
    for name in names {
        assert!(matches!(name.state, EntityMatchState::Matched(_)));
    }
}

#[test]
fn tied_and_contested_candidates_decline() {
    let tie = matched(RUST_PATH, TIE_BASE, TIE_OURS, TIE_BASE);
    assert_eq!(declined(tie.ours(), "first"), MatchDeclineReason::TiedCandidates);
    let added = added_names(tie.ours());
    assert!(added.len() >= occurrences(TIE_OURS, "-> u8"));
    assert!(added.contains("one") && added.contains("uno"));

    let contested = matched(RUST_PATH, CONTESTED_BASE, CONTESTED_OURS, CONTESTED_BASE);
    let winner = entity_match(contested.ours(), "x");
    assert_eq!(winner.side_key.name(), "z");
    assert_eq!(declined(contested.ours(), "y"), MatchDeclineReason::ContestedCandidate);
}

#[test]
fn composed_sides_decline_a_rename_onto_a_key_the_other_side_adds() {
    let matching = matched(RUST_PATH, COLLISION_BASE, COLLISION_OURS, COLLISION_THEIRS);
    assert_eq!(declined(matching.ours(), "old_name"), MatchDeclineReason::KeyCollision);
    assert!(added_names(matching.ours()).contains("new_name"));
    let theirs = entity_match(matching.theirs(), "old_name");
    assert!(!theirs.edited && !theirs.renamed);
    assert!(added_names(matching.theirs()).contains("new_name"));

    let alone = matched(RUST_PATH, COLLISION_BASE, COLLISION_OURS, COLLISION_BASE);
    assert!(entity_match(alone.ours(), "old_name").renamed);
}
