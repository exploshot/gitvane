from pathlib import Path
import re
import unittest

import yaml


ROOT = Path(__file__).resolve().parents[3]
WORKFLOWS = ROOT / '.github/workflows'


class WorkflowRunnerTests(unittest.TestCase):
    def test_all_workflow_jobs_use_self_hosted_runner(self):
        workflows = sorted(WORKFLOWS.glob('*.yml'))
        self.assertEqual(len(workflows), 3)
        self.assertIn('guest-image.yml', [path.name for path in workflows])
        jobs = [(path.name, name, job) for path in workflows
                for name, job in yaml.safe_load(path.read_text())['jobs'].items()]
        self.assertGreaterEqual(len(jobs), len(workflows))
        self.assertEqual(len(jobs), 6)
        offenders = [(path, name, job.get('runs-on')) for path, name, job in jobs
                     if job.get('runs-on') != ['arc-next-git-gui']]
        self.assertEqual(offenders, [])

    def test_release_job_installs_pinned_gh_before_fetching_bundles(self):
        workflow = yaml.safe_load((WORKFLOWS / 'desktop-bundles.yml').read_text())
        steps = workflow['jobs']['publish']['steps']
        self.assertGreaterEqual(len(steps), 4)
        install = [(index, step) for index, step in enumerate(steps)
                   if step.get('name') == 'Install GitHub CLI']
        self.assertEqual(len(install), 1)
        index, step = install[0]
        self.assertLess(index, next(i for i, item in enumerate(steps)
                                    if item.get('name') == 'Fetch bundles from tailnet registry'))
        self.assertIn('sha256sum -c -', step['run'])
        self.assertIn('gh_${GH_VERSION}_linux_amd64.tar.gz', step['run'])
        self.assertIn('"$GITHUB_PATH"', step['run'])
        self.assertRegex(workflow['env']['GH_SHA256_LINUX_AMD64'], r'^[0-9a-f]{64}$')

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
