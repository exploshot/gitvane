import importlib.util
import tempfile
import unittest
from pathlib import Path
from unittest import mock


MODULE_PATH = Path(__file__).resolve().parents[1] / 'repin.py'
SPEC = importlib.util.spec_from_file_location('repin', MODULE_PATH)
assert SPEC is not None
assert SPEC.loader is not None
repin = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(repin)


class RepinTests(unittest.TestCase):
    def test_rust_parser_reads_modules_and_cfg_without_counting_comments_or_strings(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'main.rs').write_text('''
#[path = "case.rs"]
mod case;
''')
            (root / 'case.rs').write_text('''
const TEXT: &str = "#[test] fn ghost() {}";
// #[test] fn also_ghost() {}
#[test]
fn first() {}
#[cfg(not(target_os = "macos"))]
#[tokio::test]
async fn second() {}
#[cfg(feature = "extra")]
#[test]
fn third() {}
#[cfg(target_os = "macos")]
#[test]
fn fourth() {}
''')
            self.assertEqual(repin.source_tests(root / 'main.rs', set()), ['case::first', 'case::second'])
            self.assertEqual(repin.source_tests(root / 'main.rs', {'extra'}), ['case::first', 'case::second', 'case::third'])

    def test_recomputed_empty_population_is_rejected(self):
        with mock.patch.object(repin, 'source_tests', return_value=[]), mock.patch.object(repin, 'dev_features', return_value=set()):
            with self.assertRaisesRegex(ValueError, 'empty population'):
                repin.populate(mock.Mock(CONSOLIDATED_TESTS={'sample': ('target', 1)}))
        with self.assertRaisesRegex(ValueError, 'empty digest population'):
            repin.digest(['commit_row_actions::only'], 'git-engine')

    def test_check_reports_drift_without_writing_and_repin_updates_it(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            pin = root / 'pin.py'
            pin.write_text('old')
            with mock.patch.object(repin, 'ROOT', root), mock.patch.object(repin, 'updated_files', return_value={pin: 'new'}):
                self.assertEqual(repin.main(['--check']), 1)
                self.assertEqual(pin.read_text(), 'old')
                self.assertEqual(repin.main([]), 0)
                self.assertEqual(pin.read_text(), 'new')
                self.assertEqual(repin.main(['--check']), 0)

    def test_assignment_repin_preserves_layout_and_updates_only_changed_value(self):
        source = "PIN = {\n    'a': ('target', 2),\n    'b': ('other', 3),\n}\n"
        expected = source.replace("('target', 2)", "('target', 4)")
        self.assertEqual(repin.replace_assignment(source, 'PIN', {'a': ('target', 4), 'b': ('other', 3)}), expected)
        self.assertEqual(repin.replace_assignment(source, 'PIN', {'a': ('target', 2), 'b': ('other', 3)}), source)

    def test_documented_count_updates_one_match(self):
        self.assertEqual(repin.docs_count('3 Pinia stores', r'(\d+) Pinia stores', 'Pinia stores', 4), '4 Pinia stores')
        with self.assertRaisesRegex(ValueError, 'expected one'):
            repin.docs_count('no store count', r'(\d+) Pinia stores', 'Pinia stores', 4)

    def test_current_tree_pins_and_documented_counts_match_source(self):
        spec = importlib.util.spec_from_file_location('lane_population', repin.LANE_PATH)
        lane = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(lane)
        for path, content in repin.updated_files(lane).items():
            self.assertEqual(path.read_text(), content)
