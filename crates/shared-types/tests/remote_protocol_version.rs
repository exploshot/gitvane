use std::fs;
use std::path::{Path, PathBuf};
use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::visit::Visit;
use syn::{BinOp, Expr, ExprBinary, Lit, Macro, Token};

use shared_types::remote_protocol::REMOTE_PROTOCOL_VERSION;

const EXPECTED_VERSION: u16 = 7;
const EXPECTED_PIN_COUNT: usize = 5;
const TRANSPORT_VERSION_PREFIX: &str = "The daemon and desktop must both use protocol ";

#[derive(Default)]
struct VersionPins {
    values: Vec<u16>,
}

fn literal_pin(left: &Expr, right: &Expr) -> Option<u16> {
    let Expr::Path(path) = left else { return None };
    if !path.path.is_ident("REMOTE_PROTOCOL_VERSION") {
        return None;
    }
    let Expr::Lit(literal) = right else { return None };
    let Lit::Int(value) = &literal.lit else { return None };
    Some(value.base10_parse().unwrap())
}

impl<'ast> Visit<'ast> for VersionPins {
    fn visit_macro(&mut self, node: &'ast Macro) {
        if let Ok(arguments) =
            Punctuated::<Expr, Token![,]>::parse_terminated.parse2(node.tokens.clone())
        {
            let mut expressions = arguments.iter();
            if node.path.is_ident("assert_eq") || node.path.is_ident("debug_assert_eq") {
                if let (Some(left), Some(right)) = (expressions.next(), expressions.next()) {
                    if let Some(value) =
                        literal_pin(left, right).or_else(|| literal_pin(right, left))
                    {
                        self.values.push(value);
                    }
                }
            }
            for expression in &arguments {
                self.visit_expr(expression);
            }
        }
    }

    fn visit_expr_binary(&mut self, node: &'ast ExprBinary) {
        if matches!(node.op, BinOp::Eq(_)) {
            if let Some(value) = literal_pin(&node.left, &node.right)
                .or_else(|| literal_pin(&node.right, &node.left))
            {
                self.values.push(value);
            }
        }
        syn::visit::visit_expr_binary(self, node);
    }
}

fn collect_rust_pins(directory: &Path, pins: &mut Vec<(PathBuf, u16)>) {
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_rust_pins(&path, pins);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let source = fs::read_to_string(&path).unwrap();
            if source.contains("REMOTE_PROTOCOL_VERSION") {
                let syntax = syn::parse_file(&source).unwrap();
                let mut visitor = VersionPins::default();
                visitor.visit_file(&syntax);
                pins.extend(visitor.values.into_iter().map(|value| (path.clone(), value)));
            }
        }
    }
}

fn collect_frontend_pins(directory: &Path, pins: &mut Vec<(PathBuf, u16)>) {
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_frontend_pins(&path, pins);
        } else if path.extension().is_some_and(|extension| extension == "ts" || extension == "vue")
        {
            let source = fs::read_to_string(&path).unwrap();
            for line in source.lines() {
                for marker in ["REMOTE_CLONE_PROTOCOL_VERSION = ", "protocolVersion:"] {
                    if let Some((_, value)) = line.split_once(marker) {
                        let digits: String =
                            value.trim_start().chars().take_while(char::is_ascii_digit).collect();
                        if !digits.is_empty() {
                            pins.push((path.clone(), digits.parse().unwrap()));
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn all_literal_protocol_version_pins_match_the_current_wire_version() {
    assert_eq!(REMOTE_PROTOCOL_VERSION, EXPECTED_VERSION);
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
    let mut pins = Vec::new();
    for directory in [workspace.join("crates"), workspace.join("src-tauri")] {
        collect_rust_pins(&directory, &mut pins);
    }
    collect_frontend_pins(&workspace.join("src"), &mut pins);
    let documentation = workspace.join("docs/remote-host-transport.md");
    let source = fs::read_to_string(&documentation).unwrap();
    for statement in source.split(TRANSPORT_VERSION_PREFIX).skip(1) {
        let version = statement.split_once('.').unwrap().0.parse().unwrap();
        pins.push((documentation.clone(), version));
    }
    assert_eq!(pins.len(), EXPECTED_PIN_COUNT);
    let offenders: Vec<_> =
        pins.into_iter().filter(|(_, version)| *version != REMOTE_PROTOCOL_VERSION).collect();
    assert!(offenders.is_empty(), "stale protocol version pins: {offenders:?}");
}
