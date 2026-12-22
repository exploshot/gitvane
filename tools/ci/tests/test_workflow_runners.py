import os
from pathlib import Path
import re
import subprocess
import unittest

import yaml


ROOT = Path(__file__).resolve().parents[3]
WORKFLOWS = ROOT / '.github/workflows'


FORK_WORKFLOW = 'fork-pull-request.yml'
RUNNER_GUARD = ROOT / 'tools/ci/runner_job_guard.sh'
TRUSTED_EVENTS = {'push', 'workflow_dispatch'}
TRIGGERS = True


class WorkflowRunnerTests(unittest.TestCase):
    def test_code_from_a_fork_never_reaches_our_runners(self):
        paths = sorted(WORKFLOWS.glob('*.yml'))
        self.assertEqual(len(paths), 4)
        workflows = {path.name: yaml.safe_load(path.read_text()) for path in paths}
        fork = workflows.pop(FORK_WORKFLOW)
        jobs = [(name, job, body) for name, workflow in workflows.items()
                for job, body in workflow['jobs'].items()]
        self.assertEqual(len(jobs), 6)
        self.assertEqual([(name, job) for name, job, body in jobs
                          if body.get('runs-on') != ['arc-next-git-gui']], [])
        for name, workflow in workflows.items():
            self.assertLessEqual(set(workflow[TRIGGERS]), TRUSTED_EVENTS, name)
        self.assertEqual(set(fork[TRIGGERS]), {'pull_request_target'})
        self.assertEqual(fork['permissions'], {'pull-requests': 'read'})
        self.assertEqual({job['runs-on'] for job in fork['jobs'].values()}, {'ubuntu-latest'})
        self.assertEqual([step for job in fork['jobs'].values() for step in job['steps'] if 'uses' in step], [])
        self.assertNotIn('secrets.', (WORKFLOWS / FORK_WORKFLOW).read_text())

    def test_the_runner_guard_refuses_every_event_an_outsider_can_cause(self):
        for event, accepted in [*((event, True) for event in TRUSTED_EVENTS), ('', False),
                                *((event, False) for event in ('pull_request', 'pull_request_target',
                                                               'issue_comment', 'workflow_run'))]:
            result = subprocess.run([str(RUNNER_GUARD)], env={**os.environ, 'GITHUB_EVENT_NAME': event},
                                    capture_output=True, check=False)
            self.assertEqual(result.returncode == 0, accepted, event)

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


if __name__ == '__main__':
    unittest.main()
