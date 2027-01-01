use shared_types::multiplan::{
    Multiplan, MultiplanBuildWindow, MultiplanCiStatus, MultiplanGroup, MultiplanPr,
    MultiplanPrSource, MultiplanPrStatus, MultiplanRepository, MultiplanRepositoryState,
    MultiplanSize, MultiplanSnapshot, MultiplanStep, ProviderPrIdentity,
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

pub fn release_snapshot(store: &store::SqlStore, steps: Vec<MultiplanStep>) -> MultiplanSnapshot {
    let mut snapshot = workspace_runtime::multiplan_actions::create(store, "Release".to_owned(), 1)
        .expect("create")
        .snapshot;
    let multiplan_id = snapshot.multiplan.id.clone();
    snapshot.multiplan.repository_ids.push("repository".to_owned());
    snapshot.groups.push(MultiplanGroup {
        id: "group".to_owned(),
        multiplan_id: multiplan_id.clone(),
        label: "Group".to_owned(),
        order: 0,
    });
    snapshot.prs.push(MultiplanPr {
        key: "GV-1".to_owned(),
        source: MultiplanPrSource::Local { branch_ref: "refs/heads/feature".to_owned() },
        title: "Feature".to_owned(),
        ci: MultiplanCiStatus::Green,
        steps,
        estimated_minutes: Some(5),
        ..local_pr(&multiplan_id, "pr", "repository", "")
    });
    snapshot.multiplan.revision += 1;
    store::refresh_multiplan_content_hashes(&mut snapshot).expect("hashes");
    store::save_multiplan_at_revision(store, snapshot.clone(), 1).expect("save");
    snapshot
}

pub fn provider_pr(id: &str, status: MultiplanPrStatus) -> MultiplanPr {
    MultiplanPr {
        source: MultiplanPrSource::Provider {
            identity: ProviderPrIdentity {
                provider_account_id: "provider".to_owned(),
                repository_remote_id: "remote".to_owned(),
                remote_pull_request_id: id.to_owned(),
            },
        },
        status,
        ci: MultiplanCiStatus::Green,
        size: MultiplanSize::M,
        updated_at_ms: 0,
        ..local_pr("multiplan", id, "repository", "hash")
    }
}

pub fn scheduled_snapshot(repository_ids: &[&str], prs: Vec<MultiplanPr>) -> MultiplanSnapshot {
    let multiplan = Multiplan {
        id: "multiplan".to_owned(),
        title: "Multiplan".to_owned(),
        revision: 1,
        content_hash: "hash".to_owned(),
        repository_ids: repository_ids.iter().map(|id| (*id).to_owned()).collect(),
        agent_questions_enabled: false,
        goal: None,
        created_at_ms: 0,
        updated_at_ms: 0,
    };
    let mut data = snapshot(multiplan, "group", prs);
    data.build_window = Some(MultiplanBuildWindow {
        multiplan_id: "multiplan".to_owned(),
        zone: "Europe/Berlin".to_owned(),
        local_start: "23:00".to_owned(),
        local_end: None,
        days: vec![0],
        enabled: true,
    });
    data
}
