use shared_types::local_agent_review::{
    LocalAgentReviewAvailability, LocalAgentSuggestionOutcome, LocalAgentSuggestionState,
};

#[test]
fn missing_worktree_has_a_distinct_typed_suggestion_outcome() {
    let outcome =
        LocalAgentSuggestionOutcome::Unavailable(LocalAgentReviewAvailability::WorktreeUnavailable);
    let encoded = serde_json::to_value(outcome).expect("serialize outcome");
    assert_eq!(encoded, serde_json::json!({"kind":"unavailable","data":"worktreeUnavailable"}));
}

#[test]
fn changed_anchor_has_a_stale_suggestion_state_on_the_wire() {
    let encoded = serde_json::to_value(LocalAgentSuggestionState::Stale).expect("serialize state");
    assert_eq!(encoded, serde_json::json!("stale"));
}
