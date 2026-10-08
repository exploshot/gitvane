from pathlib import Path
import re
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
SUPPRESSION = re.compile(
    r'#\[\s*(?:(?:allow|expect)\s*\(|cfg_attr\s*\((?:(?!\)\s*\]).)*?\b(?:allow|expect)\s*\()'
    r'(?:(?!\)\s*\]).)*?\bclippy\s*::',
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


class ClippySuppressions(unittest.TestCase):
    def test_production_sources_have_no_clippy_suppressions(self):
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
            )
            population, offenders = suppressions(root)
        self.assertEqual(population, 1)
        self.assertEqual(offenders, [
            'crates/sample/src/lib.rs:1',
            'crates/sample/src/lib.rs:2',
            'crates/sample/src/lib.rs:6',
        ])

    def test_guard_rejects_empty_source_population(self):
        with tempfile.TemporaryDirectory() as directory:
            population, offenders = suppressions(Path(directory))
        self.assertEqual(population, 0)
        self.assertEqual(offenders, [])
