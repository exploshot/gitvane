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
