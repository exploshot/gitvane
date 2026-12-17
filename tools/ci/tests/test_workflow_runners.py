from pathlib import Path
import re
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
        self.assertEqual(len(jobs), 6)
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
        self.assertEqual(list(jobs), ['verify-shard', 'verify'])
        self.assertNotIn('concurrency', jobs['verify-shard'])
        self.assertNotIn('concurrency', jobs['verify'])

    def test_verify_shards_partition_the_full_lane_inventory(self):
        workflow = yaml.safe_load((WORKFLOWS / 'verify.yml').read_text())
        shards = workflow['jobs']['verify-shard']['strategy']['matrix']['include']
        self.assertGreaterEqual(len(shards), 3)
        self.assertEqual(len({shard['shard'] for shard in shards}), len(shards))
        names = [lane for shard in shards for lane in shard['lanes'].split(',')]
        source = (ROOT / 'ci/src/verify-lane-names.ts').read_text()
        inventory = re.search(r'VERIFY_LANE_NAMES = \[(.*?)\] as const', source, re.DOTALL).group(1)
        expected = re.findall(r"'(\w+)'", inventory)
        self.assertGreaterEqual(len(expected), 8)
        self.assertEqual(sorted(names), sorted(expected))

    def test_required_check_aggregates_every_shard(self):
        workflow = yaml.safe_load((WORKFLOWS / 'verify.yml').read_text())
        gate = workflow['jobs']['verify']
        self.assertEqual(gate['name'], 'Dagger verification')
        self.assertEqual(gate['needs'], ['verify-shard'])
        self.assertEqual(gate['if'], '${{ always() }}')
        self.assertEqual(gate['steps'][0]['env']['SHARD_RESULT'], '${{ needs.verify-shard.result }}')
        self.assertIn('= success', gate['steps'][0]['run'])

    def test_engine_steps_lease_after_tailnet_join(self):
        leased = []
        for path in sorted(WORKFLOWS.glob('*.yml')):
            workflow = yaml.safe_load(path.read_text())
            self.assertIn('DAGGER_BROKER_URL', workflow['env'])
            for name, job in workflow['jobs'].items():
                steps = job['steps']
                names = [step.get('name') for step in steps]
                runs = [index for index, step in enumerate(steps)
                        if 'dagger-lease ' in step.get('run', '')
                        and '--require' in step['run']]
                if not runs:
                    continue
                leased.append((path.name, name))
                self.assertEqual(len(runs), 1)
                self.assertLess(names.index('Join tailnet'), names.index('Prepare dagger-lease'))
                self.assertLess(names.index('Prepare dagger-lease'), runs[0])
        self.assertGreaterEqual(len(leased), 3)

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
