use syn::visit::Visit;

const EXPECTED_RESOLVER_COUNT: usize = 1;

#[derive(Default)]
struct CheckoutCalls {
    checkout_index: usize,
    target_dir: usize,
    publish_conflict_path: usize,
    bound_resolution: usize,
    admitted_worktree: usize,
}

impl<'ast> Visit<'ast> for CheckoutCalls {
    fn visit_expr_method_call(&mut self, expression: &'ast syn::ExprMethodCall) {
        match expression.method.to_string().as_str() {
            "checkout_index" => self.checkout_index += 1,
            "target_dir" => self.target_dir += 1,
            _ => {}
        }
        syn::visit::visit_expr_method_call(self, expression);
    }

    fn visit_expr_call(&mut self, expression: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = expression.func.as_ref()
            && let Some(segment) = path.path.segments.last()
        {
            match segment.ident.to_string().as_str() {
                "publish_conflict_path" => self.publish_conflict_path += 1,
                "resolve_merge_conflicts_bound" => self.bound_resolution += 1,
                "with_admitted_worktree" => self.admitted_worktree += 1,
                _ => {}
            }
        }
        syn::visit::visit_expr_call(self, expression);
    }
}

#[test]
fn conflict_resolution_never_reopens_staging_directory_by_path() {
    let source =
        syn::parse_file(include_str!("../src/conflicts.rs")).expect("conflict source must parse");
    let resolvers = source
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Fn(function) if function.sig.ident == "resolve_merge_conflicts_bound" => {
                Some(function)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(resolvers.len(), EXPECTED_RESOLVER_COUNT);

    let mut calls = CheckoutCalls::default();
    calls.visit_item_fn(resolvers[0]);
    assert_eq!(calls.checkout_index, 0);
    assert_eq!(calls.target_dir, 0);
    assert_eq!(calls.publish_conflict_path, 1);

    let wrappers = source
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Fn(function)
                if function.sig.ident == "resolve_merge_conflicts_with_root" =>
            {
                Some(function)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(wrappers.len(), EXPECTED_RESOLVER_COUNT);
    let mut wrapper_calls = CheckoutCalls::default();
    wrapper_calls.visit_item_fn(wrappers[0]);
    assert_eq!(wrapper_calls.bound_resolution, 1);
    assert_eq!(wrapper_calls.admitted_worktree, 1);
}
