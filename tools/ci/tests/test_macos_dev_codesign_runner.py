import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import tempfile
import unittest

INPUTS = (
    'tools/**',
)


ROOT = Path(__file__).resolve().parents[3]
SCRIPT = ROOT / 'tools/macos-dev-codesign-runner.sh'
ENTITLEMENTS = ROOT / 'tools/macos-dev-entitlements.plist'
VIRTUALIZATION_KEY = 'com.apple.security.virtualization'


class MacosDevCodesignRunnerTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        (self.root / 'tools').mkdir()
        (self.root / 'bin').mkdir()
        self.script = self.root / 'tools/macos-dev-codesign-runner.sh'
        self.entitlements = self.root / 'tools/macos-dev-entitlements.plist'
        self.binary = self.root / 'binary'
        self.sign_log = self.root / 'sign.log'
        self.run_log = self.root / 'run.log'
        shutil.copyfile(SCRIPT, self.script)
        shutil.copyfile(ENTITLEMENTS, self.entitlements)
        self.write_executable(self.binary, '#!/bin/sh\nprintf "%s\\n" "$@" > "$RUN_LOG"\n')
        for command in ('python3', 'dirname', 'grep'):
            executable = shutil.which(command)
            self.assertIsNotNone(executable)
            (self.root / 'bin' / command).symlink_to(executable)

    def write_executable(self, path, source):
        path.write_text(source)
        path.chmod(0o755)

    def add_codesign(self):
        self.write_executable(
            self.root / 'bin/codesign',
            '#!/bin/sh\nprintf "%s\\n" "$@" > "$SIGN_LOG"\nexit "${SIGN_EXIT:-0}"\n',
        )

    def run_script(self, script_args=(), **overrides):
        env = os.environ.copy()
        env.update({
            'PATH': str(self.root / 'bin'),
            'SIGN_LOG': str(self.sign_log),
            'RUN_LOG': str(self.run_log),
            'SIGN_EXIT': '0',
        })
        env.update(overrides)
        return subprocess.run(
            ['/bin/bash', str(self.script), *script_args, str(self.binary), 'guest'],
            env=env,
            text=True,
            capture_output=True,
            check=False,
        )

    def test_ad_hoc_signing_runs_the_binary(self):
        self.add_codesign()
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.run_log.read_text().splitlines(), ['guest'])
        self.assertEqual(
            self.sign_log.read_text().splitlines(),
            ['--force', '--sign', '-', '--entitlements', str(self.entitlements), str(self.binary)],
        )

    def test_sign_failure_refuses_to_run(self):
        self.add_codesign()
        result = self.run_script(SIGN_EXIT='7')
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn('signing stage failed', result.stderr)
        self.assertFalse(self.run_log.exists())

    def test_no_codesign_executes_binary(self):
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.run_log.read_text().splitlines(), ['guest'])
        self.assertFalse(self.sign_log.exists())

    def test_exported_binary_can_be_signed_without_execution(self):
        self.add_codesign()
        result = self.run_script(script_args=('--sign-only',))
        self.assertEqual(result.returncode, 0, result.stderr)
        sign_args = self.sign_log.read_text().splitlines()
        self.assertGreater(len(sign_args), 0)
        self.assertEqual(
            sign_args,
            ['--force', '--sign', '-', '--entitlements', str(self.entitlements), str(self.binary)],
        )
        self.assertFalse(self.run_log.exists())

    def test_exported_binary_can_be_signed_with_negative_entitlements(self):
        self.add_codesign()
        negative = self.root / 'negative.plist'
        negative.write_bytes(plistlib.dumps({}))
        result = self.run_script(script_args=('--sign-only', '--entitlements', str(negative)))
        self.assertEqual(result.returncode, 0, result.stderr)
        sign_args = self.sign_log.read_text().splitlines()
        self.assertGreater(len(sign_args), 0)
        self.assertEqual(
            sign_args,
            ['--force', '--sign', '-', '--entitlements', str(negative), str(self.binary)],
        )
        self.assertFalse(self.run_log.exists())

    def test_sign_only_without_codesign_refuses(self):
        result = self.run_script(script_args=('--sign-only',))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('codesign not found', result.stderr)
        self.assertFalse(self.run_log.exists())

    def test_missing_entitlements_refuses_to_run(self):
        self.add_codesign()
        self.entitlements.unlink()
        result = self.run_script()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('entitlement stage failed', result.stderr)
        self.assertFalse(self.run_log.exists())
        self.assertFalse(self.sign_log.exists())

    def test_plist_contains_only_virtualization_entitlement(self):
        with ENTITLEMENTS.open('rb') as handle:
            entitlements = plistlib.load(handle)
        self.assertEqual(entitlements, {VIRTUALIZATION_KEY: True})


if __name__ == '__main__':
    unittest.main()
