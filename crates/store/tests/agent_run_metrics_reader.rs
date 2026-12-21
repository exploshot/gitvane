use syn::visit::{self, Visit};

#[derive(Default)]
struct StepReaders {
    calls: usize,
    indexed: usize,
    paginated: usize,
}

impl<'ast> Visit<'ast> for StepReaders {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        self.calls += 1;
        if let syn::Expr::Path(path) = call.func.as_ref() {
            let name = &path.path.segments.last().expect("callee path").ident;
            if name == "run_steps" {
                self.indexed += 1;
            }
            if name == "steps_since" {
                self.paginated += 1;
            }
        }
        visit::visit_expr_call(self, call);
    }
}

#[test]
fn metrics_reuses_indexed_all_step_reader() {
    let source = syn::parse_file(include_str!("../src/sql/agent_run_metrics.rs"))
        .expect("parse run metrics");
    let mut readers = StepReaders::default();
    readers.visit_file(&source);
    assert!(readers.calls > 0);
    assert_eq!(readers.indexed, 1);
    assert_eq!(readers.paginated, 0);
}
