import hashlib
import importlib.util
import json
import tempfile
import sys
import unittest
from pathlib import Path
from unittest.mock import MagicMock, Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_constants import PROTOCOL_VERSION


SOURCE = Path(__file__).resolve().parents[1] / 'auto_scale_push.py'
SPEC = importlib.util.spec_from_file_location('auto_scale_push', SOURCE)
auto_scale_push = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(auto_scale_push)


class ScalePushProbeTests(unittest.TestCase):
    def test_push_budget_includes_time_before_push_returns(self):
        with tempfile.TemporaryDirectory() as directory:
            repository = Path(directory) / 'scale.git'
            clock = [0]
            heads = iter(['old-head'] + ['new-head'] * auto_scale_push.SAMPLES)

            def checked(command, **kwargs):
                if 'symbolic-ref' in command:
                    return 'refs/heads/main'
                if 'hash-object' in command:
                    return 'empty-tree'
                if 'commit-tree' in command:
                    return 'new-head'
                if 'push' in command:
                    clock[0] += ((auto_scale_push.PUSH_BUDGET_MS + 1)
                                 * auto_scale_push.NANOSECONDS_PER_MILLISECOND)
                if 'rev-parse' in command:
                    return next(heads)
                return ''

            def wait_for_head(connection, welcome, grant, oid, sequence, expected_ref=None):
                if oid == 'old-head':
                    return 1, 1
                return clock[0] + auto_scale_push.NANOSECONDS_PER_MILLISECOND, sequence + 1

            with patch.object(auto_scale_push, 'checked', side_effect=checked):
                with patch.object(auto_scale_push, 'wait_for_head', side_effect=wait_for_head):
                    with patch.object(auto_scale_push.time, 'monotonic_ns',
                                      side_effect=lambda: clock[0]):
                        with self.assertRaisesRegex(RuntimeError, 'exceeded budget'):
                            auto_scale_push.measure(repository, Mock(), {}, {}, Path(directory))

    def test_measure_pushes_each_commit_and_waits_for_matching_daemon_event(self):
        with tempfile.TemporaryDirectory() as directory:
            repository = Path(directory) / 'scale.git'
            welcome = {'sessionId': 's' * 32, 'incarnation': 'i' * 32}
            grant = {'grantId': 'g' * 32}
            commands = []
            heads = ['old-head'] + [f'new-head-{index}'
                                    for index in range(auto_scale_push.SAMPLES)]
            next_commit = iter(heads[1:])
            def checked(command, **kwargs):
                commands.append(command)
                if 'symbolic-ref' in command:
                    return 'refs/heads/main'
                if 'hash-object' in command:
                    return 'empty-tree'
                if 'commit-tree' in command:
                    return next(next_commit)
                if 'rev-parse' in command:
                    return heads.pop(0)
                return ''
            with patch.object(auto_scale_push, 'checked', side_effect=checked):
                with patch.object(auto_scale_push, 'wait_for_head',
                                  side_effect=[(1000000, 1)]
                                  + [(2000000 + index, index + 2)
                                     for index in range(auto_scale_push.SAMPLES)]) as wait:
                    with patch.object(auto_scale_push.time, 'monotonic_ns', return_value=2000000):
                        samples = auto_scale_push.measure(repository, Mock(), welcome,
                                                          grant, Path(directory))
            pushes = [command for command in commands if 'push' in command]
            self.assertEqual(len(pushes), auto_scale_push.SAMPLES)
            self.assertEqual(len(samples), auto_scale_push.SAMPLES)
            self.assertEqual(wait.call_count, auto_scale_push.SAMPLES + 1)
            self.assertEqual(wait.call_args_list[0].args[3], 'old-head')
            self.assertEqual([entry.args[3] for entry in wait.call_args_list[1:]],
                             [f'new-head-{index}' for index in range(auto_scale_push.SAMPLES)])
            self.assertEqual([entry.args[5] for entry in wait.call_args_list[1:]],
                             ['refs/heads/main'] * auto_scale_push.SAMPLES)
            self.assertTrue(all(sample <= auto_scale_push.PUSH_BUDGET_MS for sample in samples))

    def test_matching_invalidation_requires_ref_change_and_exact_head(self):
        welcome = {'sessionId': 's' * 32, 'incarnation': 'i' * 32,
                   'protocolVersion': PROTOCOL_VERSION}
        grant = {'grantId': 'g' * 32}
        base = {'method': 'repository.invalidated', 'protocolVersion':
                PROTOCOL_VERSION, 'sessionId': welcome['sessionId'],
                'incarnation': welcome['incarnation'], 'grantId': grant['grantId'],
                'kind': 'changed', 'updatedRefs': ['refs/heads/main']}
        with patch.object(auto_scale_push, 'receive_json', side_effect=[
                {**base, 'sequence': '1', 'headOid': 'old'},
                {**base, 'sequence': '2', 'headOid': 'new'}]):
            received, sequence = auto_scale_push.wait_for_head(
                Mock(), welcome, grant, 'new', 0, 'refs/heads/main')
        self.assertGreater(received, 0)
        self.assertEqual(sequence, 2)
        with patch.object(auto_scale_push, 'receive_json', return_value={
                **base, 'sequence': '3', 'headOid': 'new', 'updatedRefs': []}):
            with self.assertRaisesRegex(RuntimeError, 'incomplete'):
                auto_scale_push.wait_for_head(
                    Mock(), welcome, grant, 'new', 2, 'refs/heads/main')

    def test_guest_binary_digest_is_checked_before_daemon_start(self):
        with tempfile.TemporaryDirectory() as directory:
            binary = Path(directory) / 'daemon'
            binary.write_bytes(b'wrong binary')
            with patch.object(auto_scale_push.subprocess, 'Popen') as launch:
                with self.assertRaisesRegex(RuntimeError, 'digest differs'):
                    auto_scale_push.run(binary, Path(directory), 'a' * 64, PROTOCOL_VERSION)
            launch.assert_not_called()

    def test_verified_binary_starts_daemon_and_stops_it_after_measurement(self):
        with tempfile.TemporaryDirectory() as directory:
            binary = Path(directory) / 'daemon'
            binary.write_bytes(b'release binary')
            digest = hashlib.sha256(binary.read_bytes()).hexdigest()
            process = Mock(pid=42, returncode=0)
            process.poll.return_value = None
            connection = MagicMock()
            catalog = {'grantId': 'g' * 32, 'repositoryPath': str(Path(directory))}
            identity = json.dumps({'product': 'gitvane-daemon',
                                   'protocolVersion': PROTOCOL_VERSION})
            with patch.object(auto_scale_push, 'checked', return_value=identity) as checked:
                with patch.object(auto_scale_push.subprocess, 'Popen', return_value=process) as launch:
                    with patch.object(auto_scale_push.Path, 'home', return_value=Path(directory)):
                        with patch.object(auto_scale_push.Path, 'exists', side_effect=[True, False]):
                            with patch.object(auto_scale_push, 'connect_daemon', return_value=(
                                    connection, {'sessionId': 's' * 32}, catalog)):
                                with patch.object(auto_scale_push, 'measure',
                                                  return_value=[1] * auto_scale_push.SAMPLES) as measure:
                                    with patch.object(auto_scale_push, 'close_daemon') as close:
                                        with patch.object(auto_scale_push.os, 'killpg') as kill:
                                            samples = auto_scale_push.run(
                                                binary, Path(directory), digest, PROTOCOL_VERSION)
            self.assertEqual(samples, [1] * auto_scale_push.SAMPLES)
            checked.assert_called_once_with([str(binary), '--probe'])
            self.assertEqual(launch.call_args.args[0][0], str(binary))
            measure.assert_called_once()
            close.assert_called_once_with(connection)
            kill.assert_called_once_with(42, auto_scale_push.signal.SIGTERM)
            process.communicate.assert_called_once()

    def test_close_handshake_is_sent_and_drained_until_the_daemon_hangs_up(self):
        connection = MagicMock()
        connection.recv.side_effect = [b'late event', b'']
        auto_scale_push.close_daemon(connection)
        sent = connection.sendall.call_args.args[0]
        self.assertEqual(sent[0], auto_scale_push.WEBSOCKET_FIN | auto_scale_push.WEBSOCKET_CLOSE)
        self.assertEqual(connection.recv.call_count, 2)

    def test_daemon_protocol_must_match_the_release_bundle_manifest(self):
        with tempfile.TemporaryDirectory() as directory:
            binary = Path(directory) / 'daemon'
            binary.write_bytes(b'release binary')
            digest = hashlib.sha256(binary.read_bytes()).hexdigest()
            identity = json.dumps({'product': 'gitvane-daemon',
                                   'protocolVersion': PROTOCOL_VERSION})
            with patch.object(auto_scale_push, 'checked', return_value=identity):
                with patch.object(auto_scale_push.subprocess, 'Popen') as launch:
                    with self.assertRaisesRegex(RuntimeError, 'expected daemon protocol'):
                        auto_scale_push.run(binary, Path(directory), digest,
                                            PROTOCOL_VERSION - 1)
            launch.assert_not_called()
