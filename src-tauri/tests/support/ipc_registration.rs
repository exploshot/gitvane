use std::collections::BTreeSet;

use syn::{
    Macro, MacroDelimiter, Path, Token, parse::Parser, punctuated::Punctuated, visit::Visit,
};

#[derive(Default)]
struct Registrations {
    macros: Vec<Vec<String>>,
}

impl<'ast> Visit<'ast> for Registrations {
    fn visit_macro(&mut self, invocation: &'ast Macro) {
        let segments: Vec<_> = invocation.path.segments.iter().collect();
        if segments.len() == 2
            && segments[0].ident == "tauri_specta"
            && segments[1].ident == "collect_commands"
        {
            assert!(matches!(&invocation.delimiter, MacroDelimiter::Bracket(_)));
            let paths = Punctuated::<Path, Token![,]>::parse_terminated
                .parse2(invocation.tokens.clone())
                .expect("registered command paths must parse");
            self.macros.push(
                paths
                    .into_iter()
                    .map(|path| {
                        path.segments
                            .last()
                            .expect("command path has a name")
                            .ident
                            .to_string()
                            .trim_start_matches("r#")
                            .to_owned()
                    })
                    .collect(),
            );
        }
        syn::visit::visit_macro(self, invocation);
    }
}

pub fn registered_commands(source: &str) -> Vec<String> {
    let syntax = syn::parse_file(source).expect("IPC source must parse");
    let mut registrations = Registrations::default();
    registrations.visit_file(&syntax);
    assert_eq!(registrations.macros.len(), 1, "expected one collect_commands macro");
    let commands = registrations.macros.pop().expect("collect_commands macro must exist");
    assert!(!commands.is_empty(), "collect_commands macro contains no commands");
    let unique: BTreeSet<_> = commands.iter().collect();
    assert_eq!(unique.len(), commands.len(), "collect_commands macro contains duplicates");
    commands
}

pub fn registered_source_commands() -> Vec<String> {
    registered_commands(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/lib.rs")))
}
