use syn::visit::Visit;

const EXPECTED_FUNCTION_COUNT: usize = 1;

#[derive(Default)]
struct Calls {
    names: Vec<String>,
    nofollow: usize,
    handle_reads: usize,
    handle_metadata: usize,
    unchecked_reads: usize,
    unchecked_removes: usize,
}

impl<'ast> Visit<'ast> for Calls {
    fn visit_expr_path(&mut self, expression: &'ast syn::ExprPath) {
        if expression.path.segments.last().is_some_and(|segment| segment.ident == "NOFOLLOW") {
            self.nofollow += 1;
        }
        syn::visit::visit_expr_path(self, expression);
    }

    fn visit_expr_call(&mut self, expression: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = expression.func.as_ref() {
            let names = path
                .path
                .segments
                .iter()
                .map(|segment| segment.ident.to_string())
                .collect::<Vec<_>>();
            if let Some(name) = names.last() {
                self.names.push(name.clone());
                if names.ends_with(&["fs".to_string(), "read".to_string()]) {
                    self.unchecked_reads += 1;
                }
                if names.ends_with(&["fs".to_string(), "remove_file".to_string()]) {
                    self.unchecked_removes += 1;
                }
            }
        }
        syn::visit::visit_expr_call(self, expression);
    }

    fn visit_expr_method_call(&mut self, expression: &'ast syn::ExprMethodCall) {
        match expression.method.to_string().as_str() {
            "read_to_end" => self.handle_reads += 1,
            "metadata" => self.handle_metadata += 1,
            _ => {}
        }
        syn::visit::visit_expr_method_call(self, expression);
    }
}

fn calls_in(name: &str) -> Calls {
    let parsed =
        syn::parse_file(include_str!("../src/conflicts.rs")).expect("conflict source must parse");
    let functions = parsed
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Fn(function) if function.sig.ident == name => Some(function),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(functions.len(), EXPECTED_FUNCTION_COUNT, "expected one {name} function");
    let mut calls = Calls::default();
    calls.visit_item_fn(functions[0]);
    calls
}

#[test]
fn conflict_hunks_read_from_a_checked_handle() {
    let reader = calls_in("workdir_conflict_hunks");
    let opener = calls_in("conflict_workdir_file");
    let parent = calls_in("conflict_parent");
    let anchored = calls_in("anchored_conflict_parent");
    let anchored_handle = calls_in("anchored_conflict_parent_fd");

    assert!(reader.names.contains(&"conflict_workdir_file".to_string()));
    assert_eq!(reader.handle_reads, 1);
    assert_eq!(reader.unchecked_reads, 0);
    assert!(opener.names.contains(&"conflict_parent".to_string()));
    assert!(opener.names.contains(&"openat".to_string()));
    assert_eq!(opener.handle_metadata, 1);
    assert!(opener.nofollow >= 1);
    assert!(parent.names.contains(&"anchored_conflict_parent".to_string()));
    assert!(anchored.names.contains(&"anchored_conflict_parent_fd".to_string()));
    assert!(anchored.nofollow >= 1);
    assert!(anchored_handle.names.contains(&"openat".to_string()));
    assert!(anchored_handle.nofollow >= 1);
}

#[test]
fn conflict_deletion_uses_a_checked_parent_handle() {
    let resolver = calls_in("resolve_merge_conflicts_bound");
    let wrapper = calls_in("resolve_merge_conflicts_with_root");
    let remover = calls_in("remove_conflict_path");
    let parent = calls_in("conflict_parent");
    let anchored = calls_in("anchored_conflict_parent");
    let anchored_handle = calls_in("anchored_conflict_parent_fd");

    assert!(resolver.names.contains(&"remove_conflict_path".to_string()));
    assert!(wrapper.names.contains(&"with_admitted_worktree".to_string()));
    assert!(wrapper.names.contains(&"resolve_merge_conflicts_bound".to_string()));
    assert_eq!(resolver.unchecked_removes, 0);
    assert!(remover.names.contains(&"conflict_parent".to_string()));
    assert!(remover.names.contains(&"unlinkat".to_string()));
    assert_eq!(remover.unchecked_removes, 0);
    assert!(parent.names.contains(&"anchored_conflict_parent".to_string()));
    assert!(anchored.names.contains(&"anchored_conflict_parent_fd".to_string()));
    assert!(anchored.nofollow >= 1);
    assert!(anchored_handle.names.contains(&"openat".to_string()));
    assert!(anchored_handle.nofollow >= 1);
}
