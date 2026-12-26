use shared_errors::{Error, FlowRejection};
use shared_types::flow::{
    FlowDefinition, FlowEdge, FlowLimits, FlowNode, FlowNodeSettings, FlowNodeType, FlowPackage,
    FlowPosition,
};
use shared_types::release_flow::{FlowReleaseSettings, MAX_RELEASE_STEPS, PromotionMode};
use workspace_runtime::{flow_execution, flows};

fn definition() -> FlowDefinition {
    let steps = [
        (FlowNodeType::ReleaseFetch, FlowReleaseSettings::Fetch { remote: "origin".into() }),
        (
            FlowNodeType::ReleasePromote,
            FlowReleaseSettings::Promote {
                remote: "origin".into(),
                from: "develop".into(),
                to: "main".into(),
                mode: PromotionMode::MergeCommit,
            },
        ),
        (
            FlowNodeType::ReleaseTag,
            FlowReleaseSettings::Tag { branch: "main".into(), message: Some("Release".into()) },
        ),
        (
            FlowNodeType::ReleaseCommand,
            FlowReleaseSettings::Command {
                branch: "main".into(),
                command: "printf 'ready\\n'\n\ttrue".into(),
                timeout_secs: 60,
            },
        ),
        (FlowNodeType::ReleasePush, FlowReleaseSettings::Push { remote: "origin".into() }),
    ];
    let mut nodes = vec![node("start".into(), FlowNodeType::PackageReceived, None)];
    nodes.extend(
        steps
            .into_iter()
            .enumerate()
            .map(|(index, (kind, settings))| node(format!("step-{index}"), kind, Some(settings))),
    );
    nodes.push(node("end".into(), FlowNodeType::DeliveryCleanup, None));
    let mut definition = FlowDefinition {
        version: flows::FLOW_SCHEMA_VERSION,
        id: "release-contract".into(),
        name: "Release contract".into(),
        limits: FlowLimits { max_parallel_agents: 1, max_steps: 1 },
        nodes,
        edges: Vec::new(),
    };
    wire(&mut definition);
    definition
}

fn node(id: String, kind: FlowNodeType, release: Option<FlowReleaseSettings>) -> FlowNode {
    FlowNode {
        label: id.clone(),
        id,
        kind,
        position: FlowPosition { x: 0, y: 0 },
        settings: FlowNodeSettings { release, ..FlowNodeSettings::default() },
    }
}

fn wire(definition: &mut FlowDefinition) {
    definition.edges = definition
        .nodes
        .windows(2)
        .map(|pair| FlowEdge {
            from: pair[0].id.clone(),
            to: pair[1].id.clone(),
            outcome: if pair[0].kind == FlowNodeType::PackageReceived {
                "received"
            } else {
                "completed"
            }
            .into(),
        })
        .collect();
}

fn rejects(definition: &FlowDefinition, expected: FlowRejection) {
    assert!(
        matches!(flows::validate(definition), Err(Error::Flow { reason }) if reason == expected)
    );
}

#[test]
fn five_release_kinds_round_trip_as_plain_yaml_maps() {
    let original = definition();
    let yaml = flows::export_yaml(&original).expect("export");
    assert!(!yaml.contains('!'));
    let decoded = flows::import_yaml(&yaml).expect("import");
    let kinds: std::collections::BTreeSet<_> = decoded
        .nodes
        .iter()
        .filter(|node| node.kind.is_release())
        .map(|node| serde_json::to_string(&node.kind).expect("kind"))
        .collect();
    assert_eq!(kinds.len(), 5);
    assert_eq!(decoded, original);
    for node in decoded.nodes.iter().filter(|node| node.kind.is_release()) {
        assert_eq!(flows::outcomes(node.kind), &["completed"]);
    }
}

#[test]
fn release_validation_refuses_mixed_steps_multiple_tags_and_remotes() {
    let mut mixed = definition();
    mixed.nodes.insert(1, node("agent".into(), FlowNodeType::AgentsRun, None));
    mixed.nodes[1].settings = flows::default_settings(FlowNodeType::AgentsRun, 1);
    wire(&mut mixed);
    rejects(&mixed, FlowRejection::ReleaseMixed);
    let mut tags = definition();
    tags.nodes.insert(
        1,
        node(
            "tag-two".into(),
            FlowNodeType::ReleaseTag,
            Some(FlowReleaseSettings::Tag { branch: "main".into(), message: None }),
        ),
    );
    wire(&mut tags);
    rejects(&tags, FlowRejection::Settings);
    let mut remotes = definition();
    remotes.nodes[1].settings.release = Some(FlowReleaseSettings::Fetch { remote: "other".into() });
    rejects(&remotes, FlowRejection::Settings);
}

#[test]
fn release_commands_refuse_hidden_text_and_bounds() {
    let original = definition();
    let index = original
        .nodes
        .iter()
        .position(|node| node.kind == FlowNodeType::ReleaseCommand)
        .expect("command");
    let commands = [
        "echo \u{202e}hidden",
        "echo \u{200b}hidden",
        "echo\u{001b}[31m",
        "echo\rhidden",
        "",
        "  ",
    ];
    let mut covered = 0;
    for command in commands {
        let mut candidate = original.clone();
        candidate.nodes[index].settings.release = Some(FlowReleaseSettings::Command {
            branch: "main".into(),
            command: command.into(),
            timeout_secs: 1,
        });
        rejects(&candidate, FlowRejection::Settings);
        covered += 1;
    }
    assert_eq!(covered, commands.len());
    assert!(covered > 0);
    for timeout_secs in [0, 3601] {
        let mut candidate = original.clone();
        candidate.nodes[index].settings.release = Some(FlowReleaseSettings::Command {
            branch: "main".into(),
            command: "true".into(),
            timeout_secs,
        });
        rejects(&candidate, FlowRejection::Settings);
    }
    let mut candidate = original;
    candidate.nodes[index].settings.release = Some(FlowReleaseSettings::Command {
        branch: "main".into(),
        command: "x".repeat(4097),
        timeout_secs: 1,
    });
    rejects(&candidate, FlowRejection::Settings);
}

#[test]
fn release_settings_and_chain_shape_are_checked() {
    let mut mismatch = definition();
    mismatch.nodes[1].kind = FlowNodeType::ReleasePush;
    rejects(&mismatch, FlowRejection::Settings);
    let mut same = definition();
    same.nodes[2].settings.release = Some(FlowReleaseSettings::Promote {
        remote: "origin".into(),
        from: "main".into(),
        to: "main".into(),
        mode: PromotionMode::FastForwardOnly,
    });
    rejects(&same, FlowRejection::Settings);
    let mut branch = definition();
    branch.nodes[3].settings.release =
        Some(FlowReleaseSettings::Tag { branch: "../main".into(), message: None });
    rejects(&branch, FlowRejection::Settings);
    let mut no_remote = definition();
    no_remote.nodes.retain(|node| {
        !matches!(
            node.kind,
            FlowNodeType::ReleaseFetch | FlowNodeType::ReleasePromote | FlowNodeType::ReleasePush
        )
    });
    wire(&mut no_remote);
    rejects(&no_remote, FlowRejection::Settings);
    let mut diamond = definition();
    diamond.edges[1].to = diamond.nodes[3].id.clone();
    rejects(&diamond, FlowRejection::Settings);
    let mut too_many = definition();
    for index in 0..MAX_RELEASE_STEPS {
        too_many.nodes.insert(
            1,
            node(
                format!("extra-{index}"),
                FlowNodeType::ReleaseFetch,
                Some(FlowReleaseSettings::Fetch { remote: "origin".into() }),
            ),
        );
    }
    wire(&mut too_many);
    rejects(&too_many, FlowRejection::Size);
}

#[test]
fn release_execution_refuses_before_a_runner_can_claim_success() {
    let package = FlowPackage {
        repository_path: "/workspace/repository".into(),
        title: "Release".into(),
        brief: "Release".into(),
        target_branch: "main".into(),
        plan: None,
        multiplan_approval: None,
    };
    assert!(matches!(
        flow_execution::start("run".into(), 1, definition(), package, 1),
        Err(Error::Flow { reason: FlowRejection::ReleaseNotAvailableHere })
    ));
}

struct RefusingRunner;

impl flow_execution::FlowNodeRunner for RefusingRunner {
    fn execute<'a>(
        &'a self,
        _node: &'a FlowNode,
        _execution: &'a mut shared_types::flow::FlowExecution,
        _progress: &'a dyn flow_execution::FlowProgress,
    ) -> workspace_runtime::release_host::ReleaseFuture<'a, flow_execution::FlowNodeResult> {
        Box::pin(async { Err(Error::Flow { reason: FlowRejection::ReleaseNotAvailableHere }) })
    }

    fn integrate<'a>(
        &'a self,
        _execution: &'a shared_types::flow::FlowExecution,
        _progress: &'a dyn flow_execution::FlowProgress,
    ) -> workspace_runtime::release_host::ReleaseFuture<'a, ()> {
        Box::pin(async { Err(Error::Flow { reason: FlowRejection::ReleaseNotAvailableHere }) })
    }
}

#[tokio::test]
async fn future_release_service_calls_refuse_without_storing_a_run() {
    use std::sync::Arc;
    use workspace_runtime::flow_service::FlowService;
    let directory = tempfile::tempdir().expect("directory");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("store"));
    let service = FlowService::new(Arc::clone(&store), Arc::new(RefusingRunner));
    assert!(matches!(
        service.preview_release("release".into(), 1, "/workspace/repo".into(), None).await,
        Err(Error::Flow { reason: FlowRejection::ReleaseNotAvailableHere })
    ));
    assert!(matches!(
        service
            .start_release("release".into(), 1, "/workspace/repo".into(), None, "d".repeat(64))
            .await,
        Err(Error::Flow { reason: FlowRejection::ReleaseNotAvailableHere })
    ));
    assert!(matches!(
        service.preview_remaining("run".into()).await,
        Err(Error::Flow { reason: FlowRejection::ReleaseNotAvailableHere })
    ));
    assert!(matches!(
        service.resume_release("run".into(), 0, None).await,
        Err(Error::Flow { reason: FlowRejection::ReleaseNotAvailableHere })
    ));
    assert!(matches!(
        service.close_release("run".into(), 0, true).await,
        Err(Error::Flow { reason: FlowRejection::ReleaseNotAvailableHere })
    ));
    let flow = definition();
    store.create_flow(flow.clone()).await.expect("flow");
    store.save_flow_version(flow.id.clone(), flows::validate).await.expect("version");
    let package = FlowPackage {
        repository_path: "/workspace/repo".into(),
        title: "Release".into(),
        brief: "Release".into(),
        target_branch: "main".into(),
        plan: None,
        multiplan_approval: None,
    };
    assert!(matches!(
        service.start(flow.id.clone(), 1, package).await,
        Err(Error::Flow { reason: FlowRejection::ReleaseNotAvailableHere })
    ));
    let stored_flow = store.get_flow(flow.id.clone()).await.expect("stored flow");
    assert!(!stored_flow.versions.is_empty());
    let runs = store.list_flow_executions(flow.id).await.expect("runs");
    assert!(runs.is_empty());
}

#[test]
fn host_requests_are_available_without_a_concrete_host() {
    use shared_types::agent_runtime::IsolationClass;
    use workspace_runtime::release_host::{ReleaseCommandRequest, ReleaseRefState};
    let _: fn(&dyn workspace_runtime::release_host::ReleaseHost) = |_| {};
    let state = ReleaseRefState {
        ref_name: "refs/heads/main".into(),
        local: Some("a".repeat(40)),
        remote: None,
        peeled: None,
        parents: Vec::new(),
        tree: None,
        tag_message: None,
    };
    let request = ReleaseCommandRequest {
        commit: state.local.expect("tip"),
        command: "true".into(),
        isolation: IsolationClass::Host,
        timeout_secs: 1,
    };
    assert_eq!(request.commit, "a".repeat(40));
    assert_eq!(request.command, "true");
    assert_eq!(request.isolation, IsolationClass::Host);
    assert_eq!(request.timeout_secs, 1);
}

#[test]
fn release_plan_read_refuses_remote_serialization() {
    use shared_types::release_flow::{ReleasePlanRequest, ReleaseStep};
    use workspace_runtime::reads::ReadOperation;
    let flow = definition();
    let steps: Vec<_> = flow
        .nodes
        .into_iter()
        .filter_map(|node| {
            node.settings.release.map(|settings| ReleaseStep { node_id: node.id, settings })
        })
        .collect();
    assert_eq!(steps.len(), 5);
    let operation = ReadOperation::ReleasePlan {
        request: ReleasePlanRequest {
            first_node_id: steps[0].node_id.clone(),
            steps,
            tag_name: None,
            isolation: None,
        },
    };
    assert_eq!(operation.command_name(), "release_plan");
    assert!(matches!(
        operation.remote_history_request(),
        Err(Error::Flow { reason: FlowRejection::ReleaseNotAvailableHere })
    ));
}
