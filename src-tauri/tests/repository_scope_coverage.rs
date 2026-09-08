use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use proc_macro2::TokenTree;
use syn::visit::Visit;
use syn::{File, ItemFn, Macro};

const IPC_MODULE: &str = "src/ipc/mod.rs";
const PROVIDER_MODULE: &str = "src/provider_commands.rs";
const REGISTRATION_MODULE: &str = "src/lib.rs";
const COMMAND_ATTRIBUTE: &str = "command";
const COMMAND_NAMESPACE: &str = "tauri";
const GIT_ENGINE: &str = "git_engine";
const IPC_SEGMENT: &str = "ipc";
const FEEDBACK_SEGMENT: &str = "feedback";
const REPOSITORY_DISPATCHERS: [&str; 2] = ["run_repository_operation", "run_repository_job"];
const VIEW_STATE_COMMAND: &str = "save_worktree_view_state";

fn crate_file(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

fn parse(relative: &str) -> File {
    let text = std::fs::read_to_string(crate_file(relative)).unwrap();
    syn::parse_file(&text).unwrap()
}

#[derive(Default)]
struct CallGraph {
    called: BTreeSet<String>,
    paths: BTreeSet<String>,
}

impl<'ast> Visit<'ast> for CallGraph {
    fn visit_path(&mut self, path: &'ast syn::Path) {
        let segments: Vec<String> =
            path.segments.iter().map(|segment| segment.ident.to_string()).collect();
        if let Some(first) = segments.first() {
            self.paths.insert(first.clone());
        }
        if segments.len() == 1 {
            self.called.insert(segments[0].clone());
        }
        syn::visit::visit_path(self, path);
    }
}

fn is_command(function: &ItemFn) -> bool {
    function.attrs.iter().any(|attribute| {
        let segments: Vec<String> =
            attribute.path().segments.iter().map(|segment| segment.ident.to_string()).collect();
        segments == vec![COMMAND_NAMESPACE.to_owned(), COMMAND_ATTRIBUTE.to_owned()]
    })
}

fn functions(file: &File) -> BTreeMap<String, CallGraph> {
    let mut graphs = BTreeMap::new();
    for item in &file.items {
        if let syn::Item::Fn(function) = item {
            let mut graph = CallGraph::default();
            graph.visit_block(&function.block);
            graphs.insert(function.sig.ident.to_string(), graph);
        }
    }
    graphs
}

fn commands(file: &File) -> BTreeSet<String> {
    file.items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Fn(function) if is_command(function) => Some(function.sig.ident.to_string()),
            _ => None,
        })
        .collect()
}

fn reaches_git_engine(name: &str, graphs: &BTreeMap<String, CallGraph>) -> bool {
    let mut seen = BTreeSet::new();
    let mut pending = vec![name.to_owned()];
    while let Some(current) = pending.pop() {
        if !seen.insert(current.clone()) {
            continue;
        }
        let Some(graph) = graphs.get(&current) else { continue };
        if graph.paths.contains(GIT_ENGINE) {
            return true;
        }
        for callee in &graph.called {
            if graphs.contains_key(callee) {
                pending.push(callee.clone());
            }
        }
    }
    false
}

fn dispatches_through_scope(name: &str, graphs: &BTreeMap<String, CallGraph>) -> bool {
    let Some(graph) = graphs.get(name) else { return false };
    REPOSITORY_DISPATCHERS.iter().any(|dispatcher| graph.called.contains(*dispatcher))
}

#[derive(Default)]
struct RegisteredCommands {
    modules: Vec<Vec<String>>,
}

impl<'ast> Visit<'ast> for RegisteredCommands {
    fn visit_macro(&mut self, invocation: &'ast Macro) {
        let mut path: Vec<String> = Vec::new();
        for tree in invocation.tokens.clone() {
            match tree {
                TokenTree::Ident(ident) => path.push(ident.to_string()),
                TokenTree::Punct(punct) if punct.as_char() == ':' => {}
                TokenTree::Punct(punct) if punct.as_char() == ',' => {
                    if !path.is_empty() {
                        self.modules.push(std::mem::take(&mut path));
                    }
                }
                _ => path.clear(),
            }
        }
        if !path.is_empty() {
            self.modules.push(path);
        }
        syn::visit::visit_macro(self, invocation);
    }
}

fn registered_ipc_commands() -> BTreeSet<String> {
    let file = parse(REGISTRATION_MODULE);
    let mut registered = RegisteredCommands::default();
    registered.visit_file(&file);
    registered
        .modules
        .iter()
        .filter(|path| path.len() == 2 && path[0] == IPC_SEGMENT && path[1] != FEEDBACK_SEGMENT)
        .map(|path| path[1].clone())
        .collect()
}

#[test]
fn every_repository_command_reaches_git_only_through_the_scoped_dispatchers() {
    let file = parse(IPC_MODULE);
    let graphs = functions(&file);
    let parsed = commands(&file);
    let registered = registered_ipc_commands();

    assert!(!parsed.is_empty());
    assert_eq!(parsed.len(), registered.len());
    assert_eq!(parsed, registered);

    let touching: BTreeSet<String> =
        parsed.iter().filter(|name| reaches_git_engine(name, &graphs)).cloned().collect();
    let covered: BTreeSet<String> =
        parsed.iter().filter(|name| dispatches_through_scope(name, &graphs)).cloned().collect();
    assert!(!touching.is_empty());
    assert!(touching.len() < parsed.len());

    let uncovered: Vec<&String> = touching.difference(&covered).collect();
    assert!(uncovered.is_empty(), "{uncovered:?}");
    assert!(covered.contains(VIEW_STATE_COMMAND));
    assert!(!touching.contains(VIEW_STATE_COMMAND));
}

#[test]
fn provider_commands_never_reach_the_git_engine() {
    let file = parse(PROVIDER_MODULE);
    let graphs = functions(&file);
    let parsed = commands(&file);

    assert!(!parsed.is_empty());
    let touching: Vec<&String> =
        parsed.iter().filter(|name| reaches_git_engine(name, &graphs)).collect();
    assert!(touching.is_empty(), "{touching:?}");
}
