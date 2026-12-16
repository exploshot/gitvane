from pathlib import Path
import unittest

import yaml


WORKFLOWS = Path(__file__).resolve().parents[3] / '.github/workflows'
MAX_TIMEOUT_MINUTES = 30


class WorkflowTimeoutTests(unittest.TestCase):
    def test_every_job_is_capped(self):
        paths = sorted(WORKFLOWS.glob('*.yml'))
        self.assertGreater(len(paths), 0)
        capped = 0
        reusable = 0
        for path in paths:
            jobs = yaml.safe_load(path.read_text())['jobs']
            for name, job in jobs.items():
                if 'uses' in job:
                    reusable += 1
                    continue
                timeout = job.get('timeout-minutes')
                self.assertIsInstance(timeout, int, f'{path.name}:{name}')
                self.assertTrue(1 <= timeout <= MAX_TIMEOUT_MINUTES, f'{path.name}:{name}')
                capped += 1
        self.assertGreater(capped + reusable, 0)
        self.assertGreater(capped, 0)


if __name__ == '__main__':
    unittest.main()
