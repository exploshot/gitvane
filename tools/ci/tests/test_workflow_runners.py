from pathlib import Path
import unittest

import yaml


ROOT = Path(__file__).resolve().parents[3]
WORKFLOWS = ROOT / '.github/workflows'


class WorkflowRunnerTests(unittest.TestCase):
    def test_every_workflow_job_uses_self_hosted_runner(self):
        paths = sorted(WORKFLOWS.glob('*.yml'))
        self.assertEqual(len(paths), 3)
        jobs = [(path.name, name, job) for path in paths
                for name, job in yaml.safe_load(path.read_text())['jobs'].items()]
        self.assertGreaterEqual(len(jobs), len(paths))
        self.assertEqual(len(jobs), 5)
        offenders = [(path, name, job.get('runs-on')) for path, name, job in jobs
                     if job.get('runs-on') != ['arc-next-git-gui']]
        self.assertEqual(offenders, [])

    def test_macbook_engine_jobs_share_concurrency_group(self):
        path = WORKFLOWS / 'verify.yml'
        for name, prefix in [('verify.yml', 'ngg-ci'), ('guest-image.yml', 'ngg-guest-image')]:
            workflow = yaml.safe_load((WORKFLOWS / name).read_text())
            self.assertEqual(workflow['concurrency'], {
                'group': prefix + '-${{ github.event_name }}-${{ github.event.pull_request.number || github.run_id }}',
                'cancel-in-progress': "${{ github.event_name == 'pull_request' }}",
            })
        bundles = yaml.safe_load((WORKFLOWS / 'desktop-bundles.yml').read_text())
        self.assertEqual(bundles['jobs']['bundle']['concurrency'], {
            'group': '${{ matrix.engine_group }}', 'cancel-in-progress': False, 'queue': 'max'})
        jobs = yaml.safe_load(path.read_text())['jobs']
        self.assertEqual(list(jobs), ['verify'])
        self.assertEqual(jobs['verify']['concurrency'], {
            'group': 'ngg-macbook-dagger-engine', 'cancel-in-progress': False, 'queue': 'max'})
        self.assertEqual(jobs['verify']['env']['_EXPERIMENTAL_DAGGER_RUNNER_HOST'],
                         'tcp://internal-host.example:1235')

    def test_no_workflow_uses_actions_artifacts(self):
        paths = sorted(WORKFLOWS.glob('*.yml'))
        self.assertEqual(len(paths), 3)
        jobs = [(path.name, name, job) for path in paths
                for name, job in yaml.safe_load(path.read_text())['jobs'].items()]
        self.assertGreaterEqual(len(jobs), len(paths))
        offenders = [(path, name, step['uses']) for path, name, job in jobs
                     for step in job.get('steps', []) if 'uses' in step
                     and ('actions/upload-artifact' in step['uses'] or
                          'actions/download-artifact' in step['uses'])]
        self.assertEqual(offenders, [])


if __name__ == '__main__':
    unittest.main()
