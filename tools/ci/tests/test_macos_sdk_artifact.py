from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import importlib.util
from pathlib import Path
import tempfile
from threading import Thread
import unittest
from urllib.parse import parse_qs, urlparse


ROOT = Path(__file__).resolve().parents[1]
MODULE = ROOT / 'macos_sdk_artifact.py'
SPEC = importlib.util.spec_from_file_location('macos_sdk_artifact', MODULE)
artifact = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(artifact)


class RegistryHandler(BaseHTTPRequestHandler):
    blobs = {}
    manifests = {}

    def log_message(self, *_args):
        pass

    def send(self, status, body=b'', headers=None):
        self.send_response(status)
        for key, value in (headers or {}).items():
            self.send_header(key, value)
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        if self.command != 'HEAD':
            self.wfile.write(body)

    def do_HEAD(self):
        parts = urlparse(self.path).path.split('/')
        digest = parts[-1]
        self.send(200 if digest in self.blobs else 404)

    def do_POST(self):
        if self.path.endswith('/blobs/uploads/'):
            self.send(202, headers={'Location': '/upload/session'})
        else:
            self.send(404)

    def do_PUT(self):
        body = self.rfile.read(int(self.headers['Content-Length']))
        parsed = urlparse(self.path)
        if parsed.path == '/upload/session':
            digest = parse_qs(parsed.query).get('digest', [''])[0]
            if artifact.sha256(body) != digest:
                self.send(400)
                return
            self.blobs[digest] = body
            self.send(201)
        elif '/manifests/' in parsed.path:
            reference = parsed.path.rsplit('/', 1)[1]
            self.manifests[reference] = body
            self.manifests[artifact.sha256(body)] = body
            self.send(201)
        else:
            self.send(404)

    def do_GET(self):
        path = urlparse(self.path).path
        if '/manifests/' in path:
            body = self.manifests.get(path.rsplit('/', 1)[1])
            headers = {'Docker-Content-Digest': artifact.sha256(body)} if body is not None else None
        elif '/blobs/' in path:
            body = self.blobs.get(path.rsplit('/', 1)[1])
            headers = None
        else:
            body = None
            headers = None
        self.send(404 if body is None else 200, body or b'', headers)


class ArtifactTests(unittest.TestCase):
    def setUp(self):
        RegistryHandler.blobs = {}
        RegistryHandler.manifests = {}
        self.server = ThreadingHTTPServer(('127.0.0.1', 0), RegistryHandler)
        self.worker = Thread(target=self.server.serve_forever)
        self.worker.start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.worker.join)
        self.addCleanup(self.server.shutdown)
        self.registry = f'http://127.0.0.1:{self.server.server_port}'

    def test_sdk_publish_fetch_round_trip(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            sdk = root / 'sdk'
            (sdk / 'usr/include').mkdir(parents=True)
            (sdk / 'usr/lib').mkdir()
            (sdk / 'usr/include/stdio.h').write_bytes(b'SDK header')
            (sdk / 'usr/lib/libSystem.tbd').write_bytes(b'library')
            (sdk / 'usr/include/alias.h').symlink_to('stdio.h')
            digest = artifact.publish(self.registry, 'gitvane-macos-sdk', '15.0', sdk)
            self.assertRegex(digest, r'^sha256:[0-9a-f]{64}$')
            destination = root / 'fetched'
            self.assertEqual(artifact.fetch(self.registry, 'gitvane-macos-sdk', digest, destination), digest)
            self.assertEqual((destination / 'usr/include/stdio.h').read_bytes(), b'SDK header')
            self.assertEqual((destination / 'usr/include/alias.h').read_bytes(), b'SDK header')
            self.assertTrue((destination / 'usr/include/alias.h').is_symlink())

    def test_tampered_blob_is_rejected(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            sdk = root / 'sdk'
            sdk.mkdir()
            (sdk / 'header.h').write_bytes(b'original')
            digest = artifact.publish(self.registry, 'gitvane-macos-sdk', '15.0', sdk)
            self.assertGreaterEqual(len(RegistryHandler.blobs), 1)
            key = next(iter(RegistryHandler.blobs))
            RegistryHandler.blobs[key] = b'tampered'
            with self.assertRaisesRegex(ValueError, 'blob digest or size mismatch'):
                artifact.fetch(self.registry, 'gitvane-macos-sdk', digest, root / 'fetched')

    def test_pending_digest_is_rejected_before_registry_access(self):
        with tempfile.TemporaryDirectory() as temporary:
            with self.assertRaisesRegex(ValueError, 'pending artifact digest'):
                artifact.fetch(self.registry, 'gitvane-macos-sdk', 'sha256:pending', Path(temporary) / 'sdk')
            self.assertEqual(len(RegistryHandler.blobs), 0)


if __name__ == '__main__':
    unittest.main()
