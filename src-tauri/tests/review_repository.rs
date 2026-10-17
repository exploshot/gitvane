use std::collections::BTreeSet;

use syn::{FnArg, Item, Type};

mod ipc_registration {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/ipc_registration.rs"));
}

const MINIMUM_COMMAND_POPULATION: usize = 300;
// see NGG-1743
const EXPECTED_COMMAND_COUNT: usize = 415;
const EXPECTED_PROGRESS_COMMAND_COUNT: usize = 3;
const MINIMUM_REVIEW_COMMAND_POPULATION: usize = 8;
const PROGRESS_ARGUMENT: &str = "progress";

#[test]
fn analyze_command_returns_after_precompute_admission() {
    let source = include_str!("../src/review_analysis_commands.rs");
    let (_, command) =
        source.split_once("pub async fn analyze_pull_request(").expect("analysis command");
    let (command, _) =
        command.split_once("async fn load_review_analysis_manifest(").expect("command boundary");
    assert!(command.contains("enqueue_current_with_progress("));
    assert!(command.contains("Ok(None)"));
    assert!(!command.contains("status.changed()"));
    assert!(!command.contains("ReviewPrecomputeStatus::Finished"));
}

#[test]
fn awaited_review_revalidation_uses_interactive_lane() {
    use ngg::review_repository::{REVIEW_REPOSITORY_JOB_KIND, REVIEW_REVALIDATION_JOB_KIND};
    use workspace_runtime::jobs::JobLane;

    assert_eq!(REVIEW_REVALIDATION_JOB_KIND.lane(), JobLane::Interactive);
    assert_eq!(REVIEW_REPOSITORY_JOB_KIND.lane(), JobLane::Background);
    let source = include_str!("../src/review_analysis_commands.rs");
    let (_, revalidation) = source.split_once("async fn revalidate_repository(").unwrap();
    let (revalidation, _) =
        revalidation.split_once("async fn require_current_connection_ownership(").unwrap();
    assert!(revalidation.contains("access.validate("));
    assert!(!revalidation.contains("access.run("));
}

#[test]
fn ipc_inventory_matches_registered_commands() {
    let absent = ngg::repository_insights_commands::admission_failure(ngg::error::IpcError::from(
        shared_errors::Error::RepositoryPathUnavailable {
            path: std::path::PathBuf::from("missing"),
        },
    ))
    .expect("typed missing repository");
    assert!(matches!(
        absent,
        shared_types::RepositoryPrInsightsState::Unavailable {
            reason: shared_types::PrInsightsUnavailableReason::Repository,
        }
    ));
    let session = ngg::repository_insights_commands::admission_failure(ngg::error::IpcError::from(
        shared_errors::Error::RepositoryNotInSession { path: None },
    ))
    .expect_err("scope refusal must fail");
    assert_eq!(session.code, ngg::error::IpcErrorCode::RepositoryNotInSession);
    let validation =
        ngg::repository_insights_commands::admission_failure(ngg::error::IpcError::from(
            shared_errors::Error::Validation { reason: "invalid repository selection".to_owned() },
        ))
        .expect_err("validation failure must stay typed");
    assert_eq!(validation.code, ngg::error::IpcErrorCode::Validation);
    let registrations = ipc_registration::registered_source_commands();
    assert!(registrations.len() >= MINIMUM_COMMAND_POPULATION);
    assert_eq!(registrations.len(), EXPECTED_COMMAND_COUNT);
    assert_eq!(
        registrations.len(),
        include_str!("fixtures/ipc_command_signatures.txt").lines().count()
    );
    let unique: BTreeSet<_> = registrations.iter().collect();
    assert_eq!(unique.len(), registrations.len());
    for command in [
        "get_changelog",
        "analyze_pull_request",
        "get_review_analysis_manifest",
        "get_review_analysis_page",
        "get_repository_activity",
        "get_repository_pr_insights",
        "get_review_file_diff",
        "get_file_hotspots",
        "preview_stack_submission",
        "confirm_stack_submission",
        "stack_revision",
        "get_worktree_overlaps",
        "get_history_size",
        "read_stack_branch_summaries",
        "create_stack",
        "get_repository_coupling",
        "update_stack",
        "adopt_stack_candidate",
        "load_recent_repositories",
        "replace_recent_repositories",
        "get_model_provider_snapshot",
        "add_model_provider_account",
        "remove_model_provider_account",
        "reorder_model_provider_accounts",
        "set_model_provider_account_enabled",
        "set_model_provider_account_concurrency",
        "get_agent_run_stats",
        "send_bus_message",
        "get_gui_bus_principal",
        "get_bus_mailbox_mode",
        "get_agent_bus_mailboxes",
        "set_agent_bus_mailbox_mode",
        "list_agent_bus_held_deliveries",
        "release_agent_bus_held_delivery",
        "bridge_review_bus_comment",
        "list_bus_inbox",
        "read_bus_message",
        "acknowledge_bus_delivery",
        "set_bus_mailbox_mode",
        "release_held_bus_delivery",
        "subscribe_bus_changes",
        "unsubscribe_bus_changes",
        "start_local_agent_review",
        "get_local_agent_review_capability",
        "get_ci_insights",
        "list_local_agent_reviews",
        "settle_local_agent_suggestion",
        "list_flows",
        "get_flow",
        "create_flow",
        "duplicate_flow",
        "archive_flow",
        "restore_flow",
        "save_flow_draft",
        "save_flow_version",
        "import_flow_yaml",
        "export_flow_yaml",
        "validate_flow",
        "parse_flow_yaml",
        "render_flow_yaml",
        "simulate_flow",
        "get_graph_date_map",
        "get_graph_date_selection",
        "get_graph_heat_range",
        "resolve_preview_identity",
        "revoke_preview_authorization",
        "get_message_insights",
        "save_preview_proposal",
        "authorize_preview_configuration",
        "get_preview_configuration",
        "start_preview",
        "get_preview_session",
        "stop_preview",
        "open_preview_webview",
        "set_preview_viewport",
        "navigate_preview",
        "close_preview_webview",
        "search_history",
        "inspect_context_target",
        "get_file_history",
        "get_file_blame",
        "get_preview_adapter",
        "focus_preview_instance",
    ] {
        assert!(unique.contains(&command.to_owned()));
    }
}

#[test]
fn ipc_inventory_includes_stack_submission_recovery() {
    let registrations = ipc_registration::registered_source_commands();
    assert!(registrations.iter().any(|command| command == "recover_uncertain_stack_submission"));
}

#[test]
fn analysis_and_cached_lookup_require_invocation_scoped_progress() {
    let source = syn::parse_file(include_str!("../src/review_analysis_commands.rs"))
        .expect("review commands must parse");
    let commands: Vec<_> = source
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Fn(function)
                if function.attrs.iter().any(|attribute| {
                    attribute
                        .path()
                        .segments
                        .last()
                        .is_some_and(|segment| segment.ident == "command")
                }) =>
            {
                Some(function)
            }
            _ => None,
        })
        .collect();
    assert!(commands.len() >= MINIMUM_REVIEW_COMMAND_POPULATION);
    let progress_commands: Vec<_> = commands.iter().filter(|function| {
        function.sig.inputs.iter().any(|argument| matches!(argument,
            FnArg::Typed(argument) if matches!(argument.pat.as_ref(), syn::Pat::Ident(name) if name.ident == PROGRESS_ARGUMENT)))
    }).collect();
    assert_eq!(progress_commands.len(), EXPECTED_PROGRESS_COMMAND_COUNT);
    for name in ["analyze_pull_request", "get_review_analysis_manifest", "get_review_analysis_page"]
    {
        let function = progress_commands
            .iter()
            .find(|function| function.sig.ident == name)
            .expect("review command must require progress");
        let argument = function.sig.inputs.iter().find_map(|argument| match argument {
            FnArg::Typed(argument) if matches!(argument.pat.as_ref(), syn::Pat::Ident(name) if name.ident == PROGRESS_ARGUMENT) => Some(argument),
            _ => None,
        }).expect("progress argument must be present");
        let Type::Path(path) = argument.ty.as_ref() else { panic!("progress must be a channel") };
        let segment = path.path.segments.last().expect("channel type name must be present");
        assert_eq!(segment.ident, "Channel");
        let syn::PathArguments::AngleBracketed(arguments) = &segment.arguments else {
            panic!("channel payload must be specified")
        };
        assert_eq!(arguments.args.len(), 1);
        let Some(syn::GenericArgument::Type(Type::Path(payload))) = arguments.args.first() else {
            panic!("channel payload must be a type")
        };
        assert!(payload.path.is_ident("ReviewRepositoryProgress"));
    }
    let manifest = commands
        .iter()
        .find(|function| function.sig.ident == "get_review_analysis_manifest")
        .expect("manifest command must be registered");
    assert!(manifest.sig.inputs.iter().any(|argument| matches!(
        argument,
        FnArg::Typed(argument) if matches!(argument.pat.as_ref(), syn::Pat::Ident(name) if name.ident == "queue")
    )));
    assert!(
        include_str!("../src/review_analysis_commands.rs")
            .contains("enqueue_current_with_progress")
    );
}

#[test]
fn review_repository_scheduler_result_bound_is_cloneable() {
    let source = syn::parse_file(include_str!("../src/review_repository.rs"))
        .expect("review repository source must parse");
    let methods = source
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Impl(block) => Some(block.items.iter()),
            _ => None,
        })
        .flatten()
        .filter_map(|item| match item {
            syn::ImplItem::Fn(function)
                if function.sig.ident == "run" || function.sig.ident == "run_checked" =>
            {
                Some(function)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(methods.len(), 2);
    for method in methods {
        let result = method
            .sig
            .generics
            .type_params()
            .find(|param| param.ident == "T")
            .expect("scheduler result generic must exist");
        assert!(result.bounds.iter().any(|bound| matches!(bound,
            syn::TypeParamBound::Trait(trait_bound) if trait_bound.path.is_ident("Clone"))));
    }
}
