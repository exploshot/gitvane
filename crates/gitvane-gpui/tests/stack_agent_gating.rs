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
