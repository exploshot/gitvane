from pathlib import Path
import re
import unittest

import yaml


ROOT = Path(__file__).resolve().parents[3]
WORKFLOWS = ROOT / '.github/workflows'


class WorkflowRunnerTests(unittest.TestCase):
    def test_desktop_and_verify_jobs_use_self_hosted_runner(self):
        workflows = sorted(WORKFLOWS.glob('*.yml'))
        self.assertEqual(len(workflows), 3)
        self.assertIn('guest-image.yml', [path.name for path in workflows])
        paths = [path for path in workflows if path.name != 'guest-image.yml']
        self.assertEqual(len(paths), 2)
        jobs = [(path.name, name, job) for path in paths
                for name, job in yaml.safe_load(path.read_text())['jobs'].items()]
        self.assertGreaterEqual(len(jobs), len(paths))
        self.assertEqual(len(jobs), 4)
        offenders = [(path, name, job.get('runs-on')) for path, name, job in jobs
                     if job.get('runs-on') != ['arc-next-git-gui']]
        self.assertEqual(offenders, [])

    def test_artifact_actions_only_remain_in_guest_image_lane(self):
        paths = sorted(WORKFLOWS.glob('*.yml'))
        self.assertEqual(len(paths), 3)
        jobs = [(path.name, name, job) for path in paths
                for name, job in yaml.safe_load(path.read_text())['jobs'].items()]
        self.assertGreaterEqual(len(jobs), len(paths))
        offenders = [(path, name, step['uses']) for path, name, job in jobs
                     for step in job.get('steps', []) if 'uses' in step
                     and ('actions/upload-artifact' in step['uses'] or
                          'actions/download-artifact' in step['uses'])
                     and path != 'guest-image.yml']
        self.assertEqual(offenders, [])

    def test_intel_macos_is_absent_from_makefile_bundle_targets(self):
        makefile = (ROOT / 'Makefile').read_text()
        lists = re.findall(r'^TAURI_BUNDLE_[A-Z_]+TARGETS\s*:=\s*(.*)$', makefile, re.MULTILINE)
        self.assertEqual(len(lists), 2)
        targets = [target for value in lists for target in value.split()]
        self.assertGreaterEqual(len(targets), len(lists))
        self.assertEqual(len(targets), 3)
        self.assertEqual(set(targets), {
            'aarch64-unknown-linux-gnu',
            'x86_64-unknown-linux-gnu',
            'aarch64-apple-darwin',
        })


if __name__ == '__main__':
    unittest.main()
