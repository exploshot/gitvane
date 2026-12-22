use std::path::{Path, PathBuf};

use syn::visit::Visit;

const ADMITTED_READ_MODULES: [&str; 3] = ["graph_pages.rs", "commit_graph.rs", "history_stream.rs"];
const MIN_CHECKED_REOPENS: usize = 4;
const CHECKED_OPENS: [&str; 2] = ["open_repository", "open_captured_repository"];
const MIN_SOURCE_FILES: usize = 40;
const DIRECT_OPEN_BOUNDARIES: [(&str, usize); 11] = [
    ("init.rs", 1),
    ("repository.rs", 12),
    ("rebase.rs", 1),
    ("submodules/mod.rs", 1),
    ("clone_process.rs", 1),
    ("managed_review.rs", 1),
    ("managed_review_commits.rs", 1),
    ("stack_push.rs", 1),
    ("local_pull_request_merge.rs", 2),
    ("agent_snapshot.rs", 3),
    ("submodule_removal.rs", 4),
];

#[derive(Default)]
struct RepositoryOpens {
    checked: usize,
    unchecked: Vec<String>,
}

impl<'ast> Visit<'ast> for RepositoryOpens {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = call.func.as_ref() {
            let segments =
                path.path.segments.iter().map(|part| part.ident.to_string()).collect::<Vec<_>>();
            if segments.last().is_some_and(|name| CHECKED_OPENS.contains(&name.as_str())) {
                self.checked += 1;
            }
            if segments.len() >= 2
                && segments[segments.len() - 2] == "Repository"
                && segments
                    .last()
                    .is_some_and(|name| name.starts_with("open") || name == "discover")
            {
                self.unchecked.push(segments.join("::"));
            }
        }
        syn::visit::visit_expr_call(self, call);
    }
}

fn rust_sources(root: &Path, sources: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(root).expect("read source directory") {
        let path = entry.expect("read source entry").path();
        if path.is_dir() {
            if path.file_name().is_some_and(|name| name == std::ffi::OsStr::new("bin")) {
                continue;
            }
            rust_sources(&path, sources);
        } else if path.extension().is_some_and(|extension| extension == std::ffi::OsStr::new("rs"))
        {
            sources.push(path);
        }
    }
}

#[test]
fn admitted_graph_and_history_reads_use_checked_repository_open() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut total_checked = 0;
    let mut total_modules = 0;
    for module in ADMITTED_READ_MODULES {
        let path = root.join(module);
        let source = std::fs::read_to_string(&path).expect("read admitted read module");
        let parsed = syn::parse_file(&source).expect("parse admitted read module");
        let mut opens = RepositoryOpens::default();
        opens.visit_file(&parsed);
        assert!(opens.unchecked.is_empty(), "{module}: {:?}", opens.unchecked);
        assert!(opens.checked > 0, "{module} has no checked repository open");
        total_checked += opens.checked;
        total_modules += 1;
    }
    assert_eq!(total_modules, ADMITTED_READ_MODULES.len());
    assert!(total_checked >= MIN_CHECKED_REOPENS);
}

#[test]
fn direct_git_repository_opens_stay_at_explicit_boundaries() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources = Vec::new();
    rust_sources(&root, &mut sources);
    assert!(sources.len() >= MIN_SOURCE_FILES);
    let mut direct_opens = 0;
    for path in sources {
        let source = std::fs::read_to_string(&path).expect("read Rust source");
        let parsed = syn::parse_file(&source).expect("parse Rust source");
        let mut opens = RepositoryOpens::default();
        opens.visit_file(&parsed);
        let module = path.strip_prefix(&root).expect("source inside root");
        let module = module.to_str().expect("UTF-8 module path");
        let expected = DIRECT_OPEN_BOUNDARIES
            .iter()
            .find_map(|(name, count)| (*name == module).then_some(*count))
            .unwrap_or(0);
        assert_eq!(opens.unchecked.len(), expected, "{module}: {:?}", opens.unchecked);
        direct_opens += opens.unchecked.len();
    }
    let expected_total: usize = DIRECT_OPEN_BOUNDARIES.iter().map(|(_, count)| count).sum();
    assert_eq!(direct_opens, expected_total);
}
