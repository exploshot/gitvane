import importlib.util
import os
from pathlib import Path
import socket
import struct
import tempfile
import threading
import unittest
from unittest import mock


SCRIPT = Path(__file__).resolve().parents[1] / 'tailnet_ci.py'
SPEC = importlib.util.spec_from_file_location('tailnet_ci', SCRIPT)
tailnet_ci = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(tailnet_ci)


class TailnetCiTests(unittest.TestCase):
    def test_start_uses_rootless_userspace_daemon(self):
        with tempfile.TemporaryDirectory() as directory:
            environment = {'RUNNER_TEMP': directory, 'TS_OAUTH_SECRET': 'test-secret'}
            with mock.patch.dict(os.environ, environment), \
                    mock.patch.object(tailnet_ci, 'install_binaries'), \
                    mock.patch.object(tailnet_ci, 'wait_for_daemon'), \
                    mock.patch.object(tailnet_ci.subprocess, 'Popen') as launch, \
                    mock.patch.object(tailnet_ci.subprocess, 'run') as command:
                launch.return_value.pid = 123
                command.return_value.returncode = 0
                tailnet_ci.start('gha-test-run', None)
            daemon = launch.call_args.args[0]
            self.assertIn('--tun=userspace-networking', daemon)
            self.assertIn('--state=mem:', daemon)
            self.assertIn('--socks5-server=127.0.0.1:1055', daemon)
            self.assertIn('--outbound-http-proxy-listen=127.0.0.1:1055', daemon)
            self.assertNotIn('sudo', daemon)
            connection = command.call_args.args[0]
            self.assertIn('--accept-dns=false', connection)
            self.assertIn('--advertise-tags=tag:ci', connection)
            self.assertIn('--authkey=test-secret?preauthorized=true&ephemeral=true', connection)
            self.assertNotIn('sudo', connection)

    def test_start_exposes_local_bridge_for_tailnet_engine(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / 'github-env'
            environment = {'RUNNER_TEMP': directory, 'GITHUB_ENV': str(output),
                           'TS_OAUTH_SECRET': 'test-secret'}
            processes = [mock.Mock(pid=123), mock.Mock(pid=124)]
            with mock.patch.dict(os.environ, environment), \
                    mock.patch.object(tailnet_ci, 'install_binaries'), \
                    mock.patch.object(tailnet_ci, 'wait_for_daemon'), \
                    mock.patch.object(tailnet_ci, 'wait_for_bridge'), \
                    mock.patch.object(tailnet_ci.subprocess, 'Popen', side_effect=processes) as launch, \
                    mock.patch.object(tailnet_ci.subprocess, 'run') as command:
                command.return_value.returncode = 0
                tailnet_ci.start('gha-test-run',
                                 'tcp://internal-host.example:1234')
            self.assertEqual(output.read_text(),
                             '_EXPERIMENTAL_DAGGER_RUNNER_HOST=tcp://127.0.0.1:12340\n')
            self.assertEqual(launch.call_count, 2)
            self.assertEqual(launch.call_args.args[0][-2:],
                             ['internal-host.example', '1234'])

    def test_engine_target_rejects_public_or_non_tailnet_destinations(self):
        self.assertEqual(tailnet_ci.engine_target('tcp://192.0.2.147:1234'),
                         ('192.0.2.147', 1234, False))
        self.assertEqual(tailnet_ci.engine_target(
            'tcp://internal-host.example:1234'),
            ('internal-host.example', 1234, True))
        for address in ('tcp://8.8.8.8:1234', 'tcp://localhost:1234',
                        'http://192.0.2.147:1234', 'tcp://192.0.2.147:1234/path'):
            with self.subTest(address=address), self.assertRaises(ValueError):
                tailnet_ci.engine_target(address)

    def test_socks_connection_routes_tailnet_name_through_proxy(self):
        with socket.socket() as listener:
            listener.bind(('127.0.0.1', 0))
            listener.listen()
            seen = []

            def proxy():
                connection, _ = listener.accept()
                with connection:
                    seen.append(tailnet_ci.receive_exact(connection, 3))
                    connection.sendall(b'\x05\x00')
                    prefix = tailnet_ci.receive_exact(connection, 5)
                    length = prefix[4]
                    host = tailnet_ci.receive_exact(connection, length)
                    port = tailnet_ci.receive_exact(connection, 2)
                    seen.extend((prefix[:4], host, port))
                    connection.sendall(b'\x05\x00\x00\x01\x7f\x00\x00\x01\x00\x00')
                    connection.sendall(tailnet_ci.receive_exact(connection, 4))

            worker = threading.Thread(target=proxy)
            worker.start()
            with mock.patch.object(tailnet_ci, 'SOCKS_PORT', listener.getsockname()[1]):
                with tailnet_ci.socks_connection(
                        'internal-host.example', 1234) as connection:
                    connection.sendall(b'ping')
                    self.assertEqual(tailnet_ci.receive_exact(connection, 4), b'ping')
            worker.join(timeout=5)
            self.assertFalse(worker.is_alive())
            self.assertEqual(seen, [b'\x05\x01\x00', b'\x05\x01\x00\x03',
                                    b'internal-host.example',
                                    struct.pack('!H', 1234)])

    def test_engine_relay_forwards_bidirectional_bytes(self):
        with socket.socket() as listener:
            listener.bind(('127.0.0.1', 0))
            listener.listen()

            def proxy():
                connection, _ = listener.accept()
                with connection:
                    tailnet_ci.receive_exact(connection, 3)
                    connection.sendall(b'\x05\x00')
                    prefix = tailnet_ci.receive_exact(connection, 5)
                    tailnet_ci.receive_exact(connection, prefix[4] + 2)
                    connection.sendall(b'\x05\x00\x00\x01\x7f\x00\x00\x01\x00\x00')
                    self.assertEqual(tailnet_ci.receive_exact(connection, 4), b'ping')
                    connection.sendall(b'pong')

            server = threading.Thread(target=proxy)
            server.start()
            client, downstream = socket.socketpair()
            with client, mock.patch.object(tailnet_ci, 'SOCKS_PORT', listener.getsockname()[1]):
                worker = threading.Thread(target=tailnet_ci.relay,
                                          args=(downstream,
                                                'internal-host.example', 1234))
                worker.start()
                client.sendall(b'ping')
                client.shutdown(socket.SHUT_WR)
                self.assertEqual(tailnet_ci.receive_exact(client, 4), b'pong')
            worker.join(timeout=5)
            server.join(timeout=5)
            self.assertFalse(worker.is_alive())
            self.assertFalse(server.is_alive())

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
