import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT))
from tools.ci import guest_run_limit

OWN_RUN = 7


def run(number, workflow):
    return {'id': number, 'path': f'.github/workflows/{workflow}', 'html_url': f'run/{number}'}


class GuestRunLimitTest(unittest.TestCase):
    def start(self, runs):
        with tempfile.TemporaryDirectory() as temporary:
            output = Path(temporary) / 'output'
            environment = {'GITHUB_RUN_ID': str(OWN_RUN), 'GITHUB_OUTPUT': str(output)}
            answer = {'total_count': len(runs), 'workflow_runs': runs}
            with mock.patch.dict(os.environ, environment), \
                    mock.patch.object(guest_run_limit, 'call', lambda path: answer):
                guest_run_limit.start()
            return output.read_text()

    def test_notes_the_start_when_only_runs_without_an_engine_are_active(self):
        written = self.start([run(OWN_RUN, 'guest-image.yml'), run(8, 'pr-checks.yml')])
        self.assertRegex(written, r'^started=\d+\n$')

    def test_refuses_while_another_run_is_on_the_engines(self):
        for workflow in ('verify.yml', 'desktop-bundles.yml', 'guest-image.yml'):
            with self.subTest(workflow=workflow), self.assertRaisesRegex(ValueError, 'run/8'):
                self.start([run(8, workflow)])

    def test_asks_for_waiting_runs_too(self):
        self.assertIn('waiting', guest_run_limit.ACTIVE_STATUSES)

    def test_the_last_limit_check_comes_before_the_first_public_push(self):
        publish = (ROOT / '.github/workflows/guest-image.yml').read_text().partition('name: Publish and sign guest images')[2]
        self.assertEqual(publish.count('guest_run_limit.py check'), 1)
        self.assertLess(publish.index('guest_run_limit.py check'), publish.index('oras" cp '))

    def test_every_workflow_that_leases_an_engine_is_watched(self):
        leasing = {f'.github/workflows/{path.name}' for path in (ROOT / '.github/workflows').glob('*.yml')
                   if 'dagger-lease' in path.read_text()}
        self.assertGreaterEqual(len(leasing), 3)
        self.assertEqual(leasing, guest_run_limit.ENGINE_WORKFLOWS)

    def test_fails_once_the_whole_run_is_over_the_limit(self):
        limit = guest_run_limit.RUN_SECONDS_LIMIT
        with mock.patch.object(guest_run_limit.time, 'time', lambda: 10_000 + limit):
            with mock.patch.dict(os.environ, {'GUEST_RUN_STARTED': '10000'}):
                guest_run_limit.check()
            with mock.patch.dict(os.environ, {'GUEST_RUN_STARTED': '9999'}), \
                    self.assertRaisesRegex(ValueError, 'limit for the whole run'):
                guest_run_limit.check()


if __name__ == '__main__':
    unittest.main()
