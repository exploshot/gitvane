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
