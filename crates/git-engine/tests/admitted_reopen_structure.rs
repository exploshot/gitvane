use std::path::{Path, PathBuf};

use syn::visit::Visit;

const MIN_SOURCE_FILES: usize = 40;
const MIN_GATED_CHECKOUT_CALLS: usize = 19;
const CHECKOUT_METHODS: [&str; 3] = ["checkout_tree", "checkout_index", "checkout_head"];
const CHECKOUT_GATE: &str = "require_unfiltered_checkout";
const GUARDED_GATE: &str = "guarded_checkout";
const GUARDED_WRITE: &str = "run";
const CHECKOUT_GATE_MODULE: &str = "checkout_filters.rs";
const FILTERED_WRITER: &str = "materialize_from";
const CASE_CHECKS: [&str; 2] = ["require_no_folded_names_replaced", "replaced_by_folded_name"];
const STASH_WRITES: [&str; 2] = ["stash_apply", "stash_pop"];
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

struct UngatedWriter {
    module: &'static str,
    function: &'static str,
    case_checks: usize,
    reason: &'static str,
}

const UNGATED_WRITERS: [UngatedWriter; 2] = [
    UngatedWriter {
        module: "rebase/sequencer.rs",
        function: "populate_sequencer",
        case_checks: 1,
        reason: "fills a new private clone while no filter session is active, so \
                 stored forms are written even under global filter settings, \
                 after the folded names check",
    },
    UngatedWriter {
        module: "rebase/replay.rs",
        function: "restore_stored_form",
        case_checks: 0,
        reason: "puts stored forms back in the private clone after the index was \
                 committed, or after Continue saw it still equals that commit, \
                 so no name is added or removed",
    },
];

#[derive(Default)]
struct RepositoryCalls {
    direct_opens: Vec<String>,
    gated_checkouts: usize,
    ungated_checkouts: Vec<(String, String)>,
    function: String,
    function_case_checks: Vec<(String, usize)>,
    open_gates: usize,
    case_checks: usize,
    checked_writers: usize,
    stash_writes: usize,
}

impl<'ast> Visit<'ast> for RepositoryCalls {
    fn visit_item_fn(&mut self, function: &'ast syn::ItemFn) {
        let checks_before = self.case_checks;
        let outer = std::mem::replace(&mut self.function, function.sig.ident.to_string());
        syn::visit::visit_item_fn(self, function);
        let name = std::mem::replace(&mut self.function, outer);
        self.function_case_checks.push((name, self.case_checks - checks_before));
        let writer = function.sig.ident == CHECKOUT_GATE || function.sig.ident == FILTERED_WRITER;
        if writer && self.case_checks > checks_before {
            self.checked_writers += 1;
        }
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = call.func.as_ref() {
            let segments: Vec<_> =
                path.path.segments.iter().map(|part| part.ident.to_string()).collect();
            if segments.last().is_some_and(|name| CASE_CHECKS.contains(&name.as_str())) {
                self.case_checks += 1;
            }
            if let [.., owner, name] = segments.as_slice()
                && owner == "Repository"
            {
                if name.starts_with("open") || name == "discover" {
                    self.direct_opens.push(segments.join("::"));
                } else if CHECKOUT_METHODS.contains(&name.as_str()) {
                    self.ungated_checkouts.push((self.function.clone(), segments.join("::")));
                }
            }
        }
        syn::visit::visit_expr_call(self, call);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        let name = call.method.to_string();
        if STASH_WRITES.contains(&name.as_str()) {
            self.stash_writes += 1;
        }
        if name == GUARDED_WRITE
            && calls_gate(&call.receiver, GUARDED_GATE)
            && let (1, Some(syn::Expr::Closure(write))) = (call.args.len(), call.args.first())
        {
            self.visit_expr(&call.receiver);
            self.open_gates += 1;
            self.visit_expr_closure(write);
            self.open_gates -= 1;
            return;
        }
        if CHECKOUT_METHODS.contains(&name.as_str()) {
            if self.open_gates > 0 || calls_gate(&call.receiver, CHECKOUT_GATE) {
                self.gated_checkouts += 1;
            } else {
                self.ungated_checkouts.push((self.function.clone(), name));
            }
        }
        syn::visit::visit_expr_method_call(self, call);
    }
}

fn calls_gate(expression: &syn::Expr, gate: &str) -> bool {
    match expression {
        syn::Expr::Try(expression) => calls_gate(&expression.expr, gate),
        syn::Expr::Match(expression) => calls_gate(&expression.expr, gate),
        syn::Expr::Call(call) => matches!(call.func.as_ref(), syn::Expr::Path(path)
            if path.path.segments.last().is_some_and(|part| part.ident == gate)),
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
    let mut listed = 0;
    for (module, calls) in repository_calls() {
        if module.ends_with(CHECKOUT_GATE_MODULE) {
            continue;
        }
        let mut ungated = calls.ungated_checkouts;
        for writer in UNGATED_WRITERS.iter().filter(|writer| writer.module == module) {
            let found = ungated.iter().position(|(function, _)| function == writer.function);
            ungated.remove(found.expect(writer.reason));
            let checked = (writer.function.to_owned(), writer.case_checks);
            assert!(calls.function_case_checks.contains(&checked), "{module}: {}", writer.reason);
            listed += 1;
        }
        assert!(ungated.is_empty(), "{module}: {ungated:?}");
        gated += calls.gated_checkouts;
    }
    assert_eq!(listed, UNGATED_WRITERS.len());
    assert!(gated >= MIN_GATED_CHECKOUT_CALLS, "{gated}");
}

#[test]
fn every_libgit2_write_checks_for_names_folded_by_the_disk() {
    let mut checked_writers = 0;
    let mut stash_writes = 0;
    for (module, calls) in repository_calls() {
        if module == CHECKOUT_GATE_MODULE {
            checked_writers += calls.checked_writers;
        }
        assert!(calls.stash_writes == 0 || calls.case_checks > 0, "{module}");
        stash_writes += calls.stash_writes;
    }
    assert_eq!(checked_writers, 2);
    assert!(stash_writes > 0);
}
