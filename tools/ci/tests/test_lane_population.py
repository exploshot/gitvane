import ast
import importlib.util
import hashlib
import io
import re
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


class LanePopulationTests(unittest.TestCase):
    def test_agent_mcp_inventory_matches_source(self):
        root = Path(__file__).resolve().parents[3]
        main = root / 'crates/agent-mcp/tests/agent-mcp/main.rs'
        modules = re.findall(r'#\[path = "([^"]+)"\]\s*mod\s+\w+;', main.read_text())
        self.assertEqual(modules, ['../inbox.rs', '../relay.rs', '../tools.rs'])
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
        main = (tests / 'main.rs').read_text()
        modules = re.findall(r'#\[path = "([^"]+)"\]\s*mod\s+\w+;', main)
        files = [(tests / module).resolve() for module in modules]
        self.assertIn('mod linux_backend;', main)
        files.append(tests / 'linux_backend.rs')
        self.assertEqual(len(files), 13)
        declarations = re.compile(r'((?:#\[[^\n]*\]\s*)+)(?:pub\s+)?(?:async\s+)?fn\s+(\w+)')
        names = []
        for file in files:
            for attributes, name in declarations.findall(file.read_text()):
                if not re.search(r'#\[(?:tokio::)?test(?:\([^]]*\))?\]', attributes):
                    continue
                if 'target_os = "macos"' in attributes:
                    continue
                names.append(name)
        self.assertGreater(len(names), 0)
        self.assertIn('accounts_times_cap_run_and_next_queues', names)
        self.assertIn('crash_reconciliation_releases_only_stale_leases', names)
        self.assertIn('protocol_backend_requires_ack_before_execution', names)
        self.assertIn('protocol_backend_setsid_descendant_blocks_release_until_vm_stop', names)
        self.assertIn('timeout_terminal_decodes_as_typed_timeout', names)
        self.assertIn('terminal_eof_after_deadline_maps_to_timeout', names)
        self.assertIn('completed_read_after_deadline_is_runtime_timeout', names)
        self.assertIn('contained_completion_accepts_timeout_frame_during_guest_frame_drain', names)
        self.assertIn('contained_completion_accepts_exit_during_guest_frame_drain', names)
        self.assertIn('contained_completion_returns_timeout_after_guest_frame_drain_expires', names)
        self.assertNotIn('native_guest_task_requires_ack_before_execution', names)
        self.assertNotIn('native_guest_setsid_descendant_blocks_release_until_vm_stop', names)
        self.assertEqual(len(names), module.CONSOLIDATED_TESTS['agents'][1])
        self.assertEqual(
            hashlib.sha256('\n'.join(sorted(names)).encode()).hexdigest(),
            module.EXPECTED_NAME_DIGESTS['agents'],
        )

    def test_ngg_inventory_matches_default_feature_source(self):
        root = Path(__file__).resolve().parents[3]
        main = root / 'src-tauri/tests/ngg/main.rs'
        declarations = re.compile(r'((?:#\[[^\n]*\]\s*)+)(?:pub\s+)?(?:async\s+)?fn\s+(\w+)')
        modules = re.findall(r'((?:#\[[^\n]*\]\s*)+)mod\s+\w+;', main.read_text())
        self.assertGreater(len(modules), 0)
        names = []
        for attributes in modules:
            if 'feature = "mcp-bridge"' in attributes:
                continue
            path = re.search(r'path = "([^"]+)"', attributes)
            self.assertIsNotNone(path)
            source = (main.parent / path.group(1)).read_text()
            names.extend(
                name
                for test_attributes, name in declarations.findall(source)
                if re.search(r'#\[(?:tokio::)?test(?:\([^]]*\))?\]', test_attributes)
                and '#[cfg(feature = "mcp-bridge")]' not in test_attributes
            )
        self.assertGreater(len(names), 0)
        self.assertEqual(len(names), len(set(names)))
        self.assertIn('local_check_ipc_refuses_without_vm', names)
        self.assertIn('local_check_ipc_records_only_settled_run', names)
        self.assertIn('local_check_ipc_uses_each_preflight_program_once', names)
        self.assertEqual(len(names), module.CONSOLIDATED_TESTS['ngg'][1])
        self.assertEqual(
            hashlib.sha256('\n'.join(sorted(names)).encode()).hexdigest(),
            module.EXPECTED_NAME_DIGESTS['ngg'],
        )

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
        self.assertEqual(len(names), module.TOOLS_CI_TEST_COUNT)
        self.assertEqual(
            hashlib.sha256('\n'.join(names).encode()).hexdigest(),
            module.TOOLS_CI_TEST_DIGEST,
        )

    def test_agent_process_inventory_matches_source(self):
        source = Path(__file__).resolve().parents[3] / 'crates/agents/tests/process.rs'
        names = re.findall(
            r'#\[(?:tokio::)?test(?:\([^]]*\))?\]\s*(?:async\s+)?fn\s+(\w+)',
            source.read_text(),
        )
        self.assertEqual(len(names), 33)
        self.assertIn(('agents', 'process', 33), module.ADDITIONAL_TESTS)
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
        self.assertEqual(len(names), 28)
        self.assertIn(('agents', 'cli_driver', 28), module.ADDITIONAL_TESTS)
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
        self.assertEqual(len(names), 8)
        self.assertIn(('agents', 'run_output', 8), module.ADDITIONAL_TESTS)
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
        self.assertEqual(len(names), 18)
        self.assertIn(('agents', 'run_lifecycle', 18), module.ADDITIONAL_TESTS)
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
        self.assertEqual(len(names), 30)
        self.assertIn(('daemon-binding', 'worker_binding', 30), module.ADDITIONAL_TESTS)
        self.assertEqual(
            hashlib.sha256('\n'.join(sorted(names)).encode()).hexdigest(),
            module.EXPECTED_NAME_DIGESTS['daemon-binding/worker_binding'],
        )

    def test_issue_source_tests_have_counted_targets(self):
        self.assertFalse(hasattr(module, 'ISSUE_SOURCE_TESTS'))
        self.assertEqual(module.CONSOLIDATED_TESTS['agent-mcp'], ('agent_mcp_integration', 76))
        self.assertEqual(module.CONSOLIDATED_TESTS['git-engine'], ('git_engine_integration', 1979))
        self.assertEqual(module.FILTERED_TESTS['git-engine'][1], 1978)
        self.assertEqual(module.CONSOLIDATED_TESTS['agents'], ('agents_integration', 195))
        self.assertEqual(module.CONSOLIDATED_TESTS['gitvane-core'], ('issue_tracker_origin', 22))
        self.assertEqual(
            module.ADDITIONAL_TESTS,
            (
                ('gitvane-core', 'stack_land', 27),
                ('gitvane-core', 'stack_import_binding', 23),
                ('agents', 'process', 33),
                ('agents', 'cli_driver', 28),
                ('agents', 'run_output', 8),
                ('agents', 'run_lifecycle', 18),
                ('daemon-binding', 'worker_binding', 30),
                ('gitvane-daemon', 'daemon_unit', 29),
                ('gitvane-daemon', 'owned_process', 18),
            ),
        )
        source = Path(__file__).resolve().parents[3] / 'crates/gitvane-core/tests/stack_land.rs'
        names = re.findall(
            r'#\[(?:tokio::)?test(?:\([^]]*\))?\]\s*(?:async\s+)?fn\s+(\w+)',
            source.read_text(),
        )
        self.assertEqual(len(names), 27)
        self.assertEqual(
            hashlib.sha256('\n'.join(sorted(names)).encode()).hexdigest(),
            module.EXPECTED_NAME_DIGESTS['gitvane-core/stack_land'],
        )
        source = Path(__file__).resolve().parents[3] / 'crates/gitvane-core/tests/stack_import_binding.rs'
        names = re.findall(
            r'#\[(?:tokio::)?test(?:\([^]]*\))?\]\s*(?:async\s+)?fn\s+(\w+)',
            source.read_text(),
        )
        self.assertEqual(len(names), 23)
        self.assertEqual(
            hashlib.sha256('\n'.join(sorted(names)).encode()).hexdigest(),
            module.EXPECTED_NAME_DIGESTS['gitvane-core/stack_import_binding'],
        )
        self.assertEqual(module.CONSOLIDATED_TESTS['store'], ('store_integration', 775))
        self.assertEqual(module.EXPECTED_NAME_DIGESTS['store'], '6c68580f9ea0bf5c85aa4e81d97f3892e41e338d1efdaf19890099efde4cf86a')
        self.assertEqual(module.FILTERED_TESTS['store'], ('an_app_data_directory_owned_by_another_user_is_refused', 774))
        source = Path(__file__).resolve().parents[3] / 'crates/gitvane-core/tests/issue_tracker_origin.rs'
        self.assertEqual(len(module.DECLARED_TEST.findall(source.read_text())), 22)
        self.assertEqual(module.CONSOLIDATED_TESTS['ngg'], ('ngg_integration', 460))
        self.assertEqual(module.EXPECTED_NAME_DIGESTS['ngg'], '92bb5573421ea5db326c7b8d8cfdcd2c5404e3bd60249efc6282a255e1f73ec5')
        self.assertEqual(module.CONSOLIDATED_TESTS['providers'], ('providers_integration', 785))
        self.assertEqual(module.EXPECTED_NAME_DIGESTS['providers'], '91725f6c1586e240597b1726f244bacc4ce4ce0765b933342fe6cd31278c094f')
        self.assertEqual(module.CONSOLIDATED_TESTS['ngg'], ('ngg_integration', 460))
        self.assertEqual(module.EXPECTED_NAME_DIGESTS['ngg'], '92bb5573421ea5db326c7b8d8cfdcd2c5404e3bd60249efc6282a255e1f73ec5')
        self.assertEqual(module.CONSOLIDATED_TESTS['ngg'], ('ngg_integration', 460))
        self.assertEqual(module.EXPECTED_NAME_DIGESTS['ngg'], '92bb5573421ea5db326c7b8d8cfdcd2c5404e3bd60249efc6282a255e1f73ec5')
        self.assertEqual(module.CONSOLIDATED_TESTS['shared-errors'], ('shared_errors_integration', 21))
        self.assertEqual(module.EXPECTED_NAME_DIGESTS['shared-errors'], '921fe0ae6688aac6567a6eb75af3eb1603d5792b67f2805e58ec3988702e0093')
        self.assertEqual(module.CONSOLIDATED_TESTS['workspace-runtime'], ('workspace_runtime_integration', 514))
        self.assertEqual(module.FEATURE_TESTS, ('workspace-runtime', 'workspace_runtime_integration', 'lease-test-support', 532))
        self.assertEqual(module.CONSOLIDATED_TESTS['shared-types'], ('shared_types_integration', 378))
        self.assertEqual(module.EXPECTED_NAME_DIGESTS['shared-types'], 'a5ce7d75c5b79105e13549ea40e317d051e5fa1d9ff6bceb58187964849274fe')
        self.assertEqual(module.CONSOLIDATED_TESTS['workspace-runtime'], ('workspace_runtime_integration', 514))
        self.assertEqual(module.FEATURE_TESTS, ('workspace-runtime', 'workspace_runtime_integration', 'lease-test-support', 532))
        self.assertEqual(module.CONSOLIDATED_TESTS['workspace-runtime'], ('workspace_runtime_integration', 514))
        self.assertEqual(module.FEATURE_TESTS, ('workspace-runtime', 'workspace_runtime_integration', 'lease-test-support', 532))
        self.assertEqual(module.EXPECTED_NAME_DIGESTS['shared-types'], 'a5ce7d75c5b79105e13549ea40e317d051e5fa1d9ff6bceb58187964849274fe')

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
        self.assertEqual(len(names), 29)
        self.assertEqual(len(names), len(set(names)))
        self.assertEqual(
            hashlib.sha256('\n'.join(sorted(names)).encode()).hexdigest(),
            module.EXPECTED_NAME_DIGESTS['gitvane-daemon/daemon_unit'],
        )

    def test_owned_process_inventory_excludes_deferred_worker_lifecycle(self):
        source = Path(__file__).resolve().parents[3] / 'crates/daemon/tests/owned_process.rs'
        body = source.read_text()
        names = re.findall(
            r'#\[(?:tokio::)?test\]\s*(?:async\s+)?fn\s+(\w+)', body,
        )
        self.assertGreater(len(names), 0)
        self.assertEqual(len(names), 18)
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
        with mock.patch.object(module, 'assert_discovered') as discovered:
            module.consolidated()
        self.assertEqual(discovered.call_count, 23)
        self.assertEqual(
            discovered.call_args_list[0].args,
            ('agent-mcp', 'agent_mcp_integration', 76),
        )
        code = module.assert_discovered.__code__
        self.assertEqual(
            code.co_varnames[:code.co_argcount],
            ('package', 'target', 'expected', 'features', 'skip', 'launcher'),
        )

    def test_shared_errors_and_providers_inventories_match_sources(self):
        root = Path(__file__).resolve().parents[3]
        cases = (
            ('shared-errors', 'crates/shared-errors/tests/main.rs', 9),
            ('providers', 'crates/providers/tests/providers/main.rs', 49),
        )
        for package, main_path, expected_modules in cases:
            main = root / main_path
            modules = re.findall(r'#\[path = "([^"]+)"\]\s*mod\s+\w+;', main.read_text())
            self.assertEqual(len(modules), expected_modules)
            names = []
            for relative in modules:
                source = (main.parent / relative).resolve()
                names.extend(re.findall(
                    r'#\[(?:tokio::)?test(?:\([^]]*\))?\]\s*(?:async\s+)?fn\s+(\w+)',
                    source.read_text(),
                ))
            if package == 'providers':
                self.assertIn('rejected_named_record_keeps_a_package_marker', names)
                self.assertIn('rejected_package_marker_survives_missing_and_invalid_identifiers', names)
                self.assertIn('rejection_before_package_identity_has_no_marker', names)
            self.assertEqual(len(names), module.CONSOLIDATED_TESTS[package][1])
            self.assertEqual(len(set(names)), len(names))
            self.assertEqual(
                hashlib.sha256('\n'.join(sorted(names)).encode()).hexdigest(),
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
        declarations = re.compile(r'((?:#\[[^\n]*\]\s*)+)(?:async\s+)?fn\s+(\w+)')
        names = []
        for source in sources:
            for attributes, name in declarations.findall(source.read_text()):
                if re.search(r'#\[(?:tokio::)?test(?:\([^]]*\))?\]', attributes) and 'target_os = "macos"' not in attributes:
                    names.append(name)
        self.assertGreater(len(names), 0)
        self.assertIn('dropping_a_held_account_lease_releases_capacity', names)
        self.assertIn('vendor_stated_reset_is_preserved_beyond_estimated_backoff', names)
        self.assertIn('all_cooling_after_a_limit_releases_the_guard_and_reports_the_limit', names)
        self.assertEqual(len(names), len(set(names)))
        self.assertEqual(len(names), module.CONSOLIDATED_TESTS['agents'][1])
        self.assertEqual(
            hashlib.sha256('\n'.join(sorted(names)).encode()).hexdigest(),
            module.EXPECTED_NAME_DIGESTS['agents'],
        )

    def test_reduced_inventory_without_commit_row_actions_is_rejected(self):
        with self.assertRaisesRegex(ValueError, 'commit row tests differ'):
            module.assert_restored_commit_row_tests([])

    def test_restored_inventory_requires_every_original_test(self):
        names = [f'commit_row_actions::{name}' for name in module.RESTORED_COMMIT_ROW_TESTS]
        self.assertEqual(len(names), 15)
        module.assert_restored_commit_row_tests(names)
        with self.assertRaisesRegex(ValueError, 'commit row tests differ'):
            module.assert_restored_commit_row_tests(names[1:])

    def test_new_workspace_runtime_test_name_changes_the_inventory_digest(self):
        name = 'branch_hygiene::cleanup_plan_keeps_patch_and_tree_equivalent_landed_branches'
        listing = f'{name}: test\n\n1 test, 0 benchmarks\n'
        empty_digest = hashlib.sha256(b'').hexdigest()
        with mock.patch.object(module, 'cargo', return_value=listing):
            with mock.patch.dict(module.EXPECTED_NAME_DIGESTS, {'workspace-runtime': empty_digest}):
                with self.assertRaisesRegex(ValueError, 'discovered test names differ'):
                    module.assert_discovered(
                        'workspace-runtime', 'workspace_runtime_integration', 1,
                    )

    def test_renamed_push_test_is_approved_by_the_inventory_digest(self):
        name = 'help::push_help_describes_source_and_destination'
        listing = f'{name}: test\n\n1 test, 0 benchmarks\n'
        digest = hashlib.sha256(name.rsplit('::', 1)[-1].encode()).hexdigest()
        with mock.patch.object(module, 'cargo', return_value=listing):
            with mock.patch.dict(module.EXPECTED_NAME_DIGESTS, {'gitvane-cli': digest}):
                with redirect_stdout(io.StringIO()) as output:
                    module.assert_discovered('gitvane-cli', 'gitvane_cli_integration', 1)
                self.assertIn('gitvane-cli discovered 1 tests', output.getvalue())

    def test_removed_graph_test_changes_the_git_engine_inventory_digest(self):
        graph_name = 'graph_pages::filtered_graph_without_matching_direct_parents_draws_no_edges'
        restored = [f'commit_row_actions::{name}' for name in module.RESTORED_COMMIT_ROW_TESTS]
        required = list(module.REQUIRED_TEST_NAMES['git-engine'])
        names = [*restored, *required, graph_name]
        approved = sorted(name.rsplit('::', 1)[-1] for name in [*required, graph_name])
        digest = hashlib.sha256('\n'.join(approved).encode()).hexdigest()
        listing = '\n'.join(f'{name}: test' for name in names)
        listing += f'\n\n{len(names)} tests, 0 benchmarks\n'
        with mock.patch.object(module, 'cargo', return_value=listing):
            with mock.patch.dict(module.EXPECTED_NAME_DIGESTS, {'git-engine': digest}):
                with redirect_stdout(io.StringIO()) as output:
                    module.assert_discovered('git-engine', 'git_engine_integration', len(names))
                self.assertIn(f'git-engine discovered {len(names)} tests', output.getvalue())
        names[-1] = 'graph_pages::first_page_parent_does_not_scan_a_resolved_unrelated_branch'
        listing = '\n'.join(f'{name}: test' for name in names)
        listing += f'\n\n{len(names)} tests, 0 benchmarks\n'
        with mock.patch.object(module, 'cargo', return_value=listing):
            with mock.patch.dict(module.EXPECTED_NAME_DIGESTS, {'git-engine': digest}):
                with self.assertRaisesRegex(ValueError, 'discovered test names differ'):
                    module.assert_discovered('git-engine', 'git_engine_integration', len(names))

    def test_store_inventory_matches_the_merged_modules(self):
        root = Path(__file__).resolve().parents[3]
        main = root / 'crates/store/tests/store/main.rs'
        modules = re.findall(r'#\[path = "([^"]+)"\]\s*mod\s+\w+;', main.read_text())
        declarations = re.compile(r'((?:#\[[^\n]*\]\s*)+)(?:async\s+)?fn\s+(\w+)')
        names = []
        for relative in modules:
            source = (main.parent / relative).read_text()
            for attributes, name in declarations.findall(source):
                if not re.search(r'#\[(?:tokio::)?test(?:\([^]]*\))?\]', attributes):
                    continue
                if 'target_os = "macos"' not in attributes:
                    names.append(name)
        self.assertGreaterEqual(len(names), 598)
        self.assertIn('model_account_pool_migration_preserves_existing_agent_runs', names)
        self.assertIn('restored_large_invalid_head_backlog_prunes_in_bounded_batches', names)
        self.assertIn('concurrent_admissions_share_one_durable_output_slot', names)
        self.assertIn('rejected_marker_migration_from_schema_two_round_trips', names)
        self.assertIn('rejected_markers_and_advisories_match_normalized_registry_names', names)
        self.assertIn('rejected_marker_bound_refuses_publication_without_replacing_corpus', names)
        self.assertIn('equivalent_raw_marker_names_publish_one_identifier', names)
        self.assertIn('normalized_name_migration_deduplicates_full_range_payload', names)
        self.assertIn('normalized_name_migration_invalidates_over_limit_ecosystem_for_refetch', names)
        self.assertIn('normalized_name_migration_down_clears_derived_corpus', names)
        self.assertIn('corpus_budget_stops_grouping_before_consuming_the_iterator', names)
        self.assertEqual(len(names), module.CONSOLIDATED_TESTS['store'][1])
        self.assertEqual(
            hashlib.sha256('\n'.join(sorted(names)).encode()).hexdigest(),
            module.EXPECTED_NAME_DIGESTS['store'],
        )

    def test_gitvane_cli_inventory_matches_the_merged_modules(self):
        root = Path(__file__).resolve().parents[3]
        main = root / 'crates/cli/tests/cli/main.rs'
        modules = re.findall(r'#\[path = "([^"]+)"\]\s*mod\s+\w+;', main.read_text())
        declarations = re.compile(r'((?:#\[[^\n]*\]\s*)+)(?:async\s+)?fn\s+(\w+)')
        names = []
        for relative in modules:
            source = (main.parent / relative).read_text()
            for attributes, name in declarations.findall(source):
                if not re.search(r'#\[(?:tokio::)?test(?:\([^]]*\))?\]', attributes):
                    continue
                if 'target_os = "macos"' not in attributes:
                    names.append(name)
        self.assertGreaterEqual(len(names), 1)
        self.assertIn(
            'bind_provider_confirmation_uses_repository_identity_for_a_non_bare_checkout',
            names,
        )
        self.assertEqual(len(names), module.CONSOLIDATED_TESTS['gitvane-cli'][1])
        self.assertEqual(
            hashlib.sha256('\n'.join(sorted(names)).encode()).hexdigest(),
            module.EXPECTED_NAME_DIGESTS['gitvane-cli'],
        )

    def test_workspace_runtime_digest_covers_renamed_cleanup_and_new_specs(self):
        root = Path(__file__).resolve().parents[3]
        main = root / 'crates/workspace-runtime/tests/workspace-runtime/main.rs'
        modules = re.findall(r'#\[path = "([^"]+)"\]\s*mod\s+\w+;', main.read_text())
        declarations = re.compile(
            r'((?:#\[[^\n]*\]\s*)+)(?:async\s+)?fn\s+(\w+)'
        )
        names = []
        feature_names = []
        for relative in modules:
            source = (main.parent / relative).read_text()
            for match in declarations.finditer(source):
                attributes, name = match.groups()
                if not re.search(r'#\[(?:tokio::)?test(?:\([^]]*\))?\]', attributes):
                    continue
                if 'target_os = "macos"' in attributes:
                    continue
                feature_names.append(name)
                if 'feature = "lease-test-support"' not in attributes:
                    names.append(name)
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
        self.assertIn('unread_outputs_refuse_dispatch_at_retention_capacity', names)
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
        self.assertGreater(len(names), 0)
        self.assertIn('model_account_lease_releases_on_pause_resume_and_cancel', names)
        self.assertIn('model_account_lease_releases_on_completed_and_failed_processes', names)
        self.assertIn('all_cooling_model_accounts_refuse_dispatch_with_typed_state', names)
        self.assertEqual(len(names), module.CONSOLIDATED_TESTS['workspace-runtime'][1])
        self.assertEqual(len(feature_names), module.FEATURE_TESTS[3])
        self.assertEqual(
            hashlib.sha256('\n'.join(sorted(names)).encode()).hexdigest(),
            module.EXPECTED_NAME_DIGESTS['workspace-runtime'],
        )
        self.assertEqual(
            hashlib.sha256('\n'.join(sorted(feature_names)).encode()).hexdigest(),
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
