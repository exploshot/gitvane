import importlib.util
import json
from pathlib import Path
import re
import sys
import tempfile
import unittest
from contextlib import redirect_stderr
from io import StringIO

SCRIPT = Path(__file__).resolve().parents[1] / 'desktop_smoke.py'
SPEC = importlib.util.spec_from_file_location('desktop_smoke', SCRIPT)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)
IDENTIFIER = 'dev.example.smoke'
STARTUP_TIMEOUT_SECONDS = 30
FAILURE_TIMEOUT_SECONDS = 10

APPLICATION = f'''#!{sys.executable}
import os, sys, time
from pathlib import Path
mode = sys.argv[1]
if mode == 'exit':
    sys.exit(0)
if mode == 'fail':
    sys.exit(3)
if sys.platform == 'darwin':
    base = Path(os.environ['HOME']) / 'Library' / 'Application Support'
else:
    base = Path(os.environ['XDG_DATA_HOME'])
store = base / '{IDENTIFIER}' / 'durable.engine.redb'
if mode == 'record':
    with (Path(sys.argv[2])).open('a') as handle:
        handle.write(str(store.exists()) + '\\n')
if mode != 'silent':
    store.parent.mkdir(parents=True, exist_ok=True)
    store.write_bytes(b'fixture')
if mode == 'catalog':
    time.sleep(float(sys.argv[3]))
    print('{MODULE.DAEMON_ARTIFACT_CATALOG_PREFIX}: available=' + sys.argv[2] + ' base=/fixture', flush=True)
time.sleep(60)
'''


class DesktopSmokeTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.config = self.root / 'tauri.conf.json'
        self.config.write_text(json.dumps({'identifier': IDENTIFIER}))
        self.application = self.root / 'application'
        self.application.write_text(APPLICATION)
        self.application.chmod(0o700)

    def smoke(self, *arguments, launches=1, timeout=STARTUP_TIMEOUT_SECONDS, expected_daemon_artifacts=None):
        catalog = ([] if expected_daemon_artifacts is None else
                   ['--expect-daemon-artifacts', str(expected_daemon_artifacts)])
        return MODULE.main(['--config', str(self.config), '--settle', '0.5',
                            '--timeout', str(timeout), '--launches', str(launches),
                            *catalog, '--',
                            str(self.application), *arguments])

    def test_daemon_catalog_prefix_matches_rust_constant(self):
        rust = (Path(__file__).resolve().parents[3] / 'src-tauri/src/main.rs').read_text()
        match = re.search(r'const DAEMON_ARTIFACT_CATALOG_PREFIX: &str = "([^"]+)";', rust)
        self.assertIsNotNone(match)
        self.assertEqual(match.group(1), MODULE.DAEMON_ARTIFACT_CATALOG_PREFIX)
        self.assertIn('"{DAEMON_ARTIFACT_CATALOG_PREFIX}: available={} base={}"', rust)

    def test_matching_daemon_artifact_count_passes(self):
        self.assertEqual(self.smoke('catalog', '2', '0.75', expected_daemon_artifacts=2), 0)

    def test_different_daemon_artifact_count_names_observed_count(self):
        failure = StringIO()
        with redirect_stderr(failure):
            self.assertEqual(self.smoke('catalog', '1', '0', expected_daemon_artifacts=2), 1)
        self.assertIn('available=1, expected=2', failure.getvalue())

    def test_missing_daemon_catalog_line_fails(self):
        failure = StringIO()
        with redirect_stderr(failure):
            self.assertEqual(self.smoke('run', timeout=FAILURE_TIMEOUT_SECONDS,
                                        expected_daemon_artifacts=2), 1)
        self.assertIn('did not report daemon artifact catalog', failure.getvalue())

    def test_application_that_stays_up_and_writes_state_passes(self):
        self.assertEqual(self.smoke('run'), 0)

    def test_relaunch_reopens_the_state_written_by_the_first_launch(self):
        record = self.root / 'record'
        self.assertEqual(self.smoke('record', str(record), launches=2), 0)
        self.assertEqual(record.read_text().splitlines(), ['False', 'True'])

    def test_application_that_exits_fails_whatever_its_status(self):
        cases = ['exit', 'fail']
        self.assertEqual(len(cases), 2)
        for mode in cases:
            with self.subTest(mode=mode):
                self.assertEqual(self.smoke(mode), 1)

    def test_application_that_never_writes_state_fails(self):
        self.assertEqual(self.smoke('silent', timeout=FAILURE_TIMEOUT_SECONDS), 1)

    def test_missing_identifier_or_executable_fails(self):
        self.config.write_text(json.dumps({}))
        self.assertEqual(self.smoke('run'), 1)
        self.config.write_text(json.dumps({'identifier': IDENTIFIER}))
        self.assertEqual(MODULE.main(['--config', str(self.config)]), 1)

    def test_state_path_follows_the_platform_data_directory(self):
        environment = {'HOME': '/home/fixture', 'XDG_DATA_HOME': '/data/fixture'}
        cases = [('linux', Path('/data/fixture') / IDENTIFIER / 'durable.engine.redb'),
                 ('darwin', Path('/home/fixture/Library/Application Support') / IDENTIFIER / 'durable.engine.redb')]
        self.assertEqual(len(cases), 2)
        for platform, expected in cases:
            with self.subTest(platform=platform):
                self.assertEqual(MODULE.state_file(environment, IDENTIFIER, platform), expected)
        with self.assertRaises(MODULE.SmokeFailure):
            MODULE.state_file(environment, IDENTIFIER, 'win32')


if __name__ == '__main__':
    unittest.main()
