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


if __name__ == '__main__':
    unittest.main()
