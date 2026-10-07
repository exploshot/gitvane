import os
import time
import unittest
from pathlib import Path

import auto_fast
import auto_fast_full


class AutoFastAcceptance(unittest.TestCase):
    def test_auto_fast_completes_both_scales_under_60_seconds(self):
        app_name = os.environ.get('E2E_APP_BINARY')
        self.assertTrue(app_name, 'E2E_APP_BINARY is required for live IPC acceptance')
        app = Path(app_name).resolve()
        self.assertTrue(app.is_file() and os.access(app, os.X_OK),
                        f'E2E_APP_BINARY is missing or not executable: {app}')
        fixture = Path(os.environ.get('E2E_FIXTURE_BINARY',
                                      str(auto_fast_full.REPOSITORY / 'dist/e2e/e2e_fixtures')))
        started = time.monotonic()
        result = auto_fast_full.run_fast(fixture.resolve(), app)
        elapsed = time.monotonic() - started
        self.assertEqual(set(result['manifests']), set(auto_fast.EXPECTED_FIXTURES))
        self.assertEqual(len(result['manifests']), len(auto_fast.EXPECTED_FIXTURES))
        for scale, expected in auto_fast.EXPECTED_FIXTURES.items():
            manifest = result['manifests'][scale]
            self.assertEqual(manifest['scale'], scale)
            self.assertGreater(manifest['commits'], 0)
            self.assertEqual({key: manifest[key] for key in expected}, expected)
        self.assertEqual(result['ui']['selected'], list(auto_fast.EXPECTED_FIXTURES))
        self.assertLess(result['elapsedSeconds'], auto_fast_full.RUNTIME_BUDGET_SECONDS)
        self.assertLess(elapsed, auto_fast_full.RUNTIME_BUDGET_SECONDS)
        self.assertEqual(result['orphans'], [])
        self.assertEqual(auto_fast_full.audit_container(
            result['containerName'], time.monotonic() + auto_fast_full.COMMAND_LIMIT_SECONDS), [])
