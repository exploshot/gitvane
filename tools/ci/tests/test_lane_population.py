import ast
import importlib.util
import hashlib
import io
import json
import re
import tempfile
import tomllib
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest import mock


MODULE_PATH = Path(__file__).resolve().parents[1] / 'lane_population.py'
SPEC = importlib.util.spec_from_file_location('lane_population', MODULE_PATH)
assert SPEC is not None
assert SPEC.loader is not None
module = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(module)
MIN_WORKSPACE_RUNTIME_TESTS = 500
EXPECTED_LIVE_OUTCOME_PRODUCERS = 9
AARCH64_LINUX_AGENT_TEST_COUNT = 601
AARCH64_LINUX_AGENT_NAME_DIGEST = '99d29232b1d86410172800536470a5dc361f27784a82c22c98d5fa7182f4ce63'


def has_elapsed_upper_bound(body, parser):
    instants = set()
    durations = set()

    def instant_expression(expression):
        return (any(expression[index:index + 6] ==
                    ['Instant', ':', ':', 'now', '(', ')']
                    for index in range(len(expression) - 5))
                or bool(instants.intersection(expression)))

    def duration_expression(expression):
        if (any(expression[index:index + 4] == ['.', 'elapsed', '(', ')']
                for index in range(len(expression) - 3))
                or durations.intersection(expression)):
            return True
        return any(instant_expression(expression[:index])
                   and instant_expression(expression[index + 1:])
                   for index, token in enumerate(expression) if token == '-')

    def assertion_has_upper_bound(assertion):
        arguments = parser.attribute_arguments(assertion)
        if not arguments:
            return False
        expression = arguments[0]
        boundaries = [0]
        boundaries.extend(offset + 2 for offset in range(len(expression) - 1)
                          if expression[offset:offset + 2] in (['&', '&'], ['|', '|']))
        boundaries.append(len(expression))
        for offset, operator in enumerate(expression):
            if operator not in ('<', '>'):
                continue
            start = max(boundary for boundary in boundaries if boundary <= offset)
            end = min(boundary for boundary in boundaries if boundary > offset)
            side = (expression[start:offset] if operator == '<'
                    else expression[offset + 1:end])
            if duration_expression(side):
                return True
        return False

    position = 0
    while position < len(body):
        if body[position] == 'let':
            binding = position + 1 + (body[position + 1:position + 2] == ['mut'])
            end = binding + 1
            while end < len(body) and body[end] != ';':
                if body[end] in ('(', '[', '{'):
                    closing = {'(': ')', '[': ']', '{': '}'}[body[end]]
                    _, end = parser.balanced(body, end, body[end], closing)
                else:
                    end += 1
            if (body[binding].isidentifier() and '=' in body[binding + 1:end]):
                assignment = body.index('=', binding + 1, end)
                expression = body[assignment + 1:end]
                name = body[binding]
                instants.discard(name)
                durations.discard(name)
                if duration_expression(expression):
                    durations.add(name)
                elif instant_expression(expression):
                    instants.add(name)
            position += 1
            continue
        if body[position:position + 3] == ['assert', '!', '(']:
            assertion, position = parser.balanced(body, position + 2, '(', ')')
            if assertion_has_upper_bound(assertion):
                return True
            continue
        position += 1
    return False


def elapsed_budget_names(source, parser, features):
    names = set()
    items = parser.tokens(source)
    if not {'elapsed', 'Instant'}.intersection(items):
        return names

    def visit(items):
        index = 0
        while index < len(items):
            if items[index:index + 3] == ['#', '!', '[']:
                attribute, index = parser.balanced(items, index + 2, '[', ']')
                if not parser.enabled([attribute], features):
                    return
                continue
            attributes, start = parser.attributes(items, index)
            attributes = parser.effective_attributes(attributes, features)
            if not parser.enabled(attributes, features):
                index = parser.skip_item(items, start)
                continue
            cursor = start
            if items[cursor:cursor + 1] == ['pub']:
                cursor += 1
                if items[cursor:cursor + 1] == ['(']:
                    _, cursor = parser.balanced(items, cursor, '(', ')')
            while items[cursor:cursor + 1] in (['async'], ['unsafe'], ['const']):
                cursor += 1
            if items[cursor:cursor + 1] == ['mod'] and items[cursor + 2:cursor + 3] == ['{']:
                nested, index = parser.balanced(items, cursor + 2, '{', '}')
                visit(nested)
                continue
            if items[cursor:cursor + 1] == ['fn'] and parser.test_attribute(attributes):
                name = items[cursor + 1]
                while cursor < len(items) and items[cursor] != '{':
                    cursor += 1
                if cursor == len(items):
                    raise ValueError(f'{name}: missing test body')
                body, index = parser.balanced(items, cursor, '{', '}')
                if has_elapsed_upper_bound(body, parser):
                    names.add(name)
                continue
            index = parser.skip_item(items, start)

    visit(items)
    return names


def repin_module():
    path = MODULE_PATH.parent / 'repin.py'
    spec = importlib.util.spec_from_file_location('repin', path)
    loaded = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loaded)
    return loaded


def additional_count(package, target):
    matches = [count for owner, name, count in module.ADDITIONAL_TESTS if owner == package and name == target]
    if len(matches) != 1:
        raise ValueError(f'{package}/{target}: expected one pin')
    return matches[0]


class LanePopulationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.repin = repin_module()
        cls.names_by_key = cls.repin.run_names(module)

    def assert_elapsed_budget(self, body, expected):
        source = f'#[test] fn budget() {{ {body} }}'
        names = elapsed_budget_names(source, module.source_parser(), set())
        self.assertEqual(names, {'budget'} if expected else set())

    def test_elapsed_budget_parser_follows_typed_duration_binding(self):
        self.assert_elapsed_budget(
            'let start = Instant::now(); let elapsed: Duration = start.elapsed(); '
            'assert!(elapsed < LIMIT);', True)

    def test_elapsed_budget_parser_follows_inferred_duration_binding(self):
        self.assert_elapsed_budget(
            'let start = Instant::now(); let elapsed = start.elapsed(); '
            'assert!(elapsed < LIMIT);', True)

    def test_elapsed_budget_parser_finds_inline_elapsed_comparison(self):
        self.assert_elapsed_budget(
            'let start = Instant::now(); assert!(start.elapsed() < LIMIT);', True)

    def test_elapsed_budget_parser_follows_duration_as_millis(self):
        self.assert_elapsed_budget(
            'let start = Instant::now(); let x: Duration = start.elapsed(); '
            'assert!(x.as_millis() < N);', True)

    def test_elapsed_budget_parser_follows_instant_difference(self):
        self.assert_elapsed_budget(
            'let start: Instant = Instant::now(); let end = Instant::now(); '
            'let elapsed: Duration = end - start; assert!(elapsed < LIMIT);', True)
        self.assert_elapsed_budget(
            'let start = Instant::now(); '
            'assert!(Instant::now() - start < LIMIT);', True)

    def test_elapsed_budget_parser_ignores_unrelated_and_lower_bounds(self):
        self.assert_elapsed_budget(
            'let start = Instant::now(); let elapsed: Duration = start.elapsed(); '
            'assert!(count < LIMIT); assert!(elapsed > MINIMUM);', False)

    def test_elapsed_budget_parser_handles_aliases_and_cfg(self):
        source = '''
#[test]
fn direct() { let start = Instant::now(); assert!(start.elapsed() < Duration::from_secs(1)); }
#[test]
fn alias() { let start = Instant::now(); let elapsed = start.elapsed(); assert!(elapsed <= LIMIT); }
#[test]
fn nested_assert() { let start = Instant::now(); let _value = { assert!(start.elapsed() < LIMIT); 1 }; }
#[test]
fn lower() { let start = Instant::now(); assert!(start.elapsed() > Duration::ZERO); }
#[test]
fn lower_with_condition() { let start = Instant::now(); assert!(start.elapsed() > Duration::ZERO && 1 < 2); }
#[test]
fn text_only() { let text = "assert!(start.elapsed() < LIMIT)"; assert!(!text.is_empty()); }
#[cfg(target_os = "macos")]
mod mac { #[test] fn disabled() { let start = Instant::now(); assert!(start.elapsed() < LIMIT); } }
'''
        self.assertEqual(elapsed_budget_names(source, module.source_parser(), set()),
                         {'direct', 'alias', 'nested_assert'})

    def test_serial_budget_pins_cover_elapsed_upper_bounds(self):
        root = MODULE_PATH.parents[2]
        parser = module.source_parser()
        found = []
        sources = sorted((root / 'crates').rglob('*.rs'))
        packages = {}
        features = {}
        for source in sources:
            crate = next(parent for parent in source.parents
                         if (parent / 'Cargo.toml').is_file())
            if crate not in packages:
                packages[crate] = tomllib.loads((crate / 'Cargo.toml').read_text())['package']['name']
                features[crate] = parser.dev_features(crate)
            for name in elapsed_budget_names(source.read_text(), parser,
                                             features[crate]):
                found.append((packages[crate], name))
        pinned = {(key, name)
                  for key, names in module.SERIAL_BUDGET_TESTS.items()
                  for name in names}
        ignored = {(key, name)
                   for key, names in module.EXPECTED_IGNORED_TESTS.items()
                   for name in names}
        self.assertGreater(len(pinned), 0)
        self.assertGreater(len(ignored), 0)
        self.assertEqual(pinned & ignored, set())
        pinned = {(key.split('/')[0], name.rsplit('::', 1)[-1])
                  for key, name in pinned}
        ignored = {(key.split('/')[0], name.rsplit('::', 1)[-1])
                   for key, name in ignored}
        self.assertGreater(len(found), 0)
        self.assertEqual(len(found), len(set(found)))
        self.assertEqual(set(found) - ignored - pinned, set())

    def test_repin_check_fails_on_a_stale_aarch64_lane_pin(self):
        repin = self.repin
        source = MODULE_PATH.read_text()
        stale = re.sub(r"(AARCH64_LINUX_CONSOLIDATED_TESTS = \{[^}]*?: )\d+",
                       r"\g<1>1", source)
        self.assertNotEqual(stale, source)
        with tempfile.TemporaryDirectory() as directory:
            lane_copy = Path(directory) / 'lane_population.py'
            lane_copy.write_text(stale)
            with mock.patch.object(repin, 'LANE_PATH', lane_copy), \
                    mock.patch.object(repin, 'run_names', return_value=self.names_by_key):
                updated = repin.updated_files(module)[lane_copy]
        self.assertNotEqual(updated, stale)
        self.assertEqual(
            repin.assignment_value(updated, 'AARCH64_LINUX_CONSOLIDATED_TESTS'),
            module.AARCH64_LINUX_CONSOLIDATED_TESTS)

    def test_repin_check_fails_on_a_stale_aarch64_lane_digest(self):
        repin = self.repin
        source = MODULE_PATH.read_text()
        stale = re.sub(r"(AARCH64_LINUX_NAME_DIGESTS = \{[^}]*?: ')[0-9a-f]+",
                       r"\g<1>" + '0' * 64, source)
        self.assertNotEqual(stale, source)
        with tempfile.TemporaryDirectory() as directory:
            lane_copy = Path(directory) / 'lane_population.py'
            lane_copy.write_text(stale)
            with mock.patch.object(repin, 'LANE_PATH', lane_copy), \
                    mock.patch.object(repin, 'run_names', return_value=self.names_by_key):
                updated = repin.updated_files(module)[lane_copy]
        self.assertNotEqual(updated, stale)
        self.assertEqual(
            repin.assignment_value(updated, 'AARCH64_LINUX_NAME_DIGESTS'),
            module.AARCH64_LINUX_NAME_DIGESTS)

    def test_workspace_runtime_pins_match_repin_population(self):
        consolidated, _, _, feature, macos_feature, digests, macos_digests, _, _, _, _ = self.repin.populate(module, self.names_by_key)
        self.assertGreater(consolidated['workspace-runtime'][1], 0)
        self.assertGreater(feature[3], 0)
        self.assertGreater(macos_feature[('workspace-runtime', 'lease-test-support')], 0)
        self.assertEqual(module.CONSOLIDATED_TESTS['workspace-runtime'], consolidated['workspace-runtime'])
        self.assertEqual(module.FEATURE_TESTS, feature)
        self.assertEqual(module.MACOS_FEATURE_TESTS, macos_feature)
        self.assertEqual(module.EXPECTED_NAME_DIGESTS['workspace-runtime'], digests['workspace-runtime'])
        self.assertEqual(
            module.EXPECTED_NAME_DIGESTS['workspace-runtime+lease-test-support'],
            digests['workspace-runtime+lease-test-support'],
        )
        self.assertEqual(module.MACOS_NAME_DIGESTS['workspace-runtime'], macos_digests['workspace-runtime'])
        self.assertEqual(
            module.MACOS_NAME_DIGESTS['workspace-runtime+lease-test-support'],
            macos_digests['workspace-runtime+lease-test-support'],
        )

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

    def test_agent_mcp_inventory_matches_source(self):
        root = Path(__file__).resolve().parents[3]
        main = root / 'crates/agent-mcp/tests/agent-mcp/main.rs'
        modules = re.findall(r'#\[path = "([^"]+)"\]\s*mod\s+\w+;', main.read_text())
        self.assertEqual(modules, ['elapsed_milliseconds.rs', '../inbox.rs', '../relay.rs', '../retrieval.rs', 'rpc_success.rs', '../run_host.rs', '../tools.rs'])
        names = []
        for path in modules:
            source = (main.parent / path).resolve()
            names.extend(re.findall(
                r'#\[(?:tokio::)?test(?:\([^]]*\))?\]\s*(?:async\s+)?fn\s+(\w+)',
                source.read_text(),
            ))
        self.assertGreater(len(names), 0)
        self.assertEqual(len(names), len(set(names)))
        self.assertEqual(len(names), module.CONSOLIDATED_TESTS['agent-mcp'][1])
        self.assertEqual(
            hashlib.sha256('\n'.join(sorted(names)).encode()).hexdigest(),
            module.EXPECTED_NAME_DIGESTS['agent-mcp'],
        )

    def test_agent_inventory_matches_linux_source(self):
        root = Path(__file__).resolve().parents[3]
        tests = root / 'crates/agents/tests/agents'
        main_path = tests / 'main.rs'
        main = main_path.read_text()
        modules = re.findall(r'#\[path = "([^"]+)"\]\s*mod\s+\w+;', main)
        files = [(tests / module).resolve() for module in modules]
        self.assertIn('mod linux_backend;', main)
        files.append(tests / 'linux_backend.rs')
        self.assertGreater(len(files), 0)
        self.assertEqual(len(files), 17)
        self.assertTrue(all(file.is_file() for file in files))
        names = module.declared_target_test_names(main_path, 'x86_64-unknown-linux-gnu')
        basenames = [name.rsplit('::', 1)[-1] for name in names]
        self.assertGreater(len(names), 0)
        self.assertEqual(len(names), len(set(names)))
        self.assertIn('accounts_times_cap_run_and_next_queues', basenames)
        self.assertIn('crash_reconciliation_releases_only_stale_leases', basenames)
        self.assertIn('protocol_backend_requires_ack_before_execution', basenames)
        self.assertIn('protocol_backend_setsid_descendant_blocks_release_until_vm_stop', basenames)
        self.assertIn('timeout_terminal_decodes_as_typed_timeout', basenames)
        self.assertIn('terminal_eof_after_deadline_maps_to_timeout', basenames)
        self.assertIn('completed_read_after_deadline_is_runtime_timeout', basenames)
        self.assertIn('contained_completion_accepts_timeout_frame_during_guest_frame_drain', basenames)
        self.assertIn('contained_completion_accepts_exit_during_guest_frame_drain', basenames)
        self.assertIn('contained_completion_returns_timeout_after_guest_frame_drain_expires', basenames)
        self.assertIn('bundle_above_32_mib_reaches_guest_verification_and_corruption_returns_typed_refusal', basenames)
        self.assertNotIn('native_guest_task_requires_ack_before_execution', basenames)
        self.assertNotIn('native_guest_setsid_descendant_blocks_release_until_vm_stop', basenames)
        self.assertEqual(len(names), module.CONSOLIDATED_TESTS['agents'][1])
        self.assertEqual(
            module.source_parser().digest(names, 'agents'),
            module.EXPECTED_NAME_DIGESTS['agents'],
        )
        mac_names = module.source_parser().target_tests(main_path, 'aarch64-apple-darwin')
        self.assertGreater(len(mac_names), 0)
        self.assertEqual(len(mac_names), module.MACOS_CONSOLIDATED_TESTS['agents'])
        self.assertEqual(module.source_parser().digest(mac_names, 'agents'),
                         module.MACOS_NAME_DIGESTS['agents'])
        arm_names = module.source_parser().target_tests(main_path, 'aarch64-unknown-linux-gnu')
        self.assertGreater(len(arm_names), 0)
        self.assertEqual(len(arm_names), len(set(arm_names)))
        self.assertEqual(len(arm_names), AARCH64_LINUX_AGENT_TEST_COUNT)
        self.assertEqual(module.source_parser().digest(arm_names, 'agents'),
                         AARCH64_LINUX_AGENT_NAME_DIGEST)
        self.assertIn('linux_backend::aarch64_cold_boots_with_share_instead_of_hotplugging_after_restore', arm_names)
        self.assertNotIn('linux_backend::template_launch_error_survives_pid_lock_cleanup_failure', arm_names)
        self.assertIn('linux_backend::template_launch_error_survives_pid_lock_cleanup_failure', names)

    def test_tools_ci_python_inventory_matches_pin(self):
        directory = Path(__file__).resolve().parent
        files = sorted(directory.glob('test_*.py'))
        names = sorted(
            node.name
            for file in files
            for node in ast.walk(ast.parse(file.read_text()))
            if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef))
            and node.name.startswith('test_')
        )
        self.assertGreater(len(files), 0)
        self.assertGreater(len(names), 0)
        self.assertIn('test_bundles_above_32_mib_verify_digest_and_issue_advice_after_each_copy', names)
        self.assertIn('test_corrupted_large_staged_bundle_returns_actual_digest_in_guest_refusal', names)
        self.assertEqual(len(names), module.TOOLS_CI_TEST_COUNT)
        self.assertEqual(
            hashlib.sha256('\n'.join(names).encode()).hexdigest(),
            module.TOOLS_CI_TEST_DIGEST,
        )

    def test_agent_process_inventory_matches_source(self):
        source = Path(__file__).resolve().parents[3] / 'crates/agents/tests/process.rs'
        names = repin_module().source_tests(source)
        self.assertEqual(len(names), additional_count('agents', 'process'))
        self.assertEqual(
            hashlib.sha256('\n'.join(sorted(names)).encode()).hexdigest(),
            module.EXPECTED_NAME_DIGESTS['agents/process'],
        )

    def test_agent_cli_driver_inventory_matches_source(self):
        source = Path(__file__).resolve().parents[3] / 'crates/agents/tests/cli_driver.rs'
        names = re.findall(
            r'#\[(?:tokio::)?test(?:\([^]]*\))?\]\s*(?:async\s+)?fn\s+(\w+)',
            source.read_text(),
        )
        self.assertGreater(len(names), 0)
        self.assertIn('cli_limit_resumes_the_same_session_on_another_account', names)
        self.assertEqual(len(names), additional_count('agents', 'cli_driver'))
        self.assertEqual(
            hashlib.sha256('\n'.join(sorted(names)).encode()).hexdigest(),
            module.EXPECTED_NAME_DIGESTS['agents/cli_driver'],
        )

    def test_agent_run_output_inventory_matches_source(self):
        source = Path(__file__).resolve().parents[3] / 'crates/agents/tests/run_output.rs'
        names = re.findall(
            r'#\[(?:tokio::)?test(?:\([^]]*\))?\]\s*(?:async\s+)?fn\s+(\w+)',
            source.read_text(),
        )
        self.assertGreater(len(names), 0)
        self.assertEqual(len(names), additional_count('agents', 'run_output'))
        self.assertEqual(
            hashlib.sha256('\n'.join(sorted(names)).encode()).hexdigest(),
            module.EXPECTED_NAME_DIGESTS['agents/run_output'],
        )

    def test_agent_run_lifecycle_inventory_matches_source(self):
        source = Path(__file__).resolve().parents[3] / 'crates/agents/tests/run_lifecycle.rs'
        names = re.findall(
            r'#\[(?:tokio::)?test(?:\([^]]*\))?\]\s*(?:async\s+)?fn\s+(\w+)',
            source.read_text(),
        )
        self.assertGreater(len(names), 0)
        self.assertEqual(len(names), len(set(names)))
        self.assertIn('filtered_worktree_refuses_both_runner_isolation_classes_before_launch', names)
        self.assertEqual(len(names), additional_count('agents', 'run_lifecycle'))
        self.assertEqual(
            hashlib.sha256('\n'.join(sorted(names)).encode()).hexdigest(),
            module.EXPECTED_NAME_DIGESTS['agents/run_lifecycle'],
        )

    def test_daemon_worker_binding_inventory_matches_source(self):
        source = Path(__file__).resolve().parents[3] / 'crates/daemon-binding/tests/worker_binding.rs'
        names = re.findall(
            r'#\[(?:tokio::)?test(?:\([^]]*\))?\]\s*(?:async\s+)?fn\s+(\w+)',
            source.read_text(),
        )
        self.assertGreater(len(names), 0)
        self.assertEqual(len(names), len(set(names)))
        self.assertEqual(len(names), additional_count('daemon-binding', 'worker_binding'))
        self.assertEqual(
            hashlib.sha256('\n'.join(sorted(names)).encode()).hexdigest(),
            module.EXPECTED_NAME_DIGESTS['daemon-binding/worker_binding'],
        )

    def test_daemon_unit_inventory_matches_its_included_tests(self):
        root = Path(__file__).resolve().parents[3]
        target = root / 'crates/daemon/tests/daemon_unit.rs'
        modules = re.findall(r'/tests/unit/([a-z_]+)\.rs', target.read_text())
        self.assertEqual(len(modules), 6)
        names = [
            name
            for module_name in modules
            for name in re.findall(
                r'#\[(?:tokio::)?test\]\s*(?:async\s+)?fn\s+(\w+)',
                (target.parent / 'unit' / f'{module_name}.rs').read_text(),
            )
        ]
        self.assertGreater(len(names), 0)
        self.assertEqual(len(names), additional_count('gitvane-daemon', 'daemon_unit'))
        self.assertEqual(len(names), len(set(names)))
        self.assertEqual(
            hashlib.sha256('\n'.join(sorted(names)).encode()).hexdigest(),
            module.EXPECTED_NAME_DIGESTS['gitvane-daemon/daemon_unit'],
        )

    def test_top_level_test_files_are_reachable_from_a_test_target(self):
        root = Path(__file__).resolve().parents[3]

        def reachable_from(entry, seen):
            entry = entry.resolve()
            if entry in seen:
                return
            seen.add(entry)
            for relative in re.findall(r'#\[path = "([^"]+)"\]', entry.read_text()):
                reachable_from(entry.parent / relative, seen)

        crates = [
            manifest.parent
            for manifest in sorted((root / 'crates').glob('*/Cargo.toml'))
            if 'autotests = false' in manifest.read_text()
        ]
        self.assertGreater(len(crates), 0)
        checked = 0
        for crate in crates:
            seen = set()
            for target in tomllib.loads((crate / 'Cargo.toml').read_text()).get('test', []):
                reachable_from(crate / target['path'], seen)
            files = sorted((crate / 'tests').glob('*.rs'))
            orphans = [file.name for file in files if file.resolve() not in seen]
            self.assertEqual(orphans, [], crate.name)
            checked += len(files)
        self.assertGreater(checked, 0)

    def test_owned_process_inventory_excludes_deferred_worker_lifecycle(self):
        source = Path(__file__).resolve().parents[3] / 'crates/daemon/tests/owned_process.rs'
        body = source.read_text()
        names = re.findall(
            r'#\[(?:tokio::)?test\]\s*(?:async\s+)?fn\s+(\w+)', body,
        )
        self.assertGreater(len(names), 0)
        self.assertEqual(len(names), additional_count('gitvane-daemon', 'owned_process'))
        self.assertEqual(len(names), len(set(names)))
        self.assertNotIn('#[ignore', body)
        self.assertEqual(
            hashlib.sha256('\n'.join(sorted(names)).encode()).hexdigest(),
            module.EXPECTED_NAME_DIGESTS['gitvane-daemon/owned_process'],
        )

    def test_consolidated_population_uses_only_the_approved_targets(self):
        package, _, features, _ = module.FEATURE_TESTS
        identities = set(module.CONSOLIDATED_TESTS)
        identities.update(f'{package}/{target}' for package, target, _ in module.ADDITIONAL_TESTS)
        identities.add(f'{package}+{features}')
        self.assertEqual(set(module.EXPECTED_NAME_DIGESTS), identities)
        requests = module.consolidated_requests()
        self.assertEqual(len(requests), len(module.CONSOLIDATED_TESTS) + len(module.FILTERED_TESTS) + len(module.ADDITIONAL_TESTS))
        self.assertEqual(
            module.expected_discovered.__code__.co_varnames[:module.expected_discovered.__code__.co_argcount],
            ('package', 'target', 'expected', 'features', 'skip'),
        )
        code = module.assert_discovered.__code__
        self.assertEqual(
            code.co_varnames[:code.co_argcount],
            ('package', 'target', 'expected', 'listing', 'features', 'skip'),
        )

    def write_manifests(self, directory, binaries=None):
        workspace = [
            {'package': package, 'target': target, 'executable': f'/x/{target}', 'cwd': '/c'}
            for package, target, _, _ in module.consolidated_requests()
        ] if binaries is None else binaries
        path = Path(directory) / 'workspace.json'
        path.write_text(json.dumps({'binaries': workspace}))
        return [str(path)]

    def test_consolidated_lists_prepared_executables_without_invoking_cargo(self):
        requests = module.consolidated_requests()
        listed = []

        def listing(manifest, package, target):
            listed.append((package, target))
            return f'{target}::one: test\n\n1 test, 0 benchmarks\n'

        with tempfile.TemporaryDirectory() as directory:
            paths = self.write_manifests(directory)
            with mock.patch.object(module, 'prepared_listing', side_effect=listing):
                with mock.patch.object(module, 'assert_discovered') as checked:
                    with mock.patch.object(module, 'cargo') as cargo:
                        module.consolidated(paths[0])
        cargo.assert_not_called()
        self.assertEqual(checked.call_count, len(requests))
        self.assertEqual(len(listed), len(requests))
        skipped = [call for call in checked.call_args_list if call.args[5] is not None]
        self.assertEqual(len(skipped), len(module.FILTERED_TESTS))
        self.assertGreater(len(skipped), 0)

    def test_workspace_chain_checks_workspace_runtime_at_the_feature_unified_population(self):
        package, target, features, expected = module.FEATURE_TESTS
        with tempfile.TemporaryDirectory() as directory:
            paths = self.write_manifests(directory)
            with mock.patch.object(module, 'prepared_listing', return_value=''):
                with mock.patch.object(module, 'assert_discovered') as checked:
                    module.consolidated(paths[0])
        runtime = [call.args for call in checked.call_args_list if call.args[:2] == (package, target)]
        self.assertEqual(len(runtime), 1)
        self.assertEqual(runtime[0][2], expected)
        self.assertEqual(runtime[0][4], features)
        self.assertGreater(expected, module.CONSOLIDATED_TESTS[package][1])

    def test_a_missing_or_ambiguous_prepared_executable_fails_loudly(self):
        entry = {'package': 'sample', 'target': 'alpha', 'executable': '/x/alpha', 'cwd': '/c'}
        with self.assertRaisesRegex(ValueError, '0 prepared test executables'):
            module.prepared_listing({'binaries': []}, 'sample', 'alpha')
        with self.assertRaisesRegex(ValueError, '2 prepared test executables'):
            module.prepared_listing({'binaries': [entry, dict(entry, executable='/x/other')]}, 'sample', 'alpha')

    def test_prepared_listing_runs_the_executable_and_reports_its_failure(self):
        entry = {'package': 'sample', 'target': 'alpha', 'executable': '/x/alpha', 'cwd': '/c'}
        done = mock.Mock(returncode=0, stdout='a: test\n', stderr='')
        with mock.patch.object(module.subprocess, 'run', return_value=done) as run:
            self.assertEqual(module.prepared_listing({'binaries': [entry]}, 'sample', 'alpha'), 'a: test\n')
        run.assert_called_once()
        self.assertEqual(run.call_args.args[0], ['/x/alpha', '--list'])
        self.assertEqual(run.call_args.kwargs['cwd'], '/c')
        failed = mock.Mock(returncode=3, stdout='', stderr='boom')
        with mock.patch.object(module.subprocess, 'run', return_value=failed):
            with self.assertRaisesRegex(ValueError, 'exited 3'):
                module.prepared_listing({'binaries': [entry]}, 'sample', 'alpha')

    def test_an_empty_listing_fails_the_population_check(self):
        with self.assertRaisesRegex(ValueError, 'expected 2 discovered tests'):
            module.assert_discovered('sample', 'alpha', 2, '\n0 tests, 0 benchmarks\n')

    def test_skip_filters_names_like_libtest_and_recounts(self):
        listing = 'a::keep: test\nb::drop_me: test\n\n2 tests, 0 benchmarks\n'
        filtered = module.skipped_listing(listing, 'drop_me')
        self.assertEqual(module.DISCOVERED_TEST.findall(filtered), ['a::keep'])
        self.assertEqual(module.DISCOVERED_SUMMARY.findall(filtered), [('1', '0')])

    def test_shared_errors_and_providers_inventories_match_sources(self):
        root = Path(__file__).resolve().parents[3]
        cases = (
            ('shared-errors', 'crates/shared-errors/tests/main.rs', 11),
            ('providers', 'crates/providers/tests/providers/main.rs', 64),
        )
        for package, main_path, expected_modules in cases:
            main = root / main_path
            modules = re.findall(r'#\[path = "([^"]+)"\]\s*mod\s+\w+;', main.read_text())
            self.assertGreater(len(modules), 0)
            self.assertEqual(len(modules), expected_modules)
            names = module.declared_target_test_names(main, 'x86_64-unknown-linux-gnu')
            self.assertGreater(len(names), 0)
            if package == 'providers':
                self.assertIn('advisory_sync::rejected_named_record_keeps_a_package_marker', names)
                self.assertIn('advisory_sync::rejected_package_marker_survives_missing_and_invalid_identifiers', names)
                self.assertIn('advisory_sync::rejection_before_package_identity_has_no_marker', names)
                self.assertIn('egress::production_gateway_public_tls_denial_rebinding_and_redirect', names)
            self.assertEqual(len(names), module.CONSOLIDATED_TESTS[package][1])
            self.assertEqual(len(set(names)), len(names))
            added = set(module.ADDED_TEST_NAMES.get(package, ()))
            basenames = [name.rsplit('::', 1)[-1] for name in names if name not in added]
            self.assertGreater(len(basenames), 0)
            self.assertEqual(
                hashlib.sha256('\n'.join(sorted(basenames)).encode()).hexdigest(),
                module.EXPECTED_NAME_DIGESTS[package],
            )

    def test_agents_inventory_matches_the_merged_modules(self):
        root = Path(__file__).resolve().parents[3]
        main = root / 'crates/agents/tests/agents/main.rs'
        paths = re.findall(r'#\[path = "([^"]+)"\]\s*mod\s+\w+;', main.read_text())
        self.assertGreater(len(paths), 0)
        sources = [(main.parent / relative).resolve() for relative in paths]
        self.assertIn('mod linux_backend;', main.read_text())
        sources.append(main.parent / 'linux_backend.rs')
        self.assertEqual(len(sources), 17)
        self.assertTrue(all(source.is_file() for source in sources))
        names = module.declared_target_test_names(main, 'x86_64-unknown-linux-gnu')
        basenames = [name.rsplit('::', 1)[-1] for name in names]
        self.assertGreater(len(names), 0)
        self.assertIn('dropping_a_held_account_lease_releases_capacity', basenames)
        self.assertIn('vendor_stated_reset_is_preserved_beyond_estimated_backoff', basenames)
        self.assertIn('all_cooling_after_a_limit_releases_the_guard_and_reports_the_limit', basenames)
        self.assertEqual(len(names), len(set(names)))
        self.assertEqual(len(names), module.CONSOLIDATED_TESTS['agents'][1])
        self.assertEqual(
            module.source_parser().digest(names, 'agents'),
            module.EXPECTED_NAME_DIGESTS['agents'],
        )

    def test_reduced_inventory_without_commit_row_actions_is_rejected(self):
        with self.assertRaisesRegex(ValueError, 'commit row tests differ'):
            module.assert_restored_commit_row_tests([])

    def test_restored_inventory_requires_every_original_test(self):
        names = [f'commit_row_actions::{name}' for name in module.RESTORED_COMMIT_ROW_TESTS]
        module.assert_restored_commit_row_tests(names)
        with self.assertRaisesRegex(ValueError, 'commit row tests differ'):
            module.assert_restored_commit_row_tests(names[1:])

    @mock.patch.dict(module.ADDED_TEST_NAMES, {'workspace-runtime': ()})
    def test_new_workspace_runtime_test_name_changes_the_inventory_digest(self):
        name = 'branch_hygiene::cleanup_plan_keeps_patch_and_tree_equivalent_landed_branches'
        listing = f'{name}: test\n\n1 test, 0 benchmarks\n'
        empty_digest = hashlib.sha256(b'').hexdigest()
        with mock.patch.dict(module.EXPECTED_NAME_DIGESTS, {'workspace-runtime': empty_digest}):
            with mock.patch.dict(module.MACOS_CONSOLIDATED_TESTS, {'workspace-runtime': 1}):
                with mock.patch.dict(module.MACOS_NAME_DIGESTS, {'workspace-runtime': empty_digest}):
                    with self.assertRaisesRegex(ValueError, 'discovered test names differ'):
                        module.assert_discovered(
                            'workspace-runtime', 'workspace_runtime_integration', 1, listing,
                        )

    def test_renamed_push_test_is_approved_by_the_inventory_digest(self):
        name = 'help::push_help_describes_source_and_destination'
        listing = f'{name}: test\n\n1 test, 0 benchmarks\n'
        digest = hashlib.sha256(name.rsplit('::', 1)[-1].encode()).hexdigest()
        with mock.patch.dict(module.EXPECTED_NAME_DIGESTS, {'gitvane-cli': digest}):
            with mock.patch.dict(module.ADDED_TEST_NAMES, {'gitvane-cli': ()}):
                with mock.patch.dict(module.MACOS_CONSOLIDATED_TESTS, {'gitvane-cli': 1}):
                    with mock.patch.dict(module.MACOS_NAME_DIGESTS, {'gitvane-cli': digest}):
                        with redirect_stdout(io.StringIO()) as output:
                            module.assert_discovered('gitvane-cli', 'gitvane_cli_integration', 1, listing)
        self.assertIn('gitvane-cli discovered 1 tests', output.getvalue())

    @mock.patch.dict(module.ADDED_TEST_NAMES, {'git-engine': ()})
    @mock.patch.object(module.sys, 'platform', 'linux')
    def test_removed_graph_test_changes_the_git_engine_inventory_digest(self):
        graph_name = 'graph_pages::filtered_graph_without_matching_direct_parents_draws_no_edges'
        restored = [f'commit_row_actions::{name}' for name in module.RESTORED_COMMIT_ROW_TESTS]
        required = list(module.REQUIRED_TEST_NAMES['git-engine'])
        names = [*restored, *required, graph_name]
        approved = sorted(name.rsplit('::', 1)[-1] for name in [*required, graph_name])
        digest = hashlib.sha256('\n'.join(approved).encode()).hexdigest()
        listing = '\n'.join(f'{name}: test' for name in names)
        listing += f'\n\n{len(names)} tests, 0 benchmarks\n'
        with mock.patch.dict(module.EXPECTED_NAME_DIGESTS, {'git-engine': digest}):
            with redirect_stdout(io.StringIO()) as output:
                module.assert_discovered('git-engine', 'git_engine_integration', len(names), listing)
        self.assertIn(f'git-engine discovered {len(names)} tests', output.getvalue())
        names[-1] = 'graph_pages::first_page_parent_does_not_scan_a_resolved_unrelated_branch'
        listing = '\n'.join(f'{name}: test' for name in names)
        listing += f'\n\n{len(names)} tests, 0 benchmarks\n'
        with mock.patch.dict(module.EXPECTED_NAME_DIGESTS, {'git-engine': digest}):
            with self.assertRaisesRegex(ValueError, 'discovered test names differ'):
                module.assert_discovered('git-engine', 'git_engine_integration', len(names), listing)

    def test_store_inventory_matches_the_merged_modules(self):
        root = Path(__file__).resolve().parents[3]
        main = root / 'crates/store/tests/store/main.rs'
        modules = re.findall(r'#\[path = "([^"]+)"\]\s*mod\s+(\w+);', main.read_text())
        declarations = re.compile(r'((?:#\[[^\n]*\]\s*)+)(?:async\s+)?fn\s+(\w+)')
        names = []
        qualified_names = []
        for relative, module_name in modules:
            source = (main.parent / relative).read_text()
            for attributes, name in declarations.findall(source):
                if not re.search(r'#\[(?:tokio::)?test(?:\([^]]*\))?\]', attributes):
                    continue
                if 'target_os = "macos"' not in attributes:
                    names.append(name)
                    qualified_names.append(f'{module_name}::{name}')
        self.assertGreaterEqual(len(names), 598)
        self.assertIn('concurrent_dispatches_reserve_one_durable_output_slot', names)
        self.assertIn('rejected_markers_and_advisories_match_normalized_registry_names', names)
        self.assertIn('rejected_marker_bound_refuses_publication_without_replacing_corpus', names)
        self.assertIn('equivalent_raw_marker_names_publish_one_identifier', names)
        self.assertIn('corpus_budget_stops_grouping_before_consuming_the_iterator', names)
        self.assertEqual(len(names), module.CONSOLIDATED_TESTS['store'][1])
        added = set(module.ADDED_TEST_NAMES['store'])
        self.assertTrue(added.issubset(qualified_names))
        baseline = sorted(name.rsplit('::', 1)[-1] for name in qualified_names if name not in added)
        self.assertGreater(len(baseline), 0)
        self.assertEqual(
            hashlib.sha256('\n'.join(baseline).encode()).hexdigest(),
            module.EXPECTED_NAME_DIGESTS['store'],
        )

    def test_gitvane_cli_inventory_matches_the_merged_modules(self):
        root = Path(__file__).resolve().parents[3]
        main = root / 'crates/cli/tests/cli/main.rs'
        self.assertIn(
            '#[path = "../agent_conflict_interaction.rs"]\nmod agent_conflict_interaction;',
            main.read_text(),
        )
        spec = importlib.util.spec_from_file_location('repin_for_cli_inventory', MODULE_PATH.with_name('repin.py'))
        self.assertIsNotNone(spec)
        self.assertIsNotNone(spec.loader)
        repin = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(repin)
        names = repin.source_tests(main, repin.dev_features(root / 'crates/cli'))
        self.assertGreaterEqual(len(names), 1)
        self.assertIn(
            'stack::bind_provider_confirmation_uses_repository_identity_for_a_non_bare_checkout',
            names,
        )
        self.assertIn(
            'agent_conflict_interaction::conflict_available_uses_bus_enabled_store_and_returns_typed_unavailable_lane',
            names,
        )
        self.assertEqual(len(names), module.CONSOLIDATED_TESTS['gitvane-cli'][1])
        self.assertEqual(
            repin.digest(names, 'gitvane-cli', module.ADDED_TEST_NAMES['gitvane-cli']),
            module.EXPECTED_NAME_DIGESTS['gitvane-cli'],
        )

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

    def test_workspace_runtime_digest_covers_renamed_cleanup_and_new_specs(self):
        root = Path(__file__).resolve().parents[3]
        crate = root / 'crates/workspace-runtime'
        main = crate / 'tests/workspace-runtime/main.rs'
        spec = importlib.util.spec_from_file_location('repin_for_runtime_inventory', MODULE_PATH.with_name('repin.py'))
        self.assertIsNotNone(spec)
        self.assertIsNotNone(spec.loader)
        repin = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(repin)
        features = repin.dev_features(crate)
        names = [name.rsplit('::', 1)[-1] for name in repin.source_tests(main, features)]
        feature_names = [
            name.rsplit('::', 1)[-1]
            for name in repin.source_tests(main, features | {'lease-test-support'})
        ]
        self.assertIn('merge_cleanup_verifies_recovery_contents_after_rename_before_deletion', names)
        self.assertIn('merge_cleanup_removes_recovery_before_branch_and_registration', names)
        self.assertIn('production_watcher_comment_lines_are_ticket_pointers', names)
        self.assertIn('poisoned_ref_change_lock_emits_terminal_error_and_retires_subscription', names)
        self.assertIn('retained_rebase_sequencer_resolves_merged_buffer_and_continues', names)
        self.assertIn('local_task_with_stored_approval_is_denied_guest_mcp_admission', names)
        self.assertIn('distinct_submissions_preserve_each_durable_payload', names)
        self.assertIn('restart_without_verified_artifact_reference_refuses_replay', names)
        self.assertIn('invalid_direct_output_bytes_are_refused', names)
        self.assertIn('unread_prior_attempt_output_refuses_resume', names)
        self.assertIn('unread_outputs_defer_dispatch_at_retention_capacity', names)
        self.assertIn('deterministic_stream_preserves_every_output_byte', names)
        self.assertIn('failed_start_releases_pending_capacity_without_unread_output', names)
        self.assertIn('unconfirmed_start_retains_output_capacity_without_safe_recovery', names)
        self.assertIn('cancelled_resume_before_transition_leaves_paused_capacity_free', names)
        self.assertIn('cancelled_resume_after_transition_recovers_queued_reservation', names)
        self.assertIn('cancelled_resume_requeues_when_runner_has_no_recovery_record', names)
        self.assertIn('cancelled_submit_after_insert_keeps_queue_worker_alive', names)
        self.assertIn('role_policy_and_user_choice_intersect_with_populated_fixture', names)
        self.assertIn('policy_change_and_revoked_approval_deny', names)
        self.assertIn('launch_grant_uses_source_policy_when_run_worktree_policy_differs', names)
        self.assertIn('global_approval_does_not_expand_the_run_catalog', names)
        self.assertIn('signal_capacity_refuses_repeated_subscriptions_to_one_recipient', names)
        self.assertIn('insertion_after_second_line_does_not_overlap_second_line_edit', names)
        self.assertIn('insertion_overlaps_edit_across_both_anchor_sides', names)
        self.assertIn('insertions_at_the_same_anchor_overlap', names)
        self.assertGreaterEqual(len(names), MIN_WORKSPACE_RUNTIME_TESTS)
        self.assertIn('model_account_lease_releases_on_pause_resume_and_cancel', names)
        self.assertIn('model_account_lease_releases_on_completed_and_failed_processes', names)
        self.assertIn('all_cooling_model_accounts_refuse_dispatch_with_typed_state', names)
        self.assertIn('retained_plain_log_cursor_round_trips_through_admitted_reads', names)
        self.assertIn('saturated_long_reads_do_not_queue_repository_status', names)
        self.assertIn('long_reads_publish_work_progress_in_scheduler_records', names)
        self.assertEqual(len(names), module.CONSOLIDATED_TESTS['workspace-runtime'][1])
        self.assertGreaterEqual(len(feature_names), len(names))
        self.assertEqual(len(feature_names), module.FEATURE_TESTS[3])
        added = {name.rsplit('::', 1)[-1] for name in module.ADDED_TEST_NAMES['workspace-runtime']}
        baseline_names = sorted(name for name in names if name not in added)
        self.assertGreater(len(baseline_names), 0)
        self.assertEqual(
            hashlib.sha256('\n'.join(baseline_names).encode()).hexdigest(),
            module.EXPECTED_NAME_DIGESTS['workspace-runtime'],
        )
        self.assertEqual(
            hashlib.sha256('\n'.join(
                sorted(name for name in feature_names if name not in added)).encode()).hexdigest(),
            module.EXPECTED_NAME_DIGESTS['workspace-runtime+lease-test-support'],
        )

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
        self.assertEqual(len(producers), EXPECTED_LIVE_OUTCOME_PRODUCERS)
        for name, literal in definitions.items():
            self.assertIn(name, live)
            self.assertNotIn(literal, live)
            self.assertIn(name, graph)
            self.assertNotIn(literal, graph)
