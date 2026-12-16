from pathlib import Path
import re
import unittest

import yaml

INPUTS = (
    '.github/workflows/**',
)


WORKFLOWS = Path(__file__).resolve().parents[3] / '.github/workflows'
EXPECTED_WORKFLOWS = 3
EXPECTED_JOBS = 5
MIN_RUN_STEPS = 17
EXPECTED_DAGGER_INSTALLS = 3
DAGGER_VERSION = '0.21.12'
DAGGER_SHA256_LINUX_AMD64 = '1c8a2949b461c488506e5e668d6e3a0ff3b90ad588fb151f9a8fe77845bc9d7f'


class DaggerWorkflowInstallTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        paths = sorted(WORKFLOWS.glob('*.yml'))
        cls.workflows = [(path.name, yaml.safe_load(path.read_text())) for path in paths]

    def jobs(self):
        self.assertEqual(len(self.workflows), EXPECTED_WORKFLOWS)
        jobs = [(path, workflow, name, job) for path, workflow in self.workflows
                for name, job in workflow['jobs'].items()]
        self.assertEqual(len(jobs), EXPECTED_JOBS)
        return jobs

    def test_no_workflow_run_step_invokes_sudo(self):
        steps = [(path, name, step) for path, _, name, job in self.jobs()
                 for step in job['steps'] if 'run' in step]
        self.assertGreaterEqual(len(steps), MIN_RUN_STEPS)
        offenders = [(path, name, step.get('name')) for path, name, step in steps
                     if re.search(r'\bsudo\b', step['run'])]
        self.assertEqual(offenders, [])

    def test_every_dagger_install_uses_the_same_verified_archive(self):
        installs = [(path, workflow, name, job, step)
                    for path, workflow, name, job in self.jobs()
                    for step in job['steps']
                    if re.search(r'install dagger', step.get('name', ''), re.IGNORECASE)
                    or 'dl.dagger.io/dagger/' in step.get('run', '')]
        self.assertEqual(len(installs), EXPECTED_DAGGER_INSTALLS)
        self.assertEqual(len({step['run'] for _, _, _, _, step in installs}), 1)
        for path, workflow, name, job, step in installs:
            with self.subTest(path=path, job=name):
                env = {**workflow.get('env', {}), **job.get('env', {}),
                       **step.get('env', {})}
                self.assertEqual(env.get('DAGGER_VERSION'), DAGGER_VERSION)
                self.assertEqual(env.get('DAGGER_SHA256_LINUX_AMD64'),
                                 DAGGER_SHA256_LINUX_AMD64)
                run = step['run']
                self.assertIn('dagger_v${DAGGER_VERSION}_linux_amd64.tar.gz', run)
                self.assertIn('echo "$DAGGER_SHA256_LINUX_AMD64  $archive" | sha256sum -c -',
                              run)
                self.assertIn('tar -xzf "$archive" -C "$tools" dagger', run)
                self.assertIn('echo "$tools" >> "$GITHUB_PATH"', run)
                self.assertIn('"$tools/dagger" version', run)


if __name__ == '__main__':
    unittest.main()
