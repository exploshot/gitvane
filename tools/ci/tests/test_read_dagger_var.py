import importlib.util
import os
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


class ReadDaggerVarTests(unittest.TestCase):
    def test_linked_worktree_reads_main_settings_and_local_overrides(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            main = root / 'main checkout'
            linked = root / 'linked worktree'
            (main / '.git').mkdir(parents=True)
            (linked / 'tools/ci').mkdir(parents=True)
            (linked / 'bin').mkdir()
            shutil.copyfile(SCRIPT, linked / 'tools/ci/read_dagger_var.py')
            shutil.copyfile(SCRIPT.parents[2] / 'Makefile', linked / 'Makefile')
            (linked / 'flake.nix').write_text('daggerVersion = "0.21.9";\n')
            (linked / 'probe.mk').write_text(
                'print-dagger-selection:\n'
                '\t@printf "%s\\n" "$(DAGGER_ENGINE)" "$(DAGGER_DOCKER_HOST)" '
                '"$(GATE_CARGO_JOBS)" "$(GATE_LANES)" "$(DAGGER_LOCAL_DEFAULT)"\n')
            git = linked / 'bin/git'
            git.write_text(
                f'#!{sys.executable}\n'
                'import sys\n'
                'if sys.argv[1:] == ["rev-parse", "--path-format=absolute", "--git-common-dir"]:\n'
                f'    print({str(main / ".git")!r})\n'
                'else:\n'
                '    sys.exit(1)\n')
            git.chmod(0o700)
            (main / '.env.dagger').write_text(
                '_EXPERIMENTAL_DAGGER_RUNNER_HOST=tcp://base-engine:1234\n')
            (main / '.env.dagger.local').write_text(
                '_EXPERIMENTAL_DAGGER_RUNNER_HOST=tcp://main-engine:1234\n'
                'DOCKER_HOST=ssh://main-docker\n'
                'GATE_CARGO_JOBS=12\n'
                'GATE_LANES=3\n')
            environment = os.environ.copy()
            for name in ('_EXPERIMENTAL_DAGGER_RUNNER_HOST', 'DOCKER_HOST',
                         'GATE_CARGO_JOBS', 'GATE_LANES', 'DAGGER_ENGINE',
                         'DAGGER_RUN', 'DAGGER_LOCAL_DEFAULT'):
                environment.pop(name, None)
            environment['PATH'] = f'{linked / "bin"}{os.pathsep}{environment["PATH"]}'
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
                result = subprocess.run(
                    ['make', '--silent', '-f', 'Makefile', '-f', 'probe.mk',
                     'print-dagger-selection', 'GATE_LOCK=fixture', 'GATE_RAW_LOG=fixture'],
                    cwd=linked, env=environment, capture_output=True, text=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stdout.splitlines(), expected)
                checked += 1
            self.assertGreater(checked, 0)
            self.assertEqual(checked, len(cases))

    def test_common_dir_lookup_failure_blocks_local_fallback(self):
        with mock.patch.object(reader.subprocess, 'run', side_effect=OSError):
            files = reader.env_files(['.env.dagger', '.env.dagger.local'])
        self.assertEqual(files, [reader.INVALID])
        self.assertGreater(len(files), 0)

    def test_quoted_unquoted_and_exported_assignments(self):
        cases = [
            ('GATE_CARGO_JOBS=2\n', '2'),
            ('export GATE_CARGO_JOBS="3"\n', '3'),
            ("GATE_CARGO_JOBS='4'\n", '4'),
        ]
        checked = 0
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'env'
            for source, expected in cases:
                path.write_text(source)
                self.assertEqual(reader.read_variable('GATE_CARGO_JOBS', [path]), expected)
                checked += 1
        self.assertGreater(checked, 0)
        self.assertEqual(checked, len(cases))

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
