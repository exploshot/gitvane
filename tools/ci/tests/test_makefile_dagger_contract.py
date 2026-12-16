import re
import unittest
from pathlib import Path

INPUTS = (
    'Makefile',
    'ci/src/index.ts',
)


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
