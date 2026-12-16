import base64
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest
from unittest import mock
from process_bounds import PROCESS_START_SECONDS

INPUTS = (
    'nix/guest-conflict-bundle-reader.py',
    'tools/**',
)


MODULE_PATH = Path(__file__).resolve().parents[3] / 'nix/guest-conflict-bundle-reader.py'
SPEC = importlib.util.spec_from_file_location('bundle_reader', MODULE_PATH)
assert SPEC is not None
assert SPEC.loader is not None
reader = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(reader)
BUNDLE_NAME = '.gitvane-conflict-bundle-' + 'a' * 64 + '.json'
OLD_STDIN_LIMIT = 256 * 1024
BOOTSTRAP = '''import importlib.util,re,sys
spec=importlib.util.spec_from_file_location('reader',sys.argv.pop(1))
module=importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
module.BUNDLE_PATH=re.compile(re.escape(sys.argv[1]))
module.main()
'''


def rpc(method, params, identifier=1, metadata=None):
    request = {'jsonrpc': '2.0', 'method': method, 'params': params}
    if identifier is not None:
        request['id'] = identifier
    if metadata is not None:
        request['params'] = {**params, '_meta': metadata}
    return json.dumps(request).encode() + b'\n'


class GuestConflictBundleReaderTests(unittest.TestCase):
    def test_subprocess_reconstructs_large_single_line_bundle_and_utf8(self):
        self.assert_large_bundle_reconstructed()

    def test_subprocess_reconstructs_large_bundle_with_claude_metadata(self):
        self.assert_large_bundle_reconstructed({
            'progressToken': 'bundle-read', 'claudecode/toolUseId': 'toolu_bundle'})

    def assert_large_bundle_reconstructed(self, metadata=None):
        payload = json.dumps({'path': 'é' * 4096, 'content': base64.b64encode(
            bytes(range(256)) * (OLD_STDIN_LIMIT // 256 + 1)).decode()},
            ensure_ascii=False, separators=(',', ':')).encode()
        self.assertGreater(len(payload), OLD_STDIN_LIMIT)
        self.assertNotIn(b'\n', payload)
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / BUNDLE_NAME
            path.write_bytes(payload)
            frames = [rpc('initialize', {'protocolVersion': reader.PROTOCOL_VERSION,
                       'capabilities': {}, 'clientInfo': {'name': 'test', 'version': '1'}},
                       metadata=metadata),
                      rpc('notifications/initialized', {}, identifier=None, metadata=metadata),
                      rpc('tools/list', {}, metadata=metadata), rpc('ping', {}, metadata=metadata)]
            count = 4095
            offsets = list(range(0, len(payload), count))
            self.assertGreater(len(offsets), 1)
            frames.extend(rpc('tools/call', {'name': 'read_chunk', 'arguments': {
                'offset': offset, 'count': count}}, metadata=metadata) for offset in offsets)
            frames.append(rpc('tools/call', {'name': 'read_chunk', 'arguments': {
                'offset': len(payload), 'count': 1}}, metadata=metadata))
            process = subprocess.run([sys.executable, '-I', '-c', BOOTSTRAP,
                                      str(MODULE_PATH), str(path), str(len(payload))],
                                     input=b''.join(frames), capture_output=True, timeout=PROCESS_START_SECONDS)
            self.assertEqual(process.returncode, 0, process.stderr)
            responses = [json.loads(line) for line in process.stdout.splitlines()]
            self.assertEqual(len(responses), len(offsets) + 4)
            self.assertEqual([tool['name'] for tool in responses[1]['result']['tools']], ['read_chunk'])
            chunks = [json.loads(response['result']['content'][0]['text']) for response in responses[3:]]
            reconstructed = b''.join(base64.b64decode(chunk['contentBase64'], validate=True) for chunk in chunks)
            self.assertEqual(reconstructed, payload)
            self.assertEqual(hashlib.sha256(reconstructed).digest(), hashlib.sha256(payload).digest())
            self.assertEqual(json.loads(reconstructed), json.loads(payload))
            self.assertEqual(chunks[-1], {'contentBase64': '', 'bytes': 0, 'nextOffset': len(payload), 'eof': True})
            self.assertTrue(any(base64.b64decode(chunk['contentBase64'])[-1:] == b'\xc3' for chunk in chunks))
            for offset, chunk in zip(offsets, chunks):
                self.assertLessEqual(chunk['bytes'], count)
                self.assertEqual(chunk['nextOffset'], min(offset + count, len(payload)))

    def test_protocol_metadata_preserves_method_results(self):
        methods = [('initialize', {'protocolVersion': reader.PROTOCOL_VERSION,
                    'capabilities': {}, 'clientInfo': {'name': 'test', 'version': '1'}}),
                   ('tools/list', {}), ('ping', {}),
                   ('tools/call', {'name': 'read_chunk', 'arguments': {'offset': 0, 'count': 1}})]
        baseline = io.BytesIO()
        reader.serve(-1, 0, io.BytesIO(b''.join(rpc(method, params) for method, params in methods)), baseline)
        baseline_responses = [json.loads(line) for line in baseline.getvalue().splitlines()]
        self.assertGreater(len(baseline_responses), 0)
        self.assertEqual(len(baseline_responses), len(methods))
        for response in baseline_responses:
            self.assertIn('result', response)
        metadata_cases = [{}, {'claudecode/toolUseId': 'toolu_bundle'},
                          {'progressToken': ''}, {'progressToken': 0}, {'progressToken': -1},
                          {'progressToken': 1.5}, {'vendor/opaque': {'value': [None, True, 'data']}}]
        checked_metadata = 0
        for metadata in metadata_cases:
            with self.subTest(metadata=metadata):
                frames = [rpc('notifications/initialized', {}, identifier=None, metadata=metadata)]
                frames.extend(rpc(method, params, metadata=metadata) for method, params in methods)
                output = io.BytesIO()
                reader.serve(-1, 0, io.BytesIO(b''.join(frames)), output)
                self.assertEqual(output.getvalue(), baseline.getvalue())
                checked_metadata += 1
        self.assertGreaterEqual(checked_metadata, 7)
        self.assertEqual(checked_metadata, len(metadata_cases))

    def test_invalid_metadata_is_rejected_before_reading_and_server_recovers(self):
        metadata_cases = [None, False, 0, 'opaque', [], {'progressToken': None},
                          {'progressToken': True}, {'progressToken': []}, {'progressToken': {}},
                          {'progressToken': float('nan')}, {'progressToken': float('inf')},
                          {'progressToken': float('-inf')}]
        frames = [rpc('tools/call', {'name': 'read_chunk', '_meta': metadata,
                  'arguments': {'offset': 0, 'count': 1}}, identifier=index)
                  for index, metadata in enumerate(metadata_cases)]
        valid = rpc('tools/call', {'name': 'read_chunk', 'arguments': {'offset': 0, 'count': 1}},
                    identifier=len(frames), metadata={'claudecode/toolUseId': 'toolu_bundle'})
        output = io.BytesIO()
        with mock.patch.object(reader.os, 'pread', return_value=b'a') as pread:
            reader.serve(1, 1, io.BytesIO(b''.join(frames) + valid), output)
            pread.assert_called_once_with(1, 1, 0)
            responses = [json.loads(line) for line in output.getvalue().splitlines()]
            self.assertGreater(len(responses), 1)
            self.assertEqual(len(responses), len(frames) + 1)
            for index, response in enumerate(responses[:-1]):
                self.assertEqual(response['id'], index)
                self.assertEqual(response['error']['code'], reader.INVALID_PARAMS)
            self.assertEqual(responses[-1]['id'], len(frames))
            chunk = json.loads(responses[-1]['result']['content'][0]['text'])
            self.assertEqual(base64.b64decode(chunk['contentBase64'], validate=True), b'a')

    def test_metadata_cannot_supply_arguments_or_bypass_frame_validation(self):
        metadata = {'name': 'read_chunk', 'arguments': {'offset': 0, 'count': 1},
                    'offset': 0, 'count': 1, 'path': '/etc/passwd'}
        params_cases = [{'name': 'read_chunk'}, {'arguments': {'offset': 0, 'count': 1}},
                        {'name': 'read_chunk', 'arguments': {}},
                        {'name': 'read_chunk', 'arguments': {'offset': 0, 'count': 1, '_meta': {}}},
                        {'name': 'read_chunk', 'arguments': {'offset': 0, 'count': 1}, 'path': '/etc/passwd'},
                        {'name': 'Read', 'arguments': {'offset': 0, 'count': 1}}]
        frames = [rpc('tools/call', params, metadata=metadata) for params in params_cases]
        output = io.BytesIO()
        with mock.patch.object(reader.os, 'pread', return_value=b'a') as pread:
            reader.serve(1, 1, io.BytesIO(b''.join(frames)), output)
            responses = [json.loads(line) for line in output.getvalue().splitlines()]
            self.assertGreater(len(responses), 0)
            self.assertEqual(len(responses), len(frames))
            for response in responses:
                self.assertEqual(response['error']['code'], reader.INVALID_PARAMS)
            duplicate = b'{"jsonrpc":"2.0","id":1,"method":"ping","params":{"_meta":{"progressToken":1,"progressToken":2}}}\n'
            output = io.BytesIO()
            reader.serve(1, 1, io.BytesIO(duplicate), output)
            self.assertEqual(json.loads(output.getvalue())['error']['code'], reader.INVALID_REQUEST)
            oversized = rpc('ping', {}, metadata={'vendor/opaque': 'x' * reader.MAX_FRAME_BYTES})
            self.assertGreater(len(oversized), reader.MAX_FRAME_BYTES)
            with self.assertRaises(ValueError):
                reader.serve(1, 1, io.BytesIO(oversized), io.BytesIO())
            output = io.BytesIO()
            reader.serve(1, 1, io.BytesIO(rpc('tools/call', {'name': 'read_chunk',
                         'arguments': {'offset': 0, 'count': 1}}, metadata=metadata)), output)
            chunk = json.loads(json.loads(output.getvalue())['result']['content'][0]['text'])
            self.assertEqual(base64.b64decode(chunk['contentBase64'], validate=True), b'a')
            pread.assert_called_once_with(1, 1, 0)

    def test_rejects_invalid_chunk_arguments(self):
        cases = [{}, {'offset': True, 'count': 1}, {'offset': 0, 'count': False},
                 {'offset': -1, 'count': 1}, {'offset': 4, 'count': 1},
                 {'offset': 0, 'count': 0}, {'offset': 0, 'count': 4097},
                 {'offset': 0.0, 'count': 1}, {'offset': '0', 'count': 1},
                 {'offset': 0, 'count': 1, 'path': '/etc/passwd'}]
        checked_arguments = 0
        for arguments in cases:
            with self.subTest(arguments=arguments), self.assertRaises(ValueError):
                reader.read_chunk(-1, 3, arguments)
            checked_arguments += 1
        self.assertGreaterEqual(checked_arguments, 10)
        self.assertEqual(checked_arguments, len(cases))

    def test_short_reads_and_interrupts_preserve_bytes(self):
        with mock.patch.object(reader.os, 'pread', side_effect=[InterruptedError(), b'a', b'bc']) as pread:
            chunk = reader.read_chunk(1, 3, {'offset': 0, 'count': 3})
        self.assertEqual(chunk['contentBase64'], 'YWJj')
        self.assertEqual(pread.call_count, 3)
        self.assertEqual(pread.call_args.args, (1, 2, 1))

    def test_premature_eof_is_error(self):
        with mock.patch.object(reader.os, 'pread', return_value=b''):
            output = io.BytesIO()
            reader.serve(1, 3, io.BytesIO(rpc('tools/call', {'name': 'read_chunk',
                         'arguments': {'offset': 0, 'count': 3}})), output)
        self.assertEqual(json.loads(output.getvalue())['error']['code'], reader.INTERNAL_ERROR)

    def test_descriptor_rejects_paths_sizes_symlinks_and_nonregular_files(self):
        paths = ['/etc/passwd', '/worktree/../' + BUNDLE_NAME,
                 '/worktree/' + BUNDLE_NAME + '/extra', '/worktree/.gitvane-conflict-bundle-x.json']
        checked_paths = 0
        for path in paths:
            with self.subTest(path=path), self.assertRaises(ValueError):
                reader.open_bundle(path, 0)
            checked_paths += 1
        self.assertGreaterEqual(checked_paths, 4)
        self.assertEqual(checked_paths, len(paths))
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / BUNDLE_NAME
            path.write_bytes(b'abc')
            with mock.patch.object(reader, 'BUNDLE_PATH', re.compile(re.escape(str(path)))):
                with self.assertRaises(ValueError):
                    reader.open_bundle(str(path), 4)
                with self.assertRaises(ValueError):
                    reader.open_bundle(str(path), True)
                descriptor = reader.open_bundle(str(path), 3)
                try:
                    path.unlink()
                    path.write_bytes(b'bad')
                    self.assertEqual(reader.read_chunk(descriptor, 3, {'offset': 0, 'count': 3})['contentBase64'], 'YWJj')
                finally:
                    os.close(descriptor)
                path.unlink()
                path.symlink_to('/etc/passwd')
                with self.assertRaises(OSError):
                    reader.open_bundle(str(path), 0)
                path.unlink()
                path.mkdir()
                with self.assertRaises(ValueError):
                    reader.open_bundle(str(path), 0)

    def test_malformed_frames_and_unknown_tools_fail_closed(self):
        frames = [b'not json\n', b'[]\n', b'{"jsonrpc":"2.0","jsonrpc":"2.0"}\n',
                  rpc('tools/call', {'name': 'Read', 'arguments': {}}),
                  rpc('tools/call', {'name': 'read_chunk', 'arguments': {}, 'path': '/etc/passwd'}),
                  rpc('tools/list', {'extra': True}), rpc('ping', {}, True)]
        output = io.BytesIO()
        reader.serve(-1, 0, io.BytesIO(b''.join(frames)), output)
        responses = [json.loads(line) for line in output.getvalue().splitlines()]
        self.assertGreaterEqual(len(responses), 7)
        self.assertEqual(len(responses), len(frames))
        for response in responses:
            self.assertIn('error', response)
        checked_frames = 0
        for frame in (b'x' * (reader.MAX_FRAME_BYTES + 1), b'{}'):
            with self.assertRaises(ValueError):
                reader.serve(-1, 0, io.BytesIO(frame), io.BytesIO())
            checked_frames += 1
        self.assertEqual(checked_frames, 2)

    def test_executable_rejects_untrusted_descriptor_arguments(self):
        cases = [[], ['/etc/passwd', '0'], ['/worktree/' + BUNDLE_NAME, '-1'],
                 ['/worktree/' + BUNDLE_NAME, 'true'], ['/worktree/' + BUNDLE_NAME, '0', 'extra']]
        checked_processes = 0
        for arguments in cases:
            process = subprocess.run([sys.executable, '-I', str(MODULE_PATH), *arguments],
                                     capture_output=True, timeout=PROCESS_START_SECONDS)
            self.assertNotEqual(process.returncode, 0)
            self.assertEqual(process.stdout, b'')
            checked_processes += 1
        self.assertGreaterEqual(checked_processes, 5)
        self.assertEqual(checked_processes, len(cases))


if __name__ == '__main__':
    unittest.main()
