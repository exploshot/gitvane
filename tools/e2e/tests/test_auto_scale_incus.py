import importlib.util
import sys
import unittest
from pathlib import Path
from unittest.mock import Mock


SOURCE = Path(__file__).resolve().parents[1] / 'auto_scale_incus.py'
sys.path.insert(0, str(SOURCE.parent))
SPEC = importlib.util.spec_from_file_location('auto_scale_incus', SOURCE)
auto_scale_incus = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(auto_scale_incus)


class AutoScaleIncusTests(unittest.TestCase):
    def test_scale_fixture_uses_read_only_mounts_and_deletes_vm(self):
        client = Mock()
        auto_scale_incus.run(client, 'ssh-ed25519 AAAA fixture',
                             '/srv/nixpkgs', '/srv/e2e_fixtures')
        self.assertEqual(client.create.call_args.kwargs['mounts'], {
            'nixpkgs': ('/srv/nixpkgs', '/nixpkgs'),
            'fixture': ('/srv/e2e_fixtures', '/e2e_fixtures'),
        })
        commands = [call.args[1] for call in client.exec.call_args_list]
        fixture = ['/e2e_fixtures', 'large', '/nixpkgs',
                   '/var/tmp/gitvane-e2e-scale/large.git']
        self.assertIn(fixture, commands)
        fixture_call = next(call for call in client.exec.call_args_list if call.args[1] == fixture)
        self.assertEqual(fixture_call.kwargs['timeout'], auto_scale_incus.SCALE_EXEC_TIMEOUT_SECONDS)
        self.assertTrue(any('gitvane-e2e-fixture.json' in ' '.join(command)
                            for command in commands))
        self.assertTrue(any('.gitvane-stage-' in ' '.join(command)
                            for command in commands))
        client.delete.assert_called_once_with(client.create.call_args.args[0])

    def test_scale_fixture_deletes_vm_after_fixture_failure(self):
        client = Mock()
        client.exec.side_effect = [None, None, None, None, RuntimeError('fixture failed')]
        with self.assertRaisesRegex(RuntimeError, 'fixture failed'):
            auto_scale_incus.run(client, 'ssh-ed25519 AAAA fixture',
                                 '/srv/nixpkgs', '/srv/e2e_fixtures')
        client.delete.assert_called_once()


if __name__ == '__main__':
    unittest.main()
