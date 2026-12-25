use std::path::{Path, PathBuf};

use syn::visit::Visit;

const MIN_SOURCE_FILES: usize = 40;
const GIT_LITERAL: &str = "git";
const SHARED_GIT_COMMAND_FACTORY: &str = "worktree_git_command";
const EXEMPT_MODULES: [&str; 3] = ["bundle.rs", "history_purge.rs", "git_environment.rs"];

#[derive(Default)]
struct GitProcessStarts {
    sites: Vec<String>,
}

impl<'ast> Visit<'ast> for GitProcessStarts {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = call.func.as_ref() {
            let segments: Vec<_> =
                path.path.segments.iter().map(|part| part.ident.to_string()).collect();
            let targets_git_literal = matches!(segments.as_slice(), [.., owner, name]
            if owner == "Command"
                && name == "new"
                && matches!(
                    call.args.first(),
                    Some(syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(literal), .. }))
                        if literal.value() == GIT_LITERAL
                ));
            if targets_git_literal {
                self.sites.push(format!("Command::new({GIT_LITERAL:?})"));
            } else if segments.last().is_some_and(|name| name == SHARED_GIT_COMMAND_FACTORY) {
                self.sites.push(SHARED_GIT_COMMAND_FACTORY.to_owned());
            }
        }
        syn::visit::visit_expr_call(self, call);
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

fn is_exempt(module: &str) -> bool {
    EXEMPT_MODULES.iter().any(|exempt| module == *exempt || module.ends_with(&format!("/{exempt}")))
}

#[test]
fn only_the_exempt_modules_start_the_git_program() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources = Vec::new();
    rust_sources(&root, &mut sources);
    assert!(sources.len() >= MIN_SOURCE_FILES, "{}", sources.len());
    let mut offenders = Vec::new();
    for path in &sources {
        let module = path.strip_prefix(&root).expect("source inside root");
        let module = module.to_str().expect("UTF-8 module path");
        if is_exempt(module) {
            continue;
        }
        let source = std::fs::read_to_string(path).expect("read Rust source");
        let mut calls = GitProcessStarts::default();
        calls.visit_file(&syn::parse_file(&source).expect("parse Rust source"));
        if !calls.sites.is_empty() {
            offenders.push(format!("{module}: {:?}", calls.sites));
        }
    }
    assert!(offenders.is_empty(), "{offenders:#?}");
}
