import unittest
from pathlib import Path

import yaml


WORKFLOWS = Path(__file__).resolve().parents[3] / '.github' / 'workflows'
EXPECTED_WORKFLOWS = 3
EXPECTED_JOBS = 6
EXPECTED_DAGGER_INSTALLS = 4
TAILSCALE_ACTION = 'tailscale/github-action@05c58255396c88c609919d571a8b117099c69020'
ENGINE_GROUPS = {
    'tcp://192.0.2.147:1234': 'ngg-remote-dagger-engine',
    'tcp://internal-host.example:1234': 'ngg-macbook-dagger-engine',
}


class CiTailnetRoutingTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        paths = sorted(WORKFLOWS.glob('*.yml'))
        cls.workflows = {path.name: yaml.safe_load(path.read_text()) for path in paths}

    def jobs(self):
        self.assertEqual(len(self.workflows), EXPECTED_WORKFLOWS)
        jobs = [(path, name, job) for path, workflow in self.workflows.items()
                for name, job in workflow['jobs'].items()]
        self.assertEqual(len(jobs), EXPECTED_JOBS)
        self.assertGreater(len(jobs), 0)
        return jobs

    def test_every_self_hosted_job_joins_tailnet_before_network_work(self):
        hostnames = []
        for path, name, job in self.jobs():
            with self.subTest(path=path, job=name):
                self.assertEqual(job['runs-on'], ['arc-next-git-gui'])
                joins = [(index, step) for index, step in enumerate(job['steps'])
                         if step.get('uses', '').startswith('tailscale/github-action@')]
                self.assertEqual(len(joins), 1)
                index, join = joins[0]
                self.assertEqual(index, 1)
                self.assertEqual(join['uses'], TAILSCALE_ACTION)
                self.assertEqual(join['with']['oauth-client-id'],
                                 '${{ secrets.TS_OAUTH_CLIENT_ID }}')
                self.assertEqual(join['with']['oauth-secret'],
                                 '${{ secrets.TS_OAUTH_SECRET }}')
                self.assertEqual(join['with']['tags'], 'tag:ci')
                self.assertEqual(join['with']['version'], '1.102.2')
                self.assertEqual(join['with']['args'], '--accept-dns=true')
                hostname = join['with']['hostname']
                self.assertIn('${{ github.run_id }}', hostname)
                self.assertIn('${{ github.run_attempt }}', hostname)
                if 'matrix' in job.get('strategy', {}):
                    self.assertIn('${{ strategy.job-index }}', hostname)
                hostnames.append(hostname)
        self.assertEqual(len(hostnames), EXPECTED_JOBS)
        self.assertEqual(len(set(hostnames)), len(hostnames))

    def test_dagger_downloads_have_bounded_retries(self):
        installs = [(path, name, step) for path, name, job in self.jobs()
                    for step in job['steps'] if step.get('name') == 'Install Dagger']
        self.assertEqual(len(installs), EXPECTED_DAGGER_INSTALLS)
        for path, name, step in installs:
            with self.subTest(path=path, job=name):
                env = {**self.workflows[path].get('env', {}),
                       **self.workflows[path]['jobs'][name].get('env', {})}
                self.assertEqual(env['DAGGER_DOWNLOAD_RETRIES'], 3)
                self.assertEqual(env['DAGGER_DOWNLOAD_RETRY_DELAY_SECONDS'], 2)
                self.assertEqual(env['DAGGER_DOWNLOAD_TIMEOUT_SECONDS'], 120)
                self.assertIn('--retry "$DAGGER_DOWNLOAD_RETRIES"', step['run'])
                self.assertIn('--retry-delay "$DAGGER_DOWNLOAD_RETRY_DELAY_SECONDS"',
                              step['run'])
                self.assertIn('--retry-all-errors', step['run'])
                self.assertIn('--max-time "$DAGGER_DOWNLOAD_TIMEOUT_SECONDS"',
                              step['run'])

    def test_ci_and_guest_use_clean_cache_slot(self):
        verify = self.workflows['verify.yml']['jobs']['verify']
        gate = next(step for step in verify['steps']
                    if step.get('name') == 'Run verification gate')
        self.assertIn('call --cache-slot=b verify', gate['run'])
        guest = self.workflows['guest-image.yml']['jobs']['guest-image']
        build = next(step for step in guest['steps']
                     if step.get('name') == 'Build native guest image')
        self.assertEqual(build['run'].count('call --cache-slot=b --progress plain'), 2)

    def test_guest_image_shares_engine_concurrency_groups(self):
        guest = self.workflows['guest-image.yml']['jobs']['guest-image']
        self.assertEqual(guest['strategy']['max-parallel'], 1)
        self.assertEqual(guest['concurrency'], {
            'group': '${{ matrix.engine_group }}', 'cancel-in-progress': False,
        })
        entries = guest['strategy']['matrix']['include']
        self.assertEqual(len(entries), len(ENGINE_GROUPS))
        self.assertGreater(len(entries), 0)
        self.assertEqual({entry['engine']: entry['engine_group'] for entry in entries},
                         ENGINE_GROUPS)
        verify = self.workflows['verify.yml']['jobs']['verify']
        self.assertEqual(verify['concurrency']['group'],
                         ENGINE_GROUPS[verify['steps'][-1]['env']['_EXPERIMENTAL_DAGGER_RUNNER_HOST']])


if __name__ == '__main__':
    unittest.main()
