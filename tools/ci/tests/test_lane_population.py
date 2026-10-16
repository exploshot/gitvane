import importlib.util
import tempfile
import unittest
from pathlib import Path
from unittest import mock


MODULE_PATH = Path(__file__).resolve().parents[1] / 'lane_population.py'
SPEC = importlib.util.spec_from_file_location('lane_population', MODULE_PATH)
assert SPEC is not None
assert SPEC.loader is not None
module = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(module)
MIN_LIVE_OUTCOME_PRODUCERS = 9


class LanePopulationTests(unittest.TestCase):
    def test_gated_declaration_names_share_repin_parser(self):
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / 'tests.rs'
            source.write_text('''
#[cfg_attr(feature = "extra", test)]
pub(crate) fn conditional() {}
#[test]
fn unconditional() {}
''')
            self.assertEqual(module.declared_test_names(source, set()), ['unconditional'])
            self.assertEqual(module.declared_test_names(source, {'extra'}), ['conditional', 'unconditional'])

    def test_gated_accepts_conditional_visible_test_declaration(self):
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / 'tests.rs'
            source.write_text('''
#[cfg_attr(test, test)]
pub(crate) fn conditional() {}
''')
            with mock.patch.object(module, 'clippy_compiler_artifact_paths', return_value=[str(source)]):
                module.gated(source, [])

    def test_gitvane_cli_inventory_descends_nested_test_modules(self):
        spec = importlib.util.spec_from_file_location('repin_for_nested_cli_inventory', MODULE_PATH.with_name('repin.py'))
        self.assertIsNotNone(spec)
        self.assertIsNotNone(spec.loader)
        repin = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(repin)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'main.rs').write_text('#[path = "child.rs"] mod child;')
            (root / 'child.rs').write_text('mod nested { #[test] fn counted() {} }')
            self.assertEqual(repin.source_tests(root / 'main.rs'), ['child::nested::counted'])

    def test_artifact_chunk_comes_from_the_hashed_buffer(self):
        source = (Path(__file__).resolve().parents[3]
                  / 'crates/store/src/sql/agent_history.rs').read_text()
        reader = source.split('pub async fn read_agent_artifact_chunk(', 1)[1].split(
            'pub async fn sweep_agent_retention(', 1)[0]
        self.assertIn('let actual = digest_hex(&verified);', reader)
        self.assertIn('let bytes = verified[start..end].to_vec();', reader)
        self.assertNotIn('SeekFrom::Start', reader)

    def test_artifact_staging_suffix_uses_the_shared_constant(self):
        source = (Path(__file__).resolve().parents[3]
                  / 'crates/store/src/sql/agent_history.rs').read_text()
        writer = source.split('pub async fn write_agent_artifact(', 1)[1].split(
            'pub async fn read_agent_artifact_chunk(', 1)[0]
        self.assertIn('format!("{id}{STAGING_SUFFIX}")', writer)

    def test_live_flow_outcomes_use_execution_constants(self):
        repin_path = MODULE_PATH.with_name('repin.py')
        spec = importlib.util.spec_from_file_location('repin_for_flow_outcomes', repin_path)
        self.assertIsNotNone(spec)
        self.assertIsNotNone(spec.loader)
        repin = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(repin)
        root = Path(__file__).resolve().parents[3]
        execution = repin.tokens((root / 'crates/workspace-runtime/src/flow_execution.rs').read_text())
        live = repin.tokens((root / 'crates/workspace-runtime/src/flow_live.rs').read_text())
        graph = repin.tokens((root / 'crates/workspace-runtime/src/flows.rs').read_text())
        names = {
            'OUTCOME_COMPLETED', 'OUTCOME_ACCEPTED', 'OUTCOME_CHANGES_NEEDED',
            'OUTCOME_PASSED', 'OUTCOME_FAILED',
        }
        definitions = {
            execution[index + 1]: execution[index + 6]
            for index in range(len(execution) - 6)
            if execution[index] == 'const' and execution[index + 1] in names
            and execution[index + 2:index + 6] == [':', '&', 'str', '=']
        }
        producers = [
            index for index in range(len(live) - 5)
            if live[index:index + 5] == ['FlowNodeResult', ':', ':', 'new', '(']
        ]
        producers += [
            index for index in range(len(live) - 4)
            if live[index:index + 4] == ['result', '.', 'outcome', '=']
        ]
        self.assertGreater(len(definitions), 0)
        self.assertEqual(set(definitions), names)
        self.assertGreater(len(graph), 0)
        self.assertGreater(len(producers), 0)
        self.assertGreaterEqual(len(producers), MIN_LIVE_OUTCOME_PRODUCERS)
        for name, literal in definitions.items():
            self.assertIn(name, live)
            self.assertNotIn(literal, live)
            self.assertIn(name, graph)
            self.assertNotIn(literal, graph)
