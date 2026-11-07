import os
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path
from process_bounds import PROCESS_START_SECONDS


ROOT = Path(__file__).resolve().parents[3]


def dagger_function_name(name):
    name = re.sub(r'([a-z])([A-Z])', r'\1-\2', name)
    name = re.sub(r'([a-zA-Z])([0-9])', r'\1-\2', name)
    name = re.sub(r'([0-9])([a-zA-Z])', r'\1-\2', name)
    return name.lower()


class MakefileDaggerContractTests(unittest.TestCase):
    def setUp(self):
        self.makefile = (ROOT / 'Makefile').read_text()
        self.module = (ROOT / 'ci/src/index.ts').read_text()

    def test_makefile_dagger_calls_reference_exported_functions(self):
        call_sites = re.findall(r'\$\(DAGGER_RUN\)\s+([a-zA-Z0-9_-]+)', self.makefile)
        exported = re.findall(r'^  @func\(\)\n  (?:async )?(\w+)\(', self.module, re.MULTILINE)
        self.assertGreater(len(call_sites), 0)
        self.assertGreater(len(exported), 0)
        exported_names = {dagger_function_name(name) for name in exported}
        missing = sorted(set(call_sites) - exported_names)
        self.assertEqual(missing, [])

    def test_test_binary_targets_forward_selected_architecture(self):
        targets = ('remote-live-testbin', 'microvm-measurement-testbin', 'build-e2e-fixtures')
        recipes = {}
        for target in targets:
            marker = f'\n{target}:\n'
            self.assertIn(marker, self.makefile)
            recipes[target] = self.makefile.split(marker, 1)[1].split('\n\n', 1)[0]
        self.assertGreater(len(recipes), 0)
        for recipe in recipes.values():
            self.assertIn('--arch="$(TESTBIN_ARCH)"', recipe)
        self.assertIn('TESTBIN_ARCH ?= native', self.makefile)
        for method in ('remoteLiveTestBin', 'microvmMeasurementTestBin', 'e2eFixtureBin'):
            signature = re.search(rf'async {method}\([^\n]+', self.module)
            self.assertIsNotNone(signature)
            self.assertIn("arch: string = 'native'", signature.group())
        self.assertIn("TEST_BINARY_PLATFORMS: Record<string, Platform | undefined>", self.module)
        self.assertIn('dag.container({ platform })', self.module)

    def test_macos_microvm_export_uses_sdk_and_macho_test_target(self):
        marker = '\nmicrovm-measurement-macos-testbin:\n'
        self.assertIn(marker, self.makefile)
        recipe = self.makefile.split(marker, 1)[1].split('\n\n', 1)[0]
        self.assertIn('microvm-measurement-macos-test-bin --source=. --macos-sdk="$$sdk"', recipe)
        self.assertIn('agents_integration-macos-arm64', recipe)
        method = self.module.split('async microvmMeasurementMacosTestBin(', 1)[1].split('\n  @func()', 1)[0]
        self.assertIn("'cargo', 'zigbuild'", method)
        self.assertIn("'--test', MICROVM_MEASUREMENT_TEST", method)
        self.assertIn("'--target', CLI_MACOS_TARGET", method)
        self.assertIn("'Mach-O 64-bit (arm64|aarch64) executable'", method)
        self.assertIn("return bundle.file(bundlePath)", method)

    def test_build_selects_host_target_and_exports_types(self):
        cases = (
            ('Darwin', 'arm64', 'aarch64-apple-darwin', 'tauri-macos-experimental-build',
             'aarch64-apple-darwin'),
            ('Linux', 'x86_64', 'x86_64-unknown-linux-gnu', 'tauri-build',
             'x86_64-unknown-linux-musl'),
            ('Linux', 'aarch64', 'aarch64-unknown-linux-gnu', 'tauri-build',
             'aarch64-unknown-linux-musl'),
        )
        self.assertEqual(len(cases), 3)
        for host_os, host_arch, target, builder, daemon_target in cases:
            with self.subTest(host_os=host_os, host_arch=host_arch):
                result = self.dry_build(f'CLI_HOST_OS={host_os}', f'CLI_HOST_ARCH={host_arch}')
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stdout.count('generate-types --source=.'), 1)
                self.assertEqual(result.stdout.count('export --path=src/types/generated'), 1)
                self.assertEqual(result.stdout.count(f' {builder} --source=.'), 1)
                self.assertEqual(result.stdout.count('gate.py locked-shell'), 1)
                self.assertEqual(result.stdout.count('--evidence-lock "'), 1)
                self.assertIn('--qa-mcp="false"', result.stdout)
                self.assertEqual(result.stdout.count('build-daemon: using DAEMON_TARGET='), 1)
                self.assertEqual(result.stdout.count(
                    f'build-daemon DAEMON_TARGET="{daemon_target}" DAEMON_HOST_ARCH="{host_arch}"'), 1)
                self.assertEqual(result.stdout.count('daemon-build --source=.'), 1)
                self.assertEqual(result.stdout.count('daemon-macos-build --source=.'), 1)
                self.assertIn('dist/daemon-bundles/$DAEMON_TARGET', result.stdout)
                if builder == 'tauri-build':
                    self.assertIn(f'--target="{target}"', result.stdout)
                else:
                    self.assertIn('dist/tauri-experimental/aarch64-apple-darwin/', result.stdout)

    def test_build_honors_explicit_target_and_rejects_unsupported_host(self):
        overridden = self.dry_build('CLI_HOST_OS=FreeBSD', 'CLI_HOST_ARCH=riscv64',
                                    'TAURI_TARGET=x86_64-unknown-linux-gnu')
        self.assertEqual(overridden.returncode, 0, overridden.stderr)
        self.assertIn(' tauri-build --source=.', overridden.stdout)
        self.assertIn('--target="x86_64-unknown-linux-gnu"', overridden.stdout)

        macos_override = self.dry_build('CLI_HOST_OS=Linux', 'CLI_HOST_ARCH=x86_64',
                                        'TAURI_TARGET=aarch64-apple-darwin',
                                        'TAURI_QA_MCP=true')
        self.assertEqual(macos_override.returncode, 0, macos_override.stderr)
        self.assertIn(' tauri-macos-experimental-build --source=.', macos_override.stdout)
        self.assertIn('--qa-mcp="true"', macos_override.stdout)

        unsupported = self.dry_make('build', 'CLI_HOST_OS=FreeBSD',
                                    'CLI_HOST_ARCH=riscv64', dry=False)
        self.assertNotEqual(unsupported.returncode, 0)
        self.assertIn('build: unsupported host FreeBSD/riscv64', unsupported.stderr)

        unsupported_targets = (
            'riscv64-unknown-linux-gnu',
            'aarch64-unknown-linux-gnu extra',
            'extra x86_64-unknown-linux-gnu',
        )
        self.assertEqual(len(unsupported_targets), 3)
        for target in unsupported_targets:
            with self.subTest(target=target):
                unsupported_target = self.dry_make('build', 'CLI_HOST_OS=Linux', 'CLI_HOST_ARCH=x86_64',
                                                    f'TAURI_TARGET={target}', dry=False)
                self.assertNotEqual(unsupported_target.returncode, 0)
                self.assertIn(f"TAURI_TARGET '{target}'", unsupported_target.stderr)
                self.assertNotIn('generate-types --source=.', unsupported_target.stdout)

    def test_tauri_build_retains_linux_default_on_darwin(self):
        result = self.dry_make('tauri-build', 'CLI_HOST_OS=Darwin', 'CLI_HOST_ARCH=arm64')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('--target="aarch64-unknown-linux-gnu"', result.stdout)
        self.assertNotIn('--target="aarch64-apple-darwin"', result.stdout)

    def test_build_recipes_have_valid_shell_syntax(self):
        goals = (
            ('build', 'CLI_HOST_OS=Darwin', 'CLI_HOST_ARCH=arm64'),
            ('build', 'CLI_HOST_OS=Linux', 'CLI_HOST_ARCH=x86_64'),
            ('tauri-macos-experimental-build',),
        )
        self.assertGreaterEqual(len(goals), 1)
        for goal, *variables in goals:
            with self.subTest(goal=goal, variables=variables):
                recipe = self.dry_make(goal, *variables)
                self.assertEqual(recipe.returncode, 0, recipe.stderr)
                parsed = subprocess.run(('bash', '-n'), input=recipe.stdout,
                                        capture_output=True, text=True, check=False)
                self.assertEqual(parsed.returncode, 0, parsed.stderr)

    def dry_build(self, *variables):
        return self.dry_make('build', *variables)

    def dry_make(self, goal, *variables, dry=True):
        environment = os.environ.copy()
        environment.pop('TAURI_TARGET', None)
        environment.pop('TAURI_QA_MCP', None)
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            shutil.copyfile(ROOT / 'Makefile', root / 'Makefile')
            (root / 'tools/ci').mkdir(parents=True)
            for name in ('gate.py', 'read_dagger_var.py'):
                shutil.copyfile(ROOT / 'tools/ci' / name, root / 'tools/ci' / name)
            subprocess.run(['git', 'init', '-q', str(root)], check=True)
            command = ('make', '-n', goal) if dry else ('make', goal)
            return subprocess.run(
                (*command, f'GATE_LOCK={temporary}/engine.lock',
                 f'GATE_EVIDENCE_LOCK={temporary}/evidence.lock',
                 f'GATE_RAW_LOG={temporary}/gate.log', 'DAGGER_CALL=echo',
                 'DAGGER_ENGINE=tcp://fixture.invalid:1234', *variables),
                cwd=root, env=environment, capture_output=True, text=True, check=False,
                timeout=PROCESS_START_SECONDS,
            )
