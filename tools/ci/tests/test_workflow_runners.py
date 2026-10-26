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
        self.assertEqual(len(jobs), 5)
        offenders = [(path, name, job.get('runs-on')) for path, name, job in jobs
                     if job.get('runs-on') != ['arc-next-git-gui']]
        self.assertEqual(offenders, [])

    def test_release_fetches_producer_digests(self):
        workflow = yaml.safe_load((WORKFLOWS / 'desktop-bundles.yml').read_text())
        jobs = workflow['jobs']
        producers = ('linux_x86_64', 'linux_aarch64', 'macos')
        self.assertEqual(len(producers), 3)
        self.assertEqual(jobs['publish']['needs'], list(producers))
        for name in producers:
            job = jobs[name]
            self.assertEqual(job['outputs']['bundle_digest'],
                             '${{ steps.publish_bundle.outputs.digest }}')
            steps = [step for step in job['steps'] if step.get('id') == 'publish_bundle']
            self.assertEqual(len(steps), 1)
            self.assertIn('macos_sdk_artifact.py publish', steps[0]['run'])
            self.assertIn('"$GITHUB_OUTPUT"', steps[0]['run'])
            self.assertIn('set -euo pipefail', steps[0]['run'])
        fetch = [step for step in jobs['publish']['steps']
                 if step.get('name') == 'Fetch bundles from tailnet registry']
        self.assertEqual(len(fetch), 1)
        fetch = fetch[0]
        self.assertEqual(fetch['env'], {
            'LINUX_X86_64_DIGEST': '${{ needs.linux_x86_64.outputs.bundle_digest }}',
            'LINUX_AARCH64_DIGEST': '${{ needs.linux_aarch64.outputs.bundle_digest }}',
            'MACOS_AARCH64_DIGEST': '${{ needs.macos.outputs.bundle_digest }}',
        })
        self.assertEqual(fetch['run'].count('macos_sdk_artifact.py fetch --repository gitvane-bundles --digest'), 3)
        self.assertNotIn(' --tag ', fetch['run'])

    def test_macbook_engine_jobs_share_concurrency_group(self):
        paths = [WORKFLOWS / name for name in ('desktop-bundles.yml', 'verify.yml')]
        jobs = [(path.name, name, job) for path in paths
                for name, job in yaml.safe_load(path.read_text())['jobs'].items()]
        self.assertEqual(len(jobs), 5)
        macbook_jobs = [(path, name, job) for path, name, job in jobs
                        if job.get('env', {}).get('_EXPERIMENTAL_DAGGER_RUNNER_HOST') ==
                        'tcp://internal-host.example:1234'
                        or any(step.get('env', {}).get('_EXPERIMENTAL_DAGGER_RUNNER_HOST') ==
                               'tcp://internal-host.example:1234'
                               for step in job.get('steps', []))]
        self.assertEqual(sorted((path, name) for path, name, _ in macbook_jobs), [
            ('desktop-bundles.yml', 'linux_aarch64'),
            ('desktop-bundles.yml', 'macos'),
            ('verify.yml', 'verify'),
        ])
        groups = {(path, name): job.get('concurrency') for path, name, job in macbook_jobs}
        self.assertEqual(groups, {
            ('desktop-bundles.yml', 'linux_aarch64'): {
                'group': 'ngg-macbook-dagger-engine', 'cancel-in-progress': False},
            ('desktop-bundles.yml', 'macos'): {
                'group': 'ngg-macbook-dagger-engine', 'cancel-in-progress': False},
            ('verify.yml', 'verify'): {
                'group': 'ngg-macbook-dagger-engine', 'cancel-in-progress': False},
        })

    def test_release_validates_notarized_package(self):
        workflow = yaml.safe_load((WORKFLOWS / 'desktop-bundles.yml').read_text())
        checks = [step for step in workflow['jobs']['publish']['steps']
                  if step.get('name') == 'Verify artifacts']
        self.assertEqual(len(checks), 1)
        self.assertIn('macos_validate_package.py "$artifact" --require-notarized', checks[0]['run'])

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
