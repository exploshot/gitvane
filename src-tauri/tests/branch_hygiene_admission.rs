use syn::{visit::Visit, Expr, ExprCall, ExprPath, Item};

const SOURCE: &str = include_str!("../src/branch_hygiene_commands.rs");
const MUTATIONS: [(&str, &str); 2] = [
    ("remove_branch_and_worktree", "remove_branch_and_worktree"),
    ("undo_branch_removal", "undo_branch_removal"),
];

struct EngineCalls<'a> {
    name: &'a str,
    arguments: Vec<Vec<Expr>>,
}

impl<'ast> Visit<'ast> for EngineCalls<'_> {
    fn visit_expr_call(&mut self, call: &'ast ExprCall) {
        if let Expr::Path(ExprPath { path, .. }) = call.func.as_ref() {
            if path.segments.len() == 2
                && path.segments[0].ident == "git_engine"
                && path.segments[1].ident == self.name
            {
                self.arguments.push(call.args.iter().cloned().collect());
            }
        }
        syn::visit::visit_expr_call(self, call);
    }
}

#[test]
fn branch_hygiene_mutations_use_admitted_canonical_paths() {
    let source = syn::parse_file(SOURCE).expect("branch hygiene commands parse");
    for (handler_name, engine_name) in MUTATIONS {
        let handlers: Vec<_> = source
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Fn(function) if function.sig.ident == handler_name => Some(function),
                _ => None,
            })
            .collect();
        assert_eq!(handlers.len(), 1, "expected one {handler_name} handler");
        let mut calls = EngineCalls { name: engine_name, arguments: Vec::new() };
        calls.visit_block(&handlers[0].block);
        assert_eq!(calls.arguments.len(), 1, "expected one git_engine call in {handler_name}");
        let first = calls.arguments[0].first().expect("git_engine receives a repository path");
        let Expr::Try(try_expr) = first else {
            panic!("{handler_name} must pass a checked canonical path");
        };
        let Expr::Call(conversion) = try_expr.expr.as_ref() else {
            panic!("{handler_name} must convert the admitted path");
        };
        let Expr::Path(ExprPath { path, .. }) = conversion.func.as_ref() else {
            panic!("{handler_name} must call canonical_repository_path");
        };
        assert!(path.is_ident("canonical_repository_path"));
        assert_eq!(conversion.args.len(), 1);
        let Some(Expr::Reference(reference)) = conversion.args.first() else {
            panic!("{handler_name} must borrow the admitted path");
        };
        let Expr::Path(ExprPath { path, .. }) = reference.expr.as_ref() else {
            panic!("{handler_name} must use the admission parameter");
        };
        assert!(path.is_ident("canonical"), "{handler_name} used a caller-controlled path");
    }
}
