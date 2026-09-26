use syn::visit::{self, Visit};
use syn::{Expr, ExprCall, ExprForLoop, ExprMethodCall, Item, ItemFn, Pat};

const DIFF_SOURCE: &str = include_str!("../src/diff.rs");
const STAGING_SOURCE: &str = include_str!("../src/staging.rs");
const SMALL_HUNK_COUNT: usize = 1;
const LARGE_HUNK_COUNT: usize = 64;

struct PatchWork {
    hunk_loop_depth: usize,
    patch_hashes: usize,
    patch_hashes_per_hunk: usize,
}

impl PatchWork {
    fn new() -> Self {
        Self { hunk_loop_depth: 0, patch_hashes: 0, patch_hashes_per_hunk: 0 }
    }

    fn record_patch_hash(&mut self) {
        if self.hunk_loop_depth == 0 {
            self.patch_hashes += 1;
        } else {
            self.patch_hashes_per_hunk += 1;
        }
    }

    fn work_for(&self, hunk_count: usize) -> usize {
        self.patch_hashes + self.patch_hashes_per_hunk * hunk_count
    }
}

impl<'ast> Visit<'ast> for PatchWork {
    fn visit_expr_for_loop(&mut self, loop_expr: &'ast ExprForLoop) {
        let is_hunk_loop = match &*loop_expr.pat {
            Pat::Ident(ident) => ident.ident == "hunk_index",
            Pat::Tuple(tuple) => tuple
                .elems
                .iter()
                .any(|pat| matches!(pat, Pat::Ident(ident) if ident.ident == "hunk_index")),
            _ => false,
        };
        if is_hunk_loop {
            self.hunk_loop_depth += 1;
        }
        visit::visit_expr_for_loop(self, loop_expr);
        if is_hunk_loop {
            self.hunk_loop_depth -= 1;
        }
    }

    fn visit_expr_call(&mut self, call: &'ast ExprCall) {
        if let Expr::Path(path) = &*call.func {
            if path.path.segments.last().is_some_and(|segment| segment.ident == "patch_identity") {
                self.record_patch_hash();
            }
        }
        visit::visit_expr_call(self, call);
    }

    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        if call.method == "to_buf" {
            self.record_patch_hash();
        }
        visit::visit_expr_method_call(self, call);
    }
}

fn function<'a>(source: &'a syn::File, name: &str) -> &'a ItemFn {
    source
        .items
        .iter()
        .find_map(|item| match item {
            Item::Fn(function) if function.sig.ident == name => Some(function),
            _ => None,
        })
        .expect("identity path exists")
}

#[test]
fn full_patch_work_does_not_grow_with_hunk_count() {
    let diff = syn::parse_file(DIFF_SOURCE).expect("parse diff source");
    let staging = syn::parse_file(STAGING_SOURCE).expect("parse staging source");
    for (source, name) in [
        (&diff, "selectable_diff"),
        (&diff, "get_diff_path_with_checkpoint"),
        (&staging, "find_selection"),
    ] {
        let mut work = PatchWork::new();
        work.visit_item_fn(function(source, name));
        assert_eq!(
            work.work_for(LARGE_HUNK_COUNT),
            work.work_for(SMALL_HUNK_COUNT),
            "{name} repeats full-patch work for each hunk"
        );
        assert_eq!(work.patch_hashes, 1, "{name} must hash its patch");
    }
}
