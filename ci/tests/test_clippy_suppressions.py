from pathlib import Path
import re
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
REDUNDANT_FIELD = re.compile(
    r'^\s*(?P<line_name>[A-Za-z_][A-Za-z_0-9]*)\s*:\s*'
    r'(?P=line_name)\s*,\s*$'
    r'|\{[^\n{}]*?\b(?P<inline_name>[A-Za-z_][A-Za-z_0-9]*)\s*:\s*'
    r'(?P=inline_name)\s*(?=[,}])',
    re.MULTILINE,
)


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
        f'{path.relative_to(root)}:{text.count(chr(10), 0, match.start()) + 1}'
        for path in sources
        for text in [path.read_text()]
        for match in REDUNDANT_FIELD.finditer(text)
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
            )
            population, offenders = suppressions(root)
        self.assertEqual(population, 1)
        self.assertEqual(offenders, [
            'crates/sample/src/lib.rs:1',
            'crates/sample/src/lib.rs:2',
            'crates/sample/src/lib.rs:6',
            'crates/sample/src/lib.rs:7',
            'crates/sample/src/lib.rs:8',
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
