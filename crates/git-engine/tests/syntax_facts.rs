use std::collections::BTreeSet;
use std::ops::RangeInclusive;

use git_engine::structural_parse::{MAX_STRUCTURAL_BLOB_BYTES, MAX_STRUCTURAL_DEPTH};
use git_engine::syntax_facts::{
    SyntaxBudget, SyntaxFacts, syntax_facts as facts_within, syntax_words,
};
use shared_errors::{CodeIndexSkip, Error};

fn syntax_facts(
    path: &str,
    source: &str,
    lines: &[RangeInclusive<u32>],
) -> shared_errors::Result<SyntaxFacts> {
    facts_within(path, source, lines, &mut SyntaxBudget::default())
}

fn facts(path: &str, source: &str) -> SyntaxFacts {
    syntax_facts(path, source, std::slice::from_ref(&(1..=u32::MAX))).expect("syntax facts")
}

#[test]
fn languages_extract_syntax_instead_of_string_and_comment_words() {
    let cases = [
        (
            "file.rs",
            "use crate::source::load_value;\npub fn compute_total() { let local_value = source_value; let label = \"phantom_dependency\"; }\n// phantom_dependency\n",
            Some("crate::source::load_value"),
            true,
            "use broken::{;",
        ),
        (
            "file.ts",
            "import { load_value } from './source';\nexport const compute_total = () => source_value;\nconst label = 'phantom_dependency';\n// phantom_dependency\n",
            Some("./source"),
            true,
            "const broken = ( ;",
        ),
        (
            "file.js",
            "const load_value = require('./source');\nexport function compute_total() { const local_value = source_value; return 'phantom_dependency'; }\n// phantom_dependency\n",
            Some("./source"),
            true,
            "function broken( {",
        ),
        (
            "file.tsx",
            "import { load_value } from './source';\nexport const compute_total = () => <Widget value={source_value} />;\nconst label = 'phantom_dependency';\n// phantom_dependency\n",
            Some("./source"),
            true,
            "const broken = <Widget",
        ),
        (
            "file.vue",
            "<template>{{ template_value }}</template>\n<script setup lang = 'ts' arbitrary=\"value\">\nimport { load_value } from './source';\nexport const compute_total = () => source_value;\nconst label = 'phantom_dependency';\n// phantom_dependency\n</script>\n<script arbitrary='>' lang = \"tsx\">\nconst secondary_value = <Widget value={source_value} />;\n</script>\n",
            Some("./source"),
            true,
            "<script setup>const broken = ( ;</script>",
        ),
        (
            "file.py",
            "import source\ndef compute_total():\n    local_value = source_value\n    label = 'phantom_dependency'\n# phantom_dependency\n",
            None,
            false,
            "def broken(:\n    source_value()",
        ),
        (
            "file.cs",
            "using External;\npublic class Calculator { public int compute_total() { var local_value = source_value; return 0; } }\nclass Labels { string label = \"phantom_dependency\"; }\n// phantom_dependency\n",
            None,
            true,
            "class Broken { void Parse( }",
        ),
        (
            "file.go",
            "package sample\nimport \"source\"\nfunc compute_total() { local_value := source_value; label := \"phantom_dependency\" }\n// phantom_dependency\n",
            None,
            false,
            "package sample\nfunc broken( {",
        ),
    ];
    assert_eq!(cases.len(), 8);
    for (path, source, import, public, broken) in cases {
        let parsed = facts(path, source);
        assert!(!parsed.definitions.is_empty(), "{path}");
        let definitions =
            parsed.definitions.iter().map(|name| name.name.as_str()).collect::<BTreeSet<_>>();
        assert!(definitions.contains("compute_total"), "{path}: {definitions:?}");
        assert!(!definitions.contains("local_value"), "{path}");
        assert!(!parsed.references.is_empty(), "{path}");
        let references =
            parsed.references.iter().map(|name| name.name.as_str()).collect::<BTreeSet<_>>();
        assert!(references.contains("source_value"), "{path}: {references:?}");
        assert!(!references.contains("phantom_dependency"), "{path}");
        assert_eq!(!parsed.public_lines.is_empty(), public, "{path}");
        let imports =
            parsed.imports.iter().map(|import| import.specifier.as_str()).collect::<BTreeSet<_>>();
        assert_eq!(imports, import.into_iter().collect(), "{path}");
        let incomplete = facts(path, &format!("{source}{broken}"));
        assert!(!incomplete.definitions.is_empty(), "{path}");
        assert!(incomplete.definitions.iter().any(|name| name.name == "compute_total"), "{path}");
        assert!(!incomplete.references.is_empty(), "{path}");
        assert!(incomplete.references.iter().any(|name| name.name == "source_value"), "{path}");
        if path.ends_with(".vue") {
            assert!(definitions.contains("secondary_value"));
            assert!(references.contains("template_value"));
            assert!(
                parsed
                    .definitions
                    .iter()
                    .any(|name| name.name == "secondary_value" && name.line == 9)
            );
        }
    }
}

#[test]
fn rust_import_trees_keep_aliases_wildcards_and_module_scopes() {
    let source = "mod outer {\nuse crate::engine::{self as engine_alias, Total as Alias, nested::{Thing, *}};\nmod external;\npub enum Status { Ready }\nimpl Status { const DEFAULT: Status = Status::Ready; }\n}\n";
    let parsed = facts("file.rs", source);
    assert_eq!(parsed.imports.len(), 5);
    let actual = parsed
        .imports
        .iter()
        .map(|import| {
            (import.specifier.as_str(), import.module_scope.clone(), import.module_declaration)
        })
        .collect::<BTreeSet<_>>();
    let scope = vec!["outer".to_owned()];
    assert_eq!(
        actual,
        BTreeSet::from([
            ("crate::engine", scope.clone(), false),
            ("crate::engine::Total", scope.clone(), false),
            ("crate::engine::nested::Thing", scope.clone(), false),
            ("crate::engine::nested::*", scope.clone(), false),
            ("external", scope, true),
        ])
    );
    assert!(parsed.definitions.len() >= 4);
    for symbol in ["Ready", "DEFAULT"] {
        assert!(parsed.definitions.iter().any(|name| name.name == symbol));
    }
    let broken = facts("file.rs", "use broken::{;\n");
    assert!(!broken.unreadable_import_lines.is_empty());
    assert!(broken.imports.is_empty());
}

#[test]
fn script_imports_require_fixed_literals_and_keep_multiline_ranges() {
    let source = "import {\n load_value\n} from './first';\nexport { load_value } from './second';\nconst lazy = import('./third');\nconst common = require('./fourth');\nconst dynamic = import(prefix + '/fifth');\nconst template = require(`./sixth`);\n";
    let parsed = facts("file.mts", source);
    assert_eq!(parsed.imports.len(), 4);
    let actual = parsed
        .imports
        .iter()
        .map(|import| (import.specifier.as_str(), import.lines.clone()))
        .collect::<Vec<_>>();
    assert_eq!(
        actual,
        vec![("./first", 1..=3), ("./second", 4..=4), ("./third", 5..=5), ("./fourth", 6..=6)]
    );
}

#[test]
fn changed_lines_keep_revision_state_and_template_expressions() {
    let source = "/*\nphantom_dependency\n*/\nconst label = `phantom_dependency ${source_value}`;\nfunction caller() { const local_value = source_value; }\n";
    let parsed =
        syntax_facts("file.ts", source, std::slice::from_ref(&(2..=5))).expect("partial facts");
    assert!(!parsed.references.is_empty());
    assert!(parsed.references.iter().any(|name| name.name == "source_value" && name.line == 4));
    assert!(!parsed.references.iter().any(|name| name.name == "phantom_dependency"));
    assert!(!parsed.definitions.is_empty());
    assert!(!parsed.definitions.iter().any(|name| name.name == "local_value"));
    let name_unchanged =
        syntax_facts("file.ts", source, std::slice::from_ref(&(2..=2))).expect("comment change");
    assert!(name_unchanged.definitions.is_empty());
}

#[test]
fn late_rust_hunks_keep_outer_block_comment_state() {
    let source = "/*\nexisting comment\nphantom_dependency\n*/\nfn caller() { source_value(); }\n";
    let parsed =
        syntax_facts("file.rs", source, std::slice::from_ref(&(3..=5))).expect("late Rust facts");
    assert!(!parsed.references.is_empty());
    assert!(parsed.references.iter().any(|name| name.name == "source_value"));
    assert!(!parsed.references.iter().any(|name| name.name == "phantom_dependency"));
}

#[test]
fn vue_markup_attributes_comments_and_styles_are_not_script_blocks() {
    let source = r#"<div data-content="<script>const attribute_name = source_value;</script>"></div>
<!-- <script>const comment_name = source_value;</script> -->
<style>.label::after { content: '<script>const style_name = source_value;</script>'; }</style>
<script setup arbitrary='>' lang = 'ts'>export const actual_name = source_value;</script>"#;
    let parsed = facts("file.vue", source);
    assert_eq!(parsed.definitions.len(), 1);
    assert_eq!(parsed.definitions[0].name, "actual_name");
    assert_eq!(parsed.definitions[0].line, 4);
}

#[test]
fn multiline_text_preserves_blank_lines_for_each_string_form() {
    let cases = [
        ("file.py", "text = \"\"\"first\n\nphantom_dependency\"\"\"\nlive = source_value\n"),
        ("file.py", "text = '''first\n\nphantom_dependency'''\nlive = source_value\n"),
        ("file.ts", "const text = `first\n\nphantom_dependency`;\nconst live = source_value;\n"),
        (
            "file.go",
            "package sample\nvar text = `first\n\nphantom_dependency`\nvar live = source_value\n",
        ),
    ];
    assert_eq!(cases.len(), 4);
    for (path, source) in cases {
        let parsed = facts(path, source);
        assert!(!parsed.multiline_text.is_empty());
        let blank = source.lines().position(|line| line.is_empty()).expect("blank line") as u32 + 1;
        assert!(parsed.multiline_text.iter().any(|range| range.contains(&blank)), "{path}");
        assert!(!parsed.references.is_empty());
        assert!(!parsed.references.iter().any(|name| name.name == "phantom_dependency"));
        assert!(parsed.references.iter().any(|name| name.name == "source_value"));
    }
}

#[test]
fn untrusted_files_obey_size_depth_and_aggregate_vue_node_limits() {
    let oversized = " ".repeat(MAX_STRUCTURAL_BLOB_BYTES + 1);
    assert!(matches!(
        syntax_facts("file.rs", &oversized, std::slice::from_ref(&(1..=1))),
        Err(Error::CodeIndexSkipped { reason: CodeIndexSkip::Oversize { .. } })
    ));
    let depth = MAX_STRUCTURAL_DEPTH + 1;
    let nested = format!("const value = {}source_value{};", "(".repeat(depth), ")".repeat(depth));
    assert_eq!(facts("file.ts", &nested).word_scan, Some(CodeIndexSkip::NodeBudget));
    let script = (0..5_000)
        .map(|index| format!("const value_{index} = source_value;\n"))
        .collect::<String>();
    let vue = format!("<script>{script}</script><script>{script}</script>");
    assert!(vue.len() < MAX_STRUCTURAL_BLOB_BYTES);
    assert!(vue.lines().count() > 5_000);
    assert!(matches!(
        facts("file.vue", &vue).word_scan,
        Some(CodeIndexSkip::NodeBudget | CodeIndexSkip::ParseTimeout)
    ));
    assert!(matches!(
        syntax_facts("file.rs", "fn value() {}\0", std::slice::from_ref(&(1..=1))),
        Err(Error::CodeIndexSkipped { reason: CodeIndexSkip::Binary })
    ));
}

#[test]
fn newline_heavy_files_do_not_allocate_a_state_per_line() {
    let source = "\n".repeat(MAX_STRUCTURAL_BLOB_BYTES - 1);
    let population = source.lines().count();
    assert!(population > 1_000_000);
    let parsed = facts("file.py", &source);
    assert!(parsed.references.is_empty());
    assert!(parsed.multiline_text.is_empty());
}

#[test]
fn review_only_declarations_keep_their_names() {
    for (path, source, expected) in [
        ("a.rs", "trait Check { fn validate(&self); }", "validate"),
        ("a.rs", "unsafe extern \"C\" { fn external(); }", "external"),
        ("a.rs", "trait Check { type Output; }", "Output"),
        ("a.rs", "impl<T> Cache<T> {}", "Cache"),
        ("a.ts", "function load(value: string): void;", "load"),
        ("a.ts", "declare function load(): void;", "load"),
        ("a.d.ts", "export declare function load(): void;", "load"),
        ("a.ts", "function* generate() { yield 1; }", "generate"),
        ("a.ts", "class Cache { load = () => 1; }", "load"),
        ("a.js", "exports.load = () => 1;", "load"),
    ] {
        let parsed = facts(path, source);
        assert!(parsed.definitions.iter().any(|name| name.name == expected), "{source}");
    }
}

#[test]
fn small_changes_skip_wide_trees_and_unchanged_vue_templates() {
    for (path, source, line) in [
        (
            "a.ts",
            format!("{}function load() {{\n source_value();\n}}", "other;\n".repeat(40_000)),
            40_002,
        ),
        (
            "a.vue",
            format!(
                "{}<script>function load() {{ source_value(); }}</script>",
                "<div />\n".repeat(40_000)
            ),
            40_001,
        ),
    ] {
        let parsed = syntax_facts(path, &source, std::slice::from_ref(&(line..=line)))
            .expect("small change");
        assert_eq!(parsed.word_scan, None);
        assert!(parsed.definitions.iter().any(|name| name.name == "load"));
        assert!(parsed.references.iter().any(|name| name.name == "source_value"));
    }
}

#[test]
fn word_scan_excludes_quotes_and_reserved_words() {
    assert_eq!(
        syntax_words("file.ts", r#"default "aaa \"bbb" 'ccc' `ddd` visible"#).collect::<Vec<_>>(),
        ["visible"]
    );
}

#[test]
fn many_long_use_lists_share_one_fact_budget() {
    const MAX_KEPT_BYTES: usize = 32 * 1024 * 1024;
    let prefix = vec!["a".repeat(128); 8].join("::");
    let names = (0..1_024).map(|index| format!("item_{index}")).collect::<Vec<_>>().join(",");
    let source = format!("use {prefix}::{{{names}}};");
    let mut budget = SyntaxBudget::default();
    let range = 1..=1;
    let lines = std::slice::from_ref(&range);
    let files = (0..128)
        .map(|i| facts_within(&format!("{i}.rs"), &source, lines, &mut budget).expect("facts"))
        .collect::<Vec<_>>();
    let sizes = files.iter().flat_map(|file| &file.imports).map(|import| import.specifier.len());
    let kept: usize = sizes.sum();
    assert!(kept > 0);
    assert!(kept <= MAX_KEPT_BYTES);
    assert!(files.len() > 1);
    assert!(files.last().expect("last file").word_scan.is_some());
}

#[test]
fn readme_apostrophes_and_backticks_preserve_words() {
    let words = syntax_words("README.md", "Call `fetchOrders` when the user's cart changes")
        .collect::<Vec<_>>();
    assert!(words.contains(&"fetchOrders"));
    assert!(words.contains(&"cart"));
}

#[test]
fn csharp_declarations_keep_only_supported_names_and_owners() {
    let source = r#"using External;
public class Vessel {
    public const int Limit = 1, OtherLimit = 2;
    public static readonly int Shared = 3;
    public static int Mutable = 0;
    public readonly int InstanceValue = 0;
    public Vessel() {}
    public int Total { get; set; }
    public void Execute() { const int local_value = 1; }
}
public enum Status { Open, Closed }
public record Position(int Coordinate);
public struct Point {}
public interface Shape {}
public delegate void Handler();
"#;
    let parsed = facts("Vessel.cs", source);
    assert_eq!(parsed.word_scan, None);
    assert!(!parsed.references.is_empty());
    let actual = parsed
        .definitions
        .iter()
        .map(|definition| (definition.name.as_str(), definition.owner.as_deref()))
        .collect::<BTreeSet<_>>();
    assert_eq!(
        actual,
        BTreeSet::from([
            ("Vessel", None),
            ("Limit", Some("Vessel")),
            ("OtherLimit", Some("Vessel")),
            ("Shared", Some("Vessel")),
            ("Total", None),
            ("Execute", Some("Vessel")),
            ("Status", None),
            ("Open", Some("Status")),
            ("Closed", Some("Status")),
            ("Position", None),
            ("Point", None),
            ("Shape", None),
            ("Handler", None),
        ])
    );
    assert_eq!(parsed.definitions.len(), actual.len());
    assert!(parsed.imports.is_empty());
    assert!(!parsed.references.iter().any(|name| name.name == "External"));
    assert!(!parsed.public_lines.is_empty());
}
