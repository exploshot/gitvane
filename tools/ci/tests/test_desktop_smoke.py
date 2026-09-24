import importlib.util
import json
from pathlib import Path
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / 'desktop_smoke.py'
SPEC = importlib.util.spec_from_file_location('desktop_smoke', SCRIPT)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)
IDENTIFIER = 'dev.example.smoke'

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
store = base / '{IDENTIFIER}' / 'state.sqlite3'
if mode == 'record':
    with (Path(sys.argv[2])).open('a') as handle:
        handle.write(str(store.exists()) + '\\n')
if mode != 'silent':
    store.parent.mkdir(parents=True, exist_ok=True)
    store.write_bytes(b'fixture')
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

    def smoke(self, *arguments, launches=1):
        return MODULE.main(['--config', str(self.config), '--settle', '0.5',
                            '--timeout', '5', '--launches', str(launches), '--',
                            str(self.application), *arguments])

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
        self.assertEqual(self.smoke('silent'), 1)

    def test_missing_identifier_or_executable_fails(self):
        self.config.write_text(json.dumps({}))
        self.assertEqual(self.smoke('run'), 1)
        self.config.write_text(json.dumps({'identifier': IDENTIFIER}))
        self.assertEqual(MODULE.main(['--config', str(self.config)]), 1)

    def test_state_path_follows_the_platform_data_directory(self):
        environment = {'HOME': '/home/fixture', 'XDG_DATA_HOME': '/data/fixture'}
        cases = [('linux', Path('/data/fixture') / IDENTIFIER / 'state.sqlite3'),
                 ('darwin', Path('/home/fixture/Library/Application Support') / IDENTIFIER / 'state.sqlite3')]
        self.assertEqual(len(cases), 2)
        for platform, expected in cases:
            with self.subTest(platform=platform):
                self.assertEqual(MODULE.state_file(environment, IDENTIFIER, platform), expected)
        with self.assertRaises(MODULE.SmokeFailure):
            MODULE.state_file(environment, IDENTIFIER, 'win32')


if __name__ == '__main__':
    unittest.main()
