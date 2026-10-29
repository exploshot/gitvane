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
    def test_repin_adds_review_test_targets_and_digest_slots(self):
        source = "ADDITIONAL_TESTS = (\n    ('existing', 'target', 1),\n)\nEXPECTED_NAME_DIGESTS = {\n    'existing/target': 'digest',\n}\n"
        updated = repin.add_missing_additional_targets(source)
        targets = repin.assignment_value(updated, 'ADDITIONAL_TESTS')
        digests = repin.assignment_value(updated, 'EXPECTED_NAME_DIGESTS')
        self.assertGreater(len(repin.REQUIRED_ADDITIONAL_TARGETS), 0)
        self.assertEqual(len(targets), 1 + len(repin.REQUIRED_ADDITIONAL_TARGETS))
        self.assertEqual(len(digests), len(targets))
        for package, target in repin.REQUIRED_ADDITIONAL_TARGETS:
            self.assertIn((package, target, 0), targets)
            self.assertIn(f'{package}/{target}', digests)
        self.assertEqual(repin.add_missing_additional_targets(updated), updated)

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

    def test_debug_assertions_tests_count_in_the_debug_test_profile(self):
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / 'tests.rs'
            source.write_text('''
#[cfg(debug_assertions)]
#[test]
fn debug_only() {}
#[cfg(not(debug_assertions))]
#[test]
fn release_only() {}
''')
            self.assertEqual(repin.source_tests(source, set()), ['debug_only'])

    def test_test_function_visibility_is_parsed_before_fn(self):
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / 'tests.rs'
            source.write_text('''
#[test]
pub(crate) fn crate_visible() {}
#[tokio::test]
pub(in crate) async fn scoped_visible() {}
#[test]
pub fn public() {}
''')
            self.assertEqual(repin.source_tests(source), ['crate_visible', 'scoped_visible', 'public'])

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

    def test_preview_platform_pins_cover_linux_and_macos_inventories(self):
        source = repin.LANE_PATH.read_text()
        targets = {
            'ngg': (repin.ROOT / 'src-tauri', repin.ROOT / 'src-tauri/tests/ngg/main.rs'),
            'workspace-runtime': (repin.ROOT / 'crates/workspace-runtime', repin.ROOT / 'crates/workspace-runtime/tests/workspace-runtime/main.rs'),
        }
        self.assertEqual(len(targets), 2)
        for package, (crate, target) in targets.items():
            with self.subTest(package=package):
                features = repin.dev_features(crate)
                linux = repin.target_tests(target, 'x86_64-unknown-linux-gnu', features)
                macos = repin.target_tests(target, 'aarch64-apple-darwin', features)
                self.assertGreater(len(linux), 0)
                self.assertGreater(len(macos), 0)
                self.assertNotEqual(linux, macos)
                self.assertEqual(repin.assignment_value(source, 'CONSOLIDATED_TESTS')[package][1], len(linux))
                self.assertEqual(repin.assignment_value(source, 'MACOS_CONSOLIDATED_TESTS')[package], len(macos))
                added = repin.assignment_value(source, 'ADDED_TEST_NAMES').get(package, ())
                self.assertEqual(repin.assignment_value(source, 'EXPECTED_NAME_DIGESTS')[package], repin.digest(linux, package, added))
                self.assertEqual(repin.assignment_value(source, 'MACOS_NAME_DIGESTS')[package], repin.digest(macos, package, added))

    def test_unsupported_target_triple_is_refused(self):
        with self.assertRaises(ValueError):
            repin.triple_platform('wasm32-unknown-unknown')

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

    def test_repin_collapses_duplicate_integrated_pins_before_updating(self):
        source = (
            "CONSOLIDATED_TESTS = {\n"
            "    'store': ('store_integration', 4),\n"
            "    'cli': ('cli_integration', 2),\n"
            "    'store': ('store_integration', 5),\n"
            "}\n"
            "FEATURE_TESTS = ('workspace-runtime', 'runtime_integration', 'feature', 3)\n"
            "FEATURE_TESTS = ('workspace-runtime', 'runtime_integration', 'feature', 4)\n"
        )
        normalized = repin.normalize_pin_assignments(source)
        self.assertEqual(normalized.count("    'store':"), 1)
        self.assertEqual(normalized.count('FEATURE_TESTS ='), 1)
        self.assertEqual(repin.assignment_value(normalized, 'CONSOLIDATED_TESTS')['store'][1], 5)
        self.assertEqual(repin.assignment_value(normalized, 'FEATURE_TESTS')[-1], 4)

    def test_documented_count_updates_one_match(self):
        source = '`GcAgentsView`, `GcSettingsView`) over ~190 components and 3 Pinia stores.\n'
        pattern = repin.DOC_COUNT_PATTERNS['Pinia stores']
        self.assertEqual(repin.docs_count(source, pattern, 'Pinia stores', 4), source.replace('3 Pinia', '4 Pinia'))
        with self.assertRaisesRegex(ValueError, 'expected one'):
            repin.docs_count('no store count', pattern, 'Pinia stores', 4)

    def test_documented_counts_refuse_unrelated_examples_when_targets_change(self):
        cases = (
            ('typed IPC commands', '| `src-tauri/` | shell with changed wording | future |'),
            ('Diesel migrations', '| `store/` — Diesel/SQLite | changed wording | future |'),
            ('Pinia stores', '`GcAgentsView`, `GcSettingsView`) over ~190 components with a changed count.'),
        )
        for label, target in cases:
            with self.subTest(label=label):
                example = f'Example: 2 {label}\n'
                with self.assertRaisesRegex(ValueError, 'expected one documented count'):
                    repin.docs_count(f'{target}\n{example}', repin.DOC_COUNT_PATTERNS[label], label, 4)

    def test_aarch64_agent_pins_follow_the_agents_source(self):
        with tempfile.TemporaryDirectory() as directory:
            main = Path(directory) / 'main.rs'
            main.write_text('#[test]\nfn first() {}\n')
            pins = "AARCH64_LINUX_AGENT_TEST_COUNT = 0\nAARCH64_LINUX_AGENT_NAME_DIGEST = ''\n"
            first = repin.aarch64_agent_pins(pins, main)
            self.assertEqual(repin.assignment_value(first, 'AARCH64_LINUX_AGENT_TEST_COUNT'), 1)
            self.assertEqual(repin.assignment_value(first, 'AARCH64_LINUX_AGENT_NAME_DIGEST'),
                             repin.digest(['first'], 'agents'))
            main.write_text('#[test]\nfn first() {}\n#[test]\nfn second() {}\n')
            second = repin.aarch64_agent_pins(first, main)
            self.assertEqual(repin.assignment_value(second, 'AARCH64_LINUX_AGENT_TEST_COUNT'), 2)
            self.assertEqual(repin.assignment_value(second, 'AARCH64_LINUX_AGENT_NAME_DIGEST'),
                             repin.digest(['first', 'second'], 'agents'))
            self.assertNotEqual(first, second)
            main.write_text('')
            with self.assertRaisesRegex(ValueError, 'empty population'):
                repin.aarch64_agent_pins(second, main)

    def test_updated_files_include_the_lane_population_test_pins(self):
        spec = importlib.util.spec_from_file_location('lane_population', repin.LANE_PATH)
        lane = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(lane)
        self.assertIn(repin.LANE_TEST_PATH, repin.updated_files(lane))

    def test_current_tree_pins_and_documented_counts_match_source(self):
        spec = importlib.util.spec_from_file_location('lane_population', repin.LANE_PATH)
        lane = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(lane)
        for path, content in repin.updated_files(lane).items():
            self.assertEqual(path.read_text(), content)
