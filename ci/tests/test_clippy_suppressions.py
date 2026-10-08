from pathlib import Path
import re
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
SUPPRESSION = re.compile(
    r'#!?\[\s*(?:(?:allow|expect)\s*\(|cfg_attr\s*\((?:(?!\)\s*\]).)*?\b(?:allow|expect)\s*\()'
    r'(?:(?!\)\s*\]).)*?\b[A-Za-z_][A-Za-z_0-9]*(?:\s*::\s*[A-Za-z_][A-Za-z_0-9]*)?',
    re.DOTALL,
)


def production_sources(root: Path) -> list[Path]:
    crates = sorted({
        source
        for directory in (root / 'crates').rglob('src')
        if directory.is_dir()
        for source in directory.rglob('*.rs')
    })
    tauri = sorted((root / 'src-tauri/src').rglob('*.rs'))
    return crates + tauri


def suppressions(root: Path) -> tuple[int, list[str]]:
    sources = production_sources(root)
    offenders = [
        f'{path.relative_to(root)}:{text.count(chr(10), 0, match.start()) + 1}'
        for path in sources
        for text in [path.read_text()]
        for match in SUPPRESSION.finditer(text)
    ]
    return len(sources), offenders


def redundant_fields(root: Path) -> tuple[int, list[str]]:
    sources = production_sources(root) + sorted((root / 'src-tauri/src').rglob('*.rs'))
    redundant = re.compile(
        r'^\s*(?P<line_name>[A-Za-z_][A-Za-z_0-9]*)\s*:\s*'
        r'(?P=line_name)\s*,\s*$'
        r'|\{[^\n{}]*?\b(?P<inline_name>[A-Za-z_][A-Za-z_0-9]*)\s*:\s*'
        r'(?P=inline_name)\s*(?=[,}])',
        re.MULTILINE,
    )
    offenders = [
        f'{path.relative_to(root)}:{text.count(chr(10), 0, match.start()) + 1}'
        for path in sources
        for text in [path.read_text()]
        for match in redundant.finditer(text)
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

    def test_guard_rejects_empty_source_population(self):
        with tempfile.TemporaryDirectory() as directory:
            population, offenders = suppressions(Path(directory))
        self.assertEqual(population, 0)
        self.assertEqual(offenders, [])

    def test_production_sources_have_no_redundant_field_names(self):
        population, offenders = redundant_fields(ROOT)
        self.assertGreater(population, 0)
        self.assertEqual(offenders, [])

    def test_guard_catches_inline_redundant_field_names(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'crates/sample/src/lib.rs'
            source.parent.mkdir(parents=True)
            source.write_text('let record = Record { value: value };\n')
            population, offenders = redundant_fields(root)
        self.assertGreater(population, 0)
        self.assertEqual(offenders, ['crates/sample/src/lib.rs:1'])
