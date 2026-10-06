import ast
import importlib.util
import hashlib
import re
import unittest
from pathlib import Path
from unittest import mock


MODULE_PATH = Path(__file__).resolve().parents[1] / 'lane_population.py'
SPEC = importlib.util.spec_from_file_location('lane_population', MODULE_PATH)
assert SPEC is not None
assert SPEC.loader is not None
module = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(module)


class LanePopulationTests(unittest.TestCase):
    def test_agent_inventory_matches_linux_source(self):
        root = Path(__file__).resolve().parents[3]
        tests = root / 'crates/agents/tests/agents'
        main = (tests / 'main.rs').read_text()
        modules = re.findall(r'#\[path = "([^"]+)"\]\s*mod\s+\w+;', main)
        files = [(tests / module).resolve() for module in modules]
        self.assertIn('mod linux_backend;', main)
        files.append(tests / 'linux_backend.rs')
        self.assertEqual(len(files), 9)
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
        self.assertIn('protocol_backend_requires_ack_before_execution', names)
        self.assertIn('protocol_backend_setsid_descendant_blocks_release_until_vm_stop', names)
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
        self.assertEqual(len(names), 25)
        self.assertIn(('agents', 'cli_driver', 25), module.ADDITIONAL_TESTS)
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
        self.assertEqual(module.CONSOLIDATED_TESTS['git-engine'], ('git_engine_integration', 1956))
        self.assertEqual(module.CONSOLIDATED_TESTS['agents'], ('agents_integration', 138))
        self.assertEqual(module.FILTERED_TESTS['git-engine'][1], 1955)
        self.assertEqual(module.CONSOLIDATED_TESTS['gitvane-core'], ('issue_tracker_origin', 22))
        self.assertEqual(
            module.ADDITIONAL_TESTS,
            (
                ('gitvane-core', 'stack_land', 26),
                ('gitvane-core', 'stack_import_binding', 23),
                ('agents', 'process', 33),
                ('agents', 'cli_driver', 25),
                ('agents', 'run_output', 8),
                ('daemon-binding', 'worker_binding', 30),
                ('gitvane-daemon', 'daemon_unit', 29),
                ('gitvane-daemon', 'owned_process', 17),
            ),
        )
        source = Path(__file__).resolve().parents[3] / 'crates/gitvane-core/tests/stack_land.rs'
        names = re.findall(
            r'#\[(?:tokio::)?test(?:\([^]]*\))?\]\s*(?:async\s+)?fn\s+(\w+)',
            source.read_text(),
        )
        self.assertEqual(len(names), 26)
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
        self.assertEqual(module.CONSOLIDATED_TESTS['store'], ('store_integration', 743))
        self.assertEqual(module.EXPECTED_NAME_DIGESTS['store'], '209a9f30b8169d9ce545b9b1b0022f57c9eea51ddaa0d1ad07b0d2f4f65ff773')
        self.assertEqual(module.FILTERED_TESTS['store'], ('an_app_data_directory_owned_by_another_user_is_refused', 742))
        source = Path(__file__).resolve().parents[3] / 'crates/gitvane-core/tests/issue_tracker_origin.rs'
        self.assertEqual(len(module.DECLARED_TEST.findall(source.read_text())), 22)
        self.assertEqual(module.CONSOLIDATED_TESTS['ngg'], ('ngg_integration', 446))
        self.assertEqual(module.EXPECTED_NAME_DIGESTS['ngg'], '2619f69f87d4ea7ecb6f3dc35be64ef0dbc7c51d98e5be06891f23f8e19e8633')
        self.assertEqual(module.CONSOLIDATED_TESTS['providers'], ('providers_integration', 747))
        self.assertEqual(module.EXPECTED_NAME_DIGESTS['providers'], '7ea487fe15ecda1452648fb21d01612c83ffe6308a7ecedde56ebaf83c2fdf34')
        self.assertEqual(module.CONSOLIDATED_TESTS['shared-errors'], ('shared_errors_integration', 21))
        self.assertEqual(module.EXPECTED_NAME_DIGESTS['shared-errors'], '921fe0ae6688aac6567a6eb75af3eb1603d5792b67f2805e58ec3988702e0093')
        self.assertEqual(module.CONSOLIDATED_TESTS['workspace-runtime'], ('workspace_runtime_integration', 441))
        self.assertEqual(module.FEATURE_TESTS, ('workspace-runtime', 'workspace_runtime_integration', 'lease-test-support', 459))
        self.assertEqual(module.CONSOLIDATED_TESTS['shared-types'], ('shared_types_integration', 372))
        self.assertEqual(module.EXPECTED_NAME_DIGESTS['shared-types'], 'd0ac0000219ff185769e59e30fab7e3523bbeca91ab8f1be93fbe30383a9fd8c')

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
        self.assertEqual(len(names), 17)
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
        self.assertEqual(discovered.call_count, 21)
        self.assertEqual(
            discovered.call_args_list[0].args,
            ('git-engine', 'git_engine_integration', 1956),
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
            ('providers', 'crates/providers/tests/providers/main.rs', 47),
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
                module.assert_discovered('gitvane-cli', 'gitvane_cli_integration', 1)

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
                module.assert_discovered('git-engine', 'git_engine_integration', len(names))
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
        self.assertIn('restored_large_invalid_head_backlog_prunes_in_bounded_batches', names)
        self.assertIn('concurrent_admissions_share_one_durable_output_slot', names)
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
        self.assertIn('global_approval_does_not_expand_the_run_catalog', names)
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

    def test_git_engine_inventory_matches_linux_source(self):
        main = Path(__file__).resolve().parents[3] / 'crates/git-engine/tests/git-engine/main.rs'
        modules = re.findall(r'#\[path = "([^"]+)"\]\s*(?:pub\s+)?mod\s+(\w+);', main.read_text())
        self.assertGreater(len(modules), 0)
        declarations = re.compile(r'((?:#\[[^\n]*\]\s*)+)(?:pub\s+)?(?:async\s+)?fn\s+(\w+)')
        names = []
        for relative, module_name in modules:
            source = (main.parent / relative).resolve()
            sources = [source]
            if module_name == 'stack_restack':
                nested = re.findall(
                    r'#\[path = "([^"]+)"\]\s*mod\s+\w+;', source.read_text(),
                )
                self.assertGreater(len(nested), 0)
                sources.extend(source.parent / path for path in nested)
            for path in sources:
                for attributes, name in declarations.findall(path.read_text()):
                    if not re.search(r'#\[(?:tokio::)?test(?:\([^]]*\))?\]', attributes):
                        continue
                    if 'cfg(target_os = "macos")' in attributes:
                        continue
                    names.append((module_name, name))
        self.assertGreater(len(names), 0)
        self.assertEqual(len(names), len(set(names)))
        self.assertEqual(len(names), module.CONSOLIDATED_TESTS['git-engine'][1])
        skipped, filtered_count = module.FILTERED_TESTS['git-engine']
        self.assertEqual(sum(name == skipped for _, name in names), 1)
        self.assertEqual(len(names) - 1, filtered_count)
        baseline = sorted(name for module_name, name in names if module_name != 'commit_row_actions')
        self.assertEqual(
            hashlib.sha256('\n'.join(baseline).encode()).hexdigest(),
            module.EXPECTED_NAME_DIGESTS['git-engine'],
        )
