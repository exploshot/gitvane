use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;

use git_engine::structural_match::{
    match_structural_triplet, match_structural_triplet_within, AddedEntity, EntityMatch,
    EntityMatchState, EntityOutcome, MatchDeclineReason, MatchEvidence, Placement, SideMatching,
    StructuralMatchOutcome, TripletMatching, MAX_MATCH_COMPARISONS, MAX_SIMILARITY_CANDIDATES,
    MIN_SIMILARITY_PERMILLE, STRUCTURAL_MATCH_VERSION,
};
use git_engine::structural_parse::{
    parse_structural_triplet, BlobSide, ParsedTriplet, StructuralDeclineReason,
    StructuralParseOutcome,
};

const RUST_PATH: &str = "src/widget.rs";
const TYPESCRIPT_PATH: &str = "src/counter.ts";
const VUE_PATH: &str = "src/views/Counter.vue";
const JSON_PATH: &str = "config/settings.json";
const REPEATED_RUNS: usize = 8;
const LOADED_WORKERS: usize = 4;
const BURNER_THREADS: usize = 4;
const OVER_BUDGET_FUNCTIONS: usize = 1100;
const TYPESCRIPT_SIGNATURE_KIND: &str = "function_signature";
const TYPESCRIPT_DECLARATION_KIND: &str = "function_declaration";
const TYPESCRIPT_FUNCTION_KEYWORD: &str = "function ";
const STATEMENT_END: char = ';';
const VUE_SCRIPT_OPEN: &str = "<template>
  <p>{{ count }}</p>
</template>
<script setup lang=\"ts\">
";
const VUE_SCRIPT_CLOSE: &str = "</script>
";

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

const SCOPE_BASE: &str = "fn helper(value: u32) -> u32 {
    value + 1
}

fn caller() -> u32 {
    helper(1)
}
";

const SCOPE_OURS: &str = "mod util {
    pub fn helper(value: u32) -> u32 {
        value + 2
    }
}

fn caller() -> u32 {
    util::helper(1)
}
";

const SCOPE_TWICE_OURS: &str = "mod left {
    fn helper(value: u32) -> u32 {
        value + 1
    }
}

mod right {
    fn helper(value: u32) -> u32 {
        value + 1
    }
}

fn caller() -> u32 {
    left::helper(1)
}
";

const UNRELATED_BASE: &str = "fn lonely() -> u8 {
    1
}
";

const UNRELATED_OURS: &str = "fn different(text: String, bytes: Vec<u8>) -> Option<String> {
    Some(text.repeat(bytes.len()))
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

const TYPESCRIPT_RENAME_BASE: &str = "export function total(values: number[]): number {
  let sum = 0;
  for (const value of values) {
    sum += value;
  }
  return sum;
}

export const unit = 1;
";

const TYPESCRIPT_RENAME_OURS: &str = "export function sumAll(values: number[]): number {
  let sum = 0;
  for (const value of values) {
    sum += value;
  }
  return sum * unit;
}

export const unit = 1;
";

const TYPESCRIPT_METHOD_BASE: &str = "export class Source {
  label(): string {
    return \"source\" + \"-\" + \"label\";
  }
}

export class Target {
  size = 0;
}
";

const TYPESCRIPT_METHOD_OURS: &str = "export class Source {
}

export class Target {
  size = 0;
  label(): string {
    return \"source\" + \"-\" + \"label\";
  }
}
";

const TYPESCRIPT_OVERLOAD_BASE: &str = "function probe(value: string): string;
function probe(value: number): number;
function probe(value: string | number): string | number {
  return value;
}
";

const TYPESCRIPT_OVERLOAD_OURS: &str = "function probe(value: string): string;
function probe(value: string | number): string | number {
  return value;
}
";

const TYPESCRIPT_TIE_BASE: &str = "export function first(): number {
  return 1;
}

export const keep = 0;
";

const TYPESCRIPT_TIE_OURS: &str = "export function one(): number {
  return 1;
}

export function uno(): number {
  return 1;
}

export const keep = 0;
";

const TYPESCRIPT_MOVED_BASE: &str = "const count = 2;
function bump() {
  return count + 1;
}
function reset() {
  return 0;
}
function double() {
  return count * 2;
}
";

const TYPESCRIPT_MOVED_OURS: &str = "const count = 2;
function reset() {
  return 0;
}
function double() {
  return count * 2;
}
function bump() {
  return count + 1;
}
function triple() {
  return count * 3;
}
";

const VUE_BASE: &str = "<template>
  <p>{{ count }}</p>
</template>
<script setup lang=\"ts\">
const count = 2;
function bump() {
  return count + 1;
}
</script>
";

const VUE_OURS: &str = "<template>
  <p>{{ count }}</p>
</template>
<script setup lang=\"ts\">
const count = 2;
function increment() {
  return count + 2;
}
</script>
";

const JSON_DUPLICATE_BASE: &str = "[{\"id\": 1, \"name\": \"a\"}, {\"id\": 2, \"name\": \"b\"}]\n";
const JSON_DUPLICATE_OURS: &str = "[{\"id\": 1, \"name\": \"a\"}, {\"id\": 3, \"name\": \"b\"}]\n";

const JSON_MOVED_BASE: &str = "{
  \"server\": {
    \"host\": \"localhost\",
    \"retries\": [1, 2, 3]
  },
  \"client\": {
    \"timeout\": 30
  }
}
";

const JSON_MOVED_OURS: &str = "{
  \"server\": {
    \"host\": \"localhost\"
  },
  \"client\": {
    \"timeout\": 30,
    \"retries\": [1, 2, 3]
  }
}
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

fn vue(script: &str) -> String {
    format!("{VUE_SCRIPT_OPEN}{script}{VUE_SCRIPT_CLOSE}")
}

fn typescript_and_vue(base: &str, ours: &str) -> [(&'static str, String, String); 2] {
    [(TYPESCRIPT_PATH, base.to_owned(), ours.to_owned()), (VUE_PATH, vue(base), vue(ours))]
}

fn overload_signatures(source: &str) -> usize {
    source
        .lines()
        .filter(|line| {
            line.starts_with(TYPESCRIPT_FUNCTION_KEYWORD) && line.ends_with(STATEMENT_END)
        })
        .count()
}

fn over_budget_sources() -> (String, String) {
    let base: String =
        (0..OVER_BUDGET_FUNCTIONS).map(|index| format!("fn base_{index:04}() {{}}\n")).collect();
    let ours: String =
        (0..OVER_BUDGET_FUNCTIONS).map(|index| format!("fn side_{index:04}() {{}}\n")).collect();
    (base, ours)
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
fn typescript_rename_with_edit_matches_by_similarity() {
    let matching = matched(
        TYPESCRIPT_PATH,
        TYPESCRIPT_RENAME_BASE,
        TYPESCRIPT_RENAME_OURS,
        TYPESCRIPT_RENAME_BASE,
    );
    let renamed = entity_match(matching.ours(), "total");
    assert_eq!(renamed.side_key.name(), "sumAll");
    assert!(renamed.renamed && renamed.edited);
    assert!(matches!(renamed.evidence, MatchEvidence::Similarity { .. }));
    let unit = entity_match(matching.ours(), "unit");
    assert!(!unit.edited && !unit.renamed);
}

#[test]
fn vue_script_rename_with_edit_matches_by_similarity() {
    let matching = matched(VUE_PATH, VUE_BASE, VUE_OURS, VUE_BASE);
    let renamed = entity_match(matching.ours(), "bump");
    assert_eq!(renamed.side_key.name(), "increment");
    assert!(renamed.renamed && renamed.edited);
    assert!(matches!(renamed.evidence, MatchEvidence::Similarity { .. }));
    let count = entity_match(matching.ours(), "count");
    assert_eq!(count.placement, Placement::InPlace);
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
fn typescript_and_vue_duplicated_overloads_decline_unless_the_subtree_is_unique() {
    let fixtures = typescript_and_vue(TYPESCRIPT_OVERLOAD_BASE, TYPESCRIPT_OVERLOAD_OURS);
    let mut checked = 0;
    for (path, base, ours) in &fixtures {
        let matching = matched(path, base, ours, base);
        let probes = outcomes(matching.ours(), "probe");
        let signatures: Vec<&EntityOutcome> = probes
            .iter()
            .copied()
            .filter(|probe| probe.key.kind() == TYPESCRIPT_SIGNATURE_KIND)
            .collect();
        assert_eq!(signatures.len(), overload_signatures(TYPESCRIPT_OVERLOAD_BASE), "{path}");
        assert!(signatures.len() > overload_signatures(TYPESCRIPT_OVERLOAD_OURS), "{path}");
        assert!(matches!(
            signatures[0].state,
            EntityMatchState::Matched(EntityMatch {
                evidence: MatchEvidence::IdenticalSubtree,
                ..
            })
        ));
        assert_eq!(
            signatures[1].state,
            EntityMatchState::Declined(MatchDeclineReason::DuplicateKey),
            "{path}"
        );
        let implementations: Vec<&EntityOutcome> = probes
            .iter()
            .copied()
            .filter(|probe| probe.key.kind() == TYPESCRIPT_DECLARATION_KIND)
            .collect();
        assert_eq!(implementations.len(), probes.len() - signatures.len(), "{path}");
        assert!(!implementations.is_empty(), "{path}");
        for implementation in implementations {
            match &implementation.state {
                EntityMatchState::Matched(found) => assert!(!found.edited && !found.renamed),
                other => panic!("{path} implementation was not matched: {other:?}"),
            }
        }
        checked += 1;
    }
    assert_eq!(checked, fixtures.len());
}

#[test]
fn typescript_and_vue_tied_candidates_decline() {
    let fixtures = typescript_and_vue(TYPESCRIPT_TIE_BASE, TYPESCRIPT_TIE_OURS);
    let mut checked = 0;
    for (path, base, ours) in &fixtures {
        let tie = matched(path, base, ours, base);
        assert_eq!(declined(tie.ours(), "first"), MatchDeclineReason::TiedCandidates, "{path}");
        let added = added_names(tie.ours());
        assert!(added.len() >= occurrences(TYPESCRIPT_TIE_OURS, "(): number"), "{path}");
        assert!(added.contains("one") && added.contains("uno"), "{path}");
        let keep = entity_match(tie.ours(), "keep");
        assert!(!keep.edited && !keep.renamed, "{path}");
        checked += 1;
    }
    assert_eq!(checked, fixtures.len());
}

#[test]
fn vue_script_moves_and_changed_scope_carry_explicit_placement() {
    let base = vue(TYPESCRIPT_MOVED_BASE);
    let moved = matched(VUE_PATH, &base, &vue(TYPESCRIPT_MOVED_OURS), &base);
    let ours = moved.ours();
    assert!(
        ours.entities().len() >= occurrences(TYPESCRIPT_MOVED_BASE, TYPESCRIPT_FUNCTION_KEYWORD)
    );
    let bump = entity_match(ours, "bump");
    assert_eq!(bump.evidence, MatchEvidence::IdenticalSubtree);
    assert_eq!(bump.placement, Placement::Reordered);
    assert!(!bump.edited && !bump.renamed);
    let stable = ["reset", "double", "count"];
    for name in stable {
        let found = entity_match(ours, name);
        assert_eq!(found.placement, Placement::InPlace, "{name}");
        assert!(!found.edited && !found.renamed, "{name}");
    }
    assert_eq!(added_names(ours), BTreeSet::from(["triple".to_owned()]));

    let method_base = vue(TYPESCRIPT_METHOD_BASE);
    let method = matched(VUE_PATH, &method_base, &vue(TYPESCRIPT_METHOD_OURS), &method_base);
    let label = entity_match(method.ours(), "label");
    assert_eq!(label.placement, Placement::Reparented);
    assert_eq!(label.evidence, MatchEvidence::IdenticalSubtree);
    assert_eq!(label.side_key.scope()[0].name(), "Target");
    assert!(!label.edited && !label.renamed);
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
fn changed_scope_is_reparented_or_declined_when_ambiguous() {
    let moved = matched(RUST_PATH, SCOPE_BASE, SCOPE_OURS, SCOPE_BASE);
    let helper = entity_match(moved.ours(), "helper");
    assert_eq!(helper.placement, Placement::Reparented);
    assert!(helper.edited && !helper.renamed);
    assert_eq!(
        helper.side_key.scope().len(),
        outcome(moved.ours(), "helper").key.scope().len() + 1
    );
    assert!(added_names(moved.ours()).contains("util"));

    let twice = matched(RUST_PATH, SCOPE_BASE, SCOPE_TWICE_OURS, SCOPE_BASE);
    assert_eq!(declined(twice.ours(), "helper"), MatchDeclineReason::TiedCandidates);

    let json = matched(JSON_PATH, JSON_MOVED_BASE, JSON_MOVED_OURS, JSON_MOVED_BASE);
    let retries = entity_match(json.ours(), "retries");
    assert_eq!(retries.placement, Placement::Reparented);
    assert_eq!(retries.evidence, MatchEvidence::IdenticalSubtree);
    assert_eq!(retries.side_key.scope()[0].name(), "client");
    let host = entity_match(json.ours(), "host");
    assert_eq!(host.placement, Placement::InPlace);

    let method = matched(
        TYPESCRIPT_PATH,
        TYPESCRIPT_METHOD_BASE,
        TYPESCRIPT_METHOD_OURS,
        TYPESCRIPT_METHOD_BASE,
    );
    let label = entity_match(method.ours(), "label");
    assert_eq!(label.placement, Placement::Reparented);
    assert_eq!(label.side_key.scope()[0].name(), "Target");
    assert!(!label.edited);
}

#[test]
fn candidate_overflow_and_dissimilar_bodies_do_not_guess() {
    let flood: String = (0..=MAX_SIMILARITY_CANDIDATES)
        .map(|index| format!("fn flood_{index:02}() -> u8 {{\n    1\n}}\n"))
        .collect();
    let overflow = matched(RUST_PATH, TIE_BASE, &format!("{flood}fn keep() {{}}\n"), TIE_BASE);
    assert_eq!(declined(overflow.ours(), "first"), MatchDeclineReason::CandidateOverflow);
    assert!(overflow.ours().added().len() > MAX_SIMILARITY_CANDIDATES);

    let unrelated = matched(RUST_PATH, UNRELATED_BASE, UNRELATED_OURS, UNRELATED_BASE);
    assert_eq!(outcome(unrelated.ours(), "lonely").state, EntityMatchState::Unmatched);
    assert_eq!(added_names(unrelated.ours()), BTreeSet::from(["different".to_owned()]));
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

#[test]
fn repeated_and_permuted_runs_are_identical() {
    let fixtures = [
        (RUST_PATH, MOVED_BASE, MOVED_OURS, RENAME_BASE),
        (RUST_PATH, SCOPE_BASE, SCOPE_OURS, SCOPE_TWICE_OURS),
        (RUST_PATH, COLLISION_BASE, COLLISION_OURS, COLLISION_THEIRS),
        (TYPESCRIPT_PATH, TYPESCRIPT_METHOD_BASE, TYPESCRIPT_METHOD_OURS, TYPESCRIPT_METHOD_BASE),
        (VUE_PATH, VUE_BASE, VUE_OURS, VUE_BASE),
        (JSON_PATH, JSON_MOVED_BASE, JSON_MOVED_OURS, JSON_MOVED_BASE),
    ];
    let mut compared = 0;
    for (path, base, ours, theirs) in fixtures {
        let first = matched(path, base, ours, theirs);
        for _ in 0..REPEATED_RUNS {
            assert_eq!(matched(path, base, ours, theirs), first);
        }
        let swapped = matched(path, base, theirs, ours);
        assert_eq!(swapped.ours(), first.theirs());
        assert_eq!(swapped.theirs(), first.ours());
        assert_eq!(swapped.comparisons(), first.comparisons());
        assert!(first.comparisons() > 0);
        compared += 1;
    }
    assert!(compared > 0);
    assert_eq!(compared, fixtures.len());
}

#[test]
fn the_comparison_budget_is_exact_and_declines_by_count() {
    let parsed = triplet(RUST_PATH, SCOPE_BASE, SCOPE_OURS, SCOPE_TWICE_OURS);
    let unlimited = match_structural_triplet(RUST_PATH, &parsed).expect("matcher operation");
    let StructuralMatchOutcome::Matched(full) = &unlimited else {
        panic!("fixture must match: {unlimited:?}");
    };
    let used = full.comparisons();
    assert!(used > 0 && used <= MAX_MATCH_COMPARISONS);

    let at_budget =
        match_structural_triplet_within(RUST_PATH, &parsed, used).expect("matcher operation");
    assert_eq!(at_budget, unlimited);

    let beyond =
        match_structural_triplet_within(RUST_PATH, &parsed, used - 1).expect("matcher operation");
    match beyond {
        StructuralMatchOutcome::Declined(decline) => {
            assert_eq!(decline.reason, StructuralDeclineReason::ComparisonBudget);
            assert!(decline.side.is_some());
        }
        other => panic!("one step below the count must decline: {other:?}"),
    }
}

#[test]
fn a_zero_comparison_limit_declines_before_building_trees() {
    let parsed = triplet(RUST_PATH, SCOPE_BASE, SCOPE_OURS, SCOPE_TWICE_OURS);
    let declined =
        match_structural_triplet_within(RUST_PATH, &parsed, 0).expect("matcher operation");
    match declined {
        StructuralMatchOutcome::Declined(decline) => {
            assert_eq!(decline.reason, StructuralDeclineReason::ComparisonBudget);
            assert_eq!(decline.side, Some(BlobSide::Base));
        }
        other => panic!("a zero limit must decline before preprocessing: {other:?}"),
    }
}

#[test]
fn the_default_budget_declines_a_triplet_that_needs_more_comparisons() {
    let (base, ours) = over_budget_sources();
    let parsed = triplet(RUST_PATH, &base, &ours, &base);
    let declined = match_structural_triplet(RUST_PATH, &parsed).expect("matcher operation");
    match &declined {
        StructuralMatchOutcome::Declined(decline) => {
            assert_eq!(decline.reason, StructuralDeclineReason::ComparisonBudget);
            assert_eq!(decline.side, Some(BlobSide::Ours));
        }
        other => panic!("over-budget triplet must decline: {other:?}"),
    }
    let unbounded =
        match_structural_triplet_within(RUST_PATH, &parsed, usize::MAX).expect("matcher operation");
    match unbounded {
        StructuralMatchOutcome::Matched(matching) => {
            assert!(matching.comparisons() > MAX_MATCH_COMPARISONS);
            assert!(matching.ours().entities().len() >= OVER_BUDGET_FUNCTIONS);
        }
        other => panic!("unbounded run must match: {other:?}"),
    }
}

#[test]
fn outcomes_at_and_beyond_the_budget_agree_under_load() {
    let small = triplet(RUST_PATH, SCOPE_BASE, SCOPE_OURS, SCOPE_TWICE_OURS);
    let StructuralMatchOutcome::Matched(full) =
        match_structural_triplet(RUST_PATH, &small).expect("matcher operation")
    else {
        panic!("fixture must match");
    };
    let used = full.comparisons();
    let (base, ours) = over_budget_sources();
    let large = Arc::new(triplet(RUST_PATH, &base, &ours, &base));
    let small = Arc::new(small);
    let limits = [used, used - 1, MAX_MATCH_COMPARISONS];
    let quiet: Vec<(StructuralMatchOutcome, StructuralMatchOutcome)> = limits
        .iter()
        .map(|limit| {
            (
                match_structural_triplet_within(RUST_PATH, &small, *limit).expect("small"),
                match_structural_triplet_within(RUST_PATH, &large, *limit).expect("large"),
            )
        })
        .collect();

    let running = Arc::new(AtomicBool::new(true));
    let burners: Vec<_> = (0..BURNER_THREADS)
        .map(|seed| {
            let running = Arc::clone(&running);
            thread::spawn(move || {
                let mut state = seed as u64;
                while running.load(Ordering::Relaxed) {
                    state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                }
                state
            })
        })
        .collect();
    let workers: Vec<_> = (0..LOADED_WORKERS)
        .map(|_| {
            let (small, large) = (Arc::clone(&small), Arc::clone(&large));
            thread::spawn(move || {
                limits
                    .iter()
                    .map(|limit| {
                        (
                            match_structural_triplet_within(RUST_PATH, &small, *limit)
                                .expect("small"),
                            match_structural_triplet_within(RUST_PATH, &large, *limit)
                                .expect("large"),
                        )
                    })
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    let loaded: Vec<_> = workers.into_iter().map(|worker| worker.join().expect("worker")).collect();
    running.store(false, Ordering::Relaxed);
    for burner in burners {
        burner.join().expect("burner");
    }

    assert_eq!(loaded.len(), LOADED_WORKERS);
    assert_eq!(quiet.len(), limits.len());
    for run in &loaded {
        assert_eq!(run, &quiet);
    }
    assert!(matches!(quiet[0].0, StructuralMatchOutcome::Matched(_)));
    assert!(matches!(quiet[1].0, StructuralMatchOutcome::Declined(_)));
    assert!(matches!(quiet[2].1, StructuralMatchOutcome::Declined(_)));
}
