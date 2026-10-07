import importlib.util
import json
import os
import sys
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch


SOURCE = Path(__file__).resolve().parents[1] / 'auto_fast.py'
sys.path.insert(0, str(SOURCE.parent))
SPEC = importlib.util.spec_from_file_location('auto_fast', SOURCE)
auto_fast = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(auto_fast)
FULL_SOURCE = SOURCE.with_name('auto_fast_full.py')
FULL_SPEC = importlib.util.spec_from_file_location('auto_fast_full', FULL_SOURCE)
auto_fast_full = importlib.util.module_from_spec(FULL_SPEC)
FULL_SPEC.loader.exec_module(auto_fast_full)


class AutoFastTests(unittest.TestCase):
    def test_fast_probe_uses_shared_pinned_ssh_bootstrap(self):
        self.assertIs(auto_fast.ssh_smoke.ssh_arguments, sys.modules['ssh_smoke'].ssh_arguments)
        command = auto_fast.ssh_smoke.ssh_arguments(Path('/key'), Path('/hosts'))
        self.assertIn('StrictHostKeyChecking=yes', command)
        self.assertIn('UserKnownHostsFile=/hosts', command)
        self.assertIn('IdentitiesOnly=yes', command)

    def test_fixture_contract_requires_both_populated_repositories(self):
        self.assertEqual(set(auto_fast.EXPECTED_FIXTURES), {'small', 'medium'})
        manifests = []
        for name, fields in auto_fast.EXPECTED_FIXTURES.items():
            manifest = {'scale': name, 'head': 'a' * 40, **fields}
            manifests.append(auto_fast.assert_manifest(name, json.dumps(manifest)))
        self.assertGreater(len(manifests), 0)
        self.assertEqual(len(manifests), len(auto_fast.EXPECTED_FIXTURES))
        self.assertTrue(all(manifest['commits'] > 0 for manifest in manifests))

    def test_fixture_contract_rejects_missing_population(self):
        fields = auto_fast.EXPECTED_FIXTURES['medium'].copy()
        fields['commits'] = 0
        with self.assertRaisesRegex(RuntimeError, 'shape mismatch'):
            auto_fast.assert_manifest('medium', json.dumps({'scale': 'medium', 'head': 'a' * 40, **fields}))

    def test_fixture_contract_rejects_wrong_scale_and_missing_head(self):
        with self.assertRaisesRegex(RuntimeError, 'invalid manifest'):
            auto_fast.assert_manifest('small', json.dumps({'scale': 'medium'}))
        with self.assertRaisesRegex(RuntimeError, 'no commit HEAD'):
            auto_fast.assert_manifest('small', json.dumps({'scale': 'small', **auto_fast.EXPECTED_FIXTURES['small']}))

    def test_process_audit_requires_runtime_population_and_detects_orphans(self):
        with patch.object(auto_fast, 'process_names', return_value=[]):
            with self.assertRaisesRegex(RuntimeError, 'did not observe'):
                auto_fast.assert_clean_processes()
        with patch.object(auto_fast, 'process_names', return_value=[(os.getpid(), 'python3'), (42, 'sshd')]):
            with patch.object(auto_fast.time, 'monotonic', side_effect=[0, auto_fast.PROCESS_AUDIT_TIMEOUT_SECONDS]):
                with self.assertRaisesRegex(RuntimeError, r"E2E processes remain: \[\(42, 'sshd'\)\]"):
                    auto_fast.assert_clean_processes()
        with patch.object(auto_fast, 'process_names', return_value=[(os.getpid(), 'python3')]):
            auto_fast.assert_clean_processes()

    def test_process_audit_waits_for_connection_child_after_listener_exits(self):
        running = [(os.getpid(), 'python3'), (42, 'sshd')]
        exited = [(os.getpid(), 'python3')]
        with patch.object(auto_fast, 'process_names', side_effect=[running, exited]) as names:
            with patch.object(auto_fast.time, 'sleep') as sleep:
                auto_fast.assert_clean_processes()
        self.assertEqual(names.call_count, 2)
        sleep.assert_called_once_with(auto_fast.PROCESS_AUDIT_POLL_SECONDS)

    def test_auto_fast_completes_both_scales_under_60_seconds(self):
        manifests = {
            name: {'scale': name, 'head': 'a' * 40, **fields}
            for name, fields in auto_fast.EXPECTED_FIXTURES.items()
        }
        self.assertEqual(set(manifests), {'small', 'medium'})
        with patch.object(auto_fast_full.tempfile, 'TemporaryDirectory') as temporary:
            temporary.return_value.__enter__.return_value = '/tmp/gitvane-fast-test'
            with patch.object(auto_fast_full, 'configure_ssh', return_value=Path('/tmp/key')):
                with patch.object(auto_fast_full, 'configure_runtime_ssh'):
                    with patch.object(auto_fast_full.drivers, 'DockerDriver') as driver_type:
                        driver = driver_type.return_value
                        driver.ssh_port.return_value = 49152
                        driver.exec.side_effect = [
                            'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJv1234567890abcdefghijklmnop',
                            '', '', json.dumps(manifests['small']),
                            json.dumps(manifests['medium']),
                        ]
                        calls = []

                        def command(argv, deadline, check=True):
                            calls.append(argv)
                            if argv[0] == 'ssh':
                                return SimpleNamespace(stdout=json.dumps(manifests[argv[-2]]), returncode=0)
                            if argv[:2] == ['docker', 'ps']:
                                return SimpleNamespace(stdout='', returncode=0)
                            return SimpleNamespace(stdout='', returncode=0)

                        with patch.object(auto_fast_full, 'command', side_effect=command):
                            with patch.object(auto_fast_full, 'run_ui', return_value={
                                    'kind': 'complete', 'selected': ['small', 'medium']}) as ui:
                                with patch.object(Path, 'is_file', return_value=True):
                                    with patch.object(auto_fast_full.os, 'access', return_value=True):
                                        report = auto_fast_full.run_fast(Path('/tmp/fixtures'), Path('/tmp/app'))
        self.assertEqual(set(report['manifests']), {'small', 'medium'})
        self.assertTrue(all(item['commits'] > 0 for item in report['manifests'].values()))
        self.assertLess(report['elapsedSeconds'], auto_fast_full.RUNTIME_BUDGET_SECONDS)
        self.assertEqual(report['orphans'], [])
        self.assertEqual(report['ui']['selected'], ['small', 'medium'])
        self.assertEqual([call[-2] for call in calls if call[0] == 'ssh'], ['small', 'medium'])
        ui.assert_called_once()
        driver.delete.assert_called_once()

    def test_fast_container_audit_rejects_orphan(self):
        name = 'gitvane-e2e-012345abcdef'
        with patch.object(auto_fast_full, 'command', return_value=SimpleNamespace(stdout=name, returncode=0)):
            with self.assertRaisesRegex(RuntimeError, 'container remains'):
                auto_fast_full.audit_container(name, 100)

    def test_fast_ui_checks_ipc_and_both_visible_repositories(self):
        entries = [{'name': name, 'isGitRepository': True} for name in auto_fast.EXPECTED_FIXTURES]
        result = {
            'kind': 'complete',
            'selected': ['small', 'medium'],
            'listing': {'path': auto_fast_full.GUEST_FIXTURE_ROOT, 'entries': entries},
        }
        driver = Mock()
        driver.request.side_effect = [{'ready': True}, {'kind': 'pending'}, result]
        connection = Mock()
        process = Mock()
        with patch.object(auto_fast_full.auto_scale_ui, 'load_bridge', return_value=Mock()):
            with patch.object(auto_fast_full.auto_scale_ui, 'rotate_private_token', return_value='a' * 64):
                with patch.object(auto_fast_full.subprocess, 'Popen', return_value=process):
                    with patch.object(auto_fast_full, 'wait_for_bridge', return_value=(connection, driver)):
                        with patch.object(auto_fast_full, 'stop_app') as stop:
                            observed = auto_fast_full.run_ui(Path('/tmp/app'), Path('/tmp/home'), 49152,
                                                             auto_fast_full.time.monotonic() + 1)
        self.assertEqual(observed, result)
        self.assertEqual(driver.request.call_count, 3)
        self.assertIn('auto_fast_browser.js', str(auto_fast_full.BROWSER_PROBE))
        self.assertIn('gitvaneFastProbe.start', driver.request.call_args_list[1].args[1]['script'])
        connection.close.assert_called_once()
        stop.assert_called_once_with(process)


if __name__ == '__main__':
    unittest.main()
