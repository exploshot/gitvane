import importlib.util
import json
import os
import sys
import unittest
from pathlib import Path
from unittest.mock import patch


SOURCE = Path(__file__).resolve().parents[1] / 'auto_fast.py'
sys.path.insert(0, str(SOURCE.parent))
SPEC = importlib.util.spec_from_file_location('auto_fast', SOURCE)
auto_fast = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(auto_fast)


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


if __name__ == '__main__':
    unittest.main()
