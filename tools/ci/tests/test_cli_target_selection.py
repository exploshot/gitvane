import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[3]
MAKE = shutil.which('make')


class CliTargetSelectionTests(unittest.TestCase):
    def invoke(self, system, machine, override=None):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            shutil.copyfile(ROOT / 'Makefile', root / 'Makefile')
            (root / 'tools/ci').mkdir(parents=True)
            for name in ('gate.py', 'read_dagger_var.py'):
                shutil.copyfile(ROOT / 'tools/ci' / name, root / 'tools/ci' / name)
            subprocess.run(['git', 'init', '-q', str(root)], check=True)
            binary = root / 'bin'
            binary.mkdir()
            uname = binary / 'uname'
            uname.write_text(
                '#!/bin/sh\n'
                'case "$1" in\n'
                '  -s) printf "%s\\n" "$TEST_UNAME_SYSTEM" ;;\n'
                '  -m) printf "%s\\n" "$TEST_UNAME_MACHINE" ;;\n'
                '  *) exit 2 ;;\n'
                'esac\n'
            )
            uname.chmod(0o700)
            environment = os.environ.copy()
            environment.pop('CLI_TARGET', None)
            environment['PATH'] = str(binary) + os.pathsep + environment['PATH']
            environment['TEST_UNAME_SYSTEM'] = system
            environment['TEST_UNAME_MACHINE'] = machine
            command = [MAKE, '--silent', 'print-cli-target',
                       'DAGGER_ENGINE=fixture', f'GATE_LOCK={root / "gate.lock"}',
                       f'GATE_EVIDENCE_LOCK={root / "evidence.lock"}',
                       f'GATE_RAW_LOG={root / "gate.raw.log"}']
            if override is not None:
                command.append(f'CLI_TARGET={override}')
            return subprocess.run(command, cwd=root, env=environment,
                                  capture_output=True, text=True, check=False)

    def test_host_target_matrix(self):
        cases = [
            ('Darwin', 'arm64', 'aarch64-apple-darwin'),
            ('Darwin', 'x86_64', 'aarch64-apple-darwin'),
            ('Linux', 'x86_64', 'x86_64-unknown-linux-gnu'),
            ('Linux', 'amd64', 'x86_64-unknown-linux-gnu'),
            ('Linux', 'aarch64', 'aarch64-unknown-linux-gnu'),
            ('Linux', 'arm64', 'aarch64-unknown-linux-gnu'),
            ('FreeBSD', 'x86_64', ''),
            ('Linux', 'ppc64le', ''),
        ]
        self.assertGreater(len(cases), 0)
        for system, machine, expected in cases:
            with self.subTest(system=system, machine=machine):
                result = self.invoke(system, machine)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stdout, f'{expected}\n')

    def test_explicit_target_overrides_host_default(self):
        target = 'aarch64-unknown-linux-gnu'
        result = self.invoke('Darwin', 'arm64', target)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, f'{target}\n')
