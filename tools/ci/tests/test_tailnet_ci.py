import importlib.util
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock


SCRIPT = Path(__file__).resolve().parents[1] / 'tailnet_ci.py'
SPEC = importlib.util.spec_from_file_location('tailnet_ci', SCRIPT)
tailnet_ci = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(tailnet_ci)


class TailnetCiTests(unittest.TestCase):
    def test_start_uses_rootless_userspace_daemon(self):
        with tempfile.TemporaryDirectory() as directory:
            environment = {'RUNNER_TEMP': directory, 'GITHUB_ENV': str(Path(directory) / 'github-env'),
                           'TS_OAUTH_SECRET': 'test-secret'}
            with mock.patch.dict(os.environ, environment), \
                    mock.patch.object(tailnet_ci, 'install_binaries'), \
                    mock.patch.object(tailnet_ci, 'wait_for_daemon'), \
                    mock.patch.object(tailnet_ci.subprocess, 'Popen') as launch, \
                    mock.patch.object(tailnet_ci.subprocess, 'run') as command:
                launch.return_value.pid = 123
                command.return_value.returncode = 0
                tailnet_ci.start('gha-test-run')
            daemon = launch.call_args.args[0]
            self.assertIn('--tun=userspace-networking', daemon)
            self.assertIn('--state=mem:', daemon)
            self.assertIn('--socks5-server=127.0.0.1:1055', daemon)
            self.assertIn('--outbound-http-proxy-listen=127.0.0.1:1055', daemon)
            self.assertNotIn('sudo', daemon)
            connection = command.call_args.args[0]
            self.assertIn('--accept-dns=true', connection)
            self.assertIn('--advertise-tags=tag:ci', connection)
            self.assertIn('--authkey=test-secret?preauthorized=true&ephemeral=true', connection)
            self.assertNotIn('sudo', connection)

    def test_start_exports_lease_proxy(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / 'github-env'
            environment = {'RUNNER_TEMP': directory, 'GITHUB_ENV': str(output),
                           'TS_OAUTH_SECRET': 'test-secret'}
            with mock.patch.dict(os.environ, environment), \
                    mock.patch.object(tailnet_ci, 'install_binaries'), \
                    mock.patch.object(tailnet_ci, 'wait_for_daemon'), \
                    mock.patch.object(tailnet_ci.subprocess, 'Popen') as launch, \
                    mock.patch.object(tailnet_ci.subprocess, 'run') as command:
                launch.return_value.pid = 123
                command.return_value.returncode = 0
                tailnet_ci.start('gha-test-run')
            self.assertEqual(output.read_text(),
                             'DAGGER_LEASE_PROXY=http://127.0.0.1:1055\n')

    def test_stop_survives_logout_timeout(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / 'tailnet-ci'
            root.mkdir()
            (root / 'tailscale').write_text('')
            (root / 'tailscaled.sock').write_text('')
            (root / 'tailscaled.pid').write_text('123')
            timeout = tailnet_ci.subprocess.TimeoutExpired('tailscale', 15)
            with mock.patch.dict(os.environ, {'RUNNER_TEMP': directory}), \
                    mock.patch.object(tailnet_ci.subprocess, 'run', side_effect=timeout), \
                    mock.patch.object(tailnet_ci.os, 'kill') as kill, \
                    mock.patch('builtins.print') as emit:
                tailnet_ci.stop()
            emit.assert_called_once_with(tailnet_ci.LOGOUT_TIMEOUT_WARNING)
            kill.assert_called_once_with(123, tailnet_ci.signal.SIGTERM)
            self.assertFalse((root / 'tailscaled.pid').exists())

    def test_archive_checksum_failure_blocks_install(self):
        response = mock.MagicMock()
        response.__enter__.return_value.read.return_value = b'untrusted archive'
        with tempfile.TemporaryDirectory() as directory:
            with mock.patch.object(tailnet_ci.urllib.request, 'urlopen', return_value=response):
                with self.assertRaisesRegex(ValueError, 'checksum mismatch'):
                    tailnet_ci.install_binaries(Path(directory))
            self.assertFalse((Path(directory) / 'tailscale').exists())
            self.assertFalse((Path(directory) / 'tailscaled').exists())

    def test_archive_download_retries_are_bounded(self):
        with tempfile.TemporaryDirectory() as directory:
            with mock.patch.object(tailnet_ci.urllib.request, 'urlopen',
                                   side_effect=OSError('download failed')) as download, \
                    mock.patch.object(tailnet_ci.time, 'sleep'):
                with self.assertRaisesRegex(OSError, 'download failed'):
                    tailnet_ci.install_binaries(Path(directory))
            self.assertEqual(download.call_count, tailnet_ci.DOWNLOAD_ATTEMPTS)


if __name__ == '__main__':
    unittest.main()
