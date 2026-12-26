use std::path::{Path, PathBuf};

use syn::visit::Visit;

const MIN_SOURCE_FILES: usize = 40;
const MIN_GATED_CHECKOUT_CALLS: usize = 10;
const CHECKOUT_METHODS: [&str; 3] = ["checkout_tree", "checkout_index", "checkout_head"];
const CHECKOUT_GATE: &str = "require_unfiltered_checkout";
const CHECKOUT_GATE_MODULE: &str = "checkout_filters.rs";
const DIRECT_OPEN_BOUNDARIES: [(&str, usize); 18] = [
    ("init.rs", 1),
    ("repository.rs", 13),
    ("rebase/sequencer.rs", 1),
    ("submodules/mod.rs", 2),
    ("clone_process.rs", 1),
    ("managed_review.rs", 1),
    ("managed_review_commits.rs", 1),
    ("stack_push.rs", 1),
    ("local_pull_request_merge.rs", 2),
    ("agent_snapshot.rs", 1),
    ("submodule_removal.rs", 4),
    ("merge_cleanup/checks.rs", 1),
    ("own_commits.rs", 1),
    ("status/worktree_changes.rs", 1),
    ("external_filter.rs", 1),
    ("lfs_fetch.rs", 1),
    ("split_changes.rs", 2),
    ("split_undo.rs", 1),
];

#[derive(Default)]
struct RepositoryCalls {
    direct_opens: Vec<String>,
    gated_checkouts: usize,
    ungated_checkouts: Vec<String>,
}

impl<'ast> Visit<'ast> for RepositoryCalls {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = call.func.as_ref() {
            let segments: Vec<_> =
                path.path.segments.iter().map(|part| part.ident.to_string()).collect();
            if let [.., owner, name] = segments.as_slice()
                && owner == "Repository"
            {
                if name.starts_with("open") || name == "discover" {
                    self.direct_opens.push(segments.join("::"));
                } else if CHECKOUT_METHODS.contains(&name.as_str()) {
                    self.ungated_checkouts.push(segments.join("::"));
                }
            }
        }
        syn::visit::visit_expr_call(self, call);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        let name = call.method.to_string();
        if CHECKOUT_METHODS.contains(&name.as_str()) {
            if gated_checkout_receiver(&call.receiver) {
                self.gated_checkouts += 1;
            } else {
                self.ungated_checkouts.push(name);
            }
        }
        syn::visit::visit_expr_method_call(self, call);
    }
}

fn gated_checkout_receiver(expression: &syn::Expr) -> bool {
    match expression {
        syn::Expr::Try(expression) => gated_checkout_receiver(&expression.expr),
        syn::Expr::Match(expression) => gated_checkout_receiver(&expression.expr),
        syn::Expr::Call(call) => matches!(call.func.as_ref(), syn::Expr::Path(path)
            if path.path.segments.last().is_some_and(|part| part.ident == CHECKOUT_GATE)),
        _ => false,
    }
}

fn rust_sources(root: &Path, sources: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(root).expect("read source directory") {
        let path = entry.expect("read source entry").path();
        if path.is_dir() {
            rust_sources(&path, sources);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            sources.push(path);
        }
    }
}

fn repository_calls() -> Vec<(String, RepositoryCalls)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources = Vec::new();
    rust_sources(&root, &mut sources);
    assert!(sources.len() >= MIN_SOURCE_FILES);
    sources
        .iter()
        .map(|path| {
            let source = std::fs::read_to_string(path).expect("read Rust source");
            let mut calls = RepositoryCalls::default();
            calls.visit_file(&syn::parse_file(&source).expect("parse Rust source"));
            let module = path.strip_prefix(&root).expect("source inside root");
            (module.to_str().expect("UTF-8 module path").to_owned(), calls)
        })
        .collect()
}

#[test]
fn direct_git_repository_opens_stay_at_explicit_boundaries() {
    let mut direct_opens = 0;
    for (module, calls) in repository_calls() {
        if module.starts_with("bin/") {
            continue;
        }
        let expected = DIRECT_OPEN_BOUNDARIES
            .iter()
            .find_map(|(name, count)| (*name == module).then_some(*count))
            .unwrap_or(0);
        assert_eq!(calls.direct_opens.len(), expected, "{module}: {:?}", calls.direct_opens);
        direct_opens += expected;
    }
    let expected_total: usize = DIRECT_OPEN_BOUNDARIES.iter().map(|(_, count)| count).sum();
    assert_eq!(direct_opens, expected_total);
}

#[test]
fn every_libgit2_checkout_requires_the_shared_filter_gate() {
    let mut gated = 0;
    for (module, calls) in repository_calls() {
        if module.ends_with(CHECKOUT_GATE_MODULE) {
            continue;
        }
        assert!(calls.ungated_checkouts.is_empty(), "{module}: {:?}", calls.ungated_checkouts);
        gated += calls.gated_checkouts;
    }
    assert!(gated >= MIN_GATED_CHECKOUT_CALLS);
}
