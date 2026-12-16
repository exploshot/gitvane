use shared_errors::Error;
use shared_types::{
    PR_QUERY_MAX_CLAUSES, PR_QUERY_MAX_DEPTH, PR_QUERY_MAX_LABEL_BYTES, PR_QUERY_MAX_TEXT_BYTES,
    PrQuery, PrQueryRange, PrQueryReview, PrQueryState,
};

fn author(name: &str) -> PrQuery {
    PrQuery::Author(name.to_string())
}

fn nested_not(wrappers: usize) -> PrQuery {
    let mut query = author("alice");
    for _ in 0..wrappers {
        query = PrQuery::Not(Box::new(query));
    }
    query
}

fn assert_validation(outcome: Result<impl std::fmt::Debug, Error>, subject: &str) {
    match outcome {
        Ok(accepted) => panic!("{subject} was accepted: {accepted:?}"),
        Err(Error::Validation { .. }) => (),
        Err(other) => panic!("{subject} produced the wrong variant: {other:?}"),
    }
}

#[test]
fn a_compound_query_round_trips_through_json() {
    let query = PrQuery::And(vec![
        PrQuery::Or(vec![author("alice"), author("bob")]),
        PrQuery::Not(Box::new(PrQuery::State(PrQueryState::Closed))),
        PrQuery::Label("blocked".to_string()),
        PrQuery::RepoPattern("exploshot/".to_string()),
        PrQuery::State(PrQueryState::Open),
    ]);

    let encoded = query.to_validated_json().expect("encoded query");
    assert!(!encoded.is_empty());
    let decoded = PrQuery::from_validated_json(&encoded).expect("decoded query");
    assert_eq!(decoded, query);

    let variants = [
        author("alice"),
        PrQuery::State(PrQueryState::Merged),
        PrQuery::Label("blocked".to_string()),
        PrQuery::RepoPattern("exploshot/".to_string()),
    ];
    for variant in &variants {
        let encoded = variant.to_validated_json().expect("encoded variant");
        assert_eq!(PrQuery::from_validated_json(&encoded).expect("decoded variant"), *variant);
    }
}

fn with_unknown_field(query: &PrQuery, field: &str) -> String {
    let encoded = query.to_validated_json().expect("encoded query");
    let mut object: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&encoded).expect("query object");
    object.insert(field.to_string(), serde_json::Value::Bool(true));
    serde_json::to_string(&object).expect("payload with an unknown field")
}

#[test]
fn a_multi_key_enum_payload_is_refused() {
    let sources = [
        author("alice"),
        PrQuery::State(PrQueryState::Open),
        PrQuery::Label("blocked".to_string()),
    ];
    let rejected: Vec<String> =
        sources.iter().map(|query| with_unknown_field(query, "unexpected")).collect();
    assert!(rejected.len() >= 3);

    let mut refused = 0usize;
    for payload in &rejected {
        assert_validation(PrQuery::from_validated_json(payload), "query with an unknown field");
        refused += 1;
    }
    assert_eq!(refused, rejected.len());
}

#[test]
fn a_query_deeper_than_the_depth_bound_is_rejected() {
    let accepted = nested_not(PR_QUERY_MAX_DEPTH - 1);
    assert!(accepted.validated().is_ok());

    let rejected: Vec<PrQuery> =
        (PR_QUERY_MAX_DEPTH..=PR_QUERY_MAX_DEPTH + 2).map(nested_not).collect();
    assert!(!rejected.is_empty());

    let mut refused = 0usize;
    for candidate in &rejected {
        assert_validation(candidate.validated(), "over-deep query");
        refused += 1;
    }
    assert_eq!(refused, rejected.len());
}

#[test]
fn a_query_over_the_clause_bound_is_rejected() {
    let accepted = PrQuery::And((0..PR_QUERY_MAX_CLAUSES - 1).map(|_| author("alice")).collect());
    assert!(accepted.validated().is_ok());

    let rejected: Vec<PrQuery> = (PR_QUERY_MAX_CLAUSES..PR_QUERY_MAX_CLAUSES + 3)
        .map(|count| PrQuery::And((0..count).map(|_| author("alice")).collect()))
        .collect();
    assert!(!rejected.is_empty());

    let mut refused = 0usize;
    for candidate in &rejected {
        assert_validation(candidate.validated(), "over-budget query");
        refused += 1;
    }
    assert_eq!(refused, rejected.len());
}

#[test]
fn an_oversized_text_payload_is_rejected() {
    let accepted = "a".repeat(PR_QUERY_MAX_TEXT_BYTES);
    let acceptable = [
        author(&accepted),
        PrQuery::TitleContains(accepted.clone()),
        PrQuery::RepoPattern(accepted.clone()),
    ];
    for query in &acceptable {
        assert!(query.validated().is_ok());
    }

    let oversized = "a".repeat(PR_QUERY_MAX_TEXT_BYTES + 1);
    let rejected = [
        author(&oversized),
        PrQuery::TitleContains(oversized.clone()),
        PrQuery::RepoPattern(oversized.clone()),
    ];

    let mut refused = 0usize;
    for query in &rejected {
        assert_validation(query.validated(), "oversized text payload");
        refused += 1;
    }
    assert_eq!(refused, rejected.len());
}

#[test]
fn an_empty_and_group_is_rejected() {
    assert_validation(PrQuery::And(Vec::new()).validated(), "empty and group");
    assert!(PrQuery::And(vec![author("alice")]).validated().is_ok());
}

#[test]
fn an_empty_or_group_is_rejected() {
    assert_validation(PrQuery::Or(Vec::new()).validated(), "empty or group");
    assert!(PrQuery::Or(vec![author("alice")]).validated().is_ok());
}

const UNIFIED_TEXT_PREDICATE_COUNT: usize = 8;
const PR_QUERY_VARIANT_COUNT: usize = 15;

#[test]
fn a_text_predicate_at_the_byte_cap_validates() {
    let valid_text = "a".repeat(PR_QUERY_MAX_TEXT_BYTES);
    let candidates = [
        PrQuery::Author(valid_text.clone()),
        PrQuery::RepoPattern(valid_text.clone()),
        PrQuery::RepoIdEquals(valid_text.clone()),
        PrQuery::TitleContains(valid_text.clone()),
        PrQuery::HeadOidEquals(valid_text.clone()),
        PrQuery::Assignee(valid_text.clone()),
        PrQuery::ReviewRequested(valid_text.clone()),
        PrQuery::CiStatus(valid_text),
    ];
    assert_eq!(candidates.len(), UNIFIED_TEXT_PREDICATE_COUNT);
    for candidate in &candidates {
        assert!(candidate.validated().is_ok());
    }
}

#[test]
fn a_text_predicate_one_byte_over_is_rejected() {
    let oversized = "a".repeat(PR_QUERY_MAX_TEXT_BYTES + 1);
    let candidates = [
        PrQuery::Author(oversized.clone()),
        PrQuery::RepoPattern(oversized.clone()),
        PrQuery::RepoIdEquals(oversized.clone()),
        PrQuery::TitleContains(oversized.clone()),
        PrQuery::HeadOidEquals(oversized.clone()),
        PrQuery::Assignee(oversized.clone()),
        PrQuery::ReviewRequested(oversized.clone()),
        PrQuery::CiStatus(oversized),
    ];
    assert_eq!(candidates.len(), UNIFIED_TEXT_PREDICATE_COUNT);
    for candidate in &candidates {
        assert_validation(candidate.validated(), "oversized text predicate");
    }
}

#[test]
fn a_label_predicate_uses_the_label_byte_cap() {
    let valid_label = "a".repeat(PR_QUERY_MAX_LABEL_BYTES);
    let accepted = PrQuery::Label(valid_label);
    assert!(accepted.validated().is_ok());

    let oversized_label = "a".repeat(PR_QUERY_MAX_LABEL_BYTES + 1);
    let rejected = PrQuery::Label(oversized_label);
    assert_validation(rejected.validated(), "oversized label predicate");
}

#[test]
fn every_pr_query_variant_round_trips_through_validated_json() {
    let variants = [
        PrQuery::And(vec![PrQuery::State(PrQueryState::Open)]),
        PrQuery::Or(vec![PrQuery::State(PrQueryState::Open)]),
        PrQuery::Not(Box::new(PrQuery::State(PrQueryState::Closed))),
        PrQuery::Author("alice".to_string()),
        PrQuery::State(PrQueryState::Merged),
        PrQuery::Label("bug".to_string()),
        PrQuery::RepoPattern("repo".to_string()),
        PrQuery::RepoIdEquals("repo123".to_string()),
        PrQuery::TitleContains("fix".to_string()),
        PrQuery::HeadOidEquals("0123456789abcdef0123456789abcdef01234567".to_string()),
        PrQuery::Assignee("bob".to_string()),
        PrQuery::ReviewRequested("carol".to_string()),
        PrQuery::CiStatus("success".to_string()),
        PrQuery::HasConflict(true),
        PrQuery::IsStacked(false),
    ];
    assert_eq!(variants.len(), PR_QUERY_VARIANT_COUNT);
    for variant in &variants {
        let encoded = variant.to_validated_json().expect("encoded variant");
        let decoded = PrQuery::from_validated_json(&encoded).expect("decoded variant");
        assert_eq!(&decoded, variant);
    }
}

#[test]
fn deserialization_stops_at_clause_depth_and_text_budgets() {
    let clauses = vec![r#"{"state":"open"}"#; PR_QUERY_MAX_CLAUSES * PR_QUERY_MAX_CLAUSES];
    let wide = format!(r#"{{"and":[{}]}}"#, clauses.join(","));
    let error = serde_json::from_str::<PrQuery>(&wide).expect_err("overwide query");
    assert!(error.column() < wide.len() / 2);

    let mut deep = r#"{"state":"open"}"#.to_string();
    for _ in 0..PR_QUERY_MAX_DEPTH {
        deep = format!(r#"{{"not":{deep}}}"#);
    }
    assert!(serde_json::from_str::<PrQuery>(&deep).is_err());

    for (predicate, budget) in
        [("author", PR_QUERY_MAX_TEXT_BYTES), ("label", PR_QUERY_MAX_LABEL_BYTES)]
    {
        let text = "x".repeat(budget + 1);
        let wire = format!(r#"{{"{predicate}":"{text}"}}"#);
        assert!(serde_json::from_str::<PrQuery>(&wire).is_err());
    }
}

const QUALIFIER_VARIANT_COUNT: usize = 13;

#[test]
fn qualifier_variants_round_trip_and_ranges_are_validated() {
    let range = PrQueryRange { min: Some(10), max: Some(20) };
    let open_below = PrQueryRange { min: None, max: Some(5) };
    let variants = [
        PrQuery::HeadBranch("feat/a".to_string()),
        PrQuery::BaseBranch("main".to_string()),
        PrQuery::ReviewedBy("carol".to_string()),
        PrQuery::ApprovedBy("dave".to_string()),
        PrQuery::Involves("@me".to_string()),
        PrQuery::Review(PrQueryReview::ChangesRequested),
        PrQuery::HasAssignee(false),
        PrQuery::HasLabel(true),
        PrQuery::Created(range),
        PrQuery::Updated(open_below),
        PrQuery::Merged(range),
        PrQuery::Closed(open_below),
        PrQuery::Comments(range),
    ];
    assert_eq!(variants.len(), QUALIFIER_VARIANT_COUNT);
    for variant in &variants {
        let encoded = variant.to_validated_json().expect("encoded variant");
        assert_eq!(&PrQuery::from_validated_json(&encoded).expect("decoded variant"), variant);
    }
    let rejected = [
        PrQuery::Created(PrQueryRange { min: None, max: None }),
        PrQuery::Comments(PrQueryRange { min: Some(3), max: Some(2) }),
        PrQuery::HeadBranch(String::new()),
    ];
    assert!(rejected.len() >= 3);
    for query in &rejected {
        assert_validation(query.validated(), "invalid qualifier");
        let wire = serde_json::to_string(query).expect("wire form");
        assert!(serde_json::from_str::<PrQuery>(&wire).is_err());
    }
}
