import hashlib
import io
import json
import shutil
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit
from unittest import mock

from tools.ci import guest_image_pins, install_guest_image, publish_guest_image_dev, pull_guest_image_dev
from tools.ci import guest_image_registry

INPUTS = (
    'tools/ci/guest_image_pins.py',
    'tools/ci/guest_image_registry.py',
    'tools/ci/install_guest_image.py',
    'tools/ci/publish_guest_image_dev.py',
    'tools/ci/pull_guest_image_dev.py',
)


ARCHITECTURE = 'x86_64-linux'
DISK = b'hsqsimage'
KERNEL = b'kernel'
REVISION = 'a' * 40
REPOSITORY_PATH = '/v2/gitvane-agent-guest/'


def digest(content):
    return hashlib.sha256(content).hexdigest()


class RegistryHandler(BaseHTTPRequestHandler):
    def log_message(self, format, *args):
        pass

    def send_result(self, status, digest_value=None, location=None, body=b''):
        self.send_response(status)
        self.send_header('Content-Length', str(len(body)))
        if digest_value:
            self.send_header('Docker-Content-Digest', f'sha256:{digest_value}')
        if location:
            self.send_header('Location', location)
        self.end_headers()
        if body:
            self.wfile.write(body)

    def redirected(self, method):
        location = self.server.redirects.get((method, self.path))
        if location is None:
            return False
        self.server.redirect_requests += 1
        self.send_result(302, location=location)
        return True

    def do_HEAD(self):
        if self.redirected('HEAD'):
            return
        value = self.path.removeprefix(REPOSITORY_PATH + 'blobs/sha256:')
        self.send_result(200 if value in self.server.blobs else 404)

    def do_POST(self):
        if self.path != REPOSITORY_PATH + 'blobs/uploads/':
            self.send_result(404)
            return
        self.send_result(202, location=REPOSITORY_PATH + 'blobs/uploads/fixture')

    def do_PUT(self):
        parsed = urlsplit(self.path)
        body = self.rfile.read(int(self.headers['Content-Length']))
        value = digest(body)
        if parsed.path == REPOSITORY_PATH + 'blobs/uploads/fixture':
            if parse_qs(parsed.query).get('digest') != [f'sha256:{value}']:
                self.send_result(400)
                return
            self.server.blobs[value] = body
        elif parsed.path.startswith(REPOSITORY_PATH + 'manifests/'):
            tag = parsed.path.rsplit('/', 1)[1]
            self.server.manifests[value] = body
            self.server.tags[tag] = value
        else:
            self.send_result(404)
            return
        self.send_result(201, digest_value=value)

    def do_GET(self):
        if self.redirected('GET'):
            return
        parsed = urlsplit(self.path)
        if parsed.path.startswith(REPOSITORY_PATH + 'manifests/'):
            value = parsed.path.rsplit('/', 1)[1]
            value = self.server.tags.get(value, value.removeprefix('sha256:'))
            body = self.server.manifests.get(value)
        elif parsed.path.startswith(REPOSITORY_PATH + 'blobs/'):
            value = parsed.path.rsplit(':', 1)[1]
            body = self.server.blobs.get(value)
        else:
            body = None
        self.send_result(200, body=body) if body is not None else self.send_result(404)


class RedirectTargetHandler(BaseHTTPRequestHandler):
    def log_message(self, format, *args):
        pass

    def do_HEAD(self):
        self.server.requests += 1
        self.send_response(200)
        self.end_headers()

    def do_GET(self):
        self.server.requests += 1
        self.send_response(200)
        self.end_headers()


class ProxyRegistryHandler(RegistryHandler):
    def parse_request(self):
        if not super().parse_request():
            return False
        parsed = urlsplit(self.path)
        self.server.targets.append(parsed.netloc)
        self.path = parsed.path + (f'?{parsed.query}' if parsed.query else '')
        return True


class BlobUploadRoutingTests(unittest.TestCase):
    def test_blob_upload_uses_registry_opener_for_streamed_bytes_and_file(self):
        content = b'v' * (publish_guest_image_dev.CHUNK_BYTES + 1)
        path = mock.Mock(spec=Path)
        path.open.side_effect = lambda mode: io.BytesIO(content)
        path.stat.return_value.st_size = len(content)
        expected_digest = digest(content)
        origin = 'https://registry.example'

        for source in (None, path):
            with self.subTest(source=source):
                requests = []

                def fake_open(outgoing, timeout=None):
                    method = outgoing.get_method()
                    requests.append(method)
                    if method == 'HEAD':
                        raise urllib.error.HTTPError(outgoing.full_url, 404, 'missing', {}, None)
                    response = io.BytesIO()
                    if method == 'POST':
                        response.status = 202
                        response.headers = {'Location': REPOSITORY_PATH + 'blobs/uploads/fixture'}
                        return response
                    self.assertEqual(method, 'PUT')
                    self.assertEqual(timeout, publish_guest_image_dev.UPLOAD_TIMEOUT_SECONDS)
                    self.assertEqual(outgoing.get_header('Content-type'), 'application/octet-stream')
                    self.assertEqual(outgoing.get_header('Content-length'), str(len(content)))
                    self.assertEqual(outgoing.full_url,
                                     origin + REPOSITORY_PATH + 'blobs/uploads/fixture?digest=sha256:'
                                     + expected_digest)
                    chunks = list(outgoing.data)
                    self.assertEqual([len(chunk) for chunk in chunks],
                                     [publish_guest_image_dev.CHUNK_BYTES, 1])
                    self.assertEqual(b''.join(chunks), content)
                    response.status = 201
                    response.headers = {'Docker-Content-Digest': f'sha256:{expected_digest}'}
                    return response

                with mock.patch.object(guest_image_registry.REGISTRY_OPENER, 'open',
                                       side_effect=fake_open):
                    actual = publish_guest_image_dev.upload_blob(origin,
                                                                  'gitvane-agent-guest',
                                                                  content if source is None else b'',
                                                                  source)
                self.assertEqual(actual, expected_digest)
                self.assertEqual(requests, ['HEAD', 'POST', 'PUT'])

    def test_blob_upload_routes_every_request_through_http_proxy(self):
        server = ThreadingHTTPServer(('127.0.0.1', 0), ProxyRegistryHandler)
        server.targets = []
        server.blobs = {}
        server.redirects = {}
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(thread.join)
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        proxy = urllib.request.build_opener(
            guest_image_registry.RejectRegistryRedirect(),
            urllib.request.ProxyHandler({'http': f'http://127.0.0.1:{server.server_port}'}),
        )
        content = b'proxy-upload'
        origin = 'http://gitvane-registry.invalid'
        with mock.patch.dict('os.environ', {'no_proxy': '', 'NO_PROXY': ''}):
            with mock.patch.object(guest_image_registry, 'REGISTRY_OPENER', proxy):
                actual = publish_guest_image_dev.upload_blob(origin, 'gitvane-agent-guest',
                                                              content)
        self.assertEqual(actual, digest(content))
        self.assertEqual(server.blobs[actual], content)
        self.assertEqual(server.targets, ['gitvane-registry.invalid'] * 3)


class PublishGuestImageDevTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.arch_root = self.root / ARCHITECTURE
        self.arch_root.mkdir()
        self.server = ThreadingHTTPServer(('127.0.0.1', 0), RegistryHandler)
        self.server.blobs = {}
        self.server.manifests = {}
        self.server.tags = {}
        self.server.redirects = {}
        self.server.redirect_requests = 0
        thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(thread.join)
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)
        self.registry = f'http://127.0.0.1:{self.server.server_port}'
        self.environment = mock.patch.dict('os.environ', {
            'GUEST_IMAGE_DEV_REGISTRY': self.registry,
            'GITVANE_DATA_DIR': str(self.root / 'data'),
        })
        self.environment.start()
        self.addCleanup(self.environment.stop)
        layers = []
        for artifact in guest_image_pins.ARTIFACTS[1:]:
            directory = self.arch_root / 'layers' / artifact
            directory.mkdir(parents=True)
            layer = {'name': artifact, 'sha256': digest(DISK), 'shippedBytes': len(DISK),
                     'packages': ['/nix/store/fixture']}
            if artifact == 'nix-builder':
                layer['nixpkgsRevision'] = REVISION
            layers.append({key: value for key, value in layer.items() if key != 'packages'})
            (directory / 'layer.squashfs').write_bytes(DISK)
            (directory / 'manifest.json').write_text(json.dumps(layer))
            (directory / 'size-report.json').write_text('{}')
        base = self.arch_root / 'base'
        base.mkdir()
        (base / 'kernel').write_bytes(KERNEL)
        (base / 'rootfs.squashfs').write_bytes(DISK)
        manifest = {'arch': ARCHITECTURE, 'format': 'squashfs',
                    'nixpkgsRevision': REVISION,
                    'kernelSha256': digest(KERNEL), 'kernelBytes': len(KERNEL),
                    'rootfsSha256': digest(DISK), 'rootfsShippedBytes': len(DISK),
                    'layers': layers,
                    'userLayerDevice': {'name': 'user', 'device': '/dev/vdg',
                                        'mountPoint': '/run/gitvane/layers/user'}}
        (base / 'manifest.json').write_text(json.dumps(manifest))
        (base / 'size-report.json').write_text('{}')
        other_architecture = guest_image_pins.ARCHITECTURES[1]
        other_root = self.root / other_architecture
        shutil.copytree(self.arch_root, other_root)
        manifest['arch'] = other_architecture
        (other_root / 'base' / 'manifest.json').write_text(json.dumps(manifest))

    def redirect_target(self):
        target = ThreadingHTTPServer(('127.0.0.1', 0), RedirectTargetHandler)
        target.requests = 0
        thread = threading.Thread(target=target.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(thread.join)
        self.addCleanup(target.server_close)
        self.addCleanup(target.shutdown)
        return target, f'http://127.0.0.1:{target.server_port}/trap'

    def publish(self):
        output = publish_guest_image_dev.publish(ARCHITECTURE, self.root)
        rows = output.read_text().splitlines()
        self.assertEqual(len(rows), len(guest_image_pins.ARTIFACTS))
        return output

    def test_push_pins_and_dev_install_round_trip(self):
        pins = self.publish()
        self.assertGreaterEqual(len(self.server.manifests), 5)
        self.assertEqual(len(self.server.tags), len(guest_image_pins.ARTIFACTS))
        rows = pins.read_text().splitlines()
        for artifact in guest_image_pins.ARTIFACTS:
            self.assertTrue(any(row.startswith(f'{ARCHITECTURE}/{artifact}=') for row in rows))
        parsed = install_guest_image.read_pins(pins.read_text(), ARCHITECTURE, 'dev')
        self.assertGreaterEqual(len(parsed), 5)
        self.assertEqual(set(parsed), set(guest_image_pins.ARTIFACTS))
        with mock.patch.object(install_guest_image.platform, 'machine', return_value='x86_64'):
            for artifact in guest_image_pins.ARTIFACTS:
                install_guest_image.install(pins, artifact, 'dev')
        installed = self.root / 'data' / 'guest-image'
        self.assertTrue((installed / 'manifest.json').is_file())
        actual = {path.name for path in (installed / 'layers').iterdir()}
        self.assertGreaterEqual(len(actual), 4)
        self.assertEqual(actual, set(guest_image_pins.ARTIFACTS) - {'base'})

    def test_tampered_blob_refuses_install(self):
        pins = self.publish()
        self.server.blobs[digest(DISK)] = b'hsqsother'
        with mock.patch.object(install_guest_image.platform, 'machine', return_value='x86_64'):
            with self.assertRaisesRegex(ValueError, 'OCI digest mismatch'):
                install_guest_image.install(pins, 'base', 'dev')

    def test_missing_config_blob_refuses_install(self):
        pins = self.publish()
        self.server.blobs.pop(digest(publish_guest_image_dev.EMPTY_CONFIG))
        with mock.patch.object(install_guest_image.platform, 'machine', return_value='x86_64'):
            with self.assertRaisesRegex(urllib.error.HTTPError, '404') as error:
                install_guest_image.install(pins, 'base', 'dev')
        error.exception.close()

    def test_tampered_config_blob_refuses_install(self):
        pins = self.publish()
        self.server.blobs[digest(publish_guest_image_dev.EMPTY_CONFIG)] = b'[]'
        with mock.patch.object(install_guest_image.platform, 'machine', return_value='x86_64'):
            with self.assertRaisesRegex(ValueError, 'config OCI digest mismatch'):
                install_guest_image.install(pins, 'base', 'dev')

    def test_config_blob_size_mismatch_refuses_install(self):
        pins = self.publish()
        self.server.blobs[digest(publish_guest_image_dev.EMPTY_CONFIG)] = b'{'
        with mock.patch.object(install_guest_image.platform, 'machine', return_value='x86_64'):
            with self.assertRaisesRegex(ValueError, 'config OCI size mismatch'):
                install_guest_image.install(pins, 'base', 'dev')

    def test_dev_reference_under_release_trust_refuses(self):
        pins = self.publish()
        with mock.patch.object(install_guest_image.platform, 'machine', return_value='x86_64'):
            with self.assertRaisesRegex(ValueError, 'malformed pins digest'):
                install_guest_image.install(pins, 'base', 'release')

    def test_missing_registry_refuses_publish_and_dev_install(self):
        pins = self.publish()
        with mock.patch.dict('os.environ', {'GUEST_IMAGE_DEV_REGISTRY': ''}):
            with self.assertRaisesRegex(ValueError, 'GUEST_IMAGE_DEV_REGISTRY is required'):
                publish_guest_image_dev.publish(ARCHITECTURE, self.root)
            with mock.patch.object(install_guest_image.platform, 'machine', return_value='x86_64'):
                with self.assertRaisesRegex(ValueError, 'GUEST_IMAGE_DEV_REGISTRY is required'):
                    install_guest_image.install(pins, 'base', 'dev')

    def test_missing_other_architecture_allows_publish(self):
        shutil.rmtree(self.root / guest_image_pins.ARCHITECTURES[1])
        pins = publish_guest_image_dev.publish(ARCHITECTURE, self.root)
        self.assertEqual(len(pins.read_text().splitlines()), len(guest_image_pins.ARTIFACTS))
        self.assertEqual(len(self.server.tags), len(guest_image_pins.ARTIFACTS))

    def test_pull_both_architectures_verifies_and_restores_files(self):
        first = self.publish().read_text()
        second = publish_guest_image_dev.publish(guest_image_pins.ARCHITECTURES[1], self.root).read_text()
        pins = self.root / 'combined-pins.txt'
        pins.write_text(first + second)
        destination = self.root / 'pulled'
        pull_guest_image_dev.pull(pins, destination)
        for architecture in guest_image_pins.ARCHITECTURES:
            for artifact in guest_image_pins.ARTIFACTS:
                image = destination / architecture / 'base' if artifact == 'base' else destination / architecture / 'layers' / artifact
                self.assertTrue((image / 'manifest.json').is_file())
                self.assertTrue((image / 'size-report.json').is_file())

    def test_pull_rejects_tampered_blob(self):
        first = self.publish().read_text()
        second = publish_guest_image_dev.publish(guest_image_pins.ARCHITECTURES[1], self.root).read_text()
        pins = self.root / 'combined-pins.txt'
        pins.write_text(first + second)
        self.server.blobs[digest(DISK)] = b'hsqsother'
        with self.assertRaisesRegex(ValueError, 'OCI digest mismatch'):
            pull_guest_image_dev.pull(pins, self.root / 'pulled')

    def test_publisher_refuses_redirect_before_contacting_target(self):
        target, location = self.redirect_target()
        self.server.redirects[('HEAD', REPOSITORY_PATH + 'blobs/sha256:' + digest(b'{}'))] = location
        with self.assertRaisesRegex(ValueError, 'registry redirect refused'):
            publish_guest_image_dev.publish(ARCHITECTURE, self.root)
        self.assertEqual(self.server.redirect_requests, 1)
        self.assertEqual(target.requests, 0)

    def test_installer_refuses_manifest_redirect_before_contacting_target(self):
        pins = self.publish()
        target, location = self.redirect_target()
        reference = install_guest_image.read_pins(pins.read_text(), ARCHITECTURE, 'dev')['base'][0]
        manifest_digest = reference.rsplit('@', 1)[1]
        self.server.redirects[('GET', REPOSITORY_PATH + 'manifests/' + manifest_digest)] = location
        with mock.patch.object(install_guest_image.platform, 'machine', return_value='x86_64'):
            with self.assertRaisesRegex(ValueError, 'registry redirect refused'):
                install_guest_image.install(pins, 'base', 'dev')
        self.assertEqual(self.server.redirect_requests, 1)
        self.assertEqual(target.requests, 0)

    def test_installer_refuses_blob_redirect_before_contacting_target(self):
        pins = self.publish()
        target, location = self.redirect_target()
        self.server.redirects[('GET', REPOSITORY_PATH + 'blobs/sha256:' + digest(KERNEL))] = location
        with mock.patch.object(install_guest_image.platform, 'machine', return_value='x86_64'):
            with self.assertRaisesRegex(ValueError, 'registry redirect refused'):
                install_guest_image.install(pins, 'base', 'dev')
        self.assertEqual(self.server.redirect_requests, 1)
        self.assertEqual(target.requests, 0)


if __name__ == '__main__':
    unittest.main()
