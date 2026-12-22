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


if __name__ == '__main__':
    unittest.main()
