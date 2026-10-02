use syn::{ExprMacro, ExprMethodCall, Item, StmtMacro, parse_file, visit::Visit};

#[derive(Default)]
struct ReplyHandling {
    sends: usize,
    checked_errors: usize,
    logs: usize,
}

impl<'ast> Visit<'ast> for ReplyHandling {
    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        if call.method == "send" {
            self.sends += 1;
        }
        if call.method == "is_err" {
            self.checked_errors += 1;
        }
        syn::visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_macro(&mut self, expression: &'ast ExprMacro) {
        if expression.mac.path.is_ident("eprintln") {
            self.logs += 1;
        }
        syn::visit::visit_expr_macro(self, expression);
    }

    fn visit_stmt_macro(&mut self, statement: &'ast StmtMacro) {
        if statement.mac.path.is_ident("eprintln") {
            self.logs += 1;
        }
        syn::visit::visit_stmt_macro(self, statement);
    }
}

fn function_handling(source: &str, name: &str) -> ReplyHandling {
    let file = parse_file(source).expect("valid Rust source");
    let function = file
        .items
        .into_iter()
        .find_map(|item| match item {
            Item::Fn(function) if function.sig.ident == name => Some(function),
            _ => None,
        })
        .expect("target function exists");
    let mut handling = ReplyHandling::default();
    handling.visit_block(&function.block);
    handling
}

#[test]
fn local_clone_consent_reply_failure_is_logged() {
    let source = include_str!("../src/local_clone.rs");
    let handling = function_handling(source, "confirm_local_clone_destination");
    assert_eq!(handling.sends, 1);
    assert_eq!(handling.checked_errors, 1);
    assert_eq!(handling.logs, 1);
}

#[test]
fn repository_picker_reply_failure_is_logged() {
    let source = include_str!("../src/ipc/mod.rs");
    let handling = function_handling(source, "pick_repository_directory");
    assert_eq!(handling.sends, 1);
    assert_eq!(handling.checked_errors, 1);
    assert_eq!(handling.logs, 1);
}
