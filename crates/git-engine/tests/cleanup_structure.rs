use std::path::{Path, PathBuf};

use proc_macro2::{TokenStream, TokenTree};
use syn::visit::Visit;

const LOCAL_BRANCH_REF_PREFIX: &str = "refs/heads/";
const REMOTE_BRANCH_REF_PREFIX: &str = "refs/remotes/";
const MIN_SOURCE_FILES: usize = 17;

#[derive(Default)]
struct Constants {
    branch_prefixes: Vec<String>,
    mode_aliases: Vec<String>,
    prefix_literals: Vec<String>,
    canonical_oid_functions: usize,
}

impl<'ast> Visit<'ast> for Constants {
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        if item.sig.ident == "canonical_oid" {
            self.canonical_oid_functions += 1;
        }
        syn::visit::visit_item_fn(self, item);
    }

    fn visit_lit_str(&mut self, literal: &'ast syn::LitStr) {
        if literal.value() == LOCAL_BRANCH_REF_PREFIX || literal.value() == REMOTE_BRANCH_REF_PREFIX
        {
            self.prefix_literals.push(literal.value());
        }
    }

    fn visit_item_const(&mut self, item: &'ast syn::ItemConst) {
        let name = item.ident.to_string();
        if name == "REGULAR_FILE_MODE" || name == "EXECUTABLE_FILE_MODE" {
            self.mode_aliases.push(name.clone());
        }
        let branch_prefix = matches!(
            &*item.expr,
            syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(value), .. })
                if value.value() == LOCAL_BRANCH_REF_PREFIX
                    || value.value() == REMOTE_BRANCH_REF_PREFIX
        );
        if branch_prefix {
            self.branch_prefixes.push(name);
        }
        syn::visit::visit_item_const(self, item);
    }

    fn visit_macro(&mut self, macro_call: &'ast syn::Macro) {
        self.visit_macro_tokens(macro_call.tokens.clone());
    }
}

impl Constants {
    fn visit_macro_tokens(&mut self, tokens: TokenStream) {
        for token in tokens {
            match token {
                TokenTree::Group(group) => self.visit_macro_tokens(group.stream()),
                TokenTree::Literal(literal) => {
                    if let Ok(value) =
                        syn::parse2::<syn::LitStr>(TokenTree::Literal(literal).into())
                    {
                        let value = value.value();
                        if value.starts_with(LOCAL_BRANCH_REF_PREFIX)
                            || value.starts_with(REMOTE_BRANCH_REF_PREFIX)
                        {
                            self.prefix_literals.push(value);
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

fn rust_files(directory: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).expect("source directory") {
        let path = entry.expect("source entry").path();
        if path.is_dir() {
            rust_files(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
}

#[test]
fn macro_branch_prefix_literal_is_reported() {
    let source = syn::parse_file("fn example(name: &str) { format!(\"refs/heads/{name}\"); }")
        .expect("parse macro sample");
    assert_eq!(source.items.len(), 1);
    let mut constants = Constants::default();
    constants.visit_file(&source);
    assert_eq!(constants.prefix_literals, vec!["refs/heads/{name}".to_string()]);
}

#[test]
fn branch_prefixes_have_one_owner_and_mode_aliases_are_removed_from_the_cited_files() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&source, &mut files);
    assert!(files.len() >= MIN_SOURCE_FILES, "source inventory unexpectedly shrank");

    let mut prefixes = Vec::new();
    let mut prefix_literals = Vec::new();
    let mut cited_mode_files = 0;
    let mut canonical_oid_owners = Vec::new();
    for path in files {
        let relative = path.strip_prefix(&source).expect("source-relative path");
        let text = std::fs::read_to_string(&path).expect("Rust source");
        let syntax = syn::parse_file(&text).expect("parse Rust source");
        let mut constants = Constants::default();
        constants.visit_file(&syntax);
        for _ in 0..constants.canonical_oid_functions {
            canonical_oid_owners.push(relative.to_path_buf());
        }
        for name in constants.branch_prefixes {
            prefixes.push((relative.to_path_buf(), name));
        }
        prefix_literals.extend(constants.prefix_literals);
        if matches!(
            relative.to_str().expect("UTF-8 source path"),
            "anchor_source.rs" | "diff_context.rs" | "mode_evidence.rs" | "stack_restack/replay.rs"
        ) {
            cited_mode_files += 1;
            assert!(
                constants.mode_aliases.is_empty(),
                "mode aliases remain in {}",
                relative.display()
            );
        }
    }
    assert_eq!(cited_mode_files, 4);
    assert_eq!(canonical_oid_owners, vec![PathBuf::from("validation.rs")]);
    prefixes.sort();
    prefix_literals.sort();
    assert_eq!(
        prefix_literals,
        vec![LOCAL_BRANCH_REF_PREFIX.to_string(), REMOTE_BRANCH_REF_PREFIX.to_string()]
    );
    assert_eq!(
        prefixes,
        vec![
            (PathBuf::from("ref_prefixes.rs"), "LOCAL_BRANCH_REF_PREFIX".to_string()),
            (PathBuf::from("ref_prefixes.rs"), "REMOTE_BRANCH_REF_PREFIX".to_string()),
        ]
    );
}

#[test]
fn merge_cleanup_constructs_git_command_before_staging_checkout() {
    let source =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/merge_cleanup.rs"))
            .expect("merge cleanup source");
    let syntax = syn::parse_file(&source).expect("parse merge cleanup source");
    let cleanup = syntax
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Fn(function) if function.sig.ident == "cleanup_branch" => Some(function),
            _ => None,
        })
        .expect("cleanup_branch function");
    assert!(!cleanup.block.stmts.is_empty());
    let body = source.split_once("pub fn cleanup_branch(").expect("cleanup_branch source").1;
    let command = body.find("command(&repo, environment)?").expect("Git command construction");
    let staging = body.find("stage_linked_worktree(").expect("checkout staging");
    assert!(command < staging);
}
