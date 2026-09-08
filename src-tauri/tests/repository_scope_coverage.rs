use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use proc_macro2::TokenTree;
use syn::visit::Visit;
use syn::{Block, Expr, File, Signature};

const REGISTRATION_MODULE: &str = "src/lib.rs";
const REGISTRATION_MACRO: &str = "collect_commands";
const SOURCE_ROOT: &str = "src";
const RUNTIME_SOURCE_ROOT: &str = "../crates/workspace-runtime/src";
const MODULE_FILE_SUFFIX: &str = ".rs";
const MODULE_DIRECTORY_FILE: &str = "mod.rs";
const BINARY_ROOT: &str = "src/main.rs";
const BINARY_DIRECTORY: &str = "src/bin";
const QUALIFIER_SEPARATOR: &str = "::";
const COMMAND_NAMESPACE: &str = "tauri";
const COMMAND_ATTRIBUTE: &str = "command";
const CONFIGURATION_ATTRIBUTE: &str = "cfg";
const TEST_PREDICATE: &str = "test";
const GIT_ENGINE: &str = "git_engine";
const ENGINE_IMPORT_SITE: &str = "use";
const REPOSITORY_PATH_PARAMETER: &str = "repo_path";
const CHOKEPOINTS: [&str; 2] = ["run_repository_operation", "run_repository_job"];
const VIEW_STATE_COMMAND: &str = "save_worktree_view_state";

const REGISTERED_COMMAND_FLOOR: usize = 68;
const SCOPED_COMMAND_FLOOR: usize = 59;

const ENGINE_SITES_OUTSIDE_THE_CHOKEPOINT: [(&str, &str); 5] = [
    ("../crates/workspace-runtime/src/graph_cache.rs", "GraphCacheService::load"),
    ("src/ipc/dispatch.rs", "check_identity"),
    ("src/ipc/dispatch.rs", "identity"),
    ("src/repository_watch.rs", "RepositoryWatchService::subscribe"),
    ("src/history_index.rs", "HistoryIndexService::start"),
];

fn crate_file(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

fn parse(relative: &str) -> File {
    let text = match std::fs::read_to_string(crate_file(relative)) {
        Ok(text) => text,
        Err(error) => {
            panic!("{relative} is registered as a source file but is unreadable: {error}")
        }
    };
    match syn::parse_file(&text) {
        Ok(file) => file,
        Err(error) => panic!("{relative} does not parse as Rust: {error}"),
    }
}

fn attribute_path(attribute: &syn::Attribute) -> Vec<String> {
    attribute.path().segments.iter().map(|segment| segment.ident.to_string()).collect()
}

fn is_command(attributes: &[syn::Attribute]) -> bool {
    attributes.iter().any(|attribute| {
        attribute_path(attribute)
            .iter()
            .map(String::as_str)
            .eq([COMMAND_NAMESPACE, COMMAND_ATTRIBUTE])
    })
}

fn is_test_only(attributes: &[syn::Attribute]) -> bool {
    attributes.iter().any(|attribute| {
        attribute_path(attribute).iter().map(String::as_str).eq([CONFIGURATION_ATTRIBUTE])
            && matches!(attribute.parse_args::<syn::Path>(), Ok(path) if path.is_ident(TEST_PREDICATE))
    })
}

fn called_name(function: &Expr) -> Option<String> {
    match function {
        Expr::Path(path) => path.path.segments.last().map(|segment| segment.ident.to_string()),
        _ => None,
    }
}

fn self_type_name(item: &syn::ItemImpl) -> Option<String> {
    match item.self_ty.as_ref() {
        syn::Type::Path(path) => path.path.segments.last().map(|segment| segment.ident.to_string()),
        _ => None,
    }
}

#[derive(Default)]
struct EngineScan {
    engine_sites: usize,
    chokepoint_sites: usize,
    calls: BTreeSet<String>,
    dispatches: bool,
}

impl EngineScan {
    fn of_block(block: &Block) -> Self {
        let mut scan = Self::default();
        scan.visit_block(block);
        scan
    }

    fn of_signature(signature: &Signature) -> Self {
        let mut scan = Self::default();
        scan.visit_signature(signature);
        scan
    }

    fn of_closure(argument: &Expr) -> Self {
        let mut scan = Self::default();
        scan.visit_expr(argument);
        scan
    }
}

impl<'ast> Visit<'ast> for EngineScan {
    fn visit_path(&mut self, path: &'ast syn::Path) {
        if path.segments.first().is_some_and(|segment| segment.ident == GIT_ENGINE) {
            self.engine_sites += 1;
        }
        syn::visit::visit_path(self, path);
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        let callee = called_name(&call.func);
        if let Some(name) = &callee {
            self.calls.insert(name.clone());
        }
        let chokepoint = callee.as_deref().is_some_and(|name| CHOKEPOINTS.contains(&name));
        if chokepoint {
            self.dispatches = true;
        }
        self.visit_expr(&call.func);
        for argument in &call.args {
            if chokepoint && matches!(argument, Expr::Closure(_)) {
                let nested = EngineScan::of_closure(argument);
                self.chokepoint_sites += nested.engine_sites + nested.chokepoint_sites;
            } else {
                self.visit_expr(argument);
            }
        }
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        self.calls.insert(call.method.to_string());
        syn::visit::visit_expr_method_call(self, call);
    }
}

#[derive(Default)]
struct LibraryScan {
    sites: BTreeSet<(String, String)>,
    definitions: BTreeMap<String, usize>,
    chokepoint_sites: usize,
}

struct ModuleScan<'a> {
    file: String,
    enclosing: Vec<String>,
    library: &'a mut LibraryScan,
}

impl ModuleScan<'_> {
    fn record(&mut self, name: String, block: &Block) {
        *self.library.definitions.entry(name.clone()).or_insert(0) += 1;
        let scan = EngineScan::of_block(block);
        self.library.chokepoint_sites += scan.chokepoint_sites;
        if scan.engine_sites == 0 {
            return;
        }
        let qualified = match self.enclosing.last() {
            Some(owner) => format!("{owner}{QUALIFIER_SEPARATOR}{name}"),
            None => name,
        };
        self.library.sites.insert((self.file.clone(), qualified));
    }
}

impl<'ast> Visit<'ast> for ModuleScan<'_> {
    fn visit_item_fn(&mut self, function: &'ast syn::ItemFn) {
        if is_test_only(&function.attrs) {
            return;
        }
        self.record(function.sig.ident.to_string(), &function.block);
    }

    fn visit_impl_item_fn(&mut self, function: &'ast syn::ImplItemFn) {
        if is_test_only(&function.attrs) {
            return;
        }
        self.record(function.sig.ident.to_string(), &function.block);
    }

    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if is_test_only(&item.attrs) {
            return;
        }
        let owner = self_type_name(item);
        if let Some(owner) = owner.clone() {
            self.enclosing.push(owner);
        }
        syn::visit::visit_item_impl(self, item);
        if owner.is_some() {
            self.enclosing.pop();
        }
    }

    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if is_test_only(&item.attrs) {
            return;
        }
        syn::visit::visit_item_mod(self, item);
    }

    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        if let syn::UseTree::Path(path) = &item.tree {
            if path.ident == GIT_ENGINE {
                self.library.sites.insert((self.file.clone(), ENGINE_IMPORT_SITE.to_owned()));
            }
        }
        if let syn::UseTree::Name(name) = &item.tree {
            if name.ident == GIT_ENGINE {
                self.library.sites.insert((self.file.clone(), ENGINE_IMPORT_SITE.to_owned()));
            }
        }
    }
}

#[derive(Default)]
struct CommandItems {
    items: BTreeMap<String, (Signature, Block)>,
}

impl<'ast> Visit<'ast> for CommandItems {
    fn visit_item_fn(&mut self, function: &'ast syn::ItemFn) {
        if !is_command(&function.attrs) {
            return;
        }
        self.items.insert(
            function.sig.ident.to_string(),
            (function.sig.clone(), function.block.as_ref().clone()),
        );
    }
}

#[derive(Default)]
struct RegisteredCommands {
    paths: Vec<Vec<String>>,
}

impl<'ast> Visit<'ast> for RegisteredCommands {
    fn visit_macro(&mut self, invocation: &'ast syn::Macro) {
        let named = invocation.path.segments.last().is_some_and(|s| s.ident == REGISTRATION_MACRO);
        if named {
            let mut path: Vec<String> = Vec::new();
            for tree in invocation.tokens.clone() {
                match tree {
                    TokenTree::Ident(ident) => path.push(ident.to_string()),
                    TokenTree::Punct(punct) if punct.as_char() == ':' => {}
                    TokenTree::Punct(punct) if punct.as_char() == ',' => {
                        if !path.is_empty() {
                            self.paths.push(std::mem::take(&mut path));
                        }
                    }
                    other => panic!(
                        "{REGISTRATION_MACRO}! in {REGISTRATION_MODULE} contains the token `{other}`, \
                         which this test cannot resolve to a command path; \
                         teach it the new shape rather than letting the command leave coverage"
                    ),
                }
            }
            if !path.is_empty() {
                self.paths.push(path);
            }
        }
        syn::visit::visit_macro(self, invocation);
    }
}

fn module_file(segments: &[String]) -> String {
    if segments.is_empty() {
        return REGISTRATION_MODULE.to_owned();
    }
    let joined = segments.join("/");
    let direct = format!("{SOURCE_ROOT}/{joined}{MODULE_FILE_SUFFIX}");
    if crate_file(&direct).is_file() {
        return direct;
    }
    let nested = format!("{SOURCE_ROOT}/{joined}/{MODULE_DIRECTORY_FILE}");
    if crate_file(&nested).is_file() {
        return nested;
    }
    panic!(
        "registered command module `{}` resolves to no source file (tried {direct} and {nested}); \
         the chokepoint test cannot analyse a command it cannot locate",
        segments.join(QUALIFIER_SEPARATOR)
    )
}

fn collect_sources(relative: &str, found: &mut Vec<String>) {
    let entries = match std::fs::read_dir(crate_file(relative)) {
        Ok(entries) => entries,
        Err(error) => panic!("{relative} is not a readable directory: {error}"),
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => panic!("{relative} contains an unreadable entry: {error}"),
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        let child = format!("{relative}/{name}");
        if entry.path().is_dir() {
            if child != BINARY_DIRECTORY {
                collect_sources(&child, found);
            }
        } else if name.ends_with(MODULE_FILE_SUFFIX) && child != BINARY_ROOT {
            found.push(child);
        }
    }
}

fn library_sources() -> Vec<String> {
    let mut found = Vec::new();
    collect_sources(SOURCE_ROOT, &mut found);
    collect_sources(RUNTIME_SOURCE_ROOT, &mut found);
    found.sort();
    found
}

fn scan_library() -> LibraryScan {
    let mut library = LibraryScan::default();
    for file in library_sources() {
        let parsed = parse(&file);
        let mut module = ModuleScan { file, enclosing: Vec::new(), library: &mut library };
        module.visit_file(&parsed);
    }
    library
}

struct Universe {
    registered: BTreeSet<String>,
    commands: BTreeMap<String, (Signature, Block)>,
    files: BTreeSet<String>,
}

fn universe() -> Universe {
    let mut registrations = RegisteredCommands::default();
    registrations.visit_file(&parse(REGISTRATION_MODULE));
    assert!(
        !registrations.paths.is_empty(),
        "{REGISTRATION_MACRO}! in {REGISTRATION_MODULE} yielded no command paths; \
         the IPC surface cannot be empty"
    );

    let mut expected: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut registered = BTreeSet::new();
    for path in &registrations.paths {
        let (name, module) = match path.split_last() {
            Some((name, module)) => (name.clone(), module),
            None => panic!("{REGISTRATION_MACRO}! yielded an empty command path"),
        };
        assert!(
            registered.insert(name.clone()),
            "`{name}` is registered twice in {REGISTRATION_MACRO}!; \
             command names must be unique for the chokepoint audit to address them"
        );
        expected.entry(module_file(module)).or_default().insert(name);
    }

    let mut commands: BTreeMap<String, (Signature, Block)> = BTreeMap::new();
    for (file, names) in &expected {
        let mut items = CommandItems::default();
        items.visit_file(&parse(file));
        let defined: BTreeSet<String> = items.items.keys().cloned().collect();
        assert_eq!(
            &defined, names,
            "the `#[{COMMAND_NAMESPACE}::{COMMAND_ATTRIBUTE}]` functions defined in {file} and the \
             commands registered from it in {REGISTRATION_MODULE} disagree; \
             a command that is defined but not registered, or registered but not defined, \
             leaves the repository-grant audit"
        );
        commands.extend(items.items);
    }

    Universe { registered, commands, files: expected.keys().cloned().collect() }
}

fn takes_repository_path(signature: &Signature) -> bool {
    signature.inputs.iter().any(|input| match input {
        syn::FnArg::Typed(typed) => match typed.pat.as_ref() {
            syn::Pat::Ident(pattern) => pattern.ident == REPOSITORY_PATH_PARAMETER,
            _ => false,
        },
        syn::FnArg::Receiver(_) => false,
    })
}

fn engine_helper_names() -> BTreeSet<String> {
    ENGINE_SITES_OUTSIDE_THE_CHOKEPOINT
        .iter()
        .filter(|(_, function)| *function != "HistoryIndexService::start")
        .filter_map(|(_, function)| function.rsplit(QUALIFIER_SEPARATOR).next())
        .map(str::to_owned)
        .collect()
}

#[test]
fn every_registered_command_resolves_to_the_module_that_defines_it() {
    let universe = universe();

    assert!(
        universe.registered.len() >= REGISTERED_COMMAND_FLOOR,
        "{} registered IPC commands is below the floor of {REGISTERED_COMMAND_FLOOR} recorded in \
         docs/plans/ngg-240-remote-workspace.md §3.3; either the registration list shrank or this \
         test stopped seeing part of it",
        universe.registered.len()
    );
    assert_eq!(
        universe.registered.len(),
        universe.commands.len(),
        "every registered command must resolve to exactly one parsed definition"
    );
    assert!(
        universe.files.len() > 1,
        "the audited surface collapsed to {:?}; command-defining modules are derived from the \
         registration site so that a new module cannot silently escape coverage",
        universe.files
    );
}

#[test]
fn every_repository_scoped_command_routes_through_the_grant_chokepoint() {
    let universe = universe();
    let helpers = engine_helper_names();

    let mut scoped = BTreeSet::new();
    let mut dispatched = BTreeSet::new();
    let mut engine_typed = BTreeSet::new();
    let mut escaping: Vec<String> = Vec::new();
    let mut chokepoint_sites = 0;

    for (name, (signature, block)) in &universe.commands {
        if takes_repository_path(signature) || name == VIEW_STATE_COMMAND {
            scoped.insert(name.clone());
        }
        if EngineScan::of_signature(signature).engine_sites > 0 {
            engine_typed.insert(name.clone());
        }
        let scan = EngineScan::of_block(block);
        chokepoint_sites += scan.chokepoint_sites;
        if scan.dispatches {
            dispatched.insert(name.clone());
        }
        if scan.engine_sites > 0 {
            escaping.push(format!("{name} names {GIT_ENGINE} outside a chokepoint closure"));
        }
        for helper in scan.calls.intersection(&helpers) {
            escaping.push(format!("{name} calls the engine-reaching helper `{helper}` directly"));
        }
    }

    assert!(
        scoped.len() >= SCOPED_COMMAND_FLOOR,
        "{} commands take a repository path; the floor is {SCOPED_COMMAND_FLOOR}, enumerated in \
         docs/plans/ngg-240-remote-workspace.md §1.6. This count comes from the command signatures, \
         not from the dispatch analysis it guards",
        scoped.len()
    );
    assert!(
        chokepoint_sites * 2 > universe.registered.len(),
        "only {chokepoint_sites} {GIT_ENGINE} call sites were found inside chokepoint closures \
         across {} registered commands; the majority of the IPC surface is Git work, so a figure \
         this low means the closure analysis stopped seeing the command bodies",
        universe.registered.len()
    );
    assert!(
        !engine_typed.is_empty(),
        "no command signature names {GIT_ENGINE}; the credential and graph-page commands do, so \
         this test is no longer reading signatures"
    );

    let unscoped: Vec<&String> = scoped.difference(&dispatched).collect();
    assert!(
        unscoped.is_empty(),
        "these repository commands never reach run_repository_operation or run_repository_job, so \
         the session grant check in ipc/dispatch.rs cannot see them: {unscoped:?}"
    );

    let untyped: Vec<&String> = engine_typed.difference(&dispatched).collect();
    assert!(
        untyped.is_empty(),
        "these commands take a {GIT_ENGINE} type in their signature without routing through the \
         grant chokepoint: {untyped:?}"
    );

    assert!(escaping.is_empty(), "the repository-grant chokepoint is bypassed: {escaping:?}");

    assert!(
        dispatched.contains(VIEW_STATE_COMMAND),
        "{VIEW_STATE_COMMAND} scopes on view.worktree_path rather than a repo_path parameter; \
         it must still route through the grant chokepoint"
    );
}

#[test]
fn git_engine_is_named_only_inside_the_grant_chokepoint() {
    let universe = universe();
    let library = scan_library();
    let expected: BTreeSet<(String, String)> = ENGINE_SITES_OUTSIDE_THE_CHOKEPOINT
        .iter()
        .map(|(file, function)| ((*file).to_owned(), (*function).to_owned()))
        .collect();

    assert!(
        library.chokepoint_sites * 2 > universe.registered.len(),
        "only {} {GIT_ENGINE} call sites were found inside chokepoint closures across the whole \
         library; with {} registered commands that means the scan lost the command bodies",
        library.chokepoint_sites,
        universe.registered.len()
    );

    assert_eq!(
        library.sites, expected,
        "{GIT_ENGINE} may only be named inside a closure passed to run_repository_operation or \
         run_repository_job. Every other site is listed in ENGINE_SITES_OUTSIDE_THE_CHOKEPOINT and \
         must be reached only from inside such a closure; a new entry means a Git path that the \
         session grant check does not cover"
    );

    for helper in engine_helper_names() {
        let defined = library.definitions.get(&helper);
        assert_eq!(
            defined,
            Some(&1),
            "`{helper}` reaches {GIT_ENGINE} and is defined {defined:?} times in the library; this \
             test recognises calls to it by name, so an ambiguous or absent name means the audit \
             can no longer tell a chokepoint bypass from an unrelated call"
        );
    }
}

fn history_call_names(block: &syn::Block) -> BTreeSet<String> {
    struct Methods(BTreeSet<String>);
    impl<'ast> syn::visit::Visit<'ast> for Methods {
        fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
            if let Some(name) = called_name(&call.func) {
                self.0.insert(name);
            }
            syn::visit::visit_expr_call(self, call);
        }

        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            self.0.insert(call.method.to_string());
            syn::visit::visit_expr_method_call(self, call);
        }
    }
    let mut methods = Methods(BTreeSet::new());
    syn::visit::Visit::visit_block(&mut methods, block);
    methods.0
}

#[test]
fn history_call_scan_includes_free_calls_inside_dispatch_closures() {
    let block: syn::Block = syn::parse_quote!({
        let admission = dispatch::admit_history(repo).await?;
        run_repository_operation(repo, kind, move || {
            admission.checkpoint()?;
            let snapshot =
                git_engine::capture_commit_history_snapshot(repo, None, || admission.checkpoint())?;
            service.start(snapshot, admission)
        })
        .await
    });
    assert_eq!(
        history_call_names(&block),
        BTreeSet::from([
            "admit_history".to_owned(),
            "run_repository_operation".to_owned(),
            "checkpoint".to_owned(),
            "capture_commit_history_snapshot".to_owned(),
            "start".to_owned(),
        ])
    );
    let unused: syn::Block = syn::parse_quote!({
        let named_only = git_engine::capture_commit_history_snapshot;
        let text = "admission.checkpoint()";
    });
    assert!(history_call_names(&unused).is_empty());
}

#[test]
fn history_index_keeps_original_admission_through_background_dispatch() {
    let universe = universe();
    for name in ["get_commit_index_status", "get_commit_range"] {
        let (signature, block) = universe.commands.get(name).expect("registered history command");
        assert!(takes_repository_path(signature));
        assert!(
            EngineScan::of_block(block).dispatches,
            "{name} must retain the ordinary grant chokepoint"
        );
    }
    let (_, status) = &universe.commands["get_commit_index_status"];
    let calls = history_call_names(status);
    for required in ["admit_history", "checkpoint", "capture_commit_history_snapshot", "start"] {
        assert!(calls.contains(required), "history status must call {required}");
    }
    let dispatch = parse("src/ipc/dispatch.rs");
    let mut found = BTreeSet::new();
    for item in dispatch.items {
        if let syn::Item::Fn(function) = item {
            let name = function.sig.ident.to_string();
            if name == "admit_history" || name == "run_history_operation" {
                let calls = history_call_names(&function.block);
                let required = if name == "admit_history" { "identity" } else { "checkpoint" };
                assert!(calls.contains(required));
                if name == "run_history_operation" {
                    assert!(
                        !calls.contains("identity"),
                        "background worker must not refresh the captured grant"
                    );
                    assert!(calls.contains("run"));
                }
                found.insert(name);
            }
        }
    }
    assert_eq!(found.len(), 2, "both original-admission helpers must be audited");
    let source =
        std::fs::read_to_string(crate_file("src/history_index.rs")).expect("history source");
    assert!(source.contains("run_history_operation("));
    assert!(source.contains("admission.checkpoint()?"));
    assert!(!source.contains("admit_history("), "index service cannot refresh a captured grant");
}
