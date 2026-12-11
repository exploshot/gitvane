use gitvane_gpui::copy;
use gitvane_gpui::model::{AgentLane, StackAction, agent_entries};

const LANES: [AgentLane; 3] = [AgentLane::Unknown, AgentLane::Withheld, AgentLane::Offered];

#[test]
fn resolve_with_agent_is_offered_only_when_a_lane_is_available() {
    assert!(LANES.len() >= 3);
    let offering: Vec<AgentLane> = LANES
        .into_iter()
        .filter(|lane| {
            agent_entries(*lane, None)
                .iter()
                .flat_map(|entry| entry.actions.iter())
                .any(|(action, _)| *action == StackAction::ResolveWithAgent)
        })
        .collect();
    assert_eq!(offering, vec![AgentLane::Offered]);
}

#[test]
fn a_withheld_lane_shows_the_refusal_hint_without_actions() {
    let entries = agent_entries(AgentLane::Withheld, None);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].detail, copy::STACK_CONFLICT_AGENT_UNAVAILABLE);
    assert!(entries[0].actions.is_empty());
    assert!(agent_entries(AgentLane::Unknown, None).is_empty());
}
