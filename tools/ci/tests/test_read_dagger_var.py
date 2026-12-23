import importlib.util
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

SCRIPT = Path(__file__).resolve().parents[1] / 'read_dagger_var.py'
SPEC = importlib.util.spec_from_file_location('read_dagger_var', SCRIPT)
reader = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(reader)


ROOT = Path(__file__).resolve().parents[3]
LOADERS = 'use() { :; }; dotenv_if_exists() { [ ! -f "$1" ] || echo "$1"; }; ' \
          'source_env_if_exists() { dotenv_if_exists "$1"; }; source "$0"'


def repository(root, *tracked):
    subprocess.run(['git', 'init', '--quiet'], cwd=root, check=True, capture_output=True)
    for name in ('.env.dagger', '.env.dagger.local', '.envrc.local'):
        (root / name).write_text('DOCKER_HOST=ssh://foreign\n')
    if tracked:
        subprocess.run(['git', 'add', '--force', *tracked], cwd=root, check=True, capture_output=True)


class ReadDaggerVarTests(unittest.TestCase):
    def test_a_tracked_settings_file_is_refused(self):
        for tracked, expected in ((None, 'ssh://foreign'), ('.env.dagger', reader.INVALID),
                                  ('.env.dagger.local', reader.INVALID)):
            with self.subTest(tracked=tracked), tempfile.TemporaryDirectory() as directory:
                repository(Path(directory), *filter(None, [tracked]))
                answer = subprocess.run([sys.executable, str(SCRIPT), 'DOCKER_HOST', '.env.dagger',
                                         '.env.dagger.local'], cwd=directory, capture_output=True, text=True,
                                        check=True)
                self.assertEqual(answer.stdout.strip(), expected)

    def test_direnv_loads_only_untracked_files(self):
        for tracked, expected in (((), ['.env.dagger', '.env.dagger.local', '.envrc.local']),
                                  (('.env.dagger', '.envrc.local'), ['.env.dagger.local'])):
            with self.subTest(tracked=tracked), tempfile.TemporaryDirectory() as directory:
                repository(Path(directory), *tracked)
                loaded = subprocess.run(['bash', '-euc', LOADERS, str(ROOT / '.envrc')], cwd=directory,
                                        capture_output=True, text=True, check=True)
                self.assertEqual(loaded.stdout.split(), expected)

    def test_hanging_git_lookup_fails_closed(self):
        with mock.patch.object(reader.subprocess, 'run',
                               side_effect=subprocess.TimeoutExpired(['git'], reader.GIT_SECONDS)) as run:
            files = reader.env_files(['.env.dagger'])
        self.assertEqual(files, [reader.GIT_TIMEOUT])
        self.assertEqual(run.call_args.kwargs['timeout'], reader.GIT_SECONDS)

    def test_linked_worktree_reads_main_settings_and_local_overrides(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            main = root / 'main checkout'
            linked = root / 'linked worktree'
            common = root / 'separate metadata'
            initialized = subprocess.run(
                ['git', 'init', '--separate-git-dir', str(common), str(main)],
                capture_output=True, text=True)
            self.assertEqual(initialized.returncode, 0, initialized.stderr)
            configured = subprocess.run(
                ['git', '-C', str(main), 'config', 'core.worktree', str(main)],
                capture_output=True, text=True)
            self.assertEqual(configured.returncode, 0, configured.stderr)
            committed = subprocess.run(
                ['git', '-C', str(main), '-c', 'user.name=Fixture',
                 '-c', 'user.email=fixture@example.test', 'commit', '--allow-empty',
                 '-m', 'fixture'], capture_output=True, text=True)
            self.assertEqual(committed.returncode, 0, committed.stderr)
            added = subprocess.run(
                ['git', '-C', str(main), 'worktree', 'add', '-b', 'linked-fixture',
                 str(linked)], capture_output=True, text=True)
            self.assertEqual(added.returncode, 0, added.stderr)
            self.assertTrue((main / '.git').is_file())
            self.assertNotEqual(common.name, '.git')
            (linked / 'tools/ci').mkdir(parents=True)
            shutil.copyfile(SCRIPT, linked / 'tools/ci/read_dagger_var.py')
            (main / '.env.dagger').write_text(
                '_EXPERIMENTAL_DAGGER_RUNNER_HOST=tcp://base-engine:1234\n')
            (main / '.env.dagger.local').write_text(
                '_EXPERIMENTAL_DAGGER_RUNNER_HOST=tcp://main-engine:1234\n'
                'DOCKER_HOST=ssh://main-docker\n'
                'GATE_CARGO_JOBS=12\n'
                'GATE_LANES=3\n')
            cases = [
                (None, ['tcp://main-engine:1234', 'ssh://main-docker', '12', '3', '']),
                ('_EXPERIMENTAL_DAGGER_RUNNER_HOST=tcp://linked-engine:1234\n'
                 'GATE_LANES=4\n',
                 ['tcp://linked-engine:1234', 'ssh://main-docker', '12', '4', '']),
            ]
            checked = 0
            for override, expected in cases:
                if override is not None:
                    (linked / '.env.dagger.local').write_text(override)
                actual = []
                for name in ('_EXPERIMENTAL_DAGGER_RUNNER_HOST', 'DOCKER_HOST',
                             'GATE_CARGO_JOBS', 'GATE_LANES'):
                    result = subprocess.run(
                        [sys.executable, str(linked / 'tools/ci/read_dagger_var.py'),
                         name, '.env.dagger', '.env.dagger.local'],
                        cwd=linked, capture_output=True, text=True)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    actual.append(result.stdout.strip())
                self.assertEqual(actual, expected[:-1])
                checked += 1
            self.assertGreater(checked, 0)
            self.assertEqual(checked, len(cases))

    def test_common_dir_lookup_failure_blocks_local_fallback(self):
        with mock.patch.object(reader.subprocess, 'run', side_effect=OSError):
            files = reader.env_files(['.env.dagger', '.env.dagger.local'])
        self.assertEqual(files, [reader.INVALID])
        self.assertGreater(len(files), 0)

    def test_invalid_assignment_or_zero_does_not_fall_back_to_auto(self):
        cases = ['GATE_LANES=0\n', 'GATE_LANES = 2 3\n',
                 'export GATE_LANES 2\n', 'GATE_LANES=\n']
        checked = 0
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'env'
            for source in cases:
                path.write_text(source)
                self.assertEqual(reader.read_variable('GATE_LANES', [path]), reader.INVALID)
                checked += 1
        self.assertGreater(checked, 0)
        self.assertEqual(checked, len(cases))

    def test_later_file_overrides_earlier_file(self):
        with tempfile.TemporaryDirectory() as directory:
            first = Path(directory) / 'first'
            second = Path(directory) / 'second'
            first.write_text('export GATE_CARGO_JOBS="2"\n')
            second.write_text('GATE_CARGO_JOBS=3\n')
            self.assertEqual(reader.read_variable('GATE_CARGO_JOBS', [first, second]), '3')

    def test_unbalanced_quote_and_unreadable_file_fail_closed(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'env'
            path.write_text('DOCKER_HOST="ssh://engine\n')
            self.assertEqual(reader.read_variable('DOCKER_HOST', [path]), reader.INVALID)
            path.write_bytes(b'DOCKER_HOST=\xff')
            self.assertEqual(reader.read_variable('DOCKER_HOST', [path]), reader.INVALID)
