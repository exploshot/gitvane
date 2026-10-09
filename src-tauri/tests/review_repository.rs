use std::collections::BTreeSet;

use proc_macro2::{TokenStream, TokenTree};
use syn::{FnArg, Item, Path, Token, Type, parse::Parser, punctuated::Punctuated};

const EXPECTED_COMMAND_COUNT: usize = 348;
const MINIMUM_COMMAND_POPULATION: usize = 200;
const EXPECTED_PROGRESS_COMMAND_COUNT: usize = 3;
const MINIMUM_REVIEW_COMMAND_POPULATION: usize = 8;
const COMMAND_MACRO: &str = "collect_commands";
const PROGRESS_ARGUMENT: &str = "progress";

fn command_registrations(tokens: TokenStream, registrations: &mut Vec<String>) {
    let mut tokens = tokens.into_iter();
    while let Some(token) = tokens.next() {
        match token {
            TokenTree::Ident(identifier) if identifier == COMMAND_MACRO => {
                assert!(
                    matches!(tokens.next(), Some(TokenTree::Punct(punctuation)) if punctuation.as_char() == '!')
                );
                let Some(TokenTree::Group(arguments)) = tokens.next() else {
                    panic!("command macro arguments missing")
                };
                let paths = Punctuated::<Path, Token![,]>::parse_terminated
                    .parse2(arguments.stream())
                    .expect("registered command paths must parse");
                registrations.extend(paths.into_iter().map(|path| {
                    path.segments.last().expect("command path has a name").ident.to_string()
                }));
            }
            TokenTree::Group(group) => command_registrations(group.stream(), registrations),
            _ => {}
        }
    }
}

fn registered_commands() -> Vec<String> {
    let source = include_str!("../src/lib.rs");
    syn::parse_file(source).expect("IPC source must parse");
    let mut registrations = Vec::new();
    command_registrations(source.parse().expect("IPC tokens must parse"), &mut registrations);
    registrations
}

#[test]
fn ipc_inventory_matches_registered_commands() {
    let registrations = registered_commands();
    assert!(registrations.len() >= MINIMUM_COMMAND_POPULATION);
    let unique: BTreeSet<_> = registrations.iter().collect();
    assert_eq!(registrations.len(), EXPECTED_COMMAND_COUNT);
    assert_eq!(unique.len(), registrations.len());
    for command in [
        "analyze_pull_request",
        "get_review_analysis_manifest",
        "get_review_analysis_page",
        "get_review_file_diff",
        "preview_stack_submission",
        "confirm_stack_submission",
        "stack_revision",
        "get_worktree_overlaps",
        "read_stack_branch_summaries",
        "create_stack",
        "update_stack",
        "load_recent_repositories",
        "replace_recent_repositories",
        "get_model_provider_snapshot",
        "add_model_provider_account",
        "remove_model_provider_account",
        "reorder_model_provider_accounts",
        "set_model_provider_account_enabled",
        "set_model_provider_account_concurrency",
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
        "resolve_preview_identity",
        "inspect_context_target",
        "get_file_history",
        "get_file_blame",
    ] {
        assert!(unique.contains(&command.to_owned()));
    }
}

#[test]
fn ipc_inventory_includes_stack_submission_recovery() {
    let registrations = registered_commands();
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
