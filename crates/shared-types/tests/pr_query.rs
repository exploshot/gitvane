use shared_errors::Error;
use shared_types::{
    PrQuery, PrQueryState, PR_QUERY_MAX_CLAUSES, PR_QUERY_MAX_DEPTH, PR_QUERY_MAX_TEXT_BYTES,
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
    assert!(variants.len() >= 4);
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
        PrQuery::Label(accepted.clone()),
        PrQuery::RepoPattern(accepted.clone()),
    ];
    assert!(acceptable.len() >= 3);
    for query in &acceptable {
        assert!(query.validated().is_ok());
    }

    let oversized = "a".repeat(PR_QUERY_MAX_TEXT_BYTES + 1);
    let rejected = [
        author(&oversized),
        PrQuery::Label(oversized.clone()),
        PrQuery::RepoPattern(oversized.clone()),
    ];
    assert!(rejected.len() >= 3);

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
