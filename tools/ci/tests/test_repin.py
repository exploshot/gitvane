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
    def test_raw_strings_do_not_hide_following_tests(self):
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / 'tests.rs'
            source.write_text('''
#[test]
fn before() {}
const SCRIPT: &str = r#"{"lint":"node -e 'a;b'", "fake":"#[test] fn ghost() {}"}"#;
const NESTED: &str = r##"a"#; #[test] fn hidden() {}"##;
#[tokio::test]
async fn after() {}
''')
            self.assertEqual(repin.source_tests(source), ['before', 'after'])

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

    def test_cfg_attr_enables_test_only_when_its_condition_matches(self):
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / 'tests.rs'
            source.write_text('''
#[cfg_attr(feature = "extra", test)]
fn conditional() {}
#[cfg_attr(feature = "extra", cfg(windows), test)]
fn disabled_by_expanded_cfg() {}
#[cfg_attr(feature = "extra", cfg_attr(test, tokio::test))]
async fn nested() {}
''')
            self.assertEqual(repin.source_tests(source, set()), [])
            self.assertEqual(repin.source_tests(source, {'extra'}), ['conditional', 'nested'])

    def test_target_triple_selects_env_arch_and_whole_file_cfg(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            gated = root / 'gated.rs'
            gated.write_text('''
#![cfg(all(target_os = "linux", target_env = "musl", any(target_arch = "aarch64", target_arch = "x86_64")))]
#[test]
fn only_on_musl() {}
''')
            nested = root / 'nested.rs'
            nested.write_text('''
#[test]
fn always() {}
#[cfg(any(all(target_os = "linux", target_env = "musl"), all(target_os = "macos", target_arch = "aarch64")))]
mod supported {
    #[test]
    fn inner() {}
}
#[cfg(unix)]
#[test]
fn unix_only() {}
''')
            expectations = {
                'x86_64-unknown-linux-musl': (['only_on_musl'], ['always', 'supported::inner', 'unix_only']),
                'aarch64-unknown-linux-musl': (['only_on_musl'], ['always', 'supported::inner', 'unix_only']),
                'x86_64-unknown-linux-gnu': ([], ['always', 'unix_only']),
                'aarch64-apple-darwin': ([], ['always', 'supported::inner', 'unix_only']),
            }
            self.assertEqual(len(expectations), 4)
            for triple, (gated_names, nested_names) in expectations.items():
                with self.subTest(triple=triple):
                    self.assertEqual(repin.target_tests(gated, triple), gated_names)
                    self.assertEqual(repin.target_tests(nested, triple), nested_names)
            self.assertEqual(repin.platform, repin.DEFAULT_PLATFORM)

    def test_unsupported_target_triple_is_refused(self):
        with self.assertRaises(ValueError):
            repin.triple_platform('wasm32-unknown-unknown')

    def test_recomputed_empty_population_is_rejected(self):
        with mock.patch.object(repin, 'source_tests', return_value=[]), mock.patch.object(repin, 'dev_features', return_value=set()):
            with self.assertRaisesRegex(ValueError, 'empty population'):
                lane = mock.Mock(CONSOLIDATED_TESTS={'sample': ('target', 1)})
                repin.populate(lane, repin.run_names(lane))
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

    def test_aarch64_agent_pins_follow_the_agents_source(self):
        with tempfile.TemporaryDirectory() as directory:
            main = Path(directory) / 'main.rs'
            main.write_text('#[test]\nfn first() {}\n')
            pins = "AARCH64_LINUX_AGENT_TEST_COUNT = 0\nAARCH64_LINUX_AGENT_NAME_DIGEST = ''\n"
            first = repin.aarch64_agent_pins(pins, repin.aarch64_names(main, set()))
            self.assertEqual(repin.assignment_value(first, 'AARCH64_LINUX_AGENT_TEST_COUNT'), 1)
            self.assertEqual(repin.assignment_value(first, 'AARCH64_LINUX_AGENT_NAME_DIGEST'),
                             repin.digest(['first'], 'agents'))
            main.write_text('#[test]\nfn first() {}\n#[test]\nfn second() {}\n')
            second = repin.aarch64_agent_pins(first, repin.aarch64_names(main, set()))
            self.assertEqual(repin.assignment_value(second, 'AARCH64_LINUX_AGENT_TEST_COUNT'), 2)
            self.assertEqual(repin.assignment_value(second, 'AARCH64_LINUX_AGENT_NAME_DIGEST'),
                             repin.digest(['first', 'second'], 'agents'))
            self.assertNotEqual(first, second)
            main.write_text('')
            with self.assertRaisesRegex(ValueError, 'empty aarch64 linux population'):
                repin.aarch64_names(main, set())

    def test_current_tree_pins_match_source(self):
        spec = importlib.util.spec_from_file_location('lane_population', repin.LANE_PATH)
        lane = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(lane)
        for path, content in repin.updated_files(lane).items():
            self.assertEqual(path.read_text(), content)
