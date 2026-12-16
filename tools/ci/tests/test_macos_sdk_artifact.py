from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import importlib.util
import io
import json
from pathlib import Path
import tarfile
import tempfile
from threading import Thread
import unittest
from urllib.parse import parse_qs, urlparse

INPUTS = (
    'tools/ci/macos_sdk_artifact.py',
)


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
            if self.headers.get('Content-Type') != artifact.MANIFEST_TYPE:
                self.send(415)
                return
            try:
                manifest = json.loads(body)
                config = manifest['config']
                layers = manifest['layers']
                valid = (manifest['schemaVersion'] == 2
                         and manifest['mediaType'] == artifact.MANIFEST_TYPE
                         and manifest['artifactType'] == artifact.LAYER_TYPE
                         and config['mediaType'] == artifact.EMPTY_CONFIG_TYPE
                         and self.blobs[config['digest']] == artifact.EMPTY_CONFIG
                         and config['size'] == len(artifact.EMPTY_CONFIG)
                         and len(layers) == 1
                         and layers[0]['mediaType'] == artifact.LAYER_TYPE
                         and len(self.blobs[layers[0]['digest']]) == layers[0]['size'])
            except (KeyError, TypeError, ValueError):
                valid = False
            if not valid:
                self.send(400)
                return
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
            (sdk / 'usr/lib/include.h').symlink_to('../include/stdio.h')
            digest = artifact.publish(self.registry, 'gitvane-macos-sdk', '15.0', sdk)
            self.assertRegex(digest, r'^sha256:[0-9a-f]{64}$')
            manifest = json.loads(RegistryHandler.manifests[digest])
            self.assertEqual(manifest['mediaType'], artifact.MANIFEST_TYPE)
            self.assertEqual(manifest['config']['mediaType'], artifact.EMPTY_CONFIG_TYPE)
            self.assertEqual(len(manifest['layers']), 1)
            destination = root / 'fetched'
            self.assertEqual(artifact.fetch(self.registry, 'gitvane-macos-sdk', digest, destination), digest)
            self.assertEqual((destination / 'usr/include/stdio.h').read_bytes(), b'SDK header')
            self.assertEqual((destination / 'usr/include/alias.h').read_bytes(), b'SDK header')
            self.assertTrue((destination / 'usr/include/alias.h').is_symlink())
            self.assertEqual((destination / 'usr/lib/include.h').read_bytes(), b'SDK header')
            self.assertEqual(artifact.fetch(self.registry, 'gitvane-macos-sdk', '15.0',
                                            root / 'fetched-by-tag'), digest)

    def test_tampered_blob_is_rejected(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            sdk = root / 'sdk'
            sdk.mkdir()
            (sdk / 'header.h').write_bytes(b'original')
            digest = artifact.publish(self.registry, 'gitvane-macos-sdk', '15.0', sdk)
            self.assertEqual(len(RegistryHandler.blobs), 2)
            key = json.loads(RegistryHandler.manifests[digest])['layers'][0]['digest']
            RegistryHandler.blobs[key] = b'tampered'
            with self.assertRaisesRegex(ValueError, 'blob digest or size mismatch'):
                artifact.fetch(self.registry, 'gitvane-macos-sdk', digest, root / 'fetched')

    def test_registry_rejects_removed_artifact_manifest_type(self):
        old_type = 'application/vnd.oci.artifact.manifest.v1+json'
        url = artifact.registry_url(self.registry, 'gitvane-macos-sdk', 'manifests/old')
        with self.assertRaisesRegex(RuntimeError, 'HTTP 415'):
            artifact.request(url, 'PUT', b'{}', old_type)
        self.assertEqual(len(RegistryHandler.manifests), 0)

    def test_replaced_tag_cannot_change_digest_pinned_bundle(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            bundle = root / 'bundle'
            bundle.mkdir()
            (bundle / 'source-revision.txt').write_text('trusted')
            trusted = artifact.publish(self.registry, 'gitvane-bundles', 'revision-target', bundle)
            (bundle / 'source-revision.txt').write_text('replaced')
            replacement = artifact.publish(self.registry, 'gitvane-bundles', 'revision-target', bundle)
            self.assertNotEqual(trusted, replacement)
            fetched = root / 'fetched'
            self.assertEqual(artifact.fetch(self.registry, 'gitvane-bundles', trusted, fetched), trusted)
            self.assertEqual((fetched / 'source-revision.txt').read_text(), 'trusted')

    def test_pending_digest_is_rejected_before_registry_access(self):
        with tempfile.TemporaryDirectory() as temporary:
            with self.assertRaisesRegex(ValueError, 'pending artifact digest'):
                artifact.fetch(self.registry, 'gitvane-macos-sdk', 'sha256:pending', Path(temporary) / 'sdk')
            self.assertEqual(len(RegistryHandler.blobs), 0)


class ExtractionTests(unittest.TestCase):
    def test_parent_relative_symlink_stays_within_sdk(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            sdk = root / 'source'
            (sdk / 'usr/include/sub/deep').mkdir(parents=True)
            (sdk / 'usr/include/stdio.h').write_bytes(b'SDK header')
            (sdk / 'usr/include/sub/deep/alias.h').symlink_to('../../stdio.h')
            destination = root / 'fetched'
            artifact.extract_archive(artifact.archive_directory(sdk), destination)
            self.assertEqual((destination / 'usr/include/sub/deep/alias.h').read_bytes(), b'SDK header')
            self.assertTrue((destination / 'usr/include/sub/deep/alias.h').is_symlink())

    def test_symlink_escaping_sdk_is_rejected(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            sdk = root / 'source'
            sdk.mkdir()
            (sdk / 'link').symlink_to('../outside')
            destination = root / 'fetched'
            with self.assertRaisesRegex(ValueError, 'unsafe artifact symlink'):
                artifact.extract_archive(artifact.archive_directory(sdk), destination)
            self.assertFalse(destination.exists())

    def test_symlink_chain_escaping_sdk_is_rejected(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            sdk = root / 'source'
            (sdk / 'sub').mkdir(parents=True)
            (sdk / 'sub/base').symlink_to('..')
            (sdk / 'sub/link').symlink_to('base/../outside')
            destination = root / 'fetched'
            with self.assertRaisesRegex(ValueError, 'unsafe artifact symlink'):
                artifact.extract_archive(artifact.archive_directory(sdk), destination)
            self.assertFalse(destination.exists())

    def test_archive_entry_beneath_symlink_is_rejected(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            stream = io.BytesIO()
            with tarfile.open(fileobj=stream, mode='w') as archive:
                link = tarfile.TarInfo('redirect')
                link.type = tarfile.SYMTYPE
                link.linkname = 'inside'
                archive.addfile(link)
                body = b'file'
                member = tarfile.TarInfo('redirect/child')
                member.size = len(body)
                archive.addfile(member, io.BytesIO(body))
            destination = root / 'fetched'
            with self.assertRaisesRegex(ValueError, 'artifact entry beneath symlink'):
                artifact.extract_archive(stream.getvalue(), destination)
            self.assertFalse(destination.exists())

    def test_extraction_failure_leaves_destination_empty_for_retry(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            destination = root / 'fetched'
            destination.mkdir()
            stream = io.BytesIO()
            with tarfile.open(fileobj=stream, mode='w') as archive:
                for name in ('first.txt', 'blocker', 'blocker/child'):
                    body = b'file'
                    member = tarfile.TarInfo(name)
                    member.size = len(body)
                    archive.addfile(member, io.BytesIO(body))
            with self.assertRaises(OSError):
                artifact.extract_archive(stream.getvalue(), destination)
            self.assertEqual(list(destination.iterdir()), [])
            sdk = root / 'source'
            sdk.mkdir()
            (sdk / 'header.h').write_bytes(b'header')
            artifact.extract_archive(artifact.archive_directory(sdk), destination)
            self.assertEqual((destination / 'header.h').read_bytes(), b'header')
            self.assertEqual(sorted(path.name for path in root.iterdir()), ['fetched', 'source'])


if __name__ == '__main__':
    unittest.main()
