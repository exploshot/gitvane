use syn::visit::Visit;

const EXPECTED_READER_COUNT: usize = 1;

#[derive(Default)]
struct ConflictReadCalls {
    nofollow: usize,
    unchecked_reads: usize,
    handle_reads: usize,
    handle_metadata: usize,
    custom_flags: usize,
}

impl<'ast> Visit<'ast> for ConflictReadCalls {
    fn visit_expr_path(&mut self, expression: &'ast syn::ExprPath) {
        let segments = expression.path.segments.iter().map(|segment| segment.ident.to_string());
        let names = segments.collect::<Vec<_>>();
        if names.last().is_some_and(|name| name == "O_NOFOLLOW") {
            self.nofollow += 1;
        }
        syn::visit::visit_expr_path(self, expression);
    }

    fn visit_expr_call(&mut self, expression: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = expression.func.as_ref() {
            let names = path.path.segments.iter().map(|segment| segment.ident.to_string());
            let names = names.collect::<Vec<_>>();
            if names.ends_with(&["fs".to_string(), "read".to_string()]) {
                self.unchecked_reads += 1;
            }
        }
        syn::visit::visit_expr_call(self, expression);
    }

    fn visit_expr_method_call(&mut self, expression: &'ast syn::ExprMethodCall) {
        match expression.method.to_string().as_str() {
            "read_to_end" => self.handle_reads += 1,
            "metadata" => self.handle_metadata += 1,
            "custom_flags" => self.custom_flags += 1,
            _ => {}
        }
        syn::visit::visit_expr_method_call(self, expression);
    }
}

#[test]
fn conflict_hunks_read_a_checked_handle_without_following_symlinks() {
    let source = include_str!("../src/conflicts.rs");
    let parsed = syn::parse_file(source).expect("parse conflict source");
    let readers = parsed
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Fn(function) if function.sig.ident == "workdir_conflict_hunks" => {
                Some(function)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(readers.len(), EXPECTED_READER_COUNT, "conflict hunk reader must exist");

    let mut calls = ConflictReadCalls::default();
    calls.visit_item_fn(readers[0]);
    assert_eq!(calls.unchecked_reads, 0, "conflict reader must not reopen the path to read");
    assert_eq!(calls.nofollow, 1, "conflict reader must refuse replacement symlinks");
    assert_eq!(calls.custom_flags, 1, "no-follow flag must apply to the opened handle");
    assert_eq!(calls.handle_metadata, 1, "opened handle must be checked for file type");
    assert_eq!(calls.handle_reads, 1, "content must be read from the checked handle");
}
