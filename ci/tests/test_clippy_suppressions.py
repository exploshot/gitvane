from pathlib import Path
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]


def production_sources(root: Path) -> list[Path]:
    sources = {
        source
        for directory in (root / 'crates').rglob('src')
        if directory.is_dir()
        for source in directory.rglob('*.rs')
    }
    sources.update((root / 'src-tauri/src').rglob('*.rs'))
    return sorted(sources)


def rust_tokens(source: str) -> list[tuple[str, int]]:
    tokens = []
    index = 0
    line = 1
    while index < len(source):
        start = index
        if source.startswith('//', index):
            end = source.find('\n', index)
            index = len(source) if end < 0 else end
        elif source.startswith('/*', index):
            depth = 1
            index += 2
            while depth and index < len(source):
                if source.startswith('/*', index):
                    depth += 1
                    index += 2
                elif source.startswith('*/', index):
                    depth -= 1
                    index += 2
                else:
                    index += 1
        elif source[index] in 'rbc':
            prefix = 2 if source[index] in 'bc' and source[index + 1:index + 2] == 'r' else 1
            if source[index + prefix - 1] == 'r':
                quote = index + prefix
                while quote < len(source) and source[quote] == '#':
                    quote += 1
                if source[quote:quote + 1] == '"':
                    delimiter = '"' + source[index + prefix:quote]
                    end = source.find(delimiter, quote + 1)
                    index = len(source) if end < 0 else end + len(delimiter)
            if index == start:
                if (source.startswith('r#', index)
                    and len(source) > index + 2
                    and (source[index + 2].isalpha() or source[index + 2] == '_')):
                    index += 2
                else:
                    index += 1
                while index < len(source) and (source[index].isalnum() or source[index] == '_'):
                    index += 1
                tokens.append((source[start:index], line))
        elif source[index] == '"':
            index += 1
            while index < len(source):
                if source[index] == '\\':
                    index += 2
                elif source[index] == '"':
                    index += 1
                    break
                else:
                    index += 1
        elif source[index] == "'" or source.startswith("b'", index):
            quote = index + (2 if source[index] == 'b' else 1)
            if quote < len(source) and source[quote] == '\\':
                quote += 1
                if source[quote:quote + 1] == 'u' and source[quote + 1:quote + 2] == '{':
                    end = source.find('}', quote + 2)
                    quote = len(source) if end < 0 else end + 1
                elif source[quote:quote + 1] == 'x':
                    quote += 3
                else:
                    quote += 1
            elif quote < len(source):
                quote += 1
            if source[quote:quote + 1] == "'":
                index = quote + 1
            else:
                tokens.append((source[index], line))
                index += 1
        elif source[index].isalpha() or source[index] == '_':
            index += 1
            while index < len(source) and (source[index].isalnum() or source[index] == '_'):
                index += 1
            tokens.append((source[start:index], line))
        elif source[index].isspace():
            index += 1
        else:
            tokens.append((source[index], line))
            index += 1
        line += source[start:index].count('\n')
    return tokens


def is_identifier(token: str) -> bool:
    return token.isidentifier() or (token.startswith('r#') and token[2:].isidentifier())


def suppression_lines(source: str) -> list[int]:
    tokens = rust_tokens(source)
    lines = []
    for index, (token, line) in enumerate(tokens):
        if token != '#':
            continue
        opening = index + 1
        if opening < len(tokens) and tokens[opening][0] == '!':
            opening += 1
        if opening >= len(tokens) or tokens[opening][0] != '[':
            continue
        depth = 1
        cursor = opening + 1
        while depth and cursor < len(tokens):
            value = tokens[cursor][0]
            if value == '[':
                depth += 1
            elif value == ']':
                depth -= 1
            elif depth and value in ('allow', 'expect') and cursor + 1 < len(tokens):
                if tokens[cursor + 1][0] == '(':
                    lines.append(line)
                    break
            cursor += 1
    return lines


def redundant_field_lines(source: str) -> list[int]:
    tokens = rust_tokens(source)
    lines = []
    delimiters = []
    for index, (token, line) in enumerate(tokens):
        if token in ('(', '[', '{'):
            previous = tokens[index - 1][0] if index else ''
            initializer = token == '{' and (is_identifier(previous) or previous == '>')
            delimiters.append((token, initializer))
        elif token in (')', ']', '}'):
            if delimiters:
                delimiters.pop()
        elif (delimiters and delimiters[-1][0] == '{'
              and delimiters[-1][1]
              and is_identifier(token)):
            field = [value for value, _ in tokens[index:index + 4]]
            if len(field) == 4 and field[1:3] == [':', token] and field[3] in (',', '}'):
                lines.append(line)
    return lines


def suppressions(root: Path) -> tuple[int, list[str]]:
    sources = production_sources(root)
    offenders = [
        f'{path.relative_to(root)}:{line}'
        for path in sources
        for line in suppression_lines(path.read_text())
    ]
    return len(sources), offenders


def redundant_fields(root: Path) -> tuple[int, list[str]]:
    sources = production_sources(root)
    offenders = [
        f'{path.relative_to(root)}:{line}'
        for path in sources
        for line in redundant_field_lines(path.read_text())
    ]
    return len(sources), offenders


class ClippySuppressions(unittest.TestCase):
    def test_production_sources_have_no_lint_suppressions(self):
        population, offenders = suppressions(ROOT)
        self.assertGreater(population, 0)
        self.assertEqual(offenders, [])

    def test_guard_catches_allow_expect_and_cfg_attr_across_lines(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'crates/sample/src/lib.rs'
            source.parent.mkdir(parents=True)
            source.write_text(
                '#[allow(clippy::large_enum_variant)]\n'
                '#[expect(\n    dead_code,\n    clippy::too_many_arguments\n)]\n'
                '#[cfg_attr(target_os = "linux", expect(clippy::useless_conversion))]\n'
                '#[allow(dead_code)]\n'
                '#[expect(unused_variables)]\n'
                '#![allow(unused_imports)]\n'
            )
            population, offenders = suppressions(root)
        self.assertEqual(population, 1)
        self.assertEqual(offenders, [
            'crates/sample/src/lib.rs:1',
            'crates/sample/src/lib.rs:2',
            'crates/sample/src/lib.rs:6',
            'crates/sample/src/lib.rs:7',
            'crates/sample/src/lib.rs:8',
            'crates/sample/src/lib.rs:9',
        ])

    def test_inner_attribute_is_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'crates/sample/src/lib.rs'
            source.parent.mkdir(parents=True)
            source.write_text('#![allow(dead_code)]\n')
            population, offenders = suppressions(root)
        self.assertEqual(population, 1)
        self.assertEqual(offenders, ['crates/sample/src/lib.rs:1'])

    def test_comment_separated_attribute_tokens_are_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'crates/sample/src/lib.rs'
            source.parent.mkdir(parents=True)
            source.write_text(
                '#[allow /* gap */ (clippy::large_enum_variant)]\n'
                '#![cfg_attr(test, expect /* gap */ (dead_code))]\n'
            )
            population, offenders = suppressions(root)
        self.assertEqual(population, 1)
        self.assertEqual(offenders, [
            'crates/sample/src/lib.rs:1',
            'crates/sample/src/lib.rs:2',
        ])

    def test_attribute_text_in_comments_and_strings_is_ignored(self):
        source = (
            '// #[allow(dead_code)]\n'
            'const TEXT: &str = r##"#[expect(dead_code)]"##;\n'
            '/* #[allow(dead_code)] */\n'
        )
        self.assertGreater(len(rust_tokens(source)), 0)
        self.assertEqual(suppression_lines(source), [])

    def test_guard_rejects_empty_source_population(self):
        with tempfile.TemporaryDirectory() as directory:
            population, offenders = suppressions(Path(directory))
        self.assertEqual(population, 0)
        self.assertEqual(offenders, [])

    def test_production_sources_have_no_redundant_field_names(self):
        population, offenders = redundant_fields(ROOT)
        self.assertGreater(population, 0)
        self.assertEqual(offenders, [])

    def test_inline_redundant_field_name_is_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'crates/sample/src/lib.rs'
            source.parent.mkdir(parents=True)
            source.write_text('let record = Record { value: value };\n')
            population, offenders = redundant_fields(root)
        self.assertEqual(population, 1)
        self.assertEqual(offenders, ['crates/sample/src/lib.rs:1'])

    def test_struct_literal_in_expression_macro_is_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'crates/agents/src/microvm/backend.rs'
            source.parent.mkdir(parents=True)
            source.write_text(
                'let devices = vec![\n'
                '    Device::Share { host_path: host_path, guest_tag: SHARE_TAG },\n'
                '];\n'
                'let other = make_record!(Device::Share { host_path: host_path });\n'
            )
            population, offenders = redundant_fields(root)
        self.assertEqual(population, 1)
        self.assertEqual(offenders, [
            'crates/agents/src/microvm/backend.rs:2',
            'crates/agents/src/microvm/backend.rs:4',
        ])

    def test_brace_character_literal_does_not_close_struct_initializer(self):
        source = "let record = Foo { brace: '}', value: value };"
        self.assertGreater(len(rust_tokens(source)), 0)
        self.assertEqual(redundant_field_lines(source), [1])

    def test_raw_identifiers_are_single_tokens_and_redundant_fields_are_rejected(self):
        source = 'let record = r#type { r#type: r#type };'
        tokens = rust_tokens(source)
        self.assertGreater(len(tokens), 0)
        self.assertEqual([token for token, _ in tokens].count('r#type'), 3)
        self.assertEqual(redundant_field_lines(source), [1])

    def test_rust_syntax_forms_preserve_redundant_field_detection(self):
        fixtures = {
            'raw string': 'let record = Foo { text: r#"}"#, value: value };',
            'raw byte string': 'let record = Foo { text: br#"}"#, value: value };',
            'byte string': 'let record = Foo { text: b"}", value: value };',
            'character literal': "let record = Foo { text: '}', value: value };",
            'byte character literal': "let record = Foo { text: b'}', value: value };",
            'escaped character literal': "let record = Foo { text: '\\u{7d}', value: value };",
            'lifetime': "let record = Foo::<'a> { value: value };",
            'nested generics': 'let record = Foo::<Vec<Vec<u8>>> { value: value };',
            'private field': 'let record = Foo { private: private };',
            'enum struct variant': 'let record = Kind::Named { value: value };',
            'type alias': 'type Alias = Foo; let record = Alias { value: value };',
            'cfg attribute': '#[cfg(feature = "sample")] let record = Foo { value: value };',
            'doc comment': '/// Foo { value: value }\nlet record = Foo { value: value };',
            'block comment': '/* Foo { value: value } */ let record = Foo { value: value };',
            'nested block comment': '/* /* } */ */ let record = Foo { value: value };',
        }
        self.assertGreater(len(fixtures), 0)
        for name, source in fixtures.items():
            with self.subTest(name=name):
                self.assertGreater(len(rust_tokens(source)), 0)
                self.assertEqual(redundant_field_lines(source), [source[:source.index('let record')].count('\n') + 1])

    def test_non_initializer_rust_forms_do_not_report_redundant_fields(self):
        fixtures = {
            'tuple struct': 'let record = Foo(value);',
            'unit struct': 'let record = Foo;',
            'enum tuple variant': 'let record = Kind::Tuple(value);',
            'enum unit variant': 'let record = Kind::Unit;',
            'macro token tree': 'make_record! { value: value }',
            'doc comment': '/// Foo { value: value }\nlet record = Foo;',
            'block comment': '/* Foo { value: value } */ let record = Foo;',
            'raw string': 'let text = r#"Foo { value: value }"#;',
            'cfg attribute': '#[cfg_attr(test, allow(dead_code))] let record = Foo;',
        }
        self.assertGreater(len(fixtures), 0)
        for name, source in fixtures.items():
            with self.subTest(name=name):
                self.assertGreater(len(rust_tokens(source)), 0)
                self.assertEqual(redundant_field_lines(source), [])

    def test_guard_catches_inline_redundant_field_names(self):
        source = 'let record = Record { value: value };'
        self.assertGreater(len(rust_tokens(source)), 0)
        self.assertEqual(redundant_field_lines(source), [1])

    def test_nested_field_before_redundant_field_is_rejected(self):
        source = 'let record = Record { first: Nested {}, value: value };\n'
        self.assertGreater(len(rust_tokens(source)), 0)
        self.assertEqual(redundant_field_lines(source), [1])

    def test_redundant_fields_in_strings_and_comments_are_ignored(self):
        source = (
            'let text = "Record { value: value }";\n'
            'let raw = r#"Record { value: value }"#;\n'
            '// Record { value: value }\n'
            '/* Record { value: value } */\n'
            'let record = Record { value: value };\n'
        )
        self.assertGreater(len(rust_tokens(source)), 0)
        self.assertEqual(redundant_field_lines(source), [5])

    def test_multiple_redundant_fields_have_exact_lines(self):
        source = (
            'let record = Record {\n'
            '    first: first,\n'
            '    nested: Nested { value: value },\n'
            '};\n'
        )
        self.assertGreater(len(rust_tokens(source)), 0)
        self.assertEqual(redundant_field_lines(source), [2, 3])

    def test_macro_arguments_scan_struct_initializers(self):
        source = (
            'impl ReadResult {\n'
            '    result_accessors!(into_range => Range: Range);\n'
            '    make_record!(Record { value: value });\n'
            '}\n'
            'let record = Record { value: value };\n'
        )
        self.assertGreater(len(rust_tokens(source)), 0)
        self.assertEqual(redundant_field_lines(source), [3, 5])

    def test_redundant_field_population_deduplicates_tauri_sources(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            crate = root / 'crates/sample/src/lib.rs'
            tauri = root / 'src-tauri/src/lib.rs'
            crate.parent.mkdir(parents=True)
            tauri.parent.mkdir(parents=True)
            crate.write_text('struct Record { value: usize }\n')
            tauri.write_text('let record = Record { value: value };\n')
            population, offenders = redundant_fields(root)
        self.assertEqual(population, 2)
        self.assertEqual(offenders, ['src-tauri/src/lib.rs:1'])


if __name__ == '__main__':
    unittest.main()
