import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from tools.ci import install_cli


ROOT = Path(__file__).resolve().parents[2]
INSTALLER = ROOT / 'tools/ci/install_cli.py'
HELPER = 'gitvane-structural-helper'


class CliInstallTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.source = self.root / 'bundle'
        self.destination = self.root / 'ngg-tools'
        self.source.mkdir()
        self.destination.mkdir()
        executable = self.source / 'gv'
        executable.write_text('#!/bin/sh\nexec "${0%/*}/gitvane-structural-helper"\n')
        executable.chmod(0o755)
        helper = self.source / HELPER
        helper.write_text('#!/bin/sh\nprintf helper-ran\n')
        helper.chmod(0o755)

    def install(self):
        return subprocess.run([sys.executable, str(INSTALLER), str(self.source),
                               str(self.destination)], capture_output=True, text=True)

    def test_installed_gv_runs_its_sibling_helper(self):
        result = self.install()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(os.access(self.destination / HELPER, os.X_OK))
        invocation = subprocess.run([str(self.destination / 'gv')], capture_output=True, text=True)
        self.assertEqual(invocation.returncode, 0, invocation.stderr)
        self.assertEqual(invocation.stdout, 'helper-ran')

    def test_missing_helper_preserves_previous_install(self):
        (self.destination / 'gv').write_text('previous gv')
        (self.destination / HELPER).write_text('previous helper')
        (self.source / HELPER).unlink()
        result = self.install()
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual((self.destination / 'gv').read_text(), 'previous gv')
        self.assertEqual((self.destination / HELPER).read_text(), 'previous helper')

    def test_failed_second_replacement_restores_previous_pair(self):
        (self.destination / 'gv').write_text('previous gv')
        (self.destination / HELPER).write_text('previous helper')
        replace = os.replace
        failed = False

        def fail_second_replacement(source, target):
            nonlocal failed
            if not failed and Path(source).parent.name == 'staged' and Path(source).name == HELPER:
                failed = True
                raise OSError('second replacement failed')
            replace(source, target)

        with patch.object(install_cli.os, 'replace', side_effect=fail_second_replacement):
            with self.assertRaisesRegex(OSError, 'second replacement failed'):
                install_cli.install(self.source, self.destination)

        self.assertTrue(failed)
        self.assertEqual((self.destination / 'gv').read_text(), 'previous gv')
        self.assertEqual((self.destination / HELPER).read_text(), 'previous helper')

    def test_nonexecutable_helper_is_rejected(self):
        (self.source / HELPER).chmod(0o644)
        result = self.install()
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(list(self.destination.iterdir()), [])

    def test_builders_export_both_native_binaries(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        builders = [source.split(f'  async {name}(', 1)[1].split('\n  }', 1)[0]
                    for name in ('cliBuild', 'cliBuildLinux')]
        self.assertEqual(len(builders), 2)
        for builder in builders:
            self.assertIn("'--bin', TAURI_STRUCTURAL_HELPER", builder)
            self.assertIn('`/cli-output/${TAURI_STRUCTURAL_HELPER}`', builder)
            self.assertIn("return builder.directory('/cli-output')", builder)

    def test_make_installs_exported_pair_into_development_tools(self):
        makefile = (ROOT / 'Makefile').read_text()
        build = makefile.split('build-cli: gate-lock-acquire', 1)[1].split('\n.PHONY: install-cli', 1)[0]
        install = makefile.split('install-cli: build-cli', 1)[1].split('\n', 2)[1]
        self.assertIn('python3 tools/ci/install_cli.py "$$temporary" "dist/cli/$$target"', build)
        self.assertIn('CLI_INSTALL_DIR ?= ../ngg-tools', makefile)
        self.assertIn('python3 tools/ci/install_cli.py "dist/cli/$$CLI_TARGET" "$$CLI_INSTALL_DIR"', install)


if __name__ == '__main__':
    unittest.main()
