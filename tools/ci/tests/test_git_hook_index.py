import importlib.util
from pathlib import Path
import stat
import subprocess
import tempfile
import unittest
from unittest import mock

INPUTS = (
    'tools/ci/gate.py',
)


SOURCE = Path(__file__).resolve().parents[1] / 'gate.py'
SPEC = importlib.util.spec_from_file_location('gate', SOURCE)
gate = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gate)


class GitHookIndexTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        subprocess.run(['git', 'init', '--quiet', str(self.root)], check=True)
        self.hook = self.root / gate.GIT_HOOKS_PATH / 'pre-push'
        self.hook.parent.mkdir(parents=True)
        self.hook.write_text('#!/bin/sh\nexit 0\n')
        self.hook.chmod(0o755)

    def git(self, *arguments):
        subprocess.run(['git', '-C', str(self.root), *arguments], check=True,
                       capture_output=True)

    def test_nonexecutable_index_mode_fails_despite_executable_working_copy(self):
        self.git('add', '--', str(gate.GIT_HOOKS_PATH))
        self.git('update-index', '--chmod=-x', str(self.hook.relative_to(self.root)))
        self.assertTrue(self.hook.stat().st_mode & stat.S_IXUSR)
        failure = gate.hook_index_check(self.root)
        self.assertIsNotNone(failure)
        self.assertIn('100644', failure)
        self.assertIn('git update-index --chmod=+x .claude/hooks/git/pre-push', failure)
        log = self.root / 'gate.log'
        args = mock.Mock(engine='', docker_host='', log=log)
        with mock.patch.object(gate, 'hook_index_check', return_value=failure):
            with mock.patch.object(gate, 'nix_check') as nix:
                self.assertEqual(gate.preflight(args), 1)
        nix.assert_not_called()
        self.assertEqual(log.read_text().splitlines()[0], gate.RED)

    def test_executable_index_mode_passes(self):
        self.git('add', '--', str(gate.GIT_HOOKS_PATH))
        self.assertIsNone(gate.hook_index_check(self.root))

    def test_empty_hook_population_fails(self):
        self.hook.unlink()
        failure = gate.hook_index_check(self.root)
        self.assertIsNotNone(failure)
        self.assertIn('No git hooks found', failure)
