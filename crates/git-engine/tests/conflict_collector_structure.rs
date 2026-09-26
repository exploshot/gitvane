use std::path::{Path, PathBuf};

use syn::visit::Visit;

const EXPECTED_UNION_CALLS: usize = 6;
const EXPECTED_FIRST_SIDE_CALLS: usize = 2;
const MIN_SOURCE_FILES: usize = 20;

#[derive(Default)]
struct CollectorCalls {
    union: usize,
    first_side: usize,
}

impl<'ast> Visit<'ast> for CollectorCalls {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = call.func.as_ref() {
            if let Some(segment) = path.path.segments.last() {
                match segment.ident.to_string().as_str() {
                    "conflicted_index_paths" => self.union += 1,
                    "first_conflict_side_entry" => self.first_side += 1,
                    _ => {}
                }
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
        } else if path.extension().is_some_and(|extension| extension == std::ffi::OsStr::new("rs"))
        {
            sources.push(path);
        }
    }
}

#[test]
fn all_conflict_collectors_use_the_named_helpers() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources = Vec::new();
    rust_sources(&root, &mut sources);
    assert!(sources.len() >= MIN_SOURCE_FILES);
    let mut calls = CollectorCalls::default();
    for path in sources {
        let source = std::fs::read_to_string(&path).expect("read Rust source");
        let parsed = syn::parse_file(&source).expect("parse Rust source");
        calls.visit_file(&parsed);
    }
    assert!(calls.union + calls.first_side > 0);
    assert_eq!(calls.union, EXPECTED_UNION_CALLS);
    assert_eq!(calls.first_side, EXPECTED_FIRST_SIDE_CALLS);
}
