use shared_types::multiplan::{
    Multiplan, MultiplanCiStatus, MultiplanGroup, MultiplanPr, MultiplanPrSource,
    MultiplanPrStatus, MultiplanRepository, MultiplanRepositoryState, MultiplanSize,
    MultiplanSnapshot,
};

pub fn local_pr(
    multiplan_id: &str,
    id: &str,
    repository_id: &str,
    content_hash: &str,
) -> MultiplanPr {
    MultiplanPr {
        id: id.to_owned(),
        multiplan_id: multiplan_id.to_owned(),
        key: id.to_owned(),
        source: MultiplanPrSource::Local { branch_ref: format!("refs/heads/{id}") },
        repository_id: repository_id.to_owned(),
        repository: MultiplanRepository::unresolved(repository_id),
        repository_state: MultiplanRepositoryState::Available,
        group_id: "group".to_owned(),
        title: id.to_owned(),
        stack_id: None,
        stack_position: None,
        status: MultiplanPrStatus::NotStarted,
        ci: MultiplanCiStatus::Unknown,
        live_state: None,
        content_hash: content_hash.to_owned(),
        steps: Vec::new(),
        verify_checks: Vec::new(),
        size: MultiplanSize::S,
        estimated_minutes: None,
        updated_at_ms: 1,
    }
}

pub fn snapshot(multiplan: Multiplan, group_id: &str, prs: Vec<MultiplanPr>) -> MultiplanSnapshot {
    MultiplanSnapshot {
        groups: vec![MultiplanGroup {
            id: group_id.to_owned(),
            multiplan_id: multiplan.id.clone(),
            label: "Group".to_owned(),
            order: 0,
        }],
        multiplan,
        prs,
        dependencies: Vec::new(),
        questions: Vec::new(),
        decisions: Vec::new(),
        approvals: Vec::new(),
        read_marks: Vec::new(),
        build_window: None,
    }
}
